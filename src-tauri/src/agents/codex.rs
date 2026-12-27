//! OpenAI's Codex CLI as an agent runtime. Vixen runs `codex app-server`, Codex's long-lived
//! JSON-RPC protocol over stdio (codex-rs/app-server/README.md in github.com/openai/codex;
//! `codex app-server generate-json-schema` prints its schema): an `initialize` handshake, a
//! thread per agent (`thread/start`, `thread/resume` by the thread id saved as the agent's
//! session, or `thread/fork` for a forked task, cut after a turn), a turn per message (`turn/start`, `turn/interrupt`), and `item/*` notifications
//! for the text, reasoning, commands, file changes and MCP calls of each turn. Codex asks before it runs
//! something with a request of its own, which becomes Vixen's permission card.
//!
//! Vixen's permission modes reach Codex like this. Codex's approval policy is always
//! `untrusted`, so it asks about everything; Vixen then answers by the agent's mode and the
//! project's rules (`answer_while_looking`), so Never allow rules hold in every mode, and lets
//! commands that plainly only read run (`only_reads_in_codex`):
//! - Auto: edits run, commands run unless they look risky. Sandbox: `workspace-write`, which
//!   writes only to the worktree and the repository's git folder, with the network on.
//! - Accept edits: edits run, commands ask the user. Same sandbox.
//! - Ask first: every edit and command asks the user. Same sandbox.
//! - Allow all: everything runs, without Codex's sandbox (`danger-full-access`).
//!
//! A reviewer's sandbox is `read-only`, and its file changes are refused.

use super::cli::{self, CODEX, Launching, McpAccess, Protocol, Reply, Setup};
use super::cli_updates::Lease;
use super::stream::{Context, Event, Tokens, Usage, Window, truncate};
use super::{AgentManager, Runtime};
use crate::engine::{Input, Message, tools};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Codex asks Vixen about everything; older versions leave out what they know only reads.
const APPROVAL_POLICY: &str = "untrusted";
/// The variable Codex reads the agent's token for Vixen's hub from. Its name has TOKEN in it,
/// so Codex keeps it out of the commands it runs.
const TOKEN_VARIABLE: &str = "VIXEN_MCP_TOKEN";
/// How long Codex waits on a call to Vixen's tools, in seconds, instead of its own minute: a
/// plan handed over with `ExitPlanMode` waits there until the user has read and answered it.
const TOOL_TIMEOUT_SECONDS: f64 = 24.0 * 60.0 * 60.0;

impl AgentManager {
    /// Run the agent in Codex's app server.
    pub(super) fn start_codex(self: &Arc<Self>, id: &str, setup: Setup, lease: Lease) -> Result<(), String> {
        let path = self.cli_path(CODEX.program).ok_or_else(|| CODEX.missing())?;
        let env = setup.mcp.as_ref().map(|mcp| vec![(TOKEN_VARIABLE.to_string(), mcp.token.clone())]).unwrap_or_default();
        let launching = Launching {
            cli: CODEX,
            path,
            args: vec!["app-server".into()],
            env,
            cwd: setup.cwd.clone(),
            permission_mode: setup.permission_mode.clone(),
            side: setup.side.clone(),
            lease,
        };
        self.update(id, |saved| saved.agent.session_runtime = Some(Runtime::Codex))?;
        self.start_cli(id, launching, Box::new(Codex::new(setup)))
    }
}

/// What a request Vixen sent was for, to know what its answer means.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asked {
    Initialize,
    Thread { resuming: bool },
    Turn,
    Other,
}

/// How to answer one of Codex's requests for permission.
#[derive(Debug, Clone, PartialEq)]
enum Approval {
    /// A command or a file change: accept or decline.
    Decision(Value),
    /// More room for the sandbox: what was asked for is granted, or nothing.
    Permissions { id: Value, asked: Value },
    /// An MCP tool call, asked about as an elicitation.
    ToolCall(Value),
}

/// Where the agent's turn stands.
#[derive(Debug, PartialEq)]
enum Turn {
    /// None runs: the next message starts one.
    Free,
    /// One was started and hasn't ended. `id` once Codex says which; `stop` while the user's
    /// stop waits for that id.
    Running { id: Option<String>, stop: bool },
}

/// One Codex agent's side of the conversation with its app server.
pub(super) struct Codex {
    setup: Setup,
    next_id: u64,
    asked: HashMap<u64, Asked>,
    thread: Option<String>,
    /// Codex has answered for the thread: turns can start in it.
    opened: bool,
    turn: Turn,
    /// Messages that wait for the thread, or for the turn before them to end.
    waiting: Vec<Message>,
    /// The user asked to compact the thread, and it waits for the same.
    compact: bool,
    /// Requests for permission waiting on Vixen or the user, by Vixen's request id.
    approvals: HashMap<String, Approval>,
    /// Those a subagent's thread asked, by the same id: Codex still waits for them once the turn ends.
    from_subagents: HashSet<String>,
    /// Tool calls by item id, as shown: the name and input their approvals are asked by.
    calls: HashMap<String, (String, Value)>,
    /// The token count Codex last reported for each thread, subagents' too, so each turn adds only its own.
    counted: HashMap<String, Tokens>,
    turn_tokens: Tokens,
    /// The turn's last message, its summary.
    last_text: String,
    /// The turn's error was already shown.
    told_error: bool,
}

impl Codex {
    pub fn new(setup: Setup) -> Self {
        Self {
            thread: setup.session.clone(),
            setup,
            opened: false,
            next_id: 1,
            asked: HashMap::new(),
            turn: Turn::Free,
            waiting: Vec::new(),
            compact: false,
            approvals: HashMap::new(),
            from_subagents: HashSet::new(),
            calls: HashMap::new(),
            counted: HashMap::new(),
            turn_tokens: Tokens::default(),
            last_text: String::new(),
            told_error: false,
        }
    }

    fn request(&mut self, method: &str, params: Value, asked: Asked) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.asked.insert(id, asked);
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    /// Start the agent's thread: the saved one again, or a new one.
    fn open_thread(&mut self) -> Value {
        let mut params = json!({
            "cwd": self.setup.cwd,
            "approvalPolicy": APPROVAL_POLICY,
            "sandbox": self.sandbox_mode(),
            "developerInstructions": self.setup.instructions,
            // Codex holds it to the model's own window.
            "config": { "model_auto_compact_token_limit": self.setup.compact_at },
        });
        if let Some(model) = &self.setup.model {
            params["model"] = json!(model);
        }
        if let Some(mcp) = &self.setup.mcp {
            for (key, value) in mcp_config(mcp) {
                params["config"][key] = value;
            }
        }
        match self.thread.clone() {
            Some(thread) => {
                params["threadId"] = json!(thread);
                params["excludeTurns"] = json!(true);
                // A fork copies its source's thread once, through the turn it was forked after.
                if let Some(fork) = self.setup.fork.take() {
                    params["lastTurnId"] = json!(fork.after);
                    return self.request("thread/fork", params, Asked::Thread { resuming: true });
                }
                self.request("thread/resume", params, Asked::Thread { resuming: true })
            }
            None => self.request("thread/start", params, Asked::Thread { resuming: false }),
        }
    }

    fn sandbox_mode(&self) -> &'static str {
        if self.setup.read_only {
            "read-only"
        } else if self.setup.permission_mode == crate::engine::tools::ALLOW_ALL {
            "danger-full-access"
        } else {
            "workspace-write"
        }
    }

    /// The sandbox each turn runs in: the mode's, with the network on and the git folder writable.
    fn sandbox_policy(&self) -> Value {
        match self.sandbox_mode() {
            "read-only" => json!({ "type": "readOnly", "networkAccess": true }),
            "danger-full-access" => json!({ "type": "dangerFullAccess" }),
            _ => json!({ "type": "workspaceWrite", "writableRoots": self.setup.writable, "networkAccess": true, "excludeTmpdirEnvVar": false, "excludeSlashTmp": false }),
        }
    }

    /// Start a turn on the messages that wait, if the thread is free for one. Compacting is a
    /// turn too, and goes first.
    fn start_turn(&mut self) -> Vec<Value> {
        if self.turn != Turn::Free || (self.waiting.is_empty() && !self.compact) || !self.opened {
            return Vec::new();
        }
        let Some(thread) = self.thread.clone() else { return Vec::new() };
        if std::mem::take(&mut self.compact) {
            self.turn = Turn::Running { id: None, stop: false };
            self.told_error = false;
            self.last_text.clear();
            return vec![self.request("thread/compact/start", json!({ "threadId": thread }), Asked::Turn)];
        }
        let input: Vec<Value> = std::mem::take(&mut self.waiting).iter().flat_map(user_input).collect();
        let mut params = json!({ "threadId": thread, "input": input, "approvalPolicy": APPROVAL_POLICY, "sandboxPolicy": self.sandbox_policy() });
        if let Some(model) = &self.setup.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &self.setup.effort {
            params["effort"] = json!(effort);
        }
        self.turn = Turn::Running { id: None, stop: false };
        // An error told outside the last turn isn't this turn's.
        self.told_error = false;
        self.last_text.clear();
        vec![self.request("turn/start", params, Asked::Turn)]
    }

    /// End a turn that can't go on: say why, and leave the agent ready for the next message.
    fn give_up(&mut self, text: String) -> Vec<Event> {
        self.turn = Turn::Free;
        self.told_error = false;
        self.compact = false;
        let dropped = std::mem::take(&mut self.waiting).len();
        self.approvals.clear();
        vec![
            Event::Notice { text: super::cli::with_dropped(text, dropped), is_error: true },
            Event::TurnEnded { is_error: true, cost_usd: 0.0, tokens: std::mem::take(&mut self.turn_tokens), duration_ms: 0, summary: String::new(), goes_on: false },
        ]
    }

    fn answer(&mut self, id: &Value, message: &Value) -> Reply {
        let Some(asked) = id.as_u64().and_then(|id| self.asked.remove(&id)) else { return Reply::default() };
        let error = message.get("error").filter(|error| !error.is_null()).map(|error| error["message"].as_str().unwrap_or("Codex refused it.").to_string());
        let result = &message["result"];
        match (asked, error) {
            (Asked::Initialize, Some(error)) => Reply::ending(self.give_up(format!("Codex didn't start: {error}"))),
            (Asked::Initialize, None) => {
                let thread = self.open_thread();
                Reply { send: vec![json!({ "jsonrpc": "2.0", "method": "initialized" }), thread], ..Reply::default() }
            }
            (Asked::Thread { resuming: true }, Some(_)) => {
                // Codex no longer has it (its sessions folder was cleared): start afresh.
                self.thread = None;
                let thread = self.open_thread();
                let notice = Event::Notice { text: "Codex no longer has this agent's earlier conversation, so it starts a new one.".into(), is_error: false };
                Reply { send: vec![thread], events: vec![notice], ..Reply::default() }
            }
            (Asked::Thread { .. }, Some(error)) => Reply::ending(self.give_up(format!("Codex couldn't start a conversation: {error}"))),
            (Asked::Thread { .. }, None) => {
                let Some(thread) = result["thread"]["id"].as_str().map(str::to_string) else {
                    return Reply::ending(self.give_up("Codex didn't say which conversation it started.".into()));
                };
                self.thread = Some(thread.clone());
                self.opened = true;
                let model = result["model"].as_str().filter(|model| !model.is_empty()).map(str::to_string);
                Reply { send: self.start_turn(), events: vec![Event::Init { session_id: thread, model }], ..Reply::default() }
            }
            (Asked::Turn, Some(error)) => Reply::events(self.give_up(format!("Codex couldn't start the turn: {error}"))),
            (Asked::Turn, None) => {
                self.name_turn(result["turn"]["id"].as_str());
                Reply { send: self.interrupt_if_stopping(), ..Reply::default() }
            }
            (Asked::Other, _) => Reply::default(),
        }
    }

    /// Codex said which turn runs.
    fn name_turn(&mut self, named: Option<&str>) {
        if let (Turn::Running { id, .. }, Some(named)) = (&mut self.turn, named) {
            *id = Some(named.to_string());
        }
    }

    /// Interrupt the running turn if the user asked to stop it and Codex has said which it is.
    fn interrupt_if_stopping(&mut self) -> Vec<Value> {
        let Turn::Running { id: Some(turn), stop } = &mut self.turn else { return Vec::new() };
        let Some(thread) = self.thread.clone().filter(|_| *stop) else { return Vec::new() };
        *stop = false;
        let turn = turn.clone();
        vec![self.request("turn/interrupt", json!({ "threadId": thread, "turnId": turn }), Asked::Other)]
    }

    /// One of Codex's own requests: for permission, mostly.
    fn asked_by_codex(&mut self, id: &Value, method: &str, params: &Value) -> Reply {
        let request_id = cli::id_text(id);
        let item = params["itemId"].as_str().and_then(|item| self.calls.get(item)).cloned();
        let (tool_name, input, approval) = match method {
            "item/commandExecution/requestApproval" => {
                let mut input = item.map(|(_, input)| input).unwrap_or_else(|| json!({}));
                if let Some(command) = params["command"].as_str() {
                    input["command"] = json!(tools::script_of(command).unwrap_or_else(|| command.to_string()));
                }
                if ["additionalPermissions", "networkApprovalContext"].iter().any(|more| !params[more].is_null()) {
                    input["reason"] = json!("It asks for more access than its sandbox gives.");
                }
                if let Some(reason) = params["reason"].as_str() {
                    input["reason"] = json!(reason);
                }
                ("Bash".to_string(), input, Approval::Decision(id.clone()))
            }
            "item/fileChange/requestApproval" => {
                if self.setup.read_only {
                    return Reply::send(json!({ "jsonrpc": "2.0", "id": id, "result": { "decision": "decline" } }));
                }
                let (name, input) = item.unwrap_or_else(|| ("Edit".into(), json!({})));
                (name, input, Approval::Decision(id.clone()))
            }
            "item/permissions/requestApproval" => {
                let input = json!({ "reason": params["reason"], "permissions": params["permissions"] });
                ("Permissions".to_string(), input, Approval::Permissions { id: id.clone(), asked: params["permissions"].clone() })
            }
            "mcpServer/elicitation/request" if params["_meta"]["codex_approval_kind"] == "mcp_tool_call" => {
                let tool = params["_meta"]["tool_name"].as_str().unwrap_or_default();
                let tool = tool.strip_prefix(&format!("mcp__{}__", crate::hub::SERVER_NAME)).unwrap_or(tool);
                let input = if params["_meta"]["tool_params"].is_object() { params["_meta"]["tool_params"].clone() } else { json!({}) };
                (tool_name(params["serverName"].as_str().unwrap_or_default(), tool), input, Approval::ToolCall(id.clone()))
            }
            // Forms and links from MCP servers have no place in Vixen yet.
            "mcpServer/elicitation/request" => return Reply::send(json!({ "jsonrpc": "2.0", "id": id, "result": { "action": "decline", "content": null, "_meta": null } })),
            _ => return Reply::send(cli::not_handled(id, method)),
        };
        self.approvals.insert(request_id.clone(), approval);
        if self.is_subagents(params) {
            self.from_subagents.insert(request_id.clone());
        }
        Reply::events(vec![Event::PermissionRequest { request_id, tool_name, input }])
    }

    /// The answer to a permission request, allowed or not.
    fn decide(&mut self, request_id: &str, allow: bool) -> Vec<Value> {
        self.from_subagents.remove(request_id);
        let Some(approval) = self.approvals.remove(request_id) else { return Vec::new() };
        let (id, result) = match approval {
            Approval::Decision(id) => (id, json!({ "decision": if allow { "accept" } else { "decline" } })),
            Approval::Permissions { id, asked } => {
                let granted: Map<String, Value> = if allow {
                    asked.as_object().into_iter().flatten().filter(|(_, value)| !value.is_null()).map(|(key, value)| (key.clone(), value.clone())).collect()
                } else {
                    Map::new()
                };
                (id, json!({ "permissions": granted, "scope": "turn" }))
            }
            Approval::ToolCall(id) => {
                (id, if allow { json!({ "action": "accept", "content": {}, "_meta": null }) } else { json!({ "action": "decline", "content": null, "_meta": null }) })
            }
        };
        vec![json!({ "jsonrpc": "2.0", "id": id, "result": result })]
    }

    /// Whether `params` are about the thread of a subagent Codex started, not the agent's own.
    fn is_subagents(&self, params: &Value) -> bool {
        self.opened && params["threadId"].as_str().is_some_and(|thread| Some(thread) != self.thread.as_deref())
    }

    /// What Codex says of a subagent's thread. Its turns, words and errors aren't the agent's: only
    /// what it used counts, and what it does is kept for when it asks permission.
    fn heard_of_subagent(&mut self, method: &str, params: &Value) {
        match method {
            "item/started" => {
                self.item_started(&params["item"]);
            }
            "thread/tokenUsage/updated" => self.count(params),
            _ => {}
        }
    }

    fn notified(&mut self, method: &str, params: &Value) -> Reply {
        if self.is_subagents(params) {
            self.heard_of_subagent(method, params);
            return Reply::default();
        }
        match method {
            "turn/started" => {
                self.name_turn(params["turn"]["id"].as_str());
                Reply { send: self.interrupt_if_stopping(), ..Reply::default() }
            }
            "item/started" => Reply::events(self.item_started(&params["item"])),
            "item/agentMessage/delta" => {
                Reply::events(params["delta"].as_str().filter(|delta| !delta.is_empty()).map(|delta| vec![Event::TextDelta(delta.to_string())]).unwrap_or_default())
            }
            // The model's reasoning, as the summary Codex shows of it (or the raw text, for
            // models that give it); the whole of it comes as a `reasoning` item.
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                Reply::events(params["delta"].as_str().filter(|delta| !delta.is_empty()).map(|delta| vec![Event::ThinkingDelta(delta.to_string())]).unwrap_or_default())
            }
            "item/reasoning/summaryPartAdded" if params["summaryIndex"].as_u64().unwrap_or(0) > 0 => Reply::events(vec![Event::ThinkingDelta("\n\n".into())]),
            "item/completed" => Reply::events(self.item_completed(&params["item"])),
            "thread/tokenUsage/updated" => {
                self.count(params);
                Reply::events(context(&params["tokenUsage"], self.setup.compact_at).into_iter().collect())
            }
            "account/rateLimits/updated" => Reply::events(plan_usage(&params["rateLimits"]).into_iter().collect()),
            "error" if params["willRetry"] != true => {
                self.told_error = true;
                Reply::events(vec![Event::Notice { text: error_text(&params["error"]), is_error: true }])
            }
            "turn/completed" => self.turn_completed(&params["turn"]),
            _ => Reply::default(),
        }
    }

    fn item_started(&mut self, item: &Value) -> Vec<Event> {
        if item["type"] == "reasoning" {
            // A thought begins, though its text may stay hidden.
            return vec![Event::ThinkingDelta(String::new())];
        }
        if item["type"] == "contextCompaction" {
            return vec![Event::Compacting(true)];
        }
        let (Some(id), Some((name, input))) = (item["id"].as_str(), tool_call(item)) else { return Vec::new() };
        self.calls.insert(id.to_string(), (name.clone(), input.clone()));
        vec![Event::ToolUse { id: id.to_string(), name, input }]
    }

    fn item_completed(&mut self, item: &Value) -> Vec<Event> {
        if item["type"] == "reasoning" {
            return vec![Event::Thinking(reasoning(item))];
        }
        if item["type"] == "agentMessage" {
            let text = item["text"].as_str().unwrap_or_default();
            if text.trim().is_empty() {
                return Vec::new();
            }
            self.last_text = text.to_string();
            return vec![Event::Text(text.to_string())];
        }
        if item["type"] == "contextCompaction" {
            return vec![Event::Compacted];
        }
        let Some((output, is_error)) = tool_result(item) else { return Vec::new() };
        let id = item["id"].as_str().unwrap_or_default().to_string();
        // A call Codex didn't announce still shows, with its result.
        let mut events = if self.calls.contains_key(&id) { Vec::new() } else { self.item_started(item) };
        events.push(Event::ToolResult { tool_use_id: id, output: truncate(&output), is_error });
        events
    }

    /// Add what the latest requests used to the turn's count. Codex reports the thread's
    /// totals; the first report after a resume counts only its own request.
    fn count(&mut self, params: &Value) {
        let usage = &params["tokenUsage"];
        let total = tokens(&usage["total"]);
        let thread = params["threadId"].as_str().unwrap_or_default().to_string();
        let before = self.counted.insert(thread, total).unwrap_or_else(|| minus(total, tokens(&usage["last"])));
        self.turn_tokens += minus(total, before);
    }

    fn turn_completed(&mut self, turn: &Value) -> Reply {
        let status = turn["status"].as_str().unwrap_or("completed");
        // The turn's id is where a fork made before the next message cuts the thread.
        let mut events: Vec<Event> = turn["id"].as_str().map(|id| Event::Message { id: id.to_string() }).into_iter().collect();
        if status == "failed"
            && !self.told_error
            && let Some(error) = turn.get("error").filter(|error| !error.is_null())
        {
            events.push(Event::Notice { text: error_text(error), is_error: true });
        }
        let (tokens, summary) = (std::mem::take(&mut self.turn_tokens), std::mem::take(&mut self.last_text));
        self.turn = Turn::Free;
        self.told_error = false;
        // Codex drops what the turn asked once it ends, as when it's interrupted. Not what a subagent
        // asked, which can't be answered any more either: that's refused, or it would wait for ever.
        let mut send: Vec<Value> = std::mem::take(&mut self.from_subagents).iter().flat_map(|asked| self.decide(asked, false)).collect();
        self.approvals.clear();
        // Messages sent during the turn start the next one.
        let next = self.start_turn();
        let goes_on = !next.is_empty();
        send.extend(next);
        events.push(Event::TurnEnded { is_error: status != "completed", cost_usd: 0.0, tokens, duration_ms: turn["durationMs"].as_u64().unwrap_or(0), summary, goes_on });
        Reply { send, events, ..Reply::default() }
    }
}

impl Protocol for Codex {
    fn open(&mut self) -> Vec<Value> {
        let client = json!({ "name": "vixen", "title": "Vixen", "version": env!("CARGO_PKG_VERSION") });
        vec![self.request("initialize", json!({ "clientInfo": client, "capabilities": { "experimentalApi": false, "requestAttestation": false } }), Asked::Initialize)]
    }

    fn input(&mut self, input: Input) -> Reply {
        let send = match input {
            Input::User(message) => {
                self.waiting.push(message);
                self.start_turn()
            }
            // Codex takes no instructions for it; the user heard so before it came this far.
            Input::Compact { .. } => {
                self.compact = true;
                self.start_turn()
            }
            Input::Permission { request_id, allow, .. } => self.decide(&request_id, allow),
            // Plans are answered on Vixen's hub; Codex only asked to call it.
            Input::ApprovePlan { request_id, .. } => self.decide(&request_id, true),
            // Codex can't be told why; it hears that the call was declined.
            Input::Refuse { request_id, .. } => self.decide(&request_id, false),
            // Stopped before Codex was ready for what waits: it doesn't go once it is.
            Input::Interrupt if !self.opened && (self.compact || !self.waiting.is_empty()) => {
                self.compact = false;
                self.waiting.clear();
                return Reply::events(cli::stopped_before_start());
            }
            Input::Interrupt => {
                if let Turn::Running { stop, .. } = &mut self.turn {
                    *stop = true;
                }
                self.interrupt_if_stopping()
            }
        };
        Reply { send, ..Reply::default() }
    }

    fn read(&mut self, message: &Value) -> Reply {
        match (message.get("id").filter(|id| !id.is_null()), message["method"].as_str()) {
            (Some(id), Some(method)) => self.asked_by_codex(&id.clone(), method, &message["params"]),
            (Some(id), None) => self.answer(&id.clone(), message),
            (None, Some(method)) => self.notified(method, &message["params"]),
            (None, None) => Reply::default(),
        }
    }
}

/// The MCP server `vixen` for one thread, as config overrides: the user's own config.toml is
/// left as it is. The tools in `mcp.allowed` run without asking; the others ask Vixen, which
/// refuses those the project's rules deny, as the hub does when one is called anyway.
fn mcp_config(mcp: &McpAccess) -> Map<String, Value> {
    let server = format!("mcp_servers.{}", crate::hub::SERVER_NAME);
    let mut config = Map::new();
    config.insert(format!("{server}.url"), json!(mcp.url));
    config.insert(format!("{server}.bearer_token_env_var"), json!(TOKEN_VARIABLE));
    config.insert(format!("{server}.default_tools_approval_mode"), json!("prompt"));
    config.insert(format!("{server}.tool_timeout_sec"), json!(TOOL_TIMEOUT_SECONDS));
    for tool in &mcp.allowed {
        config.insert(format!("{server}.tools.{tool}.approval_mode"), json!("approve"));
    }
    config
}

/// A reasoning item's text: its summary, or its raw text when there is no summary. Empty
/// when the model kept its reasoning hidden.
fn reasoning(item: &Value) -> String {
    let parts = |key: &str| -> Vec<String> {
        item[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|part| !part.is_empty()).map(str::to_string).collect()
    };
    let summary = parts("summary");
    if summary.is_empty() { parts("content") } else { summary }.join("\n\n")
}

/// A message as Codex's turn input: its text, then its images from where Vixen saved them.
fn user_input(message: &Message) -> Vec<Value> {
    let mut input = vec![json!({ "type": "text", "text": message.text, "text_elements": [] })];
    input.extend(message.images.iter().map(|image| json!({ "type": "localImage", "path": image.path })));
    input
}

/// A tool of an MCP server, by the name Vixen shows: Vixen's own by their own names.
fn tool_name(server: &str, tool: &str) -> String {
    if server == crate::hub::SERVER_NAME { tool.to_string() } else { format!("mcp__{server}__{tool}") }
}

/// A Codex item that is a tool call, as Vixen names it (as Claude Code's tools are named, so
/// summaries, rules and permission modes apply), and its input. None for other items.
fn tool_call(item: &Value) -> Option<(String, Value)> {
    match item["type"].as_str()? {
        "commandExecution" => {
            let command = item["command"].as_str().unwrap_or_default();
            Some(("Bash".into(), json!({ "command": tools::script_of(command).unwrap_or_else(|| command.to_string()) })))
        }
        "fileChange" => {
            let changes = item["changes"].as_array().cloned().unwrap_or_default();
            // Every file it touches, where one moves to too: the rules and the worktree check judge them all.
            let paths: Vec<&str> = changes.iter().flat_map(|change| [change["path"].as_str(), change["kind"]["move_path"].as_str()]).flatten().collect();
            let new_file = changes.len() == 1 && changes[0]["kind"]["type"] == "add";
            let input = json!({ "file_path": paths.first().copied().unwrap_or_default(), "paths": paths, "diff": changes.iter().filter_map(|change| change["diff"].as_str()).collect::<Vec<_>>().join("\n") });
            Some((if new_file { "Write" } else { "Edit" }.into(), input))
        }
        "mcpToolCall" => Some((tool_name(item["server"].as_str().unwrap_or_default(), item["tool"].as_str().unwrap_or_default()), item["arguments"].clone())),
        "webSearch" => Some(("WebSearch".into(), json!({ "query": item["query"].as_str().unwrap_or_default() }))),
        _ => None,
    }
}

/// What a finished tool call gave, and whether it failed. None for items that aren't calls.
fn tool_result(item: &Value) -> Option<(String, bool)> {
    let status = item["status"].as_str().unwrap_or("completed");
    let declined = status == "declined";
    match item["type"].as_str()? {
        "commandExecution" => {
            let output = item["aggregatedOutput"].as_str().unwrap_or_default().to_string();
            let failed = status != "completed" || item["exitCode"].as_i64().is_some_and(|code| code != 0);
            Some((if declined && output.is_empty() { "It didn't run: it wasn't allowed.".into() } else { output }, failed))
        }
        "fileChange" => {
            let paths: Vec<&str> = item["changes"].as_array().into_iter().flatten().filter_map(|change| change["path"].as_str()).collect();
            let output = match status {
                "completed" => format!("Changed {}.", paths.join(", ")),
                "declined" => "Nothing changed: it wasn't allowed.".into(),
                _ => "The change couldn't be made.".into(),
            };
            Some((output, status != "completed"))
        }
        "mcpToolCall" => {
            let error = item["error"]["message"].as_str();
            let text: Vec<&str> = item["result"]["content"].as_array().into_iter().flatten().filter_map(|block| block["text"].as_str()).collect();
            Some((error.map_or_else(|| text.join("\n"), str::to_string), status == "failed" || error.is_some()))
        }
        "webSearch" => Some(("Searched the web.".into(), false)),
        _ => None,
    }
}

/// An error Codex reported, for the user: why, and what to do when Codex isn't signed in.
fn error_text(error: &Value) -> String {
    if error["codexErrorInfo"] == "unauthorized" {
        return "Codex isn't signed in. Run `codex` once in a terminal to sign in, then try again.".into();
    }
    let message = error["message"].as_str().unwrap_or("Codex stopped with an error.").trim();
    match error["additionalDetails"].as_str().filter(|details| !details.trim().is_empty()) {
        Some(details) => format!("{message} {}", details.trim()),
        None => message.to_string(),
    }
}

/// Codex's token counts in Vixen's terms: its input includes what was read from the cache.
fn tokens(usage: &Value) -> Tokens {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    Tokens {
        input: count("inputTokens").saturating_sub(count("cachedInputTokens")),
        cache_read: count("cachedInputTokens"),
        cache_write: count("cacheWriteInputTokens"),
        output: count("outputTokens"),
    }
}

/// How long a session's window lasts, in minutes: five hours, give or take.
const SESSION_MINUTES: std::ops::RangeInclusive<i64> = 240..=360;
/// How long a week's window lasts, in minutes, give or take.
const WEEK_MINUTES: std::ops::RangeInclusive<i64> = 9_000..=11_000;
/// The id Codex gives the whole plan's limits; other ids are one model's own quota.
const WHOLE_PLAN: &str = "codex";

/// The plan's session and weekly limits in a `rateLimits` report, told apart by how long they
/// last: some plans have only one. None when it holds neither, as with an API key.
fn plan_usage(limits: &Value) -> Option<Event> {
    if limits["limitId"].as_str().is_some_and(|id| id != WHOLE_PLAN) {
        return None;
    }
    let window = |minutes: std::ops::RangeInclusive<i64>| {
        let found = [&limits["primary"], &limits["secondary"]].into_iter().find(|window| window["windowDurationMins"].as_i64().is_some_and(|length| minutes.contains(&length)))?;
        let utilization = (found["usedPercent"].as_f64()? / 100.0).clamp(0.0, 1.0);
        let status = if utilization >= 1.0 { "rejected" } else { "allowed" };
        Some(Window { utilization, resets_at: found["resetsAt"].as_i64()?, status: status.into(), reported_at: None })
    };
    let usage = Usage { session: window(SESSION_MINUTES), weekly: window(WEEK_MINUTES) };
    (usage.session.is_some() || usage.weekly.is_some()).then_some(Event::CodexUsage(usage))
}

/// How full the thread is after its latest request. Codex summarizes it at `compact_at`, or as
/// it nears the model's window when that is smaller.
fn context(usage: &Value, compact_at: u64) -> Option<Event> {
    let last = tokens(&usage["last"]);
    let used = last.prompt() + last.output;
    (used > 0).then(|| Event::Context(Context { used, limit: usage["modelContextWindow"].as_u64().filter(|window| *window > 0).map(|window| window.min(compact_at)) }))
}

fn minus(total: Tokens, before: Tokens) -> Tokens {
    Tokens {
        input: total.input.saturating_sub(before.input),
        cache_read: total.cache_read.saturating_sub(before.cache_read),
        cache_write: total.cache_write.saturating_sub(before.cache_write),
        output: total.output.saturating_sub(before.output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn setup() -> Setup {
        Setup {
            session: None,
            cwd: PathBuf::from("/w"),
            model: Some("gpt-6.2-sol".into()),
            effort: Some("high".into()),
            instructions: "You are running inside Vixen.".into(),
            permission_mode: "auto".into(),
            read_only: false,
            writable: vec![PathBuf::from("/repo/.git")],
            mcp: Some(McpAccess { url: "http://127.0.0.1:2580/mcp".into(), token: "secret".into(), allowed: vec!["mail_list".into()] }),
            fork: None,
            compact_at: 400_000,
            side: None,
            attachments: PathBuf::from("/data/attachments/a1"),
        }
    }

    fn line(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    /// A Codex that has said hello and started the thread `t1`.
    fn ready(setup: Setup) -> Codex {
        let mut codex = Codex::new(setup);
        codex.open();
        codex.read(&line(r#"{"id":1,"result":{"userAgent":"vixen/0.178.0","codexHome":"/h/.codex","platformFamily":"unix","platformOs":"macos"}}"#));
        codex.read(&line(r#"{"id":2,"result":{"thread":{"id":"t1","turns":[]},"model":"gpt-6.2-sol","cwd":"/w"}}"#));
        codex
    }

    // Recorded from `codex app-server` 0.178.0 and shaped by its schema.
    const COMMAND_STARTED: &str = r#"{"method":"item/started","params":{"item":{"type":"commandExecution","id":"call_1","command":"npm test","cwd":"/w","processId":null,"source":"agent","status":"inProgress","commandActions":[],"aggregatedOutput":null,"exitCode":null,"durationMs":null},"threadId":"t1","turnId":"u1","startedAtMs":1},"emittedAtMs":1}"#;
    const COMMAND_APPROVAL: &str = r#"{"id":0,"method":"item/commandExecution/requestApproval","params":{"kind":"command","threadId":"t1","turnId":"u1","itemId":"call_1","startedAtMs":1,"environmentId":null,"command":"npm test","cwd":"/w"}}"#;
    const COMMAND_DONE: &str = r#"{"method":"item/completed","params":{"item":{"type":"commandExecution","id":"call_1","command":"npm test","cwd":"/w","processId":null,"source":"agent","status":"completed","commandActions":[],"aggregatedOutput":"1 passed\n","exitCode":0,"durationMs":40},"threadId":"t1","turnId":"u1","completedAtMs":2}}"#;
    const PATCH_STARTED: &str = r#"{"method":"item/started","params":{"item":{"type":"fileChange","id":"call_2","changes":[{"path":"/w/a.txt","kind":{"type":"update","move_path":null},"diff":"-a\n+b"}],"status":"inProgress"},"threadId":"t1","turnId":"u1","startedAtMs":1}}"#;
    const PATCH_APPROVAL: &str = r#"{"id":1,"method":"item/fileChange/requestApproval","params":{"threadId":"t1","turnId":"u1","itemId":"call_2","startedAtMs":1}}"#;
    const MESSAGE_DELTA: &str = r#"{"method":"item/agentMessage/delta","params":{"threadId":"t1","turnId":"u1","itemId":"msg_1","delta":"All "}}"#;
    const MESSAGE_DONE: &str = r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"msg_1","text":"All tests pass.","phase":null,"moderation":null,"memoryCitation":null,"delivery":null,"questions":null},"threadId":"t1","turnId":"u1","completedAtMs":3}}"#;
    const USAGE: &str = r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"t1","turnId":"u1","tokenUsage":{"total":{"totalTokens":1600,"inputTokens":1500,"cachedInputTokens":1000,"cacheWriteInputTokens":0,"outputTokens":100,"reasoningOutputTokens":20},"last":{"totalTokens":1600,"inputTokens":1500,"cachedInputTokens":1000,"cacheWriteInputTokens":0,"outputTokens":100,"reasoningOutputTokens":20},"modelContextWindow":272000}}}"#;
    const TURN_DONE: &str =
        r#"{"method":"turn/completed","params":{"threadId":"t1","turn":{"id":"u1","items":[],"status":"completed","error":null,"startedAt":1,"completedAt":2,"durationMs":1234}}}"#;

    #[test]
    fn says_hello_then_starts_a_thread_with_vixens_instructions_tools_and_sandbox() {
        let mut codex = Codex::new(setup());
        let hello = codex.open();
        assert_eq!(hello[0]["method"], "initialize");
        assert_eq!(hello[0]["params"]["clientInfo"]["name"], "vixen");

        let reply = codex.read(&line(r#"{"id":1,"result":{"userAgent":"vixen/0.178.0"}}"#));
        assert_eq!(reply.send[0]["method"], "initialized");
        let start = &reply.send[1];
        assert_eq!(start["method"], "thread/start");
        assert_eq!(start["params"]["cwd"], "/w");
        assert_eq!(start["params"]["approvalPolicy"], "untrusted");
        assert_eq!(start["params"]["sandbox"], "workspace-write");
        assert_eq!(start["params"]["model"], "gpt-6.2-sol");
        assert_eq!(start["params"]["developerInstructions"], "You are running inside Vixen.");
        let config = &start["params"]["config"];
        assert_eq!(config["model_auto_compact_token_limit"], 400_000);
        assert_eq!(config["mcp_servers.vixen.url"], "http://127.0.0.1:2580/mcp");
        assert_eq!(config["mcp_servers.vixen.bearer_token_env_var"], TOKEN_VARIABLE);
        assert_eq!(config["mcp_servers.vixen.default_tools_approval_mode"], "prompt");
        assert_eq!(config["mcp_servers.vixen.tools.mail_list.approval_mode"], "approve");
        assert_eq!(config["mcp_servers.vixen.tool_timeout_sec"], 86_400.0, "a plan may wait a long while for the user");
        assert!(!start.to_string().contains("secret"), "the token goes in the environment, not the request");

        let reply = codex.read(&line(r#"{"id":2,"result":{"thread":{"id":"t1"},"model":"gpt-6.2-sol"}}"#));
        assert_eq!(reply.events, [Event::Init { session_id: "t1".into(), model: Some("gpt-6.2-sol".into()) }]);
    }

    #[test]
    fn a_message_sent_before_the_thread_is_ready_waits_for_it_then_starts_a_turn() {
        let mut codex = Codex::new(setup());
        codex.open();
        assert!(codex.input(Input::User("Fix the tests".to_string().into())).send.is_empty(), "nothing to start a turn in yet");
        codex.read(&line(r#"{"id":1,"result":{}}"#));
        let reply = codex.read(&line(r#"{"id":2,"result":{"thread":{"id":"t1"},"model":"m"}}"#));
        let turn = &reply.send[0];
        assert_eq!(turn["method"], "turn/start");
        assert_eq!(turn["params"]["threadId"], "t1");
        assert_eq!(turn["params"]["input"][0], json!({ "type": "text", "text": "Fix the tests", "text_elements": [] }));
        assert_eq!(turn["params"]["effort"], "high");
        assert_eq!(turn["params"]["sandboxPolicy"]["type"], "workspaceWrite");
        assert_eq!(turn["params"]["sandboxPolicy"]["writableRoots"], json!(["/repo/.git"]));
        assert_eq!(turn["params"]["sandboxPolicy"]["networkAccess"], true);
    }

    #[test]
    fn resumes_the_saved_thread_and_starts_afresh_if_codex_lost_it() {
        let mut codex = Codex::new(Setup { session: Some("t0".into()), ..setup() });
        codex.open();
        let reply = codex.read(&line(r#"{"id":1,"result":{}}"#));
        assert_eq!(reply.send[1]["method"], "thread/resume");
        assert_eq!(reply.send[1]["params"]["threadId"], "t0");
        let reply = codex.read(&line(r#"{"id":2,"error":{"code":-32600,"message":"no rollout found for thread id t0"}}"#));
        assert_eq!(reply.send[0]["method"], "thread/start");
        assert!(matches!(&reply.events[0], Event::Notice { is_error: false, .. }));
    }

    #[test]
    fn a_fork_copies_its_sources_thread_through_the_turn_it_was_forked_after_once() {
        let fork = Some(crate::agents::fork::SessionFork { after: Some("u3".into()) });
        let mut codex = Codex::new(Setup { session: Some("t0".into()), fork, ..setup() });
        codex.open();
        let reply = codex.read(&line(r#"{"id":1,"result":{}}"#));
        let forked = &reply.send[1];
        assert_eq!(forked["method"], "thread/fork");
        assert_eq!((forked["params"]["threadId"].as_str(), forked["params"]["lastTurnId"].as_str()), (Some("t0"), Some("u3")));
        assert_eq!(forked["params"]["sandbox"], "workspace-write", "the fork runs with its own settings");
        assert!(forked["params"]["config"]["mcp_servers.vixen.url"].is_string(), "and its own tools");
        let reply = codex.read(&line(r#"{"id":2,"result":{"thread":{"id":"t9"},"model":"m"}}"#));
        assert_eq!(reply.events, [Event::Init { session_id: "t9".into(), model: Some("m".into()) }], "the fork's own thread from now on");
        assert_eq!(codex.open_thread()["method"], "thread/resume", "it's copied only once");
    }

    #[test]
    fn streams_a_turns_text_commands_and_tokens_into_events() {
        let mut codex = ready(setup());
        codex.input(Input::User("Run the tests".to_string().into()));
        let events: Vec<Event> = [COMMAND_STARTED, COMMAND_DONE, MESSAGE_DELTA, MESSAGE_DONE, USAGE, TURN_DONE].iter().flat_map(|text| codex.read(&line(text)).events).collect();
        assert_eq!(
            events,
            [
                Event::ToolUse { id: "call_1".into(), name: "Bash".into(), input: json!({ "command": "npm test" }) },
                Event::ToolResult { tool_use_id: "call_1".into(), output: "1 passed\n".into(), is_error: false },
                Event::TextDelta("All ".into()),
                Event::Text("All tests pass.".into()),
                Event::Context(Context { used: 1600, limit: Some(272_000) }),
                Event::Message { id: "u1".into() },
                Event::TurnEnded {
                    is_error: false,
                    cost_usd: 0.0,
                    tokens: Tokens { input: 500, cache_read: 1000, cache_write: 0, output: 100 },
                    duration_ms: 1234,
                    summary: "All tests pass.".into(),
                    goes_on: false,
                },
            ]
        );
    }

    #[test]
    fn the_plans_windows_are_told_apart_by_length_and_a_models_own_quota_is_left_out() {
        let window = |percent: f64, minutes: Value, resets_at: Value| json!({ "usedPercent": percent, "windowDurationMins": minutes, "resetsAt": resets_at });
        let read = |limits: Value| ready(setup()).read(&json!({ "method": "account/rateLimits/updated", "params": { "rateLimits": limits } })).events;
        let known = |utilization: f64, resets_at: i64, status: &str| Some(Window { utilization, resets_at, status: status.into(), reported_at: None });

        let both = json!({ "limitId": "codex", "primary": window(25.0, json!(300), json!(100)), "secondary": window(100.0, json!(10080), json!(900)) });
        assert_eq!(read(both), [Event::CodexUsage(Usage { session: known(0.25, 100, "allowed"), weekly: known(1.0, 900, "rejected") })]);
        // Some plans have only a week, which then comes first.
        let week = json!({ "limitId": null, "primary": window(50.0, json!(10080), json!(900)), "secondary": null });
        assert_eq!(read(week), [Event::CodexUsage(Usage { session: None, weekly: known(0.5, 900, "allowed") })]);

        assert!(read(json!({ "limitId": "codex_other", "primary": window(90.0, json!(300), json!(100)) })).is_empty());
        assert!(read(json!({ "primary": window(90.0, json!(43200), json!(100)), "secondary": window(90.0, json!(300), json!(null)) })).is_empty(), "a month, and no reset");
        assert!(read(json!({ "primary": null, "secondary": null })).is_empty(), "an API key has no plan");
    }

    #[test]
    fn a_thread_is_full_at_the_picked_length_or_the_models_window_whichever_is_smaller() {
        let usage = |window: u64| json!({ "last": { "inputTokens": 1000, "outputTokens": 10 }, "modelContextWindow": window });
        assert_eq!(context(&usage(1_000_000), 400_000), Some(Event::Context(Context { used: 1010, limit: Some(400_000) })));
        assert_eq!(context(&usage(272_000), 400_000), Some(Event::Context(Context { used: 1010, limit: Some(272_000) })));
    }

    #[test]
    fn says_when_codex_summarized_the_thread() {
        let mut codex = ready(setup());
        let begun = codex.read(&line(r#"{"method":"item/started","params":{"item":{"type":"contextCompaction","id":"c1"},"threadId":"t1","turnId":"u1"}}"#));
        assert_eq!(begun.events, [Event::Compacting(true)]);
        let reply = codex.read(&line(r#"{"method":"item/completed","params":{"item":{"type":"contextCompaction","id":"c1"},"threadId":"t1","turnId":"u1"}}"#));
        assert_eq!(reply.events, [Event::Compacted]);
    }

    #[test]
    fn a_turn_counts_only_its_own_tokens_after_a_resume() {
        let mut codex = ready(setup());
        // The thread used 10,000 tokens before; the first report adds only the latest request.
        codex.count(&json!({ "tokenUsage": { "total": { "inputTokens": 10_000, "outputTokens": 900 }, "last": { "inputTokens": 1000, "outputTokens": 100 } } }));
        codex.count(&json!({ "tokenUsage": { "total": { "inputTokens": 12_000, "outputTokens": 1000 }, "last": { "inputTokens": 2000, "outputTokens": 100 } } }));
        assert_eq!(codex.turn_tokens, Tokens { input: 3000, cache_read: 0, cache_write: 0, output: 200 });
    }

    #[test]
    fn asks_vixen_about_commands_and_file_changes_and_answers_as_decided() {
        let mut codex = ready(setup());
        codex.input(Input::User("Go".to_string().into()));
        codex.read(&line(COMMAND_STARTED));
        let reply = codex.read(&line(COMMAND_APPROVAL));
        assert_eq!(reply.events, [Event::PermissionRequest { request_id: "0".into(), tool_name: "Bash".into(), input: json!({ "command": "npm test" }) }]);
        let answer = codex.input(Input::Permission { request_id: "0".into(), allow: true, input: json!({}) }).send;
        assert_eq!(answer, [json!({ "jsonrpc": "2.0", "id": 0, "result": { "decision": "accept" } })]);

        codex.read(&line(PATCH_STARTED));
        let reply = codex.read(&line(PATCH_APPROVAL));
        let Event::PermissionRequest { tool_name, input, .. } = &reply.events[0] else { panic!("{reply:?}") };
        assert_eq!((tool_name.as_str(), input["file_path"].as_str()), ("Edit", Some("/w/a.txt")), "the change's file, so rules and the worktree check apply");
        let answer = codex.input(Input::Refuse { request_id: "1".into(), message: "Never".into() }).send;
        assert_eq!(answer[0]["result"]["decision"], "decline");
        assert!(codex.input(Input::Permission { request_id: "1".into(), allow: true, input: json!({}) }).send.is_empty(), "a request is answered once");
    }

    #[test]
    fn a_change_to_several_files_names_every_file_and_where_one_moves_to() {
        let item = json!({ "type": "fileChange", "id": "c", "changes": [
            { "path": "/w/a.rs", "kind": { "type": "update", "move_path": "/w/b.rs" }, "diff": "" },
            { "path": "/w/.env", "kind": { "type": "delete" }, "diff": "" },
        ] });
        let (name, input) = tool_call(&item).unwrap();
        assert_eq!((name.as_str(), input["file_path"].as_str()), ("Edit", Some("/w/a.rs")));
        assert_eq!(input["paths"], json!(["/w/a.rs", "/w/b.rs", "/w/.env"]));
    }

    #[test]
    fn a_reviewers_file_changes_are_declined_and_its_sandbox_is_read_only() {
        let mut codex = ready(Setup { read_only: true, ..setup() });
        assert_eq!(codex.open_thread()["params"]["sandbox"], "read-only");
        codex.read(&line(PATCH_STARTED));
        let reply = codex.read(&line(PATCH_APPROVAL));
        assert!(reply.events.is_empty(), "the user isn't asked");
        assert_eq!(reply.send[0]["result"]["decision"], "decline");
    }

    #[test]
    fn allow_all_runs_outside_codexs_sandbox_but_still_asks_vixen() {
        let codex = Codex::new(Setup { permission_mode: "allowAll".into(), ..setup() });
        assert_eq!(codex.sandbox_mode(), "danger-full-access");
        assert_eq!(codex.sandbox_policy(), json!({ "type": "dangerFullAccess" }));
    }

    #[test]
    fn mcp_tool_calls_show_by_vixens_names_and_their_approvals_come_as_elicitations() {
        let mut codex = ready(setup());
        let started = r#"{"method":"item/started","params":{"item":{"type":"mcpToolCall","id":"call_3","server":"vixen","tool":"mail_clear","status":"inProgress","arguments":{"inbox":"shop"},"result":null,"error":null},"threadId":"t1","turnId":"u1","startedAtMs":1}}"#;
        assert_eq!(codex.read(&line(started)).events, [Event::ToolUse { id: "call_3".into(), name: "mail_clear".into(), input: json!({ "inbox": "shop" }) }]);
        let asked = r#"{"id":"e1","method":"mcpServer/elicitation/request","params":{"threadId":"t1","turnId":"u1","serverName":"vixen","environmentId":null,"mode":"form","message":"Allow mail_clear?","requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":"mail_clear","tool_params":{"inbox":"shop"}}}}"#;
        assert_eq!(codex.read(&line(asked)).events, [Event::PermissionRequest { request_id: "e1".into(), tool_name: "mail_clear".into(), input: json!({ "inbox": "shop" }) }]);
        let answer = codex.input(Input::Permission { request_id: "e1".into(), allow: true, input: json!({}) }).send;
        assert_eq!(answer[0]["result"]["action"], "accept");

        let done = r#"{"method":"item/completed","params":{"item":{"type":"mcpToolCall","id":"call_3","server":"vixen","tool":"mail_clear","status":"completed","arguments":{},"result":{"content":[{"type":"text","text":"Cleared 3 mails."}],"structuredContent":null,"_meta":null},"error":null},"threadId":"t1","turnId":"u1","completedAtMs":2}}"#;
        assert_eq!(codex.read(&line(done)).events, [Event::ToolResult { tool_use_id: "call_3".into(), output: "Cleared 3 mails.".into(), is_error: false }]);

        let form = r#"{"id":"e2","method":"mcpServer/elicitation/request","params":{"threadId":"t1","turnId":null,"serverName":"github","mode":"url","message":"Sign in","url":"https://example.com","elicitationId":"x","_meta":null}}"#;
        assert_eq!(codex.read(&line(form)).send[0]["result"]["action"], "decline", "a form Vixen can't show is declined");
    }

    #[test]
    fn stopping_interrupts_the_running_turn_even_before_codex_named_it() {
        let mut codex = ready(setup());
        assert!(codex.input(Input::Interrupt).send.is_empty(), "nothing runs");
        let start = codex.input(Input::User("Go".to_string().into())).send;
        assert!(codex.input(Input::Interrupt).send.is_empty(), "the turn has no id yet");
        let started = json!({ "id": start[0]["id"], "result": { "turn": { "id": "u7", "status": "inProgress", "items": [] } } });
        let reply = codex.read(&started);
        assert_eq!(reply.send[0]["method"], "turn/interrupt");
        assert_eq!(reply.send[0]["params"], json!({ "threadId": "t1", "turnId": "u7" }));
        let ended = codex.read(&line(r#"{"method":"turn/completed","params":{"threadId":"t1","turn":{"id":"u7","items":[],"status":"interrupted","error":null,"durationMs":5}}}"#));
        assert!(matches!(ended.events.last(), Some(Event::TurnEnded { is_error: true, .. })));
    }

    #[test]
    fn what_a_turn_asked_goes_unanswered_once_it_ended() {
        let mut codex = ready(setup());
        codex.input(Input::User("Go".to_string().into()));
        codex.read(&line(COMMAND_STARTED));
        assert_eq!(codex.read(&line(COMMAND_APPROVAL)).events.len(), 1);
        codex.read(&line(r#"{"method":"turn/completed","params":{"threadId":"t1","turn":{"id":"u1","items":[],"status":"interrupted","error":null,"durationMs":5}}}"#));
        assert!(codex.input(Input::Permission { request_id: "0".into(), allow: true, input: json!({}) }).send.is_empty(), "Codex no longer waits for it");
    }

    #[test]
    fn a_subagents_turn_isnt_the_agents_own() {
        let mut codex = ready(setup());
        codex.input(Input::User("Go".to_string().into()));
        codex.read(&line(r#"{"method":"turn/started","params":{"threadId":"t1","turn":{"id":"u1"}}}"#));
        let of_child = |text: &str| line(&text.replace(r#""threadId":"t1""#, r#""threadId":"t2""#).replace("call_1", "call_9"));
        for quiet in [r#"{"method":"turn/started","params":{"threadId":"t1","turn":{"id":"u9"}}}"#, COMMAND_STARTED, MESSAGE_DELTA, MESSAGE_DONE, USAGE, TURN_DONE] {
            assert_eq!(codex.read(&of_child(quiet)), Reply::default(), "{quiet}");
        }
        assert_eq!(codex.input(Input::Interrupt).send[0]["params"], json!({ "threadId": "t1", "turnId": "u1" }), "stopping stops the agent's turn");

        // What it asks permission for, the user still decides; once the turn is over nobody can.
        let asked = codex.read(&of_child(COMMAND_APPROVAL)).events;
        assert!(matches!(&asked[..], [Event::PermissionRequest { input, .. }] if input["command"] == "npm test"), "{asked:?}");
        let ended = codex.read(&line(TURN_DONE));
        assert_eq!(ended.send, [json!({ "jsonrpc": "2.0", "id": 0, "result": { "decision": "decline" } })]);
        assert!(matches!(ended.events.last(), Some(Event::TurnEnded { goes_on: false, tokens, .. }) if tokens.output == 100), "what it used counts: {:?}", ended.events);
    }

    #[test]
    fn a_command_is_shown_and_judged_without_the_shell_codex_runs_it_in() {
        let mut codex = ready(setup());
        codex.input(Input::User("Go".to_string().into()));
        let wrapped = COMMAND_APPROVAL.replace("npm test", "/bin/zsh -lc 'git status'");
        let asked = codex.read(&line(&wrapped)).events;
        assert!(matches!(&asked[..], [Event::PermissionRequest { input, .. }] if input["command"] == "git status" && input["reason"].is_null()), "{asked:?}");
    }

    #[test]
    fn a_message_sent_during_a_turn_starts_the_next_one() {
        let mut codex = ready(setup());
        assert_eq!(codex.input(Input::User("First".to_string().into())).send.len(), 1);
        assert!(codex.input(Input::User("Second".to_string().into())).send.is_empty(), "it waits for the turn to end");
        let reply = codex.read(&line(TURN_DONE));
        assert_eq!(reply.send[0]["method"], "turn/start");
        assert_eq!(reply.send[0]["params"]["input"][0]["text"], "Second");
        assert!(matches!(reply.events.last(), Some(Event::TurnEnded { goes_on: true, .. })), "the agent isn't done: {:?}", reply.events);
        assert!(matches!(codex.read(&line(TURN_DONE)).events.last(), Some(Event::TurnEnded { goes_on: false, .. })));
    }

    #[test]
    fn compacting_is_a_turn_that_messages_wait_for() {
        let mut codex = Codex::new(setup());
        codex.open();
        assert!(codex.input(Input::Compact { instructions: String::new() }).send.is_empty(), "no thread to compact yet");
        codex.read(&line(r#"{"id":1,"result":{}}"#));
        let opened = codex.read(&line(r#"{"id":2,"result":{"thread":{"id":"t1"}}}"#));
        assert_eq!((&opened.send[0]["method"], &opened.send[0]["params"]), (&json!("thread/compact/start"), &json!({ "threadId": "t1" })));
        assert!(codex.input(Input::User("Go on".to_string().into())).send.is_empty(), "it waits");

        codex.read(&line(r#"{"id":3,"result":{}}"#));
        codex.read(&line(r#"{"method":"turn/started","params":{"threadId":"t1","turn":{"id":"u1"}}}"#));
        let done = codex.read(&line(r#"{"method":"item/completed","params":{"item":{"type":"contextCompaction","id":"c1"},"threadId":"t1","turnId":"u1"}}"#));
        assert_eq!(done.events, [Event::Compacted]);
        let next = codex.read(&line(TURN_DONE));
        assert_eq!(next.send[0]["method"], "turn/start");
        assert!(next.send[0].to_string().contains("Go on"));
    }

    #[test]
    fn a_compaction_can_be_stopped_and_a_refused_one_ends_its_turn() {
        let mut codex = ready(setup());
        codex.input(Input::Compact { instructions: String::new() });
        assert!(codex.input(Input::Interrupt).send.is_empty(), "the turn has no id yet");
        let started = codex.read(&line(r#"{"method":"turn/started","params":{"threadId":"t1","turn":{"id":"u1"}}}"#));
        assert_eq!(started.send[0]["method"], "turn/interrupt");

        let mut codex = ready(setup());
        codex.input(Input::Compact { instructions: String::new() });
        let refused = codex.read(&line(r#"{"id":3,"error":{"code":-32600,"message":"nothing to compact"}}"#));
        assert!(matches!(refused.events.last(), Some(Event::TurnEnded { is_error: true, .. })));
        assert_eq!(codex.input(Input::User("Go".to_string().into())).send[0]["method"], "turn/start", "the thread is free again");
    }

    #[test]
    fn a_failed_turn_says_why_once_and_a_missing_sign_in_says_what_to_do() {
        let mut codex = ready(setup());
        codex.input(Input::User("Go".to_string().into()));
        let error = codex.read(&line(r#"{"method":"error","params":{"error":{"message":"401 Unauthorized","codexErrorInfo":"unauthorized","additionalDetails":null},"willRetry":false,"threadId":"t1","turnId":"u1"}}"#));
        assert_eq!(error.events, [Event::Notice { text: "Codex isn't signed in. Run `codex` once in a terminal to sign in, then try again.".into(), is_error: true }]);
        let ended = codex.read(&line(r#"{"method":"turn/completed","params":{"threadId":"t1","turn":{"id":"u1","items":[],"status":"failed","error":{"message":"401 Unauthorized","codexErrorInfo":"unauthorized"},"durationMs":5}}}"#));
        assert!(!ended.events.iter().any(|event| matches!(event, Event::Notice { .. })), "not told twice: {:?}", ended.events);
        assert!(codex.read(&line(r#"{"method":"error","params":{"error":{"message":"Reconnecting"},"willRetry":true}}"#)).events.is_empty());
    }

    #[test]
    fn reasoning_streams_as_thinking_and_ends_as_the_whole_thought() {
        let mut codex = ready(setup());
        codex.input(Input::User("Go".to_string().into()));
        let lines = [
            r#"{"method":"item/started","params":{"item":{"type":"reasoning","id":"rs_1","summary":[],"content":[]},"threadId":"t1","turnId":"u1","startedAtMs":1}}"#,
            r#"{"method":"item/reasoning/summaryPartAdded","params":{"threadId":"t1","turnId":"u1","itemId":"rs_1","summaryIndex":0}}"#,
            r#"{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"t1","turnId":"u1","itemId":"rs_1","delta":"**Reading** the tests","summaryIndex":0}}"#,
            r#"{"method":"item/reasoning/summaryPartAdded","params":{"threadId":"t1","turnId":"u1","itemId":"rs_1","summaryIndex":1}}"#,
            r#"{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"t1","turnId":"u1","itemId":"rs_1","delta":"Then fixing","summaryIndex":1}}"#,
            r#"{"method":"item/completed","params":{"item":{"type":"reasoning","id":"rs_1","summary":["**Reading** the tests","Then fixing"],"content":[]},"threadId":"t1","turnId":"u1","completedAtMs":2}}"#,
        ];
        let events: Vec<Event> = lines.iter().flat_map(|text| codex.read(&line(text)).events).collect();
        assert_eq!(
            events,
            [
                Event::ThinkingDelta(String::new()),
                Event::ThinkingDelta("**Reading** the tests".into()),
                Event::ThinkingDelta("\n\n".into()),
                Event::ThinkingDelta("Then fixing".into()),
                Event::Thinking("**Reading** the tests\n\nThen fixing".into()),
            ]
        );
        let hidden = r#"{"method":"item/completed","params":{"item":{"type":"reasoning","id":"rs_2","summary":[],"content":[]},"threadId":"t1","turnId":"u1"}}"#;
        assert_eq!(codex.read(&line(hidden)).events, [Event::Thinking(String::new())], "a hidden thought still shows how long it took");
    }

    #[test]
    fn requests_vixen_cant_handle_are_answered_with_an_error() {
        let mut codex = ready(setup());
        let reply = codex.read(&line(r#"{"id":9,"method":"item/tool/requestUserInput","params":{}}"#));
        assert_eq!(reply.send[0]["error"]["code"], -32601);
    }
}

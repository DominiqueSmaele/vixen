//! Google's Gemini CLI as an agent runtime. Vixen runs `gemini --acp`, the Agent Client
//! Protocol (agentclientprotocol.com): JSON-RPC over stdio with an `initialize` handshake, a
//! session per agent (`session/new`, or `session/load` by the session id saved as the
//! agent's), a `session/prompt` per message, `session/cancel` to stop, and `session/update`
//! notifications for the text, thoughts and tool calls of each prompt. Gemini asks before it runs
//! something with `session/request_permission`, which becomes Vixen's permission card.
//!
//! Vixen's permission modes reach Gemini like this. Gemini stays in its `default` approval
//! mode, so it asks about every edit, shell command and MCP tool, and only reads and searches
//! on its own; Vixen then answers by the agent's mode and the project's rules
//! (`answer_while_looking`), so Never allow rules hold in every mode:
//! - Auto: edits run, commands run unless they look risky.
//! - Accept edits: edits run, commands ask the user.
//! - Ask first: every edit and command asks the user.
//! - Allow all: everything runs.
//!
//! Gemini's own sandbox stays off, as Claude Code's does: edits outside the worktree are
//! refused when they're asked about. A reviewer's edits, deletions and moves are refused
//! without asking.
//!
//! ACP has no system prompt, so Vixen's instructions lead the first prompt of a new session.

use super::cli::{self, GEMINI, Launching, Protocol, Reply, Setup};
use super::cli_updates::Lease;
use super::stream::{Context, Event, Tokens, truncate};
use super::{AgentManager, Runtime};
use crate::engine::{Input, Message};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// What an agent says when Gemini isn't signed in.
const SIGN_IN: &str = "Gemini isn't signed in. Run `gemini` once in a terminal to sign in, then try again.";
/// ACP's error code for a client that has to sign in first.
const AUTH_REQUIRED: i64 = -32000;

impl AgentManager {
    /// Run the agent in Gemini CLI's ACP mode.
    pub(super) fn start_gemini(self: &Arc<Self>, id: &str, setup: Setup, lease: Lease) -> Result<(), String> {
        let path = self.cli_path(GEMINI.program).ok_or_else(|| GEMINI.missing())?;
        // Vixen's worktrees are the user's own projects: no need to ask Gemini to trust each.
        let mut args = vec!["--acp".to_string(), "--skip-trust".to_string()];
        if let Some(model) = &setup.model {
            args.extend(["--model".to_string(), model.clone()]);
        }
        // Its file tools only reach the folders they're given, and only ones that exist when it
        // starts: a file may be attached later. It asks before it writes in one, and Vixen
        // refuses what's outside the worktree.
        std::fs::create_dir_all(&setup.attachments).map_err(|e| format!("Couldn't make the folder for attached files, {}: {e}", setup.attachments.display()))?;
        for folder in setup.side.iter().chain([&setup.attachments]) {
            args.extend(["--include-directories".to_string(), folder.display().to_string()]);
        }
        let launching =
            Launching { cli: GEMINI, path, args, env: Vec::new(), cwd: setup.cwd.clone(), permission_mode: setup.permission_mode.clone(), side: setup.side.clone(), lease };
        self.update(id, |saved| saved.agent.session_runtime = Some(Runtime::Gemini))?;
        self.start_cli(id, launching, Box::new(Gemini::new(setup)))
    }
}

/// What a request Vixen sent was for, to know what its answer means.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asked {
    Initialize,
    Session { loading: bool },
    Prompt,
}

/// Where the agent's session stands.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Session {
    /// Not ready yet: messages wait.
    Opening,
    /// Gemini replays the saved conversation; its updates are the past, not news.
    Loading,
    /// Prompts can be sent.
    Ready,
}

/// One Gemini agent's side of the conversation with `gemini --acp`.
pub(super) struct Gemini {
    setup: Setup,
    next_id: u64,
    asked: HashMap<u64, Asked>,
    session_id: Option<String>,
    session: Session,
    /// Vixen's instructions were given in this session.
    introduced: bool,
    /// The prompt running now carries those instructions.
    introducing: bool,
    /// When the prompt running now was sent; None when none runs.
    prompting: Option<Instant>,
    /// Messages that wait for the session, or for the prompt before them to end.
    waiting: Vec<Message>,
    /// Requests for permission waiting on Vixen or the user: Gemini's request id and options,
    /// by Vixen's request id.
    approvals: HashMap<String, (Value, Value)>,
    /// Tool calls by id, as shown: the name and input their permission is asked by.
    calls: HashMap<String, (String, Value)>,
    /// The reply being written, shown piece by piece until a tool call or the end.
    text: String,
    /// The thought being written, until something else comes; None when Gemini isn't thinking.
    thought: Option<String>,
    /// The prompt's last reply, its summary.
    last_text: String,
}

impl Gemini {
    pub fn new(setup: Setup) -> Self {
        Self {
            session_id: setup.session.clone(),
            setup,
            next_id: 1,
            asked: HashMap::new(),
            session: Session::Opening,
            introduced: false,
            introducing: false,
            prompting: None,
            waiting: Vec::new(),
            approvals: HashMap::new(),
            calls: HashMap::new(),
            text: String::new(),
            thought: None,
            last_text: String::new(),
        }
    }

    fn request(&mut self, method: &str, params: Value, asked: Asked) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.asked.insert(id, asked);
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    /// Vixen's MCP server, with the agent's token, for each session. ACP has no field for how
    /// long Gemini waits on a call, so a plan handed over with `ExitPlanMode` waits Gemini's
    /// ten minutes; an answer after that reaches the agent as a new message.
    fn mcp_servers(&self) -> Value {
        let servers: Vec<Value> = self
            .setup
            .mcp
            .iter()
            .map(|mcp| json!({ "type": "http", "name": crate::hub::SERVER_NAME, "url": mcp.url, "headers": [{ "name": "Authorization", "value": format!("Bearer {}", mcp.token) }] }))
            .collect();
        json!(servers)
    }

    /// Open the agent's session: the saved one again, or a new one.
    fn open_session(&mut self) -> Value {
        let mut params = json!({ "cwd": self.setup.cwd, "mcpServers": self.mcp_servers() });
        if let Some(session) = self.session_id.clone() {
            params["sessionId"] = json!(session);
            self.session = Session::Loading;
            self.request("session/load", params, Asked::Session { loading: true })
        } else {
            self.session = Session::Opening;
            self.request("session/new", params, Asked::Session { loading: false })
        }
    }

    /// Send the messages that wait as one prompt, if the session is free for one.
    fn start_prompt(&mut self) -> Vec<Value> {
        if self.prompting.is_some() || self.waiting.is_empty() || self.session != Session::Ready {
            return Vec::new();
        }
        let Some(session) = self.session_id.clone() else { return Vec::new() };
        let mut prompt = Vec::new();
        if !self.introduced {
            prompt.push(json!({ "type": "text", "text": self.setup.instructions }));
            self.introduced = true;
            self.introducing = true;
        }
        prompt.extend(std::mem::take(&mut self.waiting).iter().flat_map(prompt_blocks));
        self.prompting = Some(Instant::now());
        self.last_text.clear();
        vec![self.request("session/prompt", json!({ "sessionId": session, "prompt": prompt }), Asked::Prompt)]
    }

    /// End a prompt that can't go on: say why, and leave the agent ready for the next message.
    fn give_up(&mut self, text: String) -> Vec<Event> {
        self.prompting = None;
        let dropped = std::mem::take(&mut self.waiting).len();
        self.approvals.clear();
        vec![
            Event::Notice { text: super::cli::with_dropped(text, dropped), is_error: true },
            Event::TurnEnded { is_error: true, cost_usd: 0.0, tokens: Tokens::default(), duration_ms: 0, summary: String::new(), goes_on: false },
        ]
    }

    /// The thought written so far, as a whole, once something else comes.
    fn finish_thought(&mut self) -> Vec<Event> {
        self.thought.take().map(|thought| vec![Event::Thinking(thought.trim().to_string())]).unwrap_or_default()
    }

    /// What was being written, thought or reply, as a whole, once it's done.
    fn finish_text(&mut self) -> Vec<Event> {
        let mut events = self.finish_thought();
        let text = std::mem::take(&mut self.text);
        if text.trim().is_empty() {
            return events;
        }
        self.last_text.clone_from(&text);
        events.push(Event::Text(text));
        events
    }

    fn answer(&mut self, id: &Value, message: &Value) -> Reply {
        let Some(asked) = id.as_u64().and_then(|id| self.asked.remove(&id)) else { return Reply::default() };
        let error = message.get("error").filter(|error| !error.is_null());
        let result = &message["result"];
        match (asked, error) {
            (Asked::Initialize, Some(error)) => Reply::ending(self.give_up(error_text("Gemini didn't start", error))),
            (Asked::Initialize, None) => Reply::send(self.open_session()),
            (Asked::Session { loading: true }, Some(error)) if !is_auth(error) => {
                // Gemini no longer has it (its sessions were cleared): start afresh.
                self.session_id = None;
                let session = self.open_session();
                let notice = Event::Notice { text: "Gemini no longer has this agent's earlier conversation, so it starts a new one.".into(), is_error: false };
                Reply { send: vec![session], events: vec![notice], ..Reply::default() }
            }
            (Asked::Session { .. }, Some(error)) => Reply::ending(self.give_up(error_text("Gemini couldn't start a conversation", error))),
            (Asked::Session { loading }, None) => {
                let session = if loading { self.session_id.clone() } else { result["sessionId"].as_str().map(str::to_string) };
                let Some(session) = session else {
                    return Reply::ending(self.give_up("Gemini didn't say which conversation it started.".into()));
                };
                self.session_id = Some(session.clone());
                self.session = Session::Ready;
                // A loaded session already heard Vixen's instructions.
                self.introduced = loading;
                let model =
                    self.setup.model.clone().or_else(|| result["models"]["currentModelId"].as_str().filter(|model| !model.is_empty() && *model != "auto").map(str::to_string));
                Reply { send: self.start_prompt(), events: vec![Event::Init { session_id: session, model }], ..Reply::default() }
            }
            (Asked::Prompt, Some(error)) => {
                // Instructions sent with a prompt Gemini refused weren't heard: the next prompt brings them again.
                if self.introducing {
                    self.introduced = false;
                }
                self.introducing = false;
                let mut events = self.finish_text();
                events.extend(self.give_up(error_text("Gemini stopped with an error", error)));
                Reply::events(events)
            }
            (Asked::Prompt, None) => {
                self.introducing = false;
                self.prompt_ended(result)
            }
        }
    }

    fn prompt_ended(&mut self, result: &Value) -> Reply {
        let mut events = self.finish_text();
        let stop = result["stopReason"].as_str().unwrap_or("end_turn");
        let why = match stop {
            "max_tokens" => Some("Gemini stopped: its reply reached the length it may write. Ask it to go on."),
            "max_turn_requests" => Some("Gemini stopped after the most steps one message may take. Ask it to go on."),
            "refusal" => Some("Gemini declined to go on with this."),
            _ => None,
        };
        if let Some(why) = why {
            events.push(Event::Notice { text: why.into(), is_error: true });
        }
        let quota = result["_meta"]["quota"]["model_usage"].as_array().and_then(|models| models.last()).and_then(|usage| usage["model"].as_str());
        if let (Some(session), Some(model)) = (self.session_id.clone(), quota) {
            events.insert(0, Event::Init { session_id: session, model: Some(model.to_string()) });
        }
        let summary = std::mem::take(&mut self.last_text);
        let duration = self.prompting.take().map(|start| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)).unwrap_or(0);
        // What the prompt asked can't be answered once it ended.
        self.approvals.clear();
        // Messages sent during the prompt go next.
        let send = self.start_prompt();
        events.push(Event::TurnEnded { is_error: stop != "end_turn", cost_usd: 0.0, tokens: tokens(&result["usage"]), duration_ms: duration, summary, goes_on: !send.is_empty() });
        Reply { send, events, ..Reply::default() }
    }

    /// One of Gemini's own requests: for permission, mostly.
    fn asked_by_gemini(&mut self, id: &Value, method: &str, params: &Value) -> Reply {
        if method != "session/request_permission" {
            return Reply::send(cli::not_handled(id, method));
        }
        let call = &params["toolCall"];
        let call_id = call["toolCallId"].as_str().unwrap_or_default();
        let (tool_name, input) = match &call["_meta"]["gemini-cli"]["mcp"] {
            mcp if mcp.is_object() => (mcp_name(mcp["server_name"].as_str().unwrap_or_default(), mcp["tool_name"].as_str().unwrap_or_default()), json!({ "title": call["title"] })),
            _ => self.calls.get(call_id).cloned().unwrap_or_else(|| tool_call(call)),
        };
        let changes = matches!(call["kind"].as_str(), Some("edit" | "delete" | "move")) || matches!(tool_name.as_str(), "Edit" | "Write");
        if self.setup.read_only && changes {
            return Reply::send(json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": { "outcome": "cancelled" } } }));
        }
        let request_id = cli::id_text(id);
        self.approvals.insert(request_id.clone(), (id.clone(), params["options"].clone()));
        Reply::events(vec![Event::PermissionRequest { request_id, tool_name, input }])
    }

    /// The answer to a permission request: the option that allows it once, or that refuses it.
    fn decide(&mut self, request_id: &str, allow: bool) -> Vec<Value> {
        let Some((id, options)) = self.approvals.remove(request_id) else { return Vec::new() };
        let wanted = if allow { "allow_once" } else { "reject_once" };
        let option = options.as_array().into_iter().flatten().find(|option| option["kind"] == wanted).and_then(|option| option["optionId"].as_str());
        let outcome = match (option, allow) {
            (Some(option), _) => json!({ "outcome": "selected", "optionId": option }),
            (None, true) => json!({ "outcome": "selected", "optionId": "proceed_once" }),
            (None, false) => json!({ "outcome": "cancelled" }),
        };
        vec![json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": outcome } })]
    }

    fn updated(&mut self, update: &Value) -> Vec<Event> {
        match update["sessionUpdate"].as_str() {
            Some("agent_thought_chunk") => match update["content"]["text"].as_str().filter(|text| !text.is_empty()) {
                Some(text) => {
                    // A new thought ends the reply written before it.
                    let mut events = if self.thought.is_none() { self.finish_text() } else { Vec::new() };
                    self.thought.get_or_insert_default().push_str(text);
                    events.push(Event::ThinkingDelta(text.to_string()));
                    events
                }
                None => Vec::new(),
            },
            Some("agent_message_chunk") => match update["content"]["text"].as_str().filter(|text| !text.is_empty()) {
                Some(text) => {
                    let mut events = self.finish_thought();
                    self.text.push_str(text);
                    events.push(Event::TextDelta(text.to_string()));
                    events
                }
                None => Vec::new(),
            },
            Some("tool_call") => {
                let mut events = self.finish_text();
                events.extend(self.call_started(update));
                events.extend(call_ended(update));
                events
            }
            Some("tool_call_update") => {
                let mut events = Vec::new();
                if !self.calls.contains_key(update["toolCallId"].as_str().unwrap_or_default()) && is_done(update) {
                    // A call Gemini didn't announce still shows, with its result.
                    events.extend(self.finish_text());
                    events.extend(self.call_started(update));
                }
                events.extend(call_ended(update));
                events
            }
            // ACP's report of how full the session is, for versions that send it.
            Some("usage_update") => {
                update["used"].as_u64().map(|used| Event::Context(Context { used, limit: update["size"].as_u64().filter(|size| *size > 0) })).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    fn call_started(&mut self, call: &Value) -> Vec<Event> {
        let Some(id) = call["toolCallId"].as_str() else { return Vec::new() };
        if self.calls.contains_key(id) {
            return Vec::new();
        }
        let (name, input) = tool_call(call);
        self.calls.insert(id.to_string(), (name.clone(), input.clone()));
        vec![Event::ToolUse { id: id.to_string(), name, input }]
    }
}

impl Protocol for Gemini {
    fn open(&mut self) -> Vec<Value> {
        let client = json!({ "name": "vixen", "title": "Vixen", "version": env!("CARGO_PKG_VERSION") });
        // Gemini reads and writes files itself, and runs commands in its own shell.
        let capabilities = json!({ "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false });
        vec![self.request("initialize", json!({ "protocolVersion": 1, "clientCapabilities": capabilities, "clientInfo": client }), Asked::Initialize)]
    }

    fn input(&mut self, input: Input) -> Reply {
        let send = match input {
            Input::User(message) => {
                self.waiting.push(message);
                self.start_prompt()
            }
            // Gemini has no request for it; the user heard so before it came this far.
            Input::Compact { .. } => Vec::new(),
            Input::Permission { request_id, allow, .. } => self.decide(&request_id, allow),
            // Plans are answered on Vixen's hub; Gemini only asked to call it.
            Input::ApprovePlan { request_id, .. } => self.decide(&request_id, true),
            // Gemini can't be told why; it hears that the call was refused.
            Input::Refuse { request_id, .. } => self.decide(&request_id, false),
            // Stopped before Gemini was ready for the messages that wait: they don't go once it is.
            Input::Interrupt if self.session != Session::Ready && !self.waiting.is_empty() => {
                self.waiting.clear();
                return Reply::events(cli::stopped_before_start());
            }
            Input::Interrupt => {
                let Some(session) = self.session_id.clone().filter(|_| self.prompting.is_some()) else { return Reply::default() };
                // ACP: a cancelled prompt's open permission requests are answered as cancelled.
                let mut messages: Vec<Value> =
                    self.approvals.drain().map(|(_, (id, _))| json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": { "outcome": "cancelled" } } })).collect();
                messages.push(json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } }));
                messages
            }
        };
        Reply { send, ..Reply::default() }
    }

    fn read(&mut self, message: &Value) -> Reply {
        match (message.get("id").filter(|id| !id.is_null()), message["method"].as_str()) {
            (Some(id), Some(method)) => self.asked_by_gemini(&id.clone(), method, &message["params"]),
            (Some(id), None) => self.answer(&id.clone(), message),
            (None, Some("session/update")) if self.session == Session::Ready => Reply::events(self.updated(&message["params"]["update"])),
            (None, _) => Reply::default(),
        }
    }
}

/// A message as ACP prompt blocks: its text, then its images.
fn prompt_blocks(message: &Message) -> Vec<Value> {
    let mut blocks = vec![json!({ "type": "text", "text": message.text })];
    blocks.extend(message.images.iter().filter_map(|image| image.data().map(|(media_type, data)| json!({ "type": "image", "mimeType": media_type, "data": data }))));
    blocks
}

fn is_done(update: &Value) -> bool {
    matches!(update["status"].as_str(), Some("completed" | "failed"))
}

/// A call's result, once it has finished.
fn call_ended(update: &Value) -> Vec<Event> {
    let Some(id) = update["toolCallId"].as_str().filter(|_| is_done(update)) else { return Vec::new() };
    vec![Event::ToolResult { tool_use_id: id.to_string(), output: truncate(&call_output(update)), is_error: update["status"] == "failed" }]
}

/// The tool behind a call's id. Gemini names a call it numbers itself after its tool:
/// `run_shell_command-1765400000000-1`.
fn tool_of_id(id: &str) -> Option<&str> {
    let mut parts = id.rsplitn(3, '-');
    let (count, time, tool) = (parts.next()?, parts.next()?, parts.next()?);
    (count.chars().all(|c| c.is_ascii_digit()) && time.len() >= 10 && time.chars().all(|c| c.is_ascii_digit())).then_some(tool)
}

/// A tool of an MCP server, by the name Vixen shows: Vixen's own by their own names.
fn mcp_name(server: &str, tool: &str) -> String {
    if server == crate::hub::SERVER_NAME { tool.to_string() } else { format!("mcp__{server}__{tool}") }
}

/// A Gemini tool call as Vixen names it (as Claude Code's tools are named, so summaries,
/// rules and permission modes apply), and its input. ACP calls carry a title (the command,
/// for the shell), a kind and the files they touch, not the tool's own arguments.
fn tool_call(call: &Value) -> (String, Value) {
    let title = call["title"].as_str().unwrap_or_default();
    let tool = call["toolCallId"].as_str().and_then(tool_of_id).unwrap_or_default();
    let diff = call["content"].as_array().into_iter().flatten().find(|block| block["type"] == "diff");
    let path = diff.and_then(|diff| diff["path"].as_str()).or_else(|| call["locations"][0]["path"].as_str()).unwrap_or(title);
    let vixen = format!("mcp_{}_", crate::hub::SERVER_NAME);
    if let Some(ours) = tool.strip_prefix(&vixen) {
        return (ours.to_string(), json!({ "title": title }));
    }
    if let Some(other) = tool.strip_prefix("mcp_") {
        return (format!("mcp__{other}"), json!({ "title": title }));
    }
    let new_file = diff.is_some_and(|diff| diff["_meta"]["kind"] == "add" || diff["oldText"].is_null());
    match (tool, call["kind"].as_str().unwrap_or_default()) {
        ("run_shell_command", _) | (_, "execute") => ("Bash".into(), json!({ "command": title })),
        ("write_file", _) => ("Write".into(), json!({ "file_path": path })),
        ("replace", _) | (_, "edit" | "delete" | "move") => (if new_file { "Write" } else { "Edit" }.into(), json!({ "file_path": path })),
        ("glob", _) => ("Glob".into(), json!({ "pattern": title })),
        (_, "read") => ("Read".into(), json!({ "file_path": path })),
        (_, "search") => ("Grep".into(), json!({ "pattern": title })),
        ("google_web_search", _) => ("WebSearch".into(), json!({ "query": title })),
        (_, "fetch") => ("WebFetch".into(), json!({ "url": title })),
        ("", _) => (if title.is_empty() { "Tool" } else { title }.to_string(), json!({})),
        (tool, _) => (tool.to_string(), json!({ "title": title })),
    }
}

/// What a finished call gave: its text, or the files it changed.
fn call_output(update: &Value) -> String {
    let parts: Vec<String> = update["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| match block["type"].as_str() {
            Some("content") => block["content"]["text"].as_str().map(str::to_string),
            Some("diff") => block["path"].as_str().map(|path| format!("Changed {path}.")),
            _ => None,
        })
        .collect();
    parts.join("\n")
}

fn is_auth(error: &Value) -> bool {
    let message = error["message"].as_str().unwrap_or_default().to_lowercase();
    error["code"].as_i64() == Some(AUTH_REQUIRED)
        || message.contains("api key")
        || (message.contains("authentication") || message.contains("authenticate"))
        || message.contains("sign in")
        || message.contains("login")
}

/// An error Gemini answered with, for the user: why, and what to do when Gemini isn't signed in.
fn error_text(what: &str, error: &Value) -> String {
    if is_auth(error) {
        return SIGN_IN.into();
    }
    let message = error["message"].as_str().unwrap_or("it gave no reason").trim().trim_end_matches('.');
    let details = error["data"]["details"].as_str().or_else(|| error["data"].as_str()).map(str::trim).filter(|details| !details.is_empty());
    match details {
        Some(details) => format!("{what}: {message}. {details}"),
        None => format!("{what}: {message}."),
    }
}

/// Gemini's token counts in Vixen's terms: its input includes what was read from the cache,
/// and thinking counts as output.
fn tokens(usage: &Value) -> Tokens {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    Tokens {
        input: count("inputTokens").saturating_sub(count("cachedReadTokens")),
        cache_read: count("cachedReadTokens"),
        cache_write: count("cachedWriteTokens"),
        output: count("outputTokens") + count("thoughtTokens"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::cli::McpAccess;
    use std::path::PathBuf;

    fn setup() -> Setup {
        Setup {
            session: None,
            cwd: PathBuf::from("/w"),
            model: None,
            effort: None,
            instructions: "You are running inside Vixen.".into(),
            permission_mode: "auto".into(),
            read_only: false,
            writable: Vec::new(),
            mcp: Some(McpAccess { url: "http://127.0.0.1:2580/mcp".into(), token: "secret".into(), allowed: Vec::new() }),
            fork: None,
            compact_at: 400_000,
            side: None,
            attachments: PathBuf::from("/data/attachments/a1"),
        }
    }

    fn line(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    /// A Gemini that has said hello and opened the session `s1`.
    fn ready(setup: Setup) -> Gemini {
        let mut gemini = Gemini::new(setup);
        gemini.open();
        gemini.read(&line(INITIALIZED));
        gemini.read(&line(SESSION_NEW));
        gemini
    }

    // Recorded from `gemini --acp` 0.74.0, and shaped by its code where a sign-in was needed.
    const INITIALIZED: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"authMethods":[{"id":"oauth-personal","name":"Log in with Google","description":null}],"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"audio":true,"embeddedContext":true},"mcpCapabilities":{"http":true,"sse":true}}}}"#;
    const SESSION_NEW: &str = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1","modes":{"availableModes":[{"id":"default","name":"Default"},{"id":"autoEdit","name":"Auto Edit"},{"id":"yolo","name":"YOLO"}],"currentModeId":"default"},"models":{"availableModels":[{"modelId":"auto","name":"Auto"},{"modelId":"gemini-2.5-pro","name":"gemini-2.5-pro"}],"currentModelId":"auto"}}}"#;
    const CHUNK: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Running the tests."}}}}"#;
    const SHELL: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"run_shell_command-1765400000000-1","status":"pending","title":"npm test","content":[],"locations":[],"kind":"execute"}}}"#;
    const SHELL_ASKS: &str = r#"{"jsonrpc":"2.0","id":0,"method":"session/request_permission","params":{"sessionId":"s1","options":[{"optionId":"proceed_always","name":"Allow All 'npm' Commands","kind":"allow_always"},{"optionId":"proceed_once","name":"Allow","kind":"allow_once"},{"optionId":"cancel","name":"Reject","kind":"reject_once"}],"toolCall":{"toolCallId":"run_shell_command-1765400000000-1","status":"pending","title":"npm test","content":[],"locations":[],"kind":"execute"}}}"#;
    const SHELL_DONE: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call_update","toolCallId":"run_shell_command-1765400000000-1","status":"completed","title":"npm test","content":[{"type":"content","content":{"type":"text","text":"1 passed"}}],"locations":[],"kind":"execute"}}}"#;
    const EDIT_ASKS: &str = r#"{"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{"sessionId":"s1","options":[{"optionId":"proceed_once","name":"Allow","kind":"allow_once"},{"optionId":"cancel","name":"Reject","kind":"reject_once"}],"toolCall":{"toolCallId":"replace-1765400000001-2","status":"pending","title":"a.txt: a => b","content":[{"type":"diff","path":"/w/a.txt","oldText":"a","newText":"b","_meta":{"kind":"modify"}}],"locations":[{"path":"/w/a.txt"}],"kind":"edit"}}}"#;
    const PROMPT_DONE: &str = r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","usage":{"inputTokens":1500,"outputTokens":80,"cachedReadTokens":1000,"thoughtTokens":20,"totalTokens":1600},"_meta":{"quota":{"model_usage":[{"model":"gemini-3-flash-preview","token_count":1600}]}}}}"#;

    #[test]
    fn says_hello_then_opens_a_session_with_vixens_tools() {
        let mut gemini = Gemini::new(setup());
        let hello = gemini.open();
        assert_eq!(hello[0]["method"], "initialize");
        assert_eq!(hello[0]["params"]["protocolVersion"], 1);
        assert_eq!(hello[0]["params"]["clientCapabilities"]["terminal"], false);

        let reply = gemini.read(&line(INITIALIZED));
        let new = &reply.send[0];
        assert_eq!(new["method"], "session/new");
        assert_eq!(new["params"]["cwd"], "/w");
        assert_eq!(
            new["params"]["mcpServers"],
            json!([{ "type": "http", "name": "vixen", "url": "http://127.0.0.1:2580/mcp", "headers": [{ "name": "Authorization", "value": "Bearer secret" }] }])
        );

        let reply = gemini.read(&line(SESSION_NEW));
        assert_eq!(reply.events, [Event::Init { session_id: "s1".into(), model: None }], "auto isn't a model");
    }

    #[test]
    fn vixens_instructions_lead_a_new_sessions_first_prompt_only() {
        let mut gemini = ready(setup());
        let first = gemini.input(Input::User("Fix the tests".to_string().into())).send;
        assert_eq!(first[0]["method"], "session/prompt");
        assert_eq!(first[0]["params"]["sessionId"], "s1");
        assert_eq!(first[0]["params"]["prompt"], json!([{ "type": "text", "text": "You are running inside Vixen." }, { "type": "text", "text": "Fix the tests" }]));
        gemini.read(&line(PROMPT_DONE));
        let second = gemini.input(Input::User("And the docs".to_string().into())).send;
        assert_eq!(second[0]["params"]["prompt"], json!([{ "type": "text", "text": "And the docs" }]));
    }

    #[test]
    fn a_message_sent_during_a_prompt_waits_for_it_to_end() {
        let mut gemini = ready(setup());
        assert_eq!(gemini.input(Input::User("First".to_string().into())).send.len(), 1);
        assert!(gemini.input(Input::User("Second".to_string().into())).send.is_empty(), "a second prompt would cancel the first");
        let reply = gemini.read(&line(PROMPT_DONE));
        assert_eq!(reply.send[0]["method"], "session/prompt");
        assert_eq!(reply.send[0]["params"]["prompt"], json!([{ "type": "text", "text": "Second" }]));
        assert!(matches!(reply.events.last(), Some(Event::TurnEnded { goes_on: true, .. })), "the agent isn't done: {:?}", reply.events);
    }

    #[test]
    fn a_message_stopped_before_the_session_opened_never_goes() {
        let mut gemini = Gemini::new(setup());
        gemini.open();
        gemini.read(&line(INITIALIZED));
        assert!(gemini.input(Input::User("Go".to_string().into())).send.is_empty());
        let stopped = gemini.input(Input::Interrupt);
        assert!(stopped.send.is_empty() && matches!(stopped.events.last(), Some(Event::TurnEnded { is_error: true, .. })), "{stopped:?}");
        let opened = gemini.read(&line(r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}"#));
        assert!(opened.send.is_empty(), "{opened:?}");
        assert_eq!(gemini.input(Input::User("Now go".to_string().into())).send.len(), 1);
    }

    #[test]
    fn loads_the_saved_session_quietly_and_starts_afresh_if_gemini_lost_it() {
        let mut gemini = Gemini::new(Setup { session: Some("s0".into()), ..setup() });
        gemini.open();
        gemini.input(Input::User("Carry on".to_string().into()));
        let reply = gemini.read(&line(INITIALIZED));
        assert_eq!(reply.send[0]["method"], "session/load");
        assert_eq!(reply.send[0]["params"]["sessionId"], "s0");
        assert!(gemini.read(&line(CHUNK)).events.is_empty(), "the replayed conversation isn't news");
        let reply = gemini.read(&line(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#));
        assert_eq!(reply.events, [Event::Init { session_id: "s0".into(), model: None }]);
        assert_eq!(reply.send[0]["params"]["prompt"], json!([{ "type": "text", "text": "Carry on" }]), "it heard Vixen's instructions before");

        let mut gemini = Gemini::new(Setup { session: Some("gone".into()), ..setup() });
        gemini.open();
        gemini.read(&line(INITIALIZED));
        let reply = gemini.read(&line(r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"Internal error","data":{"details":"Invalid session identifier"}}}"#));
        assert_eq!(reply.send[0]["method"], "session/new");
        assert!(matches!(&reply.events[0], Event::Notice { is_error: false, .. }));
    }

    #[test]
    fn reports_how_full_the_session_is() {
        let mut gemini = ready(setup());
        let reply =
            gemini.read(&line(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"usage_update","used":53000,"size":1000000}}}"#));
        assert_eq!(reply.events, [Event::Context(Context { used: 53_000, limit: Some(1_000_000) })]);
    }

    #[test]
    fn streams_a_prompts_text_shell_commands_and_tokens_into_events() {
        let mut gemini = ready(setup());
        gemini.input(Input::User("Run the tests".to_string().into()));
        let events: Vec<Event> = [CHUNK, SHELL, SHELL_DONE, CHUNK, PROMPT_DONE].iter().flat_map(|text| gemini.read(&line(text)).events).collect();
        assert_eq!(
            events[..5],
            [
                Event::TextDelta("Running the tests.".into()),
                Event::Text("Running the tests.".into()),
                Event::ToolUse { id: "run_shell_command-1765400000000-1".into(), name: "Bash".into(), input: json!({ "command": "npm test" }) },
                Event::ToolResult { tool_use_id: "run_shell_command-1765400000000-1".into(), output: "1 passed".into(), is_error: false },
                Event::TextDelta("Running the tests.".into()),
            ]
        );
        assert_eq!(events[5], Event::Init { session_id: "s1".into(), model: Some("gemini-3-flash-preview".into()) }, "the model auto picked");
        assert_eq!(events[6], Event::Text("Running the tests.".into()));
        let Event::TurnEnded { is_error, tokens, summary, .. } = &events[7] else { panic!("{events:?}") };
        assert!(!is_error);
        assert_eq!(*tokens, Tokens { input: 500, cache_read: 1000, cache_write: 0, output: 100 });
        assert_eq!(summary, "Running the tests.");
    }

    #[test]
    fn asks_vixen_about_commands_and_edits_and_answers_with_geminis_options() {
        let mut gemini = ready(setup());
        gemini.input(Input::User("Go".to_string().into()));
        gemini.read(&line(SHELL));
        let reply = gemini.read(&line(SHELL_ASKS));
        assert_eq!(reply.events, [Event::PermissionRequest { request_id: "0".into(), tool_name: "Bash".into(), input: json!({ "command": "npm test" }) }]);
        let answer = gemini.input(Input::Permission { request_id: "0".into(), allow: true, input: json!({}) }).send;
        assert_eq!(answer, [json!({ "jsonrpc": "2.0", "id": 0, "result": { "outcome": { "outcome": "selected", "optionId": "proceed_once" } } })], "once, never always");

        let reply = gemini.read(&line(EDIT_ASKS));
        assert_eq!(reply.events, [Event::PermissionRequest { request_id: "1".into(), tool_name: "Edit".into(), input: json!({ "file_path": "/w/a.txt" }) }]);
        let answer = gemini.input(Input::Refuse { request_id: "1".into(), message: "Never".into() }).send;
        assert_eq!(answer[0]["result"]["outcome"], json!({ "outcome": "selected", "optionId": "cancel" }));
        assert!(gemini.input(Input::Permission { request_id: "1".into(), allow: true, input: json!({}) }).send.is_empty(), "a request is answered once");
    }

    #[test]
    fn vixens_own_tools_show_by_their_names() {
        let mut gemini = ready(setup());
        let started = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"mcp_vixen_mail_list-1765400000002-3","status":"pending","title":"mail_list(limit: 5)","content":[],"locations":[],"kind":"other"}}}"#;
        assert_eq!(
            gemini.read(&line(started)).events,
            [Event::ToolUse { id: "mcp_vixen_mail_list-1765400000002-3".into(), name: "mail_list".into(), input: json!({ "title": "mail_list(limit: 5)" }) }]
        );
        let asked = r#"{"jsonrpc":"2.0","id":4,"method":"session/request_permission","params":{"sessionId":"s1","options":[{"optionId":"proceed_once","name":"Allow","kind":"allow_once"}],"toolCall":{"toolCallId":"x","title":"mail_clear()","kind":"other","_meta":{"gemini-cli":{"mcp":{"server_name":"vixen","tool_name":"mail_clear"}}}}}}"#;
        let Event::PermissionRequest { tool_name, .. } = &gemini.read(&line(asked)).events[0] else { panic!() };
        assert_eq!(tool_name, "mail_clear");
        assert_eq!(tool_call(&json!({ "toolCallId": "mcp_github_create_issue-1765400000003-4", "title": "t" })).0, "mcp__github_create_issue");
    }

    #[test]
    fn a_reviewers_edits_are_refused_without_asking() {
        let mut gemini = ready(Setup { read_only: true, ..setup() });
        let reply = gemini.read(&line(EDIT_ASKS));
        assert!(reply.events.is_empty(), "the user isn't asked");
        assert_eq!(reply.send[0]["result"]["outcome"]["outcome"], "cancelled");
        let reply = gemini.read(&line(SHELL_ASKS));
        assert_eq!(reply.events.len(), 1, "commands are asked about as for anyone");
    }

    #[test]
    fn stopping_cancels_the_prompt_and_its_open_questions() {
        let mut gemini = ready(setup());
        assert!(gemini.input(Input::Interrupt).send.is_empty(), "nothing runs");
        gemini.input(Input::User("Go".to_string().into()));
        gemini.read(&line(SHELL_ASKS));
        let sent = gemini.input(Input::Interrupt).send;
        assert_eq!(sent[0], json!({ "jsonrpc": "2.0", "id": 0, "result": { "outcome": { "outcome": "cancelled" } } }));
        assert_eq!(sent[1], json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": "s1" } }));
        let ended = gemini.read(&line(r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}"#));
        assert!(matches!(ended.events.last(), Some(Event::TurnEnded { is_error: true, .. })));
    }

    #[test]
    fn what_a_prompt_asked_goes_unanswered_once_it_ended() {
        let mut gemini = ready(setup());
        gemini.input(Input::User("Go".to_string().into()));
        assert_eq!(gemini.read(&line(SHELL_ASKS)).events.len(), 1);
        gemini.read(&line(r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#));
        assert!(gemini.input(Input::Permission { request_id: "0".into(), allow: true, input: json!({}) }).send.is_empty(), "Gemini no longer waits for it");
    }

    #[test]
    fn a_missing_sign_in_says_what_to_do_and_other_errors_say_why() {
        let mut gemini = Gemini::new(setup());
        gemini.open();
        gemini.read(&line(INITIALIZED));
        let reply = gemini.read(&line(r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}"#));
        assert_eq!(reply.events[0], Event::Notice { text: SIGN_IN.into(), is_error: true });
        assert!(reply.ends, "the next message starts Gemini again, signed in");

        let mut gemini = ready(setup());
        gemini.input(Input::User("Go".to_string().into()));
        let reply = gemini.read(&line(r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"Gemini API key is missing or not configured."}}"#));
        assert_eq!(reply.events[0], Event::Notice { text: SIGN_IN.into(), is_error: true });
        let reply = gemini.read(&line(r#"{"jsonrpc":"2.0","id":9,"error":{"code":-32603,"message":"x"}}"#));
        assert!(reply.events.is_empty(), "an answer to nothing Vixen asked is ignored");
        assert_eq!(
            error_text("Gemini stopped with an error", &json!({ "code": -32603, "message": "Internal error", "data": { "details": "Quota exceeded." } })),
            "Gemini stopped with an error: Internal error. Quota exceeded."
        );
    }

    #[test]
    fn only_numbered_call_ids_name_their_tool() {
        assert_eq!(tool_of_id("run_shell_command-1765400000000-1"), Some("run_shell_command"));
        assert_eq!(tool_of_id("mcp_vixen_mail-list-1765400000000-12"), Some("mcp_vixen_mail-list"));
        assert_eq!(tool_of_id("call_abc123"), None);
        assert_eq!(tool_call(&json!({ "toolCallId": "call_abc", "title": "src/a.rs", "kind": "read", "locations": [{ "path": "/w/src/a.rs" }] })).0, "Read");
    }

    #[test]
    fn thoughts_stream_as_thinking_and_end_when_the_reply_or_a_tool_call_begins() {
        let mut gemini = ready(setup());
        gemini.input(Input::User("Go".to_string().into()));
        let thought = |text: &str| json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "s1", "update": { "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": text } } } });
        let mut events: Vec<Event> = [thought("**Planning** the fix\n"), thought("I'll run the tests.")].iter().flat_map(|message| gemini.read(message).events).collect();
        events.extend(gemini.read(&line(SHELL)).events);
        assert_eq!(
            events[..3],
            [
                Event::ThinkingDelta("**Planning** the fix\n".into()),
                Event::ThinkingDelta("I'll run the tests.".into()),
                Event::Thinking("**Planning** the fix\nI'll run the tests.".into()),
            ]
        );
        assert!(matches!(events[3], Event::ToolUse { .. }));

        let mut events: Vec<Event> = gemini.read(&thought("Done.")).events;
        events.extend(gemini.read(&line(CHUNK)).events);
        assert_eq!(events, [Event::ThinkingDelta("Done.".into()), Event::Thinking("Done.".into()), Event::TextDelta("Running the tests.".into())]);
        let ended = gemini.read(&thought("Last."));
        assert_eq!(ended.events, [Event::Text("Running the tests.".into()), Event::ThinkingDelta("Last.".into())], "the reply before it is done");
        let events = gemini.read(&line(PROMPT_DONE)).events;
        assert_eq!(events[1], Event::Thinking("Last.".into()), "a thought at the end finishes with the prompt: {events:?}");
    }

    #[test]
    fn requests_vixen_cant_handle_are_answered_with_an_error() {
        let mut gemini = ready(setup());
        let reply = gemini.read(&line(r#"{"jsonrpc":"2.0","id":9,"method":"fs/read_text_file","params":{}}"#));
        assert_eq!(reply.send[0]["error"]["code"], -32601);
    }
}

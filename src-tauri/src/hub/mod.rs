//! Vixen's hub: a small HTTP server on 127.0.0.1 that gives agents Vixen's own tools. Claude
//! Code reaches them as an MCP server; agents in Vixen's engine call the same tools directly.

mod browser;
mod code;
mod conversations;
mod external;
mod github;
pub mod http;
mod mail_api;
mod pane;
mod questions;
mod requests;
mod skills;
mod steer;
mod tasks;
pub mod team;
mod tools;
mod webhook_api;
mod worktree;
pub use tools::side_may_call;
pub use worktree::research_models;

use crate::agents::subagents::Subagent;
use crate::agents::{AgentManager, AgentTools};
use crate::engine::rules::Ruling;
use crate::engine::tools::{BoxFuture, Decision, Extras, Outcome, Spec, fail};
use crate::mail::{MailStore, MailSummary};
use crate::services::ServiceView;
use http::{Request, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;

/// Where the apps of Vixen's tasks send what they did on each request.
pub const RUNTIME_PATH: &str = "/runtime";
/// Where the hub listens unless that port is taken.
pub const DEFAULT_PORT: u16 = 2580;
/// The MCP server's name: Claude Code calls its tools `mcp__vixen__…`.
pub const SERVER_NAME: &str = "vixen";

/// What the hub needs from Vixen's services; the app gives it the service manager.
pub trait Services: Send + Sync {
    fn list(&self) -> Vec<ServiceView>;
    /// Start it if needed, and wait until it accepts connections.
    fn start<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), String>>;
    fn stop(&self, id: &str) -> Result<(), String>;
    fn create_database<'a>(&'a self, id: &'a str, name: &'a str) -> BoxFuture<'a, Result<String, String>>;
}

pub struct Hub {
    pub mail: Arc<MailStore>,
    pub services: Arc<dyn Services>,
    agents: OnceLock<Weak<AgentManager>>,
    /// The headless browser agents try their app in.
    browser: OnceLock<Arc<crate::browser::Browser>>,
    /// The webhooks Vixen caught for apps on this Mac.
    webhooks: OnceLock<Arc<crate::webhooks::Webhooks>>,
    /// Each agent's secret for the MCP endpoint, so one agent can't act as another.
    tokens: Mutex<HashMap<String, AgentCaller>>,
    /// The secret coding agents outside Vixen sign in with, while the user has that switch on.
    /// It is never one of `tokens`, and gets only `external`'s tools.
    external_token: Mutex<Option<String>>,
    port: AtomicU16,
    mail_events: broadcast::Sender<MailSummary>,
    /// Tool calls still running, by the caller's token and JSON-RPC id, so they can be
    /// cancelled, with the agent they're for. An agent's main session and its research sessions
    /// each count their ids from the start, so the token tells their calls apart.
    calls: Mutex<HashMap<(String, String), RunningCall>>,
    /// What each research session did so far, by its token, until it ends.
    research: Mutex<HashMap<String, Subagent>>,
    /// Mail a wait has returned already, so the next wait gets the next mail. Only ids still
    /// in the store are kept.
    waited: Mutex<std::collections::HashSet<String>>,
    /// Whether the window's page has loaded and asked for the tasks.
    ui_loaded: std::sync::atomic::AtomicBool,
    /// What each task's app reported doing on each request, while runtime context is on.
    pub runtime: crate::runtime_context::RuntimeContext,
}

/// How long before a wait starts a mail may have arrived and still be the one it waits for.
/// Apps usually send mail while the request that causes it runs, so by the time anyone
/// asks, it's often there.
const RECENT_MAIL: jiff::SignedDuration = jiff::SignedDuration::from_secs(60);

/// A research session's token, which stops working once this is dropped. What the session did
/// is kept with its agent then, also when it was cancelled midway.
pub(crate) struct ResearchToken<'a> {
    hub: &'a Hub,
    agent: String,
    token: String,
}

impl std::ops::Deref for ResearchToken<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        &self.token
    }
}

impl Drop for ResearchToken<'_> {
    fn drop(&mut self) {
        self.hub.revoke(&self.token);
        let did = self.hub.research.lock().unwrap().remove(&self.token);
        if let (Some(did), Some(agents)) = (did, self.hub.agents()) {
            agents.note_subagent(&self.agent, did);
        }
    }
}

/// A tool call still running.
struct RunningCall {
    /// The agent it's for; None for a coding agent outside Vixen.
    agent: Option<String>,
    abort: AbortHandle,
}

/// One of Vixen's agents calling the MCP endpoint.
#[derive(Debug, Clone, PartialEq)]
struct AgentCaller {
    agent: String,
    /// One of the agent's Task research sessions, which may only look.
    research: bool,
}

/// Who is calling the MCP endpoint.
#[derive(Debug, Clone, PartialEq)]
enum Caller {
    Agent(AgentCaller),
    /// A coding agent outside Vixen, with the folder it says it works in.
    External {
        directory: Option<String>,
    },
}

impl Hub {
    pub fn new(mail: Arc<MailStore>, services: Arc<dyn Services>) -> Arc<Self> {
        let (mail_events, _) = broadcast::channel(64);
        Arc::new(Self {
            mail,
            services,
            agents: OnceLock::new(),
            browser: OnceLock::new(),
            webhooks: OnceLock::new(),
            tokens: Mutex::new(HashMap::new()),
            external_token: Mutex::new(None),
            port: AtomicU16::new(0),
            mail_events,
            calls: Mutex::new(HashMap::new()),
            research: Mutex::new(HashMap::new()),
            waited: Mutex::new(std::collections::HashSet::new()),
            ui_loaded: std::sync::atomic::AtomicBool::new(false),
            runtime: crate::runtime_context::RuntimeContext::default(),
        })
    }

    pub fn set_agents(&self, agents: &Arc<AgentManager>) {
        let _ = self.agents.set(Arc::downgrade(agents));
    }

    pub fn set_browser(&self, browser: Arc<crate::browser::Browser>) {
        let _ = self.browser.set(browser);
    }

    pub fn browser(&self) -> Option<&Arc<crate::browser::Browser>> {
        self.browser.get()
    }

    pub fn set_webhooks(&self, webhooks: Arc<crate::webhooks::Webhooks>) {
        let _ = self.webhooks.set(webhooks);
    }

    pub fn webhooks(&self) -> Option<&Arc<crate::webhooks::Webhooks>> {
        self.webhooks.get()
    }

    /// The window's page has loaded: it asks for the tasks first.
    pub fn ui_loaded(&self) {
        self.ui_loaded.store(true, Ordering::Relaxed);
    }

    /// How this Vixen is doing, for scripts and for checking a build: its version, the
    /// Claude Code and PATH it found, what it loaded, and whether its window's page came up.
    fn status(&self) -> Value {
        let agents = self.agents();
        json!({
            "name": "Vixen",
            "version": env!("CARGO_PKG_VERSION"),
            "mcp": "/mcp",
            "mails": "/api/mails",
            "webhooks": "/api/webhooks",
            "runtime": RUNTIME_PATH,
            "claude_code": agents.as_ref().and_then(|agents| agents.claude_path()).map(|path| path.display().to_string()),
            "agent_path": agents.as_ref().and_then(|agents| agents.agent_path()),
            "projects": agents.as_ref().map_or(0, |agents| agents.projects().len()),
            "tasks": agents.as_ref().map_or(0, |agents| agents.views().len()),
            "mail": self.mail.list().len(),
            "ui": self.ui_loaded.load(Ordering::Relaxed),
        })
    }

    pub fn agents(&self) -> Option<Arc<AgentManager>> {
        self.agents.get().and_then(Weak::upgrade)
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    /// Tell agents waiting for mail that one came in.
    pub fn mail_received(&self, summary: &MailSummary) {
        let _ = self.mail_events.send(summary.clone());
    }

    pub fn subscribe_mail(&self) -> broadcast::Receiver<MailSummary> {
        self.mail_events.subscribe()
    }

    /// The first mail `wanted` accepts that no wait has returned yet: one that arrived in
    /// the last minute, or else the next to arrive within `timeout`.
    pub async fn wait_for_mail(&self, timeout: Duration, wanted: impl Fn(&MailSummary) -> bool) -> Option<MailSummary> {
        // Listening first, a mail that arrives while the store is read isn't missed.
        let mut arrivals = self.subscribe_mail();
        {
            // Forget mail that's been deleted. The list is read under `waited`'s lock, so a
            // mail claimed meanwhile is in it.
            let mut waited = self.waited.lock().unwrap();
            let kept: std::collections::HashSet<String> = self.mail.list().into_iter().map(|mail| mail.id).collect();
            waited.retain(|id| kept.contains(id));
        }
        // Claiming is one insert under the lock, so two waits at once never get the same mail.
        let fresh = |mail: &MailSummary| wanted(mail) && self.waited.lock().unwrap().insert(mail.id.clone());
        let since = jiff::Timestamp::now() - RECENT_MAIL;
        // The store lists the newest first; the oldest waiting mail comes first.
        let recent = self.mail.list().into_iter().rev().find(|mail| mail.received_at.parse::<jiff::Timestamp>().is_ok_and(|at| at >= since) && fresh(mail));
        match recent {
            Some(mail) => Some(mail),
            None => tokio::time::timeout(timeout, async {
                loop {
                    match arrivals.recv().await {
                        Ok(mail) if fresh(&mail) => return Some(mail),
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            })
            .await
            .ok()
            .flatten(),
        }
    }

    /// Listen on `preferred`, or the next free port after it. Returns the port it got.
    pub async fn start(self: &Arc<Self>, preferred: u16) -> std::io::Result<u16> {
        let mut listener = None;
        for port in (preferred..preferred.saturating_add(20)).chain([0]) {
            if let Ok(bound) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                listener = Some(bound);
                break;
            }
        }
        let listener = listener.ok_or_else(|| std::io::Error::other("no free port"))?;
        let port = listener.local_addr()?.port();
        self.port.store(port, Ordering::Relaxed);
        let hub = self.clone();
        tokio::spawn(http::serve(listener, move |request| {
            let hub = hub.clone();
            async move { hub.handle(request).await }
        }));
        Ok(port)
    }

    async fn handle(self: Arc<Self>, request: Request) -> Response {
        // A web page in the user's browser must never reach the hub, even by DNS rebinding.
        let local_host = is_local_authority(request.header("host").unwrap_or_default());
        let origin_ok = request.header("origin").is_none_or(|origin| origin.strip_prefix("http://").is_some_and(is_local_authority));
        if !local_host || !origin_ok {
            return Response::text(403, "Vixen's hub only answers programs on this Mac.");
        }
        // The mail and webhook APIs take no token. A page on any local port could still post to
        // them without asking first, and any site can make a GET with an image, so what comes
        // from a browser is turned away. Test suites send neither header.
        let from_page = request.header("origin").is_some() || request.header("sec-fetch-site").is_some_and(|site| !matches!(site, "none" | "same-origin"));
        if (request.path.starts_with("/api/") || request.path == RUNTIME_PATH) && from_page {
            return Response::text(403, "Vixen's mail, webhook and runtime APIs only answer programs, not web pages.");
        }
        match request.path.as_str() {
            "/mcp" => self.mcp(&request).await,
            RUNTIME_PATH => self.take_report(&request),
            "/" => Response::json(200, &self.status()),
            _ => match mail_api::answer(&self, &request).await {
                Some(response) => response,
                None => match webhook_api::answer(&self, &request).await {
                    Some(response) => response,
                    None => Response::text(404, "Not found"),
                },
            },
        }
    }

    /// The token an agent's MCP client signs in with.
    pub fn token_for(&self, agent_id: &str) -> String {
        let caller = AgentCaller { agent: agent_id.to_string(), research: false };
        let mut tokens = self.tokens.lock().unwrap();
        if let Some((token, _)) = tokens.iter().find(|(_, known)| **known == caller) {
            return token.clone();
        }
        let token = random_token();
        tokens.insert(token.clone(), caller);
        token
    }

    /// A token for one of an agent's research sessions, which was asked `prompt`. It's revoked
    /// when it's dropped: also when the Task that holds it is cancelled midway.
    pub(crate) fn research_token(&self, agent_id: &str, prompt: &str) -> ResearchToken<'_> {
        let token = random_token();
        self.tokens.lock().unwrap().insert(token.clone(), AgentCaller { agent: agent_id.to_string(), research: true });
        self.research.lock().unwrap().insert(token.clone(), Subagent::asked(prompt));
        ResearchToken { hub: self, agent: agent_id.to_string(), token }
    }

    fn revoke(&self, token: &str) {
        self.tokens.lock().unwrap().remove(token);
    }

    /// The agent is gone: its tokens stop working, its calls still running end, and what its
    /// app reported goes.
    pub fn forget_agent(&self, agent_id: &str) {
        self.tokens.lock().unwrap().retain(|_, caller| caller.agent != agent_id);
        self.cancel_calls(agent_id);
        self.runtime.forget(agent_id);
        if let Some(browser) = self.browser() {
            browser.forget_size(agent_id);
        }
    }

    /// Where task `agent_id`'s app sends what it did on each request, and the token it sends with.
    pub fn runtime_reporter(&self, agent_id: &str) -> Option<(String, String)> {
        let port = self.port();
        (port != 0).then(|| (format!("http://127.0.0.1:{port}{RUNTIME_PATH}"), self.runtime.token_for(agent_id)))
    }

    /// Keep a report from a task's app, under the task its token belongs to. Nothing is kept
    /// while runtime context is off.
    fn take_report(&self, request: &Request) -> Response {
        if request.method != "POST" {
            return Response::text(405, "Only POST");
        }
        if !self.agents().is_some_and(|agents| agents.runtime_context_on()) {
            return Response::json(403, &json!({ "error": "Runtime context is off in Vixen's settings." }));
        }
        // Turning it off forgets every token after the switch flips, so a report that got
        // past the check above meanwhile is either refused here or forgotten with the rest.
        let token = request.header("authorization").and_then(|value| value.strip_prefix("Bearer ")).map(str::trim).unwrap_or_default();
        match self.runtime.take(token, &request.body) {
            Ok(id) => Response::json(202, &json!({ "id": id })),
            Err(crate::runtime_context::Refused::Stranger) => Response::json(401, &json!({ "error": "This endpoint only takes reports from the apps of Vixen's tasks." })),
            Err(crate::runtime_context::Refused::Unreadable(error)) => Response::json(400, &json!({ "error": error })),
        }
    }

    /// The token coding agents outside Vixen use; None stops it working, and ends their calls
    /// still running.
    pub fn set_external_token(&self, token: Option<&str>) {
        // An empty or agent's token would let a stranger in, or let one act as an agent.
        let token = token.filter(|token| !token.is_empty() && !self.tokens.lock().unwrap().contains_key(*token));
        let changed = {
            let mut external = self.external_token.lock().unwrap();
            let changed = external.as_deref() != token;
            *external = token.map(str::to_string);
            changed
        };
        if changed {
            self.calls.lock().unwrap().retain(|_, call| {
                let external = call.agent.is_none();
                if external {
                    call.abort.abort();
                }
                !external
            });
        }
    }

    /// The caller's token and who it belongs to.
    fn caller_for(&self, request: &Request) -> Option<(String, Caller)> {
        let token = request.header("authorization")?.strip_prefix("Bearer ")?.trim();
        if token.is_empty() {
            return None;
        }
        if let Some(agent) = self.tokens.lock().unwrap().get(token).cloned() {
            return Some((token.to_string(), Caller::Agent(agent)));
        }
        if self.external_token.lock().unwrap().as_deref() == Some(token) {
            let directory = request.header(&external::DIRECTORY_HEADER.to_ascii_lowercase()).map(str::trim).filter(|directory| !directory.is_empty()).map(str::to_string);
            return Some((token.to_string(), Caller::External { directory }));
        }
        None
    }

    /// The `--mcp-config` JSON that reaches the hub with `token`.
    fn mcp_config(&self, token: &str) -> String {
        json!({ "mcpServers": { SERVER_NAME: {
            "type": "http",
            "url": format!("http://127.0.0.1:{}/mcp", self.port()),
            "headers": { "Authorization": format!("Bearer {token}") }
        } } })
        .to_string()
    }

    /// Cancel the agent's tool calls that are still running, its research sessions' too.
    pub fn cancel_calls(&self, agent_id: &str) {
        self.calls.lock().unwrap().retain(|_, call| {
            let mine = call.agent.as_deref() == Some(agent_id);
            if mine {
                call.abort.abort();
            }
            !mine
        });
    }

    // ---- MCP over streamable HTTP ------------------------------------------------------

    async fn mcp(self: &Arc<Self>, request: &Request) -> Response {
        if request.method != "POST" {
            // No server-to-client stream: every answer comes with its request.
            return Response::text(405, "Only POST");
        }
        let Some((token, caller)) = self.caller_for(request) else {
            return Response::json(
                401,
                &json!({ "error": "This MCP server only answers Vixen's agents, and coding agents while “Use Vixen in your coding agents” is on in Vixen's Settings." }),
            );
        };
        let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
            return Response::json(400, &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }));
        };
        // Coding agents outside Vixen share one token, and each counts its request ids from the
        // start: their session keeps their calls apart, so one can't cancel another's. Without a
        // session, a call can't be told apart, so it can't be cancelled either.
        let mut session = None;
        let token = match &caller {
            Caller::Agent(_) => token,
            Caller::External { .. } => {
                if let Some(known) = request.header("mcp-session-id") {
                    format!("{token} {known}")
                } else {
                    let started = random_token();
                    let scope = format!("{token} {started}");
                    session = Some(started);
                    scope
                }
            }
        };
        let initializes = |message: &Value| message["method"] == "initialize";
        let starts_session = session.is_some() && (initializes(&message) || message.as_array().is_some_and(|batch| batch.iter().any(initializes)));
        let answers = match message {
            Value::Array(batch) => {
                let mut answers = Vec::new();
                for message in batch {
                    if let Some(answer) = self.rpc(&token, &caller, &message).await {
                        answers.push(answer);
                    }
                }
                (!answers.is_empty()).then_some(Value::Array(answers))
            }
            message => self.rpc(&token, &caller, &message).await,
        };
        let mut response = match answers {
            Some(answer) => Response::json(200, &answer),
            None => Response::empty(202),
        };
        if starts_session && let Some(session) = session {
            response.headers.push(("mcp-session-id".into(), session));
        }
        response
    }

    /// Answer one JSON-RPC message; notifications get no answer.
    async fn rpc(self: &Arc<Self>, token: &str, caller: &Caller, message: &Value) -> Option<Value> {
        if message["method"] == "notifications/cancelled" {
            let key = (token.to_string(), message["params"]["requestId"].to_string());
            if let Some(call) = self.calls.lock().unwrap().remove(&key) {
                call.abort.abort();
            }
            return None;
        }
        let id = message.get("id")?.clone();
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": SERVER_NAME, "title": "Vixen", "version": env!("CARGO_PKG_VERSION") },
                "instructions": match caller {
                    Caller::Agent(_) => "Vixen's own tools: the mail Vixen catches, the local services it runs, this agent's app, a headless browser to try it in, a map of the project's code, its skills, and its fellow agents.",
                    Caller::External { .. } => external::INSTRUCTIONS,
                }
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(
                json!({ "tools": self.specs_for(caller).iter().map(|spec| json!({ "name": spec.name, "description": spec.description, "inputSchema": spec.schema })).collect::<Vec<_>>() }),
            ),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default().to_string();
                let arguments = if params["arguments"].is_object() { params["arguments"].clone() } else { json!({}) };
                let outcome = self.call_for(token, caller, &id, name, arguments).await;
                let mut content = vec![json!({ "type": "text", "text": outcome.output })];
                if let Some((media_type, data)) = outcome.image.as_ref().and_then(crate::engine::Attachment::data) {
                    content.push(json!({ "type": "image", "data": data, "mimeType": media_type }));
                }
                Ok(json!({ "content": content, "isError": outcome.is_error }))
            }
            other => Err(json!({ "code": -32601, "message": format!("Method not found: {other}") })),
        };
        Some(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
        })
    }
}

impl Hub {
    fn specs_for(&self, caller: &Caller) -> Vec<Spec> {
        let caller = match caller {
            Caller::Agent(agent) => agent,
            Caller::External { .. } => return external::specs(self),
        };
        if !caller.research {
            return tools::specs(self, &caller.agent);
        }
        let mut specs = self.agents().and_then(|agents| agents.vixen_tools(&caller.agent)).map(|vixen| worktree::research_specs(&vixen)).unwrap_or_default();
        // The code map only looks, and finding things is what a research session is for.
        if code::offered(self) {
            specs.extend(code::specs());
        }
        specs
    }

    /// Run a call as its own task, so a cancellation or the agent stopping can end it:
    /// a command it runs goes with it.
    async fn call_for(self: &Arc<Self>, token: &str, caller: &Caller, id: &Value, name: String, arguments: Value) -> Outcome {
        let key = (token.to_string(), id.to_string());
        let caller = match caller {
            Caller::Agent(agent) => agent,
            Caller::External { directory } => {
                // Its own tools, which take no agent: it can never act as one.
                let (hub, directory) = (self.clone(), directory.clone());
                let task = tokio::spawn(async move { external::call(&hub, directory.as_deref(), &name, &arguments).await });
                self.calls.lock().unwrap().insert(key.clone(), RunningCall { agent: None, abort: task.abort_handle() });
                // Switched off between signing in and here: `set_external_token` may have
                // ended the running calls before this one was among them.
                let signed_in = token.split(' ').next();
                if self.external_token.lock().unwrap().as_deref() != signed_in {
                    task.abort();
                }
                let outcome = task.await.unwrap_or_else(|_| fail("Stopped before it finished."));
                self.calls.lock().unwrap().remove(&key);
                return outcome;
            }
        };
        let (hub, caller_now) = (self.clone(), caller.clone());
        let asked = caller.research.then(|| (name.clone(), arguments.clone()));
        let task = tokio::spawn(async move {
            if let Some(refusal) = hub.agents().and_then(|agents| agents.refusal(&caller_now.agent, &name, &arguments)) {
                return fail(refusal);
            }
            if !caller_now.research {
                return tools::call(&hub, &caller_now.agent, &name, &arguments).await;
            }
            if code::is_code_tool(&name) && code::offered(&hub) {
                return looked_up(code::call(&hub, &caller_now.agent, &name, &arguments, false).await);
            }
            match hub.agents().and_then(|agents| agents.vixen_tools(&caller_now.agent)) {
                Some(vixen) => worktree::call_for_research(&hub, &caller_now.agent, &vixen, &name, &arguments).await,
                None => fail("The agent this subagent works for has stopped."),
            }
        });
        self.calls.lock().unwrap().insert(key.clone(), RunningCall { agent: Some(caller.agent.clone()), abort: task.abort_handle() });
        let outcome = task.await.unwrap_or_else(|_| fail("Stopped before it finished."));
        self.calls.lock().unwrap().remove(&key);
        if let Some((name, arguments)) = asked
            && let Some(did) = self.research.lock().unwrap().get_mut(token)
        {
            did.used(&name, &arguments, &outcome.output, outcome.is_error);
        }
        outcome
    }
}

/// The hub as the agent manager sees it: tools for both runtimes.
pub struct HubTools(pub Arc<Hub>);

impl HubTools {
    /// Vixen's tools a coding CLI may run for agent `agent_id` without asking: those its
    /// permission mode allows, less those the project's rules never allow. The hub refuses a
    /// denied call in any case (see `call_for`); left out here, the CLI asks Vixen first too.
    fn pre_approved(&self, agent_id: &str, permission_mode: &str) -> Vec<String> {
        let rules = self.0.agents().and_then(|agents| agents.rules_for(agent_id));
        let denied = |name: &str| rules.as_ref().is_some_and(|(rules, root)| matches!(rules.decide(name, &json!({}), root), Some(Ruling::Deny(_))));
        tools::specs(&self.0, agent_id)
            .into_iter()
            .filter(|spec| tools::decide(permission_mode, &spec.name, &json!({})) == Decision::Allow && !denied(&spec.name))
            .map(|spec| spec.name)
            .collect()
    }
}

impl AgentTools for HubTools {
    fn extras(&self, agent_id: &str) -> Option<Arc<dyn Extras>> {
        Some(Arc::new(EngineTools { hub: self.0.clone(), agent: agent_id.to_string(), subagent: false }))
    }

    fn claude_code(&self, agent_id: &str, permission_mode: &str) -> Option<(String, Vec<String>)> {
        let port = self.0.port();
        if port == 0 {
            return None;
        }
        let config = self.0.mcp_config(&self.0.token_for(agent_id));
        let allowed = self.pre_approved(agent_id, permission_mode).into_iter().map(|name| format!("mcp__{SERVER_NAME}__{name}")).collect();
        Some((config, allowed))
    }

    fn mcp(&self, agent_id: &str, permission_mode: &str) -> Option<crate::agents::cli::McpAccess> {
        let port = self.0.port();
        if port == 0 {
            return None;
        }
        let allowed = self.pre_approved(agent_id, permission_mode);
        Some(crate::agents::cli::McpAccess { url: format!("http://127.0.0.1:{port}/mcp"), token: self.0.token_for(agent_id), allowed })
    }

    fn instructions(&self, agent_id: &str) -> String {
        tools::instructions(&self.0, agent_id)
    }

    fn decide(&self, agent_id: &str, permission_mode: &str, name: &str, input: &Value) -> Decision {
        if tools::is_ours(&self.0, agent_id, name) {
            return tools::decide(permission_mode, name, input);
        }
        // Commands of an agent on Vixen's tools run in Vixen's sandbox when it's on.
        let sandboxed = self.0.agents().and_then(|agents| agents.vixen_tools(agent_id)).is_some_and(|vixen| vixen.toolbox.sandbox.is_some());
        crate::engine::tools::decide_in(permission_mode, name, input, sandboxed)
    }

    fn stopped(&self, agent_id: &str) {
        self.0.cancel_calls(agent_id);
    }

    fn removed(&self, agent_id: &str) {
        self.0.forget_agent(agent_id);
    }

    fn browser(&self) -> Option<Arc<crate::browser::Browser>> {
        self.0.browser().cloned()
    }

    fn runtime_reporter(&self, agent_id: &str) -> Option<(String, String)> {
        self.0.runtime_reporter(agent_id)
    }

    fn runtime_context_off(&self) {
        self.0.runtime.forget_all();
    }
}

struct EngineTools {
    hub: Arc<Hub>,
    agent: String,
    /// For a subagent of the agent: its lookups count toward no savings.
    subagent: bool,
}

impl Extras for EngineTools {
    fn specs(&self) -> Vec<Spec> {
        tools::specs(&self.hub, &self.agent)
    }

    fn decide(&self, mode: &str, name: &str, input: &Value) -> Option<Decision> {
        tools::is_ours(&self.hub, &self.agent, name).then(|| tools::decide(mode, name, input))
    }

    fn call<'a>(&'a self, name: &'a str, input: &'a Value) -> BoxFuture<'a, Option<Outcome>> {
        Box::pin(async move {
            if !tools::is_ours(&self.hub, &self.agent, name) {
                return None;
            }
            if self.subagent && code::is_code_tool(name) {
                return Some(looked_up(code::call(&self.hub, &self.agent, name, input, false).await));
            }
            Some(tools::call(&self.hub, &self.agent, name, input).await)
        })
    }

    fn after<'a>(&'a self, name: &'a str, input: &'a Value, outcome: Outcome) -> BoxFuture<'a, Outcome> {
        Box::pin(steer::steer(&self.hub, &self.agent, name, input, outcome))
    }

    fn for_subagent(&self) -> Arc<dyn Extras> {
        Arc::new(EngineTools { hub: self.hub.clone(), agent: self.agent.clone(), subagent: true })
    }
}

/// What a caller gets for a lookup in the code map.
fn looked_up(answer: Result<String, String>) -> Outcome {
    match answer {
        Ok(text) => crate::engine::tools::ok(text),
        Err(text) => fail(text),
    }
}

/// Whether `authority` (`host` or `host:port`, from a Host header or an origin) is this Mac.
/// The host is compared whole: `localhost.evil.com` is a web page's, however it begins.
fn is_local_authority(authority: &str) -> bool {
    // `[::1]:2580` or `localhost:2580`, each with or without its port.
    let (host, rest) = match authority.strip_prefix('[') {
        Some(bracketed) => match bracketed.split_once(']') {
            Some(split) => split,
            None => return false,
        },
        None => authority.find(':').map_or((authority, ""), |at| authority.split_at(at)),
    };
    let port_ok = rest.is_empty() || rest.strip_prefix(':').is_some_and(|port| port.parse::<u16>().is_ok());
    port_ok && matches!(host.to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "::1")
}

/// A number of seconds, as a person would write it.
pub(crate) fn seconds(count: u64) -> String {
    if count == 1 { "1 second".into() } else { format!("{count} seconds") }
}

pub(crate) fn random_token() -> String {
    let mut bytes = [0u8; 24];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = file.read_exact(&mut bytes);
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod tests;

//! Vixen's hub: a small HTTP server on 127.0.0.1 that gives agents Vixen's own tools. Claude
//! Code reaches them as an MCP server; agents in Vixen's engine call the same tools directly.

pub mod http;
pub mod team;
mod tools;

use crate::agents::{AgentManager, AgentTools};
use crate::engine::tools::{BoxFuture, Decision, Extras, Outcome, Spec};
use crate::mail::{MailStore, MailSummary};
use crate::services::ServiceView;
use http::{Request, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tokio::sync::broadcast;

/// Where the hub listens unless that port is taken.
pub const DEFAULT_PORT: u16 = 2580;
const SERVER_NAME: &str = "vixen";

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
    /// Each agent's secret for the MCP endpoint, so one agent can't act as another.
    tokens: Mutex<HashMap<String, String>>,
    port: AtomicU16,
    mail_events: broadcast::Sender<MailSummary>,
}

impl Hub {
    pub fn new(mail: Arc<MailStore>, services: Arc<dyn Services>) -> Arc<Self> {
        let (mail_events, _) = broadcast::channel(64);
        Arc::new(Self { mail, services, agents: OnceLock::new(), tokens: Mutex::new(HashMap::new()), port: AtomicU16::new(0), mail_events })
    }

    pub fn set_agents(&self, agents: &Arc<AgentManager>) {
        let _ = self.agents.set(Arc::downgrade(agents));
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
        let host = request.header("host").unwrap_or_default();
        let local_host = host.starts_with("127.0.0.1") || host.starts_with("localhost") || host.starts_with("[::1]");
        let origin_ok = request.header("origin").is_none_or(|origin| origin.starts_with("http://127.0.0.1") || origin.starts_with("http://localhost"));
        if !local_host || !origin_ok {
            return Response::text(403, "Vixen's hub only answers programs on this Mac.");
        }
        match request.path.as_str() {
            "/mcp" => self.mcp(&request).await,
            "/" => Response::json(200, &json!({ "name": "Vixen", "mcp": "/mcp" })),
            _ => match crate::hub::tools::api(&self, &request).await {
                Some(response) => response,
                None => Response::text(404, "Not found"),
            },
        }
    }

    /// The token an agent's MCP client signs in with.
    pub fn token_for(&self, agent_id: &str) -> String {
        let mut tokens = self.tokens.lock().unwrap();
        if let Some((token, _)) = tokens.iter().find(|(_, id)| *id == agent_id) {
            return token.clone();
        }
        let token = random_token();
        tokens.insert(token.clone(), agent_id.to_string());
        token
    }

    fn agent_for(&self, request: &Request) -> Option<String> {
        let token = request.header("authorization")?.strip_prefix("Bearer ")?.trim();
        self.tokens.lock().unwrap().get(token).cloned()
    }

    // ---- MCP over streamable HTTP ------------------------------------------------------

    async fn mcp(self: &Arc<Self>, request: &Request) -> Response {
        if request.method != "POST" {
            // No server-to-client stream: every answer comes with its request.
            return Response::text(405, "Only POST");
        }
        let Some(agent) = self.agent_for(request) else {
            return Response::json(401, &json!({ "error": "This MCP server is only for Vixen's agents." }));
        };
        let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
            return Response::json(400, &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }));
        };
        let answers = match message {
            Value::Array(batch) => {
                let mut answers = Vec::new();
                for message in batch {
                    if let Some(answer) = self.rpc(&agent, &message).await {
                        answers.push(answer);
                    }
                }
                (!answers.is_empty()).then_some(Value::Array(answers))
            }
            message => self.rpc(&agent, &message).await,
        };
        match answers {
            Some(answer) => Response::json(200, &answer),
            None => Response::empty(202),
        }
    }

    /// Answer one JSON-RPC message; notifications get no answer.
    async fn rpc(self: &Arc<Self>, agent: &str, message: &Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": SERVER_NAME, "title": "Vixen", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Vixen's own tools: the mail Vixen catches, the local services it runs, this agent's app and its fellow agents."
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(
                json!({ "tools": tools::specs(self, agent).iter().map(|spec| json!({ "name": spec.name, "description": spec.description, "inputSchema": spec.schema })).collect::<Vec<_>>() }),
            ),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let arguments = if params["arguments"].is_object() { params["arguments"].clone() } else { json!({}) };
                let outcome = tools::call(self, agent, name, &arguments).await;
                Ok(json!({ "content": [{ "type": "text", "text": outcome.output }], "isError": outcome.is_error }))
            }
            other => Err(json!({ "code": -32601, "message": format!("Method not found: {other}") })),
        };
        Some(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
        })
    }
}

/// The hub as the agent manager sees it: tools for both runtimes.
pub struct HubTools(pub Arc<Hub>);

impl AgentTools for HubTools {
    fn extras(&self, agent_id: &str) -> Option<Arc<dyn Extras>> {
        Some(Arc::new(EngineTools { hub: self.0.clone(), agent: agent_id.to_string() }))
    }

    fn claude_code(&self, agent_id: &str, permission_mode: &str) -> Option<(String, Vec<String>)> {
        let port = self.0.port();
        if port == 0 {
            return None;
        }
        let config = json!({ "mcpServers": { SERVER_NAME: {
            "type": "http",
            "url": format!("http://127.0.0.1:{port}/mcp"),
            "headers": { "Authorization": format!("Bearer {}", self.0.token_for(agent_id)) }
        } } });
        let allowed = tools::specs(&self.0, agent_id)
            .into_iter()
            .filter(|spec| tools::decide(permission_mode, &spec.name, &json!({})) == Decision::Allow)
            .map(|spec| format!("mcp__{SERVER_NAME}__{}", spec.name))
            .collect();
        Some((config.to_string(), allowed))
    }

    fn instructions(&self, agent_id: &str) -> String {
        tools::instructions(&self.0, agent_id)
    }
}

struct EngineTools {
    hub: Arc<Hub>,
    agent: String,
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
            Some(tools::call(&self.hub, &self.agent, name, input).await)
        })
    }
}

fn random_token() -> String {
    let mut bytes = [0u8; 24];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = file.read_exact(&mut bytes);
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests;

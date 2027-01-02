//! The tools Vixen gives its agents: the mail it caught, the services it runs, the agent's
//! own app, the map of its code, and the skills for it. Engine agents call them directly;
//! Claude Code agents through MCP.

use super::{Hub, browser, code, conversations, github, questions, requests, skills, tasks, team, worktree};
use crate::agents::environment::MAIL_USER_PREFIX;
use crate::engine::side;
use crate::engine::tools::{Decision, Outcome, Spec, fail, html_to_text, ok};
use crate::mail::MailSummary;
use crate::webhooks::WebhookSummary;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const MAIL_LIST_LIMIT: usize = 20;
pub(super) const MAX_WAIT: u64 = 120;
const DEV_LOG_TAIL: usize = 60;

pub(super) struct Def {
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) schema: fn() -> Value,
    /// Only looks: runs without asking in every permission mode.
    read_only: bool,
}

pub(super) const DEFS: &[Def] = &[
    Def {
        name: "environment",
        description: "Describe this worktree's app as Vixen set it up: its URL and port, its own database, the SMTP username its mail is tagged with, whether its dev server runs, and Vixen's local services with their ports.",
        schema: || json!({"type": "object", "properties": {}}),
        read_only: true,
    },
    Def {
        name: "mail_list",
        description: "List the newest mails Vixen's mail catcher caught. By default only mail this worktree's app sent; set all to see every app's.",
        schema: || {
            json!({"type": "object", "properties": {
                "to": {"type": "string", "description": "Only mail to an address containing this."},
                "subject": {"type": "string", "description": "Only mail whose subject contains this."},
                "all": {"type": "boolean", "description": "Include mail other apps sent."},
                "limit": {"type": "integer", "description": "At most this many (default 20)."}
            }})
        },
        read_only: true,
    },
    Def {
        name: "mail_read",
        description: "Read one caught mail: its headers, its text (HTML turned into text), its links and attachments. Use it to follow a password reset or verification link, for example.",
        schema: || json!({"type": "object", "properties": {"id": {"type": "string", "description": "The mail's id from mail_list."}}, "required": ["id"]}),
        read_only: true,
    },
    Def {
        name: "mail_wait",
        description: "Wait for a mail and read it: the first one that arrived in the last minute and no wait returned yet, or else the next to arrive. Call it right after the action that sends the mail. Gives up after timeout_seconds.",
        schema: || {
            json!({"type": "object", "properties": {
                "to": {"type": "string", "description": "Only mail to an address containing this."},
                "subject": {"type": "string", "description": "Only mail whose subject contains this."},
                "all": {"type": "boolean", "description": "Also mail other apps send."},
                "timeout_seconds": {"type": "integer", "description": "How long to wait (default 30, at most 120)."}
            }})
        },
        read_only: true,
    },
    Def {
        name: "mail_clear",
        description: "Delete the mail this worktree's app sent (or, with all, every caught mail), to start a check from an empty inbox.",
        schema: || json!({"type": "object", "properties": {"all": {"type": "boolean", "description": "Delete every app's mail, not only this one's."}}}),
        read_only: false,
    },
    Def {
        name: "webhook_list",
        description: "List the newest webhooks Vixen caught (from Mollie, Stripe and the like) with the status this worktree's app answered. By default only those sent to this worktree's app; set all to see every app's.",
        schema: || {
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Only webhooks whose path contains this, such as /webhooks/mollie."},
                "all": {"type": "boolean", "description": "Include webhooks sent to other apps."},
                "limit": {"type": "integer", "description": "At most this many (default 20)."}
            }})
        },
        read_only: true,
    },
    Def {
        name: "webhook_read",
        description: "Read one caught webhook: the request as it came (method, path, headers, body) and what the app answered (status, headers, the start of its body).",
        schema: || json!({"type": "object", "properties": {"id": {"type": "string", "description": "The webhook's id from webhook_list."}}, "required": ["id"]}),
        read_only: true,
    },
    Def {
        name: "webhook_wait",
        description: "Wait for a webhook to this worktree's app and read it: the first that arrived in the last minute and no wait returned yet, or else the next to arrive. Call it right after the action that makes the provider send one, such as paying in a test checkout. Gives up after timeout_seconds.",
        schema: || {
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Only webhooks whose path contains this."},
                "all": {"type": "boolean", "description": "Also webhooks to other apps."},
                "timeout_seconds": {"type": "integer", "description": "How long to wait (default 30, at most 120)."}
            }})
        },
        read_only: true,
    },
    Def {
        name: "webhook_replay",
        description: "Send a caught webhook to its app again, exactly as it came, for example after fixing the code that handles it. Returns the app's new answer.",
        schema: || json!({"type": "object", "properties": {"id": {"type": "string", "description": "The webhook's id from webhook_list."}}, "required": ["id"]}),
        read_only: false,
    },
    Def {
        name: "services",
        description: "List Vixen's local services (MySQL, PostgreSQL, Redis, S3 storage, …): installed or not, running or not, their ports and connection URLs (user root, no password), and the keys of those that ask for one.",
        schema: || json!({"type": "object", "properties": {}}),
        read_only: true,
    },
    Def {
        name: "service_start",
        description: "Start one of Vixen's local services and wait until it accepts connections.",
        schema: || json!({"type": "object", "properties": {"service": {"type": "string", "description": "Its id from services, such as mysql or redis."}}, "required": ["service"]}),
        read_only: false,
    },
    Def {
        name: "service_stop",
        description: "Stop one of Vixen's local services. Other agents and the user may be using it; only stop one you started.",
        schema: || json!({"type": "object", "properties": {"service": {"type": "string", "description": "Its id from services."}}, "required": ["service"]}),
        read_only: false,
    },
    Def {
        name: "database_create",
        description: "Create a database on one of Vixen's local database servers (mysql or postgres), or a bucket in its S3 storage (s3).",
        schema: || {
            json!({"type": "object", "properties": {
                "service": {"type": "string", "description": "mysql, postgres or s3."},
                "name": {"type": "string", "description": "Letters, digits and underscores; for a bucket, small letters, digits and hyphens."}
            }, "required": ["service", "name"]})
        },
        read_only: false,
    },
    Def {
        name: "dev_server",
        description: "Run this worktree's app on its own port so you can try it in the browser, or with WebFetch or curl: start (waits until it answers and returns the URL), stop, status, or logs (its recent output).",
        schema: || json!({"type": "object", "properties": {"action": {"type": "string", "enum": ["start", "stop", "status", "logs"]}}, "required": ["action"]}),
        read_only: false,
    },
];

/// Vixen's tools for an agent: the worktree's own first, for a Claude Code agent on Vixen's tools.
pub fn specs(hub: &Hub, agent: &str) -> Vec<Spec> {
    let mut specs: Vec<Spec> = hub.agents().and_then(|agents| agents.vixen_tools(agent)).map(|vixen| worktree::specs(&vixen)).unwrap_or_default();
    // A coding CLI on its own tools hands its plan over here.
    if hub.agents().is_some_and(|agents| agents.plans_on_hub(agent)) {
        specs.push(crate::engine::plan::exit_plan_spec());
    }
    specs.extend(DEFS.iter().map(|def| Spec { name: def.name.into(), description: def.description.into(), schema: (def.schema)() }));
    if code::offered(hub) {
        specs.extend(code::specs());
    }
    if skills::offered(hub, agent) {
        specs.extend(skills::specs());
    }
    if browser::offered(hub) {
        specs.extend(browser::specs());
    }
    if requests::offered(hub) {
        specs.extend(requests::specs());
    }
    if github::offered(hub, agent) {
        specs.extend(github::specs());
    }
    if team::offered(hub, agent) {
        let models: Vec<String> = hub.agents().map(|agents| agents.offered_models().into_iter().map(|(name, _)| name).collect()).unwrap_or_default();
        specs.extend(team::specs(&models));
    }
    specs.extend(tasks::specs(hub, agent));
    if conversations::offered(hub, agent) {
        specs.extend(conversations::specs());
    }
    if questions::offered(hub, agent) {
        specs.extend(questions::specs());
    }
    if hub.agents().is_some_and(|agents| agents.only_reads(agent)) {
        // These two look or change by what they're given: each call is judged by itself.
        specs.retain(|spec| matches!(spec.name.as_str(), "Bash" | "dev_server") || side::refusal(&spec.name, &json!({})).is_none());
    }
    specs
}

pub fn is_ours(hub: &Hub, agent: &str, name: &str) -> bool {
    DEFS.iter().any(|def| def.name == name)
        || (code::is_code_tool(name) && code::offered(hub))
        || (skills::is_skill_tool(name) && skills::offered(hub, agent))
        || (browser::is_browser_tool(name) && browser::offered(hub))
        || (requests::is_request_tool(name) && requests::offered(hub))
        // Without looking at the project's remote each time: a call says when there's none.
        || (github::is_github_tool(name) && hub.agents().is_some())
        || (team::DEFS.iter().any(|def| def.name == name) && team::offered(hub, agent))
        || tasks::offered(hub, agent, name)
        || (conversations::is_conversation_tool(name) && conversations::offered(hub, agent))
        || (questions::is_question_tool(name) && questions::offered(hub, agent))
}

/// Whether a side conversation may call Vixen's tool `name`: those that only look, but for
/// waiting for a mail or webhook, which would take it from the task that waits for it.
pub fn side_may_call(name: &str, input: &Value) -> bool {
    DEFS.iter().any(|def| def.name == name && def.read_only && !name.ends_with("_wait"))
        || code::is_code_tool(name)
        || skills::is_skill_tool(name)
        || requests::is_request_tool(name)
        || tasks::DEFS.iter().chain(conversations::DEFS).any(|def| def.name == name && def.read_only)
        || github::is_github_tool(name)
        || (name == "dev_server" && matches!(input["action"].as_str(), Some("status" | "logs")))
}

/// Looking runs straight away; changing things asks first in the ask-first mode, and while planning.
/// Looking on GitHub reaches the web, so it asks when `WebFetch` does.
pub fn decide(mode: &str, name: &str, input: &Value) -> Decision {
    if github::is_github_tool(name) {
        return crate::engine::tools::decide(mode, "WebFetch", input);
    }
    let read_only = DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || team::DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || browser::DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || code::DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || skills::DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || requests::DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || tasks::DEFS.iter().chain(conversations::DEFS).chain(questions::DEFS).any(|def| def.name == name && def.read_only)
        || (name == "dev_server" && matches!(input["action"].as_str(), Some("status" | "logs")));
    if read_only || !matches!(mode, "default" | crate::engine::plan::PLAN) { Decision::Allow } else { Decision::Ask }
}

/// For the agent's system prompt.
pub fn instructions(hub: &Hub, agent: &str) -> String {
    let team = if team::offered(hub, agent) { "\n- agent_spawn, agent_list, agent_wait, agent_read, agent_send, agent_merge and agent_discard run your team." } else { "" };
    let code = if code::offered(hub) {
        "\n- code_search, code_symbols, code_outline, code_references, code_related and code_map look things up in Vixen's map of the project's code, kept up to date with your worktree. Reach for them first, before Read, Grep or a shell command: code_search with a question when you don't know the names yet, code_symbols to get the code of definitions you know by name, several at once, with what uses, tests and is called by each, code_references for every use of one, code_outline to see what a file defines before you read it. For other lines, Read only those you need, with offset and limit. Read a whole code file, or print it with cat or sed, only when a lookup can't tell you what you need: a long file costs far more than its outline."
    } else {
        ""
    };
    let github = if github::offered(hub, agent) { github::INSTRUCTIONS } else { "" };
    let skills = skills::instructions(hub, agent);
    if hub.agents().is_some_and(|agents| agents.only_reads(agent)) {
        return format!("{code}{github}{skills}");
    }
    let browser = if browser::offered(hub) { browser::INSTRUCTIONS } else { "" };
    let tasks = tasks::instructions(hub, agent);
    let requests = if requests::offered(hub) { requests::INSTRUCTIONS } else { "" };
    let questions = if questions::offered(hub, agent) { questions::INSTRUCTIONS } else { "" };
    format!(
        "{}{code}{browser}{requests}{github}{team}{tasks}{questions}{skills}",
        "\n\nVixen's own tools (for Claude Code they are the `vixen` MCP server):\n\
     - Mail the app sends is caught by Vixen, never delivered. Check it with mail_list, mail_read and mail_wait, for example to follow a verification or password reset link while testing.\n\
     - services lists Vixen's local MySQL, PostgreSQL, Redis and so on; service_start starts one if the app needs it.\n\
     - dev_server runs this worktree's app on its own port, so you can check pages with WebFetch or curl.\n\
     - Webhooks from services such as Mollie or Stripe reach the app through Vixen's tunnel, when the user has it switched on. webhook_list, webhook_read and webhook_wait show what came in and how the app answered; webhook_replay sends one again.\n\
     - environment says how this worktree's app is set up."
    )
}

pub async fn call(hub: &Hub, agent: &str, name: &str, input: &Value) -> Outcome {
    let mut looks_at = agent.to_string();
    if let Some(agents) = hub.agents().filter(|agents| agents.only_reads(agent)) {
        if let Some(refusal) = side::refusal(name, input) {
            return fail(refusal);
        }
        looks_at = agents.looks_at(agent);
    }
    if worktree::is_worktree_tool(name)
        && let Some(vixen) = hub.agents().and_then(|agents| agents.vixen_tools(agent))
    {
        return worktree::call(hub, agent, &vixen, name, input).await;
    }
    if name == crate::engine::plan::EXIT_PLAN
        && let Some(agents) = hub.agents()
    {
        return match agents.hand_over_plan(agent, input.clone()).await {
            Ok(text) => crate::engine::tools::ok(text),
            Err(text) => crate::engine::tools::fail(text),
        };
    }
    if name == "browser_screenshot" && browser::offered(hub) {
        return browser::screenshot(hub, agent, input).await;
    }
    let text = |key: &str| input[key].as_str().map(str::trim).filter(|value| !value.is_empty()).map(str::to_string);
    let result = match name {
        "environment" => Ok(environment(hub, &looks_at)),
        "mail_list" => Ok(mail_list(hub, &looks_at, input)),
        "mail_read" => match text("id") {
            Some(id) => mail_read(hub, &id),
            None => Err("id is required.".to_string()),
        },
        "mail_wait" => mail_wait(hub, agent, input).await,
        "mail_clear" => mail_clear(hub, agent, input["all"].as_bool().unwrap_or(false)),
        "webhook_list" => webhook_list(hub, &looks_at, input),
        "webhook_read" => match text("id") {
            Some(id) => webhook_read(hub, &id),
            None => Err("id is required.".to_string()),
        },
        "webhook_wait" => webhook_wait(hub, agent, input).await,
        "webhook_replay" => match (text("id"), hub.webhooks()) {
            (Some(id), Some(webhooks)) => match webhooks.replay(&id).await {
                Ok(webhook) => webhook_read(hub, &webhook.id),
                Err(error) => Err(error),
            },
            (None, _) => Err("id is required.".to_string()),
            (_, None) => Err(NO_WEBHOOKS.to_string()),
        },
        "services" | "service_start" | "service_stop" | "database_create" => service_call(hub, name, input).await,
        "dev_server" => dev_server(hub, &looks_at, text("action").as_deref().unwrap_or("status")).await,
        _ if code::is_code_tool(name) && code::offered(hub) => code::call(hub, agent, name, input, true).await,
        _ if skills::is_skill_tool(name) && skills::offered(hub, agent) => skills::call(hub, agent, name, input).await,
        _ if browser::is_browser_tool(name) && browser::offered(hub) => browser::call(hub, agent, name, input).await,
        _ if requests::is_request_tool(name) && requests::offered(hub) => requests::call(hub, &looks_at, name, input),
        _ if github::is_github_tool(name) => github::call(hub, agent, name, input).await,
        _ if team::DEFS.iter().any(|def| def.name == name) && team::offered(hub, agent) => match hub.agents() {
            Some(agents) => team::call(&agents, agent, name, input).await,
            None => Err("Vixen's agents aren't available.".to_string()),
        },
        _ if tasks::offered(hub, agent, name) => tasks::call(hub, agent, name, input).await,
        _ if conversations::is_conversation_tool(name) && conversations::offered(hub, agent) => match hub.agents() {
            Some(agents) => conversations::call(agents, agent, name, input).await,
            None => Err("Vixen's agents aren't available.".to_string()),
        },
        _ if questions::is_question_tool(name) && questions::offered(hub, agent) => match hub.agents() {
            Some(agents) => agents.ask_user(agent, input).await,
            None => Err("Vixen's agents aren't available.".to_string()),
        },
        _ => Err(format!("There is no Vixen tool called {name}.")),
    };
    match result {
        Ok(output) => ok(output),
        Err(error) => fail(error),
    }
}

/// The tools on Vixen's services, which belong to no agent.
pub(super) const SERVICE_TOOLS: &[&str] = &["services", "service_start", "service_stop", "database_create"];

/// Run one of `SERVICE_TOOLS`.
pub(super) async fn service_call(hub: &Hub, name: &str, input: &Value) -> Result<String, String> {
    let text = |key: &str| input[key].as_str().map(str::trim).filter(|value| !value.is_empty()).map(str::to_string);
    match name {
        "services" => Ok(services(hub)),
        "service_start" => match text("service") {
            Some(id) => hub.services.start(&id).await.map(|()| format!("{id} is running.")),
            None => Err("service is required.".to_string()),
        },
        "service_stop" => match text("service") {
            Some(id) => hub.services.stop(&id).map(|()| format!("Stopping {id}.")),
            None => Err("service is required.".to_string()),
        },
        "database_create" => match (text("service"), text("name")) {
            (Some(service), Some(name)) => match hub.services.start(&service).await {
                Ok(()) => hub.services.create_database(&service, &name).await,
                Err(error) => Err(error),
            },
            _ => Err("service and name are required.".to_string()),
        },
        _ => Err(format!("There is no Vixen tool called {name}.")),
    }
}

/// The SMTP username this agent's app signs in with, if it has one.
fn mail_user(hub: &Hub, agent: &str) -> Option<String> {
    hub.agents()?.agent(agent).ok()?.env.mail_user
}

/// The line about what Vixen set in the agent's `.env`, if anything. The webhook address
/// changes with each tunnel, so only the current one, on its own line, is shown, even for
/// agents saved while it was still recorded here.
pub(super) fn set_by_vixen(changed: &[(String, String)], in_git: bool) -> Option<String> {
    let set: Vec<String> = changed.iter().filter(|(key, _)| key != crate::webhooks::ENV_KEY).map(|(key, value)| format!("{key}={value}")).collect();
    (!set.is_empty()).then(|| {
        format!("{}: {}", if in_git { "Given to the app and your commands as environment variables, as git tracks the .env" } else { "Set in .env by Vixen" }, set.join(", "))
    })
}

fn environment(hub: &Hub, agent: &str) -> String {
    let mut lines = Vec::new();
    match hub.agents().and_then(|agents| agents.agent(agent).ok()) {
        Some(found) => {
            let env = &found.env;
            lines.push(format!("Worktree: {} (branch {})", found.worktree.display(), found.branch));
            match env.url() {
                Some(url) => {
                    lines.push(format!("App URL: {url}"));
                    lines.extend(env.plain_url().filter(|plain| *plain != url).map(|plain| format!("The same app without HTTPS: {plain}")));
                }
                None => lines.push("App URL: none (Vixen found no free port)".into()),
            }
            match &env.database {
                Some(database) => {
                    let from = env.filled_from.as_ref().map(|from| format!(", started as a copy of a snapshot of {from}")).unwrap_or_default();
                    lines.push(format!("Own database: {} ({} on port {}){from}", database.name, database.connection, database.port));
                }
                None => lines.push("Own database: none; it uses what the .env says".into()),
            }
            if let Some(database) = &env.test_database {
                lines.push(format!("Own database for tests: {}, in .env.testing", database.name));
            } else if let Some(name) = &env.shared_test_database {
                lines.push(format!("Database for tests: {name}, which .env.testing names and other agents share"));
            }
            if let Some(user) = &env.mail_user {
                lines.push(format!("Mail: caught by Vixen, tagged with SMTP username {user}"));
            }
            if let Some(webhooks) = hub.webhooks().filter(|_| env.port.is_some()) {
                let (public, local) = webhooks.target_urls(&format!("agent:{agent}"));
                match public {
                    Some(url) => lines.push(format!("Webhooks: providers reach this app at {url}/<the app's path>; it's in the .env as {}", crate::webhooks::ENV_KEY)),
                    None => lines.push("Webhooks: Vixen's tunnel is off; the user switches it on in Vixen's Webhooks view.".into()),
                }
                if let Some(local) = local {
                    lines.push(format!("Webhooks on this Mac: {local}/<the app's path> reaches the app through Vixen's catcher, without the tunnel"));
                }
            }
            lines.extend(set_by_vixen(&env.changed, env.env_in_git));
            if super::requests::offered(hub) {
                lines.push("Runtime context: on; request_list and request_read show what each request to the app did, once its dev server was started with it on".into());
            }
            if let Some(dev) = hub.agents().and_then(|agents| agents.dev_server(agent).ok()) {
                lines.push(format!(
                    "Dev server: {}{}",
                    if dev.running { "running" } else { "stopped" },
                    dev.command.map(|command| format!(" ({command})")).unwrap_or_else(|| " (no command known; the user can set one in the project's settings)".into())
                ));
            }
        }
        None => lines.push("This agent isn't known to Vixen.".into()),
    }
    lines.push(String::new());
    lines.push(services(hub));
    lines.join("\n")
}

pub(super) fn matches(mail: &MailSummary, to: Option<&str>, subject: Option<&str>, user: Option<&str>) -> bool {
    let to_ok = to.is_none_or(|to| {
        let to = to.to_lowercase();
        mail.to.iter().chain(&mail.envelope_to).any(|address| address.to_lowercase().contains(&to))
    });
    let subject_ok = subject.is_none_or(|subject| mail.subject.to_lowercase().contains(&subject.to_lowercase()));
    let user_ok = user.is_none_or(|user| mail.smtp_user.as_deref() == Some(user));
    to_ok && subject_ok && user_ok
}

pub(super) fn line(mail: &MailSummary) -> String {
    format!("{}  {}  from {}  to {}  “{}”", mail.id, mail.received_at.get(..19).unwrap_or(&mail.received_at).replace('T', " "), mail.from, mail.to.join(", "), mail.subject)
}

fn mail_list(hub: &Hub, agent: &str, input: &Value) -> String {
    let user = if input["all"].as_bool().unwrap_or(false) { None } else { mail_user(hub, agent) };
    let limit = input["limit"].as_u64().and_then(|limit| usize::try_from(limit).ok()).unwrap_or(MAIL_LIST_LIMIT).clamp(1, 200);
    let found: Vec<MailSummary> = hub.mail.list().into_iter().filter(|mail| matches(mail, input["to"].as_str(), input["subject"].as_str(), user.as_deref())).take(limit).collect();
    if found.is_empty() {
        return if user.is_some() { "No caught mail from this worktree's app. Set all to see other apps' mail.".into() } else { "No caught mail.".into() };
    }
    let mut out = format!("{} newest first:\n", if found.len() == 1 { "1 mail".to_string() } else { format!("{} mails", found.len()) });
    out.push_str(&found.iter().map(line).collect::<Vec<_>>().join("\n"));
    out
}

pub(super) fn mail_read(hub: &Hub, id: &str) -> Result<String, String> {
    let detail = hub.mail.peek(id)?;
    let summary = &detail.summary;
    let mut out = format!("From: {}\nTo: {}\nSubject: {}\nReceived: {}\n", summary.from, summary.to.join(", "), summary.subject, summary.received_at);
    if !detail.cc.is_empty() {
        out.push_str(&format!("Cc: {}\n", detail.cc.join(", ")));
    }
    if let Some(user) = &summary.smtp_user {
        out.push_str(&format!("Sent by the app signed in as: {user}\n"));
    }
    let body = match (&detail.text, &detail.html) {
        (Some(text), _) if !text.trim().is_empty() => text.clone(),
        (_, Some(html)) => html_to_text(html),
        _ => String::new(),
    };
    out.push_str(&format!("\n{}\n", body.trim()));
    if let Some(html) = &detail.html {
        let links = crate::mail::links(html);
        if !links.is_empty() {
            out.push_str(&format!("\nLinks:\n{}\n", links.iter().map(|link| format!("- {link}")).collect::<Vec<_>>().join("\n")));
        }
    }
    if !detail.issues.is_empty() {
        let issues: Vec<String> = detail.issues.iter().map(|issue| format!("- {}: {}", issue.title, issue.detail)).collect();
        out.push_str(&format!("\nWhat common mail apps will get wrong:\n{}\n", issues.join("\n")));
    }
    if !detail.attachments.is_empty() {
        out.push_str(&format!(
            "\nAttachments:\n{}\n",
            detail.attachments.iter().map(|a| format!("- {} ({}, {} bytes)", a.name, a.content_type, a.size)).collect::<Vec<_>>().join("\n")
        ));
    }
    Ok(out)
}

async fn mail_wait(hub: &Hub, agent: &str, input: &Value) -> Result<String, String> {
    let all = input["all"].as_bool().unwrap_or(false);
    let user = if all { None } else { mail_user(hub, agent) };
    // Another agent's app sent it, which that agent may be waiting for.
    let not_its_own = |mail: &MailSummary| !all && user.is_none() && hub.agents().is_some() && mail.smtp_user.as_deref().is_some_and(|user| user.starts_with(MAIL_USER_PREFIX));
    let timeout = input["timeout_seconds"].as_u64().unwrap_or(30).clamp(1, MAX_WAIT);
    let (to, subject) = (input["to"].as_str().map(str::to_string), input["subject"].as_str().map(str::to_string));
    match hub.wait_for_mail(Duration::from_secs(timeout), |mail| !not_its_own(mail) && matches(mail, to.as_deref(), subject.as_deref(), user.as_deref())).await {
        Some(mail) => mail_read(hub, &mail.id),
        None => Err(format!(
            "No matching mail arrived within {}.{}",
            super::seconds(timeout),
            if user.is_some() { " Only mail from this worktree's app counts unless all is set." } else { "" }
        )),
    }
}

fn mail_clear(hub: &Hub, agent: &str, all: bool) -> Result<String, String> {
    let user = if all { None } else { mail_user(hub, agent) };
    if user.is_none() && !all {
        // Without a name of its own to go by, this would delete the mail of the user and other agents.
        return Err(
            "This worktree's app has no mail username of its own, so Vixen can't tell which mail it sent. Nothing was deleted. Wait for mail by its address or subject instead."
                .into(),
        );
    }
    let doomed: Vec<String> = hub.mail.list().into_iter().filter(|mail| matches(mail, None, None, user.as_deref())).map(|mail| mail.id).collect();
    for id in &doomed {
        hub.mail.delete(id);
    }
    Ok(format!("Deleted {} {}.", doomed.len(), if doomed.len() == 1 { "mail" } else { "mails" }))
}

pub(super) const NO_WEBHOOKS: &str = "Vixen's webhook catcher isn't running.";

pub(super) fn webhook_matches(webhook: &WebhookSummary, target: Option<&str>, path: Option<&str>) -> bool {
    target.is_none_or(|target| webhook.target == target) && path.is_none_or(|path| webhook.path.contains(path))
}

/// The target this agent's webhooks go to, unless all are wanted.
fn webhook_target(agent: &str, input: &Value) -> Option<String> {
    (!input["all"].as_bool().unwrap_or(false)).then(|| format!("agent:{agent}"))
}

pub(super) fn webhook_line(webhook: &WebhookSummary) -> String {
    let answer = match (webhook.status, &webhook.error) {
        (Some(status), _) => format!("answered {status} in {} ms", webhook.duration_ms),
        (None, Some(error)) => format!("not delivered: {error}"),
        (None, None) => "not delivered".into(),
    };
    format!(
        "{}  {}  {} {}  to {}  {answer}",
        webhook.id,
        webhook.received_at.get(..19).unwrap_or(&webhook.received_at).replace('T', " "),
        webhook.method,
        webhook.path,
        webhook.target_label
    )
}

fn webhook_list(hub: &Hub, agent: &str, input: &Value) -> Result<String, String> {
    let webhooks = hub.webhooks().ok_or(NO_WEBHOOKS)?;
    let target = webhook_target(agent, input);
    let limit = input["limit"].as_u64().and_then(|limit| usize::try_from(limit).ok()).unwrap_or(MAIL_LIST_LIMIT).clamp(1, 200);
    let found: Vec<WebhookSummary> = webhooks.store.list().into_iter().filter(|webhook| webhook_matches(webhook, target.as_deref(), input["path"].as_str())).take(limit).collect();
    if found.is_empty() {
        return Ok(if target.is_some() { "No caught webhooks for this worktree's app. Set all to see other apps' webhooks.".into() } else { "No caught webhooks.".into() });
    }
    let mut out = format!("{} newest first:\n", if found.len() == 1 { "1 webhook".to_string() } else { format!("{} webhooks", found.len()) });
    out.push_str(&found.iter().map(webhook_line).collect::<Vec<_>>().join("\n"));
    Ok(out)
}

pub(super) fn webhook_read(hub: &Hub, id: &str) -> Result<String, String> {
    let detail = hub.webhooks().ok_or(NO_WEBHOOKS)?.store.detail(id)?;
    let summary = &detail.summary;
    let headers = |list: &[(String, String)]| list.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("\n");
    let mut out = format!("{} {}\nFor: {}\nReceived: {}\n", summary.method, summary.path, summary.target_label, summary.received_at);
    if let Some(original) = &summary.replay_of {
        out.push_str(&format!("A replay of: {original}\n"));
    }
    out.push_str(&format!("\n{}\n\n{}\n", headers(&detail.headers), if detail.body.is_empty() { "(no body)" } else { detail.body.as_str() }));
    match (summary.status, &summary.error) {
        (Some(status), _) => out.push_str(&format!(
            "\nThe app answered {status} in {} ms:\n{}\n\n{}\n",
            summary.duration_ms,
            headers(&detail.response_headers),
            if detail.response_body.is_empty() { "(no body)" } else { detail.response_body.as_str() }
        )),
        (None, Some(error)) => out.push_str(&format!("\nNot delivered: {error}\n")),
        (None, None) => {}
    }
    Ok(out)
}

async fn webhook_wait(hub: &Hub, agent: &str, input: &Value) -> Result<String, String> {
    let webhooks = hub.webhooks().ok_or(NO_WEBHOOKS)?;
    let target = webhook_target(agent, input);
    let timeout = input["timeout_seconds"].as_u64().unwrap_or(30).clamp(1, MAX_WAIT);
    let path = input["path"].as_str().map(str::to_string);
    match webhooks.wait(Duration::from_secs(timeout), |webhook| webhook_matches(webhook, target.as_deref(), path.as_deref())).await {
        Some(webhook) => webhook_read(hub, &webhook.id),
        None => Err(format!(
            "No matching webhook arrived within {}.{}",
            super::seconds(timeout),
            if webhooks.is_on() { "" } else { " Vixen's tunnel is off, so none can come from outside; ask the user to switch it on in Vixen's Webhooks view." }
        )),
    }
}

pub(super) fn services(hub: &Hub) -> String {
    let mut out = String::from("Vixen's services:\n");
    for service in hub.services.list() {
        let state = match &service.status {
            crate::services::Status::Running => "running".to_string(),
            crate::services::Status::NotInstalled => "not installed".to_string(),
            crate::services::Status::Error(error) => format!("error: {error}"),
            other => format!("{other:?}").to_lowercase(),
        };
        let key = match service.key {
            Some(key) if service.kind == "s3" => format!(", access key id {}, secret access key {key}, any region, path-style addresses", crate::services::S3_ACCESS_KEY),
            Some(key) => format!(", API key {key}"),
            None => String::new(),
        };
        out.push_str(&format!("- {} ({}): {state}, port {}, {}{key}\n", service.name, service.id, service.port, service.url));
    }
    out
}

async fn dev_server(hub: &Hub, agent: &str, action: &str) -> Result<String, String> {
    let agents = hub.agents().ok_or("Vixen's agents aren't available.")?;
    match action {
        "start" => {
            // The app runs in the agent's worktree, which one that only looked has none of yet: it
            // may want a picture from before its first change. Planning sets none up.
            if agents.may_set_up(agent) {
                return Err(agents.set_up_now(agent).await.unwrap_or_else(|error| format!("Vixen couldn't set up this task's worktree, so the app didn't start. {error}")));
            }
            agents.preview(agent).await.map(|url| format!("The app answers at {url}."))
        }
        "stop" => {
            agents.stop_dev_server(agent);
            Ok("Stopped the app.".into())
        }
        "status" | "logs" => {
            let view = agents.dev_server(agent)?;
            let tail = if action == "logs" { 200 } else { DEV_LOG_TAIL };
            let logs: Vec<String> = view.logs.iter().rev().take(tail).rev().cloned().collect();
            Ok(format!(
                "{}{}{}\n{}",
                if view.running { "Running" } else { "Stopped" },
                view.url.map(|url| format!(" at {url}")).unwrap_or_default(),
                if view.needs_restart { ". That address is new: stop and start the app to have it use it" } else { "" },
                if logs.is_empty() { "(no output yet)".to_string() } else { logs.join("\n") }
            ))
        }
        other => Err(format!("Unknown action {other}: use start, stop, status or logs.")),
    }
}

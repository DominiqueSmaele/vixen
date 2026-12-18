//! The tools Vixen gives its agents: the mail it caught, the services it runs, the agent's
//! own app, and the map of its code. Engine agents call them directly; Claude Code agents
//! through MCP.

use super::{Hub, browser, code, team, worktree};
use crate::engine::tools::{Decision, Outcome, Spec, fail, html_to_text, ok};
use crate::mail::MailSummary;
use serde_json::{Value, json};
use std::time::Duration;

const MAIL_LIST_LIMIT: usize = 20;
const MAX_WAIT: u64 = 120;
const DEV_LOG_TAIL: usize = 60;

struct Def {
    name: &'static str,
    description: &'static str,
    schema: fn() -> Value,
    /// Only looks: runs without asking in every permission mode.
    read_only: bool,
}

const DEFS: &[Def] = &[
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
        name: "services",
        description: "List Vixen's local services (MySQL, PostgreSQL, Redis, …): installed or not, running or not, their ports and connection URLs (user root, no password).",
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
        description: "Create a database on one of Vixen's local database servers (mysql or postgres).",
        schema: || {
            json!({"type": "object", "properties": {
                "service": {"type": "string", "description": "mysql or postgres."},
                "name": {"type": "string", "description": "Letters, digits and underscores."}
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
    if browser::offered(hub) {
        specs.extend(browser::specs());
    }
    if team::offered(hub, agent) {
        specs.extend(team::specs());
    }
    specs
}

pub fn is_ours(hub: &Hub, agent: &str, name: &str) -> bool {
    DEFS.iter().any(|def| def.name == name)
        || (code::is_code_tool(name) && code::offered(hub))
        || (browser::is_browser_tool(name) && browser::offered(hub))
        || (team::DEFS.iter().any(|def| def.name == name) && team::offered(hub, agent))
}

/// Looking runs straight away; changing things asks first in the ask-first mode, and while planning.
pub fn decide(mode: &str, name: &str, input: &Value) -> Decision {
    let read_only = DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || team::DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || browser::DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || code::DEFS.iter().find(|def| def.name == name).is_some_and(|def| def.read_only)
        || (name == "dev_server" && matches!(input["action"].as_str(), Some("status" | "logs")));
    if read_only || !matches!(mode, "default" | crate::engine::plan::PLAN) { Decision::Allow } else { Decision::Ask }
}

/// For the agent's system prompt.
pub fn instructions(hub: &Hub, agent: &str) -> String {
    let team = if team::offered(hub, agent) { "\n- agent_spawn, agent_list, agent_wait, agent_read, agent_send, agent_merge and agent_discard run your team." } else { "" };
    let code = if code::offered(hub) {
        "\n- code_map, code_outline, code_symbols, code_references and code_related look things up in Vixen's map of the project's code, kept up to date with your worktree. Find your way with them before reading whole files: an outline and the few lines you need cost far less than a long file."
    } else {
        ""
    };
    let browser = if browser::offered(hub) {
        "\n- browser_open opens a page in a headless browser of your own; browser_click, browser_type, browser_select and browser_press act on elements by the refs its outline shows, and browser_console shows what the page logged. Use them to try a change end to end the way a person would: start the app with dev_server, open it, go through the flow, and follow mail it sends with mail_wait."
    } else {
        ""
    };
    format!(
        "{}{code}{browser}{team}",
        "\n\nVixen's own tools (for Claude Code they are the `vixen` MCP server):\n\
     - Mail the app sends is caught by Vixen, never delivered. Check it with mail_list, mail_read and mail_wait, for example to follow a verification or password reset link while testing.\n\
     - services lists Vixen's local MySQL, PostgreSQL, Redis and so on; service_start starts one if the app needs it.\n\
     - dev_server runs this worktree's app on its own port, so you can check pages with WebFetch or curl.\n\
     - environment says how this worktree's app is set up."
    )
}

pub async fn call(hub: &Hub, agent: &str, name: &str, input: &Value) -> Outcome {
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
        "environment" => Ok(environment(hub, agent)),
        "mail_list" => Ok(mail_list(hub, agent, input)),
        "mail_read" => match text("id") {
            Some(id) => mail_read(hub, &id),
            None => Err("id is required.".to_string()),
        },
        "mail_wait" => mail_wait(hub, agent, input).await,
        "mail_clear" => Ok(mail_clear(hub, agent, input["all"].as_bool().unwrap_or(false))),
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
        "dev_server" => dev_server(hub, agent, text("action").as_deref().unwrap_or("status")).await,
        _ if code::is_code_tool(name) && code::offered(hub) => code::call(hub, agent, name, input).await,
        _ if browser::is_browser_tool(name) && browser::offered(hub) => browser::call(hub, agent, name, input).await,
        _ if team::DEFS.iter().any(|def| def.name == name) && team::offered(hub, agent) => match hub.agents() {
            Some(agents) => team::call(&agents, agent, name, input).await,
            None => Err("Vixen's agents aren't available.".to_string()),
        },
        _ => Err(format!("There is no Vixen tool called {name}.")),
    };
    match result {
        Ok(output) => ok(output),
        Err(error) => fail(error),
    }
}

/// The SMTP username this agent's app signs in with, if it has one.
fn mail_user(hub: &Hub, agent: &str) -> Option<String> {
    hub.agents()?.agent(agent).ok()?.env.mail_user
}

fn environment(hub: &Hub, agent: &str) -> String {
    let mut lines = Vec::new();
    match hub.agents().and_then(|agents| agents.agent(agent).ok()) {
        Some(found) => {
            let env = &found.env;
            lines.push(format!("Worktree: {} (branch {})", found.worktree.display(), found.branch));
            match env.url() {
                Some(url) => lines.push(format!("App URL: {url}")),
                None => lines.push("App URL: none (Vixen found no free port)".into()),
            }
            match &env.database {
                Some(database) => lines.push(format!("Own database: {} ({} on port {})", database.name, database.connection, database.port)),
                None => lines.push("Own database: none; it uses what the .env says".into()),
            }
            if let Some(user) = &env.mail_user {
                lines.push(format!("Mail: caught by Vixen, tagged with SMTP username {user}"));
            }
            if !env.changed.is_empty() {
                lines.push(format!("Set in .env by Vixen: {}", env.changed.iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join(", ")));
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

fn matches(mail: &MailSummary, to: Option<&str>, subject: Option<&str>, user: Option<&str>) -> bool {
    let to_ok = to.is_none_or(|to| {
        let to = to.to_lowercase();
        mail.to.iter().chain(&mail.envelope_to).any(|address| address.to_lowercase().contains(&to))
    });
    let subject_ok = subject.is_none_or(|subject| mail.subject.to_lowercase().contains(&subject.to_lowercase()));
    let user_ok = user.is_none_or(|user| mail.smtp_user.as_deref() == Some(user));
    to_ok && subject_ok && user_ok
}

fn line(mail: &MailSummary) -> String {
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

fn mail_read(hub: &Hub, id: &str) -> Result<String, String> {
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
    let user = if input["all"].as_bool().unwrap_or(false) { None } else { mail_user(hub, agent) };
    let timeout = input["timeout_seconds"].as_u64().unwrap_or(30).clamp(1, MAX_WAIT);
    let (to, subject) = (input["to"].as_str().map(str::to_string), input["subject"].as_str().map(str::to_string));
    match hub.wait_for_mail(Duration::from_secs(timeout), |mail| matches(mail, to.as_deref(), subject.as_deref(), user.as_deref())).await {
        Some(mail) => mail_read(hub, &mail.id),
        None => Err(format!(
            "No matching mail arrived within {}.{}",
            super::seconds(timeout),
            if user.is_some() { " Only mail from this worktree's app counts unless all is set." } else { "" }
        )),
    }
}

fn mail_clear(hub: &Hub, agent: &str, all: bool) -> String {
    let user = if all { None } else { mail_user(hub, agent) };
    let doomed: Vec<String> = hub.mail.list().into_iter().filter(|mail| matches(mail, None, None, user.as_deref())).map(|mail| mail.id).collect();
    for id in &doomed {
        hub.mail.delete(id);
    }
    format!("Deleted {} {}.", doomed.len(), if doomed.len() == 1 { "mail" } else { "mails" })
}

fn services(hub: &Hub) -> String {
    let mut out = String::from("Vixen's services:\n");
    for service in hub.services.list() {
        let state = match &service.status {
            crate::services::Status::Running => "running".to_string(),
            crate::services::Status::NotInstalled => "not installed".to_string(),
            crate::services::Status::Error(error) => format!("error: {error}"),
            other => format!("{other:?}").to_lowercase(),
        };
        out.push_str(&format!("- {} ({}): {state}, port {}, {}\n", service.name, service.id, service.port, service.url));
    }
    out
}

async fn dev_server(hub: &Hub, agent: &str, action: &str) -> Result<String, String> {
    let agents = hub.agents().ok_or("Vixen's agents aren't available.")?;
    match action {
        "start" => agents.preview(agent).await.map(|url| format!("The app answers at {url}.")),
        "stop" => {
            agents.stop_dev_server(agent);
            Ok("Stopped the app.".into())
        }
        "status" | "logs" => {
            let view = agents.dev_server(agent)?;
            let tail = if action == "logs" { 200 } else { DEV_LOG_TAIL };
            let logs: Vec<String> = view.logs.iter().rev().take(tail).rev().cloned().collect();
            Ok(format!(
                "{}{}\n{}",
                if view.running { "Running" } else { "Stopped" },
                view.url.map(|url| format!(" at {url}")).unwrap_or_default(),
                if logs.is_empty() { "(no output yet)".to_string() } else { logs.join("\n") }
            ))
        }
        other => Err(format!("Unknown action {other}: use start, stop, status or logs.")),
    }
}

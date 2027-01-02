//! Vixen's tools for coding agents outside Vixen, which the user added Vixen to with the Settings
//! switch (see `crate::coding_agents`). Such a caller is no task: it has no worktree, app port
//! or database of its own, so it gets the tools that make sense for a project's own checkout,
//! and nothing that belongs to a task.
//!
//! - Which project a call is about comes from its `project` argument (a folder or a name), or
//!   else the folder the coding agent says it works in. A task's worktree is never one.
//! - Mail and webhooks: only what no task's app got. Services and databases: Vixen's own.
//! - The code map and the browser work on the project's checkout and the address its `.env` gives;
//!   files to upload come from that checkout only.
//! - A dev server or a database of its own needs a task: those calls say so.
//!
//! None of these take an agent id, so the token can never act as one of Vixen's agents.

use super::{Hub, browser, code, team, tools, worktree};
use crate::agents::{Project, environment};
use crate::engine::rules::{Rules, Ruling};
use crate::engine::tools::{Outcome, Spec, fail, ok};
use crate::mail::MailSummary;
use crate::webhooks::WebhookSummary;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

/// The header a coding agent sends the folder it works in with.
pub(super) const DIRECTORY_HEADER: &str = crate::coding_agents::DIRECTORY_HEADER;

/// What the MCP client is told about these tools when it connects.
pub(super) const INSTRUCTIONS: &str = "Vixen's tools on this Mac: the mail Vixen catches, its local services and databases, the webhooks that reach your project's app, a headless browser, and a map of the project's code. \
Calls are about the Vixen project your working folder is in; pass project (a folder or a project's name) to pick another. \
A dev server, an app port and a database of their own come with a Vixen task: the user starts one in Vixen for those.";

/// The answer to a tool only a Vixen task has.
const NEEDS_TASK: &str = "That needs a Vixen task: a task has its own worktree, app port, dev server and database. \
Start a task in Vixen for it. Your own checkout's app runs the way you usually run it.";

/// A tool described for coding agents outside Vixen.
struct Def {
    name: &'static str,
    description: &'static str,
    schema: fn() -> Value,
}

/// The tools whose descriptions here differ from the ones Vixen's agents read.
const OWN: &[Def] = &[
    Def {
        name: "environment",
        description: "Describe the Vixen project your folder is in: its checkout, its app's address from .env, how webhooks reach it, and Vixen's local services with their ports.",
        schema: || with_project(json!({"type": "object", "properties": {}})),
    },
    Def {
        name: "mail_list",
        description: "List the newest mails Vixen's mail catcher caught from apps on this Mac, leaving out mail from Vixen tasks' own apps.",
        schema: || {
            json!({"type": "object", "properties": {
                "to": {"type": "string", "description": "Only mail to an address containing this."},
                "subject": {"type": "string", "description": "Only mail whose subject contains this."},
                "limit": {"type": "integer", "description": "At most this many (default 20)."}
            }})
        },
    },
    Def {
        name: "mail_read",
        description: "Read one caught mail: its headers, its text (HTML turned into text), its links and attachments. Use it to follow a password reset or verification link, for example.",
        schema: || json!({"type": "object", "properties": {"id": {"type": "string", "description": "The mail's id from mail_list."}}, "required": ["id"]}),
    },
    Def {
        name: "mail_wait",
        description: "Wait for a mail and read it: the first one that arrived in the last minute and no wait returned yet, or else the next to arrive. Call it right after the action that sends the mail. Gives up after timeout_seconds.",
        schema: || {
            json!({"type": "object", "properties": {
                "to": {"type": "string", "description": "Only mail to an address containing this."},
                "subject": {"type": "string", "description": "Only mail whose subject contains this."},
                "timeout_seconds": {"type": "integer", "description": "How long to wait (default 30, at most 120)."}
            }})
        },
    },
    Def {
        name: "mail_clear",
        description: "Delete the caught mail mail_list shows, to start a check from an empty inbox. Mail from Vixen tasks' apps stays.",
        schema: || json!({"type": "object", "properties": {}}),
    },
    Def {
        name: "webhook_list",
        description: "List the newest webhooks Vixen caught (from Mollie, Stripe and the like) for the project's own app, with the status it answered.",
        schema: || {
            with_project(json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Only webhooks whose path contains this, such as /webhooks/mollie."},
                "limit": {"type": "integer", "description": "At most this many (default 20)."}
            }}))
        },
    },
    Def {
        name: "webhook_read",
        description: "Read one caught webhook: the request as it came (method, path, headers, body) and what the app answered (status, headers, the start of its body).",
        schema: || with_project(json!({"type": "object", "properties": {"id": {"type": "string", "description": "The webhook's id from webhook_list."}}, "required": ["id"]})),
    },
    Def {
        name: "webhook_wait",
        description: "Wait for a webhook to the project's own app and read it: the first that arrived in the last minute and no wait returned yet, or else the next to arrive. Gives up after timeout_seconds.",
        schema: || {
            with_project(json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Only webhooks whose path contains this."},
                "timeout_seconds": {"type": "integer", "description": "How long to wait (default 30, at most 120)."}
            }}))
        },
    },
    Def {
        name: "webhook_replay",
        description: "Send a caught webhook to the project's app again, exactly as it came, for example after fixing the code that handles it. Returns the app's new answer.",
        schema: || with_project(json!({"type": "object", "properties": {"id": {"type": "string", "description": "The webhook's id from webhook_list."}}, "required": ["id"]})),
    },
];

/// `browser_open`'s description here: there's no task's app, but the project's own.
const BROWSER_OPEN: &str = "Open a page in a headless browser (it keeps cookies between calls) and wait for it to load. Returns the page as an outline: elements you can act on carry a ref such as [ref=e12]. A path such as /login opens on the project's app, at the address its .env gives.";

/// `browser_screenshot`'s description here: its pictures aren't in a task, where the user could
/// compare them.
const BROWSER_SCREENSHOT: &str = "A picture of the page open in your browser, to check layout and looks. The outline is cheaper for reading text and finding refs; take a screenshot only when how it looks matters and your model can see images.";

fn without_comparing(mut schema: Value) -> Value {
    if let Some(properties) = schema["properties"].as_object_mut() {
        properties.retain(|name, _| name != "before" && name != "after");
    }
    schema
}

fn with_project(mut schema: Value) -> Value {
    if let Some(properties) = schema["properties"].as_object_mut() {
        properties
            .insert("project".into(), json!({"type": "string", "description": "The Vixen project: its folder or its name. Leave it out for the one your working folder is in."}));
    }
    schema
}

/// The tools a coding agent outside Vixen gets.
pub(super) fn specs(hub: &Hub) -> Vec<Spec> {
    let spec = |name: &str, description: &str, schema: Value| Spec { name: name.into(), description: description.into(), schema };
    let mut specs: Vec<Spec> = OWN.iter().map(|def| spec(def.name, def.description, (def.schema)())).collect();
    specs.extend(tools::DEFS.iter().filter(|def| tools::SERVICE_TOOLS.contains(&def.name)).map(|def| spec(def.name, def.description, (def.schema)())));
    if code::offered(hub) {
        specs.extend(code::DEFS.iter().map(|def| spec(def.name, def.description, with_project((def.schema)()))));
    }
    if browser::offered(hub) {
        specs.extend(browser::DEFS.iter().map(|def| {
            let schema = with_project((def.schema)());
            match def.name {
                "browser_open" => spec(def.name, BROWSER_OPEN, schema),
                "browser_screenshot" => spec(def.name, BROWSER_SCREENSHOT, without_comparing(schema)),
                _ => spec(def.name, def.description, schema),
            }
        }));
    }
    specs
}

/// Tools Vixen's agents have that only make sense in a task.
fn needs_task(name: &str) -> bool {
    name == "dev_server"
        || team::DEFS.iter().any(|def| def.name == name)
        || super::tasks::is_task_tool(name)
        || super::conversations::is_conversation_tool(name)
        || worktree::is_worktree_tool(name)
}

pub(super) async fn call(hub: &Hub, directory: Option<&str>, name: &str, input: &Value) -> Outcome {
    if needs_task(name) {
        return fail(NEEDS_TASK);
    }
    let project = project_for(hub, directory, input);
    // The project's rules hold for every coding agent in it, as for Vixen's own.
    if let Ok(project) = &project
        && let Some(Ruling::Deny(rule)) = project.settings.rules.decide(name, input, &project.path)
    {
        return fail(Rules::refusal(&rule));
    }
    if name == "browser_screenshot" && browser::offered(hub) {
        return browser::screenshot_for(hub, &tab_owner(project.as_ref().ok()), input, false).await;
    }
    let text = |key: &str| input[key].as_str().map(str::trim).filter(|value| !value.is_empty()).map(str::to_string);
    let id = || text("id").ok_or_else(|| "id is required.".to_string());
    let result = match name {
        "environment" => Ok(environment(hub, &project)),
        "mail_list" => Ok(mail_list(hub, input)),
        "mail_read" => id().and_then(|id| mail_read(hub, &id)),
        "mail_wait" => mail_wait(hub, input).await,
        "mail_clear" => Ok(mail_clear(hub)),
        "webhook_list" => project.and_then(|project| webhook_list(hub, &project, input)),
        "webhook_read" => match (project, id()) {
            (Ok(project), Ok(id)) => webhook_read(hub, &project, &id),
            (Err(error), _) | (_, Err(error)) => Err(error),
        },
        "webhook_wait" => match project {
            Ok(project) => webhook_wait(hub, &project, input).await,
            Err(error) => Err(error),
        },
        "webhook_replay" => match (project, id()) {
            (Ok(project), Ok(id)) => webhook_replay(hub, &project, &id).await,
            (Err(error), _) | (_, Err(error)) => Err(error),
        },
        _ if tools::SERVICE_TOOLS.contains(&name) => tools::service_call(hub, name, input).await,
        _ if code::is_code_tool(name) && code::offered(hub) => match (project, hub.agents()) {
            (Ok(project), Some(agents)) => match agents.project_code_snapshot(&project).await {
                Ok(snapshot) => code::answer(snapshot, name, input).await,
                Err(error) => Err(error),
            },
            (Err(error), _) => Err(error),
            (_, None) => Err("Vixen's projects aren't available.".into()),
        },
        _ if browser::is_browser_tool(name) && browser::offered(hub) => {
            let app = project.as_ref().ok().and_then(app_url);
            let folder = project.as_ref().ok().map(|project| project.path.as_path());
            browser::call_for(hub, &tab_owner(project.as_ref().ok()), browser::Workplace { app: app.as_deref(), folder }, name, input).await
        }
        _ => Err(format!("There is no Vixen tool called {name}.")),
    };
    match result {
        Ok(output) => ok(output),
        Err(error) => fail(error),
    }
}

// ---- Which project ---------------------------------------------------------------

/// The project a call is about: the one its `project` argument names, or else the one the
/// folder the coding agent works in belongs to.
fn project_for(hub: &Hub, directory: Option<&str>, input: &Value) -> Result<Project, String> {
    let agents = hub.agents().ok_or("Vixen's projects aren't available.")?;
    let projects: Vec<Project> = agents.projects().into_iter().filter(|project| !project.scratch).collect();
    let asked = input["project"].as_str().map(str::trim).filter(|asked| !asked.is_empty());
    // A coding agent that doesn't fill in variables sends the placeholder as it is.
    let directory = directory.filter(|directory| !directory.contains("${"));
    match asked.or(directory) {
        Some(wanted) => find_project(&projects, agents.worktree_root(), wanted),
        None => Err(format!("Your coding agent didn't say which folder it works in. {}", pick_one(&projects))),
    }
}

/// The project `wanted` (a folder or a project's name) means. The deepest project holding the
/// folder wins, so a project inside another is found too.
pub(super) fn find_project(projects: &[Project], worktree_root: &Path, wanted: &str) -> Result<Project, String> {
    if !wanted.starts_with('/') {
        return projects
            .iter()
            .find(|project| project.name.eq_ignore_ascii_case(wanted))
            .cloned()
            .ok_or_else(|| format!("Vixen has no project called “{wanted}”. {}", pick_one(projects)));
    }
    let folder = real(Path::new(wanted));
    if folder.starts_with(real(worktree_root)) {
        return Err(format!("{wanted} is a Vixen task's worktree, which only that task's agent works in. Use the task in Vixen, or work in the project's own checkout."));
    }
    projects
        .iter()
        .filter(|project| folder.starts_with(real(&project.path)))
        .max_by_key(|project| real(&project.path).components().count())
        .cloned()
        .ok_or_else(|| format!("{wanted} isn't in a project Vixen knows. Add it in Vixen, or pass project. {}", pick_one(projects)))
}

/// The folder as macOS knows it, through symbolic links such as `/var` to `/private/var`; a
/// part that doesn't exist yet is kept as given.
fn real(path: &Path) -> std::path::PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(found) = std::fs::canonicalize(ancestor) {
            return path.strip_prefix(ancestor).map_or(found.clone(), |rest| found.join(rest));
        }
    }
    path.to_path_buf()
}

/// The projects to pick from, for a message.
fn pick_one(projects: &[Project]) -> String {
    if projects.is_empty() {
        return "Vixen has no projects yet: the user adds one in Vixen.".into();
    }
    let names: Vec<String> = projects.iter().map(|project| format!("“{}” ({})", project.name, project.path.display())).collect();
    format!("Vixen's projects: {}.", names.join(", "))
}

/// Where the project's own app answers, by its `.env`.
fn app_url(project: &Project) -> Option<String> {
    let text = std::fs::read_to_string(project.path.join(".env")).ok()?;
    environment::local_app_url(&text).ok()
}

/// The browser tab of coding agents in `project`. Agents' tabs go by their id, which never
/// holds a colon, so this is never one of theirs.
fn tab_owner(project: Option<&Project>) -> String {
    format!("external:{}", project.map(|project| project.id.as_str()).unwrap_or_default())
}

fn environment(hub: &Hub, project: &Result<Project, String>) -> String {
    let mut lines = Vec::new();
    match project {
        Ok(project) => {
            lines.push(format!("Project: {} ({})", project.name, project.path.display()));
            match app_url(project) {
                Some(url) => lines.push(format!("App URL: {url} (from its .env)")),
                None => lines.push("App URL: unknown; its .env gives no address on this Mac".into()),
            }
            if let Some(webhooks) = hub.webhooks() {
                let (public, local) = webhooks.target_urls(&target(project));
                match public {
                    Some(url) => lines.push(format!("Webhooks: providers reach this app at {url}/<the app's path>")),
                    None => lines.push("Webhooks: Vixen's tunnel is off; the user switches it on in Vixen's Webhooks view.".into()),
                }
                if let Some(local) = local {
                    lines.push(format!("Webhooks on this Mac: {local}/<the app's path> reaches the app through Vixen's catcher, without the tunnel"));
                }
            }
            lines.push("A dev server, an app port and a database of their own come with a Vixen task: the user starts one in Vixen for those.".into());
        }
        Err(error) => lines.push(error.clone()),
    }
    lines.push(String::new());
    lines.push(tools::services(hub));
    lines.join("\n")
}

// ---- Mail ------------------------------------------------------------------------

/// Whether a Vixen task's app sent the mail: then it's that task's, not for outside callers.
fn from_task(mail: &MailSummary) -> bool {
    mail.smtp_user.as_deref().is_some_and(|user| user.starts_with(environment::MAIL_USER_PREFIX))
}

fn mail_list(hub: &Hub, input: &Value) -> String {
    let limit = input["limit"].as_u64().and_then(|limit| usize::try_from(limit).ok()).unwrap_or(tools::MAIL_LIST_LIMIT).clamp(1, 200);
    let found: Vec<MailSummary> =
        hub.mail.list().into_iter().filter(|mail| !from_task(mail) && tools::matches(mail, input["to"].as_str(), input["subject"].as_str(), None)).take(limit).collect();
    if found.is_empty() {
        return "No caught mail.".into();
    }
    let mut out = format!("{} newest first:\n", if found.len() == 1 { "1 mail".to_string() } else { format!("{} mails", found.len()) });
    out.push_str(&found.iter().map(tools::line).collect::<Vec<_>>().join("\n"));
    out
}

fn mail_read(hub: &Hub, id: &str) -> Result<String, String> {
    match hub.mail.list().into_iter().find(|mail| mail.id == id) {
        Some(mail) if !from_task(&mail) => tools::mail_read(hub, id),
        _ => Err(format!("There's no caught mail with id {id}. mail_list shows the ones there are.")),
    }
}

async fn mail_wait(hub: &Hub, input: &Value) -> Result<String, String> {
    let timeout = input["timeout_seconds"].as_u64().unwrap_or(30).clamp(1, tools::MAX_WAIT);
    let (to, subject) = (input["to"].as_str().map(str::to_string), input["subject"].as_str().map(str::to_string));
    match hub.wait_for_mail(Duration::from_secs(timeout), |mail| !from_task(mail) && tools::matches(mail, to.as_deref(), subject.as_deref(), None)).await {
        Some(mail) => tools::mail_read(hub, &mail.id),
        None => Err(format!("No matching mail arrived within {}.", super::seconds(timeout))),
    }
}

fn mail_clear(hub: &Hub) -> String {
    let doomed: Vec<String> = hub.mail.list().into_iter().filter(|mail| !from_task(mail)).map(|mail| mail.id).collect();
    for id in &doomed {
        hub.mail.delete(id);
    }
    format!("Deleted {} {}.", doomed.len(), if doomed.len() == 1 { "mail" } else { "mails" })
}

// ---- Webhooks --------------------------------------------------------------------

/// Where webhooks to the project's own checkout are filed.
fn target(project: &Project) -> String {
    format!("project:{}", project.id)
}

fn webhook_list(hub: &Hub, project: &Project, input: &Value) -> Result<String, String> {
    let webhooks = hub.webhooks().ok_or(tools::NO_WEBHOOKS)?;
    let target = target(project);
    let limit = input["limit"].as_u64().and_then(|limit| usize::try_from(limit).ok()).unwrap_or(tools::MAIL_LIST_LIMIT).clamp(1, 200);
    let found: Vec<WebhookSummary> =
        webhooks.store.list().into_iter().filter(|webhook| tools::webhook_matches(webhook, Some(&target), input["path"].as_str())).take(limit).collect();
    if found.is_empty() {
        return Ok(format!("No caught webhooks for “{}”.", project.name));
    }
    let mut out = format!("{} newest first:\n", if found.len() == 1 { "1 webhook".to_string() } else { format!("{} webhooks", found.len()) });
    out.push_str(&found.iter().map(tools::webhook_line).collect::<Vec<_>>().join("\n"));
    Ok(out)
}

/// Whether the webhook went to the project's own app; another's, a task's included, isn't found.
fn is_projects(hub: &Hub, project: &Project, id: &str) -> Result<(), String> {
    let webhooks = hub.webhooks().ok_or(tools::NO_WEBHOOKS)?;
    match webhooks.store.detail(id) {
        Ok(detail) if detail.summary.target == target(project) => Ok(()),
        _ => Err(format!("“{}” has no caught webhook with id {id}. webhook_list shows the ones there are.", project.name)),
    }
}

fn webhook_read(hub: &Hub, project: &Project, id: &str) -> Result<String, String> {
    is_projects(hub, project, id)?;
    tools::webhook_read(hub, id)
}

async fn webhook_wait(hub: &Hub, project: &Project, input: &Value) -> Result<String, String> {
    let webhooks = hub.webhooks().ok_or(tools::NO_WEBHOOKS)?;
    let target = target(project);
    let timeout = input["timeout_seconds"].as_u64().unwrap_or(30).clamp(1, tools::MAX_WAIT);
    let path = input["path"].as_str().map(str::to_string);
    match webhooks.wait(Duration::from_secs(timeout), |webhook| tools::webhook_matches(webhook, Some(&target), path.as_deref())).await {
        Some(webhook) => tools::webhook_read(hub, &webhook.id),
        None => Err(format!(
            "No matching webhook arrived within {}.{}",
            super::seconds(timeout),
            if webhooks.is_on() { "" } else { " Vixen's tunnel is off, so none can come from outside; ask the user to switch it on in Vixen's Webhooks view." }
        )),
    }
}

async fn webhook_replay(hub: &Hub, project: &Project, id: &str) -> Result<String, String> {
    is_projects(hub, project, id)?;
    let webhooks = hub.webhooks().ok_or(tools::NO_WEBHOOKS)?;
    let replayed = webhooks.replay(id).await?;
    tools::webhook_read(hub, &replayed.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, name: &str, path: &Path) -> Project {
        Project {
            id: id.into(),
            name: name.into(),
            path: path.to_path_buf(),
            base_branch: "main".into(),
            settings: crate::agents::setup::ProjectSettings::default(),
            app: crate::agents::project_app::AppSettings::default(),
            scratch: false,
            dismissed_instructions: Vec::new(),
        }
    }

    #[test]
    fn a_folder_belongs_to_the_deepest_project_holding_it_and_a_name_finds_a_project_too() {
        let root = std::env::temp_dir().join(format!("vixen-external-projects-{}", std::process::id()));
        let (shop, docs, worktrees) = (root.join("shop"), root.join("shop/docs"), root.join("worktrees"));
        for folder in [&shop.join("app"), &docs, &worktrees.join("shop/fix-login")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let projects = [project("shop", "Shop", &shop), project("docs", "Docs", &docs)];

        assert_eq!(find_project(&projects, &worktrees, shop.join("app").to_str().unwrap()).unwrap().id, "shop");
        assert_eq!(find_project(&projects, &worktrees, docs.to_str().unwrap()).unwrap().id, "docs", "the project inside another wins");
        assert_eq!(find_project(&projects, &worktrees, "shop").unwrap().id, "shop", "by name, whatever its case");
        assert!(find_project(&projects, &worktrees, "/elsewhere").unwrap_err().contains("isn't in a project Vixen knows"));
        assert!(find_project(&projects, &worktrees, "Blog").unwrap_err().contains("“Shop”"), "it lists the projects there are");
        let in_task = find_project(&projects, &worktrees, worktrees.join("shop/fix-login").to_str().unwrap()).unwrap_err();
        assert!(in_task.contains("task's worktree"), "{in_task}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_next_to_a_project_with_a_longer_name_isnt_in_it() {
        let root = std::env::temp_dir().join(format!("vixen-external-siblings-{}", std::process::id()));
        std::fs::create_dir_all(root.join("shop-admin")).unwrap();
        std::fs::create_dir_all(root.join("shop")).unwrap();
        let projects = [project("shop", "Shop", &root.join("shop"))];
        assert!(find_project(&projects, &root.join("worktrees"), root.join("shop-admin").to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_screenshot_outside_a_task_isnt_kept_to_compare() {
        let screenshot = browser::DEFS.iter().find(|def| def.name == "browser_screenshot").unwrap();
        let schema = without_comparing((screenshot.schema)());
        assert_eq!(schema["properties"].as_object().unwrap().keys().collect::<Vec<_>>(), ["full_page"]);
    }

    #[test]
    fn tools_that_need_a_task_say_so() {
        for name in ["dev_server", "agent_spawn", "task_start", "task_send", "conversation_search", "Bash", "Write", "Task"] {
            assert!(needs_task(name), "{name}");
        }
        for name in ["mail_list", "services", "code_map", "browser_open"] {
            assert!(!needs_task(name), "{name}");
        }
    }
}

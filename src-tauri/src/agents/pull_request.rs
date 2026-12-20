//! Watching an agent's pull request: Vixen asks GitHub's `gh` now and then, and tells the
//! agent about checks that failed and comments it hasn't seen, so it can work on them.

use std::path::PathBuf;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AgentManager, AgentStatus, Entry, Launch, shell_env};

/// How often open pull requests are looked at.
pub const INTERVAL: std::time::Duration = std::time::Duration::from_mins(2);
/// Messages to the agent start with this; the conversation shows them as GitHub's.
pub const PREFIX: &str = "[GitHub] ";
const MAX_ITEMS: usize = 20;
const MAX_TEXT: usize = 1_500;

/// What Vixen knows of an agent's pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct Watch {
    /// OPEN, MERGED or CLOSED, as GitHub said last; empty before Vixen looked.
    pub state: String,
    /// The checks and comments the agent was told about, so it hears of each once.
    pub seen: Vec<String>,
}

/// One thing on the pull request the agent should hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
struct News {
    key: String,
    line: String,
}

/// The pull request as `gh pr view --json state,headRefOid,statusCheckRollup,reviews,comments`
/// and `gh api …/pulls/N/comments` (comments on lines) describe it.
fn read(view: &Value, inline: &Value) -> (String, Vec<News>) {
    let text = |value: &Value| clip(value.as_str().unwrap_or_default().trim());
    let login = |value: &Value| value["login"].as_str().unwrap_or("Someone").to_string();
    let head = view["headRefOid"].as_str().unwrap_or_default();
    let mut news = Vec::new();

    for check in view["statusCheckRollup"].as_array().into_iter().flatten() {
        let name = check["name"].as_str().or_else(|| check["context"].as_str()).unwrap_or("A check");
        let outcome = check["conclusion"].as_str().filter(|value| !value.is_empty()).or_else(|| check["state"].as_str()).unwrap_or_default();
        if matches!(outcome, "FAILURE" | "ERROR" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED") {
            news.push(News { key: format!("check:{head}:{name}"), line: format!("The check “{name}” failed.") });
        }
    }
    for review in view["reviews"].as_array().into_iter().flatten() {
        let body = text(&review["body"]);
        let changes = review["state"] == "CHANGES_REQUESTED";
        if body.is_empty() && !changes {
            continue;
        }
        let verb = if changes { "asked for changes" } else { "reviewed it" };
        let said = if body.is_empty() { String::new() } else { format!(": “{body}”") };
        news.push(News { key: format!("review:{}", review["id"].as_str().unwrap_or_default()), line: format!("{} {verb}{said}", login(&review["author"])) });
    }
    for comment in view["comments"].as_array().into_iter().flatten() {
        let body = text(&comment["body"]);
        if !body.is_empty() {
            news.push(News { key: format!("comment:{}", comment["id"].as_str().unwrap_or_default()), line: format!("{} commented: “{body}”", login(&comment["author"])) });
        }
    }
    for comment in inline.as_array().into_iter().flatten() {
        let body = text(&comment["body"]);
        if body.is_empty() {
            continue;
        }
        let path = comment["path"].as_str().unwrap_or("a file");
        let place = match comment["line"].as_u64().or_else(|| comment["original_line"].as_u64()) {
            Some(line) => format!("{path} line {line}"),
            None => path.to_string(),
        };
        news.push(News { key: format!("inline:{}", comment["id"]), line: format!("{} commented on {place}: “{body}”", login(&comment["user"])) });
    }
    (view["state"].as_str().unwrap_or_default().to_string(), news)
}

/// What to tell the agent about the news it hasn't heard yet, marking it heard; None if nothing's new.
fn tell(url: &str, news: Vec<News>, watch: &mut Watch) -> Option<String> {
    let fresh: Vec<News> = news.into_iter().filter(|item| !watch.seen.contains(&item.key)).collect();
    if fresh.is_empty() {
        return None;
    }
    watch.seen.extend(fresh.iter().map(|item| item.key.clone()));
    let lines: Vec<String> = fresh.iter().take(MAX_ITEMS).map(|item| format!("- {}", item.line)).collect();
    let more = fresh.len().saturating_sub(MAX_ITEMS);
    let more = if more > 0 { format!("\n- …and {more} more: see them with `gh pr view {url} --comments`.") } else { String::new() };
    Some(format!(
        "{PREFIX}News on your pull request {url}:\n{}{more}\n\nWork on what needs it: `gh pr checks` and `gh run view --log-failed` show why a check failed. Then say what you changed; the user pushes it to the pull request from Vixen.",
        lines.join("\n")
    ))
}

fn clip(text: &str) -> String {
    if text.chars().count() > MAX_TEXT { format!("{}…", text.chars().take(MAX_TEXT).collect::<String>()) } else { text.to_string() }
}

/// GitHub's `gh` tool, where the login shell or Homebrew has it.
pub fn gh(launch: &Launch) -> Result<PathBuf, String> {
    let fallbacks = [PathBuf::from("/opt/homebrew/bin/gh"), PathBuf::from("/usr/local/bin/gh")];
    shell_env::find_executable("gh", &launch.env, &fallbacks)
        .ok_or_else(|| "Pull requests need GitHub's gh tool. Install it with `brew install gh`, then sign in with `gh auth login`.".to_string())
}

/// Merge the pull request at `url` on GitHub: as a merge commit, or squashed or rebased where the
/// repository only allows those. Its branch stays: deleting it would touch the worktree's checkout.
/// Only while its head is still `head`, the commit its checks ran on. True when its commits
/// went in as they are, false when they were squashed or rebased.
pub fn merge(launch: &Launch, url: &str, head: &str) -> Result<bool, String> {
    let gh = gh(launch)?;
    let mut refused = String::new();
    for method in ["--merge", "--squash", "--rebase"] {
        // Only the head whose checks passed: GitHub refuses if anything was pushed since.
        let output = std::process::Command::new(&gh)
            .args(["pr", "merge", url, method, "--match-head-commit", head])
            .env_clear()
            .envs(launch.env.clone())
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Couldn't run gh: {e}"))?;
        if output.status.success() {
            return Ok(method == "--merge");
        }
        refused = String::from_utf8_lossy(&output.stderr).trim().to_string();
        // Only a method the repository doesn't allow is worth another try.
        if !refused.to_lowercase().contains("not allowed") {
            break;
        }
    }
    Err(refused)
}

/// Ask `gh` about the pull request at `url`, as JSON.
fn ask(launch: &Launch, url: &str) -> Result<(Value, Value), String> {
    let gh = gh(launch)?;
    let run = |args: &[&str]| -> Result<Value, String> {
        let output = std::process::Command::new(&gh).args(args).env_clear().envs(launch.env.clone()).stdin(Stdio::null()).output().map_err(|e| format!("Couldn't run gh: {e}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        serde_json::from_slice(&output.stdout).map_err(|e| format!("gh answered in a way Vixen can't read: {e}"))
    };
    let view = run(&["pr", "view", url, "--json", "state,headRefOid,statusCheckRollup,reviews,comments,reviewDecision"])?;
    // https://github.com/OWNER/REPO/pull/N → repos/OWNER/REPO/pulls/N/comments
    let parts: Vec<&str> = url.trim_end_matches('/').rsplit('/').take(4).collect();
    let inline = match parts.as_slice() {
        [number, "pull", repo, owner] => run(&["api", &format!("repos/{owner}/{repo}/pulls/{number}/comments")]).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    Ok((view, inline))
}

impl AgentManager {
    /// Look at every open pull request of an agent once, and tell agents what's new.
    pub async fn check_pull_requests(self: &std::sync::Arc<Self>) {
        let watched: Vec<(String, String)> = self
            .agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.archived.is_none() && !matches!(saved.agent.status, AgentStatus::Queued | AgentStatus::Preparing))
            .filter(|saved| saved.agent.pull_request_watch.state.is_empty() || saved.agent.pull_request_watch.state == "OPEN")
            .filter_map(|saved| saved.agent.pull_request.clone().map(|url| (saved.agent.id.clone(), url)))
            .collect();
        for (id, url) in watched {
            let launch = self.launch.clone();
            let lookup = url.clone();
            let Ok(Ok((view, inline))) = tokio::task::spawn_blocking(move || ask(launch.wait(), &lookup)).await else { continue };
            let (state, news) = read(&view, &inline);
            let Ok((message, changed)) = self.update(&id, |saved| {
                let watch = &mut saved.agent.pull_request_watch;
                let changed = watch.state != state;
                watch.state.clone_from(&state);
                (tell(&url, news, watch), changed)
            }) else {
                continue;
            };
            if changed {
                self.emit_agent(&id);
                // Merged on GitHub: the task it built on takes it in, and the tasks that built on
                // it build on its base branch now.
                if state == "MERGED"
                    && let Ok(agent) = self.agent(&id)
                {
                    // Squashed or rebased by hand on GitHub: the tasks built on it drop its own
                    // commits, as its base has them in another form.
                    let squashed = if self.above(&id).is_empty() { None } else { self.squashed_onto(&agent, view["headRefOid"].as_str().unwrap_or_default()).await };
                    self.landed(&agent);
                    match squashed {
                        Some(onto) => self.ended_as(&agent, &super::stack::Left::Squashed { onto }),
                        None => self.ended(&agent, true),
                    }
                }
            }
            if self.merge_if_green(&id, &url, &view).await {
                continue;
            }
            let Some(message) = message else { continue };
            if let Err(error) = self.send(&id, &message) {
                // It can't take a message now (a spending limit, say): the user hears instead.
                let notice = format!("GitHub has news on the pull request, but Vixen couldn't pass it on: {error}");
                if let Ok(index) = self.update(&id, |saved| saved.transcript.push(Entry::Notice { text: notice, is_error: true })) {
                    self.emit_entry(&id, index);
                }
            }
        }
    }

    /// Watch pull requests for as long as Vixen runs.
    pub fn watch_pull_requests(self: &std::sync::Arc<Self>) {
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(INTERVAL).await;
                if manager.options.lock().unwrap().watch_pull_requests {
                    manager.check_pull_requests().await;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view() -> Value {
        json!({
            "state": "OPEN",
            "headRefOid": "abc",
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "tests", "status": "COMPLETED", "conclusion": "FAILURE"},
                {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS"},
                {"__typename": "StatusContext", "context": "ci/legacy", "state": "ERROR"}
            ],
            "reviews": [
                {"id": "R1", "author": {"login": "ann"}, "state": "CHANGES_REQUESTED", "body": ""},
                {"id": "R2", "author": {"login": "bob"}, "state": "APPROVED", "body": ""}
            ],
            "comments": [{"id": "C1", "author": {"login": "bob"}, "body": "Can this have a test?"}]
        })
    }

    #[test]
    fn failed_checks_and_comments_become_news_once_each() {
        let inline = json!([{"id": 9, "user": {"login": "ann"}, "path": "src/app.rs", "line": 12, "body": "Use a constant here."}]);
        let (state, news) = read(&view(), &inline);
        assert_eq!(state, "OPEN");
        let mut watch = Watch::default();
        let message = tell("https://github.com/acme/app/pull/7", news.clone(), &mut watch).unwrap();
        assert!(message.starts_with("[GitHub] News on your pull request https://github.com/acme/app/pull/7:"), "{message}");
        for line in [
            "The check “tests” failed.",
            "The check “ci/legacy” failed.",
            "ann asked for changes",
            "bob commented: “Can this have a test?”",
            "ann commented on src/app.rs line 12: “Use a constant here.”",
        ] {
            assert!(message.contains(line), "{line} in {message}");
        }
        assert!(!message.contains("lint") && !message.contains("bob reviewed"), "passing checks and bare approvals aren't news");
        assert_eq!(tell("u", news, &mut watch), None, "nothing new the second time");
    }

    #[test]
    fn a_check_that_fails_again_on_a_new_commit_is_news_again() {
        let mut watch = Watch::default();
        tell("u", read(&view(), &Value::Null).1, &mut watch).unwrap();
        let mut pushed = view();
        pushed["headRefOid"] = json!("def");
        let message = tell("u", read(&pushed, &Value::Null).1, &mut watch).unwrap();
        assert!(message.contains("“tests” failed") && !message.contains("Can this have a test?"), "{message}");
    }
}

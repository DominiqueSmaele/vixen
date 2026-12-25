//! Tasks that work on a branch that was there before them, such as a colleague's pull request,
//! instead of getting a new one.
//!
//! What always holds:
//! - The branch isn't Vixen's: it's never deleted, renamed, rebased or force-pushed. Its base
//!   branch is merged into it instead.
//! - One open task at most works on a branch, also when two are started at once.
//! - The project's own checkout is never switched, and local commits are never left behind or
//!   overwritten: a branch that parted ways with its remote is refused.
//! - A refusal comes before the task exists, so nothing half made stays.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};

use serde_json::Value;

use super::{Agent, AgentManager, AgentView, Entry, HashMap, Launch, Picks, Role, Saved, git, pull_request, starting_point};

/// What the user asked a new task to work on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkOn {
    /// A local branch, or a remote's, such as origin/feature.
    Branch(String),
    /// The branch of the pull request at this address.
    PullRequest(String),
}

/// The branch a new task works on, once it's ready for one: local, and up to date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Existing {
    pub branch: String,
    /// The open pull request it belongs to, when the task was started from that.
    pub pull_request: Option<String>,
}

/// Told to an agent on such a branch.
pub(super) const PROMPT: &str = "\n\nThis branch was there before your task, and others may have its commits. Never rebase, amend, squash or force-push it: \
     add new commits on top. To take in newer work from its base branch, merge that branch into this one.";

/// A pull request's repository, as `owner/name` in lower case, and its number.
fn parts_of(url: &str) -> Option<(String, u64)> {
    let path = url.trim().strip_prefix("https://github.com/")?;
    match path.split(['?', '#']).next()?.split('/').collect::<Vec<_>>().as_slice() {
        [owner, name, "pull", number, ..] if !owner.is_empty() && !name.is_empty() => Some((format!("{owner}/{name}").to_ascii_lowercase(), number.parse().ok()?)),
        _ => None,
    }
}

/// The GitHub repository a remote's address is of, as `owner/name` in lower case.
fn repository_of(address: &str) -> Option<String> {
    let address = address.trim().trim_end_matches('/').trim_end_matches(".git").to_ascii_lowercase();
    // `git@github.com:owner/name` and `https://github.com/owner/name`, also with a user or port.
    let (_, path) = address.split_once("github.com")?;
    let parts: Vec<&str> = path.trim_start_matches([':', '/']).split('/').collect();
    match parts.as_slice() {
        [owner, name] | [_, owner, name] if !owner.is_empty() && !name.is_empty() => Some(format!("{owner}/{name}")),
        _ => None,
    }
}

/// The project's remotes on GitHub: each one's name and repository.
fn github_remotes(repo: &Path) -> Vec<(String, String)> {
    let remotes = git::run(repo, &["remote"]).unwrap_or_default();
    let of = |name: &str| git::run(repo, &["config", "--get", &format!("remote.{name}.url")]).ok().and_then(|address| repository_of(&address));
    remotes.lines().map(str::trim).filter_map(|name| Some((name.to_string(), of(name)?))).collect()
}

/// The GitHub repositories whose pull requests a task of the project can work on.
pub(super) fn repositories(repo: &Path) -> Vec<String> {
    let mut found: Vec<String> = github_remotes(repo).into_iter().map(|(_, repository)| repository).collect();
    found.sort();
    found.dedup();
    found
}

/// An open pull request whose branch Vixen can push to.
struct Found {
    url: String,
    remote: String,
    head: String,
    base: String,
}

/// Ask `gh` which branch the pull request at `url` is of.
fn look_up(repo: &Path, launch: &Launch, url: &str) -> Result<Found, String> {
    let (repository, number) = parts_of(url).ok_or("That isn't the address of a pull request on GitHub.")?;
    let (remote, _) = github_remotes(repo)
        .into_iter()
        .find(|(_, known)| *known == repository)
        .ok_or_else(|| format!("The pull request is in {repository}, which isn't a remote of this project. Choose the project it belongs to."))?;
    let url = format!("https://github.com/{repository}/pull/{number}");
    let output = std::process::Command::new(pull_request::gh(launch)?)
        .args(["pr", "view", &url, "--json", "state,headRefName,baseRefName,isCrossRepository"])
        .env_clear()
        .envs(launch.env.clone())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run gh: {e}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("gh couldn't read the pull request: {}", error.trim().lines().last().unwrap_or("it failed")));
    }
    let view: Value = serde_json::from_slice(&output.stdout).map_err(|e| format!("gh answered in a way Vixen can't read: {e}"))?;
    match view["state"].as_str() {
        Some("OPEN") => {}
        Some("MERGED") => return Err(format!("Pull request #{number} was merged already. Start a new task for further changes.")),
        _ => return Err(format!("Pull request #{number} isn't open. Reopen it on GitHub first.")),
    }
    // Only a clear no: pushing a fork's branch to this repository would make another branch.
    if view["isCrossRepository"].as_bool() != Some(false) {
        return Err(format!("Pull request #{number} comes from a fork, which Vixen can't push to. Check it out yourself, or start a new branch."));
    }
    let name = |key: &str| view[key].as_str().filter(|name| !name.is_empty()).map(str::to_string).ok_or("gh didn't say which branches the pull request is of.");
    Ok(Found { url, remote, head: name("headRefName")?, base: name("baseRefName")? })
}

/// Refuse a branch that's checked out somewhere: git has a branch in one worktree at a time.
fn check_not_checked_out(repo: &Path, branch: &str) -> Result<(), String> {
    let Some(folder) = git::checked_out_at(repo, branch)? else { return Ok(()) };
    let same = |one: &Path, two: &Path| std::fs::canonicalize(one).is_ok_and(|one| std::fs::canonicalize(two).is_ok_and(|two| one == two));
    Err(if same(&folder, repo) {
        format!("The project's folder is on “{branch}” now. Switch it to another branch, then start the task again.")
    } else {
        format!("“{branch}” is checked out in {}. Switch that to another branch first.", folder.display())
    })
}

/// Make the local `branch` ready to work on: made from `remote` (origin/feature) when there's
/// none, moved up when it only lags behind.
fn make_ready(repo: &Path, branch: &str, remote: Option<&str>) -> Result<(), String> {
    if !git::has_branch(repo, branch) {
        return git::track(repo, remote.ok_or_else(|| format!("There's no branch “{branch}”."))?).map(|_| ());
    }
    let Some(remote) = remote else { return Ok(()) };
    match git::ahead_behind(repo, branch, remote) {
        Some((ahead, behind)) if ahead > 0 && behind > 0 => {
            Err(format!("Your local “{branch}” and {remote} each have commits the other doesn't. Merge {remote} into “{branch}” first, then start the task again."))
        }
        Some((_, behind)) if behind > 0 => git::fast_forward(repo, branch, remote).map_err(|error| format!("Couldn't bring “{branch}” up to date with {remote}: {error}")),
        _ => Ok(()),
    }
}

/// The branch `on` means, made ready, and the base branch its pull request goes into.
fn resolve(repo: &Path, launch: &OnceLock<Launch>, on: WorkOn, free: impl Fn(&str) -> Result<(), String>) -> Result<(Existing, Option<String>), String> {
    let ready = |branch: &str, remote: Option<&str>| {
        free(branch)?;
        check_not_checked_out(repo, branch)?;
        if let Some(remote) = remote {
            git::fetch_branch(repo, remote);
        }
        make_ready(repo, branch, remote)
    };
    match on {
        WorkOn::Branch(name) => {
            let local = git::has_branch(repo, &name);
            if !local && !git::remote_branches(repo)?.contains(&name) {
                return Err(format!("There's no branch “{name}” in this project."));
            }
            let branch = if local { name.clone() } else { git::local_name(&name).unwrap_or(&name).to_string() };
            let remote = if local { git::remote_of(repo, &name) } else { Some(name) };
            ready(&branch, remote.as_deref())?;
            Ok((Existing { branch, pull_request: None }, None))
        }
        WorkOn::PullRequest(url) => {
            let found = look_up(repo, launch.wait(), &url)?;
            if git::has_branch(repo, &found.head) && git::push_remote(repo, &found.head).is_some_and(|remote| remote != found.remote) {
                return Err(format!("Your local “{}” follows another remote than {}, where the pull request is. Rename your local branch first.", found.head, found.remote));
            }
            ready(&found.head, Some(&format!("{}/{}", found.remote, found.head)))?;
            if !git::has_branch(repo, &found.base) {
                let base = format!("{}/{}", found.remote, found.base);
                git::fetch_branch(repo, &base);
                git::track(repo, &base)?;
            }
            Ok((Existing { branch: found.head, pull_request: Some(found.url) }, Some(found.base)))
        }
    }
}

/// Make a task's worktree on its existing `branch`. Returns the commit its changes count from:
/// where the branch left its base, so what's on it already shows as in its pull request.
pub(super) fn create_worktree(repo: &Path, worktree: &Path, branch: &str, base: &str, start_from: Option<&str>, pull_base: bool) -> Result<String, String> {
    let (base, _) = starting_point(repo, base, start_from, pull_base);
    let tip = git::add_worktree(repo, worktree, branch)?;
    // Without a commit in common, only what the task does counts.
    Ok(git::run(repo, &["merge-base", &tip, &base]).map_or(tip, |commit| commit.trim().to_string()))
}

/// Why no other task can work on `branch` of a project, if a task has it.
pub(super) fn check_free(agents: &HashMap<String, Saved>, project_id: &str, branch: &str, own: Option<&str>) -> Result<(), String> {
    let has_it = |agent: &Agent| {
        // An archived task on an existing branch let go of it; one that made its branch comes back to it.
        let holds = if agent.archived.is_some() { !agent.existing_branch && !agent.base_commit.is_empty() } else { agent.existing_branch || !agent.base_commit.is_empty() };
        holds && agent.project_id == project_id && agent.branch == branch && agent.role != Role::Reviewer && Some(agent.id.as_str()) != own
    };
    match agents.values().map(|saved| &saved.agent).find(|agent| has_it(agent)) {
        Some(agent) if agent.archived.is_some() => Err(format!("“{branch}” belongs to the archived task “{}”. Restore that task instead.", agent.title)),
        Some(agent) => Err(format!("“{}” is already working on “{branch}”. Continue there instead.", agent.title)),
        None => Ok(()),
    }
}

impl AgentManager {
    /// Start a task on a branch that's there already, or on a pull request's.
    pub async fn create_on(self: &Arc<Self>, project_id: &str, prompt: &str, mut picks: Picks, on: WorkOn) -> Result<AgentView, String> {
        if prompt.trim().is_empty() {
            return Err("Tell the agent what to do.".into());
        }
        if picks.stacked_on.as_deref().is_some_and(|id| !id.is_empty()) {
            return Err("A task can't work on an existing branch and build on another task. Pick one of the two.".into());
        }
        let project = self.project(project_id)?;
        let (repo, launch, manager, id): (PathBuf, _, _, _) = (project.path.clone(), self.launch.clone(), self.clone(), project.id.clone());
        let (existing, base) = tokio::task::spawn_blocking(move || resolve(&repo, &launch, on, |branch| check_free(&manager.agents.lock().unwrap(), &id, branch, None)))
            .await
            .map_err(|e| e.to_string())??;
        picks.base_branch = base;
        picks.existing = Some(existing);
        self.create_picked(project_id, prompt, picks)
    }

    /// For a task started from a pull request: its first message with what the pull request says
    /// so far, and its title to name the task by.
    pub(super) async fn read_its_pull_request(&self, id: &str, prompt: String) -> (String, Option<String>) {
        let Ok(Some(url)) = self.with_agent(id, |saved| saved.agent.pull_request.clone().filter(|_| saved.agent.existing_branch)) else { return (prompt, None) };
        let (launch, lookup) = (self.launch.clone(), url.clone());
        let order = super::new_token();
        let asked = tokio::task::spawn_blocking(move || pull_request::ask(launch.wait(), &lookup)).await.map_err(|e| e.to_string()).and_then(|asked| asked);
        let (prompt, title, notice) = match asked {
            Ok((view, inline)) => {
                // What it's told now isn't news to it later.
                let text = self.update(id, |saved| pull_request::introduce(order, &url, &view, &inline, &mut saved.agent.pull_request_watch)).unwrap_or_default();
                let title = view["title"].as_str().map(str::trim).filter(|title| !title.is_empty()).map(str::to_string);
                let notice = Entry::Notice { text: format!("Read the pull request “{}” for the agent.", title.as_deref().unwrap_or(&url)), is_error: false };
                (format!("{prompt}\n\n{text}"), title, notice)
            }
            Err(error) => {
                (prompt, None, Entry::Notice { text: format!("Vixen couldn't read the pull request, so the agent starts with your message only. {error}"), is_error: true })
            }
        };
        if let Ok(index) = self.update(id, |saved| saved.transcript.push(notice)) {
            self.emit_entry(id, index);
        }
        (prompt, title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_requests_address_gives_its_repository_and_number() {
        let expected = Some(("acme/app".to_string(), 7));
        for url in ["https://github.com/Acme/App/pull/7", "https://github.com/acme/app/pull/7/files#diff-1", "https://github.com/acme/app/pull/7?w=1"] {
            assert_eq!(parts_of(url), expected, "{url}");
        }
        for url in ["https://github.com/acme/app/issues/7", "https://github.com/acme/app/pull/x", "https://example.com/acme/app/pull/7", "acme/app#7"] {
            assert_eq!(parts_of(url), None, "{url}");
        }
    }

    #[test]
    fn a_github_remote_is_known_by_every_kind_of_address() {
        for address in [
            "git@github.com:Acme/App.git",
            "https://github.com/acme/app",
            "https://github.com/acme/app.git/",
            "ssh://git@github.com/acme/app.git",
            "ssh://git@github.com:22/acme/app.git",
        ] {
            assert_eq!(repository_of(address).as_deref(), Some("acme/app"), "{address}");
        }
        for address in ["git@gitlab.com:acme/app.git", "/Users/ann/app.git", "https://github.com/acme"] {
            assert_eq!(repository_of(address), None, "{address}");
        }
    }
}

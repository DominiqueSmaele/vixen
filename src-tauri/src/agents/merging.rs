//! Finishing a task's work: opening its pull request, merging it into its base branch, or
//! discarding it, and marking the task meanwhile so only one git step runs in its worktree.

use std::path::Path;
use std::process::Stdio;

use super::stream::Entry;
use super::{
    Agent, AgentManager, DISCARDING, EDITING, FINISHING, Finishing, GitWork, Launch, PUSHING, Role, SETTLE_POLL, SETTLE_WAITS, branches, git, pull_request, stack, worktree_left,
};

impl AgentManager {
    /// Commit everything, push the agent's branch and open a pull request into its base
    /// branch on GitHub, or push to the one it already has. The worktree stays, so the agent
    /// can keep working on review comments. Returns the pull request's address. Without a
    /// `message`, a model writes the pull request's title and description.
    pub async fn open_pull_request(&self, id: &str, message: &str) -> Result<String, String> {
        let pushing = self.start_git_work(id, PUSHING).await?;
        let opened = Box::pin(self.open_pull_request_held(id, message)).await;
        drop(pushing);
        // Merging when ready takes in what was pushed by hand.
        if opened.is_ok() {
            self.advance_soon(id);
        }
        opened
    }

    /// `open_pull_request`, for a caller that marked the task as having its worktree changed already.
    pub(super) async fn open_pull_request_held(&self, id: &str, message: &str) -> Result<String, String> {
        let (agent, project) = self.finishable(id)?;
        match agent.role {
            Role::Reviewer => return Err("A reviewer changes nothing, so there's nothing to open a pull request for.".into()),
            Role::Worker => return Err("A worker's branch goes into its lead's branch. Merge it instead.".into()),
            _ => {}
        }
        if !git::has_remote(&project.path) {
            return Err("This project has no remote to push to. Add one, then open the pull request again.".into());
        }
        // The task below is pushed too, so it changes as its stack asks first; that can change
        // what this one owes, so this one comes after. Also when nothing is owed any more: the
        // change may be under way still.
        if let Some(below) = self.idle_below(&agent)? {
            self.settle_before_finishing(&below).await.map_err(|error| format!("“{}”, which this task builds on, has to change first. {error}", below.title))?;
        }
        let agent = self.agent(id)?;
        self.settle_before_finishing(&agent).await?;
        let agent = self.agent(id)?;
        // Commits pushed to a pull request that was merged or closed would go nowhere.
        if let Some(url) = &agent.pull_request
            && let Err(refused) = self.pull_request_takes_pushes(id, url).await
        {
            self.note(id, format!("Couldn't push to the pull request: {refused}"), true)?;
            self.emit_agent(id);
            return Err(refused);
        }
        // An empty message is written from the changes: from the whole branch for a new pull
        // request, whose title and description it becomes.
        let message = self.message_or_written(&agent, message, agent.pull_request.is_none()).await;
        let launch = self.launch.clone();
        let existing = agent.pull_request.clone();
        let had_one = existing.is_some();
        let below = self.idle_below(&agent)?;
        let below_id = below.as_ref().map(|below| below.id.clone());
        // The task below has its work committed and pushed too, so nothing else changes it meanwhile.
        let _below_pushing = match &below_id {
            Some(below) => Some(self.start_git_work(below, PUSHING).await?),
            None => None,
        };
        let (pushed, outcome) = tokio::task::spawn_blocking(move || {
            let mut pushed = (false, false);
            let outcome = (|| -> Result<String, String> {
                let launch = launch.wait();
                if let Some(below) = &below {
                    stack::push_below(below)?;
                    pushed.0 = true;
                }
                git::check_worktree(&agent.worktree, &agent.branch)?;
                git::commit_all(&agent.worktree, &message)?;
                if git::commits_ahead(&agent.worktree, &agent.base_branch, &agent.branch)? == 0 {
                    return Err(format!("There's nothing on this branch that {} doesn't have yet.", agent.base_branch));
                }
                git::push_branch_over(&agent.worktree, &agent.branch, agent.restack.replaces.as_deref())?;
                pushed.1 = true;
                if let Some(url) = existing {
                    return Ok(url);
                }
                create_pull_request(launch, &agent, &message)
            })();
            (pushed, outcome)
        })
        .await
        .map_err(|e| e.to_string())?;
        // What a rewritten branch replaced on origin is gone once it's pushed.
        if let Some(below) = below_id.filter(|_| pushed.0) {
            self.pushed(&below);
        }
        if pushed.1 {
            self.pushed(id);
        }

        let (text, is_error) = match &outcome {
            Ok(url) if had_one => (format!("Pushed to the pull request: {url}"), false),
            Ok(url) => (format!("Opened a pull request: {url}"), false),
            Err(error) if had_one => (format!("Couldn't push to the pull request: {error}"), true),
            Err(error) => (format!("Couldn't open a pull request: {error}"), true),
        };
        let url = outcome.as_ref().ok().cloned();
        let index = self.update(id, |saved| {
            if url.is_some() {
                saved.agent.pull_request = url;
            }
            saved.transcript.push(Entry::Notice { text, is_error })
        })?;
        self.emit_entry(id, index);
        self.emit_agent(id);
        if outcome.is_ok() {
            self.follow_pull_request(id);
        }
        outcome
    }

    /// Commit everything with `message`, or one written for it when it's empty, put it on top
    /// of the base branch, push, and clean up.
    pub async fn merge(&self, id: &str, message: &str) -> Result<String, String> {
        let _finishing = self.start_merging(id)?;
        Box::pin(self.merge_finishing(id, message, None)).await
    }

    /// `merge`, of only the files the user looked at: `reviewed` is the fingerprint `diff` gave.
    /// When the files changed since, as an agent told something while the merge dialog was
    /// open, nothing is merged.
    pub async fn merge_reviewed(&self, id: &str, message: &str, reviewed: &str) -> Result<String, String> {
        let agent = self.agent(id)?;
        // Merged here behind GitHub's back, its checks and reviews would count for nothing.
        let open = agent.pull_request.is_some() && !matches!(agent.pull_request_watch.state.as_str(), "MERGED" | "CLOSED");
        if open && agent.role != Role::Worker && self.below(&agent).is_none() {
            return Err("This task has an open pull request. Merge that instead.".into());
        }
        let _finishing = self.start_merging(id)?;
        Box::pin(self.merge_finishing(id, message, Some(reviewed.to_string()))).await
    }

    /// `start_finishing` for a merge the user or a lead asked for, saying why it can't start.
    pub(super) fn start_merging(&self, id: &str) -> Result<Finishing<'_>, String> {
        self.mark_git_work(id, FINISHING).map_err(|doing| if doing == FINISHING { "Vixen is merging this task already.".to_string() } else { doing })
    }

    /// Wait until no other task is merged into `checkout`, and hold it until the guard is dropped.
    pub(super) async fn merging_into(&self, checkout: &Path) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = self.checkouts.lock().unwrap().entry(checkout.to_path_buf()).or_default().clone();
        lock.lock_owned().await
    }

    /// Mark task `id` as being merged until the guard is dropped; None when it is already, or
    /// while Vixen changes its worktree with git otherwise. A change for its stack under way is
    /// waited for by merging itself (`settle_before_finishing`).
    pub(super) fn start_finishing(&self, id: &str) -> Option<Finishing<'_>> {
        self.mark_git_work(id, FINISHING).ok()
    }

    /// Mark task `id` as having its worktree changed with git as `doing` says, until the guard
    /// is dropped: messages and other such steps are refused meanwhile, with `doing`. Refused
    /// itself while another such step is under way; a change for the task's stack under way is
    /// waited for, a few seconds at most, and none starts once it's marked.
    pub(super) async fn start_git_work(&self, id: &str, doing: &'static str) -> Result<Finishing<'_>, String> {
        let guard = self.mark_git_work(id, doing)?;
        // Checked after marking, while a settle marks before it checks: of the two, one waits.
        self.settle_over(id).await?;
        Ok(guard)
    }

    /// Wait until no change for the stack of task `id` is under way, a few seconds at most.
    pub(super) async fn settle_over(&self, id: &str) -> Result<(), String> {
        for _ in 0..SETTLE_WAITS {
            if !self.is_settling(id) {
                return Ok(());
            }
            tokio::time::sleep(SETTLE_POLL).await;
        }
        Err(stack::SETTLING.into())
    }

    /// `start_git_work` for a step that can't wait: refused while the task's stack changes it.
    pub(super) fn start_git_work_now(&self, id: &str, doing: &'static str) -> Result<Finishing<'_>, String> {
        let guard = self.mark_git_work(id, doing)?;
        if self.is_settling(id) {
            return Err(stack::SETTLING.into());
        }
        Ok(guard)
    }

    /// What a message to task `id` hears while Vixen changes its worktree with git. Saving the
    /// user's edit isn't such a step: an agent may work meanwhile.
    pub(super) fn git_work_on(&self, id: &str) -> Option<&'static str> {
        self.finishing.lock().unwrap().get(id).map(|work| work.doing).filter(|doing| *doing != EDITING)
    }

    pub(super) fn mark_git_work(&self, id: &str, doing: &'static str) -> Result<Finishing<'_>, String> {
        let mut marked = self.finishing.lock().unwrap();
        if let Some(other) = marked.get(id) {
            return Err(other.doing.to_string());
        }
        marked.insert(id.to_string(), GitWork { doing, settle_after: false });
        Ok(Finishing { manager: self, id: id.to_string() })
    }

    /// `merge`, for a caller that marked the task as being merged already. With `reviewed`, only
    /// while the files are still those (`git::fingerprint`).
    pub(super) async fn merge_finishing(&self, id: &str, message: &str, reviewed: Option<String>) -> Result<String, String> {
        let (agent, project) = self.finishable(id)?;
        if agent.role == Role::Reviewer {
            return Err("A reviewer changes nothing, so there's nothing to merge.".into());
        }
        // The task below takes the work in, so nothing starts it meanwhile either.
        let below_id = if agent.role == Role::Worker { None } else { self.below(&agent).map(|below| below.id) };
        let _below_finishing = match &below_id {
            Some(below) => Some(self.start_finishing(below).ok_or("Vixen is merging the task this one builds on. Try again once that's done.")?),
            None => None,
        };
        // A change to its branch under way may still ask one of this task's.
        if let Some(below) = &below_id {
            self.settle_over(below).await?;
        }
        let below = if agent.role == Role::Worker { None } else { self.idle_below(&agent)? };
        self.settle_before_finishing(&agent).await?;
        let agent = self.agent(id)?;
        // An empty message is written from the changes.
        let message = self.message_or_written(&agent, message, false).await;
        if agent.role == Role::Worker {
            return Box::pin(self.merge_into_parent(id, &message, reviewed)).await;
        }
        if let Some(below) = below {
            return self.merge_into(id, &below, &message, reviewed).await;
        }
        self.clear_children_for_merge(id).await?;
        self.kill(id);
        self.stop_dev_server(id);
        self.close_terminal(id);
        self.stop_actions(id).await;
        self.dev_server_gone(id).await;

        let repo = project.path.clone();
        let merging = agent.clone();
        let pull_base = self.options.lock().unwrap().pull_base;
        // Another task merged into the same base branch waits: both fast-forward the project's checkout.
        let checkout = self.merging_into(&project.path).await;
        let (merged, replaced) = tokio::task::spawn_blocking(move || {
            let agent = merging;
            let on_remote = git::pushed_work(&agent.worktree, &agent.branch, agent.restack.replaces.as_deref()).filter(|_| !agent.existing_branch);
            let merged = (|| -> Result<(String, bool), String> {
                git::check_worktree(&agent.worktree, &agent.branch)?;
                git::check_submodules(&agent.worktree, &agent.base_commit)?;
                // Pull requests merged on GitHub since: the base takes them first, as a new task's
                // does, or else the push after the merge would be refused.
                if pull_base {
                    git::catch_up(&repo, &agent.base_branch);
                }
                let committed = git::commit_reviewed(&agent.worktree, &message, reviewed.as_deref())?;
                let tip = git::run(&agent.worktree, &["rev-parse", "HEAD"])?.trim().to_string();
                if let Err(error) = git::merge(&repo, &agent.worktree, &agent.branch, &agent.base_branch, agent.existing_branch) {
                    // Not merged: the commit made for it goes again, so the work is as it was.
                    let kept = committed.then(|| git::uncommit(&agent.worktree, &tip, &agent.branch)).flatten();
                    return Err(kept.map_or(error.clone(), |kept| format!("{error}\n\n{kept}")));
                }
                // Rebased onto a base that moved on, its commits went in as new ones.
                let rebased = git::run(&repo, &["merge-base", "--is-ancestor", &tip, &agent.base_branch]).is_err();
                let pushed = if git::has_remote(&repo) {
                    match git::push(&repo, &agent.base_branch) {
                        Ok(_) => format!("Merged into {} and pushed.", agent.base_branch),
                        Err(error) => format!("Merged into {}, but the push failed: {error}", agent.base_branch),
                    }
                } else {
                    format!("Merged into {}. There's no remote to push to.", agent.base_branch)
                };
                Ok((pushed, rebased))
            })();
            // Rebased and then not merged, as when the checkout has changes in the way: its next push replaces the old commits.
            let replaced = git::left_behind(&agent.worktree, on_remote).filter(|_| merged.is_err());
            (merged, replaced)
        })
        .await
        .map_err(|e| e.to_string())?;
        drop(checkout);
        if replaced.is_some() {
            let _ = self.update(id, |saved| saved.agent.restack.replaced(replaced));
        }
        let mut rebased = false;
        let outcome = match merged {
            Ok((pushed, moved)) => {
                rebased = moved;
                // Only once the work is safely merged: teardown may throw away what's in the worktree.
                let teardown = self.run_teardown_scripts(id).await;
                let repo = project.path.clone();
                let leaving = agent.clone();
                let removed = tokio::task::spawn_blocking(move || {
                    git::drop_checkpoints(&repo, &leaving.id);
                    if leaving.existing_branch { git::remove_worktree_folder(&repo, &leaving.worktree) } else { git::remove_worktree(&repo, &leaving.worktree, &leaving.branch) }
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|removed| removed);
                // The work is merged and pushed already: a folder left behind is only a warning.
                let left = removed.err().map(|error| worktree_left(&agent.worktree, &error));
                Ok([Some(pushed), teardown, left].into_iter().flatten().collect::<Vec<_>>().join(" "))
            }
            Err(error) => Err(error),
        };

        match outcome {
            Ok(summary) => {
                self.release(id).await;
                self.followers_go(id);
                self.ended_as(&agent, if rebased { &stack::Left::Rebased } else { &stack::Left::Merged });
                self.leave_merged(id);
                self.refresh_project(&project.id);
                Ok(summary)
            }
            Err(error) => {
                let index = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: format!("Merge failed: {error}"), is_error: true }))?;
                self.emit_entry(id, index);
                Err(error)
            }
        }
    }

    /// Throw the agent's work away: process, worktree and branch. Returns a sentence to show
    /// when its teardown script failed; the rest is cleaned up all the same.
    pub async fn discard(&self, id: &str) -> Result<Option<String>, String> {
        let _discarding = self.start_git_work(id, DISCARDING).await?;
        self.discard_held(id).await
    }

    /// `discard`, for a caller that marked the task as being discarded already.
    pub(super) async fn discard_held(&self, id: &str) -> Result<Option<String>, String> {
        let lead = self.with_agent(id, |saved| saved.agent.parent_id.clone().filter(|_| saved.agent.role == Role::Worker))?;
        let warning = self.discard_with_children(id).await?;
        if let Some(lead) = lead {
            self.worker_left(&lead);
        }
        Ok(warning)
    }

    /// `discard`, with the agent's workers and reviewers.
    pub(super) async fn discard_with_children(&self, id: &str) -> Result<Option<String>, String> {
        let agent = self.with_agent(id, |saved| saved.agent.clone())?;
        let mut warnings = Vec::new();
        // Its workers and reviewers go with it.
        for child in self.children(id) {
            let _discarding = self.start_git_work(&child.id, DISCARDING).await?;
            warnings.extend(Box::pin(self.discard_with_children(&child.id)).await?);
        }
        if agent.role == Role::Reviewer {
            // The worktree is its author's.
            self.kill(id);
            self.forget(id);
            return Ok(None);
        }
        let repo = self.project(&agent.project_id).map(|project| project.path).ok();
        self.kill(id);
        self.stop_setup(id).await;
        self.let_go_of_sides(id, "discarded");
        self.stop_dev_server(id);
        self.close_terminal(id);
        self.stop_actions(id).await;
        self.dev_server_gone(id).await;
        warnings.extend(self.run_teardown_scripts(id).await);
        if let Some(repo) = repo {
            tokio::task::spawn_blocking(move || {
                git::drop_checkpoints(&repo, &agent.id);
                // A name the task never got to use may be a branch of the user's own by now.
                if branches::made_its_branch(&agent) { git::remove_worktree(&repo, &agent.worktree, &agent.branch) } else { git::remove_worktree_folder(&repo, &agent.worktree) }
            })
            .await
            .map_err(|e| e.to_string())??;
        }
        self.release(id).await;
        self.followers_held(id, "was discarded");
        if let Ok(gone) = self.agent(id) {
            self.ended(&gone, false);
        }
        self.forget(id);
        Ok((!warnings.is_empty()).then(|| warnings.join(" ")))
    }

    /// Give back what the agent's app was given: its databases go.
    pub(super) async fn release(&self, id: &str) {
        // Forgotten before it's dropped, so it's dropped once: by a second time, another
        // task or the user may have a database of that name.
        for database in self.update(id, |saved| saved.agent.env.take_databases()).unwrap_or_default() {
            let _ = self.host.drop_database(&database).await;
        }
    }
}

/// Open a pull request with GitHub's `gh` tool: the commit message's first line is its title,
/// the rest its description.
pub(super) fn create_pull_request(launch: &Launch, agent: &Agent, message: &str) -> Result<String, String> {
    let gh = pull_request::gh(launch)?;
    let (title, body) = pull_request_title_and_body(message, agent.closes.as_deref());
    let output = std::process::Command::new(gh)
        .args(["pr", "create", "--base", &agent.base_branch, "--head", &agent.branch, "--title", title, "--body", &body])
        .current_dir(&agent.worktree)
        .env_clear()
        .envs(launch.env.clone())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run gh: {e}"))?;
    let (stdout, stderr) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let link = |text: &str| text.split_whitespace().rev().find(|word| word.starts_with("https://")).map(str::to_string);
    if output.status.success() {
        return link(&stdout).ok_or_else(|| "gh opened the pull request but didn't say where.".to_string());
    }
    // One opened outside Vixen for this branch already: use that.
    if stderr.contains("already exists")
        && let Some(url) = link(&stderr)
    {
        return Ok(url);
    }
    if stderr.contains("gh auth login") || stderr.contains("not logged") {
        return Err("gh isn't signed in to GitHub. Run `gh auth login` in a terminal, then try again.".into());
    }
    Err(stderr.trim().lines().last().unwrap_or("gh failed.").to_string())
}

/// A pull request's title, the message's first line, and its description, the rest. A task
/// from an issue closes it: `closes` goes at the end on a line of its own, unless the
/// description has it already.
pub(super) fn pull_request_title_and_body<'a>(message: &'a str, closes: Option<&str>) -> (&'a str, String) {
    let (title, body) = message.split_once('\n').map(|(title, body)| (title.trim(), body.trim())).unwrap_or((message.trim(), ""));
    let body = match closes {
        Some(closes) if body.is_empty() => closes.to_string(),
        Some(closes) if body.lines().any(|line| line.trim() == closes) => body.to_string(),
        Some(closes) => format!("{body}\n\n{closes}"),
        None => body.to_string(),
    };
    (title, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_request_description_ends_with_the_line_that_closes_its_issue_once() {
        let structured = "Fix Safari login\n\n## Summary\n\nIt sent the wrong cookie.\n\n## How to test\n\n- Sign in on Safari.";
        let closes = Some("Closes https://github.com/acme/app/issues/12");
        let (title, body) = pull_request_title_and_body(structured, closes);
        assert_eq!(title, "Fix Safari login");
        assert_eq!(body, "## Summary\n\nIt sent the wrong cookie.\n\n## How to test\n\n- Sign in on Safari.\n\nCloses https://github.com/acme/app/issues/12");
        assert_eq!(
            pull_request_title_and_body(&format!("Fix it\n\n{}\n\nCloses https://github.com/acme/app/issues/12", "Done."), closes).1,
            "Done.\n\nCloses https://github.com/acme/app/issues/12"
        );
        assert_eq!(pull_request_title_and_body("Fix it", closes), ("Fix it", "Closes https://github.com/acme/app/issues/12".to_string()));
        assert_eq!(pull_request_title_and_body("Fix it\n\nDone.", None), ("Fix it", "Done.".to_string()));
    }
}

//! Finishing a task from its bar: where its branch stands, and merging its pull request on GitHub.
//! The bar itself is drawn from this and from what's known of the pull request, in
//! `ui/finish-logic.ts`. Merging without being asked is in `auto_merge.rs`.
//!
//! What always holds:
//! - Only the commit the user was shown is merged. GitHub's head, the worktree's and the one shown
//!   are the same, with nothing left to commit, looked at again right before; GitHub is held to it too.
//! - Only a pull request that's ready is merged, by a look made for this merge, not by an older one.
//! - One git step per task at a time: merging marks the task as every other such step does, so of two
//!   at once one is refused, and no message starts its agent meanwhile.
//! - Whatever `gh` says of a merge, GitHub is asked what came of it: a merge that went through but
//!   seemed to fail counts, and one GitHub only queued doesn't.
//! - What follows from a merge is done once, by whoever sees first that it's merged.
//! - Counting takes no lock of git's and changes nothing.

use serde::Serialize;

use super::pull_request::{self, CLOSED_REFUSAL};
use super::pull_request_status::{CheckOutcome, PullRequestStatus, ReviewDecision, Why};
use super::stack::Left;
use super::{Agent, AgentManager, Role, git};

/// Why nothing is merged once the branch isn't as it was shown.
const MOVED_ON: &str = "The branch changed since you looked at it, so nothing was merged. Look at it again, then merge.";
/// What the user hears when the pull request was merged before Vixen got to it.
const MERGED_ALREADY: &str = "The pull request was merged already.";

/// Where a task's branch stands, for the bar that finishes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BranchState {
    /// The commit its worktree is at.
    pub head: String,
    /// Files that changed since, new ones included.
    pub to_commit: u32,
    /// Its commits that aren't on the remote. None without a remote.
    pub to_push: Option<u32>,
    /// Its commits that aren't in its base branch.
    pub ahead: u32,
    /// Whether a pull request can be made: there's a remote that may be on GitHub, and `gh`.
    pub pull_requests: bool,
    /// Vixen changes its branch right now, asked or by itself.
    pub busy: bool,
    /// How its pull request merges, one of `MERGE_METHODS`.
    pub merge_method: String,
}

/// Why a pull request that stands as `status` says can't be merged now; None when it can.
fn waits_for(status: &PullRequestStatus) -> Option<&'static str> {
    let any = |outcome| status.checks.iter().any(|check| check.outcome == outcome);
    if status.draft {
        Some("The pull request is a draft. Mark it as ready on GitHub first.")
    } else if status.conflicts == Some(true) {
        Some("The pull request conflicts with its base branch. Have the agent fix that first.")
    } else if any(CheckOutcome::Failed) || any(CheckOutcome::Cancelled) {
        Some("Not every check on the pull request passed. Fix or run them again first.")
    } else if any(CheckOutcome::Running) || !status.settled {
        Some("The pull request's checks aren't done yet. Merge it once they passed.")
    } else if status.review == Some(ReviewDecision::ChangesRequested) {
        Some("A reviewer asked for changes on the pull request. Take care of those first.")
    } else if status.review == Some(ReviewDecision::ReviewRequired) {
        Some("The pull request needs a review on GitHub first.")
    } else if status.conflicts.is_none() {
        Some("GitHub is still working out whether the pull request conflicts. Try again in a moment.")
    } else {
        None
    }
}

impl AgentManager {
    /// Where task `id`'s branch stands now. Reads only, also while a git step of Vixen's runs.
    pub async fn branch_state(&self, id: &str) -> Result<BranchState, String> {
        let agent = self.agent(id)?;
        if agent.archived.is_some() || agent.base_commit.is_empty() {
            return Err("This task has no worktree.".into());
        }
        let working = || self.finishing.lock().unwrap().contains_key(id) || self.is_settling(id);
        let before = working();
        let merge_method = self.merge_setting(&agent.project_id)?;
        let launch = self.launch.clone();
        let mut state = tokio::task::spawn_blocking(move || -> Result<BranchState, String> {
            let worktree = &agent.worktree;
            let standing = git::unfinished(worktree, &agent.branch, &agent.base_commit)?;
            let pull_requests = standing.remote.as_ref().is_some_and(|remote| git::may_be_on_github(worktree, remote)) && pull_request::gh(launch.wait()).is_ok();
            Ok(BranchState { head: standing.head, to_commit: standing.to_commit, to_push: standing.to_push, ahead: standing.ahead, pull_requests, busy: false, merge_method })
        })
        .await
        .map_err(|e| e.to_string())??;
        // A step that began or ended meanwhile may have changed it halfway.
        state.busy = before || working();
        Ok(state)
    }

    /// Merge task `id`'s pull request on GitHub the way its project merges them, while it's ready
    /// and still at `head`, the commit the user was shown. The task stays. Returns a sentence to show.
    pub async fn merge_pull_request(&self, id: &str, head: &str) -> Result<String, String> {
        let _finishing = self.start_merging(id)?;
        self.settle_over(id).await?;
        let (agent, _) = self.finishable(id)?;
        if matches!(agent.role, Role::Reviewer | Role::Worker) {
            return Err("Only a task you started has a pull request to merge.".into());
        }
        let url = agent.pull_request.clone().ok_or("This task has no pull request yet. Create one first.")?;
        if agent.limit_wait.is_some() {
            return Err("The usage limit stopped the agent part-way, so its work isn't done. Merge once it is.".into());
        }
        // Its commits are still to change, or a discarded task's are still among them.
        if !agent.restack.is_empty() {
            return Err("A task in its stack changed, so its branch has to change first. Push it again, then merge.".into());
        }
        if let Some(worker) = self.children(id).into_iter().find(|child| child.role == Role::Worker) {
            return Err(format!("“{}” is still open. Merge or discard its workers first.", worker.title));
        }
        self.holds_only(&agent, head).await?;
        let (method, place) = self.merge_method(&agent.project_id)?;

        self.look_at_pull_request(id, &url, false, Some(Why::Changed)).await.map_err(|error| format!("Vixen couldn't check the pull request, so nothing was merged. {error}"))?;
        let watch = self.agent(id)?.pull_request_watch;
        match watch.state.as_str() {
            "MERGED" => return Ok(MERGED_ALREADY.into()),
            "CLOSED" => return Err(CLOSED_REFUSAL.into()),
            _ => {}
        }
        if watch.merge_sent {
            return Err("GitHub was asked to merge it already. Refresh the pull request before you ask again.".into());
        }
        let status = watch.status.filter(|status| status.url == url).ok_or("The pull request changed just now, so nothing was merged. Try again in a moment.")?;
        if status.head != head {
            return Err(MOVED_ON.into());
        }
        if let Some(why) = waits_for(&status) {
            return Err(why.into());
        }
        // GitHub took a while to answer: a file may have been edited since.
        self.holds_only(&agent, head).await?;

        let (launch, target, at) = (self.launch.clone(), url.clone(), head.to_string());
        let (merged, state) = tokio::task::spawn_blocking(move || {
            let launch = launch.wait();
            let merged = pull_request::merge(launch, &target, &at, method);
            (merged, pull_request::state_of(launch, &target).map(|(state, _)| state))
        })
        .await
        .map_err(|e| e.to_string())?;
        match merged {
            Ok(kept) if state.as_deref() == Ok("MERGED") => {
                self.merged_here(&agent, kept, format!("Merged the pull request: {url}"));
                Ok(format!("Merged the pull request into {}.", if status.base.is_empty() { &agent.base_branch } else { &status.base }))
            }
            // Queued, or GitHub can't tell yet: the next look sees it merged.
            Ok(_) => {
                self.note_quietly(id, |saved| saved.agent.pull_request_watch.merge_sent = true)?;
                self.emit_agent(id);
                self.follow_pull_request(id);
                Ok("GitHub took the merge, and does it once it's the pull request's turn.".into())
            }
            Err(error) => {
                // What the bar shows next is how it really is, also when it was merged after all.
                let _ = self.look_at_pull_request(id, &url, false, Some(Why::Changed)).await;
                if self.agent(id)?.pull_request_watch.state == "MERGED" {
                    return Ok(MERGED_ALREADY.into());
                }
                let why = if error.to_lowercase().contains("head branch was modified") { MOVED_ON.to_string() } else { method.explain(&error, &place, "merge again") };
                self.note(id, format!("Vixen couldn't merge the pull request: {why}"), true)?;
                self.emit_agent(id);
                Err(why)
            }
        }
    }

    /// Refused unless `agent`'s worktree is at `head`, on its branch, with nothing left to commit.
    async fn holds_only(&self, agent: &Agent, head: &str) -> Result<(), String> {
        let (worktree, branch, base, head) = (agent.worktree.clone(), agent.branch.clone(), agent.base_commit.clone(), head.to_string());
        tokio::task::spawn_blocking(move || {
            git::check_worktree(&worktree, &branch)?;
            let now = git::unfinished(&worktree, &branch, &base)?;
            if now.to_commit > 0 {
                return Err("There are changes that aren't in the pull request yet, so nothing was merged. Commit and push them first.".into());
            }
            if head.is_empty() || now.head != head { Err(MOVED_ON.into()) } else { Ok(()) }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Vixen just merged `agent`'s pull request, its commits `kept` as they are or squashed or
    /// rebased. Says `text` in the conversation. What follows for other tasks is left to whoever
    /// saw it merged first, which may have been a look at the same moment.
    pub(super) fn merged_here(&self, agent: &Agent, kept: bool, text: String) {
        let archives = {
            let options = self.options.lock().unwrap();
            // Only the watcher's rounds archive, so with it off nothing would.
            options.archive_merged_on_github && options.watch_pull_requests
        };
        let first = self
            .update(&agent.id, |saved| {
                saved.agent.merge_when_ready.on = false;
                saved.agent.merged = true;
                let watch = &mut saved.agent.pull_request_watch;
                let first = watch.state != "MERGED";
                watch.merged_here();
                watch.archive |= first && archives;
                first
            })
            .unwrap_or(false);
        let _ = self.note(&agent.id, text, false);
        self.emit_agent(&agent.id);
        if !first {
            return;
        }
        self.base_moved(agent);
        self.landed(agent);
        if kept {
            self.ended(agent, true);
        } else {
            // Squashed or rebased: the tasks built on it drop its own commits.
            self.ended_as(agent, &Left::Squashed { onto: format!("origin/{}", agent.base_branch) });
        }
        self.followers_go(&agent.id);
    }
}

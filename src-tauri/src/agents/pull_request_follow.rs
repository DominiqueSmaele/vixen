//! Looking at a pull request again soon after it changed, rather than at the watcher's next round:
//! after a push, a change of its base branch, a merge into that, or a merge GitHub queued. GitHub
//! takes a few seconds to work out conflicts and to start checks.
//!
//! What always holds:
//! - One follow per task: a newer one replaces it, which then looks no more.
//! - It ends once GitHub said all there is to wait for, and when the task is archived or removed
//!   or its pull request merged. What takes longer is left to the rounds.
//! - It does what a round does, one pull request at a time with those. With watching off it only
//!   reads: the agent hears nothing, and nothing is merged.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use super::pull_request_status::{PullRequestStatus, Why};
use super::{Agent, AgentManager, new_token};

/// How long after a change its pull request is looked at. The third look comes long enough after
/// the first for one without checks to count as having none.
const LOOKS: [Duration; 4] = [Duration::from_secs(3), Duration::from_secs(10), Duration::from_secs(25), Duration::from_secs(50)];
/// How many looks there are at least: right after a merge, GitHub may still tell how it was before.
const LEAST_LOOKS: usize = 2;
/// How long a pull request that merges on its own has no checks before Vixen takes it to have none.
const QUIET: Duration = Duration::from_secs(20);
/// The same in a repository with GitHub workflows, whose checks may still be on their way.
const QUIET_WITH_WORKFLOWS: Duration = Duration::from_mins(2);

/// The follows under way, by the task's id, and how patient they are.
pub(super) struct Follows {
    under_way: HashMap<String, u64>,
    pub looks: Vec<Duration>,
    pub quiet: Duration,
    pub quiet_with_workflows: Duration,
}

impl Default for Follows {
    fn default() -> Self {
        // Tests look when they say so, and those about following set how soon it looks.
        if cfg!(test) {
            return Self { under_way: HashMap::new(), looks: Vec::new(), quiet: Duration::ZERO, quiet_with_workflows: Duration::ZERO };
        }
        Self { under_way: HashMap::new(), looks: LOOKS.to_vec(), quiet: QUIET, quiet_with_workflows: QUIET_WITH_WORKFLOWS }
    }
}

impl Follows {
    pub(super) fn forget(&mut self, id: &str) {
        self.under_way.remove(id);
    }

    #[cfg(test)]
    pub(super) fn is_following(&self, id: &str) -> bool {
        self.under_way.contains_key(id)
    }
}

impl AgentManager {
    /// Task `id`'s pull request changed, or is about to: look at it a few times, in the background.
    pub(super) fn follow_pull_request(&self, id: &str) {
        let Some(this) = self.this.upgrade() else { return };
        if self.open_pull_request_of(id).is_none() {
            return;
        }
        let token = new_token();
        let looks = {
            let mut follows = self.pull_request_follows.lock().unwrap();
            follows.under_way.insert(id.to_string(), token);
            follows.looks.clone()
        };
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            this.look_while_it_changes(&id, token, &looks).await;
            let mut follows = this.pull_request_follows.lock().unwrap();
            if follows.under_way.get(&id) == Some(&token) {
                follows.under_way.remove(&id);
            }
        });
    }

    async fn look_while_it_changes(self: &Arc<Self>, id: &str, token: u64, looks: &[Duration]) {
        let started = tokio::time::Instant::now();
        for (at, after) in looks.iter().enumerate() {
            tokio::time::sleep_until(started + *after).await;
            if self.pull_request_follows.lock().unwrap().under_way.get(id) != Some(&token) {
                return;
            }
            let Some(url) = self.open_pull_request_of(id) else { return };
            if self.options.lock().unwrap().watch_pull_requests {
                self.check_pull_request(id, &url).await;
            } else {
                let _ = self.look_again(id, Why::Changed).await;
            }
            if at + 1 >= LEAST_LOOKS && self.agent(id).is_ok_and(|agent| is_known(&agent)) {
                return;
            }
        }
    }

    /// The open tasks of a project whose pull request goes into `base` and isn't merged or closed.
    pub(super) fn open_pull_requests_into(&self, project_id: &str, base: &str) -> Vec<String> {
        let agents = self.agents.lock().unwrap();
        let open = |agent: &&Agent| {
            let into = agent.project_id == project_id && agent.base_branch == base;
            into && agent.pull_request.is_some() && agent.archived.is_none() && !matches!(agent.pull_request_watch.state.as_str(), "MERGED" | "CLOSED")
        };
        agents.values().map(|saved| &saved.agent).filter(open).map(|agent| agent.id.clone()).collect()
    }

    /// Whether `agent`'s pull request had no checks for long enough to take it that none come.
    pub(super) fn has_no_checks(&self, agent: &Agent) -> bool {
        let Some(quiet) = agent.pull_request_watch.status.as_ref().and_then(PullRequestStatus::quiet_for) else { return false };
        let has_workflows = std::fs::read_dir(agent.worktree.join(".github/workflows")).is_ok_and(|mut files| files.next().is_some());
        let follows = self.pull_request_follows.lock().unwrap();
        quiet >= if has_workflows { follows.quiet_with_workflows } else { follows.quiet }
    }
}

/// Whether GitHub said everything about `agent`'s pull request that comes soon after a change:
/// whether it conflicts, and which checks it has. A merge it was asked for isn't done yet.
fn is_known(agent: &Agent) -> bool {
    let watch = &agent.pull_request_watch;
    watch.error.is_none() && !watch.merge_sent && watch.status.as_ref().is_some_and(|status| status.settled && status.conflicts.is_some())
}

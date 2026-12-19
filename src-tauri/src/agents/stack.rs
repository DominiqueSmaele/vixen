//! Stacked tasks: a task that builds on another task's work before that work is merged. It
//! starts from the other task's branch, merges into it while it's open, opens its pull request
//! against it, and moves onto that task's base branch once the task below is merged.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Agent, AgentManager, AgentStatus, Entry, Launch, Role, git, pull_request};

/// How a task's branch has to change since its stack changed. Its worktree is only changed
/// while it isn't working, so this waits for its turn to end, or for it to be merged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Owed {
    /// A task built on this one whose pull request was merged into this branch on GitHub:
    /// the worktree takes that in.
    pub pull: Option<String>,
    /// The task this one built on was thrown away: its commits come off this branch.
    pub drop: Option<Dropped>,
    /// The user heard why it couldn't be done yet.
    pub told: bool,
}

impl Owed {
    pub fn is_empty(&self) -> bool {
        self.pull.is_none() && self.drop.is_none()
    }
}

/// A discarded task's work, still on the branch of a task built on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dropped {
    pub title: String,
    /// Its last commit this branch has: everything up to it comes off.
    pub upto: String,
}

/// A task whose worktree mustn't change under it now.
pub(super) fn busy(agent: &Agent) -> bool {
    matches!(agent.status, AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Preparing | AgentStatus::Queued)
}

impl AgentManager {
    /// The task a new one stacks on, if one may build on it now.
    pub(super) fn stack_base(&self, below: &str, project_id: &str) -> Result<Agent, String> {
        let agent = self.agent(below).map_err(|_| "The task to build on no longer exists.".to_string())?;
        if agent.project_id != project_id || !matches!(agent.role, Role::Solo | Role::Lead) {
            return Err("A task can only build on another task of the same project.".into());
        }
        if agent.archived.is_some() {
            return Err(super::ARCHIVED.into());
        }
        if agent.looking || agent.base_commit.is_empty() {
            return Err(format!("“{}” hasn't changed anything yet, so there's nothing to build on.", agent.title));
        }
        if busy(&agent) {
            return Err(format!("“{}” is still working. Build on it once its turn is over.", agent.title));
        }
        Ok(agent)
    }

    /// Commit the work so far of the task a new one stacks on, so the new task starts from all of it.
    pub(super) fn commit_below(&self, below: &Agent) -> Result<(), String> {
        let committed = git::commit_all(&below.worktree, &format!("Work so far on “{}”", below.title)).map_err(|error| format!("Couldn't commit the work to build on: {error}"))?;
        if committed {
            let _ = self.note(&below.id, "Vixen committed the work so far, so another task can build on it.".into(), false);
        }
        Ok(())
    }

    /// The open task `agent` builds on, if it still does.
    pub(super) fn below(&self, agent: &Agent) -> Option<Agent> {
        let below = self.agent(agent.stacked_on.as_deref()?).ok()?;
        (below.archived.is_none() && below.branch == agent.base_branch).then_some(below)
    }

    /// The task `agent` builds on, which merging or pushing it changes: refused while it works.
    pub(super) fn idle_below(&self, agent: &Agent) -> Result<Option<Agent>, String> {
        match self.below(agent) {
            Some(below) if busy(&below) => Err(format!("“{}”, which this task builds on, is working. Try again once its turn is over.", below.title)),
            below => Ok(below),
        }
    }

    /// `below` left: merged into its base branch, or thrown away. The tasks that built on it
    /// build on that base branch now, and their pull requests are aimed at it. Thrown away,
    /// its commits come off their branches.
    pub(super) fn restack(&self, below: &Agent, merged: bool) {
        // In a stack of three, the top task builds on the bottom one now.
        let under = self.below(below).map(|under| under.id);
        let above: Vec<Agent> =
            self.agents.lock().unwrap().values().filter(|saved| saved.agent.stacked_on.as_deref() == Some(below.id.as_str())).map(|saved| saved.agent.clone()).collect();
        for agent in above {
            let dropping = !merged && !agent.base_commit.is_empty();
            let text = if merged {
                format!("“{}” was merged, so this task builds on {} now.", below.title, below.base_branch)
            } else {
                format!("“{}” was discarded, so this task builds on {} now. Vixen takes that task's commits off this branch.", below.title, below.base_branch)
            };
            let moved = self.update(&agent.id, |saved| {
                saved.agent.stacked_on.clone_from(&under);
                saved.agent.base_branch.clone_from(&below.base_branch);
                if dropping {
                    saved.agent.restack.drop = Some(Dropped { title: below.title.clone(), upto: saved.agent.base_commit.clone() });
                    saved.agent.restack.told = false;
                }
                saved.transcript.push(Entry::Notice { text, is_error: false })
            });
            if let Ok(index) = moved {
                self.emit_entry(&agent.id, index);
                self.emit_agent(&agent.id);
            }
            // A pull request merged or closed already has nothing to aim.
            let open = !matches!(agent.pull_request_watch.state.as_str(), "MERGED" | "CLOSED");
            if let Some(url) = agent.pull_request.clone().filter(|_| open) {
                let (launch, base) = (self.launch.clone(), below.base_branch.clone());
                std::thread::spawn(move || {
                    let _ = retarget(launch.wait(), &url, &base);
                });
            }
            self.settle_soon(&agent.id);
        }
    }

    /// The open tasks built on task `id`.
    pub(super) fn above(&self, id: &str) -> Vec<String> {
        self.agents.lock().unwrap().values().filter(|saved| saved.agent.stacked_on.as_deref() == Some(id)).map(|saved| saved.agent.id.clone()).collect()
    }

    /// `below` was squashed or rebased on GitHub, as its repository only allows that: the tasks
    /// that were built on it still have its commits as they were, which its base doesn't.
    pub(super) fn squashed_below(&self, above: &[String], below: &Agent) {
        let text = format!(
            "“{}” was squashed on GitHub, so this branch still has its original commits. Update this task from {} before opening or merging its pull request, so they don't show again.",
            below.title, below.base_branch
        );
        for id in above {
            let _ = self.note(id, text.clone(), false);
            self.emit_agent(id);
        }
    }

    /// `agent`'s pull request was merged on GitHub, into the branch of the task it builds on:
    /// that task's worktree takes the work in, or else merging it would leave it out.
    pub(super) fn landed(&self, agent: &Agent) {
        let Some(below) = self.below(agent) else { return };
        let _ = self.update(&below.id, |saved| {
            saved.agent.restack.pull = Some(agent.title.clone());
            saved.agent.restack.told = false;
        });
        self.settle_soon(&below.id);
    }

    /// Change a task's branch as its stack asks, in the background, unless it's working.
    pub(super) fn settle_soon(&self, id: &str) {
        let Some(this) = self.this.upgrade() else { return };
        let id = id.to_string();
        tauri::async_runtime::spawn(async move { this.settle_when_idle(&id).await });
    }

    /// Change a task's branch as its stack asks, unless it's working. What gets in the way is
    /// said once in its conversation.
    pub(super) async fn settle_when_idle(&self, id: &str) {
        let Ok(agent) = self.agent(id) else { return };
        if agent.restack.is_empty() || busy(&agent) {
            self.refresh_standing(id);
            return;
        }
        if let Err(error) = self.settle_stack(id).await {
            let first = self.update(id, |saved| !std::mem::replace(&mut saved.agent.restack.told, true)).unwrap_or(false);
            if first {
                let _ = self.note(id, error, true);
                self.emit_agent(id);
            }
        }
    }

    /// Before a task is merged or pushed: its branch changed as its stack asks, so it neither
    /// leaves out work merged into it on GitHub nor brings in a discarded task's.
    pub(super) async fn settle_before_finishing(&self, agent: &Agent) -> Result<(), String> {
        if agent.restack.is_empty() {
            return Ok(());
        }
        if busy(agent) {
            return Err("A task in its stack changed, so its branch has to change first. Try again once its turn is over.".into());
        }
        self.settle_stack(&agent.id).await
    }

    /// Take in what was merged into the task's branch on GitHub, and take a discarded task's
    /// commits off it. The caller makes sure it isn't working.
    async fn settle_stack(&self, id: &str) -> Result<(), String> {
        let agent = self.agent(id)?;
        if agent.base_commit.is_empty() {
            // Not started yet: it starts from its base branch as it is then.
            let _ = self.update(id, |saved| saved.agent.restack = Owed::default());
            return Ok(());
        }
        if let Some(dropped) = agent.restack.drop.clone() {
            let (worktree, base) = (agent.worktree.clone(), agent.base_branch.clone());
            let rebased = tokio::task::spawn_blocking(move || drop_discarded(&worktree, &base, &dropped)).await.map_err(|e| e.to_string())??;
            let title = agent.restack.drop.as_ref().map(|dropped| dropped.title.clone()).unwrap_or_default();
            let _ = self.update(id, |saved| {
                if let Some(commit) = rebased {
                    saved.agent.base_commit = commit;
                }
                saved.agent.restack.drop = None;
                saved.agent.restack.told = false;
            });
            let _ = self.note(id, format!("Took the commits of “{title}” off this branch."), false);
        }
        if let Some(title) = agent.restack.pull.clone() {
            let (worktree, branch, own) = (agent.worktree.clone(), agent.branch.clone(), agent.title.clone());
            let shown = title.clone();
            tokio::task::spawn_blocking(move || take_merged(&worktree, &branch, &own, &shown)).await.map_err(|e| e.to_string())??;
            let _ = self.update(id, |saved| {
                saved.agent.restack.pull = None;
                saved.agent.restack.told = false;
            });
            let _ = self.note(id, format!("Took in “{title}”, which was merged into this branch on GitHub."), false);
        }
        self.measure(id).await
    }
}

/// Take a discarded task's commits, up to `dropped.upto`, off the worktree's branch, keeping what
/// came after on top of `base`. The commit it then starts from, or None when they're gone already.
fn drop_discarded(worktree: &Path, base: &str, dropped: &Dropped) -> Result<Option<String>, String> {
    if git::run(worktree, &["merge-base", "--is-ancestor", &dropped.upto, "HEAD"]).is_err() {
        return Ok(None);
    }
    git::rebase_without(worktree, base, &dropped.upto).map(Some).map_err(|error| {
        let short: String = dropped.upto.chars().take(10).collect();
        format!(
            "Vixen couldn't take the commits of “{}”, which was discarded, off this branch. {error} Ask the agent to run `git rebase --onto {base} {short}` and resolve the conflicts.",
            dropped.title
        )
    })
}

/// Merge what's on origin's copy of `branch` into the worktree: a task built on it was merged there.
fn take_merged(worktree: &Path, branch: &str, own: &str, merged: &str) -> Result<(), String> {
    let remote = format!("origin/{branch}");
    git::fetch_branch(worktree, &remote);
    if git::run(worktree, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}")]).is_err() {
        return Ok(());
    }
    git::commit_all(worktree, &format!("Work so far on “{own}”"))?;
    if let Err(error) = git::run(worktree, &["merge", "--no-edit", &remote]) {
        let _ = git::run(worktree, &["merge", "--abort"]);
        return Err(format!(
            "“{merged}” was merged into {branch} on GitHub, but it conflicts with the work here, so Vixen didn't take it in. Ask the agent to run `git pull origin {branch}` and resolve the conflicts.\n\n{error}"
        ));
    }
    Ok(())
}

/// Before a stacked task's pull request opens: the branch of the task below on GitHub too, as its base.
pub(super) fn push_below(below: &Agent) -> Result<(), String> {
    git::commit_all(&below.worktree, &format!("Work so far on “{}”", below.title))?;
    git::push_branch(&below.worktree, &below.branch).map_err(|error| format!("Couldn't push “{}”, which this task builds on: {error}", below.title))
}

/// Aim a pull request at another base branch.
fn retarget(launch: &Launch, url: &str, base: &str) -> Result<(), String> {
    let gh = pull_request::gh(launch)?;
    let output = std::process::Command::new(gh)
        .args(["pr", "edit", url, "--base", base])
        .env_clear()
        .envs(launch.env.clone())
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run gh: {e}"))?;
    if output.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&output.stderr).trim().to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_saved_before_stacks_could_change_owe_nothing() {
        let owed: Owed = serde_json::from_str("{}").unwrap();
        assert!(owed.is_empty() && !owed.told);
    }
}

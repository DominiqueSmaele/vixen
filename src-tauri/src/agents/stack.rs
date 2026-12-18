//! Stacked tasks: a task that builds on another task's work before that work is merged. It
//! starts from the other task's branch, merges into it while it's open, opens its pull request
//! against it, and moves onto the base branch once the task below is merged.

use super::{Agent, AgentManager, AgentStatus, Entry, Launch, Role, git, pull_request};

impl AgentManager {
    /// The task a new one stacks on, with its work so far committed on its branch, so the new
    /// task starts from all of it.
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
        if matches!(agent.status, AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Preparing | AgentStatus::Queued) {
            return Err(format!("“{}” is still working. Build on it once its turn is over.", agent.title));
        }
        let committed = git::commit_all(&agent.worktree, &format!("Work so far on “{}”", agent.title)).map_err(|error| format!("Couldn't commit the work to build on: {error}"))?;
        if committed {
            let text = "Vixen committed the work so far, so another task can build on it.".to_string();
            if let Ok(index) = self.update(below, |saved| saved.transcript.push(Entry::Notice { text, is_error: false })) {
                self.emit_entry(below, index);
            }
        }
        Ok(agent)
    }

    /// The open task `agent` builds on, if it still does.
    pub(super) fn below(&self, agent: &Agent) -> Option<Agent> {
        let below = self.agent(agent.stacked_on.as_deref()?).ok()?;
        (below.archived.is_none() && below.branch == agent.base_branch).then_some(below)
    }

    /// `below` left: merged into its base branch, or thrown away. The tasks that built on it build
    /// on that base branch now, and their pull requests are aimed at it.
    pub(super) fn restack(&self, below: &Agent, merged: bool) {
        let above: Vec<Agent> =
            self.agents.lock().unwrap().values().filter(|saved| saved.agent.stacked_on.as_deref() == Some(below.id.as_str())).map(|saved| saved.agent.clone()).collect();
        for agent in above {
            let text = if merged {
                format!("“{}” was merged, so this task builds on {} now.", below.title, below.base_branch)
            } else {
                format!("“{}” was discarded, so this task builds on {} now. Its branch still has that task's commits.", below.title, below.base_branch)
            };
            let moved = self.update(&agent.id, |saved| {
                saved.agent.stacked_on = None;
                saved.agent.base_branch.clone_from(&below.base_branch);
                saved.transcript.push(Entry::Notice { text, is_error: !merged })
            });
            if let Ok(index) = moved {
                self.emit_entry(&agent.id, index);
                self.emit_agent(&agent.id);
            }
            self.refresh_standing(&agent.id);
            if let Some(url) = agent.pull_request.clone() {
                let (launch, base) = (self.launch.clone(), below.base_branch.clone());
                std::thread::spawn(move || {
                    let _ = retarget(launch.wait(), &url, &base);
                });
            }
        }
    }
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

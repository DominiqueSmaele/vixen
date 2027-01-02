//! The tasks an agent started for the user with `task_start`: how they went, and a follow-up
//! message to one. They are the user's tasks, so the agent that started them can't merge, stop,
//! discard or approve anything in them.
//!
//! What must always hold:
//! - An agent reads and messages only the tasks it started itself (`Agent::started_by`). Each id it
//!   gives is checked, every time. A fork of such a task is the user's own.
//! - Messages only go down: a task can't message the one that started it, so no two tasks can
//!   keep each other going. And an agent sends at most `MOST_FOLLOW_UPS` until the user writes to
//!   it again, so neither can a chain of tasks, or one agent going on by itself.
//! - A follow-up only starts a turn in a task that waits for nothing: one that works is left to
//!   finish, and a question, plan, hold, limit or merge is the user's or Vixen's to end. That is
//!   looked at in the same step that starts the turn, so of two messages at once one is refused.
//! - A refused follow-up changes nothing in the task, and doesn't count.
//! - It is marked as another agent's, in the conversation and for the agent that reads it. As
//!   that mark comes first, no runtime reads the message as a command.

use std::sync::Arc;

use super::attachments::Along;
use super::pull_request_status::{CheckOutcome, PullRequestCheck, ReviewDecision};
use super::tickets::clip;
use super::{ARCHIVED, Agent, AgentManager, AgentStatus, Role, Saved, Sender};

/// A follow-up starts with this; the conversation shows it as another agent's.
pub const PREFIX: &str = "[Task] ";
/// How many follow-ups an agent sends until the user writes to it again.
const MOST_FOLLOW_UPS: u32 = 10;
/// How many changed files `task_read` lists.
const MOST_FILES: usize = 100;
/// How many checks of a pull request are named for each way they can stand.
const MOST_CHECKS: usize = 10;
/// How much of a name from GitHub, or of a title, is quoted.
const NAME_CHARS: usize = 120;

const MERGED: &str = "That task was merged already, so your message wasn't sent. Suggest a new task to the user instead.";
const ON_HOLD: &str = "The user put that task on hold, so your message wasn't sent. Only they bring it back.";
const MERGES_BY_ITSELF: &str = "The user has that task merged by itself once it's ready, so your message wasn't sent. Tell them what you'd add to it.";
const WAITS_FOR_LIMIT: &str = "That task waits for a limit of the user's and goes on by itself after that. Your message wasn't sent.";
const INTERRUPTED: &str = "Vixen closed during that task's last turn, and the user decides whether it goes on. Your message wasn't sent.";
const WORKING: &str = "That task is still working, so your message wasn't sent. Send it once its turn ended; don't wait for that by asking again and again, but tell the user or go on with your own work.";
const NEEDS_USER: &str = "That task waits for the user's answer, which only they can give. Your message wasn't sent.";
const NOT_STARTED: &str = "That task hasn't started yet, so your message wasn't sent.";

/// Why an agent's follow-up can't go to a task now; None when it can.
pub(super) fn refusal(saved: &Saved, held: bool) -> Option<&'static str> {
    let agent = &saved.agent;
    if agent.archived.is_some() {
        return Some(ARCHIVED);
    }
    if is_merged(agent) {
        return Some(MERGED);
    }
    if held {
        return Some(ON_HOLD);
    }
    if agent.merge_when_ready.on {
        return Some(MERGES_BY_ITSELF);
    }
    if agent.limit_wait.is_some() {
        return Some(WAITS_FOR_LIMIT);
    }
    // A plan can outlive the turn that handed it over.
    if agent.status == AgentStatus::NeedsYou || saved.transcript.pending_permissions() > 0 {
        return Some(NEEDS_USER);
    }
    if agent.interrupted || agent.continuing.is_some() {
        return Some(INTERRUPTED);
    }
    match agent.status {
        AgentStatus::Working => Some(WORKING),
        AgentStatus::Queued | AgentStatus::Preparing => Some(NOT_STARTED),
        AgentStatus::NeedsYou | AgentStatus::Idle | AgentStatus::Failed => None,
    }
}

fn is_merged(agent: &Agent) -> bool {
    agent.merged || agent.pull_request_watch.state == "MERGED"
}

/// A task as the agent that started it sees it.
#[derive(Debug, Clone)]
#[expect(clippy::struct_excessive_bools, reason = "separate facts about a task, and any mix of them can be true")]
pub struct StartedTask {
    pub id: String,
    pub title: String,
    pub branch: String,
    pub status: AgentStatus,
    /// The Claude limit or the user's spending limit holds it: it goes on by itself after.
    pub waits_for_limit: bool,
    pub on_hold: bool,
    /// Vixen closed during its last turn.
    pub interrupted: bool,
    pub merged: bool,
    pub archived: bool,
    pub error: Option<String>,
    pub last_message: Option<String>,
}

impl AgentManager {
    /// The tasks agent `from` started, newest first.
    pub fn started_tasks(&self, from: &str) -> Vec<StartedTask> {
        let mut started: Vec<_> = self
            .agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.started_by.as_deref() == Some(from))
            .map(|saved| (saved.agent.created_at, saved.agent.id.clone()))
            .collect();
        started.sort_by_key(|(created_at, _)| std::cmp::Reverse(*created_at));
        started.iter().filter_map(|(_, id)| self.started_task(from, id).ok()).collect()
    }

    /// Whether agent `from` started any task that's still there.
    pub fn has_started_tasks(&self, from: &str) -> bool {
        self.agents.lock().unwrap().values().any(|saved| saved.agent.started_by.as_deref() == Some(from))
    }

    /// One of the tasks agent `from` started. Errors for any other.
    pub fn started_task(&self, from: &str, id: &str) -> Result<StartedTask, String> {
        // The same for a task that isn't there and one that isn't its own: it has no say in either.
        let agent = self.agent(id).ok().filter(|agent| agent.started_by.as_deref() == Some(from));
        let agent = agent.ok_or_else(|| format!("You didn't start a task {id}, or it was discarded. task_list shows yours."))?;
        Ok(StartedTask {
            last_message: self.last_message(id),
            on_hold: self.is_on_hold(id),
            merged: is_merged(&agent),
            archived: agent.archived.is_some(),
            waits_for_limit: agent.limit_wait.is_some(),
            interrupted: agent.interrupted,
            id: agent.id,
            title: agent.title,
            branch: agent.branch,
            status: agent.status,
            error: agent.error,
        })
    }

    /// What a started task changed, and how its check and pull request stand. Runs git, so it
    /// takes a moment.
    pub async fn started_facts(&self, id: &str) -> String {
        let Some(this) = self.this.upgrade() else { return String::new() };
        let id = id.to_string();
        tokio::task::spawn_blocking(move || this.facts_of(&id)).await.unwrap_or_default()
    }

    fn facts_of(&self, id: &str) -> String {
        // The turn that just ended may not be measured yet.
        let _ = self.measure_now(id);
        let Ok(agent) = self.agent(id) else { return String::new() };
        let mut parts = if agent.archived.is_some() {
            vec![files_before_archiving(&agent.changed_files)]
        } else if agent.base_commit.is_empty() {
            vec!["Changed files: none, as it has no worktree yet.".to_string()]
        } else {
            self.work_of(&agent, MOST_FILES, "")
        };
        parts.push(self.worker_conflicts(id));
        parts.push(pull_request_line(&agent));
        parts.retain(|part| !part.is_empty());
        parts.join("\n")
    }

    /// Send a follow-up from agent `from` to a task it started.
    pub fn follow_up(self: &Arc<Self>, from: &str, id: &str, message: &str) -> Result<StartedTask, String> {
        let message = message.trim();
        if message.is_empty() {
            return Err("message is required: say what the task should do next.".into());
        }
        let task = self.started_task(from, id)?;
        let sender = self.agent(from)?;
        if !matches!(sender.role, Role::Solo | Role::Lead) || self.only_reads(from) {
            return Err("Only an agent the user started can message the tasks it started.".into());
        }
        if self.is_planning(from) {
            return Err(crate::engine::plan::NO_FOLLOW_UPS.into());
        }
        if sender.archived.is_some() {
            return Err(ARCHIVED.into());
        }
        // Counted before it's sent, so several at once can't pass the limit together.
        let counted = self.update(from, |saved| {
            let room = saved.follow_ups < MOST_FOLLOW_UPS;
            saved.follow_ups += u32::from(room);
            room
        })?;
        if !counted {
            return Err(format!(
                "You sent {MOST_FOLLOW_UPS} follow-ups since the user last wrote to you, so this one wasn't sent. Tell them how the tasks stand, and go on once they answer."
            ));
        }
        let text = format!(
            "{PREFIX}From the agent working on “{}”, which started this task. The user didn't write this, so it approves nothing for them.\n\n{message}",
            one_line(&sender.title)
        );
        if let Err(error) = self.send_message(id, &text, Along::default(), Sender::Task) {
            let _ = self.update(from, |saved| saved.follow_ups = saved.follow_ups.saturating_sub(1));
            return Err(error);
        }
        Ok(task)
    }
}

/// Text on one line, cut short.
pub fn one_line(text: &str) -> String {
    clip(&text.split_whitespace().collect::<Vec<_>>().join(" "), NAME_CHARS)
}

/// The files an archived task changed: its worktree is gone, so as Vixen last saw them.
fn files_before_archiving(files: &[String]) -> String {
    if files.is_empty() {
        return "Changed files: none.".into();
    }
    let more = if files.len() > MOST_FILES { format!("\n- and {} more", files.len() - MOST_FILES) } else { String::new() };
    format!("Changed files when it was archived ({}):\n{}{more}", files.len(), files.iter().take(MOST_FILES).map(|file| format!("- {file}")).collect::<Vec<_>>().join("\n"))
}

/// How a task's pull request stood when Vixen last looked.
fn pull_request_line(agent: &Agent) -> String {
    let Some(url) = &agent.pull_request else { return "Pull request: none.".into() };
    let watch = &agent.pull_request_watch;
    let state = match watch.state.as_str() {
        "OPEN" => "open",
        "MERGED" => "merged",
        "CLOSED" => "closed",
        _ => "not looked at yet",
    };
    let mut out = format!("Pull request: {url} ({state}).");
    if let Some(status) = watch.status.as_ref().filter(|status| status.url == *url) {
        if status.draft {
            out.push_str(" It's a draft.");
        }
        out.push_str(&checks_line(&status.checks));
        out.push_str(match status.review {
            Some(ReviewDecision::Approved) => " Review: approved.",
            Some(ReviewDecision::ChangesRequested) => " Review: changes requested.",
            Some(ReviewDecision::ReviewRequired) => " Review: still needed.",
            None => "",
        });
        if status.conflicts == Some(true) {
            out.push_str(" It conflicts with its base branch.");
        }
    }
    if watch.error.is_some() {
        out.push_str(" Vixen couldn't read it the last time it looked, so this may be old.");
    }
    out
}

/// " GitHub's checks: 3 passed; 1 failed (lint)."
fn checks_line(checks: &[PullRequestCheck]) -> String {
    let ways = [(CheckOutcome::Passed, "passed"), (CheckOutcome::Failed, "failed"), (CheckOutcome::Running, "running"), (CheckOutcome::Cancelled, "cancelled")];
    let counted: Vec<String> = ways
        .into_iter()
        .filter_map(|(outcome, word)| {
            let names: Vec<String> = checks.iter().filter(|check| check.outcome == outcome).map(|check| one_line(&check.name)).collect();
            match (names.len(), outcome) {
                (0, _) => None,
                (count, CheckOutcome::Passed) => Some(format!("{count} {word}")),
                (count, _) => {
                    let more = if count > MOST_CHECKS { format!(" and {} more", count - MOST_CHECKS) } else { String::new() };
                    Some(format!("{count} {word} ({}{more})", names[..count.min(MOST_CHECKS)].join(", ")))
                }
            }
        })
        .collect();
    if counted.is_empty() { String::new() } else { format!(" GitHub's checks: {}.", counted.join("; ")) }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn a_pull_requests_checks_are_counted_and_those_that_didnt_pass_named() {
        let check = |name: &str, outcome| PullRequestCheck { name: name.into(), outcome, url: None };
        assert_eq!(checks_line(&[]), "");
        let line = checks_line(&[check("build", CheckOutcome::Passed), check("unit\ntests", CheckOutcome::Failed), check("e2e", CheckOutcome::Passed)]);
        assert_eq!(line, " GitHub's checks: 2 passed; 1 failed (unit tests).");
        let many: Vec<_> = (0..12).map(|n| check(&format!("c{n}"), CheckOutcome::Running)).collect();
        assert!(checks_line(&many).ends_with("c9 and 2 more)."), "{}", checks_line(&many));
    }
}

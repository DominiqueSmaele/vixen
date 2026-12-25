//! Going on after the Claude limit. Once the plan's session or weekly limit is used up, Claude
//! Code ends every turn with an error until it resets, hours later. A task stopped that way
//! waits here, and Vixen has it go on after the reset; waiting tasks on the plan start then too.
//!
//! What always holds:
//! - A stopped task goes on at most once per stop, never before the reset: whoever sends the
//!   message that has it go on ends the wait with it, in one step under the `agents` lock.
//! - Anything else sent to it, archiving it, or the user cancelling it, ends the wait.
//! - Only agents on Claude Code's own sign-in wait; other providers have their own limits.
//! - Each Claude account has its own limit: one that's used up holds only the tasks on it. The
//!   user can have a task go on on another one instead (`account_switch.rs`).
//! - A task on hold doesn't go on: it still waits, and goes on once it's back.
//! - The limit on how many agents work at once counts here too.
//! - A task that waits isn't done: it's not checked, reported, or merged on its own.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::accounts::Accounts;
use super::stream::{Event, PlanLimit, Usage};
use super::{Agent, AgentManager, AgentOptions, ModelChoice, Runtime, Saved, hold, queue};
use crate::clock::Stamp;

/// How often Vixen looks whether a limit reset. Short, as a Mac that slept through it has to
/// catch up.
const INTERVAL: Duration = Duration::from_secs(30);
/// Seconds after the reset before a task goes on: this Mac's clock may be a little ahead.
const GRACE: i64 = 60;
/// The least a task waits, in seconds, so one that keeps hitting a limit doesn't keep trying.
const SHORTEST: i64 = 5 * 60;
/// A reset this many seconds away can't be right: the longest window is a week.
const LONGEST: i64 = 8 * 24 * 60 * 60;
/// How long before a task goes on the Mac is kept awake for it, in seconds: a session's window
/// and some. The weekly limit may take days.
const AWAKE_FOR: i64 = 6 * 60 * 60;

/// What a task that no longer waits for the limit says.
pub(super) const NOT_WAITING: &str = "This task no longer waits for a limit.";
const GO_ON: &str = "Your Claude limit stopped your last turn part-way. It has reset: carry on where you left off.";

/// A task the Claude limit, or the spending limit, stopped part-way, until it goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct LimitWait {
    /// When it goes on, in Unix seconds: just after the limit resets.
    pub until: i64,
    /// The limit stops every model of the plan, so waiting tasks on it don't start either.
    #[serde(default)]
    pub whole_plan: bool,
    /// It's the daily or weekly spending limit that holds it (`total_limit.rs`), not Claude's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub spending: bool,
    /// Vixen is having it go on now: it takes up room already.
    #[serde(skip)]
    #[ts(skip)]
    pub(super) going_on: bool,
}

/// What an agent's Claude Code said about the plan's limits.
#[derive(Debug, Default)]
pub(super) struct Heard {
    /// The limit it's at, if any.
    limit: Option<PlanLimit>,
    /// Its last reply was the limit's error.
    reached: bool,
}

/// The time in Unix seconds, as Claude tells when a limit resets.
pub(super) fn now() -> i64 {
    Stamp::now().millis() / 1000
}

/// How long a task stopped by `limit` waits. None when its reset makes no sense, such as one
/// long past: then waiting won't help.
fn wait_for(limit: PlanLimit, now: i64) -> Option<LimitWait> {
    let from_now = limit.resets_at.checked_sub(now)?;
    (-SHORTEST..LONGEST).contains(&from_now).then(|| LimitWait { until: now + (from_now + GRACE).max(SHORTEST), whole_plan: limit.whole_plan, spending: false, going_on: false })
}

/// The used-up limit in the plan's last known usage, for a Claude Code that didn't say which.
fn limit_in(usage: &Usage) -> Option<PlanLimit> {
    let resets_at = [&usage.session, &usage.weekly].into_iter().flatten().filter(|window| window.status == "rejected").map(|window| window.resets_at).max()?;
    Some(PlanLimit { resets_at, whole_plan: true })
}

/// Whether a task on `choice` shouldn't start yet: it would run on the Claude plan of `account`,
/// whose limit stopped another task and hasn't reset.
pub(super) fn holds(agents: &HashMap<String, Saved>, options: &AgentOptions, choice: Option<&ModelChoice>, account: Option<&str>, accounts: &Accounts) -> bool {
    options.continue_after_limit && options.runtime(choice) == Runtime::ClaudeCode && used_up(agents, account, accounts)
}

/// Whether the plan of `account` is known to be used up: a task on it waits for the reset, or did
/// until it moved to another account.
pub(super) fn used_up(agents: &HashMap<String, Saved>, account: Option<&str>, accounts: &Accounts) -> bool {
    let now = now();
    let waits = |agent: &Agent| agent.archived.is_none() && agent.claude_account.as_deref() == account && agent.limit_wait.is_some_and(|wait| wait.whole_plan && wait.until > now);
    accounts.limited_until(account, now).is_some() || agents.values().any(|saved| waits(&saved.agent))
}

/// Whether Vixen is having the task go on right now.
pub(super) fn is_going_on(agent: &Agent) -> bool {
    agent.limit_wait.is_some_and(|wait| wait.going_on)
}

/// Whether the task goes on within hours, so the Mac had better not sleep. One that couldn't
/// go on when it was due, as its spending limit is reached, doesn't count for long.
pub(super) fn goes_on_soon(agent: &Agent) -> bool {
    let soon = |wait: LimitWait| (-SHORTEST..AWAKE_FOR).contains(&(wait.until - now()));
    agent.archived.is_none() && agent.limit_wait.is_some_and(soon)
}

impl AgentManager {
    /// Note what an event says about the plan's limits. True when that's all it says.
    pub(super) fn hear_limits(&self, id: &str, event: &Event) -> bool {
        let mut limits = self.limits.lock().unwrap();
        match event {
            Event::PlanLimit(limit) => {
                limits.entry(id.to_string()).or_default().limit = *limit;
                true
            }
            Event::LimitReached => {
                limits.entry(id.to_string()).or_default().reached = true;
                true
            }
            // It got further after all.
            Event::Text(_) | Event::ToolUse { .. } => {
                if let Some(heard) = limits.get_mut(id) {
                    heard.reached = false;
                }
                false
            }
            _ => false,
        }
    }

    /// The agent's turn ended: how long it waits, when the Claude limit is what ended it.
    pub(super) fn take_limit_stop(&self, id: &str) -> Option<LimitWait> {
        let limit = {
            let mut limits = self.limits.lock().unwrap();
            let heard = limits.get_mut(id)?;
            if !std::mem::take(&mut heard.reached) {
                return None;
            }
            heard.limit
        };
        if !self.options.lock().unwrap().continue_after_limit {
            return None;
        }
        let account = self.with_agent(id, |saved| saved.agent.claude_account.clone()).ok()?;
        let usage = account.map_or_else(|| self.usage(), |account| self.accounts.usage(&account));
        let limit = limit.or_else(|| limit_in(usage.as_ref()?))?;
        wait_for(limit, now())
    }

    /// Whether the limit is what ended the agent's turn, and how long a task would wait for it
    /// when that's known: for a task that just moved, which goes back rather than wait here.
    pub(super) fn take_heard_limit(&self, id: &str) -> (bool, Option<LimitWait>) {
        let mut limits = self.limits.lock().unwrap();
        let Some(heard) = limits.get_mut(id) else { return (false, None) };
        (std::mem::take(&mut heard.reached), heard.limit.and_then(|limit| wait_for(limit, now())))
    }

    /// Have a task the limit stopped go on now, whether or not the limit has reset.
    pub(super) fn go_on_after_limit(self: &Arc<Self>, id: &str) -> Result<(), String> {
        self.send_message(id, GO_ON, super::attachments::Along::default(), super::Sender::AfterLimit)
    }

    /// Have the tasks whose limit has reset go on, those due first ahead, while there's room.
    /// One that can't yet, as Vixen is committing its work or it spent its limit, keeps waiting.
    pub(super) fn go_on_after_resets(self: &Arc<Self>) {
        let (max_agents, wanted) = {
            let options = self.options.lock().unwrap();
            (options.max_agents, options.continue_after_limit)
        };
        // Turned off just as a turn ended, one may still have come to wait after the others stopped.
        if !wanted {
            self.cancel_limit_waits();
            return;
        }
        let now = now();
        let due = |agent: &Agent| agent.archived.is_none() && agent.limit_wait.is_some_and(|wait| wait.until <= now && !wait.going_on && !wait.spending);
        let mut ids: Vec<(i64, Stamp, String)> = {
            let agents = self.agents.lock().unwrap();
            agents
                .values()
                .filter(|saved| due(&saved.agent) && !hold::is_held(&agents, &saved.agent.id))
                .filter_map(|saved| Some((saved.agent.limit_wait?.until, saved.agent.created_at, saved.agent.id.clone())))
                .collect()
        };
        ids.sort();
        for (_, _, id) in ids {
            {
                // Room is checked and taken under one lock, as for the queue.
                let mut agents = self.agents.lock().unwrap();
                if !queue::room(&agents, max_agents) {
                    return;
                }
                let Some(wait) = agents.get_mut(&id).filter(|saved| due(&saved.agent)).and_then(|saved| saved.agent.limit_wait.as_mut()) else { continue };
                wait.going_on = true;
            }
            // Sent, the wait is over; refused, it goes on waiting for the next look.
            if self.go_on_after_limit(&id).is_err() {
                let _ = self.change(&id, false, |saved| {
                    if let Some(wait) = saved.agent.limit_wait.as_mut() {
                        wait.going_on = false;
                    }
                });
            }
        }
        self.start_queued();
    }

    /// Don't have a task go on after the Claude limit or the spending limit: its turn counts as ended with an error.
    pub fn cancel_limit_wait(&self, id: &str) -> Result<(), String> {
        self.update(id, |saved| {
            let waited = saved.agent.limit_wait.take().is_some();
            if waited {
                saved.held_back.let_go();
                saved.agent.unreported = saved.agent.reports;
            }
            waited
        })?
        .then_some(())
        .ok_or(NOT_WAITING)?;
        self.emit_agent(id);
        self.review_failed(id);
        self.report_after_turn(id);
        self.start_queued();
        Ok(())
    }

    /// The setting was turned off: no task goes on by itself any more.
    pub(super) fn cancel_limit_waits(&self) {
        let waiting: Vec<String> =
            self.agents.lock().unwrap().values().filter(|saved| saved.agent.limit_wait.is_some_and(|wait| !wait.spending)).map(|saved| saved.agent.id.clone()).collect();
        for id in waiting {
            let _ = self.cancel_limit_wait(&id);
        }
    }

    /// Have tasks go on once the Claude limit resets, for as long as Vixen runs.
    pub fn continue_after_limits(self: &Arc<Self>) {
        let manager = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            while let Some(manager) = manager.upgrade() {
                // Starting an agent takes a snapshot with git, which waits.
                let _ = tokio::task::spawn_blocking(move || {
                    manager.look_at_limits();
                    manager.go_on_after_resets();
                })
                .await;
                tokio::time::sleep(INTERVAL).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::stream::Window;

    fn limit(resets_at: i64) -> PlanLimit {
        PlanLimit { resets_at, whole_plan: true }
    }

    #[test]
    fn a_task_waits_until_just_after_the_reset_and_never_only_a_moment() {
        assert_eq!(wait_for(limit(10_000), 1_000).unwrap().until, 10_060);
        // About to reset, or just did: a short wait, so it can't stop and go on over and over.
        assert_eq!(wait_for(limit(1_010), 1_000).unwrap().until, 1_300);
        assert_eq!(wait_for(limit(990), 1_000).unwrap().until, 1_300);
    }

    #[test]
    fn a_reset_long_past_or_too_far_off_is_not_waited_for() {
        assert_eq!(wait_for(limit(1_000), 100_000), None);
        // Milliseconds rather than seconds, say.
        assert_eq!(wait_for(limit(1_797_339_600_000), 1_797_339_000), None);
        assert_eq!(wait_for(limit(i64::MIN), 1), None);
    }

    #[test]
    fn the_last_known_usage_tells_the_reset_when_claude_code_did_not() {
        let window = |resets_at, status: &str| Some(Window { utilization: 1.0, resets_at, status: status.into(), reported_at: None });
        assert_eq!(limit_in(&Usage { session: window(5, "rejected"), weekly: window(9, "allowed") }), Some(limit(5)));
        assert_eq!(limit_in(&Usage { session: window(5, "rejected"), weekly: window(9, "rejected") }), Some(limit(9)));
        assert_eq!(limit_in(&Usage { session: window(5, "allowed_warning"), weekly: None }), None);
    }

    #[test]
    fn a_wait_saved_with_only_its_time_still_loads() {
        let wait: LimitWait = serde_json::from_str(r#"{"until": 1797339600}"#).unwrap();
        assert_eq!(wait, LimitWait { until: 1_797_339_600, whole_plan: false, spending: false, going_on: false });
    }
}

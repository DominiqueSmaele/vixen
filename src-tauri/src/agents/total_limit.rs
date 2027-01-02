//! The daily and weekly spending limits, over all agents together. Once one is used up nothing
//! new starts and running agents stop at their next safe point; the work goes on by itself once
//! a new day makes room, or as soon as the user goes on anyway or raises the limit.
//!
//! A day is a local date and a week is today and the six days before it, as the usage history
//! has them, and what counts is what that history counts: turns on a Claude plan at API prices,
//! as each agent's own limit takes them, and nothing for Codex and Gemini, which don't say.
//!
//! What always holds:
//! - A cost counts once. What's counted while a turn runs is taken off what its end reports, also
//!   after a restart (`spending::Open`).
//! - Discarding or archiving a task, also in the middle of a turn, doesn't lower the total.
//! - A limit that's reached holds everyone: whatever starts a turn goes through `send_message`,
//!   `start_queued`, `start_first` or `research`, and each looks at the same total. So of agents
//!   that finish or start at once, none slips past a limit reached before.
//! - Requests already made may end above the limit; no agent makes another one after its tool
//!   calls are answered. A Claude Code agent may have just made its next one when it's stopped,
//!   and a subagent that runs as its own Claude Code gets what was left when it started.
//! - The total is kept in memory: a history that couldn't be saved holds as well, and is saved
//!   again later.
//! - Schedules, triggers, workers, reviewers and side conversations are held like any agent. What
//!   Vixen itself had to tell one meanwhile, such as a worker's report, waits with it.
//! - Held work goes on once: it's claimed under the `agents` lock, and the message that has it go
//!   on ends the wait in the same step (`send_message`). The limit on how many agents work at
//!   once, and tasks on hold, count here too. One that spent its own limit isn't claimed: it waits
//!   for the user to allow it more, and takes no other's place meanwhile.
//! - Going on anyway is for one day and one amount. Another day, or another limit, holds again.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};

use super::attachments::{Along, AttachedFile};
use super::limits::LimitWait;
use super::spending::Reached;
use super::{AgentManager, AgentStatus, HashMap, Input, ModelChoice, Role, Saved, Sender, Transcript, hold, json, queue, side, spending};

/// What an agent the limit stopped part-way is told.
const GO_ON: &str = "The user's spending limit stopped your last turn part-way. You can go on now: carry on where you left off.";
/// What an agent is told whose first message waited for the limit; that message goes with it.
const START_NOW: &str = "The user's spending limit held this task back until now. You can start.";

/// Who had a turn stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StoppedBy {
    /// It goes on by itself once the limit lets it.
    Limit,
    User,
}

/// What an agent is still to hear once the limit lets it go on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct HeldBack {
    /// Its first message, when the limit was reached while it was being set up. The conversation
    /// shows it already.
    pub first: Option<String>,
    /// What Vixen had to tell it meanwhile.
    pub messages: Vec<String>,
    /// Its turn was stopped part-way.
    pub stopped: bool,
    /// Messages the conversation shows that no running agent was given yet, oldest first, as when it
    /// couldn't start: they go along with the next one. Each leaves once a started agent has it.
    pub unheard: Vec<Unheard>,
}

/// A message the agent is still to get, as it's given to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Unheard {
    /// The start it waits for. None survives a restart of Vixen, nor does this.
    #[serde(skip)]
    pub start: u64,
    pub text: String,
    #[serde(default)]
    pub images: Vec<PathBuf>,
    #[serde(default)]
    pub files: Vec<AttachedFile>,
}

impl HeldBack {
    /// What has the agent go on.
    fn words(&self) -> String {
        let go_on = if self.first.is_some() {
            Some(START_NOW)
        } else if self.stopped || self.messages.is_empty() {
            Some(GO_ON)
        } else {
            None
        };
        go_on.into_iter().chain(self.messages.iter().map(String::as_str)).collect::<Vec<_>>().join("\n\n---\n\n")
    }

    /// Leave the agent stopped: only what the user wrote that it never got still goes with the next one.
    pub fn let_go(&mut self) {
        *self = Self { first: self.first.take(), unheard: std::mem::take(&mut self.unheard), ..Self::default() };
    }
}

/// A wait for the spending limit, until a new day at the earliest.
fn wait() -> LimitWait {
    LimitWait { until: crate::clock::next_midnight(), whole_plan: false, spending: true, going_on: false }
}

/// Whether the agent goes on once the spending limit lets it.
fn is_due(saved: &Saved) -> bool {
    let agent = &saved.agent;
    let waits = agent.limit_wait.map_or(!saved.held_back.messages.is_empty(), |wait| wait.spending && !wait.going_on);
    // A failed one tries again only for what Vixen has to tell it, as it would without a limit.
    let can = agent.status == AgentStatus::Idle || (agent.status == AgentStatus::Failed && !saved.held_back.messages.is_empty());
    waits && agent.archived.is_none() && can
}

/// Whether every tool call since the last message has its answer.
fn all_answered(transcript: &Transcript) -> bool {
    use super::Entry;
    let turn = transcript.entries.iter().rev().take_while(|entry| !matches!(entry, Entry::User { .. }));
    !turn.into_iter().any(|entry| matches!(entry, Entry::Tool { output: None, .. }))
}

impl AgentManager {
    /// The daily or weekly limit that holds every agent now.
    pub(super) fn total_reached(&self) -> Option<Reached> {
        let limits = self.options.lock().unwrap().total;
        if limits == spending::Limits::default() {
            return None;
        }
        self.spending.lock().unwrap().reached(&crate::clock::today(), limits)
    }

    /// An error saying why, while a limit holds every agent.
    pub(super) fn within_total(&self) -> Result<(), String> {
        self.total_reached().map_or(Ok(()), |reached| Err(reached.why()))
    }

    /// What all agents may still spend today; None without a limit.
    pub(super) fn total_left(&self) -> Option<f64> {
        let limits = self.options.lock().unwrap().total;
        self.spending.lock().unwrap().left(&crate::clock::today(), limits)
    }

    /// Whether a limit is reached, for an engine agent to ask before each request.
    pub(super) fn total_source(&self) -> crate::engine::OverLimit {
        let manager = self.this.clone();
        Arc::new(move || manager.upgrade().is_some_and(|manager| manager.total_reached().is_some()))
    }

    /// Go on over the limits that are reached, for the rest of today.
    pub fn go_on_over_limit(&self) {
        let limits = self.options.lock().unwrap().total;
        self.spending.lock().unwrap().lift(&crate::clock::today(), limits);
        self.save_spending();
        self.tell_spending();
        self.start_queued();
    }

    /// Count what a request of a running turn cost. `estimate` when the turn's end may correct it.
    pub(super) fn charge(&self, id: &str, cost_usd: f64, estimate: bool) {
        if cost_usd <= 0.0 {
            return;
        }
        let Ok((project_id, picked)) = self.with_agent(id, |saved| (saved.agent.project_id.clone(), saved.agent.choice.clone())) else { return };
        let choice = self.ran_on(id, picked.as_ref());
        self.record_as(id, &project_id, choice.as_ref(), cost_usd, |ledger, today, turn| ledger.charge(today, id, turn, estimate));
    }

    /// The model agent `id`'s process started on, or `picked` when none runs: the user may have
    /// picked another since, for its next message.
    fn ran_on(&self, id: &str, picked: Option<&ModelChoice>) -> Option<ModelChoice> {
        self.running.lock().unwrap().get(id).map_or_else(|| picked.cloned(), |process| process.choice.clone())
    }

    /// Count what an ended turn cost in all, less what was counted while it ran.
    pub(super) fn settle_turn(&self, id: &str, project_id: &str, choice: Option<&ModelChoice>, cost_usd: f64) {
        if cost_usd <= 0.0 && !self.spending.lock().unwrap().open.contains_key(id) {
            return;
        }
        let mut settled = spending::Settled::default();
        let choice = self.ran_on(id, choice);
        self.record_as(id, project_id, choice.as_ref(), cost_usd, |ledger, today, turn| settled = ledger.settle(today, id, turn));
        self.correct_cost(id, settled.unfinished - settled.told_again);
    }

    /// Agent `id`'s process ended: what a turn it didn't finish cost counts towards the task's own limit too.
    pub(super) fn count_unfinished_turn(&self, id: &str) {
        let unfinished = self.spending.lock().unwrap().run_ended(id);
        self.correct_cost(id, unfinished);
        if unfinished > 0.0 {
            self.save_spending();
        }
    }

    /// Change what agent `id` cost by `by` dollars.
    pub(super) fn correct_cost(&self, id: &str, by: f64) {
        if by != 0.0 && self.update(id, |saved| saved.agent.cost_usd = (saved.agent.cost_usd + by).max(0.0)).is_ok() {
            self.emit_agent(id);
        }
    }

    /// Show the usage card, and what waits, the spending as it is now.
    pub(super) fn tell_spending(&self) {
        let spending = self.spending();
        *self.told_spending.lock().unwrap() = Some((crate::clock::today(), spending.reached));
        self.host.emit("spending-changed", json!(spending));
    }

    /// Have a coding CLI's agent stop once its tool calls are answered, if a limit is reached.
    /// Vixen's engine looks itself, before each request.
    pub(super) fn stop_over_limit(&self, id: &str) {
        let in_engine = |process: &super::Running| process.abort.is_some();
        if self.running.lock().unwrap().get(id).is_none_or(in_engine) || self.total_reached().is_none() {
            return;
        }
        let may_stop = self.with_agent(id, |saved| saved.agent.status == AgentStatus::Working && all_answered(&saved.transcript)).unwrap_or(false);
        if !may_stop {
            return;
        }
        let first = {
            let mut stopping = self.stopping.lock().unwrap();
            let first = !stopping.contains_key(id);
            stopping.entry(id.to_string()).or_insert(StoppedBy::Limit);
            first
        };
        if first {
            self.write(id, Input::Interrupt);
        }
    }

    /// Whether the user, rather than the limit, is stopping the agent's turn.
    pub(super) fn is_stopped_by_user(&self, id: &str) -> bool {
        self.stopping.lock().unwrap().get(id) == Some(&StoppedBy::User)
    }

    /// The agent's turn ended: its wait, when the spending limit is what stopped it.
    pub(super) fn take_total_stop(&self, id: &str, is_error: bool) -> Option<LimitWait> {
        let stopped = self.stopping.lock().unwrap().remove(id) == Some(StoppedBy::Limit);
        // One that ended well got there first: it's done.
        (stopped && is_error).then(wait)
    }

    /// Start an agent that was just set up on its first message, or have it wait for the limit.
    /// True when it waits.
    pub(super) fn hold_first(&self, id: &str, prompt: &str) -> bool {
        if self.total_reached().is_none() {
            return false;
        }
        let held = self
            .update(id, |saved| {
                if saved.agent.archived.is_some() {
                    return false;
                }
                saved.held_back.first = Some(prompt.to_string());
                saved.agent.limit_wait = Some(wait());
                saved.agent.status = AgentStatus::Idle;
                true
            })
            .unwrap_or(false);
        if held {
            self.emit_agent(id);
            self.host.attention_changed();
            // The limit may have been lifted since it was looked at.
            self.start_queued();
        }
        held
    }

    /// Keep what Vixen has to tell an agent until the limit lets it go on. Refused for one on hold.
    pub(super) fn hold_back(&self, id: &str, text: &str) -> Result<(), String> {
        self.change_held(id, true, |saved, held| {
            if held {
                return Err(hold::HELD);
            }
            saved.held_back.messages.push(text.to_string());
            if saved.agent.status == AgentStatus::Idle && saved.agent.limit_wait.is_none() {
                saved.agent.limit_wait = Some(wait());
            }
            Ok(())
        })??;
        self.emit_agent(id);
        self.start_queued();
        Ok(())
    }

    /// Tell an agent something Vixen found out: now, or once the limit lets it go on.
    pub(super) fn send_or_hold_back(self: &Arc<Self>, id: &str, text: &str) -> Result<(), String> {
        if self.total_reached().is_some() { self.hold_back(id, text) } else { self.send(id, text) }
    }

    /// Have one agent that waits for the spending limit go on.
    pub(super) fn go_on_within_total(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let (words, told) = self.with_agent(id, |saved| (saved.held_back.words(), saved.held_back.messages.len()))?;
        self.send_message(id, &words, Along::default(), Sender::WithinTotal { told })
    }

    /// The agent that waited longest and may go on now, with the room it takes.
    pub(super) fn claim_within_total(&self) -> Option<String> {
        if self.total_reached().is_some() {
            return None;
        }
        let max_agents = self.options.lock().unwrap().max_agents;
        let mut agents = self.agents.lock().unwrap();
        let spent = |agents: &HashMap<String, Saved>, id: &str| side::allowance_in(agents, id).is_some_and(|(budget, spent)| spent >= budget);
        let due = |agents: &HashMap<String, Saved>, saved: &Saved| is_due(saved) && !hold::is_held(agents, &saved.agent.id) && !spent(agents, &saved.agent.id);
        let next = agents.values().filter(|saved| due(&agents, saved)).min_by_key(|saved| saved.agent.created_at)?.agent.id.clone();
        if !queue::room(&agents, max_agents) {
            return None;
        }
        let saved = agents.get_mut(&next)?;
        saved.agent.limit_wait = Some(LimitWait { going_on: true, ..saved.agent.limit_wait.unwrap_or_else(wait) });
        Some(next)
    }

    /// Have the agents that wait for the spending limit go on, while there's room. In the
    /// background, as the caller may be in the middle of ending another's turn.
    pub(super) fn go_on_within_limits(self: &Arc<Self>) {
        while let Some(id) = self.claim_within_total() {
            let manager = self.clone();
            tauri::async_runtime::spawn_blocking(move || {
                // Refused, as Vixen is committing its work say, it waits for the next look.
                if manager.go_on_within_total(&id).is_err() {
                    let _ = manager.change(&id, false, |saved| {
                        if let Some(wait) = saved.agent.limit_wait.as_mut() {
                            wait.going_on = false;
                        }
                    });
                }
            });
        }
    }

    /// A look at the limits every so often: a new day may have made room.
    pub(super) fn look_at_limits(self: &Arc<Self>) {
        if self.spending_unsaved.load(Ordering::SeqCst) {
            self.save_spending();
        }
        self.go_on_within_limits();
        if self.options.lock().unwrap().total == spending::Limits::default() {
            return;
        }
        let now = Some((crate::clock::today(), self.total_reached()));
        if *self.told_spending.lock().unwrap() != now {
            self.tell_spending();
        }
        self.start_queued();
    }

    /// Whether the agent's first message comes from another agent, so it isn't read as a command.
    pub(super) fn started_by_agent(&self, id: &str) -> bool {
        self.with_agent(id, |saved| matches!(saved.agent.role, Role::Worker | Role::Reviewer) || saved.agent.started_by.is_some()).unwrap_or(false)
    }
}

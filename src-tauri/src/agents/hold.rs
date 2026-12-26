//! On hold: tasks the user puts aside, until they bring them back or, snoozed, until a time.
//! Unlike the archive, a task on hold keeps everything: only its idle agent process and its app
//! are stopped, to free their memory.
//!
//! What always holds:
//! - Holding never changes or deletes a worktree, branch, database or conversation.
//! - A task is never on hold while it, or a worker or reviewer of it, works, asks something or
//!   is unread. Holding looks at that and puts it on hold in one step under the `agents` lock,
//!   and every change that starts a turn or asks for the user ends the hold in that same step
//!   (`AgentManager::change`). So of a message and a hold at the same moment, one comes first.
//! - Holding only stops the processes of a task that is still on hold as it takes them, under
//!   that lock too: a message that came in between keeps its agent.
//! - Nothing Vixen does by itself starts the agent meanwhile, except what brings the task back:
//!   its snooze ending, and news on its pull request.
//! - A snooze ends at most once: whoever takes the hold off, the clock or the user, takes the
//!   time with it.
//! - A step that fails doesn't leave it halfway: not saved, the task isn't on hold; an app that
//!   won't stop is killed, and the task is on hold all the same.
//!
//! How it goes with the rest:
//! - **Teams**: only the task at the top is put on hold, and its workers and reviewers with it:
//!   they go by its hold (`is_held`), so a team can't be half on hold.
//! - **Pinned** tasks move to On hold too, and are pinned again once back.
//! - **Stacked** tasks on top of it go on. A change its own stack asks of its branch waits.
//! - **Queued** tasks behind it keep waiting for its merge. On hold itself, a queued task isn't started.
//! - **Merging when ready** pauses, and goes on from the step it left (`OnHold::owes_step`).
//! - **Archiving by itself** leaves it alone. Merged or closed on GitHub, it comes back first.
//! - **Interrupted** tasks the user had continued, and that still waited for room, lose their turn.
//! - **The Claude limit**: one that waits for it goes on once it's back, not before.
//!   The user having it go on on another Claude account brings it back; while it moves there,
//!   it can't be put on hold.
//! - Committing, pushing, merging and archiving by hand work as ever.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{ARCHIVED, Agent, AgentManager, AgentStatus, Alert, Role, Saved};
use crate::clock::Stamp;

/// How often Vixen looks for snoozes that ended. Short, as a Mac that slept through one has to
/// catch up.
const INTERVAL: Duration = Duration::from_secs(30);
/// How long a held task's processes get to stop before they're killed.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Why something Vixen does by itself leaves a task alone.
pub(super) const HELD: &str = "This task is on hold. Bring it back first.";

/// A task the user put aside.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct OnHold {
    /// When it was put on hold.
    pub at: Stamp,
    /// When it comes back by itself. None stays on hold until it's brought back.
    #[serde(default)]
    pub until: Option<Stamp>,
    /// Merging when ready had a step to take meanwhile, which it takes once the task is back.
    #[serde(default)]
    #[ts(skip)]
    pub owes_step: bool,
}

/// The task `id` belongs to: itself, or the one at the top of the agents that started it.
fn top<'a>(agents: &'a HashMap<String, Saved>, id: &str) -> Option<&'a Agent> {
    let mut top = &agents.get(id)?.agent;
    // At most every agent once, should files ever name each other as parents.
    for _ in 0..agents.len() {
        match top.parent_id.as_deref().and_then(|parent| agents.get(parent)) {
            Some(parent) => top = &parent.agent,
            None => break,
        }
    }
    Some(top)
}

/// Whether agent `id` is on hold, by itself or with the task it belongs to.
pub(super) fn is_held(agents: &HashMap<String, Saved>, id: &str) -> bool {
    top(agents, id).is_some_and(|top| top.on_hold.is_some() && top.archived.is_none())
}

/// Task `id` with its workers and reviewers, and theirs, that aren't archived; the task last.
fn team(agents: &HashMap<String, Saved>, id: &str) -> Vec<String> {
    let mut team: Vec<String> = agents
        .values()
        .map(|saved| &saved.agent)
        .filter(|agent| agent.id != id && agent.archived.is_none() && top(agents, &agent.id).is_some_and(|top| top.id == id))
        .map(|agent| agent.id.clone())
        .collect();
    team.push(id.to_string());
    team
}

/// Why `agent` can't go on hold now, if its status is why.
fn refusal(agent: &Agent) -> Option<String> {
    let title = &agent.title;
    if agent.account_move.is_some() {
        return Some(super::account_switch::MOVING.into());
    }
    match agent.status {
        AgentStatus::Working => Some(format!("“{title}” is working. Stop it, or wait until it's done, then put it on hold.")),
        AgentStatus::NeedsYou => Some(format!("“{title}” waits for your answer. Answer or stop it, then put it on hold.")),
        AgentStatus::Preparing => Some(format!("“{title}” is still being set up. Put it on hold once it's ready.")),
        AgentStatus::Queued | AgentStatus::Idle | AgentStatus::Failed => None,
    }
}

/// Take the hold off the task agent `id` belongs to, once `id` works or asks for the user.
/// Gives the task's id and its hold.
pub(super) fn end_if_active(agents: &mut HashMap<String, Saved>, id: &str) -> Option<(String, OnHold)> {
    let agent = &agents.get(id)?.agent;
    let active = agent.unseen || matches!(agent.status, AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Preparing);
    if !active || !is_held(agents, id) {
        return None;
    }
    let top = top(agents, id)?.id.clone();
    let hold = agents.get_mut(&top)?.agent.on_hold.take()?;
    Some((top, hold))
}

impl AgentManager {
    /// Whether the agent is on hold, by itself or with the task it belongs to.
    pub(super) fn is_on_hold(&self, id: &str) -> bool {
        is_held(&self.agents.lock().unwrap(), id)
    }

    /// Put a task on hold at `now`, with its workers and reviewers: until the user brings it back,
    /// or until `until`. One on hold already gets the new time. Returns a sentence to show when
    /// something of its app still runs.
    pub async fn hold(&self, id: &str, until: Option<Stamp>, now: Stamp) -> Result<Option<String>, String> {
        if until.is_some_and(|until| until <= now) {
            return Err("Pick a time that's still to come.".into());
        }
        self.put_on_hold(id, &OnHold { at: now, until, owes_step: false })?;
        let pids = self.take_processes(id);
        self.emit_agent(id);
        self.host.attention_changed();
        let stopping = pids.clone();
        let _ = tokio::task::spawn_blocking(move || crate::process::end_groups(&stopping, STOP_GRACE)).await;
        let left = pids.into_iter().any(crate::process::group_alive);
        Ok(left.then(|| "The task is on hold, but part of it still runs. Quit that in Activity Monitor.".to_string()))
    }

    /// The hold itself, on disk before anything is stopped for it.
    fn put_on_hold(&self, id: &str, hold: &OnHold) -> Result<(), String> {
        let (before, was_unseen, children, waited, pending) = {
            let mut agents = self.agents.lock().unwrap();
            let agent = &agents.get(id).ok_or("That agent no longer exists.")?.agent;
            if agent.archived.is_some() {
                return Err(ARCHIVED.into());
            }
            if agent.parent_id.as_ref().is_some_and(|parent| agents.contains_key(parent)) {
                let kind = if agent.role == Role::Reviewer { "A review goes on hold with the task it reviews." } else { "A worker goes on hold with its lead." };
                return Err(format!("{kind} Put that task on hold instead."));
            }
            let team = team(&agents, id);
            if let Some(why) = team.iter().filter_map(|member| agents.get(member)).find_map(|saved| refusal(&saved.agent)) {
                return Err(why);
            }
            // Looked at under `agents`: git work that starts after this finds the task on hold.
            if let Some(doing) = team.iter().find_map(|member| self.finishing.lock().unwrap().get(member).map(|work| work.doing)) {
                return Err(doing.into());
            }
            if team.iter().any(|member| self.is_settling(member)) {
                return Err("Vixen is updating this task's branch. Try again in a moment.".into());
            }
            // Put aside, an interrupted one doesn't go on by itself once it's back.
            let mut waited = Vec::new();
            for member in &team {
                if agents.get_mut(member).is_some_and(|saved| saved.agent.continuing.take().is_some()) {
                    waited.push(member.clone());
                }
            }
            let mut children = Vec::new();
            for member in team.iter().filter(|member| *member != id) {
                if let Some(saved) = agents.get_mut(member).filter(|saved| saved.agent.unseen) {
                    saved.agent.unseen = false;
                    children.extend(Self::serialize(saved));
                }
            }
            let saved = agents.get_mut(id).ok_or("That agent no longer exists.")?;
            let was_unseen = std::mem::replace(&mut saved.agent.unseen, false);
            // Put on hold again, for another time, it still owes what it owed.
            let owes_step = saved.agent.on_hold.as_ref().is_some_and(|before| before.owes_step);
            let before = saved.agent.on_hold.replace(OnHold { owes_step, ..hold.clone() });
            (before, was_unseen, children, waited, Self::serialize(saved).ok_or("Vixen couldn't save the task.")?)
        };
        for child in children {
            self.write_saved(child);
        }
        for member in waited {
            self.emit_agent(&member);
        }
        self.try_write_saved(pending).map_err(|error| {
            if let Some(saved) = self.agents.lock().unwrap().get_mut(id)
                // Unless something else brought it back, or put it on hold again, meanwhile.
                && saved.agent.on_hold.as_ref().is_some_and(|now| (now.at, now.until) == (hold.at, hold.until))
            {
                saved.agent.on_hold = before;
                saved.agent.unseen = was_unseen;
            }
            format!("The task wasn't put on hold. {error}")
        })
    }

    /// Take the idle agents and apps of task `id` out of what runs, while it's on hold: their
    /// process groups, still to be stopped. None once a message brought it back.
    pub(super) fn take_processes(&self, id: &str) -> Vec<u32> {
        let mut stopped = Vec::new();
        let mut pids = Vec::new();
        {
            // Held throughout: a message ends the hold under this lock before it looks for a process.
            let agents = self.agents.lock().unwrap();
            if !is_held(&agents, id) {
                return pids;
            }
            for member in team(&agents, id) {
                if let Some(process) = self.running.lock().unwrap().remove(&member) {
                    self.killed.lock().unwrap().insert(process.token);
                    if let Some(abort) = process.abort {
                        abort.abort();
                    }
                    pids.push(process.pid);
                    stopped.push(member.clone());
                }
                pids.extend(self.dev.lock().unwrap().remove(&member).map(|server| server.pid));
            }
        }
        if let Some(tools) = self.tools.get() {
            for member in &stopped {
                tools.stopped(member);
            }
        }
        // The engine has no process of its own.
        pids.retain(|pid| *pid != 0);
        pids
    }

    /// Bring back the task `id` belongs to, by the user. One that isn't on hold stays as it is, as
    /// when its snooze just ended.
    pub fn take_off_hold(&self, id: &str) -> Result<(), String> {
        let taken = {
            let mut agents = self.agents.lock().unwrap();
            let top = top(&agents, id).ok_or("That agent no longer exists.")?;
            if top.archived.is_some() {
                return Err(ARCHIVED.into());
            }
            let top = top.id.clone();
            agents.get_mut(&top).and_then(|saved| Some((saved.agent.on_hold.take()?, Self::serialize(saved)))).map(|(hold, pending)| (top, hold, pending))
        };
        let Some((top, hold, pending)) = taken else { return Ok(()) };
        if let Some(pending) = pending {
            self.write_saved(pending);
        }
        self.came_back(&top, &hold);
        Ok(())
    }

    /// Something about task `id` needs the user: on hold, it comes back unread.
    pub(super) fn needs_a_look(&self, id: &str) {
        if self.is_on_hold(id) {
            let _ = self.change_held(id, true, |saved, held| saved.agent.unseen |= held);
        }
    }

    /// Whether the task `id` belongs to is on hold, so merging it when ready leaves its next step
    /// for when it's back.
    pub(super) fn leaves_step(&self, id: &str) -> bool {
        let mut agents = self.agents.lock().unwrap();
        if !is_held(&agents, id) {
            return false;
        }
        let Some(top) = top(&agents, id).map(|top| top.id.clone()) else { return false };
        if let Some(saved) = agents.get_mut(&top)
            && let Some(hold) = saved.agent.on_hold.as_mut()
            && !std::mem::replace(&mut hold.owes_step, true)
        {
            self.persist(saved);
        }
        true
    }

    /// Task `id` is off hold: show it, and do what waited for that. In the background, as the
    /// caller may be in the middle of starting it.
    pub(super) fn came_back(&self, id: &str, hold: &OnHold) {
        self.emit_agent(id);
        self.host.attention_changed();
        let Some(this) = self.this.upgrade() else { return };
        let (id, owes_step) = (id.to_string(), hold.owes_step);
        tauri::async_runtime::spawn_blocking(move || {
            this.settle_soon(&id);
            this.report_after_turn(&id);
            this.start_queued();
            if owes_step {
                this.take_owed_steps(&id);
            }
        });
    }

    /// Move merging when ready on for task `id` and its team, from where the hold stopped it: a
    /// verdict its reviewer gave comes first.
    fn take_owed_steps(&self, id: &str) {
        let team = team(&self.agents.lock().unwrap(), id);
        for member in team {
            let Ok(agent) = self.agent(&member) else { continue };
            let verdict = agent.merge_when_ready.reviewer.filter(|reviewer| self.agent(reviewer).is_ok_and(|reviewer| reviewer.status == AgentStatus::Idle));
            self.ready(verdict.as_deref().unwrap_or(&member));
        }
    }

    /// Bring back the tasks whose snooze ended by `now`, unread, and tell the user.
    pub(super) fn end_snoozes(&self, now: Stamp) {
        let ended: Vec<_> = {
            let mut agents = self.agents.lock().unwrap();
            let due = |agent: &Agent| agent.archived.is_none() && agent.on_hold.as_ref().and_then(|hold| hold.until).is_some_and(|until| until <= now);
            agents
                .values_mut()
                .filter(|saved| due(&saved.agent))
                .filter_map(|saved| {
                    let hold = saved.agent.on_hold.take()?;
                    // A queued one has nothing to read yet: it starts once there's room.
                    saved.agent.unseen = saved.agent.status != AgentStatus::Queued;
                    saved.agent.updated_at = now;
                    Some((saved.agent.id.clone(), saved.agent.title.clone(), hold, Self::serialize(saved)))
                })
                .collect()
        };
        for (id, title, hold, pending) in ended {
            // Saved before anyone hears of it, so a Vixen that closes now doesn't say it again.
            if let Some(pending) = pending {
                self.write_saved(pending);
            }
            self.came_back(&id, &hold);
            self.host.notify(Alert::SnoozeOver, &title, "Its snooze is over.");
        }
    }

    /// Bring back snoozed tasks at their time, for as long as Vixen runs. One due while the Mac
    /// slept or Vixen was closed comes back at the first look.
    pub fn end_snoozes_in_time(self: &Arc<Self>) {
        let manager = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            while let Some(manager) = manager.upgrade() {
                // It saves files, which waits.
                let _ = tokio::task::spawn_blocking(move || manager.end_snoozes(Stamp::now())).await;
                tokio::time::sleep(INTERVAL).await;
            }
        });
    }
}

//! Continuing every task that was interrupted when Vixen closed, with one click. Each goes on
//! through the same message as its own Continue (`continue_agent`), as soon as there's room.
//!
//! What always holds:
//! - Nothing goes on without the user's click. A turn to continue isn't saved, so after a restart
//!   the user is asked again, and putting a task on hold or in the archive takes its turn away.
//! - An interrupted task goes on at most once: the message that has it go on ends the
//!   interruption in the same step under the `agents` lock, and is refused once that ended. So
//!   of two clicks, its own Continue and any other message, the first one counts.
//! - The limit on how many agents work at once holds: room is checked and taken under that lock
//!   too. Tasks without room wait, and `start_queued` has them go on, before queued tasks start.
//! - A task on hold, archived or over its spending limit doesn't go on. One that can't doesn't
//!   stop the others, and the user hears of all of them in one message.
//! - A task that waits for the Claude limit isn't interrupted: it keeps waiting. An interrupted
//!   one on a plan that's used up waits for the reset, as queued tasks do, and so does one while
//!   the daily or weekly spending limit is reached.
//! - Side conversations are left out: they're no tasks, and are continued where they're asked.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::attachments::Along;
use super::{Agent, AgentManager, AgentStatus, Alert, Saved, Sender, hold, limits, queue};

/// What an agent whose turn stopped part-way because Vixen closed is told.
pub(super) const CARRY_ON: &str = "Vixen was closed while you were working, so your last turn stopped part-way. Carry on where you left off.";
/// Why an agent that isn't interrupted, or no longer, can't be continued.
pub(super) const NOTHING_TO_CONTINUE: &str = "This agent has nothing to continue.";

/// How far a task that Continue all was clicked for is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    /// Waits for room.
    Waits,
    /// Being told to go on: it takes up room already.
    Starts,
}

/// Whether Vixen closed during the agent's last turn, and nothing had it go on since.
pub(super) fn stopped_part_way(agent: &Agent) -> bool {
    agent.interrupted && agent.status == AgentStatus::Idle
}

/// Whether Continue all is about this task.
fn is_interrupted(agent: &Agent) -> bool {
    stopped_part_way(agent) && agent.archived.is_none() && agent.side_of.is_none() && agent.limit_wait.is_none()
}

/// Whether the user had the task continued and it didn't go on yet.
pub(super) fn waits_to_continue(agent: &Agent) -> bool {
    agent.continuing.is_some() && is_interrupted(agent)
}

/// Whether Vixen is having the task go on right now.
pub(super) fn is_starting(agent: &Agent) -> bool {
    agent.continuing == Some(Turn::Starts) && is_interrupted(agent)
}

/// The one message about the tasks that couldn't go on, each with its title and why.
fn message(refused: &[(String, String)]) -> Option<String> {
    let each: Vec<String> = refused
        .iter()
        .map(|(title, why)| {
            // Why an agent didn't start can go on for lines: its own conversation has them all.
            let why = why.lines().next().unwrap_or_default().trim().trim_end_matches('.');
            format!("“{title}” ({why})")
        })
        .collect();
    (!each.is_empty()).then(|| format!("Couldn't continue {}.", each.join(", ")))
}

/// Counts a Continue all under way, until it's dropped.
struct UnderWay<'a>(&'a AtomicUsize);

impl<'a> UnderWay<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl AgentManager {
    /// Continue every interrupted task: now while there's room, the others once there is. Gives a
    /// sentence about those that couldn't go on. It waits for git and for agents to start.
    pub fn continue_all(self: &Arc<Self>) -> Option<String> {
        let mut refused = Vec::new();
        {
            let _under_way = UnderWay::new(&self.continuing_all);
            for (id, title) in self.interrupted() {
                match self.give_turn(&id) {
                    Ok(()) => self.emit_agent(&id),
                    Err(Some(why)) => refused.push((title, why)),
                    // It went on, or away, meanwhile.
                    Err(None) => {}
                }
            }
            while let Some((id, title)) = self.claim_turn() {
                if let Err((why, _)) = self.take_turn(&id)
                    && why != NOTHING_TO_CONTINUE
                {
                    refused.push((title, why));
                }
            }
        }
        // For room that came after the last look, and room that a refused task gave back.
        self.start_queued();
        message(&refused)
    }

    /// The interrupted tasks that weren't given a turn yet, oldest first, with their titles.
    fn interrupted(&self) -> Vec<(String, String)> {
        let agents = self.agents.lock().unwrap();
        let mut found: Vec<&Agent> = agents.values().map(|saved| &saved.agent).filter(|agent| is_interrupted(agent) && agent.continuing.is_none()).collect();
        found.sort_by_key(|agent| agent.created_at);
        found.into_iter().map(|agent| (agent.id.clone(), agent.title.clone())).collect()
    }

    /// Have an interrupted task wait for its turn to go on. Refused with why it can't, or with
    /// None when there's nothing to continue any more.
    fn give_turn(&self, id: &str) -> Result<(), Option<String>> {
        let over = self.allowance(id).filter(|(budget, spent)| spent >= budget);
        self.change_held(id, false, |saved, held| {
            if !is_interrupted(&saved.agent) || saved.agent.continuing.is_some() {
                return Err(None);
            }
            if held {
                return Err(Some("on hold".to_string()));
            }
            if let Some((budget, _)) = over {
                return Err(Some(format!("over its ${budget:.2} limit")));
            }
            saved.agent.continuing = Some(Turn::Waits);
            Ok(())
        })
        .unwrap_or(Err(None))
    }

    /// Pick the oldest task that waits to go on, if there's room, and take that room for it.
    fn claim_turn(&self) -> Option<(String, String)> {
        if self.total_reached().is_some() {
            return None;
        }
        let max_agents = self.options.lock().unwrap().max_agents;
        let mut agents = self.agents.lock().unwrap();
        if !queue::room(&agents, max_agents) {
            return None;
        }
        let may_go_on = |agents: &HashMap<String, Saved>, agent: &Agent| {
            agent.continuing == Some(Turn::Waits)
                && is_interrupted(agent)
                && !hold::is_held(agents, &agent.id)
                && !limits::holds(agents, &self.options_for(&agent.project_id), agent.choice.as_ref(), agent.claude_account.as_deref(), &self.accounts)
        };
        let next = agents.values().map(|saved| &saved.agent).filter(|agent| may_go_on(&agents, agent)).min_by_key(|agent| agent.created_at)?.id.clone();
        let agent = &mut agents.get_mut(&next)?.agent;
        agent.continuing = Some(Turn::Starts);
        Some((next, agent.title.clone()))
    }

    /// Tell a task whose turn was claimed to go on. Refused with why, and whether it's still
    /// interrupted with nobody else having taken its turn away: then its room is free again.
    fn take_turn(self: &Arc<Self>, id: &str) -> Result<(), (String, bool)> {
        self.send_message(id, CARRY_ON, Along::default(), Sender::ContinueAll).map_err(|why| {
            let gave_back = self.change(id, false, |saved| saved.agent.continuing.take().is_some()).unwrap_or(false);
            if gave_back {
                self.emit_agent(id);
            }
            (why, gave_back)
        })
    }

    /// Have the tasks that wait to go on do so while there's room, in the background, as the
    /// caller may be in the middle of ending another's turn.
    pub(super) fn continue_in_turn(self: &Arc<Self>) {
        // It goes through them itself, so what couldn't go on is told in one message, and looks
        // here once more when it's done.
        if self.continuing_all.load(Ordering::SeqCst) > 0 {
            return;
        }
        while let Some((id, title)) = self.claim_turn() {
            let manager = self.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let Err((why, gave_back)) = manager.take_turn(&id) else { return };
                // One that failed to start says so itself.
                if gave_back {
                    let _ = manager.note(&id, format!("Couldn't continue this task. {why}"), true);
                    manager.host.notify(Alert::Stopped, &title, "It couldn't continue.");
                }
                manager.start_queued();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::message;

    #[test]
    fn what_couldnt_continue_is_one_sentence_with_each_task_and_why() {
        let refused = |title: &str, why: &str| (title.to_string(), why.to_string());
        assert_eq!(message(&[]), None);
        assert_eq!(
            message(&[refused("Fix login", "on hold"), refused("Add search", "Couldn't start it.\nLine two")]).as_deref(),
            Some("Couldn't continue “Fix login” (on hold), “Add search” (Couldn't start it).")
        );
    }
}

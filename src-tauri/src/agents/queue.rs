//! The queue: tasks that wait to start, for the task they follow to be merged, for room
//! when the user limits how many agents work at once, or for the Claude limit to reset or the
//! daily or weekly spending limit to let them (`total_limit.rs`).
//! Interrupted tasks the user had continued wait here for room too, ahead of those.

use std::collections::HashMap;

use super::{AgentManager, AgentStatus, Arc, Entry, ModelChoice, Saved, Stamp, continue_all, hold, limits};

/// Whether another agent may start working, with `limit` agents at most.
pub(super) fn room(agents: &HashMap<String, Saved>, limit: Option<usize>) -> bool {
    let Some(limit) = limit else { return true };
    let busy = agents
        .values()
        // A side question is a quick one: it neither waits for room nor takes any.
        .filter(|saved| saved.agent.side_of.is_none())
        .filter(|saved| {
            let busy = matches!(saved.agent.status, AgentStatus::Preparing | AgentStatus::Working | AgentStatus::NeedsYou);
            saved.agent.archived.is_none() && (busy || limits::is_going_on(&saved.agent) || continue_all::is_starting(&saved.agent))
        })
        .count();
    busy < limit
}

/// Mark a waiting task as starting, and give what it starts with: its project and first message.
fn claim(saved: &mut Saved) -> (String, String) {
    saved.agent.status = AgentStatus::Preparing;
    saved.agent.after = None;
    let prompt = saved.transcript.entries.iter().find_map(|entry| match entry {
        Entry::User { text, .. } => Some(text.clone()),
        _ => None,
    });
    (saved.agent.project_id.clone(), prompt.unwrap_or_default())
}

impl AgentManager {
    /// Whether another agent of project `project_id` on `choice` and the Claude account `account` may start working now:
    /// there's room, and neither that account's limit nor the spending limit holds it.
    pub(super) fn may_start(&self, project_id: &str, choice: Option<&ModelChoice>, account: Option<&str>) -> bool {
        if self.total_reached().is_some() {
            return false;
        }
        let options = self.options_for(project_id);
        let agents = self.agents.lock().unwrap();
        room(&agents, options.max_agents) && !limits::holds(&agents, &options, choice, account, &self.accounts)
    }

    /// Start waiting tasks, oldest first, while there's room. Tasks that follow another wait for its merge,
    /// and those on the Claude plan for its limit to reset. Those on hold aren't started.
    ///
    /// Checking for room, picking the task and marking it as starting happen under one lock, so
    /// two agents finishing at once can't start the same task twice, nor go over the limit.
    pub(super) fn start_queued(&self) {
        let Some(this) = self.this.upgrade() else { return };
        this.go_on_within_limits();
        this.continue_in_turn();
        let max_agents = self.options.lock().unwrap().max_agents;
        loop {
            if self.total_reached().is_some() {
                return;
            }
            let (id, project_id, prompt) = {
                let mut agents = self.agents.lock().unwrap();
                if !room(&agents, max_agents) {
                    return;
                }
                let next = agents
                    .values()
                    .filter(|saved| saved.agent.archived.is_none() && saved.agent.status == AgentStatus::Queued && saved.agent.after.is_none())
                    .filter(|saved| !hold::is_held(&agents, &saved.agent.id))
                    .filter(|saved| {
                        !limits::holds(&agents, &self.options_for(&saved.agent.project_id), saved.agent.choice.as_ref(), saved.agent.claude_account.as_deref(), &self.accounts)
                    })
                    .min_by_key(|saved| saved.agent.created_at)
                    .map(|saved| saved.agent.id.clone());
                let Some(saved) = next.and_then(|id| agents.get_mut(&id)) else { return };
                let (project_id, prompt) = claim(saved);
                saved.agent.updated_at = Stamp::now();
                self.persist(saved);
                (saved.agent.id.clone(), project_id, prompt)
            };
            if this.go(&id, &project_id, prompt).is_err() {
                return;
            }
        }
    }

    /// Start a waiting task now, whatever it waits for.
    pub fn start_now(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let agent = self.agent(id)?;
        if agent.archived.is_some() {
            return Err(super::ARCHIVED.into());
        }
        if agent.status != AgentStatus::Queued {
            return Err("It has started already.".into());
        }
        self.within_total()?;
        self.begin(id)
    }

    pub(super) fn begin(self: &Arc<Self>, id: &str) -> Result<(), String> {
        // Claim it only if it still waits: the queue may have started it meanwhile.
        let (project_id, prompt) = self.update(id, |saved| (saved.agent.status == AgentStatus::Queued).then(|| claim(saved)))?.ok_or("It has started already.")?;
        self.go(id, &project_id, prompt)
    }

    /// Set up a task just claimed from the queue.
    fn go(self: &Arc<Self>, id: &str, project_id: &str, prompt: String) -> Result<(), String> {
        self.emit_agent(id);
        match self.project(project_id) {
            Ok(project) => {
                self.launch(id, project, prompt);
                Ok(())
            }
            Err(error) => {
                self.fail(id, error.clone());
                Err(error)
            }
        }
    }

    /// `id` was merged: the tasks that followed it start, as soon as there's room.
    pub(super) fn followers_go(&self, id: &str) {
        let title = self.agent(id).map(|agent| agent.title).unwrap_or_default();
        let followers = self.followers(id);
        for follower in &followers {
            if let Ok(index) = self.update(follower, |saved| {
                saved.agent.after = None;
                saved.transcript.push(Entry::Notice { text: format!("“{title}” was merged, so this task can start."), is_error: false })
            }) {
                self.emit_entry(follower, index);
                self.emit_agent(follower);
            }
        }
        if !followers.is_empty() {
            self.start_queued();
        }
    }

    /// `id` won't be merged as it is: discarded, archived, or its pull request closed, as `why`
    /// says. The tasks that followed it keep waiting, for the user to decide.
    pub(super) fn followers_held(&self, id: &str, why: &str) {
        let title = self.agent(id).map(|agent| agent.title).unwrap_or_default();
        for follower in self.followers(id) {
            if let Ok(index) = self.update(&follower, |saved| {
                saved.transcript.push(Entry::Notice { text: format!("“{title}”, which this task waited for, {why}. Start it anyway, or discard it too."), is_error: true })
            }) {
                self.emit_entry(&follower, index);
                self.emit_agent(&follower);
            }
        }
    }

    fn followers(&self, id: &str) -> Vec<String> {
        self.agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.archived.is_none() && saved.agent.status == AgentStatus::Queued && saved.agent.after.as_deref() == Some(id))
            .map(|saved| saved.agent.id.clone())
            .collect()
    }
}

//! The queue: tasks that wait to start, for the task they follow to be merged, or for room
//! when the user limits how many agents work at once.

use super::{AgentManager, AgentStatus, Arc, Entry};

impl AgentManager {
    /// Whether another agent may start working now.
    pub(super) fn has_room(&self) -> bool {
        let Some(limit) = self.options.lock().unwrap().max_agents else { return true };
        let busy = self
            .agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.archived.is_none() && matches!(saved.agent.status, AgentStatus::Preparing | AgentStatus::Working | AgentStatus::NeedsYou))
            .count();
        busy < limit
    }

    /// Start waiting tasks, oldest first, while there's room. Tasks that follow another wait for its merge.
    pub(super) fn start_queued(&self) {
        let Some(this) = self.this.upgrade() else { return };
        while self.has_room() {
            let next = {
                let agents = self.agents.lock().unwrap();
                agents
                    .values()
                    .filter(|saved| saved.agent.archived.is_none() && saved.agent.status == AgentStatus::Queued && saved.agent.after.is_none())
                    .min_by_key(|saved| saved.agent.created_at)
                    .map(|saved| saved.agent.id.clone())
            };
            let Some(id) = next else { return };
            if this.begin(&id).is_err() {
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
        self.begin(id)
    }

    fn begin(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let (project_id, prompt) = self.update(id, |saved| {
            saved.agent.status = AgentStatus::Preparing;
            saved.agent.after = None;
            let prompt = saved.transcript.entries.iter().find_map(|entry| match entry {
                Entry::User { text, .. } => Some(text.clone()),
                _ => None,
            });
            (saved.agent.project_id.clone(), prompt.unwrap_or_default())
        })?;
        self.emit_agent(id);
        match self.project(&project_id) {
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

    /// `id` was merged: the tasks that followed it may start.
    pub(super) fn followers_go(&self, id: &str) {
        let title = self.agent(id).map(|agent| agent.title).unwrap_or_default();
        for follower in self.followers(id) {
            if let Ok(index) = self.update(&follower, |saved| {
                saved.agent.after = None;
                saved.transcript.push(Entry::Notice { text: format!("“{title}” was merged, so this task can start."), is_error: false })
            }) {
                self.emit_entry(&follower, index);
                self.emit_agent(&follower);
            }
        }
    }

    /// `id` was discarded: the tasks that followed it keep waiting, for the user to decide.
    pub(super) fn followers_held(&self, id: &str) {
        let title = self.agent(id).map(|agent| agent.title).unwrap_or_default();
        for follower in self.followers(id) {
            if let Ok(index) = self.update(&follower, |saved| {
                saved
                    .transcript
                    .push(Entry::Notice { text: format!("“{title}”, which this task waited for, was discarded. Start it anyway, or discard it too."), is_error: true })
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

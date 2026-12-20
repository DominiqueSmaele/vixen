//! How agents stand against each other and their base branch: the files each changed, so
//! the screen can warn when two touch the same ones, and how far the base branch moved on,
//! with a way to bring an agent's work up to date with it.

use super::{AgentManager, AgentStatus, Entry, Role, git};

impl AgentManager {
    /// Look again at what the agent changed and how far its base branch moved, in the background.
    pub(super) fn refresh_standing(&self, id: &str) {
        let Some(this) = self.this.upgrade() else { return };
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            let _ = this.measure(&id).await;
        });
    }

    /// The base branch moved (something was merged into it): look at every agent of the project again.
    pub(super) fn refresh_project(&self, project_id: &str) {
        let ids: Vec<String> = self.agents.lock().unwrap().values().filter(|saved| saved.agent.project_id == project_id).map(|saved| saved.agent.id.clone()).collect();
        for id in ids {
            self.refresh_standing(&id);
        }
    }

    /// Look at every agent, as Vixen starts: branches may have moved while it was closed.
    pub fn refresh_all(&self) {
        let ids: Vec<String> = self.agents.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.refresh_standing(&id);
        }
    }

    pub(super) async fn measure(&self, id: &str) -> Result<(), String> {
        let agent = self.agent(id)?;
        if agent.base_commit.is_empty() || agent.role == Role::Reviewer || agent.archived.is_some() {
            return Ok(());
        }
        let (worktree, measured, base_branch) = (agent.worktree.clone(), agent.base_commit.clone(), agent.base_branch.clone());
        let base_commit = measured.clone();
        let (standing, files) = tokio::task::spawn_blocking(move || -> Result<_, String> {
            let standing = git::standing(&worktree, &measured, &base_branch)?;
            let files = git::changed_files(&worktree, &standing.merge_base)?;
            Ok((standing, files))
        })
        .await
        .map_err(|e| e.to_string())??;

        // Not a change the user made: saved without counting as activity.
        let changed = self.change(id, false, |saved| {
            let agent = &mut saved.agent;
            // Its branch was rewritten meanwhile, as for its stack: what was measured is old, and
            // whatever rewrote it measures again.
            if agent.base_commit != base_commit {
                return false;
            }
            let before = (agent.base_commit.clone(), agent.changed_files.clone(), agent.behind, agent.base_files.clone());
            // It took in its base branch itself (a rebase or merge): its changes count from there.
            agent.base_commit.clone_from(&standing.merge_base);
            agent.changed_files = files;
            agent.behind = standing.behind;
            agent.base_files = standing.base_files;
            let changed = before != (agent.base_commit.clone(), agent.changed_files.clone(), agent.behind, agent.base_files.clone());
            if changed {
                self.persist(saved);
            }
            changed
        })?;
        if changed {
            self.emit_agent(id);
        }
        Ok(())
    }

    /// Put the agent's work on top of its base branch's latest commit. Refuses, changing
    /// nothing, when they conflict: then the agent can be asked to do it and resolve them.
    pub async fn update_from_base(&self, id: &str) -> Result<String, String> {
        let agent = self.agent(id)?;
        match agent.role {
            Role::Reviewer => return Err("A reviewer works in its author's worktree. Update the author instead.".into()),
            _ if agent.archived.is_some() => return Err(super::ARCHIVED.into()),
            _ if agent.base_commit.is_empty() => return Err("The agent is still being set up.".into()),
            _ if matches!(agent.status, AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Preparing) => {
                return Err("The agent is working. Update it once it's done, so its files don't change under it.".into());
            }
            _ => {}
        }
        let (worktree, base) = (agent.worktree.clone(), agent.base_branch.clone());
        let outcome = tokio::task::spawn_blocking(move || git::rebase_onto(&worktree, &base)).await.map_err(|e| e.to_string())?;
        let new_base = match outcome {
            Ok(commit) => commit,
            Err(error) => return Err(format!("{error} Nothing was changed. Ask the agent to update and resolve the conflicts.")),
        };
        let text = format!("Updated from {}: this work now sits on top of its latest commit.", agent.base_branch);
        let index = self.update(id, |saved| {
            saved.agent.base_commit = new_base;
            saved.agent.behind = 0;
            saved.agent.base_files.clear();
            saved.transcript.push(Entry::Notice { text: text.clone(), is_error: false })
        })?;
        self.emit_entry(id, index);
        self.emit_agent(id);
        self.measure(id).await?;
        Ok(text)
    }
}

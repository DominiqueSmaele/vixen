//! What the menu on a task's title changes: its name, whether it's pinned, and whether it still
//! asks to be looked at.
//!
//! A name the user picked stays: models name tasks in the background, and a name that comes
//! later never replaces the user's.

use super::{ARCHIVED, Agent, AgentManager, AgentStatus, Entry, NAMING_LIMIT, Saved};

/// How long a name the user types may be, in characters.
const LONGEST_TITLE: usize = 120;

impl AgentManager {
    /// Give a task the name the user typed. Its branch keeps its own.
    pub fn rename(&self, id: &str, title: &str) -> Result<(), String> {
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            return Err("Give the task a name.".into());
        }
        if title.chars().count() > LONGEST_TITLE {
            return Err(format!("Choose a name of at most {LONGEST_TITLE} characters."));
        }
        self.arrange(id, |agent| {
            agent.title = title;
            agent.named_by_user = true;
            Ok(())
        })
    }

    /// Have a model name the task again, after everything the user asked in it. A name the user
    /// types meanwhile wins.
    pub async fn regenerate_title(&self, id: &str) -> Result<(), String> {
        let (before, archived, asked) = self.with_agent(id, |saved| (saved.agent.title.clone(), saved.agent.archived.is_some(), asked(saved)))?;
        if archived {
            return Err(ARCHIVED.into());
        }
        if asked.is_empty() {
            return Err("Send the task a message first, so there is something to name it after.".into());
        }
        let named = tokio::time::timeout(NAMING_LIMIT, self.name_task(id, &asked)).await.ok().flatten();
        let title = named.ok_or("The model didn't come up with a title. Try again, or rename the task yourself.")?;
        self.arrange(id, |agent| {
            if !(agent.named_by_user && agent.title != before) {
                agent.title = title;
                // The user asked for this one, so a name still on its way doesn't replace it.
                agent.named_by_user = true;
            }
            Ok(())
        })
    }

    /// Keep a task on top of the sidebar, or let it go back to its place.
    pub fn set_pinned(&self, id: &str, pinned: bool) -> Result<(), String> {
        self.arrange(id, |agent| {
            agent.pinned = pinned;
            Ok(())
        })
    }

    /// Have a finished task ask to be looked at again.
    /// On hold, it comes back.
    pub fn mark_unseen(&self, id: &str) -> Result<(), String> {
        self.take_off_hold(id)?;
        self.arrange(id, |agent| {
            if !matches!(agent.status, AgentStatus::Idle | AgentStatus::Failed) {
                return Err("Wait for the task to finish before marking it unread.".into());
            }
            agent.unseen = true;
            Ok(())
        })?;
        self.host.attention_changed();
        Ok(())
    }

    /// Change how a task is listed, save it and tell the screen. Unlike `update`, it doesn't count
    /// as something happening in the task, which would move it up the list.
    pub(super) fn arrange(&self, id: &str, change: impl FnOnce(&mut Agent) -> Result<(), String>) -> Result<(), String> {
        let pending = {
            let mut agents = self.agents.lock().unwrap();
            let saved = agents.get_mut(id).ok_or("That agent no longer exists.")?;
            if saved.agent.archived.is_some() {
                return Err(ARCHIVED.into());
            }
            change(&mut saved.agent)?;
            Self::serialize(saved)
        };
        if let Some(pending) = pending {
            self.write_saved(pending);
        }
        self.emit_agent(id);
        Ok(())
    }
}

/// Everything the user asked in a task, the latest first: a long conversation is cut at its end,
/// and what it is about now matters most.
fn asked(saved: &Saved) -> String {
    let messages = saved.transcript.entries.iter().rev().filter_map(|entry| if let Entry::User { text, .. } = entry { Some(text.trim()) } else { None });
    messages.filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n\n")
}

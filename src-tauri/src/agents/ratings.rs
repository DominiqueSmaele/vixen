//! Ratings: the user's thumbs up or down on an agent's replies. The agent keeps them for its
//! conversation; the spending ledger keeps them too, by the model that wrote the reply, so the
//! usage history still counts them once the task is gone.

use serde::{Deserialize, Serialize};

use super::{Agent, AgentManager, Entry};

/// A reply the user rated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct RatedReply {
    /// The reply's transcript entry.
    pub entry: usize,
    /// Thumbs up; false is thumbs down.
    pub good: bool,
}

/// The model an agent's turns ran on, from one of its messages until the next writer's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writer {
    /// The transcript entry of the message that started its first turn.
    pub from: usize,
    /// A provider id from Settings.
    pub provider: String,
    /// Empty is the provider's default model.
    pub model: String,
}

/// The writer of the reply at `entry`; None when Vixen didn't note one yet.
fn writer_of(agent: &Agent, entry: usize) -> Option<&Writer> {
    agent.writers.iter().rev().find(|writer| writer.from <= entry)
}

impl AgentManager {
    /// Note which model the turn started by the message at `entry` runs on, so a reply rated
    /// after the user picked another model still counts for the one that wrote it.
    pub(super) fn note_writer(&self, id: &str, entry: usize) {
        let Ok(choice) = self.with_agent(id, |saved| saved.agent.choice.clone()) else { return };
        let provider = self.options.lock().unwrap().provider_of(choice.as_ref());
        let model = choice.map(|choice| choice.model).unwrap_or_default();
        let known = self.with_agent(id, |saved| saved.agent.writers.last().is_some_and(|last| last.provider == provider && last.model == model));
        if known == Ok(false) {
            let _ = self.update(id, |saved| saved.agent.writers.push(Writer { from: entry, provider, model }));
        }
    }

    /// Rate the agent's reply at `entry`: good, bad, or None to take the rating back.
    pub fn rate_reply(&self, id: &str, entry: usize, good: Option<bool>) -> Result<(), String> {
        let (writer, choice) = self
            .update(id, |saved| {
                if !matches!(saved.transcript.entries.get(entry), Some(Entry::Assistant { .. })) {
                    return None;
                }
                saved.agent.ratings.retain(|rated| rated.entry != entry);
                saved.agent.ratings.extend(good.map(|good| RatedReply { entry, good }));
                Some((writer_of(&saved.agent, entry).cloned(), saved.agent.choice.clone()))
            })?
            .ok_or("Only an agent's replies can be rated.")?;
        // A reply from before Vixen noted writers counts for the model the agent has now.
        let (provider, model) = match writer {
            Some(writer) => (writer.provider, writer.model),
            None => (self.options.lock().unwrap().provider_of(choice.as_ref()), choice.map(|choice| choice.model).unwrap_or_default()),
        };
        self.spending.lock().unwrap().rate(&crate::clock::today(), id, entry, &provider, &model, good);
        self.save_spending();
        self.emit_agent(id);
        Ok(())
    }
}

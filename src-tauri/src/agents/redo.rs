//! Redo: the agent answers the user's last message again. Its files go back to how they were
//! before that message first, and the earlier reply stays in the conversation.
//!
//! What always holds:
//! - The message is sent again only after the files went back, or when the agent had none.
//! - A redo that's refused beforehand changes neither the files nor the conversation.
//! - A reply is redone once, however often it's asked: `send_message` looks again, as it takes
//!   the message, whether anything was said since the reply.

use std::path::PathBuf;
use std::sync::Arc;

use super::attachments::Along;
use super::{Agent, AgentManager, AgentStatus, AttachedFile, Entry, Role, Sender};

/// Told to the agent with the message it answers again.
const AGAIN: &str = "[Vixen] The user asks for this again, because your last answer to it wasn't what they wanted. Start afresh rather than repeating that answer.";
/// Why a redo stops when something was said, or a turn began, since the reply.
pub(super) const MOVED_ON: &str = "The task went on since this reply, so it wasn't redone.";
/// How messages start that Vixen wrote rather than the user: they aren't asked again.
const FROM_VIXEN: &[&str] = &["[Vixen] ", super::check::PREFIX, super::pull_request::PREFIX];

/// What the user asked in the turn a reply ended.
#[derive(Debug, PartialEq)]
pub(super) struct Asked {
    /// The transcript entry of the message that started the turn.
    pub first: usize,
    /// That message, with the ones sent while the agent worked on it.
    pub text: String,
    pub images: Vec<PathBuf>,
    pub files: Vec<AttachedFile>,
}

/// Whether nothing was said since the reply at `reply`: no message, and no other reply.
pub(super) fn is_last_reply(entries: &[Entry], reply: usize) -> bool {
    matches!(entries.get(reply), Some(Entry::Assistant { text, .. }) if !text.trim().is_empty())
        && !entries[reply + 1..].iter().any(|entry| match entry {
            Entry::User { .. } => true,
            Entry::Assistant { text, .. } => !text.trim().is_empty(),
            _ => false,
        })
}

/// What the reply at `reply` answered: the user's messages back to the one its turn started
/// with. None when Vixen asked it.
pub(super) fn asked(agent: &Agent, entries: &[Entry], reply: usize) -> Option<Asked> {
    let mut messages: Vec<(usize, &String, &Vec<PathBuf>, &Vec<AttachedFile>)> = Vec::new();
    for (index, entry) in entries.iter().enumerate().take(reply).rev() {
        match entry {
            Entry::User { text, images, files, .. } => {
                messages.push((index, text, images, files));
                if agent.checkpoints.iter().any(|checkpoint| checkpoint.entry == index) {
                    break;
                }
            }
            Entry::TurnEnded { .. } if !messages.is_empty() => break,
            _ => {}
        }
    }
    messages.reverse();
    if messages.iter().any(|(_, text, ..)| FROM_VIXEN.iter().any(|prefix| text.starts_with(prefix))) {
        return None;
    }
    Some(Asked {
        first: messages.first()?.0,
        text: messages.iter().map(|(_, text, ..)| text.as_str()).collect::<Vec<_>>().join("\n\n"),
        images: messages.iter().flat_map(|(_, _, images, _)| images.iter().cloned()).collect(),
        files: messages.iter().flat_map(|(.., files)| files.iter().cloned()).collect(),
    })
}

impl AgentManager {
    /// Have the agent answer again what its last reply, at `reply`, answered.
    pub fn redo_reply(self: &Arc<Self>, id: &str, reply: usize) -> Result<(), String> {
        let (agent, is_last, asked) = self.with_agent(id, |saved| {
            let entries = &saved.transcript.entries;
            (saved.agent.clone(), is_last_reply(entries, reply), asked(&saved.agent, entries, reply))
        })?;
        if agent.archived.is_some() {
            return Err(super::ARCHIVED.into());
        }
        if agent.role == Role::Reviewer {
            return Err("A review can't be redone. Start a new review instead.".into());
        }
        if !matches!(agent.status, AgentStatus::Idle | AgentStatus::Failed) {
            return Err("The agent is still working. Stop it, or wait for its turn to end, then redo the reply.".into());
        }
        if !is_last {
            return Err(MOVED_ON.into());
        }
        let asked = asked.ok_or("This reply answers Vixen, not you, so it can't be redone.")?;
        // `send_message` refuses this too, but only once the files went back.
        if let Some(budget) = self.allowance(id).filter(|(budget, spent)| spent >= budget).map(|(budget, _)| budget) {
            return Err(format!("This agent has spent its ${budget:.2} limit. Allow it more to keep going."));
        }
        self.within_total()?;
        // An agent that is only looking changed nothing. Any other needs its snapshot: asked
        // again on top of its first try, it would do the work twice.
        if !agent.looking {
            self.restore_checkpoint(id, asked.first)?;
        }
        self.update(id, |saved| {
            let note = saved.agent.note.take();
            saved.agent.note = Some(note.map_or_else(|| AGAIN.to_string(), |note| format!("{note}\n\n{AGAIN}")));
        })?;
        let along = Along { kept_images: &asked.images, kept_files: &asked.files, ..Along::default() };
        let sent = self.send_message(id, &asked.text, along, Sender::Redo { reply });
        if sent.is_err() {
            // Not asked again after all: only that the files went back is still true.
            let _ = self.update(id, |saved| {
                saved.agent.note = saved.agent.note.take().map(|note| note.replace(AGAIN, "").trim().to_string()).filter(|note| !note.is_empty());
            });
        }
        sent
    }
}

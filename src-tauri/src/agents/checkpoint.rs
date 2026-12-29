//! Checkpoints: before each turn Vixen saves a snapshot of the agent's files, so the user
//! can put them back as they were before any of their messages.

use serde::{Deserialize, Serialize};

use super::{AgentManager, AgentStatus, Entry, git};

/// A snapshot of an agent's files, taken just before the turn its user message started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct Checkpoint {
    /// The transcript entry of that user message.
    pub entry: usize,
    /// The snapshot's commit.
    pub commit: String,
    /// Claude Code's id for the conversation's last message before that user message: a fork
    /// from it resumes the conversation up to there. None when Vixen doesn't know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    pub after: Option<String>,
}

impl AgentManager {
    /// A snapshot of the agent's files as they are now; None when git can't take one, as
    /// a turn shouldn't wait on it.
    pub(super) fn snapshot(&self, id: &str) -> Option<String> {
        // An agent that is only looking has no files of its own yet.
        let worktree = self.with_agent(id, |saved| (!saved.agent.looking).then(|| saved.agent.worktree.clone())).ok()??;
        git::checkpoint(&worktree, id).ok()
    }

    /// Remember `commit` as the snapshot from before the user message at `entry`, and `after`
    /// as Claude Code's last message before it.
    pub(super) fn keep_checkpoint(&self, id: &str, entry: usize, commit: Option<String>, after: Option<String>) {
        if let Some(commit) = commit {
            let _ = self.update(id, |saved| saved.agent.checkpoints.push(Checkpoint { entry, commit, after }));
        }
    }

    /// Put the agent's files and branch back to how they were before the user message at
    /// `entry`, and tell the agent so with the next message.
    pub fn restore_checkpoint(&self, id: &str, entry: usize) -> Result<(), String> {
        // Not while the files are merged, committed or rebased: that would mix the two.
        let _restoring = self.start_git_work_now(id, super::RESTORING)?;
        let (status, worktree, commit, message, (branch, base_commit, base_branch, existing_branch), known) = self.with_agent(id, |saved| {
            let commit = saved.agent.checkpoints.iter().find(|checkpoint| checkpoint.entry == entry).map(|checkpoint| checkpoint.commit.clone());
            let message = match saved.transcript.entries.get(entry) {
                Some(Entry::User { text, .. }) => excerpt(text),
                _ => String::new(),
            };
            (
                saved.agent.status,
                saved.agent.worktree.clone(),
                commit,
                message,
                (saved.agent.branch.clone(), saved.agent.base_commit.clone(), saved.agent.base_branch.clone(), saved.agent.existing_branch),
                saved.agent.restack.replaces.clone(),
            )
        })?;
        if self.is_archived(id) {
            return Err(super::ARCHIVED.into());
        }
        let commit = commit.ok_or("Vixen has no snapshot of the files from before that message.")?;
        if matches!(status, AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Preparing) {
            return Err("The agent is still working. Stop it, or wait for its turn to end, then restore the files.".into());
        }
        // Restoring moves the branch the worktree is on: only ever the task's own.
        git::check_worktree(&worktree, &branch)?;
        // How things are now, in case the user wants them back: git keeps it under the agent's
        // checkpoints. Without it, restoring would throw the work away for good.
        git::checkpoint(&worktree, id).map_err(|error| format!("{error} So nothing was restored, and the files are as they were."))?;
        let pushed = git::pushed_work(&worktree, &branch, known.as_deref());
        git::restore(&worktree, &commit)?;
        // Pushed commits it no longer has: the next push replaces them, unless others may have them.
        let replaced = git::left_behind(&worktree, pushed).filter(|_| !existing_branch);
        // Restored to before an update from the base branch, the branch no longer has the commit
        // its changes counted from: they count from where it meets the base branch again, or the
        // diff would show the base branch's newer commits undone.
        let rebased_from = git::run(&worktree, &["merge-base", "--is-ancestor", &base_commit, "HEAD"])
            .is_err()
            .then(|| git::run(&worktree, &["merge-base", "HEAD", &base_branch]).ok())
            .flatten()
            .map(|commit| commit.trim().to_string())
            .filter(|commit| !commit.is_empty());

        let index = self.update(id, |saved| {
            saved.agent.restack.replaced(replaced);
            if let Some(commit) = rebased_from {
                saved.agent.base_commit = commit;
            }
            saved.agent.note = Some(format!(
                "[Vixen] The user put the worktree's files and branch back to how they were before their message “{message}”. Everything changed since then is undone, commits too: look at the files again before relying on what you saw earlier."
            ));
            saved.transcript.push(Entry::Notice { text: format!("Restored the files to how they were before “{message}”."), is_error: false })
        })?;
        self.emit_entry(id, index);
        self.emit_agent(id);
        self.refresh_standing(id);
        Ok(())
    }

    /// The text to send the agent for a user message: with Vixen's note first, if one waits.
    pub(super) fn with_note(&self, id: &str, text: String) -> String {
        match self.update(id, |saved| saved.agent.note.take()) {
            Ok(Some(note)) => format!("{note}\n\n{text}"),
            _ => text,
        }
    }
}

/// The start of a message, to name it by.
pub(super) fn excerpt(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() > 60 { format!("{}…", line.chars().take(60).collect::<String>().trim_end()) } else { line.to_string() }
}

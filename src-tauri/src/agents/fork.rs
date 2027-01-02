//! Forks: a new task that starts from another task's files and conversation, as they are now
//! or as they were before one of the user's messages, so the user can try another direction
//! without losing the first. The task it came from is left as it is.
//!
//! Each runtime carries its conversation over in its own way (`carry_over`): Claude Code copies
//! its session, cut at a message; Codex forks its thread, cut after a turn; the engine copies
//! its saved history. Gemini can't fork its sessions yet, so it gets the summary. A runtime that can't,
//! or a conversation Vixen can't cut where asked, gets a summary of it instead: the fork's
//! first message starts with it.

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::attachments::with_files;
use super::checkpoint::excerpt;
use super::{Agent, AgentManager, AgentStatus, AgentView, AttachedFile, Entry, Role, Runtime, Saved, Transcript, git, new_id};
use crate::clock::Stamp;
use crate::engine::{self, Item};

/// How much of each message a summary of the conversation quotes.
const HANDOFF_MESSAGE_CHARS: usize = 1_500;
/// How long a summary of the conversation gets: the latest messages are kept when it's longer.
const HANDOFF_CHARS: usize = 12_000;
/// The tools that change files, whose paths a summary of the conversation lists.
const FILE_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];
/// The longest folder name Claude Code keeps conversations under as plainly as Vixen names it.
const SESSION_FOLDER_CHARS: usize = 200;

/// Where a fork came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct ForkedFrom {
    /// The task it was forked from.
    pub agent_id: String,
    /// That task's title then, to name it by once it's gone.
    pub title: String,
    /// The user message of that task it was forked before; None for the task as it was then.
    pub entry: Option<usize>,
}

/// A fork's CLI conversation, waiting to be copied the first time the CLI starts: Claude Code's
/// session, or Codex's thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionFork {
    /// Claude Code's id for the message the copy ends with, or Codex's for the turn; None
    /// copies all of it.
    pub after: Option<String>,
}

/// Where a fork's worktree starts.
pub(super) struct Start {
    /// The snapshot of the source's files: the fork's branch starts on the commit it was taken
    /// on, with its files changed as they were, uncommitted.
    pub snapshot: String,
    /// What the source's changes are measured from, so the fork's are too.
    pub base_commit: String,
}

/// How a fork's conversation carries on from its source's.
#[derive(Debug, PartialEq)]
enum CarryOver {
    /// Nothing was said before the fork: it starts a conversation of its own.
    Fresh,
    /// The CLI (Claude Code, Codex) resumes the conversation as a new one, cut after the
    /// message or turn `after`.
    Session { session: String, after: Option<String> },
    /// The engine's saved history, up to the fork.
    Engine(Vec<Item>),
    /// A summary of the conversation, for the fork's first message.
    Handoff(String),
}

/// The commit a fork's changes count from: its source's, unless the source's branch was put on
/// top of a newer one since `snapshot`. Then it's where the snapshot meets the base branch, or
/// the fork's diff would show the base branch's newer commits undone.
fn base_of(repo: &Path, source: &Agent, snapshot: &str) -> String {
    let own = &source.base_commit;
    if git::is_ancestor(repo, own, snapshot) {
        return own.clone();
    }
    git::run(repo, &["merge-base", snapshot, &source.base_branch]).map(|commit| commit.trim().to_string()).ok().filter(|commit| !commit.is_empty()).unwrap_or_else(|| own.clone())
}

impl AgentManager {
    /// Start a new task from task `id`: from its files and conversation as they are now, or,
    /// with `entry`, as they were before that user message. It is set up in the background and
    /// then waits for the user's next message.
    pub fn fork(self: &Arc<Self>, id: &str, entry: Option<usize>) -> Result<AgentView, String> {
        let (source, entries, carried, source_total, own_words) =
            self.with_agent(id, |saved| (saved.agent.clone(), saved.transcript.entries.clone(), saved.savings.carried(), saved.claude_total(), saved.own_words.clone()))?;
        let title = &source.title;
        match source.status {
            AgentStatus::Queued => return Err(format!("“{title}” hasn't started yet, so there's nothing to fork. Start it, or run it again instead.")),
            AgentStatus::Preparing => return Err(format!("“{title}” is still being set up. Fork it once it's ready.")),
            _ if source.role == Role::Reviewer => return Err("A review changes nothing, so there's nothing to fork. Fork the task it reviews instead.".into()),
            // Its worktree is gone; the snapshots before its messages are still there.
            _ if source.archived.is_some() && entry.is_none() => {
                return Err(format!("“{title}” is archived, so it has no files to fork as they are now. Restore it first, or use Fork From Here on one of its messages."));
            }
            _ => {}
        }
        let project = self.project(&source.project_id)?;
        let (snapshot, cut) = if let Some(entry) = entry {
            let checkpoint = source.checkpoints.iter().find(|checkpoint| checkpoint.entry == entry);
            let checkpoint = checkpoint.ok_or("Vixen has no snapshot of the files from before that message, so the task can't be forked from there.")?;
            (Some(checkpoint.commit.clone()), entry)
        } else {
            if matches!(source.status, AgentStatus::Working | AgentStatus::NeedsYou) {
                return Err(format!("“{title}” is still working. Wait for its turn to end, or stop it, then fork it. Fork From Here on one of your messages works while it runs."));
            }
            // A task that only looked has changed nothing: the fork starts where it would have.
            let snapshot = if source.looking || source.base_commit.is_empty() { None } else { Some(git::checkpoint(&source.worktree, id)?) };
            (snapshot, entries.len())
        };
        let carry = self.carry_over(&source, &entries, cut);
        // Without the conversation, nothing the source read is in the fork's context.
        let savings = if carry == CarryOver::Fresh { super::savings::Savings::default() } else { carried };

        // Claude Code may restore what the source spent into the fork's totals; that isn't the fork's.
        let claude_total = Some(if matches!(carry, CarryOver::Session { .. }) { source_total } else { super::claude_costs::SessionTotal::default() });

        let fork_title = format!("{title} (fork)");
        let (branch, worktree) = self.free_branch(&project, &git::slugify(&fork_title), None)?;
        let fork_id = new_id();
        let now = Stamp::now();
        let start = snapshot.map(|snapshot| Start { base_commit: base_of(&project.path, &source, &snapshot), snapshot });
        let (session_id, session_fork, last_message, note, history) = match carry {
            CarryOver::Fresh => (None, None, None, None, None),
            CarryOver::Session { session, after } => {
                let last = after.clone().or_else(|| source.last_message.clone());
                (Some(session), Some(SessionFork { after }), last, None, None)
            }
            CarryOver::Engine(items) => (None, None, None, None, Some(items)),
            CarryOver::Handoff(summary) => (None, None, None, Some(summary), None),
        };

        let mut transcript = Transcript::default();
        for entry in &entries[..cut] {
            transcript.push(self.adopt_attachments(entry.clone(), &source.id, &fork_id));
        }
        transcript.expire_permissions();
        let told = if note.is_some() { " The agent gets a summary of that conversation with your next message." } else { "" };
        // The conversation it goes on with names the source's folder, which it may not read.
        let note = note.or_else(|| {
            let attached = transcript.entries.iter().any(|entry| matches!(entry, Entry::User { files, .. } if !files.is_empty()));
            attached.then(|| {
                format!(
                    "[Vixen] The files attached earlier in this conversation are now in {}, under the same names. Read them there, not at their earlier paths.",
                    self.attachments_dir(&fork_id).display()
                )
            })
        });
        let since = match entry.and_then(|entry| entries.get(entry)) {
            Some(Entry::User { text, .. }) => format!(" before your message “{}”", excerpt(text)),
            _ => String::new(),
        };
        transcript.push(Entry::Notice { text: format!("Forked from “{title}”{since}. The original task stays as it was.{told}"), is_error: false });

        // Every field is spelled out, so a field added to `Agent` later can't slip into forks
        // from their source unnoticed.
        let agent = Agent {
            id: fork_id.clone(),
            side_of: None,
            // The user forked it, so it isn't for the agent that started the source to follow up on.
            started_by: None,
            // A task of its own: a fork of a worker is out of its lead's team, so discarding or
            // archiving the lead, or the lead's own tools, can't take the fork with it.
            parent_id: None,
            forked_from: Some(ForkedFrom { agent_id: source.id.clone(), title: title.clone(), entry }),
            session_fork,
            last_message,
            role: fork_role(source.role),
            reports: false,
            unreported: false,
            after: None,
            project_id: source.project_id.clone(),
            title: fork_title,
            // Its title is made from the source's: when the user picked that one, it stays.
            named_by_user: source.named_by_user,
            // The source was pinned, not this one.
            pinned: false,
            on_hold: None,
            branch,
            worktree,
            base_branch: source.base_branch.clone(),
            start_from: source.start_from.clone(),
            existing_branch: false,
            base_commit: String::new(),
            session_id,
            status: AgentStatus::Preparing,
            error: None,
            cost_usd: 0.0,
            tokens: super::Tokens::default(),
            // Its first reply says: it may have only part of the source's conversation.
            context: None,
            code_map_saved: super::spending::CodeMapSaved::default(),
            unseen: false,
            // A fork of an archived task is a task of its own, out in the list.
            archived: None,
            restoring: None,
            choice: source.choice.clone(),
            model: source.model.clone(),
            session_runtime: source.session_runtime,
            effort: source.effort.clone(),
            permission_mode: source.permission_mode.clone(),
            pull_request: None,
            env: super::AgentEnv::default(),
            changed_files: Vec::new(),
            behind: 0,
            base_files: Vec::new(),
            snapshot: String::new(),
            base_conflicts: None,
            newest_base: String::new(),
            conflicts: std::collections::BTreeMap::new(),
            told_conflicts: std::collections::BTreeMap::new(),
            checkpoints: source.checkpoints.iter().filter(|checkpoint| checkpoint.entry < cut).cloned().collect(),
            // The source's ratings: counted there, and not again here.
            ratings: Vec::new(),
            writers: source.writers.iter().filter(|writer| writer.from < cut).cloned().collect(),
            // The source's offer, answered there.
            instruction_offer: None,
            // One from the files as they are has the user's own edits in them, which its agent hasn't heard of.
            note: if entry.is_none() { super::edit_file::with_edits_of(note, source.note.as_deref()) } else { note },
            interrupted: false,
            continuing: None,
            limit_wait: None,
            // Its conversation is in the source's account.
            claude_account: source.claude_account.clone(),
            account_move: None,
            looking: false,
            budget_usd: self.options_for(&source.project_id).budget_usd,
            pull_request_watch: super::pull_request::Watch::default(),
            merged: false,
            // The issue is the source's to close.
            closes: None,
            reads_issue: super::tickets::Reading::default(),
            issue: None,
            check: super::check::CheckState::default(),
            merge_when_ready: super::auto_merge::MergeWhenReady::default(),
            // Built on the same task: it moves with the source when that task leaves.
            stacked_on: source.stacked_on.clone(),
            // It starts from the source's commits, so a discarded task's still come off. What was
            // merged into the source's branch on GitHub is the source's to take in.
            restack: super::stack::Owed { drop: source.restack.drop.clone(), ..super::stack::Owed::default() },
            created_at: now,
            updated_at: now,
        };
        // Its snapshots are its own too, kept from git's clean-up when the source's go.
        for checkpoint in &agent.checkpoints {
            let _ = git::run(&project.path, &["update-ref", &format!("refs/vixen/checkpoints/{fork_id}/{}", checkpoint.commit), &checkpoint.commit]);
        }
        if let Some(items) = history {
            let items: Vec<Item> = items.into_iter().map(|item| self.adopt_item_attachments(item, &source.id, &fork_id)).collect();
            let json = serde_json::to_string(&items).map_err(|e| format!("Vixen couldn't copy the conversation: {e}"))?;
            super::write_atomically_or_log(&self.history_file(&fork_id), &json);
        }

        let saved = Saved {
            agent,
            transcript,
            savings,
            claude_total,
            background: None,
            held_back: super::total_limit::HeldBack::default(),
            viewed: std::collections::BTreeMap::new(),
            subagents: Vec::new(),
            own_words: own_words.into_iter().filter(|(entry, _)| *entry < cut).collect(),
            follow_ups: 0,
        };
        self.persist(&saved);
        let created = self.view(&saved, super::RunState::default());
        self.agents.lock().unwrap().insert(fork_id.clone(), saved);
        self.host.emit("agent-changed", json!(created));

        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = manager.prepare_from(&fork_id, &project, start).await {
                manager.fail(&fork_id, error);
                return;
            }
            manager.copy_claude_session(&fork_id);
            if manager.update(&fork_id, |saved| saved.agent.status = AgentStatus::Idle).is_ok() {
                manager.emit_agent(&fork_id);
                manager.refresh_standing(&fork_id);
                manager.settle_soon(&fork_id);
                manager.start_queued();
            }
        });
        Ok(created)
    }

    /// How the conversation of `source` carries over to a fork made before the entry `cut`
    /// (its whole conversation when that's past the end).
    fn carry_over(&self, source: &Agent, entries: &[Entry], cut: usize) -> CarryOver {
        let before = &entries[..cut.min(entries.len())];
        if !before.iter().any(|entry| matches!(entry, Entry::User { .. })) {
            return CarryOver::Fresh;
        }
        let summary = || CarryOver::Handoff(handoff(&source.title, before));
        match self.runtime(source) {
            Some(Runtime::ClaudeCode | Runtime::Codex) => {
                let Some(session) = source.session_id.clone() else { return summary() };
                // A fork Claude Code hasn't started yet is still its source's conversation, cut.
                let pending = source.session_fork.as_ref().and_then(|fork| fork.after.clone());
                match entries.get(cut) {
                    None => CarryOver::Session { session, after: pending },
                    Some(_) => match source.checkpoints.iter().find(|checkpoint| checkpoint.entry == cut).and_then(|checkpoint| checkpoint.after.clone()) {
                        Some(after) => CarryOver::Session { session, after: Some(after) },
                        None => summary(),
                    },
                }
            }
            Some(Runtime::Engine) => {
                let items: Vec<Item> = std::fs::read_to_string(self.history_file(&source.id)).ok().and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default();
                let next = match entries.get(cut) {
                    Some(Entry::User { text, files, .. }) => Some(with_files(text.trim(), files)),
                    _ => None,
                };
                engine_history(items, before, next.as_deref()).map_or_else(summary, CarryOver::Engine)
            }
            // A conversation that never got a reply, and any runtime that can't copy its own.
            _ => summary(),
        }
    }

    /// A copied entry's images and files, copied too, so they stay when the source is discarded.
    fn adopt_attachments(&self, entry: Entry, from: &str, to: &str) -> Entry {
        match entry {
            Entry::User { text, images, files, typed_by_user } => Entry::User {
                text,
                images: images.iter().map(|path| self.adopt_attachment(path, from, to)).collect(),
                files: files.into_iter().map(|file| AttachedFile { path: self.adopt_attachment(&file.path, from, to), ..file }).collect(),
                typed_by_user,
            },
            Entry::Tool { id, name, summary, input, output, is_error, image, compared } => {
                Entry::Tool { id, name, summary, input, output, is_error, image: image.map(|path| self.adopt_attachment(&path, from, to)), compared }
            }
            other => other,
        }
    }

    /// A copied item of the engine's history, which names the fork's own images and files.
    fn adopt_item_attachments(&self, item: Item, from: &str, to: &str) -> Item {
        match item {
            Item::Image { attachment } => Item::Image { attachment: engine::Attachment { path: self.adopt_attachment(&attachment.path, from, to), ..attachment } },
            Item::User { text } => {
                let folder = |id: &str| format!("{}/", self.attachments_dir(id).display());
                Item::User { text: text.replace(&folder(from), &folder(to)) }
            }
            other => other,
        }
    }

    /// Put the source's Claude Code conversation where Claude Code looks for it from the fork's
    /// worktree: it keeps conversations by folder. Without it, the fork gets a summary instead.
    fn copy_claude_session(&self, id: &str) {
        let Ok((Some(session), true, worktree, account)) = self.with_agent(id, |saved| {
            let in_claude_code = saved.agent.session_runtime.unwrap_or(Runtime::ClaudeCode) == Runtime::ClaudeCode;
            (saved.agent.session_id.clone(), in_claude_code && saved.agent.session_fork.is_some(), saved.agent.worktree.clone(), saved.agent.claude_account.clone())
        }) else {
            return;
        };
        let copied = self.launch_on(account.as_deref()).and_then(|launch| copy_session(&launch.env, &session, &worktree));
        if let Err(problem) = copied {
            let notice = self.update(id, |saved| {
                saved.agent.session_id = None;
                saved.agent.session_fork = None;
                saved.agent.last_message = None;
                saved.agent.note = Some(handoff(saved.agent.forked_from.as_ref().map_or(&saved.agent.title, |from| &from.title), &saved.transcript.entries));
                saved.transcript.push(Entry::Notice { text: format!("{problem} The agent gets a summary of the conversation with your next message instead."), is_error: false })
            });
            if let Ok(index) = notice {
                self.emit_entry(id, index);
            }
        }
    }
}

/// Copy Claude Code's conversation `session` to the folder Claude Code keeps the conversations
/// it has in `worktree` in.
fn copy_session(env: &[(String, String)], session: &str, worktree: &Path) -> Result<(), String> {
    let lost = "Vixen couldn't find the Claude Code conversation to copy.";
    let projects = claude_projects(env).ok_or(lost)?;
    let worktree = std::fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
    let target = session_folder(&projects, &worktree).ok_or("The worktree's path is too long for Vixen to copy the Claude Code conversation into.")?;
    let file = format!("{session}.jsonl");
    if target.join(&file).is_file() {
        return Ok(());
    }
    let found = std::fs::read_dir(&projects).into_iter().flatten().flatten().map(|folder| folder.path().join(&file)).find(|path| path.is_file()).ok_or(lost)?;
    std::fs::create_dir_all(&target).and_then(|()| std::fs::copy(&found, target.join(&file))).map_err(|e| format!("Vixen couldn't copy the Claude Code conversation: {e}."))?;
    Ok(())
}

/// Where Claude Code keeps its conversations, one folder per working folder.
fn claude_projects(env: &[(String, String)]) -> Option<PathBuf> {
    Some(super::accounts::config_folder(env)?.join("projects"))
}

/// The folder Claude Code keeps the conversations it has in `folder` in: the folder's path with
/// every character but letters and digits made a dash. None for a path too long to name so.
pub(super) fn session_folder(projects: &Path, folder: &Path) -> Option<PathBuf> {
    let name: String = folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    (name.chars().count() <= SESSION_FOLDER_CHARS).then(|| projects.join(name))
}

/// The engine's history up to the user message `next`, which follows the transcript's entries
/// `before`; all of it without one. None when Vixen can't tell where that message is, as once
/// the conversation was summarized to fit the model.
fn engine_history(items: Vec<Item>, before: &[Entry], next: Option<&str>) -> Option<Vec<Item>> {
    let Some(next) = next else { return Some(items) };
    let asked = before.iter().filter(|entry| matches!(entry, Entry::User { .. })).count();
    let at = items.iter().enumerate().filter(|(_, item)| matches!(item, Item::User { .. })).nth(asked).map(|(at, _)| at)?;
    // What the model got may start with a note from Vixen; the user's words end it.
    let Item::User { text } = &items[at] else { return None };
    if !text.trim_end().ends_with(next.trim()) {
        return None;
    }
    // The message's images come just before it.
    let start = items[..at].iter().rposition(|item| !matches!(item, Item::Image { .. })).map_or(0, |last| last + 1);
    let mut items = items;
    items.truncate(start);
    Some(items)
}

/// A summary of a conversation for an agent that can't have the conversation itself: what the
/// user asked, what the agent answered and which files it changed, latest last.
fn handoff(title: &str, entries: &[Entry]) -> String {
    let quote = |text: &str| {
        let text = text.trim();
        if text.chars().count() > HANDOFF_MESSAGE_CHARS { format!("{}…", text.chars().take(HANDOFF_MESSAGE_CHARS).collect::<String>()) } else { text.to_string() }
    };
    let mut lines: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    let flush = |lines: &mut Vec<String>, files: &mut Vec<String>| {
        if !files.is_empty() {
            lines.push(format!("(You changed {}.)", files.join(", ")));
            files.clear();
        }
    };
    for entry in entries {
        match entry {
            Entry::User { text, files: attached, .. } => {
                flush(&mut lines, &mut files);
                lines.push(format!("The user: {}", with_files(&quote(text), attached)));
            }
            Entry::Assistant { text, .. } if !text.trim().is_empty() => lines.push(format!("You: {}", quote(text))),
            Entry::Tool { name, summary, is_error: false, .. } if FILE_TOOLS.contains(&name.as_str()) && !files.contains(summary) => files.push(summary.clone()),
            _ => {}
        }
    }
    flush(&mut lines, &mut files);
    // The latest part, when it's long.
    let mut kept = Vec::new();
    let mut length = 0;
    for line in lines.iter().rev() {
        length += line.chars().count();
        if length > HANDOFF_CHARS && !kept.is_empty() {
            kept.push("(Earlier messages left out.)".to_string());
            break;
        }
        kept.push(line.clone());
    }
    kept.reverse();
    format!(
        "[Vixen] This task is a fork of the task “{title}”. You can't see that conversation, so here it is in short:\n\n{}\n\nYour worktree's files are as they were at that point. Carry on from there with the user's message below.",
        kept.join("\n\n")
    )
}

/// The role of a fork of a task with role `source`. A lead's fork leads too: its conversation
/// is a lead's, and it would otherwise be left talking of a team it can no longer start. Its
/// source's workers stay with the source; the fork starts workers of its own. Every other
/// fork works alone.
fn fork_role(source: Role) -> Role {
    match source {
        Role::Lead => Role::Lead,
        Role::Solo | Role::Worker | Role::Reviewer => Role::Solo,
    }
}

/// Create `worktree` on a new `branch` with the files of `snapshot`, uncommitted, on the commit
/// it was taken on.
pub(super) fn create_worktree(repo: &Path, worktree: &Path, branch: &str, snapshot: &str) -> Result<(), String> {
    git::create_worktree(repo, worktree, branch, &format!("{snapshot}^"))?;
    git::restore(worktree, snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> Entry {
        Entry::User { text: text.into(), images: Vec::new(), files: Vec::new(), typed_by_user: None }
    }

    fn reply(text: &str) -> Entry {
        Entry::Assistant { text: text.into(), live: false }
    }

    fn edit(path: &str) -> Entry {
        Entry::Tool { id: "t".into(), name: "Edit".into(), summary: path.into(), input: json!({}), output: Some("ok".into()), is_error: false, image: None, compared: None }
    }

    #[test]
    fn a_summary_of_the_conversation_names_what_was_asked_answered_and_changed() {
        let summary = handoff("Fix the login", &[user("Fix the login loop"), edit("app/login.rs"), edit("app/login.rs"), reply("Fixed it."), user("Add a test")]);
        assert!(summary.starts_with("[Vixen] This task is a fork of the task “Fix the login”"), "{summary}");
        let asked = summary.find("The user: Fix the login loop").unwrap();
        let changed = summary.find("(You changed app/login.rs.)").unwrap();
        let answered = summary.find("You: Fixed it.").unwrap();
        assert!(asked < answered && answered < changed && changed < summary.find("The user: Add a test").unwrap(), "{summary}");
        assert_eq!(summary.matches("app/login.rs").count(), 1, "each file once");
    }

    #[test]
    fn a_long_conversation_is_summarized_by_its_latest_part() {
        let entries: Vec<Entry> = (0..40).flat_map(|n| [user(&format!("message {n} {}", "x".repeat(1000))), reply("ok")]).collect();
        let summary = handoff("Long", &entries);
        assert!(summary.contains("(Earlier messages left out.)") && summary.contains("message 39") && !summary.contains("message 1 "), "{}", summary.len());
        assert!(summary.chars().count() < HANDOFF_CHARS + 2 * HANDOFF_MESSAGE_CHARS);
    }

    #[test]
    fn the_engines_history_is_cut_just_before_the_message_with_its_images() {
        let image = Item::Image { attachment: engine::Attachment { media_type: "image/png".into(), path: "/a.png".into() } };
        let items = vec![Item::User { text: "First".into() }, image.clone(), Item::User { text: "[Vixen] A note.\n\nSecond".into() }];
        let before = [user("First"), reply("ok")];
        assert_eq!(engine_history(items.clone(), &before, Some("Second")), Some(vec![Item::User { text: "First".into() }]));
        assert_eq!(engine_history(items.clone(), &before, None), Some(items.clone()), "a fork from now takes it all");
        assert_eq!(engine_history(items.clone(), &before, Some("Something else")), None, "a message it can't find");
        let summarized = vec![Item::User { text: "Summary of the session".into() }];
        assert_eq!(engine_history(summarized, &before, Some("Second")), None, "a conversation summarized since");
    }

    #[test]
    fn claude_code_keeps_a_folders_conversations_under_its_path_in_dashes() {
        let projects = Path::new("/home/.claude/projects");
        assert_eq!(session_folder(projects, Path::new("/Users/me/.vixen/worktrees/shop/fix-it")), Some(projects.join("-Users-me--vixen-worktrees-shop-fix-it")));
        assert_eq!(session_folder(projects, &Path::new("/x").join("y".repeat(300))), None);
        let env = [("HOME".to_string(), "/Users/me".to_string())];
        assert_eq!(claude_projects(&env), Some(PathBuf::from("/Users/me/.claude/projects")));
        let env = [("CLAUDE_CONFIG_DIR".to_string(), "/config".to_string())];
        assert_eq!(claude_projects(&env), Some(PathBuf::from("/config/projects")));
    }

    #[test]
    fn where_a_fork_came_from_is_saved_and_read_back() {
        let from = ForkedFrom { agent_id: "a1".into(), title: "Fix it".into(), entry: Some(3) };
        assert_eq!(serde_json::from_value::<ForkedFrom>(serde_json::to_value(&from).unwrap()).unwrap(), from);
    }
}

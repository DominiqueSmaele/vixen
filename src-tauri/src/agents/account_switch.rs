//! Going on with a task the Claude limit stopped on another of the user's Claude accounts
//! (`accounts.rs`). Its conversation is copied to that account's folder, and Claude Code resumes
//! the copy there as a new session, so neither the original nor the copy changes.
//!
//! What always holds:
//! - Only the user moves a task, and only that task moves. Vixen never picks an account.
//! - A task runs on one account at a time: Claude Code has stopped on the old one before anything
//!   is copied, and starts on the new one after. Its whole turn stays there, with its subagents.
//! - Moving claims the wait for the reset under the `agents` lock, and the message that has the
//!   task go on ends it in the same step as the account changes. So a reset, a second move or a
//!   message that comes meanwhile can't have the task go on twice.
//! - Until Claude answers on the new account, the move can fail: then the task is back on the old
//!   account with its conversation, its wait and nothing running. So it is when Vixen closes.
//! - Copying never moves or overwrites: a file that's there already has to be the same, or an
//!   earlier part of the same conversation, which only gets the rest added.
//! - An account that's being removed gets no task (`AgentManager::remove_claude_account`).

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::accounts::config_folder;
use super::fork::{SessionFork, session_folder};
use super::limits::{self, LimitWait};
use super::stream::Event;
use super::{Agent, AgentManager, AgentStatus, Alert, Entry, Saved, Sender, new_id};

/// What a message, or anything else for the task, hears while it moves.
pub(super) const MOVING: &str = "Vixen is moving this task to another Claude account. Try again in a moment.";
/// How long Claude Code gets to stop on the old account before it's killed, and after that.
const STOP_LIMIT: Duration = Duration::from_secs(5);
const STOP_POLL: Duration = Duration::from_millis(20);

/// A task on its way to another account, with what brings it back when that fails.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMove {
    /// The account it was on; None is the default one.
    from: Option<String>,
    to: Option<String>,
    wait: LimitWait,
    session_id: Option<String>,
    last_message: Option<String>,
    /// It was told to go on there, and Claude hasn't answered yet.
    started: bool,
    /// What it was told along with that, such as that its files went back: its conversation on the
    /// old account doesn't know, so it hears it there when the move fails.
    #[serde(default)]
    pub(super) told: Option<String>,
}

/// Whether the agent runs on extra account `id`, moves there, or may still come back to it.
pub(super) fn uses(agent: &Agent, id: &str) -> bool {
    let on = |account: &Option<String>| account.as_deref() == Some(id);
    on(&agent.claude_account) || agent.account_move.as_ref().is_some_and(|moving| on(&moving.from) || on(&moving.to))
}

/// Put a task whose move didn't go through back as it was: on its old account, waiting for the
/// reset. True when it had been told to go on already.
pub(super) fn put_back(agent: &mut Agent) -> bool {
    let Some(moving) = agent.account_move.take() else { return false };
    if !moving.started {
        if let Some(wait) = agent.limit_wait.as_mut() {
            wait.going_on = false;
        }
        return false;
    }
    agent.claude_account = moving.from;
    agent.session_id = moving.session_id;
    agent.session_fork = None;
    agent.last_message = moving.last_message;
    let notes: Vec<String> = moving.told.into_iter().chain(agent.note.take()).collect();
    agent.note = (!notes.is_empty()).then(|| notes.join("\n\n"));
    agent.limit_wait = Some(LimitWait { going_on: false, ..moving.wait });
    agent.status = AgentStatus::Idle;
    agent.error = None;
    agent.interrupted = false;
    agent.unreported = false;
    true
}

/// End the wait and change the account, for the message that has the task go on: one step, under
/// the `agents` lock. False when the wait ended meanwhile.
pub(super) fn take_off(agent: &mut Agent) -> bool {
    if agent.limit_wait.is_none() {
        return false;
    }
    let Some(moving) = agent.account_move.as_mut().filter(|moving| !moving.started) else { return false };
    moving.started = true;
    agent.claude_account.clone_from(&moving.to);
    // The copy is resumed as a session of its own, so it stays as it was copied.
    agent.session_fork = Some(SessionFork { after: None });
    true
}

impl AgentManager {
    /// Go on with task `id`, which the Claude limit stopped, on the account `to`; None is the
    /// default one. Refused, and nothing changed, when that account can't take it.
    pub async fn continue_on_account(self: &Arc<Self>, id: &str, to: Option<&str>) -> Result<(), String> {
        let name = self.accounts.name(to)?;
        if self.with_agent(id, |saved| saved.agent.limit_wait.is_none_or(|wait| wait.spending))? {
            return Err(limits::NOT_WAITING.into());
        }
        if self.account_limited(to) {
            return Err(format!("“{name}” is at its Claude limit too. Pick another account, or wait for the reset."));
        }
        if !self.sign_in_of(to).await?.signed_in {
            return Err(format!("“{name}” isn't signed in to a Claude plan. Sign in on the Settings page first."));
        }
        let (manager, id, to) = (self.clone(), id.to_string(), to.map(str::to_string));
        // It waits for Claude Code to stop, copies files and takes a snapshot with git.
        tokio::task::spawn_blocking(move || manager.move_to(&id, to)).await.map_err(|e| format!("Vixen couldn't move the task: {e}"))?
    }

    /// Whether the plan of `account` is known to be used up now.
    fn account_limited(&self, account: Option<&str>) -> bool {
        let agents = self.agents.lock().unwrap();
        limits::used_up(&agents, account, &self.accounts)
    }

    pub(super) fn move_to(self: &Arc<Self>, id: &str, to: Option<String>) -> Result<(), String> {
        let name = self.accounts.name(to.as_deref())?;
        let wait = {
            // Nothing merges, archives or discards it while its conversation is copied.
            let _moving = self.start_git_work_now(id, MOVING)?;
            let wait = self.claim_move(id, to.clone())?;
            if let Err(error) = self.carry_conversation(id, to.as_deref()) {
                self.release_move(id);
                return Err(error);
            }
            wait
        };
        // What the old account said about its limit isn't the new one's.
        self.limits.lock().unwrap().remove(id);
        // The task's wait goes, but the old account is still at its limit for the others.
        if wait.1.whole_plan {
            self.set_account_limited(wait.0.as_deref(), Some(wait.1.until));
        }
        let go_on = format!("Vixen moved you to the Claude account “{name}”, as a limit stopped your last turn part-way. Carry on where you left off.");
        let sent = self.send_message(id, &go_on, super::attachments::Along::default(), Sender::Moved);
        if sent.is_err() {
            // Refused before it went on. Once it had, `fail` put it back already.
            self.release_move(id);
        }
        sent
    }

    /// Claim the task's wait for a move to `to`, so neither the reset nor another move has it.
    /// Gives the account it's on, and the wait.
    fn claim_move(&self, id: &str, to: Option<String>) -> Result<(Option<String>, LimitWait), String> {
        self.change(id, false, |saved| {
            let agent = &mut saved.agent;
            if agent.account_move.is_some() {
                return Err(MOVING.to_string());
            }
            if agent.claude_account == to {
                return Err("The task is on that account already.".into());
            }
            self.accounts.check_open(to.as_deref())?;
            let wait = agent.limit_wait.as_mut().filter(|wait| !wait.going_on && !wait.spending).ok_or(limits::NOT_WAITING)?;
            let kept = *wait;
            wait.going_on = true;
            let from = agent.claude_account.clone();
            agent.account_move = Some(AccountMove {
                from: from.clone(),
                to,
                wait: kept,
                session_id: agent.session_id.clone(),
                last_message: agent.last_message.clone(),
                started: false,
                told: None,
            });
            Ok((from, kept))
        })?
    }

    /// Let go of a move that didn't get as far as telling the task to go on.
    fn release_move(&self, id: &str) {
        let released = self.change(id, true, |saved| {
            let waiting = saved.agent.account_move.as_ref().is_some_and(|moving| !moving.started);
            if waiting {
                put_back(&mut saved.agent);
            }
            waiting
        });
        if released == Ok(true) {
            self.emit_agent(id);
        }
    }

    /// Stop Claude Code on the task's account, then copy the conversation to the account `to`.
    fn carry_conversation(&self, id: &str, to: Option<&str>) -> Result<(), String> {
        self.stop_for_good(id)?;
        let (from, session, worktree) = self.with_agent(id, |saved| (saved.agent.claude_account.clone(), saved.agent.session_id.clone(), saved.agent.worktree.clone()))?;
        let session = session.ok_or(LOST)?;
        let folder = |account: Option<&str>| -> Result<PathBuf, String> { Ok(config_folder(&self.launch_on(account)?.env).ok_or(LOST)?) };
        copy_conversation(&folder(from.as_deref())?, &folder(to)?, &session, &worktree)
    }

    /// Stop the agent's process and wait until it's gone and everything it said was heard.
    fn stop_for_good(&self, id: &str) -> Result<(), String> {
        let Some((token, pid)) = self.running.lock().unwrap().get(id).map(|process| (process.token, process.pid)) else { return Ok(()) };
        self.kill(id);
        // `on_exit` takes it off this list.
        let gone = || !self.killed.lock().unwrap().contains(&token);
        for last in [false, true] {
            let deadline = Instant::now() + STOP_LIMIT;
            while Instant::now() < deadline {
                if gone() {
                    return Ok(());
                }
                std::thread::sleep(STOP_POLL);
            }
            if !last {
                crate::process::signal_group(pid, libc::SIGKILL);
            }
        }
        Err("Claude Code didn't stop on the task's account, so the task stays there. Try again in a moment.".into())
    }

    /// What an event says about a move that waits for Claude's first answer. True when it failed
    /// and the task is back on its old account.
    pub(super) fn settle_move(&self, id: &str, event: &Event) -> bool {
        if !self.with_agent(id, |saved| saved.agent.account_move.as_ref().is_some_and(|moving| moving.started)).unwrap_or(false) {
            return false;
        }
        match event {
            Event::Requested | Event::ToolUse { .. } | Event::PermissionRequest { .. } => {}
            Event::TurnEnded { is_error, summary, .. } => {
                let (reached, wait) = self.take_heard_limit(id);
                if reached {
                    if let Some(until) = wait.filter(|wait| wait.whole_plan).map(|wait| wait.until) {
                        let to = self.with_agent(id, |saved| saved.agent.claude_account.clone()).ok().flatten();
                        self.set_account_limited(to.as_deref(), Some(until));
                    }
                    return self.give_up_move(id, "It's at its Claude limit too.");
                }
                if *is_error {
                    return self.give_up_move(id, if summary.trim().is_empty() { "Claude Code stopped with an error." } else { summary.trim() });
                }
            }
            _ => return false,
        }
        // Claude answers there: the task is on the new account from now on.
        let _ = self.update(id, |saved| saved.agent.account_move = None);
        self.emit_agent(id);
        false
    }

    /// Take a task back to its old account, saying `why` it couldn't go on on the new one. False
    /// when it wasn't on its way there.
    pub(super) fn give_up_move(&self, id: &str, why: &str) -> bool {
        let started = |saved: &Saved| saved.agent.account_move.as_ref().filter(|moving| moving.started).map(|moving| (moving.from.clone(), moving.to.clone()));
        let Ok(Some((from, to))) = self.with_agent(id, started) else { return false };
        // While messages are still refused, so none can reach the process on the new account.
        self.kill(id);
        let name = |account: Option<String>| self.accounts.name(account.as_deref()).unwrap_or_else(|_| "another account".into());
        let (from, to) = (name(from), name(to));
        let text = format!("The task couldn't go on on “{to}”: {why}\n\nIt stays on “{from}” and waits for the reset.");
        let put_back = self.update(id, |saved| {
            put_back(&mut saved.agent).then(|| {
                saved.transcript.expire_permissions();
                (saved.transcript.push(Entry::Notice { text, is_error: true }), saved.agent.title.clone())
            })
        });
        let Ok(Some((index, title))) = put_back else { return false };
        self.limits.lock().unwrap().remove(id);
        self.emit_entry(id, index);
        self.emit_agent(id);
        self.host.attention_changed();
        self.host.notify(Alert::Stopped, &title, &format!("Couldn't go on on “{to}”. It still waits for the reset."));
        self.refresh_standing(id);
        self.start_queued();
        true
    }
}

const LOST: &str = "Vixen couldn't find the task's Claude Code conversation, so the task stays on its account.";

/// What copying one file takes.
#[derive(Debug, PartialEq)]
enum Step {
    Copy,
    /// An earlier part of it is there, this many bytes: the rest is added.
    Add(u64),
}

/// Copy the conversation `session`, had in `worktree`, from one account's config folder to
/// another's, with its subagents' and the files Claude Code kept of it. Everything is looked at
/// before anything is written.
fn copy_conversation(from: &Path, to: &Path, session: &str, worktree: &Path) -> Result<(), String> {
    let worktree = std::fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
    let file = format!("{session}.jsonl");
    let projects = from.join("projects");
    // A fork's conversation is under its source's folder too, so the task's own comes first.
    let own = session_folder(&projects, &worktree).filter(|folder| folder.join(&file).is_file());
    let anywhere = || std::fs::read_dir(&projects).into_iter().flatten().flatten().map(|folder| folder.path()).find(|folder| folder.join(&file).is_file());
    let folder = own.or_else(anywhere).ok_or(LOST)?;

    let mut files = Vec::new();
    files_in(&folder.join(session), &mut files).and_then(|()| files_in(&from.join("file-history").join(session), &mut files)).map_err(|e| failed(&e))?;
    // Last, so there's no conversation there to resume before all of it is.
    files.push(folder.join(&file));

    let mut steps = Vec::new();
    for source in files {
        let target = to.join(source.strip_prefix(from).map_err(|_| LOST)?);
        if let Some(step) = step_for(&source, &target).map_err(|e| failed(&e))? {
            steps.push((source, target, step));
        }
    }
    for (source, target, step) in steps {
        carry_out(&source, &target, &step).map_err(|e| failed(&e))?;
    }
    Ok(())
}

fn failed(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::AlreadyExists {
        return "The other account has a different copy of this conversation, so the task stays on its account. Vixen changed neither.".into();
    }
    format!("Vixen couldn't copy the conversation to the other account, so the task stays on its account: {error}.")
}

/// Every file in `folder` and the folders in it. Links are left out: they lead elsewhere.
fn files_in(folder: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files_in(&entry.path(), files)?;
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
    Ok(())
}

/// What bringing `target` up to `source` takes: nothing when it's the same, and an `AlreadyExists`
/// error when it holds anything else than the start of it.
fn step_for(source: &Path, target: &Path) -> std::io::Result<Option<Step>> {
    let there = match target.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Some(Step::Copy)),
        there => there?,
    };
    let (length, whole) = (there.len(), source.metadata()?.len());
    if !there.is_file() || length > whole || !starts_with(source, target)? {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    Ok((length < whole).then_some(Step::Add(length)))
}

/// Whether `source` starts with everything in `start`.
fn starts_with(source: &Path, start: &Path) -> std::io::Result<bool> {
    let (mut source, mut start) = (BufReader::new(File::open(source)?), BufReader::new(File::open(start)?));
    let (mut expected, mut found) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let read = start.read(&mut expected)?;
        if read == 0 {
            return Ok(true);
        }
        match source.read_exact(&mut found[..read]) {
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
            done => done?,
        }
        if expected[..read] != found[..read] {
            return Ok(false);
        }
    }
}

fn carry_out(source: &Path, target: &Path, step: &Step) -> std::io::Result<()> {
    match step {
        Step::Copy => {
            let folder = target.parent().ok_or(std::io::ErrorKind::NotFound)?;
            std::fs::create_dir_all(folder)?;
            // Whole before it has its name, which a link gives it only when nothing has it.
            let part = folder.join(format!(".vixen-{}", new_id()));
            let copied = std::fs::copy(source, &part).and_then(|_| std::fs::hard_link(&part, target));
            let _ = std::fs::remove_file(&part);
            copied
        }
        Step::Add(length) => {
            let mut rest = File::open(source)?;
            rest.seek(SeekFrom::Start(*length))?;
            std::io::copy(&mut rest, &mut File::options().append(true).open(target)?).map(drop)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::git::tests::TestRepo;

    struct Folders {
        test: TestRepo,
        from: PathBuf,
        to: PathBuf,
    }

    impl Folders {
        fn new(name: &str) -> Self {
            let test = TestRepo::new(name);
            let (from, to) = (test.root.join("from"), test.root.join("to"));
            Self { test, from, to }
        }

        /// Where the conversation "s1" is under a config folder.
        fn conversation(&self, config: &Path) -> PathBuf {
            let worktree = std::fs::canonicalize(&self.test.repo).unwrap();
            session_folder(&config.join("projects"), &worktree).unwrap().join("s1.jsonl")
        }

        fn write(path: &Path, text: &str) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn copy(&self) -> Result<(), String> {
            copy_conversation(&self.from, &self.to, "s1", &self.test.repo)
        }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_conversation_is_copied_with_its_subagents_and_file_history_and_the_original_stays() {
        let folders = Folders::new("switch-copy");
        let source = folders.conversation(&folders.from);
        Folders::write(&source, "one\ntwo\n");
        Folders::write(&source.with_extension("").join("subagents/a.jsonl"), "sub\n");
        Folders::write(&folders.from.join("file-history/s1/f@v1"), "before");
        Folders::write(&folders.from.join("file-history/s2/f@v1"), "another conversation's");
        Folders::write(&folders.from.join(".credentials.json"), "secret");
        folders.copy().unwrap();

        let target = folders.conversation(&folders.to);
        assert_eq!((read(&target), read(&source)), ("one\ntwo\n".into(), "one\ntwo\n".into()));
        assert_eq!(read(&target.with_extension("").join("subagents/a.jsonl")), "sub\n");
        assert_eq!(read(&folders.to.join("file-history/s1/f@v1")), "before");
        assert!(!folders.to.join("file-history/s2").exists() && !folders.to.join(".credentials.json").exists());
        assert_eq!(std::fs::read_dir(target.parent().unwrap()).unwrap().count(), 2, "no unfinished copies left");
        folders.copy().unwrap();
        assert_eq!(read(&target), "one\ntwo\n", "the same copy again changes nothing");
    }

    #[test]
    fn an_earlier_copy_of_the_same_conversation_only_gets_the_rest() {
        let folders = Folders::new("switch-rest");
        Folders::write(&folders.conversation(&folders.from), "one\ntwo\nthree\n");
        // Also what a copy that stopped half-way leaves.
        Folders::write(&folders.conversation(&folders.to), "one\ntw");
        folders.copy().unwrap();
        assert_eq!(read(&folders.conversation(&folders.to)), "one\ntwo\nthree\n");
    }

    #[test]
    fn a_different_copy_stops_it_before_anything_is_written() {
        for other in ["one\nelse\n", "one\ntwo\nthree\n"] {
            let folders = Folders::new("switch-conflict");
            let source = folders.conversation(&folders.from);
            Folders::write(&source, "one\ntwo\n");
            Folders::write(&folders.from.join("file-history/s1/f@v1"), "before");
            Folders::write(&folders.conversation(&folders.to), other);
            assert!(folders.copy().unwrap_err().contains("a different copy"));
            assert_eq!((read(&folders.conversation(&folders.to)).as_str(), read(&source).as_str()), (other, "one\ntwo\n"));
            assert!(!folders.to.join("file-history").exists());
        }
    }

    #[test]
    fn a_conversation_that_is_gone_is_said_so() {
        assert_eq!(Folders::new("switch-lost").copy().unwrap_err(), LOST);
    }
}

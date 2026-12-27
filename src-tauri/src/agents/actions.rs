//! Project actions: the user's own named commands, such as "Run migrations", run in a task's
//! worktree with the environment its setup script and app get. Each run has a log of its own
//! instead of using the built-in terminal: that has one shell, which may be in the middle of
//! something, and it can't say how a command ended or be sure to stop all of it.
//!
//! What always holds:
//! - Only `run_action` starts one, for a click or key press of the user's, and it takes an id: the
//!   command is the one in the project's settings in Vixen, never from the repository or an agent.
//! - The checks (a worktree that is ready, no git step under way, not running already) and the
//!   start happen under the `actions` lock. Git steps mark the task in `finishing` first and take
//!   that lock after, to stop what runs. So a start sees the mark, or the git step sees the run.
//! - A run is over once its whole process group is gone, and merging, archiving and discarding
//!   wait for that before they touch the worktree.

use super::setup::ProjectSettings;
use super::{ARCHIVED, AgentManager, AgentStatus, Role, new_token, stack};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

/// The most actions a project keeps, and how long a name may be.
const MAX_ACTIONS: usize = 50;
const MAX_NAME_LENGTH: usize = 60;
/// The longest command, in bytes.
const MAX_COMMAND_LENGTH: usize = 5_000;
/// How many lines of a run's output are kept.
const LOG_LINES: usize = 1_000;
/// A longer line is cut here, so output without line breaks doesn't pile up in memory.
const MAX_LINE_BYTES: usize = 10_000;
/// How long a command gets to stop by itself before it's killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// The same when Vixen quits, which waits for it.
const QUIT_GRACE: Duration = Duration::from_secs(1);
/// How often a command whose shell ended is looked at for what it left running.
const GROUP_POLL: Duration = Duration::from_millis(100);
/// How long the last output may take to arrive once a command is over. Something it started that
/// left its process group can hold the output open for ever.
const LAST_OUTPUT: Duration = Duration::from_secs(1);

/// What running an action hears while the task has nowhere of its own to run it.
const NO_WORKTREE: &str = "This task has no worktree yet, so there's nowhere to run this. It gets one once its agent changes something.";

/// One of the user's own commands for a project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct ProjectAction {
    /// Stays the same when the action is renamed or changed.
    pub id: String,
    pub name: String,
    /// Run with bash in the task's worktree.
    pub command: String,
    /// Its keys as macOS writes them, such as `⇧⌘M`; empty for none.
    pub shortcut: String,
}

/// Refuse actions the project's settings couldn't have made.
pub(super) fn validate(actions: &[ProjectAction]) -> Result<(), String> {
    if actions.len() > MAX_ACTIONS {
        return Err(format!("A project can have {MAX_ACTIONS} actions at most."));
    }
    for (at, action) in actions.iter().enumerate() {
        let name = action.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME_LENGTH {
            return Err(format!("Give each action a name of up to {MAX_NAME_LENGTH} characters."));
        }
        if action.command.trim().is_empty() {
            return Err(format!("“{name}” needs a command to run."));
        }
        if action.command.len() > MAX_COMMAND_LENGTH {
            return Err(format!("The command of “{name}” is too long. Put it in a script and run that."));
        }
        if !crate::config::is_shortcut(&action.shortcut) {
            return Err(format!("Those keys can't be the shortcut of “{name}”. Pick others."));
        }
        let before = &actions[..at];
        if action.id.is_empty() || before.iter().any(|other| other.id == action.id) {
            return Err(format!("“{name}” couldn't be told apart from another action. Remove it and add it again."));
        }
        if let Some(other) = before.iter().find(|other| !action.shortcut.is_empty() && other.shortcut == action.shortcut) {
            return Err(format!("“{name}” and “{}” can't both have {}.", other.name.trim(), action.shortcut));
        }
    }
    Ok(())
}

/// How far a run is, or how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum ActionState {
    Running,
    /// Told to stop, and not gone yet.
    Stopping,
    Succeeded,
    Failed,
    /// The user stopped it, or the task was merged, archived or discarded.
    Stopped,
}

/// An action's latest run in a task, as the screen shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ActionRun {
    pub action_id: String,
    /// Its name and command when it started, should they be changed since.
    pub name: String,
    pub command: String,
    pub state: ActionState,
    /// What a failed command exited with; None when a signal ended it.
    pub exit_code: Option<i32>,
}

/// A run with what it printed.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ActionOutput {
    pub run: ActionRun,
    pub lines: Vec<String>,
    /// How many lines it printed in all, those no longer kept too.
    pub printed: u32,
}

/// The "action-changed" event: a run started, is stopping, or ended.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ActionChanged<'a> {
    pub agent_id: &'a str,
    pub run: ActionRun,
}

/// The "action-printed" event: lines a run printed.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ActionPrinted<'a> {
    pub agent_id: &'a str,
    pub action_id: &'a str,
    /// How many lines came before these, to tell ones already shown from new ones.
    pub from: u32,
    pub lines: Vec<String>,
}

/// An action's latest run in a task.
pub(super) struct Run {
    token: u64,
    /// The process group it leads.
    pid: u32,
    /// The group is gone: its number may be another program's by now, so it's never signalled.
    gone: bool,
    shown: ActionRun,
    lines: VecDeque<String>,
    printed: u32,
}

impl Run {
    fn ended(&self) -> bool {
        !matches!(self.shown.state, ActionState::Running | ActionState::Stopping)
    }

    /// Keep `lines`, dropping the oldest. How many came before them.
    fn print(&mut self, lines: &[String]) -> u32 {
        let from = self.printed;
        self.lines.extend(lines.iter().cloned());
        self.lines.drain(..self.lines.len().saturating_sub(LOG_LINES));
        self.printed = from.saturating_add(u32::try_from(lines.len()).unwrap_or(u32::MAX));
        from
    }
}

/// Every task's runs: the latest of each action, by task and by action.
#[derive(Default)]
pub(super) struct Runs {
    tasks: HashMap<String, HashMap<String, Run>>,
    /// Vixen is quitting: nothing starts any more.
    closed: bool,
}

impl Runs {
    /// Mark what still runs as stopping, in one task or in all. The process groups to end.
    fn start_stopping(&mut self, task: Option<&str>) -> (Vec<u32>, Vec<(String, ActionRun)>) {
        let mut groups = Vec::new();
        let mut changed = Vec::new();
        for (id, runs) in self.tasks.iter_mut().filter(|(id, _)| task.is_none_or(|task| task == id.as_str())) {
            for run in runs.values_mut().filter(|run| !run.ended()) {
                if run.shown.state == ActionState::Running {
                    run.shown.state = ActionState::Stopping;
                    changed.push((id.clone(), run.shown.clone()));
                }
                if !run.gone {
                    groups.push(run.pid);
                }
            }
        }
        (groups, changed)
    }
}

/// Splits what a command writes into lines as they'd show: without colours, and of a progress
/// bar that redraws itself only the last state.
#[derive(Default)]
struct Lines {
    pending: Vec<u8>,
}

impl Lines {
    fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.pending.extend_from_slice(part);
            if part.ends_with(b"\n") || self.pending.len() > MAX_LINE_BYTES {
                lines.extend(self.finish());
            }
        }
        lines
    }

    /// The line so far, if anything is on it.
    fn finish(&mut self) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        let text = String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned();
        let shown = text.trim_end_matches(['\n', '\r']);
        Some(crate::webhooks::tunnel::strip_ansi(shown.rsplit('\r').next().unwrap_or(shown)))
    }
}

impl AgentManager {
    /// Run one of the project's actions in the task's worktree.
    pub fn run_action(self: &Arc<Self>, id: &str, action_id: &str) -> Result<ActionRun, String> {
        // Reading the login shell can take a moment, so it's done before anything is held.
        let project_id = self.with_agent(id, |saved| saved.agent.project_id.clone())?;
        let ProjectSettings { actions: known, .. } = self.project(&project_id)?.settings;
        let action = known.into_iter().find(|action| action.id == action_id).ok_or("That action is no longer in the project's settings.")?;
        let variables = self.script_env(id)?;

        let mut runs = self.actions.lock().unwrap();
        if runs.closed {
            return Err("Vixen is quitting.".into());
        }
        let worktree = self.free_worktree(id)?;
        let running = runs.tasks.get(id).and_then(|runs| runs.get(action_id)).is_some_and(|run| !run.ended());
        if running {
            return Err(format!("“{}” is still running in this task. Stop it first to run it again.", action.name.trim()));
        }
        let cant_start = |error: std::io::Error| format!("Couldn't run “{}”: {error}", action.name.trim());
        // One pipe for both, so errors stay between the lines they came with.
        let (output, prints) = std::io::pipe().map_err(cant_start)?;
        let errors = prints.try_clone().map_err(cant_start)?;
        let child = tokio::process::Command::new("/bin/bash")
            .args(["-c", &action.command])
            .current_dir(&worktree)
            .env_clear()
            .envs(variables)
            .stdin(Stdio::null())
            .stdout(prints)
            .stderr(errors)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(cant_start)?;
        let run = Run {
            token: new_token(),
            pid: child.id().unwrap_or_default(),
            gone: false,
            shown: ActionRun { action_id: action.id, name: action.name.trim().to_string(), command: action.command, state: ActionState::Running, exit_code: None },
            lines: VecDeque::new(),
            printed: 0,
        };
        let (token, pid, shown) = (run.token, run.pid, run.shown.clone());
        runs.tasks.entry(id.to_string()).or_default().insert(action_id.to_string(), run);
        drop(runs);
        self.host.emit("action-changed", json!(ActionChanged { agent_id: id, run: shown.clone() }));
        self.follow(id, action_id, token, pid, child, output);
        Ok(shown)
    }

    /// The task's worktree, if a command may start in it now; else why not. Called while
    /// `actions` is held, so nothing changes in between.
    fn free_worktree(&self, id: &str) -> Result<std::path::PathBuf, String> {
        let (agent, status) = self.with_agent(id, |saved| (saved.agent.clone(), saved.agent.status))?;
        if agent.role == Role::Reviewer {
            return Err("A reviewer works in the worktree of the task it reviews. Run this from that task.".into());
        }
        if agent.archived.is_some() {
            return Err(ARCHIVED.into());
        }
        if status == AgentStatus::Preparing {
            return Err("This task is still being set up. Try again in a moment.".into());
        }
        if agent.base_commit.is_empty() || agent.looking {
            return Err(NO_WORKTREE.into());
        }
        if let Some(work) = self.finishing.lock().unwrap().get(id) {
            return Err(work.doing.to_string());
        }
        if self.is_settling(id) {
            return Err(stack::SETTLING.into());
        }
        // A worker's branch, or that of a task on top of this one, is merged in this worktree.
        if self.checkouts.lock().unwrap().get(&agent.worktree).is_some_and(|checkout| checkout.try_lock().is_err()) {
            return Err("Vixen is merging another task into this one. Try again in a moment.".into());
        }
        Ok(agent.worktree)
    }

    /// Show what a run prints, and how it ends.
    fn follow(self: &Arc<Self>, id: &str, action_id: &str, token: u64, pid: u32, mut child: tokio::process::Child, mut output: std::io::PipeReader) {
        let (all_read, read) = tokio::sync::oneshot::channel::<()>();
        let (manager, agent, action) = (self.clone(), id.to_string(), action_id.to_string());
        std::thread::spawn(move || {
            let mut lines = Lines::default();
            let mut buffer = vec![0u8; 64 * 1024];
            while let Ok(size) = output.read(&mut buffer) {
                if size == 0 {
                    break;
                }
                manager.print_action(&agent, &action, token, lines.push(&buffer[..size]));
            }
            manager.print_action(&agent, &action, token, lines.finish().into_iter().collect());
            let _ = all_read.send(());
        });
        let (manager, agent, action) = (self.clone(), id.to_string(), action_id.to_string());
        tauri::async_runtime::spawn(async move {
            let status = child.wait().await.ok();
            // What it left running in the background is still the command, and can be stopped.
            while crate::process::group_alive(pid) {
                tokio::time::sleep(GROUP_POLL).await;
            }
            manager.with_run(&agent, &action, token, |run| run.gone = true);
            let _ = tokio::time::timeout(LAST_OUTPUT, read).await;
            manager.end_action(&agent, &action, token, status);
        });
    }

    fn with_run<T>(&self, id: &str, action_id: &str, token: u64, change: impl FnOnce(&mut Run) -> T) -> Option<T> {
        self.actions.lock().unwrap().tasks.get_mut(id)?.get_mut(action_id).filter(|run| run.token == token).map(change)
    }

    fn print_action(&self, id: &str, action_id: &str, token: u64, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        // Nothing comes after the line that says how it ended.
        let from = self.with_run(id, action_id, token, |run| (!run.ended()).then(|| run.print(&lines))).flatten();
        if let Some(from) = from {
            self.host.emit("action-printed", json!(ActionPrinted { agent_id: id, action_id, from, lines }));
        }
    }

    fn end_action(&self, id: &str, action_id: &str, token: u64, status: Option<ExitStatus>) {
        let ended = self.with_run(id, action_id, token, |run| {
            let code = status.and_then(|status| status.code());
            let last = if run.shown.state == ActionState::Stopping {
                run.shown.state = ActionState::Stopped;
                "■ Stopped.".to_string()
            } else if code == Some(0) {
                run.shown.state = ActionState::Succeeded;
                "✓ Done.".to_string()
            } else {
                run.shown.state = ActionState::Failed;
                run.shown.exit_code = code;
                match (code, status.and_then(|status| status.signal())) {
                    (Some(code), _) => format!("✕ Failed with exit code {code}."),
                    (None, Some(signal)) => format!("✕ Ended by signal {signal}."),
                    (None, None) => "✕ Ended without saying how.".to_string(),
                }
            };
            let from = run.print(std::slice::from_ref(&last));
            (run.shown.clone(), from, last)
        });
        if let Some((run, from, last)) = ended {
            self.host.emit("action-printed", json!(ActionPrinted { agent_id: id, action_id, from, lines: vec![last] }));
            self.host.emit("action-changed", json!(ActionChanged { agent_id: id, run }));
        }
    }

    /// The latest run of each action in the task.
    pub fn action_runs(&self, id: &str) -> Vec<ActionRun> {
        self.actions.lock().unwrap().tasks.get(id).map(|runs| runs.values().map(|run| run.shown.clone()).collect()).unwrap_or_default()
    }

    /// The latest run of one action in the task, with what it printed.
    pub fn action_output(&self, id: &str, action_id: &str) -> Result<ActionOutput, String> {
        let runs = self.actions.lock().unwrap();
        let run = runs.tasks.get(id).and_then(|runs| runs.get(action_id)).ok_or("This action hasn't run in this task since Vixen started.")?;
        Ok(ActionOutput { run: run.shown.clone(), lines: run.lines.iter().cloned().collect(), printed: run.printed })
    }

    /// Stop an action's command and everything it started: politely first, then for good.
    pub fn stop_action(&self, id: &str, action_id: &str) {
        let stopping = {
            let mut runs = self.actions.lock().unwrap();
            let run = runs.tasks.get_mut(id).and_then(|runs| runs.get_mut(action_id)).filter(|run| run.shown.state == ActionState::Running);
            run.map(|run| {
                run.shown.state = ActionState::Stopping;
                (run.shown.clone(), (!run.gone).then_some(run.pid))
            })
        };
        let Some((run, group)) = stopping else { return };
        self.host.emit("action-changed", json!(ActionChanged { agent_id: id, run }));
        if let Some(group) = group {
            std::thread::spawn(move || crate::process::end_groups(&[group], STOP_GRACE));
        }
    }

    /// Stop what the task runs and wait until it's gone, before its worktree is merged or
    /// removed. The caller marked the task in `finishing`, so nothing starts after.
    pub(super) async fn stop_actions(&self, id: &str) {
        let (groups, changed) = self.actions.lock().unwrap().start_stopping(Some(id));
        for (agent, run) in changed {
            self.host.emit("action-changed", json!(ActionChanged { agent_id: &agent, run }));
        }
        if !groups.is_empty() {
            let _ = tokio::task::spawn_blocking(move || crate::process::end_groups(&groups, STOP_GRACE)).await;
        }
    }

    /// Vixen quits: stop what every task runs, and start nothing more.
    /// `apps` are the process groups of their dev servers, which end with them.
    pub(super) fn stop_all_actions(&self, apps: Vec<u32>) {
        let (mut groups, _) = {
            let mut runs = self.actions.lock().unwrap();
            runs.closed = true;
            runs.start_stopping(None)
        };
        groups.extend(apps);
        crate::process::end_groups(&groups, QUIT_GRACE);
    }

    /// The task is gone for good, and what its actions printed with it.
    pub(super) fn forget_actions(&self, id: &str) {
        self.actions.lock().unwrap().tasks.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(id: &str, name: &str, shortcut: &str) -> ProjectAction {
        ProjectAction { id: id.into(), name: name.into(), command: "true".into(), shortcut: shortcut.into() }
    }

    #[test]
    fn output_is_split_into_lines_without_colours_or_redrawn_progress() {
        let mut lines = Lines::default();
        assert_eq!(lines.push(b"one\ntw"), ["one"]);
        assert_eq!(lines.push(b"o\r\n\n"), ["two", ""]);
        assert_eq!(lines.push(b"10%\r50%\r100%\n"), ["100%"]);
        assert_eq!(lines.push(b"\x1b[32mgreen\x1b[0m \xff\n"), ["green \u{fffd}"]);
        assert_eq!(lines.push(&[b'x'; MAX_LINE_BYTES + 1]).len(), 1, "a line without end is cut");
        assert_eq!(lines.push(b"no newline"), Vec::<String>::new());
        assert_eq!(lines.finish().as_deref(), Some("no newline"));
        assert_eq!(lines.finish(), None);
    }

    #[test]
    fn actions_need_a_name_a_command_and_keys_of_their_own() {
        assert!(validate(&[action("a", "Migrate", "⇧⌘M"), action("b", "Seed", ""), action("c", "Test", "")]).is_ok());
        assert!(validate(&[action("a", "  ", "")]).unwrap_err().contains("name"));
        assert!(validate(&[ProjectAction { command: " ".into(), ..action("a", "Migrate", "") }]).unwrap_err().contains("needs a command"));
        assert!(validate(&[action("a", "Migrate", "⇧⌘M"), action("b", "Seed", "⇧⌘M")]).unwrap_err().contains("“Seed” and “Migrate”"));
        assert!(validate(&[action("a", "Migrate", ""), action("a", "Seed", "")]).is_err(), "the same id twice");
        assert!(validate(&[action("a", "Migrate", "a sentence instead of keys")]).is_err());
    }
}

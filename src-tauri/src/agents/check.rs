//! The project's check: commands Vixen runs in an agent's worktree when its turn ends, such as
//! `npm test`. A failure goes back to the agent, which works on it, until the check passes or
//! has failed as many times in a row as the project allows. Until then the task isn't done.
//! Checks take turns across every project (`check_slots`) and each gets its share of the cores
//! (`test_runner`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{AgentManager, AgentStatus, Alert, Entry, Event, Role, git, setup, test_runner};

/// Messages to the agent about a failed check start with this; the conversation shows them as the check's.
pub const PREFIX: &str = "[Check] ";
/// How much of a failed check's output the agent is sent: its end, where the failures are.
const OUTPUT_CHARS: usize = 6_000;
/// The tool name a check shows under in the conversation.
pub const TOOL: &str = "Check";
/// What the conversation says while a check waits for others to finish.
pub const WAITING: &str = "Waiting for another agent's check to finish.";

/// A check that runs: which one, how to tell it it's stopped, and its process group once started.
pub(super) struct RunningCheck {
    generation: u64,
    stop: tokio::sync::oneshot::Sender<bool>,
    group: Arc<AtomicU32>,
}

/// Where an agent stands with its project's check.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct CheckState {
    /// How many times in a row it failed since the user last wrote.
    pub failures: u32,
    /// The files it last passed on (`git::fingerprint`), so a turn that changed nothing isn't checked again.
    #[ts(skip)]
    pub passed: Option<String>,
    /// The user edited a file, or updated the task from its base branch, since the check last looked:
    /// merging when ready has it look again.
    #[ts(skip)]
    pub edited: bool,
}

/// How a check ended.
enum Outcome {
    /// Nothing changed since it last passed, or nothing changed at all.
    Unchanged,
    Passed,
    Failed {
        output: String,
    },
    /// It couldn't start, for a reason the agent can't do anything about.
    CantRun(String),
    /// The user stopped it, or `superseded` by a message of theirs, which starts a turn of its own.
    Stopped {
        superseded: bool,
    },
}

/// What the agent hears after its check failed: the command and the end of its output.
pub fn failure_message(command: &str, output: &str, failures: u32, tries: u32) -> String {
    let count = output.chars().count();
    let tail: String = if count > OUTPUT_CHARS { format!("…{}", output.chars().skip(count - OUTPUT_CHARS).collect::<String>()) } else { output.to_string() };
    let command = command.trim();
    let shown = if command.contains('\n') { format!("\n```sh\n{command}\n```\n") } else { format!(" `{command}` ") };
    format!(
        "{PREFIX}The project's check{shown}failed after your turn (try {failures} of {tries}). Its output:\n\n```\n{}\n```\n\nFix what it reports, then finish your turn.",
        tail.trim()
    )
}

impl AgentManager {
    /// The check to run now that the agent's turn ended, if its project has one and the agent
    /// works in a worktree of its own it may change. None for a reviewer, which changes nothing.
    pub(super) fn check_command(&self, id: &str) -> Option<String> {
        let (project_id, ok) = self
            .with_agent(id, |saved| {
                let agent = &saved.agent;
                (agent.project_id.clone(), agent.role != Role::Reviewer && !agent.looking && !agent.base_commit.is_empty() && agent.archived.is_none())
            })
            .ok()?;
        let command = self.project(&project_id).ok()?.settings.check_command;
        (ok && !command.trim().is_empty()).then_some(command)
    }

    /// Run the check in the background; the agent stays working until it ends.
    pub(super) fn check_after_turn(&self, id: &str, command: String) {
        let Some(this) = self.this.upgrade() else { return };
        let (stop, stopped) = tokio::sync::oneshot::channel::<bool>();
        let generation = super::new_token();
        let group = Arc::new(AtomicU32::new(0));
        self.checks.lock().unwrap().insert(id.to_string(), RunningCheck { generation, stop, group: group.clone() });
        let asked = self.last_user_message(id);
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            // Taken before the files are looked at, so an edit made while it runs counts as new.
            let edited = this.change(&id, true, |saved| std::mem::take(&mut saved.agent.check.edited)).unwrap_or(false);
            let outcome = this.run_check(&id, &command, stopped, &group).await;
            if edited && !matches!(outcome, Outcome::Unchanged | Outcome::Passed) {
                let _ = this.change(&id, true, |saved| saved.agent.check.edited = true);
            }
            // Only its own stop: a newer check may run by now.
            let mut checks = this.checks.lock().unwrap();
            if checks.get(&id).is_some_and(|running| running.generation == generation) {
                checks.remove(&id);
            }
            drop(checks);
            // A message that came as the check ended started a turn of its own, which runs the
            // check again when it ends: this one has nothing more to say.
            if this.last_user_message(&id) != asked {
                return;
            }
            this.after_check(&id, &command, outcome);
        });
    }

    /// Stop the agent's check, if one runs: by the user, or `superseded` by something that takes
    /// the turn over, such as their message. False when none runs.
    pub(super) fn stop_check(&self, id: &str, superseded: bool) -> bool {
        let Some(running) = self.checks.lock().unwrap().remove(id) else { return false };
        // Told before it's killed: one that ends by the signal never counts as failed.
        let told = running.stop.send(superseded).is_ok();
        // Stopped here and now: when Vixen quits, the task running it may never run again.
        let group = running.group.swap(0, Ordering::SeqCst);
        if group != 0 {
            crate::process::signal_group(group, libc::SIGKILL);
        }
        told
    }

    /// Where the last message to the agent is in its conversation.
    fn last_user_message(&self, id: &str) -> Option<usize> {
        self.with_agent(id, |saved| saved.transcript.entries.iter().rposition(|entry| matches!(entry, Entry::User { .. }))).ok().flatten()
    }

    async fn run_check(&self, id: &str, command: &str, stopped: tokio::sync::oneshot::Receiver<bool>, group: &AtomicU32) -> Outcome {
        let Ok((worktree, base_commit, passed)) = self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.base_commit.clone(), saved.agent.check.passed.clone()))
        else {
            return Outcome::Unchanged;
        };
        let place = worktree.clone();
        let files = tokio::task::spawn_blocking(move || {
            let now = git::fingerprint(&place).ok()?;
            let base = git::run(&place, &["rev-parse", &format!("{base_commit}^{{tree}}")]).ok();
            Some((now, base))
        })
        .await
        .ok()
        .flatten();
        if let Some((now, base)) = &files
            && (passed.as_ref() == Some(now) || base.as_deref().map(str::trim) == Some(now.as_str()))
        {
            return Outcome::Unchanged;
        }

        let mut variables = match self.script_env(id) {
            Ok(variables) => variables,
            Err(error) => return Outcome::CantRun(error),
        };
        let superseded = std::sync::atomic::AtomicBool::new(false);
        let stop = async {
            // Dropped unsent only when Vixen goes away: that stops it too.
            superseded.store(stopped.await.unwrap_or(true), std::sync::atomic::Ordering::Relaxed);
        };
        let mut stop = std::pin::pin!(stop);
        // Held until the check ends, however it ends: dropped with it.
        let slot = if let Some(slot) = self.check_slots.try_take() {
            slot
        } else {
            if let Ok(index) = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: WAITING.into(), is_error: false })) {
                self.emit_entry(id, index);
            }
            tokio::select! {
                slot = self.check_slots.take() => slot,
                () = stop.as_mut() => return Outcome::Stopped { superseded: superseded.load(std::sync::atomic::Ordering::Relaxed) },
            }
        };
        // Only now: how many may run at once can change while this one waits.
        test_runner::limit_processes(&mut variables, test_runner::cores(), slot.at_once());
        let timeout = self.options.lock().unwrap().script_timeout;
        let call = format!("check-{}", super::new_token());
        self.log_event(id, &Event::ToolUse { id: call.clone(), name: TOOL.into(), input: json!({ "command": command }) });
        let run = setup::run_script_until(command, None, &worktree, &variables, timeout, |pid| group.store(pid, Ordering::SeqCst), stop.as_mut()).await;
        // Ended: its process group may belong to something else soon, and the next check may start. What
        // it left in the background, such as a server for its tests, would run on with every check.
        let left = group.swap(0, Ordering::SeqCst);
        if left != 0 {
            crate::process::signal_group(left, libc::SIGKILL);
        }
        drop(slot);
        self.log_event(id, &Event::ToolResult { tool_use_id: call, output: run.output.clone(), is_error: !run.ok });
        if run.ok {
            let _ = self.change(id, true, |saved| saved.agent.check.passed = files.map(|(now, _)| now));
            Outcome::Passed
        } else if run.output == setup::STOPPED {
            Outcome::Stopped { superseded: superseded.load(std::sync::atomic::Ordering::Relaxed) }
        } else {
            Outcome::Failed { output: run.output }
        }
    }

    fn after_check(&self, id: &str, command: &str, outcome: Outcome) {
        let tries =
            self.with_agent(id, |saved| saved.agent.project_id.clone()).ok().and_then(|project| self.project(&project).ok()).map_or(3, |project| project.settings.check_tries);
        match outcome {
            Outcome::Unchanged => {
                // Back to files that passed, or to none changed: the failures are behind it.
                let _ = self.change(id, true, |saved| saved.agent.check.failures = 0);
                self.finish_turn(id, None, "Finished. Ready for review.");
                self.ended_well(id);
            }
            Outcome::Passed => {
                let _ = self.change(id, true, |saved| saved.agent.check.failures = 0);
                self.finish_turn(id, None, "Finished. The check passes.");
                self.ended_well(id);
            }
            Outcome::CantRun(error) => self.finish_turn(id, Some((format!("The check didn't run. {error}"), true)), "The check didn't run."),
            Outcome::Stopped { superseded: true } => {}
            Outcome::Stopped { superseded: false } => self.finish_turn(id, Some(("The check was stopped.".into(), false)), "The check was stopped."),
            Outcome::Failed { output } => {
                let failures = self.change(id, true, |saved| {
                    saved.agent.check.failures += 1;
                    saved.agent.check.failures
                });
                let Ok(failures) = failures else { return };
                if failures >= tries {
                    let times = if tries == 1 { "once".to_string() } else { format!("{tries} times in a row") };
                    self.finish_turn(id, Some((format!("The check failed {times}. Have a look, or tell the agent what to do."), true)), "The check still fails.");
                    return;
                }
                // Back to the agent, as a message of its own that starts its next turn.
                let _ = self.change(id, false, |saved| saved.agent.status = AgentStatus::Idle);
                if let Some(this) = self.this.upgrade()
                    && let Err(error) = this.send_or_hold_back(id, &failure_message(command, &output, failures, tries))
                    // One that couldn't start said so itself, and stays failed for the user to try again.
                    && !self.agent(id).is_ok_and(|agent| agent.status == AgentStatus::Failed)
                {
                    self.finish_turn(id, Some((error, true)), "The check failed.");
                }
            }
        }
    }

    /// End a turn whose check is done: ready for review, or waiting on the user, as when a turn
    /// without a check ends. `notice` goes in the conversation first.
    fn finish_turn(&self, id: &str, notice: Option<(String, bool)>, body: &str) {
        let done = self.update(id, |saved| {
            let failed = notice.as_ref().is_some_and(|(_, is_error)| *is_error);
            let index = notice.map(|(text, is_error)| saved.transcript.push(Entry::Notice { text, is_error }));
            saved.agent.status = if saved.transcript.pending_permissions() > 0 { AgentStatus::NeedsYou } else { AgentStatus::Idle };
            saved.agent.unseen = true;
            saved.agent.unreported = saved.agent.reports;
            let alert = Alert::for_ended_turn(failed, saved.agent.status == AgentStatus::NeedsYou);
            (index, saved.agent.title.clone(), alert)
        });
        let Ok((index, title, alert)) = done else { return };
        if let Some(index) = index {
            self.emit_entry(id, index);
        }
        self.emit_agent(id);
        self.host.attention_changed();
        self.host.notify(alert, &title, body);
        self.report_after_turn(id);
        self.start_queued();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_check_tells_the_agent_the_command_the_try_and_the_end_of_its_output() {
        let message = failure_message("npm test", "1 failing\n  cart adds items", 1, 3);
        assert!(message.starts_with("[Check] The project's check `npm test` failed after your turn (try 1 of 3)."), "{message}");
        assert!(message.contains("```\n1 failing\n  cart adds items\n```"), "{message}");

        let long = format!("{}THE END", "x".repeat(OUTPUT_CHARS * 2));
        let message = failure_message("npm run lint\nnpm test", &long, 2, 2);
        assert!(message.contains("```sh\nnpm run lint\nnpm test\n```"), "several commands show as a block: {message}");
        assert!(message.contains("…") && message.contains("THE END") && message.len() < OUTPUT_CHARS + 400, "only the end is sent");
    }
}

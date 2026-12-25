//! Keeping the Mac awake while agents work. On battery a Mac sleeps a few minutes after the
//! last key press, and an agent's turn, its commands and its requests stop with it until
//! someone touches the Mac again. While a task is working and the setting is on, Vixen runs
//! `caffeinate -i`, which keeps the Mac from idle sleep but lets the screen turn off; the
//! Mac still sleeps when its lid is closed on battery.

use super::{AgentManager, AgentStatus};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

/// How often Vixen looks whether a task is working.
const INTERVAL: Duration = Duration::from_secs(5);

/// A program that holds the Mac awake for as long as it runs.
pub struct Awake {
    program: String,
    args: Vec<String>,
    child: Option<Child>,
}

impl Awake {
    /// `caffeinate`, which also ends by itself when Vixen does.
    pub fn caffeinate() -> Self {
        Self::with("/usr/bin/caffeinate", vec!["-i".into(), "-w".into(), std::process::id().to_string()])
    }

    fn with(program: &str, args: Vec<String>) -> Self {
        Self { program: program.into(), args, child: None }
    }

    /// Hold the Mac awake, or let it sleep again.
    pub fn hold(&mut self, wanted: bool) {
        let running = self.child.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)));
        if wanted && !running {
            use std::os::unix::process::CommandExt;
            self.child = Command::new(&self.program).args(&self.args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn().ok();
        } else if !wanted && let Some(mut child) = self.child.take() {
            crate::process::signal_group(child.id(), libc::SIGTERM);
            let _ = child.wait();
        }
    }

    /// The process holding the Mac awake, if one runs.
    #[cfg(test)]
    fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.hold(false);
    }
}

/// A task that is setting up its worktree or taking a turn.
pub fn working(status: AgentStatus) -> bool {
    matches!(status, AgentStatus::Preparing | AgentStatus::Working)
}

impl AgentManager {
    /// Whether the Mac should stay awake now: the setting is on and a task is working, or goes
    /// on soon, once the Claude limit resets.
    pub fn wants_awake(&self) -> bool {
        // Read the setting on its own line so its lock is released before `agents` is taken:
        // `view()` takes `options` while holding `agents`, and the other order deadlocks.
        let keep_awake = self.options.lock().unwrap().keep_awake;
        if !keep_awake {
            return false;
        }
        let agents = self.agents.lock().unwrap();
        agents.values().any(|saved| working(saved.agent.status) || (super::limits::goes_on_soon(&saved.agent) && !super::hold::is_held(&agents, &saved.agent.id)))
    }

    /// Keep the Mac awake while tasks work, for as long as Vixen runs.
    pub fn keep_awake(self: &Arc<Self>) {
        let manager = Arc::downgrade(self);
        std::thread::spawn(move || {
            let mut awake = Awake::caffeinate();
            while let Some(manager) = manager.upgrade() {
                awake.hold(manager.wants_awake());
                drop(manager);
                std::thread::sleep(INTERVAL);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_task_setting_up_or_taking_a_turn_keeps_the_mac_awake() {
        assert!(working(AgentStatus::Working) && working(AgentStatus::Preparing));
        for status in [AgentStatus::Queued, AgentStatus::NeedsYou, AgentStatus::Idle, AgentStatus::Failed] {
            assert!(!working(status), "{status:?}");
        }
    }

    #[test]
    fn the_mac_is_held_awake_while_wanted_and_let_go_after() {
        let mut awake = Awake::with("/bin/sleep", vec!["600".into()]);
        awake.hold(false);
        assert_eq!(awake.pid(), None);
        awake.hold(true);
        let pid = awake.pid().expect("started");
        assert!(crate::process::alive(pid));
        awake.hold(true);
        assert_eq!(awake.pid(), Some(pid), "one program at a time");

        // One that ended is started again.
        crate::process::signal(pid, libc::SIGKILL);
        let restarted = (0..200).find_map(|_| {
            awake.hold(true);
            awake.pid().filter(|now| *now != pid).or_else(|| {
                std::thread::sleep(Duration::from_millis(10));
                None
            })
        });
        let pid = restarted.expect("started again");

        awake.hold(false);
        assert_eq!(awake.pid(), None);
        assert!(!crate::process::alive(pid), "stopped");
    }

    #[test]
    fn caffeinate_tells_macos_to_stay_awake_until_let_go() {
        let mut awake = Awake::caffeinate();
        awake.hold(true);
        let pid = awake.pid().unwrap().to_string();
        let held = || {
            let output = Command::new("/usr/bin/pmset").args(["-g", "assertions"]).output().unwrap();
            String::from_utf8_lossy(&output.stdout).lines().any(|line| line.contains(&format!("pid {pid}(caffeinate)")) && line.contains("PreventUserIdleSystemSleep"))
        };
        assert!(
            (0..100).any(|_| held() || {
                std::thread::sleep(Duration::from_millis(20));
                false
            }),
            "macOS holds it awake"
        );
        awake.hold(false);
        assert!(!held(), "and lets it go");
    }
}

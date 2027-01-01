//! Commands an agent started in the background (Bash with `run_in_background`): a dev server, a
//! watcher or a slow test suite. Each runs until it ends, the agent stops it with `KillBash`, or
//! the agent's tools go away, which stops every one still running.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncRead, AsyncReadExt};

use super::output::Decoder;
use super::sandbox::Sandbox;

/// How much of a job's output is kept: past this, the oldest half goes.
const KEPT_OUTPUT: usize = 1024 * 1024;

#[derive(Default)]
pub struct Jobs {
    started: Mutex<HashMap<u64, Arc<Job>>>,
    last: Mutex<u64>,
    /// The process groups of commands that ended but left something running, while it runs.
    left: Mutex<Vec<Arc<Mutex<Option<u32>>>>>,
}

struct Job {
    command: String,
    /// Its process group; None once nothing runs in it any more.
    group: Mutex<Option<u32>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    output: String,
    /// How much of `output` the agent has seen.
    read: usize,
    /// How it ended, once it did. What it started may still run: then the job keeps its group.
    ended: Option<String>,
}

/// How often to look whether what a command left running still runs.
const LEFT_POLL: std::time::Duration = std::time::Duration::from_millis(500);

/// Forget the process group in `group` once nothing runs in it any more: its number may then
/// become another program's, which must never be stopped for it.
async fn forget_when_gone(group: &Mutex<Option<u32>>) {
    loop {
        {
            let mut group = group.lock().unwrap();
            if !group.is_some_and(crate::process::group_alive) {
                *group = None;
                return;
            }
        }
        tokio::time::sleep(LEFT_POLL).await;
    }
}

impl Jobs {
    /// Start `command` and answer with its job number at once.
    pub fn start(&self, root: &Path, env: &[(String, String)], sandbox: Option<&Sandbox>, command: &str) -> Result<String, String> {
        let mut child = super::tools::bash_command(root, env, sandbox, command)?.spawn().map_err(|e| format!("Couldn't start bash: {e}"))?;
        let number = {
            let mut last = self.last.lock().unwrap();
            *last += 1;
            *last
        };
        let job = Arc::new(Job { command: command.to_string(), group: Mutex::new(child.id()), state: Mutex::default() });
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let readers = [stdout.map(|out| collect(out, job.clone())), stderr.map(|err| collect(err, job.clone()))];
        let watched = job.clone();
        tokio::spawn(async move {
            let status = child.wait().await;
            // What it printed last is in before it counts as ended.
            for reader in readers.into_iter().flatten() {
                let _ = reader.await;
            }
            watched.state.lock().unwrap().ended = Some(match status.map(|status| status.code()) {
                Ok(Some(code)) => format!("It ended with exit code {code}."),
                Ok(None) => "It was stopped by a signal.".into(),
                Err(error) => format!("Vixen lost track of it: {error}"),
            });
            forget_when_gone(&watched.group).await;
        });
        self.started.lock().unwrap().insert(number, job);
        Ok(format!("Started in the background as job {number}. Read what it prints with BashOutput, and stop it with KillBash."))
    }

    /// Stop what a command that ended left running in its process `group`, if anything, once the
    /// agent's tools go away.
    pub fn keep(&self, group: u32) {
        if !crate::process::group_alive(group) {
            return;
        }
        let kept = Arc::new(Mutex::new(Some(group)));
        let mut left = self.left.lock().unwrap();
        left.retain(|group| group.lock().unwrap().is_some());
        left.push(kept.clone());
        tokio::spawn(async move { forget_when_gone(&kept).await });
    }

    /// What job `number` printed since the agent last asked, and whether it still runs.
    pub fn output(&self, number: u64) -> Result<String, String> {
        let job = self.job(number)?;
        let mut state = job.state.lock().unwrap();
        let new = state.output[state.read..].to_string();
        state.read = state.output.len();
        let mut status = state.ended.clone().unwrap_or_else(|| "It is still running.".into());
        if state.ended.is_some() && job.group.lock().unwrap().is_some_and(crate::process::group_alive) {
            status.push_str(" What it started still runs: stop that with KillBash.");
        }
        let new = if new.trim().is_empty() { "(no new output)".to_string() } else { super::tools::cut(&new) };
        Ok(format!("{new}\n\n{status}"))
    }

    /// Stop job `number` and everything it started.
    pub fn kill(&self, number: u64) -> Result<String, String> {
        let job = self.job(number)?;
        let group = *job.group.lock().unwrap();
        match group {
            Some(pid) => {
                crate::process::signal_group(pid, libc::SIGKILL);
                Ok(format!("Stopped job {number} ({}).", job.command))
            }
            None => Ok(format!("Job {number} had already ended.")),
        }
    }

    fn job(&self, number: u64) -> Result<Arc<Job>, String> {
        self.started
            .lock()
            .unwrap()
            .get(&number)
            .cloned()
            .ok_or_else(|| format!("There is no job {number}. Bash answers with the number when it starts a command in the background."))
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        let jobs = self.started.lock().unwrap();
        let left = self.left.lock().unwrap();
        for group in jobs.values().map(|job| &job.group).chain(left.iter().map(AsRef::as_ref)) {
            if let Some(pid) = *group.lock().unwrap() {
                crate::process::signal_group(pid, libc::SIGKILL);
            }
        }
    }
}

/// Add what `pipe` prints to the job's output as it comes.
fn collect(mut pipe: impl AsyncRead + Unpin + Send + 'static, job: Arc<Job>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut buffer = vec![0u8; 8192];
        let mut decoder = Decoder::default();
        loop {
            let read = pipe.read(&mut buffer).await.unwrap_or(0);
            let text = if read == 0 { decoder.finish() } else { decoder.text(&buffer[..read]) };
            let mut state = job.state.lock().unwrap();
            state.output.push_str(&text);
            if state.output.len() > KEPT_OUTPUT {
                let mut cut = state.output.len() - KEPT_OUTPUT / 2;
                while !state.output.is_char_boundary(cut) {
                    cut += 1;
                }
                state.output.drain(..cut);
                state.read = state.read.saturating_sub(cut);
            }
            if read == 0 {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn until(jobs: &Jobs, number: u64, what: &str) -> String {
        let mut seen = String::new();
        for _ in 0..200 {
            seen.push_str(&jobs.output(number).unwrap());
            if seen.contains(what) {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{what} never came: {seen}");
    }

    /// The process id job `number` prints first.
    async fn printed_pid(jobs: &Jobs, number: u64) -> u32 {
        for _ in 0..200 {
            if let Some(pid) = jobs.output(number).unwrap().lines().find_map(|line| line.trim().parse().ok()) {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("job {number} printed no process id");
    }

    #[tokio::test]
    async fn a_background_command_answers_at_once_and_its_output_is_read_as_it_comes() {
        let jobs = Jobs::default();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let started = jobs.start(&std::env::temp_dir(), &env, None, "echo first; sleep 0.3; echo second >&2").unwrap();
        assert!(started.contains("job 1"), "{started}");
        until(&jobs, 1, "first").await;
        let rest = until(&jobs, 1, "exit code 0").await;
        assert!(rest.contains("second") && !rest.contains("first"), "only what's new: {rest}");
        assert!(jobs.output(1).unwrap().starts_with("(no new output)"));
        assert!(jobs.output(7).unwrap_err().contains("no job 7"));
    }

    #[tokio::test]
    async fn a_character_printed_in_two_pieces_reads_whole() {
        let jobs = Jobs::default();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        // 日 is E6 97 A5: its first byte, then the rest a moment later.
        jobs.start(&std::env::temp_dir(), &env, None, r"printf '\346'; sleep 0.3; printf '\227\245 done\n'").unwrap();
        let seen = until(&jobs, 1, "exit code 0").await;
        assert!(seen.contains("日 done") && !seen.contains('\u{fffd}'), "{seen}");
    }

    #[tokio::test]
    async fn killing_a_background_command_stops_what_it_started_too() {
        let jobs = Jobs::default();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        jobs.start(&std::env::temp_dir(), &env, None, "sleep 60 & echo $!; wait").unwrap();
        let sleeper = printed_pid(&jobs, 1).await;
        assert!(jobs.kill(1).unwrap().contains("Stopped job 1"));
        until(&jobs, 1, "stopped by a signal").await;
        for _ in 0..100 {
            if !crate::process::alive(sleeper) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the sleep it started still runs");
    }

    /// Waits until the process `pid` is gone.
    async fn gone(pid: u32) {
        for _ in 0..200 {
            if !crate::process::alive(pid) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{pid} still runs");
    }

    #[tokio::test]
    async fn what_a_background_command_left_running_is_told_of_and_stops_with_it() {
        let jobs = Jobs::default();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let leaves = "sleep 60 > /dev/null 2>&1 & echo $!";
        jobs.start(&std::env::temp_dir(), &env, None, leaves).unwrap();
        let server = printed_pid(&jobs, 1).await;
        until(&jobs, 1, "What it started still runs").await;
        assert!(crate::process::alive(server));
        assert!(jobs.kill(1).unwrap().contains("Stopped job 1"));
        gone(server).await;
        for _ in 0..200 {
            if jobs.kill(1).unwrap().contains("already ended") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(jobs.kill(1).unwrap().contains("already ended"), "its number is let go of");

        // Left alone, it goes with the agent's tools.
        jobs.start(&std::env::temp_dir(), &env, None, leaves).unwrap();
        let server = printed_pid(&jobs, 2).await;
        until(&jobs, 2, "What it started still runs").await;
        drop(jobs);
        gone(server).await;
    }

    #[tokio::test]
    async fn background_commands_stop_when_the_agents_tools_go_away() {
        let jobs = Jobs::default();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        jobs.start(&std::env::temp_dir(), &env, None, "echo $$; sleep 60").unwrap();
        let shell = printed_pid(&jobs, 1).await;
        drop(jobs);
        for _ in 0..100 {
            if !crate::process::alive(shell) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the job still runs");
    }
}

//! The built-in terminal: one login shell per agent, in its worktree, with the environment
//! its setup script and app get. The shell outlives the panel that shows it: what it
//! printed lately is kept, so a reopened panel or a reloaded window shows it again.

use super::{AgentManager, new_token};
use crate::pty::{self, Pty, Utf8Stream};
use serde::Serialize;
use serde_json::json;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

/// How much of a terminal's output is kept for showing again.
const HISTORY_BYTES: usize = 256 * 1024;

pub(super) struct Terminal {
    pty: Pty,
    /// What the user typed, for the thread that writes it to the terminal. Writing can block
    /// while the shell doesn't read, so it never happens under the `terminals` lock.
    typed: mpsc::Sender<Vec<u8>>,
    pid: u32,
    token: u64,
    history: String,
}

/// The "terminal-output" event: text an agent's shell wrote to its terminal.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TerminalOutput<'a> {
    pub agent_id: &'a str,
    pub data: &'a str,
}

/// The "terminal-exited" event: an agent's shell ended.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TerminalExited<'a> {
    pub agent_id: &'a str,
}

/// Add `text` to `history`, dropping the oldest output beyond `limit` bytes. What's kept
/// starts at a line, so it doesn't open in the middle of an escape sequence.
fn remember(history: &mut String, text: &str, limit: usize) {
    history.push_str(text);
    if history.len() <= limit {
        return;
    }
    let mut start = history.len() - limit;
    while !history.is_char_boundary(start) {
        start += 1;
    }
    let cut = history[start..].find('\n').map_or(start, |line| start + line + 1);
    history.drain(..cut);
}

impl AgentManager {
    /// Open the agent's terminal, starting its shell unless it runs already. Returns what
    /// the shell printed lately, to show again.
    pub fn open_terminal(self: &Arc<Self>, id: &str, cols: u16, rows: u16) -> Result<String, String> {
        let (worktree, base_commit) = self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.base_commit.clone()))?;
        if self.is_archived(id) {
            return Err(super::ARCHIVED.into());
        }
        if base_commit.is_empty() {
            return Err("The agent's worktree isn't ready yet. Open the terminal once it is.".into());
        }
        if let Some(terminal) = self.terminals.lock().unwrap().get(id) {
            terminal.pty.resize(cols, rows)?;
            return Ok(terminal.history.clone());
        }
        let mut env = self.script_env(id)?;
        let shell = env.iter().find(|(key, _)| key == "SHELL").map(|(_, shell)| PathBuf::from(shell)).filter(|shell| shell.is_absolute()).unwrap_or_else(|| "/bin/zsh".into());
        let mut set = |key: &str, value: &str| {
            env.retain(|(k, _)| k != key);
            env.push((key.to_string(), value.to_string()));
        };
        set("TERM", "xterm-256color");
        set("COLORTERM", "truecolor");
        set("TERM_PROGRAM", "Vixen");
        set("PWD", &worktree.display().to_string());
        if !env.iter().any(|(key, _)| ["LANG", "LC_ALL", "LC_CTYPE"].contains(&key.as_str())) {
            env.push(("LANG".into(), "en_US.UTF-8".into()));
        }

        let (args, note) = self.terminal_shell(&shell, &mut env);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let spawned = pty::spawn(&shell, &args, &worktree, &env, cols, rows)?;
        let pid = spawned.child.id();
        let token = new_token();
        let mut child = spawned.child;
        let mut writer = spawned.pty.try_clone()?;
        let (typed, typing) = mpsc::channel::<Vec<u8>>();
        {
            let mut terminals = self.terminals.lock().unwrap();
            if let Some(running) = terminals.get(id) {
                // Opened twice at once: keep the first shell, and reap this one once it's gone.
                crate::process::signal_group(pid, libc::SIGHUP);
                std::thread::spawn(move || child.wait());
                return Ok(running.history.clone());
            }
            terminals.insert(id.to_string(), Terminal { pty: spawned.pty, typed, pid, token, history: note.to_string() });
        }
        // Ends when the terminal is dropped, or the shell stops taking input for good.
        std::thread::spawn(move || {
            for data in typing {
                if writer.write(&data).is_err() {
                    break;
                }
            }
        });

        let manager = self.clone();
        let agent = id.to_string();
        let mut output = spawned.output;
        std::thread::spawn(move || {
            let mut stream = Utf8Stream::default();
            let mut buffer = vec![0u8; 64 * 1024];
            // Reading fails once the shell and everything it started have closed the terminal.
            while let Ok(read) = output.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                let text = stream.push(&buffer[..read]);
                if text.is_empty() {
                    continue;
                }
                {
                    let mut terminals = manager.terminals.lock().unwrap();
                    let Some(terminal) = terminals.get_mut(&agent).filter(|terminal| terminal.token == token) else { break };
                    remember(&mut terminal.history, &text, HISTORY_BYTES);
                }
                manager.host.emit("terminal-output", json!(TerminalOutput { agent_id: &agent, data: &text }));
            }
        });

        let manager = self.clone();
        let agent = id.to_string();
        std::thread::spawn(move || {
            let _ = child.wait();
            let mut terminals = manager.terminals.lock().unwrap();
            if terminals.get(&agent).is_some_and(|terminal| terminal.token == token) {
                terminals.remove(&agent);
                drop(terminals);
                manager.host.emit("terminal-exited", json!(TerminalExited { agent_id: &agent }));
            }
        });
        Ok(note.to_string())
    }

    /// Type into the agent's terminal.
    pub fn write_terminal(&self, id: &str, data: &str) -> Result<(), String> {
        let ended = "This terminal's shell has ended. Open the terminal again to start a new one.";
        let terminals = self.terminals.lock().unwrap();
        let terminal = terminals.get(id).ok_or(ended)?;
        terminal.typed.send(data.as_bytes().to_vec()).map_err(|_| ended.to_string())
    }

    /// Tell the agent's shell its terminal's new size.
    pub fn resize_terminal(&self, id: &str, cols: u16, rows: u16) -> Result<(), String> {
        match self.terminals.lock().unwrap().get(id) {
            Some(terminal) => terminal.pty.resize(cols, rows),
            None => Ok(()),
        }
    }

    /// End the agent's shell, and whatever it started.
    pub fn close_terminal(&self, id: &str) {
        let pid = self.terminals.lock().unwrap().get(id).map(|terminal| terminal.pid);
        if let Some(pid) = pid {
            // A hang-up is what closing a terminal window sends: shells pass it on to their jobs.
            crate::process::signal_group(pid, libc::SIGHUP);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_output_is_dropped_from_the_start_of_a_line() {
        let mut history = String::new();
        remember(&mut history, "first line\nsecond line\n", 64);
        assert_eq!(history, "first line\nsecond line\n");
        remember(&mut history, "third\n", 20);
        assert_eq!(history, "second line\nthird\n", "the cut skips to the next whole line");
        remember(&mut history, "éééé", 5);
        assert_eq!(history, "éé", "without a line to start at, it cuts between characters");
    }
}

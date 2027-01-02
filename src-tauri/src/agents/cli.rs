//! Agents in a coding CLI other than Claude Code: OpenAI's Codex or Google's Gemini CLI. The
//! CLI speaks JSON-RPC over its stdin and stdout; its own module (`codex.rs`, `gemini.rs`)
//! turns what Vixen tells the agent into requests, and what the CLI says into the same events Claude Code's stream gives,
//! so the conversation, permission cards and turns work as they do for every agent. This
//! module finds the CLI, runs it in its own process group and carries the messages.

use super::{AgentManager, Running, STDERR_LINES, forget_process, new_token, remember_process, shell_env};
use crate::agents::stream::{Entry, Event, Tokens};
use crate::engine::Input;
use crate::engine::plan::EXIT_PLAN;
use serde_json::Value;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// One CLI's protocol. Everything else about running a CLI is the same for each.
pub(super) trait Protocol: Send + 'static {
    /// What to send once the program runs: its handshake.
    fn open(&mut self) -> Vec<Value>;
    /// Take something Vixen tells the agent, a message, an answer or a stop: what to send for it,
    /// and what happened.
    fn input(&mut self, input: Input) -> Reply;
    /// Take a message the program sent: what to send back, and what happened.
    fn read(&mut self, message: &Value) -> Reply;
}

/// Why a turn couldn't go on, saying so too when messages the user sent during it are lost with it.
pub(super) fn with_dropped(text: String, dropped: usize) -> String {
    match dropped {
        0 => text,
        1 => format!("{text}\n\nThe message you sent while it worked wasn't passed on. Send it again."),
        n => format!("{text}\n\nThe {n} messages you sent while it worked weren't passed on. Send them again."),
    }
}

/// What a message from the CLI leads to.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Reply {
    /// Messages to send the CLI, such as the next request of the handshake.
    pub send: Vec<Value>,
    /// What happened, for the conversation.
    pub events: Vec<Event>,
    /// The program can't go on, as when it opened no conversation: it's stopped, so the next
    /// message starts it afresh.
    pub ends: bool,
}

/// What a turn stopped before the CLI began it says, and that it ended.
pub(super) fn stopped_before_start() -> Vec<Event> {
    vec![
        Event::Notice { text: "Stopped before it started.".into(), is_error: false },
        Event::TurnEnded { is_error: true, cost_usd: 0.0, tokens: Tokens::default(), duration_ms: 0, summary: String::new(), goes_on: false },
    ]
}

impl Reply {
    pub fn send(message: Value) -> Self {
        Self { send: vec![message], ..Self::default() }
    }

    pub fn events(events: Vec<Event>) -> Self {
        Self { events, ..Self::default() }
    }

    /// What happened as the program couldn't go on.
    pub fn ending(events: Vec<Event>) -> Self {
        Self { events, ends: true, ..Self::default() }
    }
}

/// How an agent reaches Vixen's own tools over MCP: the hub's address, the agent's token, and
/// the tools that may run without asking: those its permission mode allows and its project's
/// rules don't deny.
#[derive(Debug, Clone, PartialEq)]
pub struct McpAccess {
    pub url: String,
    pub token: String,
    pub allowed: Vec<String>,
}

/// A coding CLI Vixen can run agents in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cli {
    /// What the user calls it.
    pub name: &'static str,
    /// The program on the login shell's PATH.
    pub program: &'static str,
    /// How to install it, as a command for a terminal.
    pub install: &'static str,
    /// Its package on npm, which an npm install of it keeps under `lib/node_modules`.
    pub package: &'static str,
}

impl Cli {
    /// What an agent says when the CLI isn't on the login shell's PATH.
    pub fn missing(self) -> String {
        format!(
            "{name} isn't installed. Install it with `{install}`, then run `{program}` once in a terminal to sign in.",
            name = self.name,
            install = self.install,
            program = self.program
        )
    }
}

/// Anthropic's Claude Code. Agents find it through `AgentManager::claude_path`, which also
/// looks where its own installer puts it.
pub const CLAUDE: Cli = Cli { name: "Claude Code", program: "claude", install: "curl -fsSL https://claude.ai/install.sh | bash", package: "@anthropic-ai/claude-code" };

/// OpenAI's Codex CLI.
pub const CODEX: Cli = Cli { name: "Codex", program: "codex", install: "npm install -g @openai/codex", package: "@openai/codex" };

/// Google's Gemini CLI.
pub const GEMINI: Cli = Cli { name: "Gemini", program: "gemini", install: "npm install -g @google/gemini-cli", package: "@google/gemini-cli" };

/// What an agent in a coding CLI starts with.
pub(super) struct Setup {
    /// The CLI's own id for the conversation to go on with (a thread, a session).
    pub session: Option<String>,
    pub cwd: PathBuf,
    /// None is the CLI's own default.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Vixen's instructions for the agent.
    pub instructions: String,
    pub permission_mode: String,
    /// A reviewer: it looks and runs things, but changes no file.
    pub read_only: bool,
    /// Folders outside the worktree its commands may write: the repository's git folder.
    pub writable: Vec<PathBuf>,
    pub mcp: Option<McpAccess>,
    /// A fork's first start: `session` is its source's conversation, to copy as a new one cut
    /// where the fork was made.
    pub fork: Option<super::fork::SessionFork>,
    /// How many tokens the conversation may hold before it is summarized, where the CLI takes it.
    pub compact_at: u64,
    /// For a side conversation, the folder it reads.
    pub side: Option<PathBuf>,
    /// Where the files the user attaches are, for the agent to read and never to write.
    pub attachments: PathBuf,
}

/// The CLI to start, and what it starts with.
pub(super) struct Launching {
    pub cli: Cli,
    pub path: PathBuf,
    pub args: Vec<String>,
    /// Added to the login shell's environment.
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    /// The agent's permission mode: Vixen answers what the CLI asks by it.
    pub permission_mode: String,
    /// For a side conversation, the folder it reads.
    pub side: Option<PathBuf>,
    /// Keeps the CLI from updating until the process ends.
    pub lease: super::cli_updates::Lease,
}

impl AgentManager {
    /// Where the login shell finds `program`, once it has been read; None if it isn't there.
    pub fn cli_path(&self, program: &str) -> Option<PathBuf> {
        let launch = self.launch.get()?;
        shell_env::find_executable(program, &launch.env, &[])
    }

    /// Run the agent in a coding CLI that speaks `protocol`.
    pub(super) fn start_cli(self: &Arc<Self>, id: &str, launching: Launching, protocol: Box<dyn Protocol>) -> Result<(), String> {
        let launch = self.launch.wait();
        // Its commands run in the worktree, with the versions the project uses there.
        let project = self.project(&self.with_agent(id, |saved| saved.agent.project_id.clone())?)?;
        let folder = launching.side.as_deref().unwrap_or(&launching.cwd);
        let env = self.language_env(&project, folder, super::side::environment(&launch.env, launching.side.is_some()))?;
        let mut child = super::languages::cli_command(&launching.path, &launch.env, &env)
            .args(&launching.args)
            .current_dir(&launching.cwd)
            .env_clear()
            .envs(env)
            .envs(self.env_beside_git(id))
            .envs(self.certificate_variables(id, &launch.env))
            .envs(launching.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Couldn't start {} ({}): {e}", launching.cli.name, launching.path.display()))?;

        let pid = child.id().unwrap_or_default();
        remember_process(&self.data_dir, id, pid);
        let stdin = child.stdin.take().ok_or("No stdin")?;
        let stdout = child.stdout.take().ok_or("No stdout")?;
        let stderr = child.stderr.take().ok_or("No stderr")?;

        let outbox = write_lines(stdin);
        let protocol = Arc::new(Mutex::new(protocol));
        for message in protocol.lock().unwrap().open() {
            let _ = outbox.send(message);
        }

        let (input, mut queue) = mpsc::unbounded_channel::<Input>();
        let (speaker, sender) = (protocol.clone(), outbox.clone());
        let (listener, listening) = (self.clone(), id.to_string());
        tauri::async_runtime::spawn(async move {
            while let Some(input) = queue.recv().await {
                let reply = speaker.lock().unwrap().input(input);
                for message in reply.send {
                    let _ = sender.send(message);
                }
                for event in reply.events {
                    listener.take_cli_event(&listening, event);
                }
            }
        });

        let stderr_tail = keep_tail(stderr);
        let token = new_token();
        // Vixen answers what the CLI asks by the agent's own permission mode, as it does for
        // Claude Code agents that ask it about everything.
        let planning = super::plan::Planner::for_cli(&launching.permission_mode);
        let running = Running {
            input,
            pid,
            token,
            abort: None,
            stale: false,
            vixen: None,
            mode_by_vixen: Some(launching.permission_mode),
            planning,
            side: launching.side,
            choice: self.with_agent(id, |saved| saved.agent.choice.clone())?,
            summarizing: false,
        };
        self.running.lock().unwrap().insert(id.to_string(), running);

        let manager = self.clone();
        let id = id.to_string();
        let lease = launching.lease;
        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            let mut ended = false;
            while let Ok(Some(line)) = lines.next_line().await {
                // Read on until it's gone, but nothing it still says counts.
                if ended {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
                let reply = protocol.lock().unwrap().read(&message);
                for message in reply.send {
                    let _ = outbox.send(message);
                }
                if reply.ends {
                    ended = true;
                    // Before its turn ends: from then on a message starts the CLI again.
                    manager.kill_run(&id, token);
                }
                for event in reply.events {
                    manager.take_cli_event(&id, event);
                }
            }
            let status = child.wait().await.ok();
            // The CLI may update again now its process has ended.
            drop(lease);
            forget_process(&manager.data_dir, &id, pid);
            // The stderr reader may still be draining.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let tail: Vec<String> = stderr_tail.lock().unwrap().iter().cloned().collect();
            manager.on_exit(&id, token, status.is_some_and(|status| status.success()), tail);
        });
        Ok(())
    }
}

impl AgentManager {
    /// Take what happened in a coding CLI. A plan handed over on the hub no longer reaches the
    /// agent once its turn has ended or the call has, as when the CLI stops waiting on it:
    /// the user's answer then goes as a new message. What else the turn asked can't be answered
    /// once it ended, stopped or not, so the agent ends Idle rather than waiting on the user.
    fn take_cli_event(&self, id: &str, event: Event) {
        let ends_plan_call = match &event {
            Event::TurnEnded { .. } => {
                self.expire_turns_permissions(id);
                self.say_limit_cant_apply(id);
                true
            }
            Event::ToolResult { tool_use_id, .. } => self.is_plan_call(id, tool_use_id),
            _ => false,
        };
        if ends_plan_call {
            self.forget_plans(id);
        }
        if let Event::ToolResult { tool_use_id, is_error: true, .. } = &event {
            self.forget_question_of(id, tool_use_id);
        }
        self.handle_event(id, event);
    }

    /// A coding CLI doesn't say what its turns cost, so a spending limit can't stop its agent:
    /// said once in its conversation, as Vixen's engine says it of a provider without prices.
    fn say_limit_cant_apply(&self, id: &str) {
        let Ok(choice) = self.with_agent(id, |saved| saved.agent.choice.clone()) else { return };
        let (name, total) = {
            let options = self.options_of(id);
            (options.runtime(choice.as_ref()).name(), options.total)
        };
        let text = if self.allowance(id).is_some() {
            format!("{name} doesn't say what its turns cost, so this agent's spending limit can't stop it. Agents on Claude Code, Anthropic or OpenRouter keep to their limit.")
        } else if total != super::spending::Limits::default() {
            format!("{name} doesn't say what its turns cost, so they don't count towards your daily or weekly limit.")
        } else {
            return;
        };
        let said = self.update(id, |saved| {
            let told = saved.transcript.entries.iter().any(|entry| matches!(entry, Entry::Notice { text: said, .. } if *said == text));
            (!told).then(|| saved.transcript.push(Entry::Notice { text, is_error: false }))
        });
        if let Ok(Some(index)) = said {
            self.emit_entry(id, index);
        }
    }

    /// Expire the permission cards agent `id`'s turn left unanswered, and show them so.
    fn expire_turns_permissions(&self, id: &str) {
        for index in self.update(id, |saved| saved.transcript.expire_permissions_but_plans()).unwrap_or_default() {
            self.emit_entry(id, index);
        }
    }

    /// Whether the agent's tool call `tool_use_id` is its `ExitPlanMode` on the hub.
    fn is_plan_call(&self, id: &str, tool_use_id: &str) -> bool {
        self.with_agent(id, |saved| {
            let call = saved.transcript.entries.iter().rfind(|entry| matches!(entry, Entry::Tool { id, .. } if id == tool_use_id));
            call.is_some_and(|entry| matches!(entry, Entry::Tool { name, .. } if name == EXIT_PLAN))
        })
        .unwrap_or(false)
    }
}

/// Write each message as a line of JSON to the program, in order, until it stops reading.
fn write_lines(mut stdin: tokio::process::ChildStdin) -> mpsc::UnboundedSender<Value> {
    let (outbox, mut messages) = mpsc::unbounded_channel::<Value>();
    tauri::async_runtime::spawn(async move {
        while let Some(message) = messages.recv().await {
            if stdin.write_all(format!("{message}\n").as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    outbox
}

/// The last lines the program wrote to stderr, to say why it stopped.
fn keep_tail(stderr: tokio::process::ChildStderr) -> Arc<Mutex<VecDeque<String>>> {
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let kept = tail.clone();
    tauri::async_runtime::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut tail = kept.lock().unwrap();
            tail.push_back(line);
            if tail.len() > STDERR_LINES {
                tail.pop_front();
            }
        }
    });
    tail
}

/// The git folder a worktree's commits and index live in: the repository's own `.git`, which
/// a sandbox that keeps writes inside the worktree must let it write too.
pub(super) fn git_folder(worktree: &Path) -> Option<PathBuf> {
    super::git::run(worktree, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok().map(|path| PathBuf::from(path.trim())).filter(|path| path.is_absolute())
}

/// A JSON-RPC id as the text Vixen keys a permission request by.
pub(super) fn id_text(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_string)
}

/// The answer to a request Vixen can't handle, so the CLI isn't left waiting.
pub(super) fn not_handled(id: &Value, method: &str) -> Value {
    serde_json::json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("Vixen doesn't handle {method}.") } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_cli_says_how_to_install_it_and_sign_in() {
        assert_eq!(CODEX.missing(), "Codex isn't installed. Install it with `npm install -g @openai/codex`, then run `codex` once in a terminal to sign in.");
        assert_eq!(GEMINI.missing(), "Gemini isn't installed. Install it with `npm install -g @google/gemini-cli`, then run `gemini` once in a terminal to sign in.");
    }

    #[test]
    fn request_ids_are_kept_as_text_whatever_their_type() {
        assert_eq!(id_text(&serde_json::json!(7)), "7");
        assert_eq!(id_text(&serde_json::json!("abc")), "abc");
    }
}

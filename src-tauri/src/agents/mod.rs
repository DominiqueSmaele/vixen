//! Claude Code agents: one per task, each in its own git worktree and branch,
//! driven headless over stream-json so Vixen can draw the conversation itself.

pub mod diff;
pub mod git;
pub mod setup;
pub mod shell_env;
pub mod stream;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use stream::{Entry, Event, Transcript};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

const BRANCH_PREFIX: &str = "vixen/";
const STDERR_LINES: usize = 30;

/// What the agent manager needs from the app around it; tests use a recorder.
pub trait Host: Send + Sync + 'static {
    fn emit(&self, event: &str, payload: Value);
    fn notify(&self, title: &str, body: &str);
    fn attention_changed(&self);
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub base_branch: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// Creating the worktree and copying dependencies.
    Preparing,
    /// A turn is in progress.
    Working,
    /// Waiting on a permission decision.
    NeedsYou,
    /// The turn ended; ready for review or a follow-up.
    Idle,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub branch: String,
    pub worktree: PathBuf,
    pub base_branch: String,
    /// Empty until the worktree exists.
    pub base_commit: String,
    pub session_id: Option<String>,
    pub status: AgentStatus,
    pub error: Option<String>,
    pub cost_usd: f64,
    /// Finished or asking for something since the user last looked.
    pub unseen: bool,
    pub created_at: DateTime<Local>,
    pub updated_at: DateTime<Local>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentView {
    #[serde(flatten)]
    pub agent: Agent,
    pub pending_permissions: usize,
    pub running: bool,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    agent: Agent,
    transcript: Transcript,
}

struct Running {
    input: mpsc::UnboundedSender<String>,
    pid: u32,
}

pub struct AgentManager {
    host: Arc<dyn Host>,
    data_dir: PathBuf,
    worktree_root: PathBuf,
    /// Filled in the background: reading the login shell takes about a second.
    launch: Arc<OnceLock<Launch>>,
    projects: Mutex<Vec<Project>>,
    agents: Mutex<HashMap<String, Saved>>,
    running: Mutex<HashMap<String, Running>>,
    options: Mutex<AgentOptions>,
}

/// Settings that apply each time Claude Code starts.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentOptions {
    /// None runs Claude Code's own default model.
    pub model: Option<String>,
    pub permission_mode: String,
    /// The user's own instructions, added to the system prompt.
    pub instructions: String,
}

impl Default for AgentOptions {
    fn default() -> Self {
        Self { model: None, permission_mode: "auto".into(), instructions: String::new() }
    }
}

/// How to start Claude Code: the binary and the environment it runs in.
pub struct Launch {
    pub claude: PathBuf,
    pub env: Vec<(String, String)>,
}

impl AgentManager {
    /// Load projects and agents saved in `data_dir`. Agents that were busy when
    /// Vixen quit come back idle: their conversation continues with `--resume`.
    pub fn new(host: Arc<dyn Host>, data_dir: PathBuf, worktree_root: PathBuf, launch: impl FnOnce() -> Launch + Send + 'static) -> Arc<Self> {
        let _ = std::fs::create_dir_all(data_dir.join("agents"));
        let projects = std::fs::read_to_string(data_dir.join("projects.json"))
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();

        let mut agents = HashMap::new();
        for entry in std::fs::read_dir(data_dir.join("agents")).into_iter().flatten().flatten() {
            let Some(mut saved) = std::fs::read_to_string(entry.path()).ok().and_then(|json| serde_json::from_str::<Saved>(&json).ok()) else {
                continue;
            };
            saved.transcript.expire_permissions();
            match saved.agent.status {
                AgentStatus::Preparing => {
                    saved.agent.status = AgentStatus::Failed;
                    saved.agent.error = Some("Vixen closed before the worktree was ready. Discard this agent and start again.".into());
                }
                AgentStatus::Working | AgentStatus::NeedsYou => {
                    saved.agent.status = AgentStatus::Idle;
                    saved.transcript.push(Entry::Notice {
                        text: "Vixen was closed while this agent was working. Send a message to continue.".into(),
                        is_error: false,
                    });
                }
                AgentStatus::Idle | AgentStatus::Failed => {}
            }
            agents.insert(saved.agent.id.clone(), saved);
        }

        let launch_slot = Arc::new(OnceLock::new());
        let slot = launch_slot.clone();
        std::thread::spawn(move || {
            let _ = slot.set(launch());
        });

        Arc::new(Self {
            host,
            data_dir,
            worktree_root,
            launch: launch_slot,
            projects: Mutex::new(projects),
            agents: Mutex::new(agents),
            running: Mutex::new(HashMap::new()),
            options: Mutex::new(AgentOptions::default()),
        })
    }

    /// Used from the next time an agent's process starts; a running process keeps its settings.
    pub fn set_options(&self, options: AgentOptions) {
        *self.options.lock().unwrap() = options;
    }

    /// The Claude Code binary, once the login shell has been read.
    pub fn claude_path(&self) -> Option<PathBuf> {
        self.launch.get().map(|launch| launch.claude.clone())
    }

    pub fn worktree_root(&self) -> &Path {
        &self.worktree_root
    }

    // ---- Projects -------------------------------------------------------------

    pub fn projects(&self) -> Vec<Project> {
        self.projects.lock().unwrap().clone()
    }

    pub fn add_project(&self, path: &Path) -> Result<Project, String> {
        if !git::is_repository(path) {
            return Err(format!("{} isn't a git repository.", path.display()));
        }
        let path = PathBuf::from(git::run(path, &["rev-parse", "--show-toplevel"])?.trim());
        let mut projects = self.projects.lock().unwrap();
        if let Some(existing) = projects.iter().find(|project| project.path == path) {
            return Ok(existing.clone());
        }

        let project = Project {
            id: new_id(),
            name: path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into()),
            base_branch: git::current_branch(&path)?,
            path,
        };
        projects.push(project.clone());
        self.save_projects(&projects);
        Ok(project)
    }

    pub fn remove_project(&self, id: &str) -> Result<(), String> {
        if self.agents.lock().unwrap().values().any(|saved| saved.agent.project_id == id) {
            return Err("Merge or discard this project's agents first.".into());
        }
        let mut projects = self.projects.lock().unwrap();
        projects.retain(|project| project.id != id);
        self.save_projects(&projects);
        Ok(())
    }

    fn project(&self, id: &str) -> Result<Project, String> {
        self.projects.lock().unwrap().iter().find(|project| project.id == id).cloned().ok_or_else(|| "That project no longer exists.".to_string())
    }

    fn save_projects(&self, projects: &[Project]) {
        if let Ok(json) = serde_json::to_string_pretty(projects) {
            let _ = std::fs::write(self.data_dir.join("projects.json"), json);
        }
    }

    // ---- Agents ---------------------------------------------------------------

    pub fn views(&self) -> Vec<AgentView> {
        let agents = self.agents.lock().unwrap();
        let running = self.running.lock().unwrap();
        let mut views: Vec<AgentView> = agents.values().map(|saved| view(saved, running.contains_key(&saved.agent.id))).collect();
        views.sort_by(|a, b| a.agent.created_at.cmp(&b.agent.created_at));
        views
    }

    pub fn transcript(&self, id: &str) -> Result<Vec<Entry>, String> {
        self.with_agent(id, |saved| saved.transcript.entries.clone())
    }

    /// Agents that finished unseen or are waiting on a decision; shown as the menu-bar count.
    pub fn attention_count(&self) -> usize {
        self.agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.status == AgentStatus::NeedsYou || (saved.agent.unseen && saved.agent.status != AgentStatus::Working))
            .count()
    }

    /// Start a new agent on `prompt` in its own worktree. Returns at once; the
    /// worktree is prepared and Claude Code started in the background.
    pub fn create(self: &Arc<Self>, project_id: &str, prompt: &str) -> Result<AgentView, String> {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("Tell the agent what to do.".into());
        }
        let project = self.project(project_id)?;
        let title = title_from(prompt);
        let (branch, worktree) = self.free_branch(&project, &git::slugify(&title));
        let now = Local::now();

        let agent = Agent {
            id: new_id(),
            project_id: project.id.clone(),
            title,
            branch,
            worktree,
            base_branch: project.base_branch.clone(),
            base_commit: String::new(),
            session_id: None,
            status: AgentStatus::Preparing,
            error: None,
            cost_usd: 0.0,
            unseen: false,
            created_at: now,
            updated_at: now,
        };
        let id = agent.id.clone();
        let mut transcript = Transcript::default();
        transcript.push(Entry::User { text: prompt.to_string() });
        let saved = Saved { agent, transcript };
        self.persist(&saved);
        let created = view(&saved, false);
        self.agents.lock().unwrap().insert(id.clone(), saved);
        self.host.emit("agent-changed", json!(created));

        let manager = self.clone();
        let prompt = prompt.to_string();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = manager.prepare(&id, &project).await {
                manager.fail(&id, error);
                return;
            }
            if let Err(error) = manager.start_process(&id) {
                manager.fail(&id, error);
                return;
            }
            manager.write(&id, stream::user_message(&prompt));
        });

        Ok(created)
    }

    /// Send a follow-up. A stopped agent (after a restart, or a crash) is resumed first.
    pub fn send(self: &Arc<Self>, id: &str, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        let status = self.with_agent(id, |saved| saved.agent.status)?;
        if status == AgentStatus::Preparing {
            return Err("The agent is still being set up. Try again in a moment.".into());
        }

        let index = self.update(id, |saved| {
            saved.agent.status = AgentStatus::Working;
            saved.agent.error = None;
            saved.agent.unseen = false;
            saved.transcript.push(Entry::User { text: text.to_string() })
        })?;
        self.emit_entry(id, index);

        if !self.running.lock().unwrap().contains_key(id) {
            if let Err(error) = self.start_process(id) {
                self.fail(id, error.clone());
                return Err(error);
            }
        }
        self.write(id, stream::user_message(text));
        Ok(())
    }

    pub fn answer_permission(&self, id: &str, request_id: &str, allow: bool) -> Result<(), String> {
        let (index, input) = self.update(id, |saved| {
            let decided = saved.transcript.decide(request_id, allow);
            if decided.is_some() && saved.transcript.pending_permissions() == 0 {
                saved.agent.status = AgentStatus::Working;
            }
            decided
        })?
        .ok_or("That request was already answered.")?;

        self.emit_entry(id, index);
        self.write(id, stream::permission_response(request_id, allow, &input));
        Ok(())
    }

    /// Interrupt the current turn; the agent stays available for follow-ups.
    pub fn stop(&self, id: &str) -> Result<(), String> {
        if !self.running.lock().unwrap().contains_key(id) {
            return Err("The agent isn't running.".into());
        }
        self.write(id, stream::interrupt_request(&new_id()));
        Ok(())
    }

    pub fn mark_seen(&self, id: &str) -> Result<(), String> {
        let changed = self.update(id, |saved| std::mem::replace(&mut saved.agent.unseen, false))?;
        if changed {
            self.host.attention_changed();
        }
        Ok(())
    }

    pub async fn diff(&self, id: &str) -> Result<Vec<diff::FileDiff>, String> {
        let (worktree, base) = self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.base_commit.clone()))?;
        if base.is_empty() {
            return Ok(Vec::new());
        }
        let raw = tokio::task::spawn_blocking(move || git::diff(&worktree, &base)).await.map_err(|e| e.to_string())??;
        Ok(diff::parse(&raw))
    }

    /// Commit everything, put it on top of the base branch, push, and clean up.
    pub async fn merge(&self, id: &str, message: &str) -> Result<String, String> {
        let message = message.trim();
        if message.is_empty() {
            return Err("Write a commit message.".into());
        }
        let (agent, project) = self.finishable(id)?;
        self.kill(id);

        let message = message.to_string();
        let repo = project.path.clone();
        let outcome = tokio::task::spawn_blocking(move || -> Result<String, String> {
            git::commit_all(&agent.worktree, &message)?;
            git::merge(&repo, &agent.worktree, &agent.branch, &agent.base_branch)?;
            let pushed = if git::has_remote(&repo) {
                match git::push(&repo, &agent.base_branch) {
                    Ok(()) => format!("Merged into {} and pushed.", agent.base_branch),
                    Err(error) => format!("Merged into {}, but the push failed: {error}", agent.base_branch),
                }
            } else {
                format!("Merged into {}. There's no remote to push to.", agent.base_branch)
            };
            git::remove_worktree(&repo, &agent.worktree, &agent.branch)?;
            Ok(pushed)
        })
        .await
        .map_err(|e| e.to_string())?;

        match outcome {
            Ok(summary) => {
                self.forget(id);
                Ok(summary)
            }
            Err(error) => {
                let index = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: format!("Merge failed: {error}"), is_error: true }))?;
                self.emit_entry(id, index);
                Err(error)
            }
        }
    }

    /// Throw the agent's work away: process, worktree and branch.
    pub async fn discard(&self, id: &str) -> Result<(), String> {
        let agent = self.with_agent(id, |saved| saved.agent.clone())?;
        let repo = self.project(&agent.project_id).map(|project| project.path).ok();
        self.kill(id);
        if let Some(repo) = repo {
            tokio::task::spawn_blocking(move || git::remove_worktree(&repo, &agent.worktree, &agent.branch)).await.map_err(|e| e.to_string())??;
        }
        self.forget(id);
        Ok(())
    }

    pub fn worktree_of(&self, id: &str) -> Result<PathBuf, String> {
        self.with_agent(id, |saved| saved.agent.worktree.clone())
    }

    /// Stop every agent process; used when Vixen quits.
    pub fn stop_all(&self) {
        let ids: Vec<String> = self.running.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.kill(&id);
        }
    }

    // ---- Internals ------------------------------------------------------------

    fn finishable(&self, id: &str) -> Result<(Agent, Project), String> {
        let agent = self.with_agent(id, |saved| saved.agent.clone())?;
        match agent.status {
            AgentStatus::Preparing => Err("The agent is still being set up.".into()),
            AgentStatus::Working | AgentStatus::NeedsYou => Err("The agent is still working. Wait for it to finish, or stop it first.".into()),
            _ if agent.base_commit.is_empty() => Err("This agent has no worktree to merge.".into()),
            _ => Ok((agent.clone(), self.project(&agent.project_id)?)),
        }
    }

    /// A branch name and folder not used by another agent or an existing branch.
    fn free_branch(&self, project: &Project, slug: &str) -> (String, PathBuf) {
        let taken: Vec<String> = self.agents.lock().unwrap().values().map(|saved| saved.agent.branch.clone()).collect();
        let folder = self.worktree_root.join(git::slugify(&project.name));
        (1..)
            .map(|n| if n == 1 { slug.to_string() } else { format!("{slug}-{n}") })
            .map(|name| (format!("{BRANCH_PREFIX}{name}"), folder.join(&name)))
            .find(|(branch, worktree)| {
                !taken.contains(branch) && !worktree.exists() && git::run(&project.path, &["rev-parse", "--verify", "--quiet", branch]).is_err()
            })
            .expect("an unused branch name")
    }

    async fn prepare(&self, id: &str, project: &Project) -> Result<(), String> {
        let (worktree, branch, base) = self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.branch.clone(), saved.agent.base_branch.clone()))?;
        let repo = project.path.clone();
        let (commit, copied) = tokio::task::spawn_blocking(move || -> Result<(String, Vec<String>), String> {
            let commit = git::create_worktree(&repo, &worktree, &branch, &base)?;
            let copied = setup::prepare(&repo, &worktree)?;
            Ok((commit, copied))
        })
        .await
        .map_err(|e| e.to_string())??;

        let index = self.update(id, |saved| {
            // The agent reports resolved paths (/private/var, not /var); match them in summaries.
            if let Ok(resolved) = std::fs::canonicalize(&saved.agent.worktree) {
                saved.agent.worktree = resolved;
            }
            saved.agent.base_commit = commit;
            saved.agent.status = AgentStatus::Working;
            let copied = if copied.is_empty() { String::new() } else { format!(" Copied {} from the project.", copied.join(", ")) };
            saved.transcript.push(Entry::Notice {
                text: format!("Working on branch {} in its own worktree.{copied}", saved.agent.branch),
                is_error: false,
            })
        })?;
        self.emit_entry(id, index);
        Ok(())
    }

    fn start_process(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let (worktree, session_id, branch, base) = self.with_agent(id, |saved| {
            (saved.agent.worktree.clone(), saved.agent.session_id.clone(), saved.agent.branch.clone(), saved.agent.base_branch.clone())
        })?;

        let options = self.options.lock().unwrap().clone();
        let launch = self.launch.wait();
        let mut command = Command::new(&launch.claude);
        command
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .args(["--permission-mode", &options.permission_mode, "--permission-prompt-tool", "stdio"])
            .args(["--append-system-prompt", &system_prompt(&worktree, &branch, &base, &options.instructions)]);
        if let Some(model) = &options.model {
            command.args(["--model", model]);
        }
        if let Some(session_id) = &session_id {
            command.args(["--resume", session_id]);
        }
        let mut child = command
            .current_dir(&worktree)
            .env_clear()
            .envs(launch.env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Couldn't start Claude Code ({}): {e}", launch.claude.display()))?;

        let pid = child.id().unwrap_or_default();
        let mut stdin = child.stdin.take().ok_or("No stdin")?;
        let stdout = child.stdout.take().ok_or("No stdout")?;
        let stderr = child.stderr.take().ok_or("No stderr")?;

        let (input, mut queue) = mpsc::unbounded_channel::<String>();
        tauri::async_runtime::spawn(async move {
            while let Some(line) = queue.recv().await {
                if stdin.write_all(format!("{line}\n").as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
        let tail = stderr_tail.clone();
        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut tail = tail.lock().unwrap();
                tail.push_back(line);
                if tail.len() > STDERR_LINES {
                    tail.pop_front();
                }
            }
        });

        self.running.lock().unwrap().insert(id.to_string(), Running { input, pid });

        let manager = self.clone();
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                manager.handle_line(&id, &line);
            }
            let status = child.wait().await.ok();
            // The stderr reader may still be draining.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let tail: Vec<String> = stderr_tail.lock().unwrap().iter().cloned().collect();
            manager.on_exit(&id, pid, status.map(|status| status.success()).unwrap_or(false), tail);
        });

        Ok(())
    }

    fn handle_line(&self, id: &str, line: &str) {
        for event in stream::parse_line(line) {
            let mut notification = None;
            let outcome = self.update(id, |saved| {
                let before = saved.agent.status;
                let worktree = saved.agent.worktree.to_string_lossy().into_owned();
                let index = saved.transcript.apply(&event, &worktree);
                match &event {
                    Event::Init { session_id } => saved.agent.session_id = Some(session_id.clone()),
                    Event::PermissionRequest { tool_name, .. } => {
                        saved.agent.status = AgentStatus::NeedsYou;
                        saved.agent.unseen = true;
                        notification = Some((format!("{} needs you", saved.agent.title), format!("Allow {tool_name}?")));
                    }
                    Event::TurnEnded { is_error, cost_usd, .. } => {
                        saved.agent.cost_usd += cost_usd;
                        saved.agent.unseen = true;
                        saved.agent.status = if saved.transcript.pending_permissions() > 0 { AgentStatus::NeedsYou } else { AgentStatus::Idle };
                        let body = if *is_error { "Stopped with an error." } else { "Finished. Ready for review." };
                        notification = Some((saved.agent.title.clone(), body.to_string()));
                    }
                    Event::Text(_) | Event::ToolUse { .. } | Event::ToolResult { .. } => {
                        if saved.agent.status == AgentStatus::Idle {
                            saved.agent.status = AgentStatus::Working;
                        }
                    }
                }
                (index, before != saved.agent.status)
            });

            let Ok((index, status_changed)) = outcome else { return };
            if let Some(index) = index {
                self.emit_entry(id, index);
            }
            if status_changed || notification.is_some() {
                self.emit_agent(id);
                self.host.attention_changed();
            }
            if let Some((title, body)) = notification {
                self.host.notify(&title, &body);
            }
        }
    }

    fn on_exit(&self, id: &str, pid: u32, success: bool, stderr: Vec<String>) {
        {
            let mut running = self.running.lock().unwrap();
            // A newer process may already have replaced this one.
            if running.get(id).map(|process| process.pid) == Some(pid) {
                running.remove(id);
            }
        }
        let busy = self
            .update(id, |saved| {
                saved.transcript.expire_permissions();
                matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou)
            })
            .unwrap_or(false);

        if busy {
            let detail = stderr.join("\n");
            let reason = if success { "Claude Code stopped before finishing.".to_string() } else { "Claude Code exited unexpectedly.".to_string() };
            self.fail(id, if detail.trim().is_empty() { reason } else { format!("{reason}\n\n{detail}") });
        } else {
            self.emit_agent(id);
        }
    }

    fn fail(&self, id: &str, error: String) {
        let index = self.update(id, |saved| {
            saved.agent.status = AgentStatus::Failed;
            saved.agent.error = Some(error.clone());
            saved.agent.unseen = true;
            saved.transcript.push(Entry::Notice { text: error.clone(), is_error: true })
        });
        if let Ok(index) = index {
            self.emit_entry(id, index);
            self.emit_agent(id);
            self.host.attention_changed();
            if let Ok(title) = self.with_agent(id, |saved| saved.agent.title.clone()) {
                self.host.notify(&title, "The agent failed.");
            }
        }
    }

    fn write(&self, id: &str, line: String) {
        if let Some(process) = self.running.lock().unwrap().get(id) {
            let _ = process.input.send(line);
        }
    }

    fn kill(&self, id: &str) {
        if let Some(process) = self.running.lock().unwrap().remove(id) {
            if process.pid > 0 {
                unsafe {
                    libc::killpg(process.pid as i32, libc::SIGTERM);
                }
            }
        }
    }

    fn forget(&self, id: &str) {
        self.agents.lock().unwrap().remove(id);
        let _ = std::fs::remove_file(self.agent_file(id));
        self.host.emit("agent-removed", json!({ "id": id }));
        self.host.attention_changed();
    }

    fn with_agent<T>(&self, id: &str, read: impl FnOnce(&Saved) -> T) -> Result<T, String> {
        self.agents.lock().unwrap().get(id).map(read).ok_or_else(|| "That agent no longer exists.".to_string())
    }

    /// Change an agent and save it.
    fn update<T>(&self, id: &str, change: impl FnOnce(&mut Saved) -> T) -> Result<T, String> {
        let mut agents = self.agents.lock().unwrap();
        let saved = agents.get_mut(id).ok_or_else(|| "That agent no longer exists.".to_string())?;
        let result = change(saved);
        saved.agent.updated_at = Local::now();
        self.persist(saved);
        Ok(result)
    }

    fn persist(&self, saved: &Saved) {
        if let Ok(json) = serde_json::to_string(saved) {
            let _ = std::fs::write(self.agent_file(&saved.agent.id), json);
        }
    }

    fn agent_file(&self, id: &str) -> PathBuf {
        self.data_dir.join("agents").join(format!("{id}.json"))
    }

    fn emit_entry(&self, id: &str, index: usize) {
        if let Ok(Some(entry)) = self.with_agent(id, |saved| saved.transcript.entries.get(index).cloned()) {
            self.host.emit("agent-entry", json!({ "agent_id": id, "index": index, "entry": entry }));
        }
    }

    fn emit_agent(&self, id: &str) {
        let running = self.running.lock().unwrap().contains_key(id);
        if let Ok(view) = self.with_agent(id, |saved| view(saved, running)) {
            self.host.emit("agent-changed", json!(view));
        }
    }
}

fn view(saved: &Saved, running: bool) -> AgentView {
    AgentView {
        agent: saved.agent.clone(),
        pending_permissions: saved.transcript.pending_permissions(),
        running,
    }
}

fn system_prompt(worktree: &Path, branch: &str, base: &str, instructions: &str) -> String {
    let mut prompt = format!(
        "You are running inside Vixen, in a dedicated git worktree at {} on branch `{branch}`, branched from `{base}`. \
         The user reviews your diff in Vixen, which then commits, merges into `{base}` and pushes. \
         Don't switch branches, merge into `{base}` or push yourself unless the user explicitly asks.",
        worktree.display()
    );
    if !instructions.trim().is_empty() {
        prompt.push_str("\n\nThe user's own instructions for every task:\n");
        prompt.push_str(instructions.trim());
    }
    prompt
}

/// The first line of a prompt, cut at a word boundary: what the sidebar shows.
pub fn title_from(prompt: &str) -> String {
    const MAX: usize = 60;
    let line = prompt.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("New task");
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    let cut: String = line.chars().take(MAX).collect();
    let cut = cut.rsplit_once(' ').map(|(head, _)| head).filter(|head| head.len() > MAX / 2).unwrap_or(&cut);
    format!("{}…", cut.trim_end_matches([',', '.', ';', ':', ' ']))
}

fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    format!("{nanos:x}{:x}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests;

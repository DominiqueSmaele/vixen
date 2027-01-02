//! Agents' apps: starting, stopping and previewing each in its own worktree, on its own port, and
//! the environment they and the project's scripts run with. The apps in projects' own checkouts
//! (`project_app`) run and stop here too.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::stream::Entry;
use super::{ARCHIVED, AgentManager, DEV_LOG_LINES, DEV_START_TIMEOUT, DevServer, DevServerLog, DevServerView, Role, app_address, branches, environment, new_token, project_app};
use serde_json::json;
use tokio::process::Command;

/// How long an app gets to stop on its own before it's killed.
const STOP_GRACE: Duration = Duration::from_secs(3);
/// How often Vixen looks whether an app is gone.
const GROUP_POLL: Duration = Duration::from_millis(50);
/// How long the last lines of an app that ended may take to arrive.
const LAST_OUTPUT: Duration = Duration::from_secs(1);

impl AgentManager {
    /// The agent's app: whether it runs, where, and its recent output.
    pub fn dev_server(&self, id: &str) -> Result<DevServerView, String> {
        let (worktree, env, project_id) = self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.env.clone(), saved.agent.project_id.clone()))?;
        let own = self.project(&project_id).map(|project| project.settings.dev_command).unwrap_or_default();
        // On its own line: inside the view, the lock would still be held when the logs take it.
        let told = self.dev.lock().unwrap().get(id).map(|server| server.url.clone());
        Ok(DevServerView {
            running: told.is_some(),
            needs_restart: told.is_some() && told != env.url(),
            url: env.url(),
            command: environment::dev_command(&own, &worktree),
            logs: self.app_logs(id),
        })
    }

    /// What the app under `key` printed: in its run now, or else in its last one.
    pub(super) fn app_logs(&self, key: &str) -> Vec<String> {
        let dev = self.dev.lock().unwrap();
        dev.get(key).map_or_else(|| self.dev_logs.lock().unwrap().get(key).cloned().unwrap_or_default(), |server| server.logs.clone()).into()
    }

    /// Start the agent's app and wait until it answers. Returns its address.
    pub async fn preview(self: &Arc<Self>, id: &str) -> Result<String, String> {
        // One that was stopped just now may still answer on this port.
        self.dev_server_gone(id).await;
        let port = self.with_agent(id, |saved| saved.agent.env.port)?;
        // Another program took the port while the app was stopped: its pages aren't the task's.
        let runs = self.dev.lock().unwrap().contains_key(id);
        if let Some(port) = port.filter(|_| !runs)
            && tokio::task::spawn_blocking(move || environment::answers_on(port)).await.unwrap_or(false)
        {
            return Err(format!("Something else already answers on port {port}, which this task's app uses. Stop that program, then start the app again."));
        }
        let url = self.start_dev_server(id)?;
        let port = port.ok_or("This agent has no port for its app.")?;
        let started = std::time::Instant::now();
        while started.elapsed() < DEV_START_TIMEOUT {
            if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                return Ok(url);
            }
            if !self.dev.lock().unwrap().contains_key(id) {
                let logs = self.dev_server(id).map(|view| view.logs).unwrap_or_default();
                let tail = logs.iter().rev().take(5).rev().cloned().collect::<Vec<_>>().join("\n");
                return Err(if tail.is_empty() { "The app stopped before it was ready.".into() } else { format!("The app stopped before it was ready:\n{tail}") });
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(format!("The app didn't start listening on port {port} within a minute. Check its output."))
    }

    /// Start the agent's app in its worktree, unless it runs already. Returns its address.
    /// Started on purpose, it's no longer one the user stopped.
    pub fn start_dev_server(self: &Arc<Self>, id: &str) -> Result<String, String> {
        self.dev_stopped.lock().unwrap().remove(id);
        self.spawn_dev_server(id)
    }

    /// Start the task's app when auto-start is on for its project, and it can run: its
    /// worktree is ready, it has a port and a dev command, and the user didn't stop it. Called
    /// when its worktree is ready and when the user opens the task. Turning auto-start off
    /// never stops an app that runs.
    pub fn auto_start_dev_server(self: &Arc<Self>, id: &str) {
        let Ok((project_id, worktree, ready, has_port)) =
            self.with_agent(id, |saved| (saved.agent.project_id.clone(), saved.agent.worktree.clone(), !saved.agent.base_commit.is_empty(), saved.agent.env.port.is_some()))
        else {
            return;
        };
        let Ok(project) = self.project(&project_id) else { return };
        let everywhere = self.options.lock().unwrap().auto_start_dev_servers;
        if !project.settings.auto_start_dev_server.unwrap_or(everywhere)
            || !ready
            || !has_port
            || self.is_archived(id)
            || self.is_on_hold(id)
            || self.dev_stopped.lock().unwrap().contains(id)
            || environment::dev_command(&project.settings.dev_command, &worktree).is_none()
        {
            return;
        }
        if let Err(error) = self.spawn_dev_server(id)
            && let Ok(index) = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: format!("Couldn't start the app by itself: {error}"), is_error: true }))
        {
            self.emit_entry(id, index);
        }
        // Put on hold as it started: of the two, one sees the other.
        if self.is_on_hold(id) {
            self.stop_dev_server(id);
        }
    }

    /// The user stopped the task's app: auto-start leaves it stopped until it's started again.
    pub fn stop_dev_server_for_user(&self, id: &str) {
        self.dev_stopped.lock().unwrap().insert(id.to_string());
        self.stop_dev_server(id);
    }

    pub(super) fn spawn_dev_server(self: &Arc<Self>, id: &str) -> Result<String, String> {
        let (worktree, env, project_id, base_commit) =
            self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.env.clone(), saved.agent.project_id.clone(), saved.agent.base_commit.clone()))?;
        if self.is_archived(id) {
            return Err(ARCHIVED.into());
        }
        if base_commit.is_empty() {
            return Err("The agent's worktree isn't ready yet.".into());
        }
        let mut url = env.url().ok_or("This agent has no port for its app.")?;
        if self.dev.lock().unwrap().contains_key(id) {
            return Ok(url);
        }
        let project = self.project(&project_id)?;
        let command =
            environment::dev_command(&project.settings.dev_command, &worktree).ok_or("Vixen can't tell how to run this app. Set a dev command in the project's settings.")?;
        let mut variables = self.script_env(id)?;
        // The address it's told, which may have changed just now: whether it needs a restart is told by it.
        if let Some((_, told)) = variables.iter().find(|(key, _)| key == "VIXEN_URL") {
            url.clone_from(told);
        }
        let mut logs = VecDeque::from([format!("$ {command}")]);
        self.add_reporter(id, &mut variables, &mut logs);
        self.run_app(id, &command, &worktree, &url, variables, logs)?;
        Ok(url)
    }

    /// Have the app under `key` report its requests, while runtime context is on. Without its
    /// reporter the app still starts; its output says why requests aren't recorded.
    pub(super) fn add_reporter(&self, key: &str, variables: &mut Vec<(String, String)>, logs: &mut VecDeque<String>) {
        match self.runtime_env(key, variables) {
            Ok(added) => {
                for (name, value) in added {
                    variables.retain(|(known, _)| *known != name);
                    variables.push((name, value));
                }
            }
            Err(error) => logs.push_back(format!("[Vixen] Runtime context won't record this app's requests: {error}")),
        }
    }

    /// Run `command` in `folder` as the app under `id`: a task's id, or a project's key. `url` is
    /// the address it's told. Returns the token of this run, or None when it runs already.
    pub(super) fn run_app(
        self: &Arc<Self>,
        id: &str,
        command: &str,
        folder: &Path,
        url: &str,
        variables: Vec<(String, String)>,
        mut logs: VecDeque<String>,
    ) -> Result<Option<u64>, String> {
        if url.starts_with("https://") {
            logs.push_back("[Vixen] If its links come out as http, set the app to trust the proxy at 127.0.0.1.".into());
        }
        // Looked at again and filled in under one lock, so two starts at once (opening the task
        // while its worktree gets ready, say) never run the app twice on its one port.
        let mut dev = self.dev.lock().unwrap();
        if dev.contains_key(id) {
            return Ok(None);
        }
        // Under the lock too: quitting ends the apps it finds after it says so, and this isn't one.
        if self.quitting.load(Ordering::SeqCst) {
            return Err("Vixen is quitting.".into());
        }
        // Started again before the last one is done stopping, it can't wait: that one has its port.
        let ending = self.dev_ending.lock().unwrap().get(id).cloned().unwrap_or_default();
        crate::process::end_groups(&ending, Duration::ZERO);
        let mut child = Command::new("/bin/bash")
            .args(["-c", command])
            .current_dir(folder)
            .env_clear()
            .envs(variables)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Couldn't start the app: {e}"))?;
        let pid = child.id().unwrap_or_default();
        let token = new_token();
        dev.insert(id.to_string(), DevServer { pid, token, url: url.to_string(), logs });
        drop(dev);
        let mut reading = Vec::new();
        for stream in [
            child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
            child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let manager = self.clone();
            let agent = id.to_string();
            reading.push(tauri::async_runtime::spawn(async move {
                crate::lines::each_line(stream, |line| {
                    manager.dev_log(&agent, token, line);
                    true
                })
                .await;
            }));
        }
        let manager = self.clone();
        let agent = id.to_string();
        tauri::async_runtime::spawn(async move {
            let status = child.wait().await.ok();
            // What it left running in the background is still the app, and can be stopped.
            while crate::process::group_alive(pid) {
                tokio::time::sleep(GROUP_POLL).await;
            }
            for reading in reading {
                let _ = tokio::time::timeout(LAST_OUTPUT, reading).await;
            }
            let code = status.and_then(|status| status.code()).map(|code| format!(" (exit code {code})")).unwrap_or_default();
            manager.dev_log(&agent, token, format!("■ The app stopped{code}."));
            let ended = {
                let mut dev = manager.dev.lock().unwrap();
                let ended = if dev.get(&agent).is_some_and(|server| server.token == token) { dev.remove(&agent) } else { None };
                if let Some(server) = &ended {
                    manager.dev_logs.lock().unwrap().insert(agent.clone(), server.logs.clone());
                    if let Some(project) = project_app::project_of(&agent) {
                        manager.project_app_ended(project);
                    }
                }
                ended
            };
            if ended.is_some() {
                manager.tell_app(&agent);
                if let Some(project) = project_app::project_of(&agent) {
                    manager.start_again(project).await;
                }
            }
        });
        self.tell_app(id);
        Ok(Some(token))
    }

    /// The app under `key` started or ended: the screen shows it.
    fn tell_app(&self, key: &str) {
        if project_app::project_of(key).is_some() {
            self.tell_project_apps();
        } else {
            self.emit_agent(key);
        }
    }

    /// Stop the agent's app and everything it started. Returns at once: `dev_server_gone` waits.
    pub fn stop_dev_server(&self, id: &str) {
        let pid = {
            // Under one lock, so a start never finds it neither running nor stopping.
            let mut dev = self.dev.lock().unwrap();
            let Some(server) = dev.remove(id) else { return };
            self.dev_logs.lock().unwrap().insert(id.to_string(), server.logs);
            self.dev_ending.lock().unwrap().entry(id.to_string()).or_default().push(server.pid);
            server.pid
        };
        let (ending, id) = (self.dev_ending.clone(), id.to_string());
        self.tell_app(&id);
        std::thread::spawn(move || {
            crate::process::end_groups(&[pid], STOP_GRACE);
            let mut ending = ending.lock().unwrap();
            if let Some(pids) = ending.get_mut(&id) {
                pids.retain(|other| *other != pid);
                if pids.is_empty() {
                    ending.remove(&id);
                }
            }
        });
    }

    /// Take the agent's app off the ones that run, keeping its output to look at. The caller ends its process group.
    pub(super) fn take_dev_server(&self, id: &str) -> Option<u32> {
        let mut dev = self.dev.lock().unwrap();
        let server = dev.remove(id)?;
        self.dev_logs.lock().unwrap().insert(id.to_string(), server.logs);
        Some(server.pid)
    }

    /// Wait until an app `stop_dev_server` stopped is gone, before its worktree is or its port is used again.
    pub(super) async fn dev_server_gone(&self, id: &str) {
        while self.dev_ending.lock().unwrap().contains_key(id) {
            tokio::time::sleep(GROUP_POLL).await;
        }
    }

    pub(super) fn dev_log(&self, id: &str, token: u64, line: String) {
        {
            let mut dev = self.dev.lock().unwrap();
            let Some(server) = dev.get_mut(id).filter(|server| server.token == token) else { return };
            server.logs.push_back(line.clone());
            while server.logs.len() > DEV_LOG_LINES {
                server.logs.pop_front();
            }
        }
        self.host.emit("dev-server-log", json!(DevServerLog { agent_id: id, line: &line }));
    }

    /// What the agent's dev server gets so its app reports each request, while runtime context
    /// is on; nothing while it's off.
    pub(super) fn runtime_env(&self, id: &str, env: &[(String, String)]) -> Result<Vec<(String, String)>, String> {
        if !self.runtime_context_on() {
            return Ok(Vec::new());
        }
        let Some((url, token)) = self.tools.get().and_then(|tools| tools.runtime_reporter(id)) else { return Ok(Vec::new()) };
        crate::runtime_context::reporter_env(&self.runtime_context_dir(id), &url, &token, env)
    }

    /// Where the files that load the runtime reporter into the agent's app live.
    pub(super) fn runtime_context_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("runtime_context").join(id)
    }

    /// The environment setup scripts and the dev server run with: the login shell's, plus
    /// where the agent's app lives, with the project's own versions of its languages.
    pub(super) fn script_env(&self, id: &str) -> Result<Vec<(String, String)>, String> {
        let (agent, project) = self.with_agent(id, |saved| saved.agent.clone()).and_then(|agent| Ok((agent.clone(), self.project(&agent.project_id)?)))?;
        let mut env = self.launch.wait().env.clone();
        let slug = branches::slug(&agent.branch).to_string();
        let mut add = |key: &str, value: String| {
            env.retain(|(k, _)| k != key);
            env.push((key.to_string(), value));
        };
        if let Some(port) = agent.env.port {
            add("PORT", port.to_string());
            add("VIXEN_PORT", port.to_string());
            add("VIXEN_VITE_PORT", (port + app_address::SECOND_PORT).to_string());
        }
        if let Some(url) = agent.env.url() {
            add("VIXEN_URL", url);
        }
        if let Some(database) = &agent.env.database {
            add("VIXEN_DATABASE", database.name.clone());
        }
        add("VIXEN_AGENT", slug);
        add("VIXEN_BRANCH", agent.branch.clone());
        add("VIXEN_BASE_BRANCH", agent.base_branch.clone());
        add("VIXEN_PROJECT_PATH", project.path.display().to_string());
        add("VIXEN_WORKTREE", agent.worktree.display().to_string());
        for (key, value) in self.env_beside_git(id) {
            add(&key, value);
        }
        for (key, value) in self.certificate_variables(id, &env) {
            env.retain(|(known, _)| *known != key);
            env.push((key, value));
        }
        // What it asks for is in the project's own folder until the worktree is there.
        let folder = if agent.worktree.join(".git").exists() { &agent.worktree } else { &project.path };
        self.language_env(&project, folder, env)
    }

    /// What everything that runs in the worktree of agent `id` needs in its environment, as its `.env`
    /// is git's and can't hold it. Empty for one whose `.env` has it. A reviewer has its author's.
    pub(super) fn env_beside_git(&self, id: &str) -> Vec<(String, String)> {
        let Ok(agent) = self.agent(id) else { return Vec::new() };
        let owner = agent.parent_id.as_deref().filter(|_| agent.role == Role::Reviewer).and_then(|author| self.agent(author).ok()).unwrap_or(agent);
        if !owner.env.env_in_git {
            return Vec::new();
        }
        let webhooks = owner.env.port.and_then(|_| self.host.webhook_url(&owner.id)).map(|url| (crate::webhooks::ENV_KEY.to_string(), url));
        owner.env.changed.into_iter().chain(webhooks).collect()
    }
}

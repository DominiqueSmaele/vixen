//! Agents' apps: starting, stopping and previewing each in its own worktree, on its own port, and
//! the environment they and the project's scripts run with.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use super::stream::Entry;
use super::{ARCHIVED, AgentManager, DEV_LOG_LINES, DEV_START_TIMEOUT, DevServer, DevServerLog, DevServerView, Role, branches, environment, new_token};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

impl AgentManager {
    /// The agent's app: whether it runs, where, and its recent output.
    pub fn dev_server(&self, id: &str) -> Result<DevServerView, String> {
        let (worktree, env, project_id) = self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.env.clone(), saved.agent.project_id.clone()))?;
        let own = self.project(&project_id).map(|project| project.settings.dev_command).unwrap_or_default();
        let dev = self.dev.lock().unwrap();
        let server = dev.get(id);
        Ok(DevServerView {
            running: server.is_some(),
            url: env.url(),
            command: environment::dev_command(&own, &worktree),
            logs: server.map(|server| server.logs.iter().cloned().collect()).unwrap_or_default(),
        })
    }

    /// Start the agent's app and wait until it answers. Returns its address.
    pub async fn preview(self: &Arc<Self>, id: &str) -> Result<String, String> {
        let url = self.start_dev_server(id)?;
        let port = self.with_agent(id, |saved| saved.agent.env.port)?.ok_or("This agent has no port for its app.")?;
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
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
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
        let url = env.url().ok_or("This agent has no port for its app.")?;
        if self.dev.lock().unwrap().contains_key(id) {
            return Ok(url);
        }
        let project = self.project(&project_id)?;
        let command =
            environment::dev_command(&project.settings.dev_command, &worktree).ok_or("Vixen can't tell how to run this app. Set a dev command in the project's settings.")?;
        let mut variables = self.script_env(id)?;
        // Without its reporter the app still starts; its output says why requests aren't recorded.
        let mut logs = VecDeque::from([format!("$ {command}")]);
        match self.runtime_env(id, &variables) {
            Ok(added) => {
                for (key, value) in added {
                    variables.retain(|(k, _)| *k != key);
                    variables.push((key, value));
                }
            }
            Err(error) => logs.push_back(format!("[Vixen] Runtime context won't record this app's requests: {error}")),
        }

        // Looked at again and filled in under one lock, so two starts at once (opening the task
        // while its worktree gets ready, say) never run the app twice on its one port.
        let mut dev = self.dev.lock().unwrap();
        if dev.contains_key(id) {
            return Ok(url);
        }
        let mut child = Command::new("/bin/bash")
            .args(["-c", &command])
            .current_dir(&worktree)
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
        dev.insert(id.to_string(), DevServer { pid, token, logs });
        drop(dev);
        for stream in [
            child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
            child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let manager = self.clone();
            let agent = id.to_string();
            tauri::async_runtime::spawn(async move {
                let mut lines = BufReader::new(stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    manager.dev_log(&agent, token, line);
                }
            });
        }
        let manager = self.clone();
        let agent = id.to_string();
        tauri::async_runtime::spawn(async move {
            let status = child.wait().await.ok();
            let code = status.and_then(|status| status.code()).map(|code| format!(" (exit code {code})")).unwrap_or_default();
            manager.dev_log(&agent, token, format!("■ The app stopped{code}."));
            let removed = {
                let mut dev = manager.dev.lock().unwrap();
                if dev.get(&agent).is_some_and(|server| server.token == token) {
                    dev.remove(&agent);
                    true
                } else {
                    false
                }
            };
            if removed {
                manager.emit_agent(&agent);
            }
        });
        self.emit_agent(id);
        Ok(url)
    }

    pub fn stop_dev_server(&self, id: &str) {
        let removed = self.dev.lock().unwrap().remove(id);
        if let Some(server) = removed {
            crate::process::signal_group(server.pid, libc::SIGTERM);
            self.emit_agent(id);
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
    /// where the agent's app lives.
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
            add("VIXEN_VITE_PORT", (port + 1000).to_string());
            add("VIXEN_URL", format!("http://127.0.0.1:{port}"));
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
        Ok(env)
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

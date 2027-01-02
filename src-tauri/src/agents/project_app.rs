//! Projects' own apps: the one in each project's checkout, next to the apps of its tasks. It gets
//! a port and, while those are in use, an HTTPS address named after the project, such as
//! <https://shop.test>. Both reach it through its environment: nothing in the checkout changes.
//!
//! What must always hold:
//! - An app that's on runs whenever Vixen does, and is started again when it ends by itself, unless
//!   it keeps ending.
//! - One the user switched off never comes back by itself, also when a start was on its way.
//! - An app runs once, on a port and under a name no other app has.
//! - It never takes over from another program on its port, and that one is never stopped.
//! - It ends when its project is removed and when Vixen quits, and nothing starts after that.

use super::app_address::{SECOND_PORT, address_variables, free_name};
use super::{AgentManager, DEV_START_TIMEOUT, Project, environment};
use crate::local_https::{App, Running};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashSet, VecDeque};
use std::net::TcpListener;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// What the key of a project's app starts with among the apps that run. Its requests are kept under it too.
const KEY_PREFIX: &str = "project:";
/// The ports Vixen gives to projects' apps. A thousand up, where `VIXEN_VITE_PORT` points, is free of tasks too.
const PORTS: RangeInclusive<u16> = 6100..=6299;
/// The ports tasks' apps get, and a thousand up their second ones: a project's app can't have them.
const TASK_PORTS: RangeInclusive<u16> = 8100..=9999;
/// How often Vixen looks whether an app answers yet.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// How often it looks once that took long.
const LOOK_LATE: Duration = Duration::from_secs(2);

/// How long an app runs before its crashes before that don't count any more.
const STEADY: Duration = Duration::from_secs(60);
/// How many times in a row an app that stops by itself is started again.
const MOST_RESTARTS: u32 = 5;
/// How long the first of those waits. Each next one waits twice as long.
const FIRST_RESTART: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(1) };

/// What Vixen keeps about a project's own app.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    /// Whether it runs whenever Vixen does. `None`, until the user says: while HTTPS addresses are
    /// in use, so each project's address works.
    pub on: Option<bool>,
    /// Where it listens: given when it first starts, unless the user picked one.
    pub port: Option<u16>,
    /// The user picked the port: another program on it is told, rather than avoided.
    pub port_picked: bool,
    /// What its HTTPS address starts with. Kept for good once it has one, as links and sign-ins name it.
    pub name: Option<String>,
}

/// How a project's app stands.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum AppState {
    Stopped,
    /// It runs, and doesn't answer yet.
    Starting,
    Running,
}

/// A project's own app, for Settings.
#[derive(Debug, Clone, Serialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct ProjectApp {
    pub project_id: String,
    pub name: String,
    pub state: AppState,
    /// What runs it; None when Vixen can't tell how.
    pub command: Option<String>,
    pub port: Option<u16>,
    /// Where it answers, once it has an address.
    pub url: Option<String>,
    /// Its switch: Vixen keeps it running, or it runs now.
    pub on: bool,
    /// Why it isn't running, or doesn't answer.
    pub error: Option<String>,
}

/// What's known of an app's last start, besides whether its process runs.
#[derive(Default)]
pub(super) struct Standing {
    answers: bool,
    error: Option<String>,
    /// When it started last.
    started: Option<Instant>,
    /// How many times in a row it stopped by itself.
    pub(super) crashes: u32,
}

/// The key of project `id`'s app.
pub fn key_of(id: &str) -> String {
    format!("{KEY_PREFIX}{id}")
}

/// The project whose app has `key`; None for a task's.
pub(super) fn project_of(key: &str) -> Option<&str> {
    key.strip_prefix(KEY_PREFIX)
}

fn address(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

async fn is_taken(port: u16) -> bool {
    tokio::task::spawn_blocking(move || environment::answers_on(port)).await.unwrap_or(false)
}

impl AgentManager {
    /// Every project's app, in the order of the projects.
    pub fn project_apps(&self) -> Vec<ProjectApp> {
        self.projects().into_iter().filter(|project| !project.scratch).map(|project| self.app_view(project)).collect()
    }

    fn app_view(&self, project: Project) -> ProjectApp {
        let runs = self.app_runs(&project.id);
        let command = environment::dev_command(&project.settings.dev_command, &project.path);
        let (answers, error) = self.app_standings.lock().unwrap().get(&project.id).map(|standing| (standing.answers, standing.error.clone())).unwrap_or_default();
        ProjectApp {
            state: match (runs, answers) {
                (false, _) => AppState::Stopped,
                (true, false) => AppState::Starting,
                (true, true) => AppState::Running,
            },
            on: runs || command.is_some() && self.is_wanted(&project),
            command,
            port: project.app.port,
            url: self.project_app_url(&project),
            error,
            project_id: project.id,
            name: project.name,
        }
    }

    fn app_runs(&self, id: &str) -> bool {
        self.dev.lock().unwrap().contains_key(&key_of(id))
    }

    /// What project `id`'s app printed, newest last.
    pub fn project_app_logs(&self, id: &str) -> Vec<String> {
        self.app_logs(&key_of(id))
    }

    /// Where project `id`'s app answers while Vixen runs it.
    pub(super) fn running_app_url(&self, project: &Project) -> Option<String> {
        project.app.port.filter(|_| self.app_runs(&project.id)).map(address)
    }

    /// Whether Vixen keeps the app of `project` running.
    fn is_wanted(&self, project: &Project) -> bool {
        !project.scratch && project.app.on.unwrap_or_else(|| self.https.lock().unwrap().is_some())
    }

    /// The address of the app of `project`: over HTTPS while that's in use, or else its port.
    fn project_app_url(&self, project: &Project) -> Option<String> {
        let https = self.https.lock().unwrap().as_ref().zip(project.app.name.as_ref()).map(|(address, name)| address.url(name));
        https.or_else(|| project.app.port.map(address))
    }

    /// Give each project without one a name for its HTTPS address, while those are in use.
    pub(super) fn name_project_apps(&self) {
        // Tasks get their names under this lock too, so no two apps ever have the same.
        let _one_at_a_time = self.settling_addresses.lock().unwrap();
        if self.https.lock().unwrap().is_none() {
            return;
        }
        let mut taken: HashSet<String> = self.agents.lock().unwrap().values().filter_map(|saved| saved.agent.env.name.clone()).collect();
        let mut projects = self.projects.lock().unwrap();
        taken.extend(projects.iter().filter_map(|project| project.app.name.clone()));
        let mut changed = false;
        for project in projects.iter_mut().filter(|project| !project.scratch && project.app.name.is_none()) {
            let name = free_name(&project.name, &taken);
            taken.insert(name.clone());
            project.app.name = Some(name);
            changed = true;
        }
        if changed {
            self.save_projects(&projects);
        }
    }

    /// The app of the project whose address starts with `name`, as the proxy finds it.
    pub(super) fn project_app_named(&self, name: &str) -> Option<App> {
        let project = self.projects().into_iter().find(|project| !project.scratch && project.app.name.as_deref() == Some(name))?;
        let group = self.dev.lock().unwrap().get(&key_of(&project.id)).map(|server| server.pid);
        let running = group.zip(project.app.port).map(|(group, port)| Running { port, second_port: port.saturating_add(SECOND_PORT), group });
        let help = if environment::dev_command(&project.settings.dev_command, &project.path).is_none() {
            "Vixen can’t tell how to run it. Set its dev command in Vixen, under Settings, Project apps."
        } else if self.is_wanted(&project) {
            "Its log in Vixen may say why. It’s under Settings, Project apps."
        } else {
            "Switch it on in Vixen, under Settings, Project apps."
        };
        Some(App { title: project.name, help, running })
    }

    /// The user switched project `id`'s app on: it runs now, and whenever Vixen does. Returns once
    /// its process does: `project-apps-changed` says when it answers, or why it doesn't.
    pub async fn start_project_app(self: &Arc<Self>, id: &str) -> Result<(), String> {
        self.change_app(id, |app, _| {
            app.on = Some(true);
            Ok(())
        })?;
        self.app_standings.lock().unwrap().remove(id);
        self.bring_up_project_app(id).await
    }

    /// Run project `id`'s app at the address it has now, unless it does already. What goes wrong is
    /// kept for the screen too.
    async fn bring_up_project_app(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let _one_at_a_time = self.starting_project_app.lock().await;
        let launched = self.launch_project_app(id).await;
        if let Err(error) = &launched {
            let mut standings = self.app_standings.lock().unwrap();
            let standing = standings.entry(id.to_string()).or_default();
            (standing.answers, standing.error) = (false, Some(error.clone()));
            drop(standings);
            self.tell_project_apps();
        }
        launched
    }

    async fn launch_project_app(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let key = key_of(id);
        self.name_project_apps();
        let project = self.own_project(id)?;
        // Switched off while it waited for its turn.
        if !self.is_wanted(&project) {
            return Ok(());
        }
        let told = self.dev.lock().unwrap().get(&key).map(|server| server.url.clone());
        if told.is_some() && told == self.project_app_url(&project) {
            return Ok(());
        }
        if told.is_some() {
            // It makes links to the address it had before.
            self.stop_dev_server(&key);
        }
        self.dev_server_gone(&key).await;
        let command =
            environment::dev_command(&project.settings.dev_command, &project.path).ok_or("Vixen can't tell how to run this app. Set a dev command in the project's settings.")?;
        // Only now: until its last run is gone, that one answers on its port.
        let port = self.app_port(id).await?;
        let project = self.own_project(id)?;
        let url = self.project_app_url(&project).unwrap_or_else(|| address(port));

        let mut variables = self.project_app_env(&project, &url, port)?;
        let mut logs = VecDeque::from([format!("$ {command}")]);
        self.add_reporter(&key, &mut variables, &mut logs);
        {
            let mut standings = self.app_standings.lock().unwrap();
            let standing = standings.entry(id.to_string()).or_default();
            (standing.answers, standing.error, standing.started) = (false, None, Some(Instant::now()));
        }
        let Some(token) = self.run_app(&key, &command, &project.path, &url, variables, logs)? else { return Ok(()) };
        // Switched off or removed as it started: of the two, one sees the other.
        if !self.own_project(id).is_ok_and(|project| self.is_wanted(&project)) {
            self.stop_dev_server(&key);
            return Ok(());
        }
        let (manager, id) = (self.clone(), id.to_string());
        tauri::async_runtime::spawn(async move { manager.await_answer(&id, token, port).await });
        Ok(())
    }

    /// Wait until the app started as `token` answers on `port`, and say so. One that takes long is
    /// said to, and waited for all the same: a first build can take minutes.
    async fn await_answer(&self, id: &str, token: u64, port: u16) {
        let key = key_of(id);
        let started = Instant::now();
        let mut late = false;
        loop {
            let answers = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok();
            let is_late = started.elapsed() > DEV_START_TIMEOUT;
            {
                let dev = self.dev.lock().unwrap();
                if dev.get(&key).is_none_or(|server| server.token != token) {
                    return;
                }
                if answers || is_late && !late {
                    let mut standings = self.app_standings.lock().unwrap();
                    let standing = standings.entry(id.to_string()).or_default();
                    standing.answers = answers;
                    standing.error = (!answers).then(|| format!("It doesn't answer on port {port}. Make its dev command listen on $PORT."));
                }
            }
            if answers || is_late && !late {
                self.tell_project_apps();
            }
            if answers {
                return;
            }
            late = is_late;
            tokio::time::sleep(if late { LOOK_LATE } else { LOOK_EVERY }).await;
        }
    }

    /// Project `id`'s app ended without being asked to.
    pub(super) fn project_app_ended(&self, id: &str) {
        let mut standings = self.app_standings.lock().unwrap();
        let standing = standings.entry(id.to_string()).or_default();
        let was_steady = standing.answers && standing.started.is_some_and(|started| started.elapsed() > STEADY);
        standing.crashes = if was_steady { 1 } else { standing.crashes + 1 };
        (standing.answers, standing.error) = (false, Some("The app stopped by itself. Its log says why.".into()));
    }

    /// Start project `id`'s app again after it ended by itself, if it's to stay on and doesn't keep ending.
    pub(super) async fn start_again(self: &Arc<Self>, id: &str) {
        let crashes = self.app_standings.lock().unwrap().get(id).map_or(0, |standing| standing.crashes);
        if !(1..=MOST_RESTARTS).contains(&crashes) {
            return;
        }
        tokio::time::sleep(FIRST_RESTART * 2_u32.pow(crashes - 1)).await;
        // Switched off, started or ended again meanwhile: whoever did that sees to it.
        let same = self.app_standings.lock().unwrap().get(id).is_some_and(|standing| standing.crashes == crashes);
        if same && self.keeps_apps_on.load(Ordering::SeqCst) {
            self.bring_up_if_wanted(id).await;
        }
    }

    /// The user switched project `id`'s app off: it stops, and stays so until it's switched on again.
    pub fn stop_project_app(&self, id: &str) {
        // First, so a start that's on its way sees it.
        let _ = self.change_app(id, |app, _| {
            app.on = Some(false);
            Ok(())
        });
        self.stop_dev_server(&key_of(id));
        self.app_standings.lock().unwrap().remove(id);
        self.tell_project_apps();
    }

    /// From now on, keep the apps running that are on. One that can't says why in Settings.
    pub fn keep_project_apps_on(self: &Arc<Self>) {
        self.keeps_apps_on.store(true, Ordering::SeqCst);
        self.run_wanted_project_apps();
    }

    /// Start the apps that are on and don't run, and move the others to the address they have now.
    pub fn run_wanted_project_apps(self: &Arc<Self>) {
        if !self.keeps_apps_on.load(Ordering::SeqCst) {
            return;
        }
        for project in self.projects() {
            let manager = self.clone();
            tauri::async_runtime::spawn(async move { manager.bring_up_if_wanted(&project.id).await });
        }
    }

    pub(super) async fn bring_up_if_wanted(self: &Arc<Self>, id: &str) {
        let wanted = self.own_project(id).is_ok_and(|project| self.is_wanted(&project) && environment::dev_command(&project.settings.dev_command, &project.path).is_some());
        if wanted {
            let _ = self.bring_up_project_app(id).await;
        }
    }

    /// Have project `id`'s app listen on `port` from its next start.
    pub fn set_project_app_port(&self, id: &str, port: u16) -> Result<(), String> {
        if port < 1024 {
            return Err("Choose a port of 1024 or higher.".into());
        }
        if TASK_PORTS.contains(&port) {
            return Err(format!("Ports {} to {} are for tasks' apps. Choose another port.", TASK_PORTS.start(), TASK_PORTS.end()));
        }
        if self.app_runs(id) {
            return Err("Stop the app before you change its port.".into());
        }
        self.change_app(id, |app, others| {
            if let Some(other) = others.iter().find(|other| other.app.port == Some(port)) {
                return Err(format!("“{}” has port {port} already. Choose another port.", other.name));
            }
            (app.port, app.port_picked) = (Some(port), true);
            Ok(())
        })
    }

    /// The port project `id`'s app listens on, given and kept the first time it's needed. When
    /// another program has it by now, one Vixen gave is changed, and one the user picked is refused.
    async fn app_port(&self, id: &str) -> Result<u16, String> {
        let app = self.own_project(id)?.app;
        if let Some(port) = app.port {
            if !is_taken(port).await {
                return Ok(port);
            }
            if app.port_picked {
                return Err(format!("Something else already answers on port {port}. Stop that program, or change this app's port."));
            }
        }
        let mut found = None;
        self.change_app(id, |app, others| {
            let taken: Vec<u16> = others.iter().filter_map(|other| other.app.port).chain(app.port).collect();
            app.port = PORTS.clone().find(|port| !taken.contains(port) && TcpListener::bind(("127.0.0.1", *port)).is_ok() && !environment::answers_on(*port));
            found = app.port;
            Ok(())
        })?;
        found.ok_or_else(|| "Vixen found no free port for this app. Choose one yourself.".into())
    }

    /// Change what's kept about project `id`'s app, with the other projects to compare with, and save it.
    fn change_app(&self, id: &str, change: impl FnOnce(&mut AppSettings, &[Project]) -> Result<(), String>) -> Result<(), String> {
        {
            let mut projects = self.projects.lock().unwrap();
            let others: Vec<Project> = projects.iter().filter(|project| project.id != id).cloned().collect();
            let project = projects.iter_mut().find(|project| project.id == id && !project.scratch).ok_or("That project no longer exists.")?;
            let before = project.app.clone();
            change(&mut project.app, &others)?;
            if project.app == before {
                return Ok(());
            }
            self.save_projects(&projects);
        }
        self.tell_project_apps();
        Ok(())
    }

    fn own_project(&self, id: &str) -> Result<Project, String> {
        self.projects().into_iter().find(|project| project.id == id && !project.scratch).ok_or_else(|| "That project no longer exists.".into())
    }

    /// What the app in the checkout runs with: the login shell's environment with the project's own
    /// versions of its languages, where it listens, and its own address in place of the one its
    /// `.env` names.
    fn project_app_env(&self, project: &Project, url: &str, port: u16) -> Result<Vec<(String, String)>, String> {
        let mut env = self.launch.wait().env.clone();
        let text = std::fs::read_to_string(project.path.join(".env")).unwrap_or_default();
        let https = self.https.lock().unwrap().clone().filter(|_| url.starts_with("https://"));
        let own = [
            ("PORT".to_string(), port.to_string()),
            ("VIXEN_PORT".into(), port.to_string()),
            ("VIXEN_VITE_PORT".into(), port.saturating_add(SECOND_PORT).to_string()),
            ("VIXEN_URL".into(), url.to_string()),
            ("VIXEN_PROJECT_PATH".into(), project.path.display().to_string()),
        ];
        let secure = https.map(|address| address_variables(&address, project.app.name.as_deref(), &env)).unwrap_or_default();
        for (key, value) in environment::address_changes(&text, url, port).into_iter().chain(own).chain(secure) {
            env.retain(|(known, _)| *known != key);
            env.push((key, value));
        }
        self.language_env(project, &project.path, env)
    }

    /// The project is gone: its app stops, and what's known about it goes.
    pub(super) fn forget_project_app(&self, id: &str) {
        let key = key_of(id);
        self.stop_dev_server(&key);
        self.dev_logs.lock().unwrap().remove(&key);
        self.app_standings.lock().unwrap().remove(id);
        if let Some(tools) = self.tools.get() {
            tools.removed(&key);
        }
        let _ = std::fs::remove_dir_all(self.runtime_context_dir(&key));
        self.tell_project_apps();
    }

    pub(super) fn tell_project_apps(&self) {
        self.host.emit("project-apps-changed", json!(null));
    }
}

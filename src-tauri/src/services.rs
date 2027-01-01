//! Runs Homebrew-installed database and cache servers as child processes,
//! each with its own data folder and port. A service can run in more than one version at
//! once: MySQL 8.0 next to the latest MySQL, each on its own port with its own data.

pub mod browse;
pub mod databases;
#[cfg(test)]
mod real_tests;
pub mod templates;

use crate::agents::environment::Created;
use crate::config::Config;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncRead;
use tokio::process::Command;

const MAX_LOG_LINES: usize = 1000;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(90);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// How long Vixen waits for servers to start and stop.
const PATIENCE: Patience = Patience { startup: STARTUP_TIMEOUT, stop: STOP_TIMEOUT };
/// How long a finished command's last output may take to reach the log.
const PIPE_DRAIN: Duration = Duration::from_secs(5);
/// How many formulae from a service's own tap Vixen trusts, one by one, while installing it.
const MAX_TRUST_ROUNDS: usize = 5;

#[derive(Debug)]
pub struct ServiceDef {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// The formula's name, as Homebrew links it under `opt/`.
    pub formula: &'static str,
    /// What `brew install` takes: the formula, with its tap when it isn't in Homebrew's own.
    pub install: &'static str,
    pub binary: &'static str,
    pub default_port: u16,
    /// Older versions Homebrew has as `formula@version`, which can run beside this one.
    pub versions: &'static [&'static str],
}

/// The environment variable a server of this kind reads its API key from; None for one without.
/// Web pages can reach these over HTTP on this Mac, so only a key nobody can guess keeps them out.
/// It isn't an argument, which every process could read.
fn key_variable(kind: &str) -> Option<&'static str> {
    match kind {
        "meilisearch" => Some("MEILI_MASTER_KEY"),
        "typesense" => Some("TYPESENSE_API_KEY"),
        "s3" => Some("ROOT_SECRET_ACCESS_KEY"),
        _ => None,
    }
}

/// The access key id apps sign in to S3 storage with; its secret key is the service's own key.
pub const S3_ACCESS_KEY: &str = "vixen";

/// The bucket S3 storage starts with, which the `.env` lines name.
const S3_FIRST_BUCKET: &str = "app";

pub const SERVICES: &[ServiceDef] = &[
    ServiceDef {
        id: "redis",
        name: "Redis",
        description: "Cache, sessions and queues",
        formula: "redis",
        install: "redis",
        binary: "redis-server",
        default_port: 6379,
        versions: &[],
    },
    ServiceDef {
        id: "mysql",
        name: "MySQL",
        description: "Relational database · user root, no password",
        formula: "mysql",
        install: "mysql",
        binary: "mysqld",
        default_port: 3306,
        versions: &["8.4", "8.0"],
    },
    ServiceDef {
        id: "postgres",
        name: "PostgreSQL",
        description: "Relational database · user root, no password",
        formula: "postgresql@18",
        install: "postgresql@18",
        binary: "postgres",
        default_port: 5432,
        versions: &["17", "16", "15"],
    },
    ServiceDef {
        id: "meilisearch",
        name: "Meilisearch",
        description: "Search engine",
        formula: "meilisearch",
        install: "meilisearch",
        binary: "meilisearch",
        default_port: 7700,
        versions: &[],
    },
    ServiceDef {
        id: "typesense",
        name: "Typesense",
        description: "Search engine · API key vixen",
        formula: "typesense-server@30.2",
        install: "typesense/tap/typesense-server@30.2",
        binary: "typesense-server",
        default_port: 8108,
        versions: &["29.0", "28.0"],
    },
    ServiceDef {
        id: "mongodb",
        name: "MongoDB",
        description: "Document database · no password",
        formula: "mongodb-community",
        install: "mongodb/brew/mongodb-community",
        binary: "mongod",
        default_port: 27017,
        versions: &["8.0", "7.0"],
    },
    ServiceDef { id: "memcached", name: "Memcached", description: "Cache", formula: "memcached", install: "memcached", binary: "memcached", default_port: 11211, versions: &[] },
    // VersityGW rather than MinIO, whose makers archived it: Homebrew drops it in 2027.
    ServiceDef {
        id: "s3",
        name: "S3 Storage",
        description: "File storage that works like Amazon S3",
        formula: "versitygw",
        install: "versitygw",
        binary: "versitygw",
        default_port: 7070,
        versions: &[],
    },
];

/// One server Vixen can run: a service at its usual version, with the id `mysql`, or another
/// version added beside it, with the id `mysql@8.0`.
#[derive(Debug, Clone)]
pub struct Instance {
    pub id: String,
    pub def: &'static ServiceDef,
    pub version: Option<&'static str>,
}

impl Instance {
    pub fn parse(id: &str) -> Result<Self, String> {
        let (kind, version) = id.split_once('@').map_or((id, None), |(kind, version)| (kind, Some(version)));
        let def = SERVICES.iter().find(|def| def.id == kind).ok_or_else(|| format!("Unknown service “{id}”"))?;
        let version = match version {
            None => None,
            Some(version) => Some(*def.versions.iter().find(|offered| **offered == version).ok_or_else(|| format!("Vixen doesn't offer {} {version}.", def.name))?),
        };
        Ok(Self { id: id.to_string(), def, version })
    }

    fn of(def: &'static ServiceDef) -> Self {
        Self { id: def.id.to_string(), def, version: None }
    }

    /// What kind of server it is, whatever its version: `mysql`.
    pub fn kind(&self) -> &'static str {
        self.def.id
    }

    pub fn name(&self) -> String {
        self.version.map_or_else(|| self.def.name.to_string(), |version| format!("{} {version}", self.def.name))
    }

    pub fn formula(&self) -> String {
        match self.version {
            None => self.def.formula.to_string(),
            Some(version) => format!("{}@{version}", self.def.formula.split('@').next().unwrap_or(self.def.formula)),
        }
    }

    pub fn install(&self) -> String {
        match self.def.install.rsplit_once('/') {
            Some((tap, _)) => format!("{tap}/{}", self.formula()),
            None => self.formula(),
        }
    }

    /// The port it starts on: older versions take the ports just above the usual one.
    pub fn default_port(&self) -> u16 {
        let offset = self.version.and_then(|version| self.def.versions.iter().position(|offered| *offered == version)).and_then(|index| u16::try_from(index + 1).ok());
        self.def.default_port.saturating_add(offset.unwrap_or(0))
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, ts_rs::TS)]
#[serde(tag = "state", content = "message", rename_all = "snake_case")]
pub enum Status {
    NotInstalled,
    Installing,
    Stopped,
    Starting,
    Running,
    Stopping,
    Error(String),
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ServiceView {
    /// `mysql`, or `mysql@8.0` for a version added beside it, which can be removed again.
    pub id: String,
    /// What kind of server it is, whatever its version: `mysql`.
    pub kind: String,
    pub name: String,
    pub description: String,
    pub formula: String,
    /// What `brew install` is given, tap included.
    pub install: String,
    pub port: u16,
    pub autostart: bool,
    pub installed: bool,
    pub version: Option<String>,
    pub status: Status,
    pub data_dir: String,
    /// How any app reaches it, whatever its language: `mysql://root@127.0.0.1:3306`.
    pub url: String,
    /// The API key apps need, for an installed server that asks for one.
    pub key: Option<String>,
    pub can_create_database: bool,
    /// Versions that can still be added beside this one; only on the usual version.
    pub addable: Vec<String>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
struct LogLine {
    id: String,
    line: String,
}

struct Runtime {
    status: Status,
    pid: Option<u32>,
    logs: VecDeque<String>,
    /// Stop was pressed while the server was starting but not running yet.
    stop_wanted: bool,
    /// Why Vixen stopped the server itself, shown as an error once it has stopped.
    stop_reason: Option<String>,
}

/// Where the manager tells the screen what changed: Tauri events in the app.
pub trait ServiceEvents: Send + Sync {
    /// A service's status, port or settings changed.
    fn changed(&self, view: &ServiceView);
    /// A service printed a line to its log.
    fn logged(&self, id: &str, line: &str);
}

/// The app's screen, told through the `service-changed` and `service-log` events.
pub struct TauriEvents(pub tauri::AppHandle);

impl ServiceEvents for TauriEvents {
    fn changed(&self, view: &ServiceView) {
        use tauri::Emitter;
        let _ = self.0.emit("service-changed", view);
    }

    fn logged(&self, id: &str, line: &str) {
        use tauri::Emitter;
        let _ = self.0.emit("service-log", LogLine { id: id.to_string(), line: line.to_string() });
    }
}

/// How long a server may take to start listening, and to stop once asked; tests wait less.
#[derive(Debug, Clone, Copy)]
struct Patience {
    startup: Duration,
    stop: Duration,
}

pub struct ServiceManager {
    events: Arc<dyn ServiceEvents>,
    /// The manager itself, for work that outlives a borrow.
    me: std::sync::Weak<ServiceManager>,
    brew: Option<PathBuf>,
    brew_prefix: PathBuf,
    data_root: PathBuf,
    config: Arc<Mutex<Config>>,
    runtimes: Mutex<HashMap<String, Runtime>>,
    patience: Patience,
    /// The loaded snapshots that new tasks' databases are copied from.
    templates: templates::Templates,
    /// Becomes true once servers left running by a Vixen that crashed are gone; starts wait for it.
    leftovers_gone: tokio::sync::watch::Sender<bool>,
}

impl ServiceManager {
    pub fn new(events: Arc<dyn ServiceEvents>, data_root: PathBuf, config: Arc<Mutex<Config>>) -> Arc<Self> {
        let brew = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"].iter().map(PathBuf::from).find(|path| path.exists());
        let brew_prefix = brew.as_ref().and_then(|brew| brew.parent()?.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("/opt/homebrew"));
        Self::with_homebrew(events, data_root, config, brew, brew_prefix, PATIENCE)
    }

    /// A manager that runs `brew` and the servers under `brew_prefix`; tests give it a fake Homebrew.
    fn with_homebrew(events: Arc<dyn ServiceEvents>, data_root: PathBuf, config: Arc<Mutex<Config>>, brew: Option<PathBuf>, brew_prefix: PathBuf, patience: Patience) -> Arc<Self> {
        let manager = Arc::new_cyclic(|me| Self {
            events,
            me: me.clone(),
            brew,
            brew_prefix,
            data_root,
            config,
            runtimes: Mutex::new(HashMap::new()),
            patience,
            templates: templates::Templates::default(),
            leftovers_gone: tokio::sync::watch::Sender::new(false),
        });
        // Off the thread that made the manager, which is the app's main thread: stopping takes a while.
        let leftovers: Vec<(u32, &'static str)> = manager.instances().iter().filter_map(|instance| manager.leftover_process(instance)).collect();
        let me = Arc::downgrade(&manager);
        std::thread::spawn(move || {
            stop_leftovers(&leftovers, patience.stop);
            if let Some(manager) = me.upgrade() {
                manager.leftovers_gone.send_replace(true);
            }
        });
        manager
    }

    /// Every service at its usual version, each followed by the versions added beside it.
    pub fn instances(&self) -> Vec<Instance> {
        let added = self.config.lock().unwrap().service_versions.clone();
        let mut instances = Vec::new();
        for def in SERVICES {
            instances.push(Instance::of(def));
            for version in def.versions {
                let id = format!("{}@{version}", def.id);
                if added.contains(&id) {
                    instances.push(Instance { id, def, version: Some(version) });
                }
            }
        }
        instances
    }

    /// The instance with `id`, if it's the usual version or one the user added.
    fn instance(&self, id: &str) -> Result<Instance, String> {
        let instance = Instance::parse(id)?;
        if instance.version.is_some() && !self.config.lock().unwrap().service_versions.iter().any(|added| added == id) {
            return Err(format!("Add {} on the Services page first.", instance.name()));
        }
        Ok(instance)
    }

    pub fn views(&self) -> Vec<ServiceView> {
        self.instances().iter().map(|instance| self.view(instance)).collect()
    }

    /// Run another version of a service beside the usual one, on the first free port above it.
    pub fn add_version(&self, id: &str) -> Result<Vec<ServiceView>, String> {
        let instance = Instance::parse(id)?;
        if instance.version.is_none() {
            return Err(format!("{} is already on the Services page.", instance.name()));
        }
        {
            let mut config = self.config.lock().unwrap();
            if !config.service_versions.contains(&instance.id) {
                let taken: Vec<u16> = config.services.values().map(|service| service.port).chain(SERVICES.iter().map(|def| def.default_port)).collect();
                let port = first_free_port(instance.default_port(), &taken);
                config.service_versions.push(instance.id.clone());
                config.services.insert(instance.id.clone(), crate::config::ServiceConfig { port, autostart: false, key: None });
                config.save();
            }
        }
        Ok(self.views())
    }

    /// Take an added version off the Services page; with `delete_data`, its data and snapshots go too.
    /// Homebrew keeps the version installed.
    pub fn remove_version(&self, id: &str, delete_data: bool) -> Result<Vec<ServiceView>, String> {
        let instance = self.instance(id)?;
        if instance.version.is_none() {
            return Err(format!("{} is the usual version, so it stays.", instance.name()));
        }
        if !matches!(self.status(&instance), Status::Stopped | Status::NotInstalled | Status::Error(_)) {
            return Err(format!("Stop {} before removing it.", instance.name()));
        }
        {
            let mut config = self.config.lock().unwrap();
            config.service_versions.retain(|added| *added != instance.id);
            config.services.remove(&instance.id);
            config.save();
        }
        self.runtimes.lock().unwrap().remove(&instance.id);
        let _ = std::fs::remove_dir_all(self.template_root(&instance));
        if delete_data {
            let _ = std::fs::remove_dir_all(self.data_dir(&instance));
            let _ = std::fs::remove_dir_all(self.snapshot_root(&instance));
        }
        Ok(self.views())
    }

    pub fn logs(&self, id: &str) -> Result<Vec<String>, String> {
        let instance = self.instance(id)?;
        Ok(self.with_runtime(&instance, |runtime| runtime.logs.iter().cloned().collect()))
    }

    pub fn clear_logs(&self, id: &str) -> Result<(), String> {
        let instance = self.instance(id)?;
        self.with_runtime(&instance, |runtime| runtime.logs.clear());
        Ok(())
    }

    pub fn autostart_all(self: &Arc<Self>) {
        for instance in self.instances() {
            if self.service_config(&instance).autostart && self.is_installed(&instance) {
                let manager = self.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = manager.start(&instance.id).await {
                        manager.set_status(&instance, Status::Error(error));
                    }
                });
            }
        }
    }

    pub async fn start(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let instance = self.instance(id)?;
        let name = instance.name();

        // Checked and claimed at once: of several agents starting it together, one starts it.
        let claimed = self.with_runtime(&instance, |runtime| match runtime.status {
            Status::Running | Status::Starting | Status::Installing | Status::Stopping => None,
            _ => {
                runtime.stop_wanted = false;
                runtime.stop_reason = None;
                Some(std::mem::replace(&mut runtime.status, Status::Starting))
            }
        });
        let Some(before) = claimed else { return Ok(()) };
        self.announce(&instance);
        // A server left from a crash may still hold the port and the data folder.
        let _ = self.leftovers_gone.subscribe().wait_for(|gone| *gone).await;

        let port = self.service_config(&instance).port;
        let ready = if !self.is_installed(&instance) {
            Err(format!("{name} is not installed yet."))
        } else if is_port_open(port) {
            Err(format!("Port {port} is already in use by another program. If Homebrew runs {name}, stop that with: brew services stop {}", instance.formula()))
        } else {
            Ok(())
        };
        if let Err(error) = ready {
            self.set_status(&instance, before);
            return Err(error);
        }

        let data_dir = self.data_dir(&instance);

        if let Err(error) = self.initialize(&instance, &data_dir).await {
            self.set_status(&instance, Status::Error(error.clone()));
            return Err(error);
        }

        // Stop was pressed while the data folder was being made.
        if self.with_runtime(&instance, |runtime| std::mem::take(&mut runtime.stop_wanted)) {
            self.log(&instance, format!("■ Stopped {name} before it started"));
            self.set_status(&instance, Status::Stopped);
            return Ok(());
        }

        let key = key_variable(instance.kind()).zip(self.key(&instance));
        if key.is_some() {
            self.log(&instance, format!("{name} asks apps for its API key. It's in its .env lines on the Services page."));
        }
        let mut child = Command::new(self.binary_path(&instance, instance.def.binary))
            .args(Self::start_args(instance.kind(), &data_dir, port))
            .current_dir(&data_dir)
            .env("PATH", self.path_env())
            .envs(key)
            .envs((instance.kind() == "s3").then_some(("ROOT_ACCESS_KEY_ID", S3_ACCESS_KEY)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|error| {
                let message = format!("Could not start {name}: {error}");
                self.set_status(&instance, Status::Error(message.clone()));
                message
            })?;

        let pid = child.id().unwrap_or_default();
        let _ = std::fs::write(self.pid_file(&instance), pid.to_string());
        // Stop may have been pressed since the check above, while there was no server to signal yet.
        let stop_wanted = self.with_runtime(&instance, |runtime| {
            runtime.pid = Some(pid);
            std::mem::take(&mut runtime.stop_wanted)
        });
        self.log(&instance, format!("▶ Started {name} (pid {pid}) on port {port}"));

        self.pipe_logs(&instance, child.stdout.take());
        self.pipe_logs(&instance, child.stderr.take());

        // Reap the process and work out whether it was asked to stop or crashed.
        let manager = self.clone();
        let reaped = instance.clone();
        tauri::async_runtime::spawn(async move {
            let exit = child.wait().await;
            let _ = std::fs::remove_file(manager.pid_file(&reaped));
            let stopped = manager.with_runtime(&reaped, |runtime| {
                runtime.pid = None;
                (runtime.status == Status::Stopping).then(|| runtime.stop_reason.take())
            });
            let name = reaped.name();

            if let Some(reason) = stopped {
                manager.log(&reaped, format!("■ Stopped {name}"));
                manager.set_status(&reaped, reason.map_or(Status::Stopped, Status::Error));
            } else {
                let code = exit.ok().and_then(|status| status.code());
                let message = match code {
                    Some(code) => format!("{name} stopped unexpectedly (exit code {code}). Check the log."),
                    None => format!("{name} stopped unexpectedly. Check the log."),
                };
                manager.log(&reaped, format!("✕ {message}"));
                manager.set_status(&reaped, Status::Error(message));
            }
        });

        if stop_wanted {
            self.terminate(instance.clone(), pid);
        }

        // Running once the port accepts connections.
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            let started = Instant::now();
            while manager.status(&instance) == Status::Starting {
                if is_port_open(port) {
                    manager.set_status(&instance, Status::Running);
                    manager.clean_templates_soon(&instance);
                    return;
                }
                if started.elapsed() > manager.patience.startup {
                    let reason = format!("{} didn't start listening on port {port} within {} seconds. Check the log.", instance.name(), manager.patience.startup.as_secs());
                    manager.log(&instance, format!("✕ {reason}"));
                    manager.with_runtime(&instance, |runtime| runtime.stop_reason = Some(reason));
                    manager.stop(&instance.id).ok();
                    return;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });

        Ok(())
    }

    pub fn stop(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let instance = self.instance(id)?;
        let pid = self.with_runtime(&instance, |runtime| match (runtime.pid, &runtime.status) {
            (Some(pid), _) => {
                runtime.status = Status::Stopping;
                Some(pid)
            }
            // Still making its data folder: start() sees this before it runs the server.
            (None, Status::Starting) => {
                runtime.stop_wanted = true;
                runtime.status = Status::Stopping;
                None
            }
            (None, Status::Error(_)) => {
                runtime.status = Status::Stopped;
                None
            }
            (None, _) => None,
        });
        self.announce(&instance);
        if let Some(pid) = pid {
            self.terminate(instance, pid);
        }
        Ok(())
    }

    /// Ask the server to stop, and force it if it hasn't after a while.
    fn terminate(self: &Arc<Self>, instance: Instance, pid: u32) {
        signal(pid, stop_signal(instance.def.binary));
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(manager.patience.stop).await;
            if manager.with_runtime(&instance, |runtime| runtime.pid) == Some(pid) {
                manager.log(&instance, "Did not stop in time, forcing it.".into());
                signal(pid, libc::SIGKILL);
            }
        });
    }

    /// Ask every running service to stop and wait for them, so quitting the
    /// app never leaves a database half-written.
    pub fn stop_all_blocking(self: &Arc<Self>) {
        for instance in self.instances() {
            let _ = self.stop(&instance.id);
        }

        let deadline = Instant::now() + STOP_TIMEOUT;
        while Instant::now() < deadline {
            let any_running = self.runtimes.lock().unwrap().values().any(|runtime| runtime.pid.is_some());
            if !any_running {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        for runtime in self.runtimes.lock().unwrap().values() {
            if let Some(pid) = runtime.pid {
                signal(pid, libc::SIGKILL);
            }
        }
    }

    pub async fn install(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let instance = self.instance(id)?;
        let brew = self.brew.clone().ok_or("Homebrew was not found. Install it from https://brew.sh first.")?;

        let claimed = self.with_runtime(&instance, |runtime| (runtime.status != Status::Installing).then(|| runtime.status = Status::Installing));
        if claimed.is_none() {
            return Ok(());
        }
        self.announce(&instance);
        // Homebrew does one thing at a time: a language's version may be installing.
        let _turn = crate::languages::homebrew::TURN.lock().await;
        let install = instance.install();
        self.log(&instance, format!("$ brew install {install}"));

        let mut result = self.run_logged(&instance, Command::new(&brew).args(["install", &install])).await;
        // Homebrew trusts the formula named on the command line, but not what it needs from the
        // same tap, such as MongoDB's database tools: trust each it refuses, then try again.
        for _ in 0..MAX_TRUST_ROUNDS {
            let Some(formula) = result.is_err().then(|| self.logs(id).ok().and_then(|lines| refused_from_tap(&lines, &install))).flatten() else {
                break;
            };
            self.log(&instance, format!("$ brew trust --formula {formula}"));
            if self.run_logged(&instance, Command::new(&brew).args(["trust", "--formula", &formula])).await.is_err() {
                break;
            }
            self.log(&instance, format!("$ brew install {install}"));
            result = self.run_logged(&instance, Command::new(&brew).args(["install", &install])).await;
        }

        if self.is_installed(&instance) {
            self.log(&instance, format!("✓ Installed {}", instance.name()));
            self.set_status(&instance, Status::Stopped);
            Ok(())
        } else {
            let message = result.err().unwrap_or_else(|| "Installation failed. Check the log.".into());
            self.set_status(&instance, Status::Error(message.clone()));
            Err(message)
        }
    }

    pub fn set_port(&self, id: &str, port: u16) -> Result<(), String> {
        let instance = self.instance(id)?;
        if port < 1024 {
            return Err("Choose a port of 1024 or higher.".into());
        }
        if !matches!(self.status(&instance), Status::Stopped | Status::NotInstalled | Status::Error(_)) {
            return Err(format!("Stop {} before changing its port.", instance.name()));
        }
        if let Some(other) = self.instances().into_iter().find(|other| other.id != instance.id && self.service_config(other).port == port) {
            return Err(format!("{} already uses port {port}. Choose another.", other.name()));
        }

        self.update_config(&instance, |service| service.port = port);
        Ok(())
    }

    pub fn set_autostart(&self, id: &str, autostart: bool) -> Result<(), String> {
        let instance = self.instance(id)?;
        self.update_config(&instance, |service| service.autostart = autostart);
        Ok(())
    }

    /// Make a database for the user, or for an agent that asks for one by name. On MySQL one
    /// that's there already is fine: nothing drops it later on the word of this call.
    pub async fn create_database(&self, id: &str, name: &str) -> Result<String, String> {
        if self.instance(id)?.kind() == "s3" {
            return self.create_bucket(id, name);
        }
        self.run_create_database(id, name, "CREATE DATABASE IF NOT EXISTS").await?;
        Ok(format!("Database “{name}” is ready."))
    }

    /// Make a bucket in S3 storage; one that's there already is fine, and keeps its files.
    fn create_bucket(&self, id: &str, name: &str) -> Result<String, String> {
        let instance = self.instance(id)?;
        check_bucket_name(name)?;
        if self.status(&instance) != Status::Running {
            return Err(format!("Start {} first.", instance.name()));
        }
        // The server keeps each bucket as a folder, and takes any folder there for one.
        std::fs::create_dir_all(self.data_dir(&instance).join(name)).map_err(|e| format!("Couldn't make the bucket “{name}”: {e}"))?;
        self.log(&instance, format!("$ create bucket {name}"));
        Ok(format!("Bucket “{name}” is ready."))
    }

    /// Make the database `name` for an agent on the service at `port`, starting it first if it's
    /// stopped. Only `Made` when it wasn't there before: Vixen drops an agent's database with the
    /// agent, so it must never be given someone else's.
    pub async fn create_agent_database(self: &Arc<Self>, port: u16, name: &str) -> Result<Created, String> {
        let id = self.id_on_port(port).ok_or_else(|| format!("No Vixen service listens on port {port}. Run the database in Vixen's Services to give agents their own."))?;
        self.ensure_running(&id).await?;
        // The server itself refuses a name that's taken, so of two at once only one makes it.
        let Err(error) = self.run_create_database(&id, name, "CREATE DATABASE").await else { return Ok(Created::Made) };
        // MySQL on a Mac doesn't tell capitals apart in names.
        let taken = self.databases(&id).await.is_ok_and(|there| there.iter().any(|database| database.size.is_some() && database.name.eq_ignore_ascii_case(name)));
        if taken { Ok(Created::Taken) } else { Err(error) }
    }

    /// Run MySQL's `statement` for the database `name`, or PostgreSQL's `createdb`, which always
    /// fails for a name that's taken.
    async fn run_create_database(&self, id: &str, name: &str, statement: &str) -> Result<(), String> {
        let instance = self.instance(id)?;
        databases::check_name(name)?;
        if self.status(&instance) != Status::Running {
            return Err(format!("Start {} first.", instance.name()));
        }

        let port = self.service_config(&instance).port.to_string();
        let mut command = match instance.kind() {
            "mysql" => {
                let mut command = self.mysql_command(&instance, "mysql");
                command.arg("-e");
                command.arg(format!("{statement} `{name}`"));
                command
            }
            "postgres" => {
                let mut command = Command::new(self.binary_path(&instance, "createdb"));
                command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "--", name]);
                command
            }
            _ => return Err(format!("{} has no databases.", instance.name())),
        };

        self.log(&instance, format!("$ create database {name}"));
        self.run_logged(&instance, &mut command).await
    }

    /// Drop a database Vixen made, such as an agent's own.
    pub async fn drop_database(&self, id: &str, name: &str) -> Result<(), String> {
        let instance = self.instance(id)?;
        databases::check_name(name)?;
        if self.status(&instance) != Status::Running {
            return Err(format!("{} isn't running.", instance.name()));
        }
        let port = self.service_config(&instance).port.to_string();
        let mut command = match instance.kind() {
            "mysql" => {
                let mut command = self.mysql_command(&instance, "mysql");
                command.arg("-e");
                command.arg(format!("DROP DATABASE IF EXISTS `{name}`"));
                command
            }
            "postgres" => {
                let mut command = Command::new(self.binary_path(&instance, "dropdb"));
                command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "--if-exists", "--force", "--", name]);
                command
            }
            _ => return Err(format!("{} has no databases.", instance.name())),
        };
        self.log(&instance, format!("$ drop database {name}"));
        self.run_logged(&instance, &mut command).await
    }

    /// Drop an agent's database on the service at `port`, starting it first if it's stopped, so
    /// the database doesn't stay behind after the agent is gone.
    pub async fn drop_agent_database(self: &Arc<Self>, port: u16, name: &str) -> Result<(), String> {
        let id = self.id_on_port(port).ok_or("No Vixen service listens on that port.")?;
        self.ensure_running(&id).await?;
        self.drop_database(&id, name).await
    }

    /// The service listening on `port`, if Vixen runs one there.
    pub fn id_on_port(&self, port: u16) -> Option<String> {
        self.instances().into_iter().find(|instance| self.service_config(instance).port == port).map(|instance| instance.id)
    }

    /// Start a service if it's installed but stopped, and wait until it accepts connections.
    pub async fn ensure_running(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let instance = self.instance(id)?;
        let started = Instant::now();
        // Stopped just now, it starts once it's down: a start before that does nothing.
        while self.status(&instance) == Status::Stopping && started.elapsed() <= self.patience.startup {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if self.status(&instance) != Status::Running {
            self.start(id).await?;
        }
        let started = Instant::now();
        loop {
            match self.status(&instance) {
                Status::Running => return Ok(()),
                Status::Error(error) => return Err(error),
                Status::Stopped | Status::NotInstalled => return Err(format!("{} didn't start.", instance.name())),
                _ if started.elapsed() > self.patience.startup => return Err(format!("{} took too long to start.", instance.name())),
                _ => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
    }

    pub fn data_dir_of(&self, id: &str) -> Result<PathBuf, String> {
        Ok(self.data_dir(&self.instance(id)?))
    }

    fn view(&self, instance: &Instance) -> ServiceView {
        let config = self.service_config(instance);
        let installed = self.is_installed(instance);
        let added = self.config.lock().unwrap().service_versions.clone();
        let addable = match instance.version {
            Some(_) => Vec::new(),
            None => instance.def.versions.iter().filter(|version| !added.contains(&format!("{}@{version}", instance.kind()))).map(|version| (*version).to_string()).collect(),
        };

        ServiceView {
            id: instance.id.clone(),
            kind: instance.kind().to_string(),
            name: instance.name(),
            description: instance.def.description.to_string(),
            formula: instance.formula(),
            install: instance.install(),
            port: config.port,
            autostart: config.autostart,
            installed,
            version: installed.then(|| self.version(instance)).flatten(),
            status: self.status(instance),
            data_dir: self.data_dir(instance).display().to_string(),
            url: connection_url(instance.kind(), config.port),
            key: installed.then(|| self.key(instance)).flatten(),
            can_create_database: matches!(instance.kind(), "mysql" | "postgres"),
            addable,
        }
    }

    /// First start: create the database cluster the server expects in its data folder.
    async fn initialize(&self, instance: &Instance, data_dir: &Path) -> Result<(), String> {
        let _ = std::fs::create_dir_all(&self.data_root);

        let mut command = match instance.kind() {
            "mysql" if !data_dir.join("mysql").exists() => {
                self.set_aside_unfinished(instance, data_dir)?;
                let mut command = Command::new(self.binary_path(instance, "mysqld"));
                command.arg("--initialize-insecure").arg(format!("--datadir={}", data_dir.display()));
                command
            }
            "postgres" if !data_dir.join("PG_VERSION").exists() => {
                let mut command = Command::new(self.binary_path(instance, "initdb"));
                command.arg("-D").arg(data_dir).args(["-U", "root", "--auth=trust", "-E", "UTF8", "--locale=C"]);
                command
            }
            // Only with a new data folder: a first bucket the user deleted stays away.
            "s3" if !data_dir.exists() => {
                return std::fs::create_dir_all(data_dir.join(S3_FIRST_BUCKET)).map_err(|e| format!("Couldn't make the folder {} keeps files in: {e}", instance.name()));
            }
            _ => {
                std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
                return Ok(());
            }
        };

        self.log(instance, format!("Initializing a new {} data folder…", instance.name()));
        command.current_dir(&self.data_root);
        self.run_logged(instance, &mut command).await
    }

    /// MySQL only initializes an empty folder, so what a first start that failed halfway left
    /// behind would block every start after it. Vixen made the folder; it moves it aside, in
    /// case it was something else after all.
    fn set_aside_unfinished(&self, instance: &Instance, data_dir: &Path) -> Result<(), String> {
        let Ok(mut entries) = std::fs::read_dir(data_dir) else { return Ok(()) };
        if entries.next().is_none() {
            let _ = std::fs::remove_dir(data_dir);
            return Ok(());
        }
        let aside = self.data_root.join(format!("{}.unfinished", instance.id));
        let _ = std::fs::remove_dir_all(&aside);
        std::fs::rename(data_dir, &aside).map_err(|error| {
            format!("{} can't start: {} holds an unfinished data folder Vixen couldn't move ({error}). Delete it, then start again.", instance.name(), data_dir.display())
        })?;
        self.log(instance, format!("Moved an unfinished data folder from an earlier start to {}", aside.display()));
        Ok(())
    }

    fn start_args(kind: &str, data_dir: &Path, port: u16) -> Vec<String> {
        let data = data_dir.display().to_string();
        let peering_port = typesense_peering_port(port);
        let port = port.to_string();

        match kind {
            "redis" => vec!["--port".into(), port, "--bind".into(), "127.0.0.1".into(), "--dir".into(), data, "--daemonize".into(), "no".into()],
            "mysql" => vec![format!("--datadir={data}"), format!("--port={port}"), "--bind-address=127.0.0.1".into(), format!("--socket={data}/mysql.sock"), "--mysqlx=OFF".into()],
            "postgres" => vec!["-D".into(), data, "-p".into(), port, "-c".into(), "listen_addresses=127.0.0.1".into()],
            "meilisearch" => vec![
                "--db-path".into(),
                format!("{data}/data.ms"),
                "--http-addr".into(),
                format!("127.0.0.1:{port}"),
                "--env".into(),
                "development".into(),
                "--no-analytics".into(),
            ],
            // Typesense also opens a port for other Typesense servers, on the network unless told
            // otherwise; it stays on this Mac, away from the API ports of other versions.
            "typesense" => vec![
                format!("--data-dir={data}"),
                "--api-address=127.0.0.1".into(),
                format!("--api-port={port}"),
                "--peering-address=127.0.0.1".into(),
                format!("--peering-port={peering_port}"),
                "--enable-cors".into(),
            ],
            "mongodb" => vec!["--dbpath".into(), data, "--port".into(), port, "--bind_ip".into(), "127.0.0.1".into()],
            // -U 0 turns UDP off, which Memcached otherwise opens on the same port.
            "memcached" => vec!["-l".into(), "127.0.0.1".into(), "-p".into(), port, "-U".into(), "0".into()],
            // Any region, as apps come with their own. Pages may upload straight to it, as they do
            // to Amazon's with a signed address: without the key's signature it refuses everyone.
            "s3" => vec!["--port".into(), format!("127.0.0.1:{port}"), "--allow-any-region".into(), "--cors-allow-origin".into(), "*".into(), "posix".into(), data],
            _ => vec![],
        }
    }

    /// Run a command to completion, streaming its output into the service log.
    async fn run_logged(&self, instance: &Instance, command: &mut Command) -> Result<(), String> {
        let mut child = command
            .env("PATH", self.path_env())
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;

        let pipes = [self.pipe_logs(instance, child.stdout.take()), self.pipe_logs(instance, child.stderr.take())];

        let status = child.wait().await.map_err(|e| e.to_string())?;
        // What it printed last may still be on its way to the log, and callers read the log to
        // learn why it failed. A process it left running could keep the pipe open, so not for ever.
        for pipe in pipes.into_iter().flatten() {
            let _ = tokio::time::timeout(PIPE_DRAIN, pipe).await;
        }
        if status.success() { Ok(()) } else { Err(format!("Command failed ({status}). Check the log.")) }
    }

    /// Copy what `stream` prints into the service log, line by line, until it ends.
    fn pipe_logs<R: AsyncRead + Unpin + Send + 'static>(&self, instance: &Instance, stream: Option<R>) -> Option<tauri::async_runtime::JoinHandle<()>> {
        let stream = stream?;
        let me = self.me.clone();
        let instance = instance.clone();

        Some(tauri::async_runtime::spawn(async move {
            crate::lines::each_line(stream, |line| {
                if let Some(manager) = me.upgrade() {
                    manager.log(&instance, line);
                }
                true
            })
            .await;
        }))
    }

    fn log(&self, instance: &Instance, line: String) {
        self.with_runtime(instance, |runtime| {
            runtime.logs.push_back(line.clone());
            while runtime.logs.len() > MAX_LOG_LINES {
                runtime.logs.pop_front();
            }
        });
        self.events.logged(&instance.id, &line);
    }

    /// Work on the instance's runtime state, made on first use.
    fn with_runtime<T>(&self, instance: &Instance, work: impl FnOnce(&mut Runtime) -> T) -> T {
        let mut runtimes = self.runtimes.lock().unwrap();
        let runtime = runtimes.entry(instance.id.clone()).or_insert_with(|| Runtime {
            status: if self.is_installed(instance) { Status::Stopped } else { Status::NotInstalled },
            pid: None,
            logs: VecDeque::new(),
            stop_wanted: false,
            stop_reason: None,
        });
        work(runtime)
    }

    fn status(&self, instance: &Instance) -> Status {
        self.with_runtime(instance, |runtime| runtime.status.clone())
    }

    fn set_status(&self, instance: &Instance, status: Status) {
        self.with_runtime(instance, |runtime| runtime.status = status);
        self.announce(instance);
    }

    /// Tell the screen how the service is now.
    fn announce(&self, instance: &Instance) {
        self.events.changed(&self.view(instance));
    }

    fn update_config(&self, instance: &Instance, change: impl FnOnce(&mut crate::config::ServiceConfig)) {
        {
            let mut config = self.config.lock().unwrap();
            let mut service = config.service(&instance.id, instance.default_port());
            change(&mut service);
            config.services.insert(instance.id.clone(), service);
            config.save();
        }
        self.events.changed(&self.view(instance));
    }

    fn service_config(&self, instance: &Instance) -> crate::config::ServiceConfig {
        self.config.lock().unwrap().service(&instance.id, instance.default_port())
    }

    /// The server's own API key, made and saved the first time it's needed; None for a server
    /// that asks for none.
    fn key(&self, instance: &Instance) -> Option<String> {
        key_variable(instance.kind())?;
        let mut config = self.config.lock().unwrap();
        let mut service = config.service(&instance.id, instance.default_port());
        if let Some(key) = service.key.filter(|key| !key.is_empty()) {
            return Some(key);
        }
        let key = crate::hub::random_token();
        service.key = Some(key.clone());
        config.services.insert(instance.id.clone(), service);
        config.save();
        Some(key)
    }

    fn binary_path(&self, instance: &Instance, binary: &str) -> PathBuf {
        self.brew_prefix.join("opt").join(instance.formula()).join("bin").join(binary)
    }

    fn is_installed(&self, instance: &Instance) -> bool {
        self.binary_path(instance, instance.def.binary).exists()
    }

    /// `opt/redis` links to `Cellar/redis/8.2.2`; the last part is the version.
    fn version(&self, instance: &Instance) -> Option<String> {
        let target = std::fs::read_link(self.brew_prefix.join("opt").join(instance.formula())).ok()?;
        Some(target.file_name()?.to_string_lossy().into_owned())
    }

    fn data_dir(&self, instance: &Instance) -> PathBuf {
        self.data_root.join(&instance.id)
    }

    /// Where a server's database snapshots are kept, one folder per database.
    fn snapshot_root(&self, instance: &Instance) -> PathBuf {
        self.data_root.join("snapshots").join(&instance.id)
    }

    fn pid_file(&self, instance: &Instance) -> PathBuf {
        self.data_root.join(format!("{}.pid", instance.id))
    }

    fn path_env(&self) -> String {
        let prefix = self.brew_prefix.display();
        format!("{prefix}/bin:{prefix}/sbin:/usr/bin:/bin:/usr/sbin:/sbin")
    }

    /// The server a session that crashed left running, with what it runs: it would hold the
    /// port and data folder. Only when that pid still runs our server, not a recycled pid.
    fn leftover_process(&self, instance: &Instance) -> Option<(u32, &'static str)> {
        let pid_file = self.pid_file(instance);
        let pid = std::fs::read_to_string(&pid_file).ok()?.trim().parse::<u32>().ok()?;
        let _ = std::fs::remove_file(&pid_file);
        runs_program(pid, instance.def.binary).then_some((pid, instance.def.binary))
    }
}

impl crate::hub::Services for ServiceManager {
    fn list(&self) -> Vec<ServiceView> {
        self.views()
    }

    fn start<'a>(&'a self, id: &'a str) -> crate::engine::tools::BoxFuture<'a, Result<(), String>> {
        let manager = self.shared();
        Box::pin(async move { manager.ok_or("Vixen is quitting.")?.ensure_running(id).await })
    }

    fn stop(&self, id: &str) -> Result<(), String> {
        self.shared().ok_or("Vixen is quitting.")?.stop(id)
    }

    fn create_database<'a>(&'a self, id: &'a str, name: &'a str) -> crate::engine::tools::BoxFuture<'a, Result<String, String>> {
        Box::pin(async move { ServiceManager::create_database(self, id, name).await })
    }
}

impl ServiceManager {
    /// The manager itself, for work that outlives a borrow; None only while it's being dropped.
    fn shared(&self) -> Option<Arc<ServiceManager>> {
        self.me.upgrade()
    }
}

/// What asks the server program `binary` to stop. On the usual signal PostgreSQL waits for every
/// app to disconnect, however long that takes; on this one it disconnects them and shuts down cleanly.
fn stop_signal(binary: &str) -> i32 {
    if binary == "postgres" { libc::SIGINT } else { libc::SIGTERM }
}

/// Ask the servers in `leftovers` (pid, program) to stop, all at once, and force those still
/// running after `patience`, with the helpers in their process group.
fn stop_leftovers(leftovers: &[(u32, &'static str)], patience: Duration) {
    let still_running = || leftovers.iter().filter(|(pid, binary)| runs_program(*pid, binary)).map(|(pid, _)| *pid).collect::<Vec<u32>>();
    for (pid, binary) in leftovers {
        signal(*pid, stop_signal(binary));
    }
    let deadline = Instant::now() + patience;
    while Instant::now() < deadline && !still_running().is_empty() {
        std::thread::sleep(Duration::from_millis(100));
    }
    let stuck = still_running();
    for pid in &stuck {
        crate::process::signal_group(*pid, libc::SIGKILL);
    }
    // A killed process is gone almost at once; wait a moment so the port is free.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && stuck.iter().any(|pid| crate::process::alive(*pid)) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether the process runs the program called `binary`. This reads the program's file, not
/// the name `ps` shows: Redis renames itself to "redis-server 127.0.0.1:6379", for one.
fn runs_program(pid: u32, binary: &str) -> bool {
    crate::process::program(pid).is_some_and(|path| path.file_name().is_some_and(|name| name == binary))
}

fn signal(pid: u32, signal: i32) {
    crate::process::signal(pid, signal);
}

/// The formula from the tap of `install` that Homebrew last refused to load because the tap
/// isn't trusted, as `mongodb/brew/mongodb-database-tools`. Formulae from other taps are left
/// for the user to decide on.
fn refused_from_tap(log: &[String], install: &str) -> Option<String> {
    let (tap, _) = install.rsplit_once('/')?;
    log.iter().rev().take_while(|line| !line.starts_with("$ brew install")).find_map(|line| {
        let formula = line.split("Refusing to load formula ").nth(1)?.split(" from untrusted tap ").next()?.trim();
        (formula.rsplit_once('/').map(|(from, _)| from) == Some(tap)).then(|| formula.to_string())
    })
}

/// Whether `name` is one S3 takes for a bucket. Dots, which it also takes, are left out: they
/// break secure addresses on Amazon's own.
fn check_bucket_name(name: &str) -> Result<(), String> {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let valid = (3..=63).contains(&name.len()) && name.chars().all(|c| plain(c) || c == '-') && name.starts_with(plain) && name.ends_with(plain);
    if valid { Ok(()) } else { Err(format!("Name buckets with 3 to 63 small letters, numbers and -, not at the start or end, so not “{name}”.")) }
}

/// The port Typesense talks to other Typesense servers on: 10000 away from its API port.
fn typesense_peering_port(api_port: u16) -> u16 {
    api_port.checked_add(10_000).unwrap_or_else(|| api_port - 10_000)
}

/// The first port from `start` up that no other service has taken.
fn first_free_port(start: u16, taken: &[u16]) -> u16 {
    (start..u16::MAX).find(|port| !taken.contains(port)).unwrap_or(start)
}

fn is_port_open(port: u16) -> bool {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
}

/// The address any app uses to reach a server of this kind.
fn connection_url(kind: &str, port: u16) -> String {
    match kind {
        "mysql" => format!("mysql://root@127.0.0.1:{port}"),
        "postgres" => format!("postgresql://root@127.0.0.1:{port}"),
        "redis" => format!("redis://127.0.0.1:{port}"),
        "mongodb" => format!("mongodb://127.0.0.1:{port}"),
        "memcached" => format!("127.0.0.1:{port}"),
        _ => format!("http://127.0.0.1:{port}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;

    impl ServiceEvents for Quiet {
        fn changed(&self, _view: &ServiceView) {}
        fn logged(&self, _id: &str, _line: &str) {}
    }

    /// A screen that takes its time with each log line, so a log falls behind what it copies.
    struct Slow;

    impl ServiceEvents for Slow {
        fn changed(&self, _view: &ServiceView) {}
        fn logged(&self, _id: &str, _line: &str) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A Homebrew made of shell scripts in a fresh folder, and a manager that uses it. Each
    /// script can note that it ran in `calls`, one line per run.
    pub(super) struct FakeHomebrew {
        pub dir: PathBuf,
        pub manager: Arc<ServiceManager>,
    }

    impl FakeHomebrew {
        /// The name stays short: a server's socket may live in its folder, and macOS caps those paths.
        pub fn new(name: &str) -> Self {
            Self::build(name, Arc::new(Quiet), PATIENCE)
        }

        /// One that tells `events` what changed.
        pub fn telling(name: &str, events: Arc<dyn ServiceEvents>) -> Self {
            Self::build(name, events, PATIENCE)
        }

        /// One that gives servers a second to start and to stop.
        pub fn impatient(name: &str) -> Self {
            Self::build(name, Arc::new(Quiet), Patience { startup: Duration::from_secs(1), stop: Duration::from_secs(1) })
        }

        fn build(name: &str, events: Arc<dyn ServiceEvents>, patience: Patience) -> Self {
            let dir = std::env::temp_dir().join(format!("vx-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let config = Config::load(&dir.join("config.json"));
            let manager = ServiceManager::with_homebrew(events, dir.join("services"), Arc::new(Mutex::new(config)), Some(dir.join("bin/brew")), dir.clone(), patience);
            Self { dir, manager }
        }

        /// Write `script` as the program `opt/{formula}/bin/{program}`.
        pub fn program(&self, formula: &str, program: &str, script: &str) {
            let bin = self.dir.join("opt").join(formula).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            write_script(&bin.join(program), script);
        }

        /// Write `script` as `brew` itself.
        pub fn brew(&self, script: &str) {
            std::fs::create_dir_all(self.dir.join("bin")).unwrap();
            write_script(&self.dir.join("bin/brew"), script);
        }

        /// Where scripts note that they ran: `echo initdb >> {calls}`.
        pub fn calls_file(&self) -> String {
            self.dir.join("calls").display().to_string()
        }

        /// The lines scripts noted.
        pub fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default().lines().map(String::from).collect()
        }

        /// Move the service `id` to a port nothing listens on, so a server on this Mac can't be in the way.
        pub fn free_port(&self, id: &str) -> u16 {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            self.manager.set_port(id, port).unwrap();
            port
        }

        /// A PostgreSQL whose `initdb` takes a moment and whose server never listens; both note that they ran.
        pub fn slow_postgres(&self) {
            let calls = self.calls_file();
            self.program("postgresql@18", "initdb", &format!("echo initdb >> {calls}; sleep 0.3; mkdir -p \"$2\" && touch \"$2/PG_VERSION\""));
            self.program("postgresql@18", "postgres", &format!("echo postgres >> {calls}; exec sleep 60"));
            self.free_port("postgres");
        }

        /// A PostgreSQL that starts at once and listens on its port, with a `dropdb` that notes what it drops.
        pub fn listening_postgres(&self) -> u16 {
            let calls = self.calls_file();
            self.program("postgresql@18", "initdb", "mkdir -p \"$2\" && touch \"$2/PG_VERSION\"");
            // Started as `postgres -D <folder> -p <port> …`.
            self.program(
                "postgresql@18",
                "postgres",
                r#"exec perl -MIO::Socket::INET -e '$s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $ARGV[0], Listen => 5, ReuseAddr => 1) or die; while ($c = $s->accept) { close $c }' "$4""#,
            );
            self.program("postgresql@18", "dropdb", &format!("echo \"dropdb $*\" >> {calls}"));
            self.free_port("postgres")
        }

        pub fn status(&self, id: &str) -> Status {
            self.manager.status(&self.manager.instance(id).unwrap())
        }

        /// Wait until the service `id` has a status that `wanted` accepts, and give that back.
        pub async fn wait_for(&self, id: &str, wanted: impl Fn(&Status) -> bool) -> Status {
            self.wait_until(&format!("{id} to change"), || wanted(&self.status(id))).await;
            self.status(id)
        }

        /// Wait until `done` holds.
        pub async fn wait_until(&self, what: &str, done: impl Fn() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done() {
                assert!(Instant::now() < deadline, "waited too long for {what}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    impl Drop for FakeHomebrew {
        fn drop(&mut self) {
            for runtime in self.manager.runtimes.lock().unwrap().values() {
                if let Some(pid) = runtime.pid {
                    crate::process::signal_group(pid, libc::SIGKILL);
                }
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn write_script(path: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn installing_trusts_a_formula_its_own_tap_needs_and_tries_again() {
        let brew = FakeHomebrew::telling("trust", Arc::new(Slow));
        let (calls, prefix) = (brew.calls_file(), brew.dir.display().to_string());
        // A long install log before the refusal, which reaches the log last.
        brew.brew(&format!(
            r#"echo "$*" >> {calls}
case "$1" in
  trust) touch {prefix}/trusted ;;
  install)
    if [ ! -f {prefix}/trusted ]; then
      i=0; while [ $i -lt 300 ]; do echo "==> Fetching part $i" >&2; i=$((i+1)); done
      echo "Error: Refusing to load formula mongodb/brew/mongodb-database-tools from untrusted tap mongodb/brew." >&2
      exit 1
    fi
    mkdir -p {prefix}/opt/mongodb-community/bin && touch {prefix}/opt/mongodb-community/bin/mongod ;;
esac"#
        ));

        brew.manager.install("mongodb").await.unwrap();

        assert_eq!(brew.calls(), ["install mongodb/brew/mongodb-community", "trust --formula mongodb/brew/mongodb-database-tools", "install mongodb/brew/mongodb-community"]);
    }

    #[tokio::test]
    async fn a_line_that_isnt_utf8_is_logged_and_the_lines_after_it_too() {
        let brew = FakeHomebrew::new("utf8");
        let script = brew.dir.join("prints");
        write_script(&script, r"printf 'over \351 there\r\n'; echo after");
        let instance = Instance::parse("redis").unwrap();

        brew.manager.run_logged(&instance, &mut Command::new(&script)).await.unwrap();

        assert_eq!(brew.manager.logs("redis").unwrap(), ["over \u{fffd} there", "after"]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn agents_starting_a_service_together_start_one_server_on_one_data_folder() {
        let brew = FakeHomebrew::new("together");
        brew.slow_postgres();

        let starts: Vec<_> = (0..8)
            .map(|_| {
                let manager = brew.manager.clone();
                tokio::spawn(async move { manager.start("postgres").await })
            })
            .collect();
        for start in starts {
            start.await.unwrap().unwrap();
        }
        brew.wait_until("the server to run", || brew.calls().contains(&"postgres".to_string())).await;

        assert_eq!(brew.calls(), ["initdb", "postgres"]);
        assert_eq!(brew.status("postgres"), Status::Starting, "the server it started is the one it tracks");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_while_the_data_folder_is_made_keeps_the_server_from_starting() {
        let brew = FakeHomebrew::new("early");
        brew.slow_postgres();
        let manager = brew.manager.clone();
        let start = tokio::spawn(async move { manager.start("postgres").await });
        brew.wait_until("initdb to run", || brew.calls().contains(&"initdb".to_string())).await;

        brew.manager.stop("postgres").unwrap();
        assert_eq!(brew.status("postgres"), Status::Stopping);
        start.await.unwrap().unwrap();

        assert_eq!(brew.status("postgres"), Status::Stopped);
        assert_eq!(brew.calls(), ["initdb"], "the server never ran");
        assert!(brew.manager.logs("postgres").unwrap().iter().any(|line| line.contains("Stopped PostgreSQL before it started")));

        brew.manager.start("postgres").await.unwrap();
        brew.wait_until("the server to run", || brew.calls().contains(&"postgres".to_string())).await;
        assert_eq!(brew.status("postgres"), Status::Starting, "a later start isn't stopped by the earlier Stop");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_service_needed_while_it_still_stops_starts_once_it_is_down() {
        let brew = FakeHomebrew::new("needed-again");
        brew.listening_postgres();
        let calls = brew.calls_file();
        brew.program("postgresql@18", "initdb", &format!("echo initdb >> {calls}; sleep 0.3; mkdir -p \"$2\" && touch \"$2/PG_VERSION\""));
        let manager = brew.manager.clone();
        let start = tokio::spawn(async move { manager.start("postgres").await });
        brew.wait_until("initdb to run", || brew.calls().contains(&"initdb".to_string())).await;
        brew.manager.stop("postgres").unwrap();
        assert_eq!(brew.status("postgres"), Status::Stopping);

        brew.manager.ensure_running("postgres").await.unwrap();
        start.await.unwrap().unwrap();
        assert_eq!(brew.status("postgres"), Status::Running);
        brew.manager.stop("postgres").unwrap();
        brew.wait_for("postgres", |status| *status == Status::Stopped).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_server_that_never_listens_ends_as_an_error_that_says_so() {
        let brew = FakeHomebrew::impatient("never");
        brew.slow_postgres();

        brew.manager.start("postgres").await.unwrap();
        let status = brew.wait_for("postgres", |status| !matches!(status, Status::Starting | Status::Stopping)).await;

        let Status::Error(reason) = status else { panic!("{status:?}") };
        assert!(reason.contains("didn't start listening"), "{reason}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mysql_starts_after_a_first_start_that_failed_halfway() {
        let brew = FakeHomebrew::new("half");
        let (calls, prefix) = (brew.calls_file(), brew.dir.display().to_string());
        // Like mysqld: it won't initialize a folder with files in it. The first time it fails halfway.
        brew.program(
            "mysql",
            "mysqld",
            &format!(
                r#"case "$1" in
  --initialize-insecure)
    dir="${{2#--datadir=}}"; echo init >> {calls}
    if [ -n "$(ls -A "$dir" 2>/dev/null)" ]; then echo "[ERROR] The data directory has files in it. Aborting." >&2; exit 1; fi
    mkdir -p "$dir" && touch "$dir/ibdata1"
    if [ ! -f {prefix}/failed ]; then touch {prefix}/failed; exit 1; fi
    mkdir "$dir/mysql" ;;
  *) echo server >> {calls}; exec sleep 60 ;;
esac"#
            ),
        );
        brew.free_port("mysql");

        assert!(brew.manager.start("mysql").await.is_err());
        brew.manager.start("mysql").await.unwrap();
        brew.wait_until("the server to run", || brew.calls().contains(&"server".to_string())).await;

        assert_eq!(brew.calls(), ["init", "init", "server"]);
        assert!(brew.dir.join("services/mysql.unfinished/ibdata1").exists(), "what the failed start left is kept aside");
        assert!(brew.dir.join("services/mysql/mysql").exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_server_left_from_a_crash_is_stopped_in_the_background_even_when_it_ignores_being_asked() {
        use std::io::Write;
        use std::os::unix::process::CommandExt;
        let dir = std::env::temp_dir().join(format!("vx-leftover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("opt/memcached/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(dir.join("services")).unwrap();
        // A real program called memcached that shrugs off SIGTERM, as a stuck server would. It's
        // compiled here: macOS won't run a copy of a system program such as sleep.
        let program = bin.join("memcached");
        let mut compiler = std::process::Command::new("cc").args(["-x", "c", "-", "-o"]).arg(&program).stdin(std::process::Stdio::piped()).spawn().unwrap();
        let source =
            b"#include <signal.h>\n#include <stdio.h>\n#include <unistd.h>\nint main(void) { signal(SIGTERM, SIG_IGN); puts(\"ready\"); fflush(stdout); sleep(60); return 0; }\n";
        compiler.stdin.take().unwrap().write_all(source).unwrap();
        assert!(compiler.wait().unwrap().success());
        let mut leftover = std::process::Command::new(&program).stdout(std::process::Stdio::piped()).process_group(0).spawn().unwrap();
        let pid = leftover.id();
        let mut ready = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(leftover.stdout.take().unwrap()), &mut ready).unwrap();
        assert_eq!(ready, "ready\n", "it ignores SIGTERM from here on");
        std::fs::write(dir.join("services/memcached.pid"), pid.to_string()).unwrap();

        let made = Instant::now();
        let config = Arc::new(Mutex::new(Config::load(&dir.join("config.json"))));
        let patience = Patience { startup: Duration::from_secs(1), stop: Duration::from_secs(1) };
        let manager = ServiceManager::with_homebrew(Arc::new(Quiet), dir.join("services"), config, None, dir.clone(), patience);
        assert!(made.elapsed() < Duration::from_millis(500), "making the manager doesn't wait for the leftover: {:?}", made.elapsed());

        let deadline = Instant::now() + Duration::from_secs(10);
        while leftover.try_wait().unwrap().is_none() || !*manager.leftovers_gone.borrow() {
            assert!(Instant::now() < deadline, "the leftover is still running");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(made.elapsed() >= Duration::from_millis(900), "it was forced once the patience ran out: {:?}", made.elapsed());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_agents_database_is_dropped_even_when_its_service_was_stopped() {
        let brew = FakeHomebrew::new("release");
        let port = brew.listening_postgres();
        assert_eq!(brew.status("postgres"), Status::Stopped);

        brew.manager.drop_agent_database(port, "shop_fix_login").await.unwrap();

        assert_eq!(brew.status("postgres"), Status::Running);
        assert_eq!(brew.calls(), [format!("dropdb -h 127.0.0.1 -p {port} -U root --if-exists --force -- shop_fix_login")]);
    }

    /// Two agents at once and a database from before them, on a server that has `shop_old` already.
    async fn only_new_databases_go_to_agents(brew: &FakeHomebrew, port: u16) {
        std::fs::create_dir_all(brew.dir.join("databases")).unwrap();
        std::fs::write(brew.dir.join("databases/shop_old"), "").unwrap();

        assert_eq!(brew.manager.create_agent_database(port, "shop_old").await, Ok(Created::Taken));
        let (one, other) = tokio::join!(brew.manager.create_agent_database(port, "shop_new"), brew.manager.create_agent_database(port, "shop_new"));
        let mut both = [one.unwrap(), other.unwrap()];
        both.sort_by_key(|created| *created == Created::Taken);
        assert_eq!(both, [Created::Made, Created::Taken], "of two at once, one gets it");

        std::fs::write(brew.dir.join("full"), "").unwrap();
        assert!(brew.manager.create_agent_database(port, "shop_other").await.unwrap_err().contains("Command failed"), "any other failure stays one");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_agent_only_gets_a_mysql_database_that_wasnt_there_before() {
        let brew = FakeHomebrew::new("new-mysql");
        let there = brew.dir.join("databases").display().to_string();
        brew.program(
            "mysql",
            "mysqld",
            r#"case "$1" in
  --initialize-insecure) mkdir -p "${2#--datadir=}/mysql" ;;
  *) for arg in "$@"; do case "$arg" in --port=*) port="${arg#--port=}" ;; esac; done
    exec perl -MIO::Socket::INET -e '$s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $ARGV[0], Listen => 5, ReuseAddr => 1) or die; while ($c = $s->accept) { close $c }' "$port" ;;
esac"#,
        );
        // Answers the statements as MySQL does; a folder holds a file for each database.
        brew.program(
            "mysql",
            "mysql",
            &format!(
                r#"for statement in "$@"; do :; done
name=$(echo "$statement" | cut -d '`' -f 2)
case "$statement" in
  SELECT*) for file in {there}/*; do printf '%s\t0\n' "$(basename "$file")"; done ;;
  "CREATE DATABASE IF NOT EXISTS"*) touch "{there}/$name" ;;
  CREATE*)
    if [ -f {there}/../full ]; then echo "ERROR 3 (HY000) at line 1: Error writing file" >&2; exit 1; fi
    (set -C; : > "{there}/$name") 2>/dev/null || {{ echo "ERROR 1007 (HY000) at line 1: Can't create database '$name'; database exists" >&2; exit 1; }} ;;
esac"#
            ),
        );
        let port = brew.free_port("mysql");

        only_new_databases_go_to_agents(&brew, port).await;
        assert_eq!(brew.manager.create_database("mysql", "shop_old").await.unwrap(), "Database “shop_old” is ready.", "the user may ask for one that's there");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_agent_only_gets_a_postgresql_database_that_wasnt_there_before() {
        let brew = FakeHomebrew::new("new-pg");
        let there = brew.dir.join("databases").display().to_string();
        let port = brew.listening_postgres();
        brew.program("postgresql@18", "psql", &format!(r#"for file in {there}/*; do printf '%s\t0\n' "$(basename "$file")"; done"#));
        brew.program(
            "postgresql@18",
            "createdb",
            &format!(
                r#"for name in "$@"; do :; done
if [ -f {there}/../full ]; then echo "createdb: error: no space left" >&2; exit 1; fi
(set -C; : > "{there}/$name") 2>/dev/null || {{ echo "createdb: error: database \"$name\" already exists" >&2; exit 1; }}"#
            ),
        );

        only_new_databases_go_to_agents(&brew, port).await;
    }

    #[tokio::test]
    async fn a_start_that_cant_begin_puts_the_status_back() {
        let brew = FakeHomebrew::new("putback");
        brew.slow_postgres();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        brew.manager.set_port("postgres", listener.local_addr().unwrap().port()).unwrap();

        let error = brew.manager.start("postgres").await.unwrap_err();

        assert!(error.contains("already in use"), "{error}");
        assert_eq!(brew.status("postgres"), Status::Stopped);
        assert!(brew.calls().is_empty());
    }

    #[tokio::test]
    async fn database_names_that_start_with_a_dash_are_refused_before_any_tool_runs() {
        let brew = FakeHomebrew::new("dash");
        brew.program("postgresql@18", "postgres", "");
        for name in ["-e", "--all-databases"] {
            let error = brew.manager.create_database("postgres", name).await.unwrap_err();
            assert!(error.contains("not starting with -"), "{error}");
            let error = brew.manager.drop_database("postgres", name).await.unwrap_err();
            assert!(error.contains("not starting with -"), "{error}");
        }
    }

    /// Every service at its usual version and every version it offers.
    fn every_instance() -> Vec<Instance> {
        SERVICES
            .iter()
            .flat_map(|def| std::iter::once(Instance::of(def)).chain(def.versions.iter().map(|version| Instance::parse(&format!("{}@{version}", def.id)).unwrap())))
            .collect()
    }

    #[test]
    fn every_service_listens_only_on_this_mac_on_its_own_port_and_folder() {
        for instance in every_instance() {
            let args = ServiceManager::start_args(instance.kind(), Path::new("/data/x"), 4321).join(" ");
            assert!(args.contains("127.0.0.1"), "{} listens on this Mac only: {args}", instance.id);
            assert!(args.contains("4321"), "{} uses its port: {args}", instance.id);
            assert!(instance.kind() == "memcached" || args.contains("/data/x"), "{} keeps its data in its folder: {args}", instance.id);
            assert!(instance.install().ends_with(&instance.formula()), "{} installs the formula it runs", instance.id);
        }
        let instances = every_instance();
        let ports: std::collections::HashSet<u16> = instances.iter().map(Instance::default_port).collect();
        assert_eq!(ports.len(), instances.len(), "no two services or versions share a default port");
    }

    #[test]
    fn an_older_version_installs_its_own_formula_from_the_same_tap_on_the_next_port() {
        let mysql = Instance::parse("mysql@8.0").unwrap();
        assert_eq!((mysql.name().as_str(), mysql.formula().as_str(), mysql.install().as_str(), mysql.default_port()), ("MySQL 8.0", "mysql@8.0", "mysql@8.0", 3308));
        let postgres = Instance::parse("postgres@16").unwrap();
        assert_eq!((postgres.formula().as_str(), postgres.default_port()), ("postgresql@16", 5434));
        let mongodb = Instance::parse("mongodb@7.0").unwrap();
        assert_eq!(mongodb.install(), "mongodb/brew/mongodb-community@7.0");
        let typesense = Instance::parse("typesense@29.0").unwrap();
        assert_eq!(typesense.install(), "typesense/tap/typesense-server@29.0");
        assert_eq!(Instance::parse("postgres").unwrap().formula(), "postgresql@18");
        assert!(Instance::parse("mysql@5.1").unwrap_err().contains("doesn't offer MySQL 5.1"));
        assert!(Instance::parse("oracle").is_err());
    }

    #[tokio::test]
    async fn a_server_that_asks_for_a_key_gets_a_key_of_its_own_that_stays_and_never_shows_in_its_arguments() {
        for (id, formula, program, variable) in [
            ("meilisearch", "meilisearch", "meilisearch", "MEILI_MASTER_KEY"),
            ("typesense", "typesense-server@30.2", "typesense-server", "TYPESENSE_API_KEY"),
            ("s3", "versitygw", "versitygw", "ROOT_SECRET_ACCESS_KEY"),
        ] {
            let homebrew = FakeHomebrew::new(&format!("key-{}", &id[..2]));
            let instance = homebrew.manager.instance(id).unwrap();
            assert_eq!(homebrew.manager.view(&instance).key, None, "not installed yet");
            homebrew.program(formula, program, &format!("echo \"$*\" >> {0}; echo \"key ${variable}\" >> {0}; exec sleep 60", homebrew.calls_file()));
            homebrew.free_port(id);
            let key = homebrew.manager.view(&instance).key.expect("a key");
            assert!(key.len() >= 32, "{key}");

            homebrew.manager.start(id).await.unwrap();
            homebrew.wait_until("the server to start", || homebrew.calls().len() == 2).await;

            let calls = homebrew.calls();
            assert_eq!(calls[1], format!("key {key}"));
            assert!(!calls[0].contains(&key), "every process can read arguments: {}", calls[0]);
            homebrew.manager.set_autostart(id, true).unwrap();
            assert_eq!(homebrew.manager.view(&instance).key.as_deref(), Some(key.as_str()), "it stays the same");
            homebrew.manager.stop(id).unwrap();
        }
        let homebrew = FakeHomebrew::new("key-none");
        homebrew.slow_postgres();
        assert_eq!(homebrew.manager.view(&homebrew.manager.instance("postgres").unwrap()).key, None);
    }

    #[tokio::test]
    async fn s3_storage_starts_with_a_bucket_and_makes_more_but_never_brings_a_deleted_one_back() {
        let brew = FakeHomebrew::new("s3");
        brew.program(
            "versitygw",
            "versitygw",
            // Started as `versitygw --port 127.0.0.1:<port> …`.
            &format!(
                r#"echo "id $ROOT_ACCESS_KEY_ID" >> {}; exec perl -MIO::Socket::INET -e '$s = IO::Socket::INET->new(LocalAddr => $ARGV[0], Listen => 5, ReuseAddr => 1) or die; while ($c = $s->accept) {{ close $c }}' "$2""#,
                brew.calls_file()
            ),
        );
        brew.free_port("s3");
        let data = brew.manager.data_dir_of("s3").unwrap();
        assert!(brew.manager.create_database("s3", "photos").await.unwrap_err().contains("Start S3 Storage first"));

        brew.manager.ensure_running("s3").await.unwrap();
        assert!(data.join("app").is_dir(), "the bucket its .env lines name");
        assert_eq!(brew.calls(), ["id vixen"]);
        assert_eq!(brew.manager.create_database("s3", "photos").await.unwrap(), "Bucket “photos” is ready.");
        std::fs::write(data.join("photos/cat.jpg"), "meow").unwrap();
        brew.manager.create_database("s3", "photos").await.unwrap();
        assert!(data.join("photos/cat.jpg").exists(), "making it again keeps its files");
        for bad in ["../up", "a/b", ".vgwlocks", "Photos", "ab", "-photos", "photos-", ""] {
            assert!(brew.manager.create_database("s3", bad).await.unwrap_err().contains("Name buckets"), "{bad}");
        }

        std::fs::remove_dir(data.join("app")).unwrap();
        brew.manager.stop("s3").unwrap();
        brew.wait_for("s3", |status| *status == Status::Stopped).await;
        brew.manager.ensure_running("s3").await.unwrap();
        assert!(!data.join("app").exists());
        brew.manager.stop("s3").unwrap();
    }

    #[test]
    fn typesense_keeps_its_peering_port_on_this_mac_and_clear_of_other_services() {
        let args = ServiceManager::start_args("typesense", Path::new("/data/x"), 8108);
        assert!(args.contains(&"--peering-address=127.0.0.1".to_string()), "{args:?}");
        assert!(args.contains(&"--peering-port=18108".to_string()), "{args:?}");
        let ports: Vec<u16> = every_instance().iter().map(Instance::default_port).collect();
        for instance in every_instance().iter().filter(|instance| instance.kind() == "typesense") {
            assert!(!ports.contains(&typesense_peering_port(instance.default_port())), "{} peers on a free port", instance.id);
        }
        assert_eq!(typesense_peering_port(60_000), 50_000);
    }

    #[test]
    fn a_formula_homebrew_refuses_from_the_services_own_tap_is_found_in_the_log() {
        let log = |lines: &[&str]| lines.iter().map(ToString::to_string).collect::<Vec<_>>();
        let refused = log(&[
            "$ brew install mongodb/brew/mongodb-community",
            "==> Trusted formula mongodb/brew/mongodb-community",
            "Error: Refusing to load formula mongodb/brew/mongodb-database-tools from untrusted tap mongodb/brew.",
        ]);
        assert_eq!(refused_from_tap(&refused, "mongodb/brew/mongodb-community").as_deref(), Some("mongodb/brew/mongodb-database-tools"));
        let other_tap = log(&["$ brew install mongodb/brew/mongodb-community", "Error: Refusing to load formula twilio/brew/twilio from untrusted tap twilio/brew."]);
        assert_eq!(refused_from_tap(&other_tap, "mongodb/brew/mongodb-community"), None, "another tap is the user's to trust");
        let earlier = log(&[
            "Error: Refusing to load formula mongodb/brew/mongodb-database-tools from untrusted tap mongodb/brew.",
            "$ brew install mongodb/brew/mongodb-community",
            "Error: no space left",
        ]);
        assert_eq!(refused_from_tap(&earlier, "mongodb/brew/mongodb-community"), None, "only the last attempt counts");
        assert_eq!(refused_from_tap(&refused, "redis"), None, "Homebrew's own formulae need no trust");
    }

    #[test]
    fn an_added_version_skips_ports_other_services_already_use() {
        assert_eq!(first_free_port(3308, &[3306, 3307]), 3308);
        assert_eq!(first_free_port(3307, &[3306, 3307, 3308]), 3309, "MySQL 8.4 moved onto 3308 by hand pushes 8.0 up");
    }

    #[test]
    fn service_descriptions_say_what_a_service_is_for_any_stack() {
        for def in SERVICES {
            assert!(!def.description.contains("Laravel") && !def.description.contains("Scout"), "{}: {}", def.id, def.description);
        }
    }

    #[test]
    fn new_services_tell_apps_how_to_reach_them() {
        assert_eq!(connection_url("mongodb", 27017), "mongodb://127.0.0.1:27017");
        assert_eq!(connection_url("typesense", 8108), "http://127.0.0.1:8108");
    }

    #[test]
    fn knows_a_server_by_its_program_even_when_it_renames_itself() {
        // `exec -a` gives the process another name, as Redis does to itself.
        let mut child = std::process::Command::new("/bin/bash").args(["-c", "exec -a 'redis-server 127.0.0.1:6379' /bin/sleep 30"]).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let pid = child.id();
        assert!(runs_program(pid, "sleep"));
        assert!(!runs_program(pid, "redis-server"), "a recycled pid running something else is left alone");
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!runs_program(pid, "sleep"), "a process that's gone runs nothing");
    }
}

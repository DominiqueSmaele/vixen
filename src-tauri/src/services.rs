//! Runs Homebrew-installed database and cache servers as child processes,
//! each with its own data folder and port.

pub mod databases;

use crate::config::Config;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

const MAX_LOG_LINES: usize = 1000;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(90);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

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
}

/// The API key Vixen gives Typesense; it only listens on this Mac.
pub const TYPESENSE_KEY: &str = "vixen";

pub const SERVICES: &[ServiceDef] = &[
    ServiceDef { id: "redis", name: "Redis", description: "Cache, sessions and queues", formula: "redis", install: "redis", binary: "redis-server", default_port: 6379 },
    ServiceDef {
        id: "mysql",
        name: "MySQL",
        description: "Relational database · user root, no password",
        formula: "mysql",
        install: "mysql",
        binary: "mysqld",
        default_port: 3306,
    },
    ServiceDef {
        id: "postgres",
        name: "PostgreSQL",
        description: "Relational database · user root, no password",
        formula: "postgresql@18",
        install: "postgresql@18",
        binary: "postgres",
        default_port: 5432,
    },
    ServiceDef {
        id: "meilisearch",
        name: "Meilisearch",
        description: "Search engine for Laravel Scout",
        formula: "meilisearch",
        install: "meilisearch",
        binary: "meilisearch",
        default_port: 7700,
    },
    ServiceDef {
        id: "typesense",
        name: "Typesense",
        description: "Search engine for Laravel Scout · API key vixen",
        formula: "typesense-server@30.2",
        install: "typesense/tap/typesense-server@30.2",
        binary: "typesense-server",
        default_port: 8108,
    },
    ServiceDef {
        id: "mongodb",
        name: "MongoDB",
        description: "Document database · no password",
        formula: "mongodb-community",
        install: "mongodb/brew/mongodb-community",
        binary: "mongod",
        default_port: 27017,
    },
    ServiceDef { id: "memcached", name: "Memcached", description: "Cache", formula: "memcached", install: "memcached", binary: "memcached", default_port: 11211 },
];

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
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub formula: &'static str,
    /// What `brew install` is given, tap included.
    pub install: &'static str,
    pub port: u16,
    pub autostart: bool,
    pub installed: bool,
    pub version: Option<String>,
    pub status: Status,
    pub data_dir: String,
    pub env: Vec<(String, String)>,
    /// How any app reaches it, whatever its language: `mysql://root@127.0.0.1:3306`.
    pub url: String,
    pub can_create_database: bool,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
struct LogLine {
    id: &'static str,
    line: String,
}

struct Runtime {
    status: Status,
    pid: Option<u32>,
    logs: VecDeque<String>,
}

pub struct ServiceManager {
    app: AppHandle,
    brew: Option<PathBuf>,
    brew_prefix: PathBuf,
    data_root: PathBuf,
    config: Arc<Mutex<Config>>,
    runtimes: Mutex<HashMap<&'static str, Runtime>>,
}

impl ServiceManager {
    pub fn new(app: AppHandle, data_root: PathBuf, config: Arc<Mutex<Config>>) -> Arc<Self> {
        let brew = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"].iter().map(PathBuf::from).find(|path| path.exists());
        let brew_prefix = brew.as_ref().and_then(|brew| brew.parent()?.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("/opt/homebrew"));

        let manager = Arc::new(Self { app, brew, brew_prefix, data_root, config, runtimes: Mutex::new(HashMap::new()) });

        for def in SERVICES {
            manager.stop_leftover_process(def);
            let status = if manager.is_installed(def) { Status::Stopped } else { Status::NotInstalled };
            manager.runtimes.lock().unwrap().insert(def.id, Runtime { status, pid: None, logs: VecDeque::new() });
        }

        manager
    }

    pub fn views(&self) -> Vec<ServiceView> {
        SERVICES.iter().map(|def| self.view(def)).collect()
    }

    pub fn logs(&self, id: &str) -> Result<Vec<String>, String> {
        let def = find(id)?;
        Ok(self.runtimes.lock().unwrap()[def.id].logs.iter().cloned().collect())
    }

    pub fn clear_logs(&self, id: &str) -> Result<(), String> {
        let def = find(id)?;
        self.runtimes.lock().unwrap().get_mut(def.id).unwrap().logs.clear();
        Ok(())
    }

    pub fn autostart_all(self: &Arc<Self>) {
        for def in SERVICES {
            if self.service_config(def).autostart && self.is_installed(def) {
                let manager = self.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = manager.start(def.id).await {
                        manager.set_status(def, Status::Error(error));
                    }
                });
            }
        }
    }

    pub async fn start(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let def = find(id)?;

        match self.status(def) {
            Status::Running | Status::Starting | Status::Installing | Status::Stopping => return Ok(()),
            _ => {}
        }

        if !self.is_installed(def) {
            return Err(format!("{} is not installed yet.", def.name));
        }

        let port = self.service_config(def).port;
        if is_port_open(port) {
            return Err(format!("Port {port} is already in use by another program. If Homebrew runs {}, stop that with: brew services stop {}", def.name, def.formula));
        }

        self.set_status(def, Status::Starting);
        let data_dir = self.data_dir(def);

        if let Err(error) = self.initialize(def, &data_dir).await {
            self.set_status(def, Status::Error(error.clone()));
            return Err(error);
        }

        let mut child = Command::new(self.binary_path(def, def.binary))
            .args(Self::start_args(def, &data_dir, port))
            .current_dir(&data_dir)
            .env("PATH", self.path_env())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|error| {
                let message = format!("Could not start {}: {error}", def.name);
                self.set_status(def, Status::Error(message.clone()));
                message
            })?;

        let pid = child.id().unwrap_or_default();
        let _ = std::fs::write(self.pid_file(def), pid.to_string());
        self.runtimes.lock().unwrap().get_mut(def.id).unwrap().pid = Some(pid);
        self.log(def, format!("▶ Started {} (pid {pid}) on port {port}", def.name));

        self.pipe_logs(def, child.stdout.take());
        self.pipe_logs(def, child.stderr.take());

        // Reap the process and work out whether it was asked to stop or crashed.
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            let exit = child.wait().await;
            let _ = std::fs::remove_file(manager.pid_file(def));
            manager.runtimes.lock().unwrap().get_mut(def.id).unwrap().pid = None;

            if manager.status(def) == Status::Stopping {
                manager.log(def, format!("■ Stopped {}", def.name));
                manager.set_status(def, Status::Stopped);
            } else {
                let code = exit.ok().and_then(|status| status.code());
                let message = match code {
                    Some(code) => format!("{} stopped unexpectedly (exit code {code}). Check the log.", def.name),
                    None => format!("{} stopped unexpectedly. Check the log.", def.name),
                };
                manager.log(def, format!("✕ {message}"));
                manager.set_status(def, Status::Error(message));
            }
        });

        // Running once the port accepts connections.
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            let started = Instant::now();
            while manager.status(def) == Status::Starting {
                if is_port_open(port) {
                    manager.set_status(def, Status::Running);
                    return;
                }
                if started.elapsed() > STARTUP_TIMEOUT {
                    manager.log(def, "✕ Did not start listening in time".into());
                    manager.stop(def.id).ok();
                    return;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });

        Ok(())
    }

    pub fn stop(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let def = find(id)?;
        let Some(pid) = self.runtimes.lock().unwrap()[def.id].pid else {
            if matches!(self.status(def), Status::Error(_)) {
                self.set_status(def, Status::Stopped);
            }
            return Ok(());
        };

        self.set_status(def, Status::Stopping);
        signal(pid, libc::SIGTERM);

        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(STOP_TIMEOUT).await;
            if manager.runtimes.lock().unwrap()[def.id].pid == Some(pid) {
                manager.log(def, "Did not stop in time, forcing it.".into());
                signal(pid, libc::SIGKILL);
            }
        });

        Ok(())
    }

    /// Ask every running service to stop and wait for them, so quitting the
    /// app never leaves a database half-written.
    pub fn stop_all_blocking(self: &Arc<Self>) {
        for def in SERVICES {
            let _ = self.stop(def.id);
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
        let def = find(id)?;
        let brew = self.brew.clone().ok_or("Homebrew was not found. Install it from https://brew.sh first.")?;

        if self.status(def) == Status::Installing {
            return Ok(());
        }

        self.set_status(def, Status::Installing);
        self.log(def, format!("$ brew install {}", def.install));

        let result = self.run_logged(def, Command::new(brew).args(["install", def.install])).await;

        if self.is_installed(def) {
            self.log(def, format!("✓ Installed {}", def.name));
            self.set_status(def, Status::Stopped);
            Ok(())
        } else {
            let message = result.err().unwrap_or_else(|| "Installation failed. Check the log.".into());
            self.set_status(def, Status::Error(message.clone()));
            Err(message)
        }
    }

    pub fn set_port(&self, id: &str, port: u16) -> Result<(), String> {
        let def = find(id)?;
        if port < 1024 {
            return Err("Choose a port of 1024 or higher.".into());
        }
        if !matches!(self.status(def), Status::Stopped | Status::NotInstalled | Status::Error(_)) {
            return Err(format!("Stop {} before changing its port.", def.name));
        }

        self.update_config(def, |service| service.port = port);
        Ok(())
    }

    pub fn set_autostart(&self, id: &str, autostart: bool) -> Result<(), String> {
        let def = find(id)?;
        self.update_config(def, |service| service.autostart = autostart);
        Ok(())
    }

    pub async fn create_database(&self, id: &str, name: &str) -> Result<String, String> {
        let def = find(id)?;
        let valid = !name.is_empty() && name.len() <= 63 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            return Err("Use only letters, numbers, - and _ in a database name, up to 63 of them.".into());
        }
        if self.status(def) != Status::Running {
            return Err(format!("Start {} first.", def.name));
        }

        let port = self.service_config(def).port.to_string();
        let mut command = match def.id {
            "mysql" => {
                let mut command = Command::new(self.binary_path(def, "mysql"));
                command.args(["-uroot", "-h127.0.0.1", &format!("-P{port}"), "-e"]);
                command.arg(format!("CREATE DATABASE IF NOT EXISTS `{name}`"));
                command
            }
            "postgres" => {
                let mut command = Command::new(self.binary_path(def, "createdb"));
                command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", name]);
                command
            }
            _ => return Err(format!("{} has no databases.", def.name)),
        };

        self.log(def, format!("$ create database {name}"));
        self.run_logged(def, &mut command).await?;

        Ok(format!("Database “{name}” is ready."))
    }

    /// Drop a database Vixen made, such as an agent's own.
    pub async fn drop_database(&self, id: &str, name: &str) -> Result<(), String> {
        let def = find(id)?;
        if name.is_empty() || name.len() > 63 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err("That isn't a database name Vixen makes.".into());
        }
        if self.status(def) != Status::Running {
            return Err(format!("{} isn't running.", def.name));
        }
        let port = self.service_config(def).port.to_string();
        let mut command = match def.id {
            "mysql" => {
                let mut command = Command::new(self.binary_path(def, "mysql"));
                command.args(["-uroot", "-h127.0.0.1", &format!("-P{port}"), "-e"]);
                command.arg(format!("DROP DATABASE IF EXISTS `{name}`"));
                command
            }
            "postgres" => {
                let mut command = Command::new(self.binary_path(def, "dropdb"));
                command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "--if-exists", "--force", name]);
                command
            }
            _ => return Err(format!("{} has no databases.", def.name)),
        };
        self.log(def, format!("$ drop database {name}"));
        self.run_logged(def, &mut command).await
    }

    /// The service listening on `port`, if Vixen runs one there.
    pub fn id_on_port(&self, port: u16) -> Option<&'static str> {
        SERVICES.iter().find(|def| self.service_config(def).port == port).map(|def| def.id)
    }

    /// Start a service if it's installed but stopped, and wait until it accepts connections.
    pub async fn ensure_running(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let def = find(id)?;
        if self.status(def) != Status::Running {
            self.start(id).await?;
        }
        let started = Instant::now();
        loop {
            match self.status(def) {
                Status::Running => return Ok(()),
                Status::Error(error) => return Err(error),
                Status::Stopped | Status::NotInstalled => return Err(format!("{} didn't start.", def.name)),
                _ if started.elapsed() > STARTUP_TIMEOUT => return Err(format!("{} took too long to start.", def.name)),
                _ => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
    }

    pub fn data_dir_of(&self, id: &str) -> Result<PathBuf, String> {
        Ok(self.data_dir(find(id)?))
    }

    fn view(&self, def: &'static ServiceDef) -> ServiceView {
        let config = self.service_config(def);
        let installed = self.is_installed(def);

        ServiceView {
            id: def.id,
            name: def.name,
            description: def.description,
            formula: def.formula,
            install: def.install,
            port: config.port,
            autostart: config.autostart,
            installed,
            version: installed.then(|| self.version(def)).flatten(),
            status: self.status(def),
            data_dir: self.data_dir(def).display().to_string(),
            env: env_lines(def, config.port),
            url: connection_url(def, config.port),
            can_create_database: matches!(def.id, "mysql" | "postgres"),
        }
    }

    /// First start: create the database cluster the server expects in its data folder.
    async fn initialize(&self, def: &'static ServiceDef, data_dir: &Path) -> Result<(), String> {
        let _ = std::fs::create_dir_all(&self.data_root);

        let mut command = match def.id {
            "mysql" if !data_dir.join("mysql").exists() => {
                let _ = std::fs::remove_dir(data_dir);
                let mut command = Command::new(self.binary_path(def, "mysqld"));
                command.arg("--initialize-insecure").arg(format!("--datadir={}", data_dir.display()));
                command
            }
            "postgres" if !data_dir.join("PG_VERSION").exists() => {
                let mut command = Command::new(self.binary_path(def, "initdb"));
                command.arg("-D").arg(data_dir).args(["-U", "root", "--auth=trust", "-E", "UTF8", "--locale=C"]);
                command
            }
            _ => {
                std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
                return Ok(());
            }
        };

        self.log(def, format!("Initializing a new {} data folder…", def.name));
        command.current_dir(&self.data_root);
        self.run_logged(def, &mut command).await
    }

    fn start_args(def: &ServiceDef, data_dir: &Path, port: u16) -> Vec<String> {
        let data = data_dir.display().to_string();
        let port = port.to_string();

        match def.id {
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
            "typesense" => {
                vec![format!("--data-dir={data}"), format!("--api-key={TYPESENSE_KEY}"), "--api-address=127.0.0.1".into(), format!("--api-port={port}"), "--enable-cors".into()]
            }
            "mongodb" => vec!["--dbpath".into(), data, "--port".into(), port, "--bind_ip".into(), "127.0.0.1".into()],
            // -U 0 turns UDP off, which Memcached otherwise opens on the same port.
            "memcached" => vec!["-l".into(), "127.0.0.1".into(), "-p".into(), port, "-U".into(), "0".into()],
            _ => vec![],
        }
    }

    /// Run a command to completion, streaming its output into the service log.
    async fn run_logged(&self, def: &'static ServiceDef, command: &mut Command) -> Result<(), String> {
        let mut child = command
            .env("PATH", self.path_env())
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;

        self.pipe_logs(def, child.stdout.take());
        self.pipe_logs(def, child.stderr.take());

        let status = child.wait().await.map_err(|e| e.to_string())?;
        if status.success() { Ok(()) } else { Err(format!("Command failed ({status}). Check the log.")) }
    }

    fn pipe_logs<R: AsyncRead + Unpin + Send + 'static>(&self, def: &'static ServiceDef, stream: Option<R>) {
        let Some(stream) = stream else { return };
        let app = self.app.clone();

        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(manager) = app.try_state::<Arc<ServiceManager>>() {
                    manager.log(def, line);
                }
            }
        });
    }

    fn log(&self, def: &'static ServiceDef, line: String) {
        {
            let mut runtimes = self.runtimes.lock().unwrap();
            let logs = &mut runtimes.get_mut(def.id).unwrap().logs;
            logs.push_back(line.clone());
            while logs.len() > MAX_LOG_LINES {
                logs.pop_front();
            }
        }
        let _ = self.app.emit("service-log", LogLine { id: def.id, line });
    }

    fn status(&self, def: &ServiceDef) -> Status {
        self.runtimes.lock().unwrap()[def.id].status.clone()
    }

    fn set_status(&self, def: &'static ServiceDef, status: Status) {
        self.runtimes.lock().unwrap().get_mut(def.id).unwrap().status = status;
        let _ = self.app.emit("service-changed", self.view(def));
    }

    fn update_config(&self, def: &'static ServiceDef, change: impl FnOnce(&mut crate::config::ServiceConfig)) {
        {
            let mut config = self.config.lock().unwrap();
            let mut service = config.service(def.id, def.default_port);
            change(&mut service);
            config.services.insert(def.id.to_string(), service);
            config.save();
        }
        let _ = self.app.emit("service-changed", self.view(def));
    }

    fn service_config(&self, def: &ServiceDef) -> crate::config::ServiceConfig {
        self.config.lock().unwrap().service(def.id, def.default_port)
    }

    fn binary_path(&self, def: &ServiceDef, binary: &str) -> PathBuf {
        self.brew_prefix.join("opt").join(def.formula).join("bin").join(binary)
    }

    fn is_installed(&self, def: &ServiceDef) -> bool {
        self.binary_path(def, def.binary).exists()
    }

    /// `opt/redis` links to `Cellar/redis/8.2.2`; the last part is the version.
    fn version(&self, def: &ServiceDef) -> Option<String> {
        let target = std::fs::read_link(self.brew_prefix.join("opt").join(def.formula)).ok()?;
        Some(target.file_name()?.to_string_lossy().into_owned())
    }

    fn data_dir(&self, def: &ServiceDef) -> PathBuf {
        self.data_root.join(def.id)
    }

    fn pid_file(&self, def: &ServiceDef) -> PathBuf {
        self.data_root.join(format!("{}.pid", def.id))
    }

    fn path_env(&self) -> String {
        let prefix = self.brew_prefix.display();
        format!("{prefix}/bin:{prefix}/sbin:/usr/bin:/bin:/usr/sbin:/sbin")
    }

    /// A process from a session that crashed would hold the port and data folder.
    fn stop_leftover_process(&self, def: &ServiceDef) {
        let pid_file = self.pid_file(def);
        let Some(pid) = std::fs::read_to_string(&pid_file).ok().and_then(|pid| pid.trim().parse::<u32>().ok()) else {
            return;
        };
        let _ = std::fs::remove_file(&pid_file);

        // Only stop it when that pid still is our server, not a recycled pid.
        if runs_program(pid, def.binary) {
            signal(pid, libc::SIGTERM);
            let deadline = Instant::now() + STOP_TIMEOUT;
            while Instant::now() < deadline && crate::process::alive(pid) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

impl crate::hub::Services for ServiceManager {
    fn list(&self) -> Vec<ServiceView> {
        self.views()
    }

    fn start<'a>(&'a self, id: &'a str) -> crate::engine::tools::BoxFuture<'a, Result<(), String>> {
        let manager = self.shared();
        Box::pin(async move { manager.ensure_running(id).await })
    }

    fn stop(&self, id: &str) -> Result<(), String> {
        self.shared().stop(id)
    }

    fn create_database<'a>(&'a self, id: &'a str, name: &'a str) -> crate::engine::tools::BoxFuture<'a, Result<String, String>> {
        Box::pin(async move { ServiceManager::create_database(self, id, name).await })
    }
}

impl ServiceManager {
    /// The managed instance, for work that outlives a borrow.
    fn shared(&self) -> Arc<ServiceManager> {
        self.app.state::<Arc<ServiceManager>>().inner().clone()
    }
}

fn find(id: &str) -> Result<&'static ServiceDef, String> {
    SERVICES.iter().find(|def| def.id == id).ok_or_else(|| format!("Unknown service “{id}”"))
}

/// Whether the process runs the program called `binary`. This reads the program's file, not
/// the name `ps` shows: Redis renames itself to "redis-server 127.0.0.1:6379", for one.
fn runs_program(pid: u32, binary: &str) -> bool {
    crate::process::program(pid).is_some_and(|path| path.file_name().is_some_and(|name| name == binary))
}

fn signal(pid: u32, signal: i32) {
    crate::process::signal(pid, signal);
}

fn is_port_open(port: u16) -> bool {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
}

/// The address any app uses to reach the service.
fn connection_url(def: &ServiceDef, port: u16) -> String {
    match def.id {
        "mysql" => format!("mysql://root@127.0.0.1:{port}"),
        "postgres" => format!("postgresql://root@127.0.0.1:{port}"),
        "redis" => format!("redis://127.0.0.1:{port}"),
        "mongodb" => format!("mongodb://127.0.0.1:{port}"),
        "memcached" => format!("127.0.0.1:{port}"),
        _ => format!("http://127.0.0.1:{port}"),
    }
}

/// The `.env` lines a Laravel app needs to use this service. The screen offers other stacks too.
fn env_lines(def: &ServiceDef, port: u16) -> Vec<(String, String)> {
    let lines: Vec<(&str, String)> = match def.id {
        "redis" => vec![("REDIS_HOST", "127.0.0.1".into()), ("REDIS_PASSWORD", "null".into()), ("REDIS_PORT", port.to_string())],
        "mysql" => {
            vec![("DB_CONNECTION", "mysql".into()), ("DB_HOST", "127.0.0.1".into()), ("DB_PORT", port.to_string()), ("DB_USERNAME", "root".into()), ("DB_PASSWORD", String::new())]
        }
        "postgres" => {
            vec![("DB_CONNECTION", "pgsql".into()), ("DB_HOST", "127.0.0.1".into()), ("DB_PORT", port.to_string()), ("DB_USERNAME", "root".into()), ("DB_PASSWORD", String::new())]
        }
        "meilisearch" => vec![("SCOUT_DRIVER", "meilisearch".into()), ("MEILISEARCH_HOST", format!("http://127.0.0.1:{port}")), ("MEILISEARCH_KEY", String::new())],
        "typesense" => vec![
            ("SCOUT_DRIVER", "typesense".into()),
            ("TYPESENSE_HOST", "127.0.0.1".into()),
            ("TYPESENSE_PORT", port.to_string()),
            ("TYPESENSE_PROTOCOL", "http".into()),
            ("TYPESENSE_API_KEY", TYPESENSE_KEY.into()),
        ],
        "mongodb" => vec![("DB_CONNECTION", "mongodb".into()), ("MONGODB_URI", format!("mongodb://127.0.0.1:{port}/app"))],
        "memcached" => vec![("CACHE_STORE", "memcached".into()), ("MEMCACHED_HOST", "127.0.0.1".into()), ("MEMCACHED_PORT", port.to_string())],
        _ => vec![],
    };

    lines.into_iter().map(|(key, value)| (key.to_string(), value)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_listens_only_on_this_mac_on_its_own_port_and_folder() {
        for def in SERVICES {
            let args = ServiceManager::start_args(def, Path::new("/data/x"), 4321).join(" ");
            assert!(args.contains("127.0.0.1"), "{} listens on this Mac only: {args}", def.id);
            assert!(args.contains("4321"), "{} uses its port: {args}", def.id);
            assert!(def.id == "memcached" || args.contains("/data/x"), "{} keeps its data in its folder: {args}", def.id);
            assert!(def.install.ends_with(def.formula), "{} installs the formula it runs", def.id);
        }
        let ids: Vec<&str> = SERVICES.iter().map(|def| def.id).collect();
        let ports: std::collections::HashSet<u16> = SERVICES.iter().map(|def| def.default_port).collect();
        assert_eq!(ports.len(), ids.len(), "no two services share a default port");
    }

    #[test]
    fn new_services_tell_apps_how_to_reach_them() {
        let find = |id| SERVICES.iter().find(|def| def.id == id).unwrap();
        assert_eq!(connection_url(find("mongodb"), 27017), "mongodb://127.0.0.1:27017");
        assert_eq!(connection_url(find("typesense"), 8108), "http://127.0.0.1:8108");
        assert!(env_lines(find("typesense"), 8108).contains(&("TYPESENSE_API_KEY".into(), TYPESENSE_KEY.into())));
        assert!(env_lines(find("memcached"), 11211).contains(&("MEMCACHED_PORT".into(), "11211".into())));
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

//! Keeping the coding CLIs agents run in up to date: Claude Code, Codex and Gemini, each the
//! way it was installed (Claude Code's own `claude update`, npm or Homebrew). While Settings ›
//! General allows it, Vixen looks soon after it opens and then once a day; a copy installed
//! some other way is left to the user.
//!
//! An update never runs while its CLI is in use, and nothing Vixen starts runs a CLI while it
//! updates. Each CLI has a gate: whatever Vixen runs it for (an agent's process, a one-off
//! question, reading its version) holds a `Lease` on it while it runs, and an update needs the
//! gate to itself. It only ever tries for it, so an update never waits for an agent: it tries
//! again later. An agent that starts during an update waits for it to end, without holding up
//! whoever started it. Programs Vixen doesn't start itself, such as one typed in the built-in
//! terminal, run by a check or open in another app, are looked for among the Mac's processes
//! before an update starts. Another Vixen (a development build next to the installed one)
//! takes turns through a lock file.

use super::cli::{CLAUDE, CODEX, Cli, GEMINI};
use super::{AgentManager, Entry, Runtime, shell_env};
use crate::clock::Stamp;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::collections::hash_map;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::process::Command;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

/// The CLIs Vixen keeps up to date, in the order Settings shows them.
pub const TOOLS: [Cli; 3] = [CLAUDE, CODEX, GEMINI];

/// How long after Vixen opens the first look waits, so it doesn't slow the start.
const FIRST_LOOK_AFTER: Duration = Duration::from_mins(1);

/// How long after a look that worked the next one is due.
const CHECK_EVERY: Duration = Duration::from_hours(24);

/// How long after a failed look or update the next try waits, so a broken install or a
/// missing network isn't tried over and over.
const RETRY_AFTER_FAILURE: Duration = Duration::from_hours(6);

/// How often the background loop wakes to see whether a look is due. Timers pause while the
/// Mac sleeps, so the wall clock decides; a CLI that was in use is tried again then.
const WAKE_EVERY: Duration = Duration::from_mins(10);

/// How long reading a version, or asking npm or Homebrew for the newest one, may take.
/// Homebrew refreshes its list of versions first, which takes a while on a slow network.
const ASK_TIMEOUT: Duration = Duration::from_mins(3);

/// How long an update may take before it's stopped.
const UPDATE_TIMEOUT: Duration = Duration::from_mins(15);

/// How much of a failed command's output its error quotes: its end, where the reason is.
const OUTPUT_CHARS: usize = 300;

/// The event the window hears, with every CLI's `CodingToolView`, when one of them changes.
pub const CHANGED_EVENT: &str = "coding-tools-changed";

/// Held while Vixen runs a CLI, so it can't update meanwhile.
pub struct Lease {
    _held: OwnedRwLockReadGuard<()>,
}

/// Held while a CLI updates: nothing Vixen starts runs it meanwhile.
pub(super) struct Updating {
    _held: OwnedRwLockWriteGuard<()>,
}

/// What starting an agent came to.
pub(super) enum Started {
    /// Its process runs, or it runs in the engine.
    Now,
    /// Its CLI is updating: it starts once that's done.
    AfterUpdate(Cli),
}

/// What to do once an agent's process runs, such as giving it the message that started it.
pub(super) type Then = Box<dyn FnOnce(&Arc<AgentManager>) + Send>;

/// The CLIs' gates, what Vixen knows about each one's updates, and the agents waiting for one
/// to finish updating. Each lock is taken on its own, never while holding another lock.
#[derive(Default)]
pub(super) struct CodingTools {
    /// One gate per CLI, by program: leases while it's used, the whole gate while it updates.
    gates: Mutex<HashMap<&'static str, Arc<RwLock<()>>>>,
    /// By program.
    states: Mutex<HashMap<&'static str, ToolState>>,
    /// Agents waiting for their CLI to finish updating, and what to do once each runs, in order.
    waiting: Mutex<HashMap<String, Vec<Then>>>,
}

impl CodingTools {
    fn gate(&self, program: &'static str) -> Arc<RwLock<()>> {
        self.gates.lock().unwrap().entry(program).or_default().clone()
    }

    /// A lease on the CLI, unless it's updating now.
    pub(super) fn try_use(&self, program: &'static str) -> Option<Lease> {
        self.gate(program).try_read_owned().ok().map(|held| Lease { _held: held })
    }

    /// A lease on the CLI, once it's done updating if it is now.
    pub(super) async fn wait_to_use(&self, program: &'static str) -> Lease {
        Lease { _held: self.gate(program).read_owned().await }
    }

    /// The gate to itself, unless anything uses the CLI or another update has it. Never waits.
    pub(super) fn try_update(&self, program: &'static str) -> Option<Updating> {
        self.gate(program).try_write_owned().ok().map(|held| Updating { _held: held })
    }

    /// Forget what agent `id` waited to do, as it's stopped. Whether it waited.
    pub(super) fn stop_waiting(&self, id: &str) -> bool {
        self.waiting.lock().unwrap().remove(id).is_some()
    }
}

/// What Vixen knows about one CLI's updates.
#[derive(Default)]
struct ToolState {
    installed: bool,
    version: Option<String>,
    /// How it updates; None while unknown, or when Vixen can't update it.
    updater: Option<Updater>,
    outcome: Outcome,
    /// Looking at it or updating it now: another look at the same time returns at once.
    busy: bool,
    /// When Vixen last asked for a newer version, and whether that failed, for when the next look is due.
    last_look: Option<(SystemTime, bool)>,
    checked_at: Option<Stamp>,
}

/// How the last look at a CLI ended.
#[derive(Debug, Clone, PartialEq, Default)]
enum Outcome {
    #[default]
    NotLooked,
    /// It's installed in a way Vixen can't update, with what to do about it.
    CantUpdate(String),
    /// An agent, a terminal or another app runs it; it's tried again later.
    InUse,
    UpToDate,
    Updated(String),
    Failed(String),
}

/// How a CLI was installed, and so how it updates.
#[derive(Debug, Clone, PartialEq)]
enum Method {
    /// Claude Code's own installer, which `claude update` runs.
    ClaudeUpdate,
    /// `npm install --global` into `prefix`.
    Npm { prefix: PathBuf },
    /// A Homebrew formula or cask, of the Homebrew in `prefix`.
    Homebrew { prefix: PathBuf, name: String, cask: bool },
}

/// How a CLI updates, as Settings names it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Updater {
    Claude,
    Npm,
    Homebrew,
}

impl Method {
    fn updater(&self) -> Updater {
        match self {
            Self::ClaudeUpdate => Updater::Claude,
            Self::Npm { .. } => Updater::Npm,
            Self::Homebrew { .. } => Updater::Homebrew,
        }
    }
}

/// Where a CLI is installed and how.
#[derive(Debug, Clone, PartialEq)]
struct Install {
    method: Method,
    /// The folder an update replaces: a process running from it runs the CLI.
    folder: PathBuf,
}

/// One coding CLI on the Settings page.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CodingToolView {
    pub name: &'static str,
    /// The program, to ask for an update of this one.
    pub program: &'static str,
    pub standing: ToolStanding,
    /// The installed version, once read.
    pub version: Option<String>,
    /// How it updates, or how the last look ended; empty before Vixen knows.
    pub status: String,
    /// When Vixen last asked whether there's a newer version.
    pub checked_at: Option<Stamp>,
}

/// Where a coding CLI stands with its updates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolStanding {
    /// Not installed, or not known yet.
    Missing,
    /// Installed in a way Vixen can't update.
    Manual,
    /// Vixen can update it, and isn't now.
    Ready,
    /// Looking for an update or installing one now.
    Busy,
    /// The last update, or the look for one, failed.
    Failed,
}

/// What Settings says about a CLI.
fn status_text(installed: bool, updater: Option<Updater>, outcome: &Outcome) -> String {
    if !installed {
        return "Not installed.".into();
    }
    match outcome {
        Outcome::NotLooked => match updater {
            Some(Updater::Claude) => "Updates with its own updater.".into(),
            Some(Updater::Npm) => "Updates with npm.".into(),
            Some(Updater::Homebrew) => "Updates with Homebrew.".into(),
            None => String::new(),
        },
        Outcome::CantUpdate(reason) | Outcome::Failed(reason) => reason.clone(),
        Outcome::InUse => "Updates once nothing is using it.".into(),
        Outcome::UpToDate => "Up to date.".into(),
        Outcome::Updated(version) => format!("Updated to {version}."),
    }
}

fn standing(state: &ToolState) -> ToolStanding {
    if !state.installed {
        ToolStanding::Missing
    } else if state.busy {
        ToolStanding::Busy
    } else if state.updater.is_none() {
        ToolStanding::Manual
    } else if matches!(state.outcome, Outcome::Failed(_)) {
        ToolStanding::Failed
    } else {
        ToolStanding::Ready
    }
}

/// Whether a look is due: `CHECK_EVERY` after one that worked, `RETRY_AFTER_FAILURE` after
/// one that failed.
fn is_due(last_look: Option<(SystemTime, bool)>, now: SystemTime) -> bool {
    let Some((last, failed)) = last_look else { return true };
    let wait = if failed { RETRY_AFTER_FAILURE } else { CHECK_EVERY };
    // A clock set back counts as due.
    now.duration_since(last).map_or(true, |since| since >= wait)
}

/// How `cli`, found at `found` (`real` once links are followed), was installed; None when
/// Vixen can't tell, and so can't update it safely.
fn install_of(cli: Cli, found: &Path, real: &Path, home: &Path) -> Option<Install> {
    let text = real.to_string_lossy();
    // Before npm: a formula can carry its own node_modules.
    for (marker, cask) in [("/Cellar/", false), ("/Caskroom/", true)] {
        if let Some(at) = text.find(marker) {
            let name = text[at + marker.len()..].split('/').next().filter(|name| !name.is_empty())?;
            let prefix = PathBuf::from(&text[..at]);
            let folder = prefix.join(&marker[1..marker.len() - 1]).join(name);
            return Some(Install { method: Method::Homebrew { prefix, name: name.to_string(), cask }, folder });
        }
    }
    let package = format!("/lib/node_modules/{}/", cli.package);
    if let Some(at) = text.find(&package) {
        let prefix = PathBuf::from(&text[..at]);
        let folder = prefix.join("lib/node_modules").join(cli.package);
        return Some(Install { method: Method::Npm { prefix }, folder });
    }
    if cli.program == CLAUDE.program {
        let native = home.join(".local/share/claude");
        if real.starts_with(&native) || found == home.join(".local/bin/claude") {
            return Some(Install { method: Method::ClaudeUpdate, folder: native });
        }
        // The older install in Claude Code's own folder, which `claude update` also updates.
        let local = home.join(".claude/local");
        if real.starts_with(&local) {
            return Some(Install { method: Method::ClaudeUpdate, folder: local });
        }
    }
    None
}

/// Whether a process, by its command line as `pgrep -lf` shows it, runs `program`: it or its
/// interpreter's script is called that, or lives in one of `folders`.
fn runs(command: &str, program: &str, folders: &[PathBuf]) -> bool {
    command.split_whitespace().take(2).any(|word| {
        let name = word.rsplit('/').next().unwrap_or(word);
        name == program || folders.iter().any(|folder| Path::new(word).starts_with(folder))
    })
}

/// The pid and command line of each process in `pgrep -lf` output. A command line that
/// runs over several lines goes on in lines without a pid, which are left out.
fn processes(listing: &str) -> impl Iterator<Item = (u32, &str)> {
    listing.lines().filter_map(|line| {
        let (pid, command) = line.split_once(' ')?;
        Some((pid.parse().ok()?, command))
    })
}

/// The version in what a CLI's `--version` printed, such as `2.1.3` in `2.1.3 (Claude Code)`
/// or `codex-cli 0.46.0`.
fn version_in(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|word| word.trim_start_matches('v').trim_end_matches([',', ')', ';']))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        .map(str::to_string)
}

/// Whether `latest` is newer than `installed`. Only versions that compare as semver count:
/// without that, Vixen can't be sure an update doesn't go back.
fn is_newer(latest: &str, installed: Option<&str>) -> bool {
    let Some(installed) = installed else { return false };
    match (semver::Version::parse(latest.trim()), semver::Version::parse(installed.trim())) {
        (Ok(latest), Ok(installed)) => latest > installed,
        _ => false,
    }
}

/// What `brew outdated --json=v2` says about one formula or cask.
#[derive(Debug, PartialEq)]
enum Brewed {
    UpToDate,
    Newer(String),
    Pinned,
}

fn brew_outdated(json: &str, cask: bool) -> Result<Brewed, String> {
    let listing: serde_json::Value = serde_json::from_str(json).map_err(|_| "Homebrew's list of updates couldn't be read.".to_string())?;
    let Some(entry) = listing[if cask { "casks" } else { "formulae" }].as_array().and_then(|entries| entries.first()) else { return Ok(Brewed::UpToDate) };
    if entry["pinned"] == true {
        return Ok(Brewed::Pinned);
    }
    Ok(Brewed::Newer(entry["current_version"].as_str().unwrap_or_default().to_string()))
}

/// The end of what a failed command printed, on one line, for its error.
fn output_tail(output: &std::process::Output) -> String {
    let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = text.char_indices().rev().nth(OUTPUT_CHARS - 1).map_or(0, |(at, _)| at);
    text[start..].to_string()
}

/// Run `program` with `args` in its own process group, stopping it after `timeout`.
async fn run(program: &Path, args: &[&str], env: &[(String, String)], cwd: &Path, timeout: Duration) -> Result<std::process::Output, String> {
    let name = program.file_name().map_or_else(|| program.display().to_string(), |name| name.to_string_lossy().into_owned());
    let child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Vixen couldn't run {name}: {e}"))?;
    let pid = child.id().unwrap_or_default();
    let Ok(output) = tokio::time::timeout(timeout, child.wait_with_output()).await else {
        crate::process::signal_group(pid, libc::SIGKILL);
        return Err(format!("{name} took longer than {}, so Vixen stopped it.", how_long(timeout)));
    };
    output.map_err(|e| format!("{name} stopped: {e}"))
}

/// A timeout as Settings says it: `90 seconds`, `15 minutes`.
fn how_long(duration: Duration) -> String {
    match duration.as_secs() {
        seconds if seconds < 120 => format!("{seconds} seconds"),
        seconds => format!("{} minutes", seconds.div_ceil(60)),
    }
}

/// Run a command and give its output, or an error that quotes the end of what it printed.
async fn run_ok(program: &Path, args: &[&str], env: &[(String, String)], cwd: &Path, timeout: Duration) -> Result<String, String> {
    let output = run(program, args, env, cwd, timeout).await?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let name = program.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        Err(format!("{name} {} failed: {}", args.join(" "), output_tail(&output)))
    }
}

/// Whether any process on the Mac runs `program`, judged by `runs`. When the processes
/// can't be listed, it counts as running: then nothing updates under it.
async fn is_running(program: &str, folders: &[PathBuf]) -> bool {
    let listed = Command::new("/usr/bin/pgrep").args(["-l", "-f", "."]).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).output();
    let Ok(Ok(output)) = tokio::time::timeout(ASK_TIMEOUT, listed).await else { return true };
    // pgrep exits with 1 when nothing matched, which "." always does; anything else is a failure.
    if !output.status.success() {
        return true;
    }
    let mine = std::process::id();
    processes(&String::from_utf8_lossy(&output.stdout)).any(|(pid, command)| pid != mine && runs(command, program, folders))
}

/// A lock on updating `program` shared by every Vixen on this Mac, released when dropped;
/// None while another Vixen holds it.
fn lock_across_vixens(program: &str) -> Option<std::fs::File> {
    let path = std::env::temp_dir().join(format!("vixen-update-{program}.lock"));
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

/// What a look at a CLI found.
struct Looked {
    installed: bool,
    version: Option<String>,
    updater: Option<Updater>,
    outcome: Outcome,
    /// Whether it asked the network, and so counts towards when the next look is due.
    asked: bool,
}

impl Looked {
    fn missing() -> Self {
        Self { installed: false, version: None, updater: None, outcome: Outcome::NotLooked, asked: false }
    }
}

impl AgentManager {
    /// Look for newer coding CLIs and install them, in the background: soon after Vixen opens,
    /// then once a day, while Settings allows it. The versions installed are read either way.
    pub fn keep_coding_tools_updated(self: &Arc<Self>) {
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            if manager.launch_ready().await.is_err() {
                return;
            }
            for cli in TOOLS {
                manager.read_coding_tool(cli).await;
            }
            tokio::time::sleep(FIRST_LOOK_AFTER).await;
            loop {
                manager.update_coding_tools_due(&TOOLS).await;
                tokio::time::sleep(WAKE_EVERY).await;
            }
        });
    }

    /// One wake of the background loop: look at each of `tools` that is due, while Settings
    /// allows it. Switched off, nothing is asked.
    pub(super) async fn update_coding_tools_due(&self, tools: &[Cli]) {
        for cli in tools {
            // Read before each: switched off meanwhile, the rest wait.
            if !self.options.lock().unwrap().update_coding_tools {
                return;
            }
            self.update_coding_tool(*cli, false).await;
        }
    }

    /// Every coding CLI, as Settings shows it.
    pub fn coding_tools(&self) -> Vec<CodingToolView> {
        TOOLS.into_iter().map(|cli| self.coding_tool(cli)).collect()
    }

    /// One coding CLI, as Settings shows it.
    pub(super) fn coding_tool(&self, cli: Cli) -> CodingToolView {
        let states = self.coding_tools.states.lock().unwrap();
        let state = states.get(cli.program);
        CodingToolView {
            name: cli.name,
            program: cli.program,
            standing: state.map_or(ToolStanding::Missing, standing),
            version: state.and_then(|state| state.version.clone()),
            status: state.map(|state| status_text(state.installed, state.updater, &state.outcome)).unwrap_or_default(),
            checked_at: state.and_then(|state| state.checked_at),
        }
    }

    /// Update Now on the Settings page: look at `program` at once, whenever it last looked.
    pub async fn update_coding_tool_now(&self, program: &str) -> Result<Vec<CodingToolView>, String> {
        if !self.options.lock().unwrap().update_coding_tools {
            return Err("Switch on “Keep coding tools up to date” first.".into());
        }
        let cli = TOOLS.into_iter().find(|cli| cli.program == program).ok_or_else(|| format!("Vixen doesn't update {program}."))?;
        self.update_coding_tool(cli, true).await;
        Ok(self.coding_tools())
    }

    fn emit_coding_tools(&self) {
        self.host.emit(CHANGED_EVENT, json!(self.coding_tools()));
    }

    /// Where `cli` is installed; None when it isn't.
    fn coding_tool_path(&self, cli: Cli) -> Option<PathBuf> {
        if cli.program == CLAUDE.program { self.claude_path().filter(|path| shell_env::is_executable(path)) } else { self.cli_path(cli.program) }
    }

    fn home(&self) -> PathBuf {
        let env = self.login_env();
        env.iter().find(|(key, _)| key == "HOME").map_or_else(|| PathBuf::from("/"), |(_, home)| PathBuf::from(home))
    }

    /// The version `path` says it is, under a lease; None while it updates, or when it doesn't say.
    async fn version_of(&self, cli: Cli, path: &Path) -> Option<String> {
        let _lease = self.coding_tools.try_use(cli.program)?;
        self.ask_version(path).await
    }

    /// The version `path` says it is. The caller keeps it from updating meanwhile.
    async fn ask_version(&self, path: &Path) -> Option<String> {
        let output = run_ok(path, &["--version"], &self.login_env(), &self.data_dir, ASK_TIMEOUT).await.ok()?;
        version_in(&output)
    }

    /// Read where `cli` is, its version and how it updates, without asking the network.
    async fn read_coding_tool(&self, cli: Cli) {
        let looked = match self.coding_tool_path(cli) {
            None => Looked::missing(),
            Some(path) => {
                let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                let updater = install_of(cli, &path, &real, &self.home()).map(|install| install.method.updater());
                Looked { installed: true, version: self.version_of(cli, &path).await, updater, outcome: Outcome::NotLooked, asked: false }
            }
        };
        let mut states = self.coding_tools.states.lock().unwrap();
        let state = states.entry(cli.program).or_default();
        // A look that ran meanwhile knows more.
        if !state.busy && state.outcome == Outcome::NotLooked {
            (state.installed, state.version, state.updater) = (looked.installed, looked.version, looked.updater);
        }
        drop(states);
        self.emit_coding_tools();
    }

    /// Look for a newer `cli` and install it, unless another look at it runs now, or (when not
    /// `now`) the last one was too recent. Settings hears how it went.
    pub(super) async fn update_coding_tool(&self, cli: Cli, now: bool) {
        {
            let mut states = self.coding_tools.states.lock().unwrap();
            let state = states.entry(cli.program).or_default();
            if state.busy || (!now && !is_due(state.last_look, SystemTime::now())) {
                return;
            }
            state.busy = true;
        }
        self.emit_coding_tools();
        let looked = self.look_at_coding_tool(cli).await;
        {
            let mut states = self.coding_tools.states.lock().unwrap();
            let state = states.entry(cli.program).or_default();
            state.busy = false;
            (state.installed, state.updater) = (looked.installed, looked.updater);
            if looked.version.is_some() || !looked.installed {
                state.version = looked.version;
            }
            if looked.asked {
                state.last_look = Some((SystemTime::now(), matches!(looked.outcome, Outcome::Failed(_))));
                state.checked_at = Some(Stamp::now());
            }
            state.outcome = looked.outcome;
        }
        self.emit_coding_tools();
    }

    async fn look_at_coding_tool(&self, cli: Cli) -> Looked {
        // Until the login shell is read, no CLI can be found.
        if self.launch_ready().await.is_err() {
            return Looked::missing();
        }
        let Some(path) = self.coding_tool_path(cli) else { return Looked::missing() };
        let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let version = self.version_of(cli, &path).await;
        let Some(install) = install_of(cli, &path, &real, &self.home()) else {
            return Looked { installed: true, version, updater: None, outcome: Outcome::CantUpdate("Installed in a way Vixen can't update.".into()), asked: false };
        };
        let updater = Some(install.method.updater());
        let looked = |outcome, asked, version| Looked { installed: true, version, updater, outcome, asked };
        // Found in use when it came to installing: tried again at the next wake, not tomorrow.
        let installed = |(outcome, version): (Outcome, Option<String>)| {
            let asked = outcome != Outcome::InUse;
            Looked { installed: true, version, updater, outcome, asked }
        };
        // Before asking the network: an update couldn't run now anyway.
        if self.is_in_use(cli, &path, &install).await {
            return looked(Outcome::InUse, false, version);
        }
        let env = self.login_env();
        match &install.method {
            Method::ClaudeUpdate => {
                // `claude update` finds out itself whether there's a newer version.
                installed(self.install_update(cli, &path, &install, version, &path, &["update"], &env).await)
            }
            Method::Npm { prefix } => {
                let npm = Some(prefix.join("bin/npm")).filter(|npm| shell_env::is_executable(npm)).or_else(|| shell_env::find_executable("npm", &env, &[]));
                let Some(npm) = npm else {
                    return looked(Outcome::CantUpdate("Vixen can't find npm to update it with.".into()), false, version);
                };
                let mut env = env;
                env.extend(
                    [("npm_config_update_notifier", "false"), ("npm_config_fund", "false"), ("npm_config_audit", "false")].map(|(key, value)| (key.to_string(), value.to_string())),
                );
                let latest = match run_ok(&npm, &["view", cli.package, "version"], &env, &self.data_dir, ASK_TIMEOUT).await {
                    Ok(latest) => latest.trim().to_string(),
                    Err(error) => return looked(Outcome::Failed(format!("Vixen couldn't ask npm for the newest version. {error}")), true, version),
                };
                if !is_newer(&latest, version.as_deref()) {
                    return looked(Outcome::UpToDate, true, version);
                }
                let prefix = prefix.display().to_string();
                let wanted = format!("{}@{latest}", cli.package);
                installed(self.install_update(cli, &path, &install, version, &npm, &["install", "--global", "--prefix", &prefix, &wanted], &env).await)
            }
            Method::Homebrew { prefix, name, cask } => {
                let brew = prefix.join("bin/brew");
                if !shell_env::is_executable(&brew) {
                    return looked(Outcome::CantUpdate("Vixen can't find the Homebrew it came from.".into()), false, version);
                }
                let mut env = env;
                env.push(("HOMEBREW_NO_ENV_HINTS".into(), "1".into()));
                let kind = if *cask { "--cask" } else { "--formula" };
                let outdated = run_ok(&brew, &["outdated", "--json=v2", kind, name], &env, &self.data_dir, ASK_TIMEOUT).await.and_then(|json| brew_outdated(&json, *cask));
                match outdated {
                    Err(error) => looked(Outcome::Failed(format!("Vixen couldn't ask Homebrew for the newest version. {error}")), true, version),
                    Ok(Brewed::UpToDate) => looked(Outcome::UpToDate, true, version),
                    Ok(Brewed::Pinned) => looked(Outcome::CantUpdate("Pinned in Homebrew, so Vixen leaves it.".into()), true, version),
                    Ok(Brewed::Newer(_)) => installed(self.install_update(cli, &path, &install, version, &brew, &["upgrade", kind, name], &env).await),
                }
            }
        }
    }

    /// Whether anything uses `cli` now: something Vixen runs, or any process on the Mac.
    async fn is_in_use(&self, cli: Cli, path: &Path, install: &Install) -> bool {
        // Taken and let go at once: only to see whether anything holds a lease.
        if self.coding_tools.try_update(cli.program).is_none() {
            return true;
        }
        is_running(cli.program, &[install.folder.clone(), path.to_path_buf()]).await
    }

    /// Run `program` with `args` to update `cli`, holding its gate so nothing starts on it
    /// meanwhile, unless something uses it. Gives how it went and the version after.
    #[expect(clippy::too_many_arguments, reason = "each says something different about the update")]
    async fn install_update(
        &self,
        cli: Cli,
        path: &Path,
        install: &Install,
        before: Option<String>,
        program: &Path,
        args: &[&str],
        env: &[(String, String)],
    ) -> (Outcome, Option<String>) {
        let Some(_updating) = self.coding_tools.try_update(cli.program) else { return (Outcome::InUse, before) };
        let Some(_lock) = lock_across_vixens(cli.program) else { return (Outcome::InUse, before) };
        // Looked for again with the gate held: since then, nothing Vixen starts can run it.
        if is_running(cli.program, &[install.folder.clone(), path.to_path_buf()]).await {
            return (Outcome::InUse, before);
        }
        let result = run_ok(program, args, env, &self.data_dir, UPDATE_TIMEOUT).await;
        let after = self.ask_version(path).await;
        let outcome = match (result, &after) {
            (Ok(_), Some(after)) if before.as_ref() == Some(after) => Outcome::UpToDate,
            (Ok(_), Some(after)) => Outcome::Updated(after.clone()),
            (Ok(_), None) => Outcome::Failed(format!("{} doesn't start since its update. Reinstall it with “{}”.", cli.name, cli.install)),
            (Err(error), Some(after)) => Outcome::Failed(format!("The update failed, so {after} stays. {error}")),
            (Err(error), None) => Outcome::Failed(format!("The update failed and {} doesn't start. Reinstall it with “{}”. {error}", cli.name, cli.install)),
        };
        (outcome, after)
    }

    /// Start the agent, then do `then`. While its CLI updates, both happen once the update is
    /// done, and this returns at once: the conversation says it waits.
    pub(super) fn start_then(self: &Arc<Self>, id: &str, then: Then) -> Result<(), String> {
        // Waiting already: after what waits before it.
        let then = {
            let mut waiting = self.coding_tools.waiting.lock().unwrap();
            match waiting.get_mut(id) {
                Some(list) => {
                    list.push(then);
                    return Ok(());
                }
                None => then,
            }
        };
        let cli = match self.start(id)? {
            Started::Now => {
                then(self);
                return Ok(());
            }
            Started::AfterUpdate(cli) => cli,
        };
        match self.coding_tools.waiting.lock().unwrap().entry(id.to_string()) {
            hash_map::Entry::Occupied(mut list) => {
                list.get_mut().push(then);
                return Ok(());
            }
            hash_map::Entry::Vacant(list) => {
                list.insert(vec![then]);
            }
        }
        if let Ok(index) =
            self.update(id, |saved| saved.transcript.push(Entry::Notice { text: format!("{} is updating. The agent starts once it's done.", cli.name), is_error: false }))
        {
            self.emit_entry(id, index);
        }
        let (manager, id) = (self.clone(), id.to_string());
        tauri::async_runtime::spawn(async move {
            drop(manager.coding_tools.wait_to_use(cli.program).await);
            // Gone when the agent was stopped meanwhile.
            let Some(thens) = manager.coding_tools.waiting.lock().unwrap().remove(&id) else { return };
            let all: Then = Box::new(move |manager| thens.into_iter().for_each(|then| then(manager)));
            if let Err(error) = manager.start_then(&id, all) {
                manager.fail(&id, error);
            }
        });
        Ok(())
    }
}

/// The CLI an agent on `runtime` runs in; None for Vixen's engine.
pub(super) fn cli_of(runtime: Runtime) -> Option<Cli> {
    match runtime {
        Runtime::ClaudeCode => Some(CLAUDE),
        Runtime::Codex => Some(CODEX),
        Runtime::Gemini => Some(GEMINI),
        Runtime::Engine => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> PathBuf {
        PathBuf::from("/Users/ann")
    }

    fn install(cli: Cli, found: &str, real: &str) -> Option<Install> {
        install_of(cli, Path::new(found), Path::new(real), &home())
    }

    #[test]
    fn claude_codes_own_installer_updates_it_with_claude_update() {
        let native = install(CLAUDE, "/Users/ann/.local/bin/claude", "/Users/ann/.local/share/claude/versions/2.1.3").unwrap();
        assert_eq!(native, Install { method: Method::ClaudeUpdate, folder: home().join(".local/share/claude") });
        let local = install(CLAUDE, "/Users/ann/.claude/local/claude", "/Users/ann/.claude/local/node_modules/@anthropic-ai/claude-code/cli.js").unwrap();
        assert_eq!(local.method, Method::ClaudeUpdate, "the older install in its own folder");
        assert_eq!(install(CODEX, "/Users/ann/.local/bin/codex", "/Users/ann/.local/share/claude/versions/2.1.3"), None, "only Claude Code has that updater");
    }

    #[test]
    fn a_global_npm_install_updates_with_npm_into_its_own_prefix() {
        let brewed_node = install(CODEX, "/opt/homebrew/bin/codex", "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js").unwrap();
        assert_eq!(brewed_node, Install { method: Method::Npm { prefix: "/opt/homebrew".into() }, folder: "/opt/homebrew/lib/node_modules/@openai/codex".into() });
        let nvm = install(GEMINI, "/Users/ann/.nvm/versions/node/v22.1.0/bin/gemini", "/Users/ann/.nvm/versions/node/v22.1.0/lib/node_modules/@google/gemini-cli/dist/index.js");
        assert_eq!(nvm.unwrap().method, Method::Npm { prefix: "/Users/ann/.nvm/versions/node/v22.1.0".into() });
        let claude = install(CLAUDE, "/usr/local/bin/claude", "/usr/local/lib/node_modules/@anthropic-ai/claude-code/cli.js");
        assert_eq!(claude.unwrap().method, Method::Npm { prefix: "/usr/local".into() });
    }

    #[test]
    fn a_homebrew_formula_or_cask_updates_with_homebrew_even_when_it_carries_node_modules() {
        let formula = install(GEMINI, "/opt/homebrew/bin/gemini", "/opt/homebrew/Cellar/gemini-cli/0.11.0/libexec/lib/node_modules/@google/gemini-cli/dist/index.js").unwrap();
        assert_eq!(
            formula,
            Install { method: Method::Homebrew { prefix: "/opt/homebrew".into(), name: "gemini-cli".into(), cask: false }, folder: "/opt/homebrew/Cellar/gemini-cli".into() }
        );
        let cask = install(CODEX, "/opt/homebrew/bin/codex", "/opt/homebrew/Caskroom/codex/0.46.0/codex-aarch64-apple-darwin").unwrap();
        assert_eq!(cask.method, Method::Homebrew { prefix: "/opt/homebrew".into(), name: "codex".into(), cask: true });
        let intel = install(CLAUDE, "/usr/local/bin/claude", "/usr/local/Caskroom/claude-code/2.1.3/claude").unwrap();
        assert_eq!(intel.folder, PathBuf::from("/usr/local/Caskroom/claude-code"));
    }

    #[test]
    fn a_cli_installed_any_other_way_is_left_alone() {
        assert_eq!(install(CODEX, "/usr/local/bin/codex", "/usr/local/bin/codex"), None, "copied by hand");
        assert_eq!(install(CODEX, "/Users/ann/.bun/bin/codex", "/Users/ann/.bun/install/global/node_modules/@openai/codex/bin/codex.js"), None, "bun");
        assert_eq!(install(GEMINI, "/Users/ann/Library/pnpm/gemini", "/Users/ann/Library/pnpm/global/5/node_modules/@google/gemini-cli/dist/index.js"), None, "pnpm");
        assert_eq!(install(CODEX, "/usr/local/bin/codex", "/usr/local/lib/node_modules/@someone/codex/bin.js"), None, "another package by that name");
        assert_eq!(install(CLAUDE, "/opt/homebrew/bin/claude", "/opt/homebrew/Cellar//x"), None, "a Homebrew path without a name");
    }

    #[test]
    fn a_process_runs_a_cli_by_its_name_or_from_its_folder() {
        let folders = [PathBuf::from("/opt/homebrew/lib/node_modules/@openai/codex")];
        assert!(runs("codex", "codex", &folders), "typed in a terminal");
        assert!(runs("/opt/homebrew/bin/codex app-server", "codex", &folders), "an agent");
        assert!(runs("node /opt/homebrew/bin/codex exec", "codex", &folders), "through its interpreter");
        assert!(runs("/opt/homebrew/lib/node_modules/@openai/codex/vendor/aarch64-apple-darwin/codex/codex-real --x", "codex", &folders), "its own binary");
        assert!(!runs("vim notes/codex.md", "codex", &folders));
        assert!(!runs("/bin/zsh -c cat codex", "codex", &folders), "only the program and its script count");
        assert!(!runs("/opt/homebrew/bin/codex-helper", "codex", &folders));
    }

    #[test]
    fn processes_are_read_from_pgrep_skipping_lines_that_go_on_a_command() {
        let listing = "1 /sbin/launchd\n42 node /opt/homebrew/bin/gemini\nphp artisan tinker\n  more\n77 claude -p\n";
        assert_eq!(processes(listing).collect::<Vec<_>>(), [(1, "/sbin/launchd"), (42, "node /opt/homebrew/bin/gemini"), (77, "claude -p")]);
    }

    #[test]
    fn versions_are_read_from_what_each_cli_prints() {
        assert_eq!(version_in("2.1.3 (Claude Code)\n").as_deref(), Some("2.1.3"));
        assert_eq!(version_in("codex-cli 0.46.0").as_deref(), Some("0.46.0"));
        assert_eq!(version_in("0.11.0\n").as_deref(), Some("0.11.0"));
        assert_eq!(version_in("v1.2.3-beta.1,").as_deref(), Some("1.2.3-beta.1"));
        assert_eq!(version_in("usage: tool [options]"), None);
    }

    #[test]
    fn only_a_higher_version_both_sides_agree_on_is_installed() {
        assert!(is_newer("0.47.0", Some("0.46.0")));
        assert!(is_newer("0.10.0\n", Some("0.9.9")), "compared as numbers");
        assert!(!is_newer("0.46.0", Some("0.46.0")));
        assert!(!is_newer("0.45.0", Some("0.46.0")), "never back");
        assert!(!is_newer("0.47.0", Some("0.48.0-nightly.1")), "a newer nightly stays");
        assert!(!is_newer("0.47.0", None), "without knowing what's installed, nothing is");
        assert!(!is_newer("latest", Some("0.46.0")));
    }

    #[test]
    fn homebrew_says_whether_a_newer_version_waits() {
        let formula = r#"{"formulae":[{"name":"gemini-cli","installed_versions":["0.10.0"],"current_version":"0.11.0","pinned":false}],"casks":[]}"#;
        assert_eq!(brew_outdated(formula, false), Ok(Brewed::Newer("0.11.0".into())));
        assert_eq!(brew_outdated(r#"{"formulae":[],"casks":[]}"#, false), Ok(Brewed::UpToDate));
        let cask = r#"{"formulae":[],"casks":[{"name":"codex","installed_versions":["0.45.0"],"current_version":"0.46.0"}]}"#;
        assert_eq!(brew_outdated(cask, true), Ok(Brewed::Newer("0.46.0".into())));
        assert_eq!(brew_outdated(cask, false), Ok(Brewed::UpToDate), "a formula of that name isn't the cask");
        let pinned = r#"{"formulae":[{"name":"gemini-cli","current_version":"0.11.0","pinned":true}],"casks":[]}"#;
        assert_eq!(brew_outdated(pinned, false), Ok(Brewed::Pinned));
        assert!(brew_outdated("Error: No available formula", false).is_err());
    }

    #[test]
    fn looks_once_a_day_and_after_a_failure_waits_hours_before_trying_again() {
        let now = SystemTime::now();
        assert!(is_due(None, now), "the first look");
        assert!(!is_due(Some((now - Duration::from_hours(23), false)), now));
        assert!(is_due(Some((now - CHECK_EVERY, false)), now));
        assert!(!is_due(Some((now - Duration::from_mins(11), true)), now), "a failure isn't tried at every wake");
        assert!(!is_due(Some((now - RETRY_AFTER_FAILURE + Duration::from_secs(1), true)), now));
        assert!(is_due(Some((now - RETRY_AFTER_FAILURE, true)), now));
        assert!(is_due(Some((now + Duration::from_mins(5), false)), now), "a clock set back");
    }

    #[test]
    fn settings_says_how_a_cli_updates_and_how_the_last_update_went() {
        assert_eq!(status_text(false, None, &Outcome::NotLooked), "Not installed.");
        assert_eq!(status_text(true, Some(Updater::Npm), &Outcome::NotLooked), "Updates with npm.");
        assert_eq!(status_text(true, Some(Updater::Claude), &Outcome::NotLooked), "Updates with its own updater.");
        assert_eq!(status_text(true, Some(Updater::Homebrew), &Outcome::Updated("0.11.0".into())), "Updated to 0.11.0.");
        assert_eq!(status_text(true, Some(Updater::Npm), &Outcome::InUse), "Updates once nothing is using it.");
        assert_eq!(status_text(true, Some(Updater::Npm), &Outcome::Failed("The update failed, so 0.46.0 stays.".into())), "The update failed, so 0.46.0 stays.");
    }

    #[test]
    fn a_failed_commands_error_quotes_the_end_of_what_it_said_on_one_line() {
        use std::os::unix::process::ExitStatusExt;
        let output = std::process::Output {
            status: std::process::ExitStatus::from_raw(256),
            stdout: b"fetching\n".to_vec(),
            stderr: format!("{}\nnpm ERR! network\n", "x".repeat(400)).into_bytes(),
        };
        let tail = output_tail(&output);
        assert!(tail.ends_with("npm ERR! network"), "{tail}");
        assert_eq!(tail.chars().count(), OUTPUT_CHARS);
        assert!(!tail.contains('\n'));
        assert_eq!(how_long(Duration::from_secs(90)), "90 seconds");
        assert_eq!(how_long(UPDATE_TIMEOUT), "15 minutes");
    }

    #[tokio::test]
    async fn an_update_has_the_gate_only_while_nothing_uses_the_cli_and_nothing_starts_on_it_meanwhile() {
        let tools = CodingTools::default();
        let lease = tools.try_use("gated").unwrap();
        assert!(tools.try_update("gated").is_none(), "in use");
        let second = tools.try_use("gated").expect("many agents share it");
        drop((lease, second));
        let updating = tools.try_update("gated").expect("nothing uses it now");
        assert!(tools.try_update("gated").is_none(), "never two updates of one CLI");
        assert!(tools.try_use("gated").is_none(), "nothing starts on it mid-update");
        assert!(tools.try_use("other").is_some(), "other CLIs are free");
        let waiting = tokio::spawn(async move { tools.wait_to_use("gated").await });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "a start waits for the update");
        drop(updating);
        tokio::time::timeout(Duration::from_secs(5), waiting).await.expect("and goes on once it's done").unwrap();
    }
}

//! Makes a fresh worktree usable straight away: the untracked files and installed
//! dependencies of the main checkout are copied in, so the agent can run tests, and the
//! project's own setup steps run.

use super::actions::{self, ProjectAction};
use super::environment::StartSnapshot;
use super::project_defaults::ProjectDefaults;
use super::pull_request::MERGE_METHODS;
use crate::engine::rules::Rules;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Untracked files copied as they are, unless the project says otherwise.
const FILES: &[&str] = &[".env", ".env.testing"];

/// Installed dependencies and build output. Copied, never symlinked: Composer's
/// autoloader resolves its real path, so a symlinked `vendor` would load the main
/// checkout's classes instead of the agent's.
const FOLDERS: &[&str] = &["vendor", "node_modules", "public/build"];

/// The file cargo puts in a folder of build output, which tells Vixen it is one.
const CACHE_TAG: &str = "CACHEDIR.TAG";
/// Folders never looked into for a Rust project: they hold no `Cargo.toml` of the project's own.
const NOT_PROJECTS: &[&str] = &["node_modules", "vendor", "target"];

/// A setup script in the project's folder, run in every new worktree. The project's own copy
/// runs, never the worktree's, which its agent may have changed.
pub const REPO_SCRIPT: &str = ".vixen/setup.sh";
/// A teardown script in the project's folder, run in a worktree before it goes away. As with
/// setup, the project's own copy runs.
pub const REPO_TEARDOWN: &str = ".vixen/teardown.sh";
/// How long a setup script or a check may run, unless Settings says otherwise.
pub const DEFAULT_SCRIPT_TIMEOUT: Duration = Duration::from_mins(15);
/// How long what a script printed last may take to arrive once it ended.
const LAST_OUTPUT: Duration = Duration::from_secs(1);
/// How long a teardown script may run: the worktree waits for it before it goes away.
pub const TEARDOWN_TIMEOUT: Duration = Duration::from_mins(2);
/// The longest script a project's settings keep.
const MAX_SCRIPT_LENGTH: usize = 20_000;
/// What a script stopped before it finished says.
pub const STOPPED: &str = "Stopped.";
/// How many times in a row the check may fail before Vixen stops sending it back to the agent.
pub const CHECK_TRIES: &[u32] = &[1, 2, 3, 5, 10];
const MAX_SCRIPT_OUTPUT: usize = 20_000;

/// How a project's worktrees are set up and its app run. Kept per project in Vixen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct ProjectSettings {
    /// Untracked files to copy from the main checkout.
    pub copy_files: Vec<String>,
    /// Folders to copy (as APFS clones) from the main checkout.
    pub copy_folders: Vec<String>,
    /// Shell commands run in each new worktree, after copying and before the agent starts.
    pub setup_script: String,
    /// Shell commands run in a worktree before it goes away: when its task is archived,
    /// discarded or merged. Stops what setup started, such as containers.
    pub teardown_script: String,
    /// Give each agent's app a database of its own.
    pub own_database: bool,
    /// What that database starts as a copy of. `None`, also in older settings, starts it empty.
    pub start_snapshot: Option<StartSnapshot>,
    /// How to run the app for a preview; empty guesses from the project's files.
    pub dev_command: String,
    /// Start each task's app by itself: `None` (and older settings) follow the Settings page.
    pub auto_start_dev_server: Option<bool>,
    /// Clone a Rust project's `target` into each new worktree, so its first build is quick.
    pub clone_build_output: bool,
    /// What its agents may do without asking, and what they may never do.
    pub rules: Rules,
    /// Shell commands run in the worktree when an agent's turn ends, such as `npm test`: a
    /// failure goes back to the agent. Empty runs no check.
    pub check_command: String,
    /// How many times in a row the check may fail before Vixen stops sending it back. One of `CHECK_TRIES`.
    pub check_tries: u32,
    /// How its pull requests merge: one of `pull_request::MERGE_METHODS`. Empty, also in older
    /// settings, follows the Settings page.
    pub merge_method: String,
    /// The user's own commands, to run in a task from its side panel, ⌘K or a shortcut. Older
    /// settings have none.
    pub actions: Vec<ProjectAction>,
    /// What its agents start with instead of what the Settings page says. Older settings follow
    /// that page.
    pub defaults: ProjectDefaults,
    /// The version of each language it runs with, by the language's id: see
    /// `languages::Picks`. One without a pick, as all are in older settings, follows what the
    /// project's files ask for.
    pub languages: crate::languages::Picks,
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            copy_files: FILES.iter().map(std::string::ToString::to_string).collect(),
            copy_folders: FOLDERS.iter().map(std::string::ToString::to_string).collect(),
            setup_script: String::new(),
            teardown_script: String::new(),
            own_database: true,
            start_snapshot: None,
            dev_command: String::new(),
            auto_start_dev_server: None,
            clone_build_output: true,
            rules: Rules::default(),
            check_command: String::new(),
            check_tries: 3,
            merge_method: String::new(),
            actions: Vec::new(),
            defaults: ProjectDefaults::default(),
            languages: crate::languages::Picks::new(),
        }
    }
}

impl ProjectSettings {
    pub fn validate(&self) -> Result<(), String> {
        for path in self.copy_files.iter().chain(&self.copy_folders) {
            let relative = Path::new(path.trim());
            if path.trim().is_empty() || relative.is_absolute() || relative.components().any(|part| matches!(part, Component::ParentDir)) {
                return Err(format!("“{path}” must be a path inside the project."));
            }
        }
        if self.setup_script.len() > MAX_SCRIPT_LENGTH
            || self.teardown_script.len() > MAX_SCRIPT_LENGTH
            || self.check_command.len() > MAX_SCRIPT_LENGTH
            || self.dev_command.len() > 5_000
        {
            return Err("That script is too long.".into());
        }
        if !CHECK_TRIES.contains(&self.check_tries) {
            return Err("Pick how many tries the check gets from the list.".into());
        }
        if !self.merge_method.is_empty() && !MERGE_METHODS.contains(&self.merge_method.as_str()) {
            return Err("Pick how pull requests merge from the list.".into());
        }
        actions::validate(&self.actions)?;
        self.defaults.validate()?;
        crate::languages::check_picks(&self.languages)?;
        self.rules.validate()
    }
}

pub fn copy(project: &Path, worktree: &Path, settings: &ProjectSettings) -> Result<Vec<String>, String> {
    let mut copied = Vec::new();

    for file in settings.copy_files.iter().map(|file| file.trim()) {
        let (source, target) = (project.join(file), worktree.join(file));
        if source.is_file() && !target.exists() {
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::copy(&source, &target).map_err(|e| format!("Couldn't copy {file}: {e}"))?;
            copied.push(file.to_string());
        }
    }

    for folder in settings.copy_folders.iter().map(|folder| folder.trim()) {
        let (source, target) = (project.join(folder), worktree.join(folder));
        if source.is_dir() && !target.exists() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            clone_folder(&source, &target).map_err(|e| format!("Couldn't copy {folder}: {e}"))?;
            copied.push(folder.to_string());
        }
    }

    let outputs = if settings.clone_build_output { build_outputs(project) } else { Vec::new() };
    for output in outputs {
        let target = worktree.join(&output);
        // Only for a crate the branch has too; and a folder the settings copy, or one the
        // worktree has already, is left as it is.
        if target.exists() || !target.with_file_name("Cargo.toml").is_file() {
            continue;
        }
        let source = project.join(&output);
        // `cp -c` quietly copies where it can't clone, so one file is cloned first to find out.
        let Some(workspace) = clone_workspace(worktree).filter(|workspace| clones(&source.join(CACHE_TAG), workspace)) else { continue };
        let _ = std::fs::remove_file(&workspace);
        std::thread::spawn(move || clone_build_output(&source, &target, &workspace));
        copied.push(format!("{} (in the background)", output.display()));
    }

    Ok(copied)
}

/// The project's Rust build output, relative to it: `target` beside a `Cargo.toml`, in the
/// project's folder or one below it (such as `src-tauri`), as cargo tagged it.
fn build_outputs(project: &Path) -> Vec<PathBuf> {
    let mut places = vec![PathBuf::new()];
    let below = std::fs::read_dir(project).into_iter().flatten().flatten().filter(|entry| entry.path().is_dir()).map(|entry| entry.file_name());
    places.extend(below.filter(|name| !name.to_string_lossy().starts_with('.') && !NOT_PROJECTS.contains(&name.to_string_lossy().as_ref())).map(PathBuf::from));
    places.sort();
    places
        .into_iter()
        .filter(|place| project.join(place).join("Cargo.toml").is_file() && project.join(place).join("target").join(CACHE_TAG).is_file())
        .map(|place| place.join("target"))
        .collect()
}

/// Where a clone is made before it moves into the worktree: in the worktree's own folder
/// inside the repository's `.git`, which git never lists and removes with the worktree.
fn clone_workspace(worktree: &Path) -> Option<PathBuf> {
    let git_dir = super::git::run(worktree, &["rev-parse", "--path-format=absolute", "--git-dir"]).ok()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_nanos()).unwrap_or_default();
    Some(Path::new(git_dir.trim()).join(format!("vixen-build-output-{stamp}")))
}

/// Give a new worktree the project's build output, so its first build compiles only what
/// differs. An APFS clone, with each file's time kept: cargo compares those times with the
/// sources', so a copy dated now would pass for a build of the worktree's own code. Made
/// aside and moved in whole, so a half-made one never counts as built; if a build has made
/// the folder meanwhile, the clone is dropped. Only started where clones work: a full copy
/// of build output takes many gigabytes.
fn clone_build_output(source: &Path, target: &Path, workspace: &Path) {
    let _ = std::fs::remove_dir_all(workspace);
    let cloned = Command::new("/bin/cp").arg("-Rcp").arg(source).arg(workspace).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success());
    if !cloned || std::fs::rename(workspace, target).is_err() {
        let _ = std::fs::remove_dir_all(workspace);
    }
}

/// What a setup script did.
#[derive(Debug, PartialEq)]
pub struct ScriptRun {
    pub ok: bool,
    pub output: String,
}

/// Empty `folder` so git can make a worktree there: what's in it moves to a folder beside
/// it, which `put_back` puts back afterwards. None if it was empty already.
pub fn clear_folder(folder: &Path) -> Result<Option<PathBuf>, String> {
    let entries: Vec<_> = std::fs::read_dir(folder).map_err(|e| format!("Couldn't read {}: {e}", folder.display()))?.flatten().collect();
    if entries.is_empty() {
        return Ok(None);
    }
    let mut aside = folder.as_os_str().to_owned();
    aside.push(".before-setup");
    let aside = PathBuf::from(aside);
    std::fs::create_dir_all(&aside).map_err(|e| e.to_string())?;
    for entry in entries {
        std::fs::rename(entry.path(), aside.join(entry.file_name())).map_err(|e| format!("Couldn't move {} aside: {e}", entry.path().display()))?;
    }
    Ok(Some(aside))
}

/// Move what `clear_folder` set aside back into `folder`, over what's there now.
pub fn put_back(aside: &Path, folder: &Path) {
    for entry in std::fs::read_dir(aside).into_iter().flatten().flatten() {
        let target = folder.join(entry.file_name());
        if entry.path().is_dir() && target.is_dir() {
            put_back(&entry.path(), &target);
        } else {
            if target.is_dir() {
                let _ = std::fs::remove_dir_all(&target);
            }
            let _ = std::fs::rename(entry.path(), &target);
        }
    }
    let _ = std::fs::remove_dir_all(aside);
}

/// The scripts to run, in order, to set up or tear down a worktree: the project's `steps` from
/// Vixen's settings, under `label`, then the project's own `file` (`REPO_SCRIPT` or
/// `REPO_TEARDOWN`). Each is its name, its text and the file it came from.
///
/// The file is read from the project's folder, never from the worktree: the agent can change
/// its worktree's copy, and teardown runs most often when its work is thrown away.
pub fn scripts(label: &str, steps: &str, project: &Path, file: &'static str) -> Vec<(String, String, Option<&'static str>)> {
    let mut scripts = Vec::new();
    if !steps.trim().is_empty() {
        scripts.push((label.to_string(), steps.to_string(), None));
    }
    if let Ok(text) = std::fs::read_to_string(project.join(file)) {
        scripts.push((file.to_string(), text, Some(file)));
    }
    scripts
}

/// Run one setup or teardown script with bash in the worktree, with the agent's environment
/// variables, for at most `timeout`. A script from a file gets its name, relative to the
/// worktree, as `$0`, as if it ran from there.
pub async fn run_script(script: &str, file: Option<&str>, worktree: &Path, env: &[(String, String)], timeout: Duration) -> ScriptRun {
    run_script_until(script, file, worktree, env, timeout, |_| {}, std::future::pending()).await
}

/// `run_script`, stopped with everything it started once `stop` resolves. `started` hears its
/// process group, so a caller can stop it at once without waiting for this to run again.
pub async fn run_script_until(
    script: &str,
    file: Option<&str>,
    worktree: &Path,
    env: &[(String, String)],
    timeout: Duration,
    started: impl FnOnce(u32),
    stop: impl Future<Output = ()>,
) -> ScriptRun {
    let child = tokio::process::Command::new("/bin/bash")
        .args(["-c", script])
        .args(file)
        .current_dir(worktree)
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => return ScriptRun { ok: false, output: format!("Couldn't start bash: {error}") },
    };
    let pid = child.id();
    if let Some(pid) = pid {
        started(pid);
    }
    let mut printed = [Printed::read(child.stdout.take()), Printed::read(child.stderr.take())];
    // Until bash itself ends: what it left running in the background may keep its output open.
    let ended = async {
        let status = child.wait().await;
        for printed in &mut printed {
            printed.finish().await;
        }
        status
    };
    let finished = tokio::select! {
        // First, as a script killed to stop it has ended too.
        biased;
        () = stop => {
            if let Some(pid) = pid {
                crate::process::signal_group(pid, libc::SIGKILL);
            }
            return ScriptRun { ok: false, output: STOPPED.into() };
        }
        finished = tokio::time::timeout(timeout, ended) => finished,
    };
    match finished {
        Ok(Ok(status)) => {
            let text: String = printed.iter().map(Printed::take).collect();
            let text = if text.chars().count() > MAX_SCRIPT_OUTPUT {
                let tail: String = text.chars().rev().take(MAX_SCRIPT_OUTPUT).collect::<Vec<_>>().into_iter().rev().collect();
                format!("…{tail}")
            } else {
                text
            };
            let ok = status.success();
            let text = if ok { text } else { format!("{}\nExit code {}.", text.trim_end(), status.code().map(|c| c.to_string()).unwrap_or_else(|| "?".into())) };
            ScriptRun { ok, output: text.trim().to_string() }
        }
        Ok(Err(error)) => ScriptRun { ok: false, output: error.to_string() },
        Err(_) => {
            if let Some(pid) = pid {
                crate::process::signal_group(pid, libc::SIGKILL);
            }
            ScriptRun { ok: false, output: format!("The script was stopped after {} minutes.", timeout.as_secs() / 60) }
        }
    }
}

/// What a script prints to one of its pipes.
struct Printed {
    /// None once it was taken: what a program left in the background prints after is dropped.
    text: Arc<Mutex<Option<Vec<u8>>>>,
    reading: tokio::task::JoinHandle<()>,
}

impl Printed {
    fn read(pipe: Option<impl tokio::io::AsyncRead + Unpin + Send + 'static>) -> Self {
        use tokio::io::AsyncReadExt;
        let text = Arc::new(Mutex::new(Some(Vec::new())));
        let into = text.clone();
        // On to the end, also after the script: closing the pipe could end what it left running.
        let reading = tokio::spawn(async move {
            let Some(mut pipe) = pipe else { return };
            let mut buffer = vec![0; 16 * 1024];
            while let Ok(size @ 1..) = pipe.read(&mut buffer).await {
                if let Some(text) = into.lock().unwrap().as_mut() {
                    text.extend_from_slice(&buffer[..size]);
                }
            }
        });
        Self { text, reading }
    }

    /// Wait for what the script printed last, but not for what it left running.
    async fn finish(&mut self) {
        let _ = tokio::time::timeout(LAST_OUTPUT, &mut self.reading).await;
    }

    fn take(&self) -> String {
        String::from_utf8_lossy(&self.text.lock().unwrap().take().unwrap_or_default()).into_owned()
    }
}

/// Whether `from` can be cloned as `to`: both on one APFS volume. Leaves the clone at `to`.
fn clones(from: &Path, to: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let (Ok(from), Ok(to)) = (std::ffi::CString::new(from.as_os_str().as_bytes()), std::ffi::CString::new(to.as_os_str().as_bytes())) else {
        return false;
    };
    // Both are valid C strings that live through the call.
    unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) == 0 }
}

/// `cp -c` makes an APFS clone: instant and taking no extra disk space until a file changes.
/// `-p` keeps each file's time, which build tools compare with their sources'.
fn clone_folder(source: &Path, target: &Path) -> Result<(), String> {
    let attempt = |flags: &str| {
        Command::new("/bin/cp")
            .arg(flags)
            .arg(source)
            .arg(target)
            .output()
            .map_err(|e| e.to_string())
            .and_then(|output| if output.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&output.stderr).trim().to_string()) })
    };

    attempt("-Rcp").or_else(|_| {
        let _ = std::fs::remove_dir_all(target);
        attempt("-Rp")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_saved_before_the_check_load_without_one_and_three_tries() {
        let old: ProjectSettings = serde_json::from_str(r#"{"copy_files":[".env"],"setup_script":"npm ci","own_database":false}"#).unwrap();
        assert_eq!(old.check_command, "");
        assert_eq!(old.check_tries, 3);
        assert!(old.validate().is_ok());
        assert!(ProjectSettings { check_tries: 4, ..ProjectSettings::default() }.validate().is_err(), "tries come from the list");
    }

    #[test]
    fn a_project_saved_before_it_could_pick_how_to_merge_follows_the_settings_page() {
        let old = r#"{"id":"p1","name":"shop","path":"/code/shop","base_branch":"main","settings":{"copy_files":[".env"],"check_command":"npm test","check_tries":5}}"#;
        let old: super::super::Project = serde_json::from_str(old).unwrap();
        assert_eq!((old.settings.merge_method.as_str(), old.settings.check_tries), ("", 5));
        assert!(old.settings.validate().is_ok());
        let picks = |method: &str| ProjectSettings { merge_method: method.into(), ..ProjectSettings::default() }.validate();
        assert!(MERGE_METHODS.iter().all(|method| picks(method).is_ok()));
        assert!(picks("--admin").unwrap_err().contains("from the list"));
    }

    #[test]
    fn a_project_saved_before_tasks_could_start_with_a_snapshot_starts_them_empty() {
        let old = r#"{"id":"p1","name":"shop","path":"/code/shop","base_branch":"main","settings":{"copy_files":[".env"],"own_database":true,"merge_method":"squash"}}"#;
        let old: super::super::Project = serde_json::from_str(old).unwrap();
        assert_eq!((old.settings.own_database, old.settings.start_snapshot), (true, None));
        let picked: ProjectSettings = serde_json::from_str(r#"{"start_snapshot":{"service":"postgres","database":"shop","snapshot":"1765880000000.dump"}}"#).unwrap();
        assert_eq!(picked.start_snapshot.unwrap().database, "shop");
    }

    #[test]
    fn files_in_the_way_of_a_worktree_are_moved_aside_and_put_back_on_top() {
        let folder = std::env::temp_dir().join(format!("vixen-setup-clear-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(clear_folder(&folder).unwrap(), None, "an empty folder stays as it is");

        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::fs::write(folder.join("src/new.rs"), "made before").unwrap();
        std::fs::write(folder.join("notes.txt"), "mine").unwrap();
        let aside = clear_folder(&folder).unwrap().expect("set aside");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);

        // What git checks out meanwhile stays, and what was set aside goes on top.
        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::fs::write(folder.join("src/main.rs"), "checked out").unwrap();
        std::fs::write(folder.join("notes.txt"), "checked out").unwrap();
        put_back(&aside, &folder);
        assert_eq!(std::fs::read_to_string(folder.join("src/main.rs")).unwrap(), "checked out");
        assert_eq!(std::fs::read_to_string(folder.join("src/new.rs")).unwrap(), "made before");
        assert_eq!(std::fs::read_to_string(folder.join("notes.txt")).unwrap(), "mine");
        assert!(!aside.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn settings_saved_before_rules_load_without_any() {
        let saved = r#"{"copy_files":[".env"],"copy_folders":[],"setup_script":"","own_database":false,"dev_command":""}"#;
        let settings: ProjectSettings = serde_json::from_str(saved).unwrap();
        assert_eq!(settings.rules, Rules::default());
        assert!(!settings.own_database);
        assert_eq!(settings.teardown_script, "", "and without a teardown script");
        assert!(settings.clone_build_output, "and with build output cloned");
        assert_eq!(settings.auto_start_dev_server, None, "and auto-start as the Settings page says");
    }

    #[tokio::test]
    async fn a_script_that_runs_too_long_is_stopped_and_says_so() {
        let dir = std::env::temp_dir().join(format!("vixen-setup-timeout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let run = run_script("sleep 30", None, &dir, &env, Duration::from_millis(200)).await;
        assert!(!run.ok && run.output.starts_with("The script was stopped after"), "{}", run.output);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_script_ends_when_bash_does_even_if_something_it_started_runs_on() {
        let dir = std::env::temp_dir().join(format!("vixen-setup-background-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let group = std::sync::atomic::AtomicU32::new(0);
        let started = |pid| group.store(pid, std::sync::atomic::Ordering::SeqCst);
        let run = run_script_until("sleep 60 & echo ready", None, &dir, &env, Duration::from_secs(30), started, std::future::pending()).await;
        assert_eq!(run, ScriptRun { ok: true, output: "ready".into() });
        let group = group.into_inner();
        assert!(crate::process::group_alive(group), "a server it started stays up for the agent");
        crate::process::signal_group(group, libc::SIGKILL);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_teardown_script_too_long_to_keep_is_refused() {
        let settings = ProjectSettings { teardown_script: "x".repeat(MAX_SCRIPT_LENGTH + 1), ..ProjectSettings::default() };
        assert_eq!(settings.validate().unwrap_err(), "That script is too long.");
    }

    #[test]
    fn a_rule_that_cant_be_read_is_refused_with_how_to_write_it() {
        let settings = ProjectSettings { rules: Rules { allow: vec![], deny: vec!["rm -rf".into()] }, ..ProjectSettings::default() };
        assert!(settings.validate().unwrap_err().contains("start it with a tool's name"));
    }

    #[test]
    fn copies_env_files_and_dependency_folders() {
        let root = std::env::temp_dir().join(format!("vixen-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (project, worktree) = (root.join("project"), root.join("worktree"));
        std::fs::create_dir_all(project.join("vendor/composer")).unwrap();
        std::fs::create_dir_all(project.join("public/build")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(project.join(".env"), "APP_KEY=secret\n").unwrap();
        std::fs::write(project.join("vendor/composer/autoload.php"), "<?php\n").unwrap();
        std::fs::write(project.join("public/build/manifest.json"), "{}").unwrap();

        let copied = copy(&project, &worktree, &ProjectSettings::default()).unwrap();

        assert_eq!(copied, vec![".env", "vendor", "public/build"]);
        assert_eq!(std::fs::read_to_string(worktree.join(".env")).unwrap(), "APP_KEY=secret\n");
        assert!(worktree.join("vendor/composer/autoload.php").is_file());
        assert!(!worktree.join("vendor").is_symlink(), "vendor must be a real copy");
        assert!(worktree.join("public/build/manifest.json").is_file());

        // A worktree that already has them is left alone.
        std::fs::write(worktree.join(".env"), "CHANGED=1\n").unwrap();
        assert!(copy(&project, &worktree, &ProjectSettings::default()).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(worktree.join(".env")).unwrap(), "CHANGED=1\n");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn copies_what_the_project_settings_name() {
        let root = std::env::temp_dir().join(format!("vixen-setup-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (project, worktree) = (root.join("project"), root.join("worktree"));
        std::fs::create_dir_all(project.join("config/local")).unwrap();
        std::fs::create_dir_all(project.join(".venv/bin")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(project.join("config/local/secrets.toml"), "k=1").unwrap();
        std::fs::write(project.join(".venv/bin/python"), "").unwrap();
        std::fs::write(project.join(".env"), "A=1").unwrap();
        let settings = ProjectSettings { copy_files: vec!["config/local/secrets.toml".into()], copy_folders: vec![".venv".into()], ..ProjectSettings::default() };

        assert_eq!(copy(&project, &worktree, &settings).unwrap(), vec!["config/local/secrets.toml", ".venv"]);
        assert!(worktree.join(".venv/bin/python").is_file());
        assert!(!worktree.join(".env").exists(), "only what the settings name");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn settings_paths_stay_inside_the_project() {
        assert!(ProjectSettings::default().validate().is_ok());
        for bad in ["../secrets", "/etc/hosts", ""] {
            let settings = ProjectSettings { copy_files: vec![bad.into()], ..ProjectSettings::default() };
            assert!(settings.validate().is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn runs_setup_scripts_with_the_agents_environment() {
        let dir = std::env::temp_dir().join(format!("vixen-setup-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string()), ("PORT".to_string(), "8123".to_string())];
        let run = run_script("echo on $PORT && touch ready", None, &dir, &env, DEFAULT_SCRIPT_TIMEOUT).await;
        assert_eq!(run, ScriptRun { ok: true, output: "on 8123".into() });
        assert!(dir.join("ready").exists());
        let failed = run_script("echo nope >&2; exit 4", None, &dir, &env, DEFAULT_SCRIPT_TIMEOUT).await;
        assert!(!failed.ok && failed.output.contains("nope") && failed.output.contains("Exit code 4"), "{}", failed.output);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_rust_projects_last_build_is_cloned_in_whole_with_its_times_kept() {
        let root = std::env::temp_dir().join(format!("vixen-setup-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (project, worktree) = (root.join("project"), root.join("worktree"));
        let long_ago = std::time::SystemTime::now() - Duration::from_hours(5);
        let built = |folder: &str, tagged: bool| {
            let target = project.join(folder).join("target");
            std::fs::create_dir_all(target.join("debug")).unwrap();
            std::fs::write(project.join(folder).join("Cargo.toml"), "[package]").unwrap();
            if tagged {
                std::fs::write(target.join(CACHE_TAG), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
            }
            let file = target.join("debug/libapp.rlib");
            std::fs::write(&file, "compiled").unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(long_ago).unwrap();
        };
        built("", true);
        built("src-tauri", true);
        built("node_modules/some-crate", true);
        built("untagged", false);
        std::fs::create_dir_all(project.join("loose/target")).unwrap();
        std::fs::create_dir_all(worktree.join("src-tauri")).unwrap();
        std::fs::write(worktree.join("Cargo.toml"), "[package]").unwrap();
        std::fs::write(worktree.join("src-tauri/Cargo.toml"), "[package]").unwrap();
        super::super::git::run(&worktree, &["init", "-q"]).unwrap();

        let copied = copy(&project, &worktree, &ProjectSettings::default()).unwrap();
        // node_modules is copied as it always is, but no build output is looked for inside.
        assert_eq!(copied, vec!["node_modules", "target (in the background)", "src-tauri/target (in the background)"]);

        let arrived = |path: &Path| {
            (0..400).any(|_| {
                path.is_file() || {
                    std::thread::sleep(Duration::from_millis(25));
                    false
                }
            })
        };
        for folder in ["target", "src-tauri/target"] {
            let file = worktree.join(folder).join("debug/libapp.rlib");
            assert!(arrived(&file), "{folder} arrives");
            assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), long_ago, "{folder} keeps its times, so cargo can tell what is out of date");
        }
        assert!(!worktree.join("untagged/target").exists() && !worktree.join("loose/target").exists());
        let workspace_left =
            |worktree: &Path| std::fs::read_dir(worktree.join(".git")).unwrap().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("vixen-build-output"));
        assert!(!workspace_left(&worktree), "nothing is left in .git once the clones are in");

        // A build that made its own output meanwhile keeps it, and the clone goes.
        std::fs::remove_dir_all(worktree.join("target")).unwrap();
        std::fs::create_dir_all(worktree.join("target/debug")).unwrap();
        std::fs::write(worktree.join("target/debug/own"), "").unwrap();
        clone_build_output(&project.join("target"), &worktree.join("target"), &clone_workspace(&worktree).unwrap());
        assert!(worktree.join("target/debug/own").is_file() && !worktree.join("target/debug/libapp.rlib").exists());
        assert!(!workspace_left(&worktree));

        // And a worktree with its own output gets no clone.
        assert!(copy(&project, &worktree, &ProjectSettings::default()).unwrap().is_empty());

        // Nor does one of a project that turned it off.
        std::fs::remove_dir_all(worktree.join("target")).unwrap();
        let off = ProjectSettings { clone_build_output: false, ..ProjectSettings::default() };
        assert!(copy(&project, &worktree, &off).unwrap().is_empty());
        assert!(!worktree.join("target").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn does_nothing_for_a_project_without_them() {
        let root = std::env::temp_dir().join(format!("vixen-setup-empty-{}", std::process::id()));
        let (project, worktree) = (root.join("project"), root.join("worktree"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();

        assert!(copy(&project, &worktree, &ProjectSettings::default()).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(root);
    }
}

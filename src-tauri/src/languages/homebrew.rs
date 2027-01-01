//! Installs, updates and removes versions of languages with Homebrew.
//!
//! What must always hold:
//! - One Homebrew command of Vixen's at a time, services' installs too: Homebrew refuses a
//!   second one. Others wait their turn, and the same one asked for twice runs once.
//! - Only the formula asked for, never linked: what the user's own shell finds stays as it is.
//!   The versions it replaces stay on disk until Homebrew's own clean-up, for what runs on them.
//! - A version a project uses is only removed, or moved to another line, once the user said so.
//!   That's looked at when its turn comes, as a project may pick it while it waits.
//! - It worked when the version is there afterwards, whatever Homebrew said. One that failed
//!   says why, changes no project, and can be tried again.
//! - No tap is ever added.

use super::found::{Found, Source};
use super::versions::Version;
use super::{Language, Languages};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::Command;

/// Held by whatever of Vixen runs Homebrew to change something.
pub static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How many lines of what Homebrew printed are kept to say why it failed.
const KEPT_LINES: usize = 200;
/// The longest reason shown.
const REASON_CHARS: usize = 400;
/// How long a finished command's last output may take to arrive.
const LAST_OUTPUT: Duration = Duration::from_secs(5);
/// Said when there's no Homebrew on this Mac.
pub const NO_HOMEBREW: &str = "Homebrew was not found. Install it from https://brew.sh first.";

/// A version Homebrew has, or had.
#[derive(Debug, Clone, PartialEq)]
pub struct Formula {
    pub language: Language,
    pub name: String,
    pub version: Version,
    /// Homebrew no longer installs or updates it.
    pub dropped: bool,
    /// The day Homebrew stops installing it, as `2027-12-31`, once that's near.
    pub drops_on: Option<String>,
}

impl Formula {
    pub fn line(&self) -> String {
        self.language.line(self.version)
    }
}

/// What Homebrew is doing with a version.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[serde(tag = "state", content = "message", rename_all = "snake_case")]
pub enum LanguageJob {
    /// Another one goes first.
    Waiting,
    /// With Homebrew's latest step.
    Installing(String),
    Updating(String),
    Removing(String),
    Failed(String),
}

/// What Vixen knows of Homebrew, and has it do.
#[derive(Default)]
pub struct Homebrew {
    /// None until it was first asked.
    formulas: Mutex<Option<Vec<Formula>>>,
    /// By language and line, as `node 22`.
    jobs: Mutex<HashMap<String, LanguageJob>>,
    changed: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

/// A job under way: gone once this is dropped, unless it failed.
pub(super) struct Claim<'a> {
    homebrew: &'a Homebrew,
    key: String,
}

impl Claim<'_> {
    pub(super) fn is(&self, job: LanguageJob) {
        self.homebrew.jobs.lock().unwrap().insert(self.key.clone(), job);
        self.homebrew.tell();
    }

    /// Keep why it failed on the screen, and give it back.
    pub(super) fn failed(self, reason: String) -> String {
        self.is(LanguageJob::Failed(reason.clone()));
        reason
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let mut jobs = self.homebrew.jobs.lock().unwrap();
        if !matches!(jobs.get(&self.key), Some(LanguageJob::Failed(_))) {
            jobs.remove(&self.key);
        }
        drop(jobs);
        self.homebrew.tell();
    }
}

fn job_key(language: Language, line: &str) -> String {
    format!("{} {line}", language.id())
}

impl Homebrew {
    fn tell(&self) {
        if let Some(changed) = self.changed.get() {
            changed();
        }
    }

    /// What's being done with a version, or went wrong with it last.
    pub fn job(&self, language: Language, line: &str) -> Option<LanguageJob> {
        self.job_named(&job_key(language, line))
    }

    /// The same for a job with a name of its own, such as an extension's.
    pub(super) fn job_named(&self, key: &str) -> Option<LanguageJob> {
        self.jobs.lock().unwrap().get(key).cloned()
    }

    /// Take a version for a job; None when one is under way with it.
    fn claim(&self, language: Language, line: &str) -> Option<Claim<'_>> {
        self.claim_named(job_key(language, line))
    }

    pub(super) fn claim_named(&self, key: String) -> Option<Claim<'_>> {
        {
            let mut jobs = self.jobs.lock().unwrap();
            if !matches!(jobs.get(&key), None | Some(LanguageJob::Failed(_))) {
                return None;
            }
            jobs.insert(key.clone(), LanguageJob::Waiting);
        }
        self.tell();
        Some(Claim { homebrew: self, key })
    }

    pub fn formulas(&self) -> Option<Vec<Formula>> {
        self.formulas.lock().unwrap().clone()
    }
}

impl Languages {
    /// Call `changed` whenever Homebrew's list or a job changes.
    pub fn on_change(&self, changed: impl Fn() + Send + Sync + 'static) {
        let _ = self.homebrew.changed.set(Box::new(changed));
    }

    pub fn has_homebrew(&self) -> bool {
        self.brew().is_ok()
    }

    fn brew(&self) -> Result<std::path::PathBuf, String> {
        Some(self.places.brew.join("bin/brew")).filter(|brew| brew.exists()).ok_or_else(|| NO_HOMEBREW.to_string())
    }

    /// Homebrew, as Vixen runs it: changing no more than it's asked to.
    fn brew_command(&self, arguments: &[&str]) -> Result<Command, String> {
        let prefix = self.places.brew.display();
        let mut command = Command::new(self.brew()?);
        command
            .args(arguments)
            .env("PATH", format!("{prefix}/bin:{prefix}/sbin:/usr/bin:/bin:/usr/sbin:/sbin"))
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .env("HOMEBREW_NO_ASK", "1")
            // An installed version isn't updated on the way, nor others cleaned up or removed.
            .env("HOMEBREW_NO_INSTALL_UPGRADE", "1")
            .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
            .env("HOMEBREW_NO_AUTOREMOVE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Ok(command)
    }

    /// Ask Homebrew which versions it has. With `update`, it looks for new ones first.
    pub async fn refresh_formulas(&self, update: bool) -> Result<(), String> {
        if update {
            let _turn = TURN.lock().await;
            self.run(&["update", "--quiet"], &|_| {}).await.map_err(|reason| format!("Homebrew couldn't look for new versions. {reason}"))?;
        }
        let usual: Vec<&str> = Language::ALL.iter().map(|language| language.formula()).collect();
        let newest = self.ask(&usual).await?;
        let older: Vec<&str> = newest.iter().flat_map(|formula| formula["versioned_formulae"].as_array().into_iter().flatten()).filter_map(serde_json::Value::as_str).collect();
        let older = if older.is_empty() { Vec::new() } else { self.ask(&older).await? };
        let formulas: Vec<Formula> = newest.iter().chain(&older).filter_map(formula_of).collect();
        *self.homebrew.formulas.lock().unwrap() = Some(formulas);
        self.homebrew.tell();
        Ok(())
    }

    /// What Homebrew knows of these formulas.
    async fn ask(&self, names: &[&str]) -> Result<Vec<serde_json::Value>, String> {
        let arguments = [&["info", "--json=v2", "--formula"], names].concat();
        let output = self.brew_command(&arguments)?.output().await.map_err(|e| format!("Vixen couldn't run Homebrew: {e}"))?;
        let text = String::from_utf8_lossy(&output.stdout);
        // Notes may come before the list.
        let list: Option<serde_json::Value> = text.find('{').and_then(|start| serde_json::from_str(&text[start..]).ok());
        match list {
            Some(mut list) if output.status.success() => Ok(list["formulae"].as_array_mut().map(std::mem::take).unwrap_or_default()),
            _ => {
                let said: Vec<String> = String::from_utf8_lossy(&output.stderr).lines().map(str::to_string).collect();
                Err(format!("Homebrew couldn't say which versions it has. {}", reason(said.iter())))
            }
        }
    }

    /// Run Homebrew to its end, telling `step` each of its steps; the error is why it failed.
    pub(super) async fn run(&self, arguments: &[&str], step: &(dyn Fn(String) + Sync)) -> Result<(), String> {
        let hear = |line: &str| {
            if let Some(headline) = line.strip_prefix("==> ") {
                step(headline.to_string());
            }
        };
        to_the_end(self.brew_command(arguments)?, &hear).await?.map_err(|lines| reason(lines.iter()))
    }

    /// Homebrew's installed version of this line.
    fn installed(&self, language: Language, line: &str) -> Option<Found> {
        self.found(&[]).into_iter().find(|one| one.language == language && one.source == Source::Homebrew && language.line(one.version) == line)
    }

    /// The formula to install for this line, or why there is none.
    async fn formula_for(&self, language: Language, line: &str) -> Result<Formula, String> {
        if self.homebrew.formulas().is_none() {
            self.refresh_formulas(false).await?;
        }
        let known = self.homebrew.formulas().unwrap_or_default().into_iter().find(|formula| formula.language == language && formula.line() == line);
        known
            .filter(|formula| !formula.dropped)
            .ok_or_else(|| format!("Homebrew doesn't have {} {line} any more. Pick a newer version, or install it with another tool: Vixen finds it there.", language.name()))
    }

    /// Install a line of a language: `node`, `22`.
    pub async fn install(&self, language: &str, line: &str) -> Result<(), String> {
        let language = Language::from_id(language).ok_or("Vixen doesn't know that language.")?;
        self.brew()?;
        let formula = self.formula_for(language, line).await?;
        let Some(claim) = self.homebrew.claim(language, line) else { return Ok(()) };
        let _turn = TURN.lock().await;
        let name = language.name();
        if self.installed(language, line).is_some() {
            return Ok(());
        }
        let other = self.found(&[]).into_iter().find(|one| one.source == Source::Homebrew && one.formula.as_deref() == Some(&formula.name));
        if let Some(other) = other {
            return Err(claim.failed(format!(
                "Homebrew keeps {name} {} and {line} as one. Update {name} {} to get it.",
                language.line(other.version),
                language.line(other.version)
            )));
        }
        claim.is(LanguageJob::Installing(String::new()));
        let result = self.run(&["install", "--formula", "--skip-link", &formula.name], &|step| claim.is(LanguageJob::Installing(step))).await;
        if self.installed(language, line).is_some() {
            return Ok(());
        }
        Err(claim.failed(format!("{name} {line} wasn't installed. {}", result.err().unwrap_or_else(|| "Homebrew said it was, but it isn't there. Try again.".into()))))
    }

    /// The Homebrew version a pick names, or why Vixen doesn't touch it.
    pub(super) fn of_homebrew(&self, language: &str, id: &str) -> Result<(Language, Found), String> {
        let language = Language::from_id(language).ok_or("Vixen doesn't know that language.")?;
        let (source, version) = id.split_once(':').unwrap_or_default();
        match Source::from_id(source) {
            Some(Source::Homebrew) => {
                self.installed(language, version).map(|found| (language, found)).ok_or_else(|| format!("{} {version} isn't installed any more.", language.name()))
            }
            Some(source) => Err(format!("{} {version} came from {}, so Vixen leaves it alone. Change it there.", language.name(), source.name())),
            None => Err("Vixen doesn't know that version.".into()),
        }
    }

    /// Update a version to the newest Homebrew has of its formula. `users` says what uses it:
    /// when that moves to another line, it only goes on with `even_in_use`.
    pub async fn update(&self, language: &str, id: &str, even_in_use: bool, users: impl Fn() -> Vec<String>) -> Result<(), String> {
        let (language, found) = self.of_homebrew(language, id)?;
        let (name, line) = (language.name(), language.line(found.version));
        if self.homebrew.formulas().is_none() {
            self.refresh_formulas(false).await?;
        }
        let Some(claim) = self.homebrew.claim(language, &line) else { return Ok(()) };
        let _turn = TURN.lock().await;
        let formula = found.formula.clone().unwrap_or_default();
        let moves_to = self.homebrew.formulas().unwrap_or_default().into_iter().find(|known| known.name == formula).map(|known| known.line()).filter(|to| *to != line);
        if let Some(to) = moves_to
            && !even_in_use
        {
            let users = users();
            if !users.is_empty() {
                return Err(format!("Updating moves {name} {line} to {to}, and {} {} it. Say so again to update it anyway.", listed(&users), uses(&users)));
            }
        }
        claim.is(LanguageJob::Updating(String::new()));
        let result = self.run(&["upgrade", "--formula", &formula], &|step| claim.is(LanguageJob::Updating(step))).await;
        // Its list may have been older than what came.
        let _ = self.refresh_formulas(false).await;
        result.map_err(|reason| claim.failed(format!("{name} {line} wasn't updated. {reason}")))
    }

    /// Remove a version Homebrew installed. `users` says what uses it: then it only goes with
    /// `even_in_use`.
    pub async fn remove(&self, language: &str, id: &str, even_in_use: bool, users: impl Fn() -> Vec<String>) -> Result<(), String> {
        let (language, found) = self.of_homebrew(language, id)?;
        let (name, line) = (language.name(), language.line(found.version));
        let Some(claim) = self.homebrew.claim(language, &line) else { return Err(format!("{name} {line} is busy. Try again once Homebrew is done with it.")) };
        let _turn = TURN.lock().await;
        if !even_in_use {
            let users = users();
            if !users.is_empty() {
                return Err(format!("{} {} {name} {line}. Say so again to remove it anyway.", listed(&users), uses(&users)));
            }
        }
        claim.is(LanguageJob::Removing(String::new()));
        // With the older releases of it that updates left. Homebrew refuses while another
        // formula needs it.
        let formula = found.formula.clone().unwrap_or_default();
        let result = self.run(&["uninstall", "--formula", "--force", &formula], &|step| claim.is(LanguageJob::Removing(step))).await;
        if self.installed(language, &line).is_none() {
            return Ok(());
        }
        Err(claim.failed(format!("{name} {line} wasn't removed. {}", result.err().unwrap_or_else(|| "Homebrew said it was, but it's still there. Try again.".into()))))
    }
}

/// Run a command to its end, telling `heard` each line it prints. The inner error holds the last
/// lines of one that failed.
pub(super) async fn to_the_end(mut command: Command, heard: &(dyn Fn(&str) + Sync)) -> Result<Result<(), Vec<String>>, String> {
    let program = command.as_std().get_program().display().to_string();
    let mut child = command.process_group(0).spawn().map_err(|e| format!("Vixen couldn't run {program}: {e}"))?;
    let kept = Arc::new(Mutex::new(VecDeque::new()));
    let keep = |line: &str| {
        let mut kept = kept.lock().unwrap();
        kept.push_back(line.to_string());
        if kept.len() > KEPT_LINES {
            kept.pop_front();
        }
    };
    let hear = |line: String| {
        keep(&line);
        heard(&line);
        true
    };
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let reading = async {
        tokio::join!(
            async {
                if let Some(stdout) = stdout {
                    crate::lines::each_line(stdout, hear).await;
                }
            },
            async {
                if let Some(stderr) = stderr {
                    crate::lines::each_line(stderr, hear).await;
                }
            }
        );
    };
    let mut reading = std::pin::pin!(reading);
    let mut read = false;
    let status = loop {
        tokio::select! {
            () = &mut reading, if !read => read = true,
            status = child.wait() => break status.map_err(|e| format!("{program} stopped: {e}"))?,
        }
    };
    if !read {
        // Something it left running may hold its output open.
        let _ = tokio::time::timeout(LAST_OUTPUT, reading).await;
    }
    let lines = kept.lock().unwrap().iter().cloned().collect();
    Ok(if status.success() { Ok(()) } else { Err(lines) })
}

/// `Shop`, `Shop and Blog`, or `Shop, Blog and Docs`.
pub fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn uses(names: &[String]) -> &'static str {
    if names.len() == 1 { "uses" } else { "use" }
}

/// One of the languages' formulas, from what Homebrew says of it.
fn formula_of(json: &serde_json::Value) -> Option<Formula> {
    let name = json["name"].as_str()?;
    let language = Language::ALL.into_iter().find(|language| name.split('@').next() == Some(language.formula()))?;
    let (version, _) = Version::read(json["versions"]["stable"].as_str()?)?;
    let dropped = json["disabled"] == true;
    let drops_on = json["disable_date"].as_str().filter(|_| !dropped && json["deprecated"] == true).map(str::to_string);
    Some(Formula { language, name: name.to_string(), version, dropped, drops_on })
}

/// Why Homebrew failed, from the last error it printed.
fn reason<'a>(lines: impl DoubleEndedIterator<Item = &'a String> + Clone) -> String {
    let from_end = lines.clone().rev().take_while(|line| !line.starts_with("Error:")).count();
    let total = lines.clone().count();
    let text: Vec<&str> = if from_end < total {
        // What to type instead is for a terminal.
        lines.skip(total - from_end - 1).map(|line| line.trim()).take_while(|line| !line.is_empty() && !line.starts_with("You can override")).collect()
    } else {
        lines.rev().map(|line| line.trim()).find(|line| !line.is_empty()).into_iter().collect()
    };
    let text = text.join(" ");
    let text = text.strip_prefix("Error:").unwrap_or(&text).trim();
    if text.is_empty() {
        return "Homebrew didn't say why. Try again.".into();
    }
    let short: String = text.chars().take(REASON_CHARS).collect();
    let end = if short.len() < text.len() { "…" } else { "" };
    format!("Homebrew says: “{short}{end}”.")
}

#[cfg(test)]
pub mod tests {
    use super::super::tests::{Mac, picks};
    use super::*;

    /// A Homebrew that is a script. It notes what it's asked in `calls`, overlapping calls in
    /// `overlaps`, and holds while the file `hold` is there. `fail` makes it fail halfway.
    pub fn fake_homebrew(mac: &Mac) {
        let root = mac.folder.path().display().to_string();
        mac.program(
            "brew/bin",
            "brew",
            &format!(
                r#"root='{root}'
formula() {{ printf '{{"name":"%s","versions":{{"stable":"%s"}},"versioned_formulae":[%s],"deprecated":%s,"disabled":%s,"disable_date":%s}}' "$1" "$2" "$3" "$4" "$5" "$6"; }}
case "$1" in
  info)
    echo '==> Downloading Homebrew API data'
    case "$*" in
      *@*) echo "{{\"formulae\":[$(formula node@22 22.5.0 '' false false null),$(formula node@20 20.20.2 '' true true '"2026-10-28"'),$(formula php@8.3 8.3.20 '' true false '"2028-12-31"')]}}" ;;
      *) echo "{{\"formulae\":[$(formula node "$(cat "$root/newest" 2>/dev/null || echo 26.1.0)" '"node@22","node@20"' false false null),$(formula php 8.6.1 '"php@8.3"' false false null)]}}" ;;
    esac
    exit 0 ;;
esac
echo "$*" >> "$root/calls"
echo "$HOMEBREW_NO_INSTALL_CLEANUP$HOMEBREW_NO_AUTOREMOVE$HOMEBREW_NO_INSTALL_UPGRADE" >> "$root/careful"
mkdir "$root/running" 2>/dev/null || echo "$*" >> "$root/overlaps"
echo "==> Fetching"
while [ -f "$root/hold" ]; do sleep 0.02; done
for name in "$@"; do :; done
case "$name" in php*) program=php ;; *) program=node ;; esac
case "$name" in node) version=$(cat "$root/newest" 2>/dev/null || echo 26.1.0) ;; node@22) version=22.5.0 ;; *) version=8.3.20 ;; esac
keg="$root/brew/Cellar/$name/$version"
status=0
case "$1" in
  install|upgrade)
    mkdir -p "$keg/bin" "$root/brew/opt"
    if [ -f "$root/fail" ]; then
      echo "Error: $name: Failed to download resource" >&2
      echo "Download failed: https://ghcr.io/v2" >&2
      status=1
    else
      printf '#!/bin/sh\necho %s %s\n' "$name" "$version" > "$keg/bin/$program"; chmod +x "$keg/bin/$program"
      rm -f "$root/brew/opt/$name"; ln -s "../Cellar/$name/$version" "$root/brew/opt/$name"
    fi ;;
  uninstall)
    if [ -f "$root/fail" ]; then
      printf 'Error: Refusing to uninstall %s\nbecause it is required by yarn, which is currently installed.\nYou can override this and force removal with:\n' "$keg" >&2
      status=1
    else rm -rf "$root/brew/Cellar/$name" "$root/brew/opt/$name"; fi ;;
esac
rmdir "$root/running"
exit $status"#
            ),
        );
    }

    /// What the fake Homebrew was asked to change.
    pub fn calls(mac: &Mac) -> Vec<String> {
        std::fs::read_to_string(mac.folder.path().join("calls")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    fn nobody() -> Vec<String> {
        Vec::new()
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "waited too long for {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn two_installs_at_once_take_turns_and_the_same_one_twice_runs_once() {
        let mac = Mac::new("two");
        fake_homebrew(&mac);
        let languages = mac.languages();
        languages.refresh_formulas(false).await.unwrap();
        mac.folder.write("hold", "");
        let all = async { tokio::join!(languages.install("node", "22"), languages.install("php", "8.3"), languages.install("node", "22")) };
        let release = async {
            until("one to run and one to wait", || {
                languages.homebrew.job(Language::Node, "22").is_some_and(|job| job == LanguageJob::Installing("Fetching".into()))
                    && languages.homebrew.job(Language::Php, "8.3") == Some(LanguageJob::Waiting)
            })
            .await;
            std::fs::remove_file(mac.folder.path().join("hold")).unwrap();
        };
        let ((first, second, again), ()) = tokio::join!(all, release);
        first.and(second).and(again).unwrap();
        assert_eq!(calls(&mac), ["install --formula --skip-link node@22", "install --formula --skip-link php@8.3"]);
        assert!(!mac.folder.path().join("overlaps").exists(), "never two at once");
        assert!(languages.installed(Language::Node, "22").is_some() && languages.installed(Language::Php, "8.3").is_some());
        assert_eq!(languages.homebrew.job(Language::Node, "22"), None);
        let careful = std::fs::read_to_string(mac.folder.path().join("careful")).unwrap();
        assert!(careful.lines().all(|line| line == "111"), "it cleans up and removes nothing else: {careful}");
    }

    #[tokio::test]
    async fn an_install_that_fails_halfway_says_why_leaves_no_version_and_can_be_tried_again() {
        let mac = Mac::new("fails");
        fake_homebrew(&mac);
        mac.folder.write("fail", "");
        let languages = mac.languages();
        let error = languages.install("node", "22").await.unwrap_err();
        assert_eq!(error, "Node 22 wasn't installed. Homebrew says: “node@22: Failed to download resource Download failed: https://ghcr.io/v2”.");
        assert!(languages.installed(Language::Node, "22").is_none(), "its half-made folder is no version");
        assert_eq!(languages.homebrew.job(Language::Node, "22"), Some(LanguageJob::Failed(error)), "the page keeps saying it");
        let project = mac.project(&[]);
        assert!(languages.environment(&picks(&[("node", "homebrew:22")]), &project, mac.env()).is_err(), "nor does a project run on it");

        std::fs::remove_file(mac.folder.path().join("fail")).unwrap();
        languages.install("node", "22").await.unwrap();
        assert_eq!(languages.homebrew.job(Language::Node, "22"), None);
    }

    #[tokio::test]
    async fn what_runs_on_a_language_goes_on_while_another_version_installs_and_while_its_own_updates() {
        let mac = Mac::new("meanwhile");
        fake_homebrew(&mac);
        mac.brew("node@22", "22.1.0", Language::Node);
        let languages = mac.languages();
        let env = languages.environment(&picks(&[("node", "homebrew:22")]), &mac.project(&[]), mac.env()).unwrap();
        let node = || {
            let output = std::process::Command::new("/bin/bash").args(["-c", "node"]).env_clear().envs(env.iter().cloned()).output().unwrap();
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        mac.folder.write("hold", "");
        let during = async {
            until("the install to run", || calls(&mac).len() == 1).await;
            assert_eq!(node(), "node@22 22.1.0");
            std::fs::remove_file(mac.folder.path().join("hold")).unwrap();
        };
        let (installed, ()) = tokio::join!(languages.install("php", "8.3"), during);
        installed.unwrap();
        assert_eq!(node(), "node@22 22.1.0");
        languages.update("node", "homebrew:22", false, || panic!("the line stays, so nobody is asked")).await.unwrap();
        assert_eq!(node(), "node@22 22.5.0", "the same PATH leads to the new release");
        assert!(mac.folder.path().join("brew/Cellar/node@22/22.1.0/bin/node").exists(), "the old one stays for what still runs on it");
    }

    #[tokio::test]
    async fn a_version_in_use_is_only_removed_once_the_user_says_so() {
        let mac = Mac::new("in-use");
        fake_homebrew(&mac);
        mac.brew("node@22", "22.1.0", Language::Node);
        let languages = mac.languages();
        let used = || vec!["Shop".to_string(), "Blog".to_string()];
        let error = languages.remove("node", "homebrew:22", false, used).await.unwrap_err();
        assert_eq!(error, "Shop and Blog use Node 22. Say so again to remove it anyway.");
        assert!(calls(&mac).is_empty() && languages.installed(Language::Node, "22").is_some());
        languages.remove("node", "homebrew:22", true, used).await.unwrap();
        assert_eq!(calls(&mac), ["uninstall --formula --force node@22"]);
        assert!(languages.installed(Language::Node, "22").is_none());
    }

    #[tokio::test]
    async fn a_project_that_picks_a_version_while_its_removal_waits_keeps_it() {
        let mac = Mac::new("late-pick");
        fake_homebrew(&mac);
        mac.brew("node@22", "22.1.0", Language::Node);
        let languages = mac.languages();
        let users = Mutex::new(Vec::new());
        let turn = TURN.lock().await;
        let removing = languages.remove("node", "homebrew:22", false, || users.lock().unwrap().clone());
        let picking = async {
            until("the removal to wait", || languages.homebrew.job(Language::Node, "22") == Some(LanguageJob::Waiting)).await;
            users.lock().unwrap().push("Shop".to_string());
            drop(turn);
        };
        let (removed, ()) = tokio::join!(removing, picking);
        assert!(removed.unwrap_err().starts_with("Shop uses Node 22."));
        assert!(calls(&mac).is_empty());
    }

    #[tokio::test]
    async fn what_another_tool_installed_is_never_changed_or_removed() {
        let mac = Mac::new("others");
        fake_homebrew(&mac);
        let node = mac.program("home/.nvm/versions/node/v22.14.0/bin", "node", "");
        let languages = mac.languages();
        for id in ["nvm:22.14.0", "system:22", "herd:22.14.0"] {
            assert!(languages.remove("node", id, true, nobody).await.unwrap_err().contains("so Vixen leaves it alone"), "{id}");
            assert!(languages.update("node", id, true, nobody).await.is_err());
        }
        assert!(languages.remove("node", "; rm -rf /", true, nobody).await.is_err());
        assert!(node.exists() && calls(&mac).is_empty());
    }

    #[tokio::test]
    async fn a_version_homebrew_dropped_is_said_to_be_gone_and_isnt_tried() {
        let mac = Mac::new("dropped");
        fake_homebrew(&mac);
        let languages = mac.languages();
        for line in ["20", "18"] {
            let error = languages.install("node", line).await.unwrap_err();
            assert!(error.starts_with(&format!("Homebrew doesn't have Node {line} any more.")), "{error}");
        }
        assert!(calls(&mac).is_empty(), "no tap is looked for either");
        std::fs::remove_file(mac.folder.path().join("brew/bin/brew")).unwrap();
        assert_eq!(languages.install("node", "22").await.unwrap_err(), NO_HOMEBREW);
    }

    #[tokio::test]
    async fn an_update_to_another_line_asks_when_a_project_uses_the_old_one() {
        let mac = Mac::new("moves");
        fake_homebrew(&mac);
        mac.brew("node", "25.9.0", Language::Node);
        let languages = mac.languages();
        let error = languages.update("node", "homebrew:25", false, || vec!["Shop".into()]).await.unwrap_err();
        assert!(error.starts_with("Updating moves Node 25 to 26, and Shop uses it."), "{error}");
        assert!(languages.install("node", "26").await.unwrap_err().contains("Update Node 25 to get it"), "nor does installing the new one do it quietly");
        assert!(calls(&mac).is_empty());
        languages.update("node", "homebrew:25", false, nobody).await.unwrap();
        assert!(languages.installed(Language::Node, "26").is_some());
    }

    #[tokio::test]
    async fn a_removal_homebrew_refuses_says_what_needs_the_version() {
        let mac = Mac::new("needed");
        fake_homebrew(&mac);
        mac.brew("node", "26.1.0", Language::Node);
        mac.folder.write("fail", "");
        let error = mac.languages().remove("node", "homebrew:26", false, nobody).await.unwrap_err();
        assert!(error.contains("because it is required by yarn, which is currently installed.") && !error.contains("override"), "{error}");
    }
}

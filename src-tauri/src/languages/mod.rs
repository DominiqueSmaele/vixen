//! Each project's own version of its languages. Versions come from Homebrew, which Vixen can
//! install them with, or from whatever else the user has, which it only looks at.
//!
//! What must always hold:
//! - Nothing another tool installed is changed: no version, no shell file, no link, no PATH but
//!   that of what Vixen itself starts.
//! - A project that asks for nothing and picks nothing runs with the login shell's environment,
//!   exactly as it is.
//! - A version the user picked that has gone missing is an error that says so. Another version
//!   never takes its place.
//! - What a project only asks for is followed when a version that fits is here. When none is,
//!   the login shell's runs, as it always did, and the user is told.

mod asked;
mod found;
pub mod homebrew;
pub mod php;
#[cfg(test)]
mod real_tests;
pub mod shell;
mod versions;
pub mod view;

pub use asked::Ask;
pub use found::{Found, Places, Source};
pub use php::{PhpSettings, PhpView};
pub use view::{LanguagesView, ProjectLanguage, Users};

use crate::agents::shell_env;
use found::Programs;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use versions::{Fit, Version, Wanted};

/// The pick that leaves a language to the login shell, whatever the project asks for.
pub const AS_SHELL: &str = "shell";
/// How long a program may take to say its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
/// How long what it said may take to arrive once it ended.
const LAST_OUTPUT: Duration = Duration::from_millis(500);
/// How often Vixen looks whether it has.
const VERSION_POLL: Duration = Duration::from_millis(10);
/// The most languages a project's settings keep a pick for, so a broken file stays small.
const MAX_PICKS: usize = 50;
/// The longest pick.
const MAX_PICK_LENGTH: usize = 100;

/// A language Vixen manages versions of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Php,
    Node,
    Python,
    Ruby,
    Go,
}

impl Language {
    pub const ALL: [Self; 5] = [Self::Php, Self::Node, Self::Python, Self::Ruby, Self::Go];

    /// How saved settings and the screen name it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Php => "php",
            Self::Node => "node",
            Self::Python => "python",
            Self::Ruby => "ruby",
            Self::Go => "go",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.id() == id)
    }

    /// What the user calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Php => "PHP",
            Self::Node => "Node",
            Self::Python => "Python",
            Self::Ruby => "Ruby",
            Self::Go => "Go",
        }
    }

    /// Its own program.
    fn program(self) -> &'static str {
        match self {
            Self::Python => "python3",
            other => other.id(),
        }
    }

    /// Homebrew's formula, before the `@` of a version.
    fn formula(self) -> &'static str {
        self.id()
    }

    /// How many parts of a version make a line, which gets its own updates: Node 22, PHP 8.3.
    fn line_parts(self) -> usize {
        if self == Self::Node { 1 } else { 2 }
    }

    /// The line `version` is of: `22`, or `8.3`.
    fn line(self, version: Version) -> String {
        version.0[..self.line_parts()].iter().map(u32::to_string).collect::<Vec<_>>().join(".")
    }

    /// Variables that point at one version's own files, and would break another's.
    fn tied_variables(self) -> &'static [&'static str] {
        match self {
            Self::Python => &["PYTHONHOME"],
            Self::Ruby => &["GEM_HOME", "GEM_PATH"],
            Self::Go => &["GOROOT"],
            Self::Php | Self::Node => &[],
        }
    }

    /// The commands people type for it, which a shell file may have functions for.
    fn commands(self) -> &'static [&'static str] {
        match self {
            Self::Php => &["php"],
            Self::Node => &["node", "npm", "npx", "corepack"],
            Self::Python => &["python", "python3", "pip", "pip3"],
            Self::Ruby => &["ruby", "gem", "bundle", "irb"],
            Self::Go => &["go", "gofmt"],
        }
    }

    /// How its program is asked for its version.
    fn version_arguments(self) -> &'static [&'static str] {
        match self {
            Self::Go => &["version"],
            _ => &["--version"],
        }
    }
}

/// A project's picks by language id, as its settings save them: a `Found::id`, or `AS_SHELL`.
pub type Picks = BTreeMap<String, String>;

/// Reject picks no menu offers. A language or tool this Vixen doesn't know, as one a newer
/// Vixen saved, is left alone.
pub fn check_picks(picks: &Picks) -> Result<(), String> {
    let plain = |text: &str| text.len() <= MAX_PICK_LENGTH && text.chars().all(|c| c.is_ascii_alphanumeric() || ".:-_".contains(c));
    if picks.len() > MAX_PICKS || !picks.iter().all(|(language, pick)| plain(language) && plain(pick)) {
        return Err("Pick each language's version from the list.".into());
    }
    Ok(())
}

/// Which version of a language a project runs with, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub language: Language,
    /// What the project's files ask for.
    pub asked: Option<Ask>,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Nothing decides it: the login shell's, whichever that is.
    AsShell,
    /// The login shell's version is one the project takes, so it stays. What it is, when Vixen
    /// found it on this Mac too.
    ShellFits(String, Option<Found>),
    /// This one.
    Found(Found),
    /// Nothing here fits what the project asks for, so the login shell's runs.
    NoneFits,
    /// What the user picked isn't there any more.
    Gone(String),
}

impl Choice {
    /// Why a project can't run with what the user picked for it; None when it can.
    fn problem(&self) -> Option<String> {
        let Outcome::Gone(pick) = &self.outcome else { return None };
        let name = self.language.name();
        let (source, version) = pick.split_once(':').unwrap_or(("", pick));
        Some(match Source::from_id(source) {
            Some(Source::Homebrew) => {
                format!(
                    "This project uses {name} {version} from Homebrew, which isn't installed any more. Install it in Services, or pick another version in the project's settings."
                )
            }
            Some(source) => {
                format!("This project uses {name} {version} from {}, which isn't there any more. Put it back, or pick another version in the project's settings.", source.name())
            }
            None => format!("Vixen doesn't know the {name} version picked for this project. Pick another in the project's settings."),
        })
    }

    /// What to tell the user when the project asks for a version that isn't here.
    pub fn notice(&self) -> Option<String> {
        let (Outcome::NoneFits, Some(asked)) = (&self.outcome, &self.asked) else { return None };
        let name = self.language.name();
        Some(format!(
            "This project asks for {name} {} in {}, which isn't installed, so your login shell's {name} runs. Install one in Services, or pick one in the project's settings.",
            asked.text, asked.file
        ))
    }
}

/// What the login shell's program said its version was: by the program, the folder it was
/// asked in and when it was last changed, with what the project asked, as a version manager's
/// stand-in program answers by that.
type Said = HashMap<(PathBuf, PathBuf, Option<SystemTime>, String), Option<Version>>;

/// The languages on this Mac, and which version each project runs with.
pub struct Languages {
    places: Places,
    /// Vixen's own folder for them: its shell files, and folders with one version's programs.
    dir: PathBuf,
    said: Mutex<Said>,
    homebrew: homebrew::Homebrew,
    /// Where PHP's extensions come from.
    pecl: String,
}

impl Languages {
    pub fn new(places: Places, dir: PathBuf) -> Self {
        Self { places, dir, said: Mutex::default(), homebrew: homebrew::Homebrew::default(), pecl: php::PECL.into() }
    }

    /// The languages of this Mac, with Homebrew where it is.
    pub fn of_this_mac(home: PathBuf, dir: PathBuf) -> Self {
        let brew = ["/opt/homebrew", "/usr/local"].map(PathBuf::from).into_iter().find(|prefix| prefix.join("bin/brew").exists());
        Self::new(Places { home, brew: brew.unwrap_or_else(|| "/opt/homebrew".into()), root: "/".into() }, dir)
    }

    /// Every version on this Mac. `env` is the login shell's environment.
    pub fn found(&self, env: &[(String, String)]) -> Vec<Found> {
        found::all(&self.places, env)
    }

    /// Where Vixen's shell files are.
    pub fn shell_dir(&self) -> PathBuf {
        self.dir.join("shell")
    }

    /// Which version of each language the project in `folder` runs with. Only looks; `env` is
    /// what it would run with otherwise.
    pub fn choices(&self, picks: &Picks, folder: &Path, env: &[(String, String)]) -> Vec<Choice> {
        let asked: Vec<(Language, Option<Ask>, Option<&String>)> =
            Language::ALL.into_iter().map(|language| (language, asked::asked(language, folder), picks.get(language.id()))).collect();
        // Most projects stop here: nothing on this Mac is looked at for them.
        let decided = asked.iter().any(|(_, asked, pick)| asked.is_some() || pick.is_some());
        let found = if decided { self.found(env) } else { Vec::new() };
        asked
            .into_iter()
            .map(|(language, asked, pick)| {
                let outcome = match (pick, asked.as_ref().and_then(|asked| asked.wanted.as_ref())) {
                    (Some(pick), _) if pick == AS_SHELL => Outcome::AsShell,
                    (Some(pick), _) => {
                        found.iter().find(|one| one.language == language && one.id() == *pick).map_or_else(|| Outcome::Gone(pick.clone()), |one| Outcome::Found(one.clone()))
                    }
                    (None, None | Some(Wanted::AsShell)) => Outcome::AsShell,
                    (None, Some(wanted)) => self.follow(language, wanted, asked.as_ref().map_or("", |asked| &asked.text), folder, env, &found),
                };
                Choice { language, asked, outcome }
            })
            .collect()
    }

    /// The version to run for what a project asks: the login shell's when it fits as well as
    /// any, else the newest that does.
    fn follow(&self, language: Language, wanted: &Wanted, text: &str, folder: &Path, env: &[(String, String)], found: &[Found]) -> Outcome {
        let fit = |version| wanted.fit(version, language.line_parts());
        let best = found
            .iter()
            .filter(|one| one.language == language)
            .filter_map(|one| Some((fit(one.to_fit())?, one)))
            .max_by_key(|(fit, one)| (*fit, one.to_fit(), one.source == Source::Homebrew));
        // Asked only when it matters: a program of the user's runs for it.
        let shell = self.shell_version(language, text, folder, env, found).and_then(|(version, one)| Some((fit(version)?, version, one)));
        match (shell, best) {
            (Some((shell_fit, version, one)), best) if shell_fit == Fit::Exact || best.is_none_or(|(fit, _)| fit <= shell_fit) => Outcome::ShellFits(version.to_string(), one),
            (_, Some((_, one))) => Outcome::Found(one.clone()),
            (_, None) => Outcome::NoneFits,
        }
    }

    /// The version of `language` the login shell runs in `folder`.
    fn shell_version(&self, language: Language, asked: &str, folder: &Path, env: &[(String, String)], found: &[Found]) -> Option<(Version, Option<Found>)> {
        let program = shell_env::find_executable(language.program(), env, &[])?;
        let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let known = found.iter().find(|one| one.language == language && one.program().is_some_and(|known| real(&known) == real(&program)));
        if let Some(one) = known {
            return Some((one.to_fit(), Some(one.clone())));
        }
        // Without the command line tools, this one would only ask the user to install them.
        if program == self.places.root.join("usr/bin/python3") {
            return None;
        }
        let changed = program.metadata().and_then(|about| about.modified()).ok();
        let key = (program.clone(), folder.to_path_buf(), changed, asked.to_string());
        if let Some(version) = self.said.lock().unwrap().get(&key) {
            return version.map(|version| (version, None));
        }
        let version = ask_version(&program, language.version_arguments(), folder, env);
        self.said.lock().unwrap().insert(key, version);
        version.map(|version| (version, None))
    }

    /// `env` for what runs in `folder` for a project with these picks: its versions first on the
    /// PATH, and kept there in login shells. The one place this is decided. Given back as it is
    /// when nothing is asked for or picked; an error when a picked version is gone.
    pub fn environment(&self, picks: &Picks, folder: &Path, mut env: Vec<(String, String)>) -> Result<Vec<(String, String)>, String> {
        let choices = self.choices(picks, folder, &env);
        if let Some(problem) = choices.iter().find_map(Choice::problem) {
            return Err(problem);
        }
        let mut folders = Vec::new();
        let mut languages = Vec::new();
        for choice in &choices {
            if let Outcome::Found(found) | Outcome::ShellFits(_, Some(found)) = &choice.outcome {
                self.add_php_settings(found, &mut env)?;
            }
            if let Outcome::Found(found) = &choice.outcome {
                folders.extend(self.folders_of(found)?);
                languages.push(choice.language);
            }
        }
        if folders.is_empty() {
            return Ok(env);
        }
        let first = folders.iter().map(|folder| folder.display().to_string()).collect::<Vec<_>>().join(":");
        let tied: Vec<&str> = languages.iter().flat_map(|language| language.tied_variables()).copied().collect();
        let commands: Vec<&str> = languages.iter().flat_map(|language| language.commands()).copied().collect();
        env.retain(|(key, _)| !tied.contains(&key.as_str()));
        let path =
            env.iter().find(|(key, _)| key == "PATH").map(|(_, path)| path.clone()).filter(|path| !path.is_empty()).unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
        set(&mut env, "PATH", format!("{first}:{path}"));
        set(&mut env, shell::PATH_KEY, first);
        set(&mut env, shell::UNSET_KEY, tied.join(" "));
        set(&mut env, shell::PROGRAMS_KEY, commands.join(" "));
        shell::keep_first(&self.shell_dir(), &mut env)?;
        Ok(env)
    }

    /// The folders that put `found` first on a PATH. For programs that share a folder with
    /// others, or have another name, that's one of Vixen's own that only has those.
    fn folders_of(&self, found: &Found) -> Result<Vec<PathBuf>, String> {
        let programs = match &found.programs {
            Programs::Folders(folders) => {
                // A PATH can't hold a folder with a colon in its name.
                let folders: Vec<PathBuf> = folders.iter().filter(|folder| folder.is_dir()).cloned().collect();
                let odd = folders.iter().find(|folder| folder.to_string_lossy().contains(':'));
                return odd.map_or(Ok(folders.clone()), |odd| Err(format!("Vixen can't use {} from {}: a PATH can't hold that name.", found.language.name(), odd.display())));
            }
            Programs::Named(programs) => programs,
        };
        let folder = self.dir.join("bin").join(found.id().replace(':', "-")).join(found.language.id());
        for (name, program) in programs {
            // Started by its own path, so it finds its files beside it.
            let quoted = program.display().to_string().replace('\'', r"'\''");
            shell::write_once(&folder.join(name), &format!("#!/bin/sh\nexec '{quoted}' \"$@\"\n"), true)?;
        }
        Ok(vec![folder])
    }
}

/// Whether `env` has versions of a project's own, from `Languages::environment`.
pub fn has_versions(env: &[(String, String)]) -> bool {
    env.iter().any(|(key, _)| key == shell::PATH_KEY)
}

/// Why a command can't run with `env` any more: one of the versions in it was removed since the
/// agent started, and the PATH would quietly lead to another.
pub fn gone_since(env: &[(String, String)]) -> Option<String> {
    let (_, folders) = env.iter().find(|(key, _)| key == shell::PATH_KEY)?;
    let gone = folders.split(':').find(|folder| !Path::new(folder).is_dir())?;
    Some(format!(
        "The project's own version of a language was removed: {gone} is gone. Ask the user to install it again in Vixen's Services, or to pick another in the project's settings."
    ))
}

/// Set `key` to `value`, in place of what it was.
fn set(env: &mut Vec<(String, String)>, key: &str, value: String) {
    env.retain(|(known, _)| known != key);
    env.push((key.to_string(), value));
}

/// What `program` says its version is, run in `folder`; None when it fails, takes too long or
/// says something else.
fn ask_version(program: &Path, arguments: &[&str], folder: &Path, env: &[(String, String)]) -> Option<Version> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    let mut child = Command::new(program)
        .args(arguments)
        .current_dir(folder)
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (said, hear) = std::sync::mpsc::channel();
    // On a thread of its own: something the program left running may hold the pipe open.
    std::thread::spawn(move || {
        let mut start = [0; 256];
        let read = stdout.read(&mut start).unwrap_or_default();
        let _ = said.send(String::from_utf8_lossy(&start[..read]).into_owned());
    });
    let deadline = Instant::now() + VERSION_TIMEOUT;
    while child.try_wait().ok()?.is_none() {
        if Instant::now() >= deadline {
            crate::process::signal_group(child.id(), libc::SIGKILL);
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(VERSION_POLL);
    }
    let said = hear.recv_timeout(LAST_OUTPUT).ok()?;
    said.split_whitespace().find_map(|word| Version::read(word.strip_prefix("go").unwrap_or(word))).map(|(version, _)| version)
}

/// How to start a coding CLI that may itself be a script for Node, when what it starts gets the
/// project's Node: with the Node the login shell runs it with today, named outright. Gives the
/// program and what goes before its own arguments.
pub fn with_its_own_node(program: &Path, login_env: &[(String, String)]) -> (PathBuf, Vec<String>) {
    use std::io::Read;
    let as_it_is = || (program.to_path_buf(), Vec::new());
    let mut start = Vec::new();
    if std::fs::File::open(program).and_then(|file| file.take(256).read_to_end(&mut start)).is_err() {
        return as_it_is();
    }
    let start = String::from_utf8_lossy(&start);
    let Some(line) = start.lines().next().and_then(|line| line.strip_prefix("#!")) else { return as_it_is() };
    let mut words = line.split_whitespace().skip_while(|word| word.ends_with("/env") || *word == "-S");
    if words.next() != Some("node") {
        return as_it_is();
    }
    let Some(node) = shell_env::find_executable("node", login_env, &[]) else { return as_it_is() };
    (node, words.map(str::to_string).chain([program.display().to_string()]).collect())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A folder that goes when the test ends.
    pub struct TempFolder(PathBuf);

    impl TempFolder {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("vixen-languages-{name}-{}", crate::hub::random_token()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(std::fs::canonicalize(dir).unwrap())
        }

        pub fn path(&self) -> &Path {
            &self.0
        }

        pub fn write(&self, file: &str, text: &str) {
            let path = self.0.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A Mac of its own in a folder: `home`, Homebrew in `brew`, and the disk's own folders.
    pub struct Mac {
        pub folder: TempFolder,
    }

    impl Mac {
        pub fn new(name: &str) -> Self {
            Self { folder: TempFolder::new(name) }
        }

        pub fn places(&self) -> Places {
            Places { home: self.folder.path().join("home"), brew: self.folder.path().join("brew"), root: self.folder.path().to_path_buf() }
        }

        pub fn languages(&self) -> Languages {
            Languages::new(self.places(), self.folder.path().join("data"))
        }

        /// A program that runs `script`.
        pub fn program(&self, folder: &str, name: &str, script: &str) -> PathBuf {
            use std::os::unix::fs::PermissionsExt;
            let path = self.folder.path().join(folder).join(name);
            self.folder.write(&format!("{folder}/{name}"), &format!("#!/bin/sh\n{script}\n"));
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        /// A version Homebrew installed, whose program says where it is from.
        pub fn brew(&self, formula: &str, version: &str, language: Language) {
            let bin = if language == Language::Python { "libexec/bin" } else { "bin" };
            self.program(&format!("brew/Cellar/{formula}/{version}/{bin}"), language.program(), &format!("echo {formula} {version}"));
            let opt = self.folder.path().join("brew/opt");
            std::fs::create_dir_all(&opt).unwrap();
            let _ = std::fs::remove_file(opt.join(formula));
            std::os::unix::fs::symlink(format!("../Cellar/{formula}/{version}"), opt.join(formula)).unwrap();
        }

        /// The login shell's environment, with `program` saying it's `version`.
        pub fn shell(&self, program: &str, version: &str) -> Vec<(String, String)> {
            self.program("shell/bin", program, &format!("echo asked >> \"$0.asked\"; echo {version}"));
            self.env()
        }

        pub fn env(&self) -> Vec<(String, String)> {
            vec![
                ("PATH".into(), format!("{}:/usr/bin:/bin", self.folder.path().join("shell/bin").display())),
                ("HOME".into(), self.folder.path().join("home").display().to_string()),
            ]
        }

        pub fn project(&self, files: &[(&str, &str)]) -> PathBuf {
            let _ = std::fs::remove_dir_all(self.folder.path().join("project"));
            std::fs::create_dir_all(self.folder.path().join("project")).unwrap();
            for (file, text) in files {
                self.folder.write(&format!("project/{file}"), text);
            }
            self.folder.path().join("project")
        }
    }

    pub fn picks(list: &[(&str, &str)]) -> Picks {
        list.iter().map(|(language, pick)| ((*language).to_string(), (*pick).to_string())).collect()
    }

    fn outcome(choices: &[Choice], language: Language) -> &Outcome {
        &choices.iter().find(|choice| choice.language == language).unwrap().outcome
    }

    /// What `command` prints with `env`.
    fn run(env: &[(String, String)], command: &str) -> String {
        let output = Command::new("/bin/bash").args(["-c", command]).env_clear().envs(env.iter().cloned()).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)).trim().to_string()
    }

    #[test]
    fn a_project_with_nothing_asked_or_picked_gets_the_very_same_environment() {
        let mac = Mac::new("untouched");
        mac.brew("node@22", "22.1.0", Language::Node);
        let mut env = mac.shell("node", "20.1.0");
        env.push(("GOROOT".into(), "/own/go".into()));
        let folder = mac.project(&[("package.json", "{}"), ("composer.json", r#"{"require": {}}"#)]);
        assert_eq!(mac.languages().environment(&Picks::new(), &folder, env.clone()).unwrap(), env);
        assert_eq!(mac.languages().environment(&picks(&[("node", AS_SHELL)]), &mac.project(&[(".nvmrc", "22")]), env.clone()).unwrap(), env, "picked to stay the shell's");
        assert!(!mac.folder.path().join("data").exists(), "nothing is written for it");
        assert!(!mac.folder.path().join("shell/bin/node.asked").exists(), "nor is anything run");
    }

    #[test]
    fn a_picked_version_goes_first_whatever_the_project_asks_for() {
        let mac = Mac::new("picked");
        mac.brew("node@22", "22.1.0", Language::Node);
        mac.brew("node@20", "20.9.0", Language::Node);
        mac.brew("go", "1.27.1", Language::Go);
        let mut env = mac.shell("node", "18.0.0");
        env.push(("GOROOT".into(), "/own/go".into()));
        let folder = mac.project(&[(".nvmrc", "22")]);
        let env = mac.languages().environment(&picks(&[("node", "homebrew:20"), ("go", "homebrew:1.27")]), &folder, env).unwrap();
        assert_eq!(run(&env, "node; go; echo [$GOROOT]"), "node@20 20.9.0\ngo 1.27.1\n[]");
        assert_eq!(run(&env, "/bin/zsh -lc node; /bin/bash -lc node"), "node@20 20.9.0\nnode@20 20.9.0", "in login shells too");
    }

    #[test]
    fn a_picked_version_that_is_gone_is_an_error_and_never_another_version() {
        let mac = Mac::new("gone");
        mac.brew("node@22", "22.1.0", Language::Node);
        let env = mac.shell("node", "20.1.0");
        let folder = mac.project(&[(".nvmrc", "22")]);
        let refused = |pick| mac.languages().environment(&picks(&[("node", pick)]), &folder, env.clone()).unwrap_err();
        assert!(refused("homebrew:20").contains("Node 20 from Homebrew, which isn't installed any more. Install it in Services"), "{}", refused("homebrew:20"));
        assert!(refused("nvm:20.1.0").contains("Node 20.1.0 from nvm, which isn't there any more"));
        assert!(refused("newtool:20").contains("doesn't know"));
        // Also once it goes while the project uses it.
        mac.languages().environment(&picks(&[("node", "homebrew:22")]), &folder, env.clone()).unwrap();
        std::fs::remove_file(mac.folder.path().join("brew/opt/node@22")).unwrap();
        assert!(refused("homebrew:22").contains("isn't installed any more"));
    }

    #[test]
    fn what_a_project_asks_for_is_followed_with_the_newest_that_fits() {
        let mac = Mac::new("asked");
        for (formula, version) in [("php@8.1", "8.1.34"), ("php@8.2", "8.2.30"), ("php@8.3", "8.3.1")] {
            mac.brew(formula, version, Language::Php);
        }
        let env = mac.shell("php", "7.4.0");
        let folder = mac.project(&[("composer.json", r#"{"require": {"php": "~8.1.0 || ~8.2.0"}}"#)]);
        let env = mac.languages().environment(&Picks::new(), &folder, env).unwrap();
        assert_eq!(run(&env, "php"), "php@8.2 8.2.30");
    }

    #[test]
    fn the_login_shells_version_stays_when_the_project_takes_it() {
        let mac = Mac::new("stays");
        mac.brew("node@24", "24.1.0", Language::Node);
        let env = mac.shell("node", "v22.5.0");
        let folder = mac.project(&[("package.json", r#"{"engines": {"node": ">=20"}}"#)]);
        let languages = mac.languages();
        assert_eq!(languages.environment(&Picks::new(), &folder, env.clone()).unwrap(), env);
        assert_eq!(outcome(&languages.choices(&Picks::new(), &folder, &env), Language::Node), &Outcome::ShellFits("22.5.0".into(), None));
        assert_eq!(std::fs::read_to_string(mac.folder.path().join("shell/bin/node.asked")).unwrap().lines().count(), 1, "asked once");
    }

    #[test]
    fn a_pinned_patch_wins_over_the_login_shells_near_one() {
        let mac = Mac::new("exact");
        mac.program("home/.nvm/versions/node/v22.14.0/bin", "node", "echo nvm");
        let env = mac.shell("node", "22.20.0");
        let folder = mac.project(&[(".nvmrc", "v22.14.0")]);
        let chosen = mac.languages().environment(&Picks::new(), &folder, env.clone()).unwrap();
        assert_eq!(run(&chosen, "node"), "nvm");
        let near = mac.project(&[(".nvmrc", "v22.15.0")]);
        assert_eq!(mac.languages().environment(&Picks::new(), &near, env.clone()).unwrap(), env, "both are near: the shell's stays");
    }

    #[test]
    fn asking_for_a_version_that_isnt_here_runs_the_shells_and_says_so() {
        let mac = Mac::new("none-fits");
        mac.brew("node@22", "22.1.0", Language::Node);
        let env = mac.shell("node", "24.0.0");
        let folder = mac.project(&[(".nvmrc", "20")]);
        assert_eq!(mac.languages().environment(&Picks::new(), &folder, env.clone()).unwrap(), env);
        let notices: Vec<String> = mac.languages().choices(&Picks::new(), &folder, &env).iter().filter_map(Choice::notice).collect();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].starts_with("This project asks for Node 20 in .nvmrc, which isn't installed, so your login shell's Node runs."), "{notices:?}");
    }

    #[test]
    fn programs_with_another_name_get_a_folder_of_their_own() {
        let mac = Mac::new("named");
        mac.program("home/Library/Application Support/Herd/bin", "php83", "echo \"$0 $*\"");
        mac.program("home/Library/Application Support/Herd/bin", "php", "echo the wrong one");
        let env = mac.languages().environment(&picks(&[("php", "herd:8.3")]), &mac.project(&[]), mac.env()).unwrap();
        let said = run(&env, "php -v 'a b'");
        assert!(said.ends_with("Herd/bin/php83 -v a b"), "{said}");
    }

    #[test]
    fn a_program_that_hangs_or_says_nonsense_has_no_version() {
        let mac = Mac::new("nonsense");
        let env = mac.env();
        let here = mac.project(&[]);
        let ask = |script: &str| ask_version(&mac.program("x", "go", script), &["version"], &here, &env);
        assert_eq!(ask("echo go version go1.27.1 darwin/arm64"), Some(Version([1, 27, 1])));
        assert_eq!(ask("echo no versions set"), None);
        assert_eq!(ask("(sleep 30) & echo Python 3.12.1"), Some(Version([3, 12, 1])), "without waiting for what it left behind");
        let started = Instant::now();
        assert_eq!(ask("sleep 60"), None);
        assert!(started.elapsed() < VERSION_TIMEOUT + Duration::from_secs(3));
    }

    #[test]
    fn a_coding_cli_written_for_node_keeps_the_node_it_has() {
        let mac = Mac::new("cli");
        let node = mac.program("shell/bin", "node", "");
        let script = mac.folder.path().join("codex");
        let started = |first: &str| {
            std::fs::write(&script, format!("{first}\n")).unwrap();
            with_its_own_node(&script, &mac.env())
        };
        let path = script.display().to_string();
        assert_eq!(started("#!/usr/bin/env node"), (node.clone(), vec![path.clone()]));
        assert_eq!(started("#!/usr/bin/env -S node --no-warnings"), (node, vec!["--no-warnings".into(), path]));
        for other in ["#!/bin/sh", "#!/opt/homebrew/opt/node/bin/node", "\u{7f}ELF"] {
            assert_eq!(started(other), (script.clone(), Vec::new()), "{other}");
        }
    }

    #[test]
    fn picks_are_checked_before_they_are_saved() {
        check_picks(&picks(&[("php", "homebrew:8.3"), ("zig", "newer:0.14")])).unwrap();
        check_picks(&picks(&[("php", "homebrew:8.3; rm -rf /")])).unwrap_err();
        check_picks(&picks(&[("php", &"8".repeat(200))])).unwrap_err();
    }
}

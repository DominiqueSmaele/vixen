use crate::agents::{ModelChoice, branches, pull_request::MERGE_METHODS, writing};
use crate::dictation;
use crate::notify_rules::{self, Events};
use crate::providers::{self, Provider};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

pub const DEFAULT_SMTP_PORT: u16 = 2525;

/// What a build adds to the name of its data folder. Debug builds keep their own, so a build
/// being worked on never reads or changes the data of the Vixen in Applications, nor stops
/// its agents.
const BUILD_SUFFIX: &str = if cfg!(debug_assertions) { ".dev" } else { "" };

/// The folder this build keeps its data in, from the one macOS gives the app.
pub fn data_folder(standard: &Path) -> PathBuf {
    with_suffix(standard, BUILD_SUFFIX)
}

/// Where this Vixen makes its tasks' worktrees. The installed app and its debug build share
/// `~/.vixen/worktrees`, and each spares the other's tasks when it clears leftover folders. A
/// data folder given with `VIXEN_DATA_DIR` (the app tests, or a second Vixen) can't tell
/// whose tasks are whose there, so it keeps its worktrees inside itself.
pub fn worktree_root(home: &Path, custom_data_dir: Option<&Path>) -> PathBuf {
    match custom_data_dir {
        Some(data_dir) => data_dir.join("worktrees"),
        None => home.join(".vixen").join("worktrees"),
    }
}

fn with_suffix(folder: &Path, suffix: &str) -> PathBuf {
    let mut name = folder.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    folder.with_file_name(name)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceConfig {
    pub port: u16,
    pub autostart: bool,
    /// The API key Vixen made for a server that asks for one. Older files have none: it's made
    /// when it's first needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// Everything the user can change, persisted as `config.json` in the app data folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_smtp_port")]
    pub smtp_port: u16,
    #[serde(default)]
    pub services: HashMap<String, ServiceConfig>,
    /// Older service versions run beside the usual ones, as `mysql@8.0`.
    #[serde(default)]
    pub service_versions: Vec<String>,
    #[serde(default)]
    pub preferences: Preferences,
    /// AI providers added on the Settings page. Their keys are in the Keychain.
    #[serde(default)]
    pub providers: Vec<Provider>,
    /// The built-in coding CLIs the user removed, so the next start doesn't bring them back.
    /// None in older settings. Kept right by `set_providers`.
    #[serde(default)]
    removed_clis: Vec<String>,
    /// Prompts saved to start agents with.
    #[serde(default)]
    pub templates: Vec<Template>,
    /// Tasks that start on their own, on a schedule. One Vixen can't read is left out, not the
    /// whole config.
    #[serde(default, deserialize_with = "crate::schedules::readable")]
    pub schedules: Vec<crate::schedules::Schedule>,
    /// Tasks that start when something happens. One Vixen can't read is left out, as above.
    #[serde(default, deserialize_with = "crate::triggers::readable")]
    pub triggers: Vec<crate::triggers::Trigger>,
    /// The server caught mail is sent on through, when the user asks.
    #[serde(default)]
    pub relay: crate::mail_relay::Relay,
    /// The tunnel webhooks reach Vixen through. Its keys are in the Keychain.
    #[serde(default)]
    pub webhooks: crate::webhooks::TunnelSettings,
    /// HTTPS addresses for tasks' apps. Off in older settings.
    #[serde(default)]
    pub local_https: crate::local_https::LocalHttpsSettings,
    /// The setup page's Start was pressed, so it doesn't open on its own again.
    #[serde(default)]
    pub setup_done: bool,
    /// What Vixen made in coding agents' settings files besides its own entries, so switching
    /// "Use Vixen in your coding agents" off takes away exactly that.
    #[serde(default)]
    pub coding_agents: crate::coding_agents::Record,
    #[serde(skip)]
    path: PathBuf,
    /// Schedules and triggers this Vixen can't read, such as ones a newer Vixen saved: written
    /// back as they were, so going back to an older Vixen doesn't lose them.
    #[serde(skip)]
    unread_schedules: Vec<serde_json::Value>,
    #[serde(skip)]
    unread_triggers: Vec<serde_json::Value>,
}

/// A prompt saved to start agents with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct Template {
    pub name: String,
    pub text: String,
}

impl Template {
    /// A template with a name and a prompt Vixen can keep.
    fn new(name: &str, text: &str) -> Result<Self, String> {
        let (name, text) = (name.trim(), text.trim());
        if name.is_empty() || name.chars().count() > 60 {
            return Err("Give the template a name of up to 60 characters.".into());
        }
        if text.is_empty() || text.len() > 20_000 {
            return Err("A template needs a prompt, of up to 20,000 characters.".into());
        }
        Ok(Self { name: name.to_string(), text: text.to_string() })
    }

    /// Whether `name` is its name, whatever the capitals.
    fn is_named(&self, name: &str) -> bool {
        self.name.to_lowercase() == name.to_lowercase()
    }
}

impl Config {
    /// Save `text` as the template `name`, replacing one of the same name.
    pub fn save_template(&mut self, name: &str, text: &str) -> Result<(), String> {
        let template = Template::new(name, text)?;
        let at = self.templates.iter().position(|saved| saved.is_named(&template.name));
        self.put_template(at, template);
        Ok(())
    }

    /// Change the template `original`, its name too, or add one with None. Unlike
    /// `save_template` it never replaces another template: a name that's taken is refused.
    pub fn edit_template(&mut self, original: Option<&str>, name: &str, text: &str) -> Result<(), String> {
        let template = Template::new(name, text)?;
        let at = match original {
            Some(original) => {
                Some(self.templates.iter().position(|saved| saved.name == original).ok_or_else(|| format!("“{original}” was removed meanwhile. Add it as a new template."))?)
            }
            None => None,
        };
        if let Some((_, taken)) = self.templates.iter().enumerate().find(|(index, saved)| Some(*index) != at && saved.is_named(&template.name)) {
            return Err(format!("There is already a template called “{}”. Pick another name.", taken.name));
        }
        self.put_template(at, template);
        Ok(())
    }

    /// Put `template` in place of the one at `at`, or beside the others, and keep them in order.
    fn put_template(&mut self, at: Option<usize>, template: Template) {
        match at {
            Some(at) => self.templates[at] = template,
            None => self.templates.push(template),
        }
        self.templates.sort_by_key(|template| template.name.to_lowercase());
    }

    pub fn delete_template(&mut self, name: &str) {
        self.templates.retain(|template| template.name != name);
    }
}

/// The entries of a saved `list` that don't read as a `T`.
fn unread<T: serde::de::DeserializeOwned>(list: &serde_json::Value) -> Vec<serde_json::Value> {
    list.as_array().into_iter().flatten().filter(|entry| serde_json::from_value::<T>((*entry).clone()).is_err()).cloned().collect()
}

fn yes() -> bool {
    true
}

fn default_smtp_port() -> u16 {
    DEFAULT_SMTP_PORT
}

/// What's saved at `path`, if it's there and reads. One that is there but doesn't read (cut
/// short, not UTF-8, not allowed to be read) is moved aside as `<name>.unreadable-<time>`, so
/// saving afresh doesn't destroy what someone may yet recover. Only a missing file is None
/// without more ado.
pub(crate) fn read_or_set_aside<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let problem = match std::fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => error.to_string(),
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(saved) => return Some(saved),
            Err(error) => error.to_string(),
        },
    };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or_default();
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let aside = path.with_file_name(format!("{name}.unreadable-{stamp}"));
    match std::fs::rename(path, &aside) {
        Ok(()) => eprintln!("Vixen couldn't read {} ({problem}), so it starts afresh. The old file is kept as {}.", path.display(), aside.display()),
        Err(error) => eprintln!("Vixen couldn't read {} ({problem}), nor move it aside ({error}).", path.display()),
    }
    None
}

impl Config {
    pub fn load(path: &Path) -> Self {
        let mut config = read_or_set_aside::<Config>(path).unwrap_or(Config {
            smtp_port: DEFAULT_SMTP_PORT,
            services: HashMap::new(),
            service_versions: Vec::new(),
            preferences: Preferences::default(),
            providers: Vec::new(),
            removed_clis: Vec::new(),
            templates: Vec::new(),
            schedules: Vec::new(),
            triggers: Vec::new(),
            relay: crate::mail_relay::Relay::default(),
            webhooks: crate::webhooks::TunnelSettings::default(),
            local_https: crate::local_https::LocalHttpsSettings::default(),
            setup_done: false,
            coding_agents: crate::coding_agents::Record::default(),
            path: PathBuf::new(),
            unread_schedules: Vec::new(),
            unread_triggers: Vec::new(),
        });
        config.path = path.to_path_buf();
        let saved = std::fs::read_to_string(path).ok().and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok()).unwrap_or_default();
        config.unread_schedules = unread::<crate::schedules::Schedule>(&saved["schedules"]);
        config.unread_triggers = unread::<crate::triggers::Trigger>(&saved["triggers"]);
        config.providers.retain(|provider| providers::kind(&provider.kind).is_some());
        // The coding CLIs (Claude Code, Codex, Gemini) come first, without those the user
        // removed. Claude Code is always there, whatever the file says.
        let mut at = 0;
        for kind in providers::KINDS.iter().filter(|kind| kind.builtin) {
            let found = config.providers.iter().position(|provider| provider.id == kind.id);
            if found.is_none() && !providers::is_claude_code(kind.id) && config.removed_clis.iter().any(|id| id == kind.id) {
                continue;
            }
            let mut builtin = found.map(|index| config.providers.remove(index)).unwrap_or_else(|| Provider::builtin(kind));
            builtin.add_missing_seeds();
            config.providers.insert(at, builtin);
            at += 1;
        }
        config.removed_clis = providers::removed_clis(&config.providers);
        if config.preferences.provider.is_empty() {
            config.preferences.provider = providers::CLAUDE_CODE.into();
        }
        config.preferences.repair(&config.providers);
        config
    }

    /// Take changed providers, remembering which built-in CLIs are gone. A default or reviewer
    /// that ran on one of them falls back.
    pub fn set_providers(&mut self, providers: Vec<Provider>) {
        self.preferences.repair(&providers);
        self.removed_clis = providers::removed_clis(&providers);
        self.providers = providers;
    }

    /// Save the settings, saying why when they couldn't be: for a change the user just made.
    pub fn try_save(&self) -> Result<(), String> {
        let mut saved = serde_json::to_value(self).map_err(|e| format!("Vixen couldn't save its settings: {e}"))?;
        for (list, unread) in [("schedules", &self.unread_schedules), ("triggers", &self.unread_triggers)] {
            if let Some(list) = saved.get_mut(list).and_then(serde_json::Value::as_array_mut) {
                list.extend(unread.iter().cloned());
            }
        }
        let json = serde_json::to_string_pretty(&saved).map_err(|e| format!("Vixen couldn't save its settings: {e}"))?;
        // Never half written: a crash mid-write would lose every setting on the next start.
        crate::agents::write_atomically(&self.path, &json)
    }

    /// Make a change the user asked for and save it. When either fails nothing changes, here or
    /// on disk, so what isn't saved, such as a lower number of mails to keep, never takes effect.
    pub fn change_and_save(&mut self, change: impl FnOnce(&mut Self) -> Result<(), String>) -> Result<(), String> {
        let before = self.clone();
        let saved = change(self).and_then(|()| self.try_save());
        if saved.is_err() {
            *self = before;
        }
        saved
    }

    /// Save the settings for a change Vixen made by itself, logging a failure.
    pub fn save(&self) {
        if let Err(error) = self.try_save() {
            eprintln!("{error}");
        }
    }

    pub fn service(&self, id: &str, default_port: u16) -> ServiceConfig {
        self.services.get(id).cloned().unwrap_or(ServiceConfig { port: default_port, autostart: false, key: None })
    }
}

pub const APPEARANCES: &[&str] = &["system", "light", "dark"];
/// Where the built-in terminal opens: beside the conversation, or below it.
pub const TERMINAL_POSITIONS: &[&str] = &["side", "bottom"];
/// How a task's changes are drawn: old and new lines under each other, or side by side.
const DIFF_LAYOUTS: &[&str] = &["stacked", "side_by_side"];
/// The colours of removed and added lines.
const DIFF_COLORS: &[&str] = &["red_green", "blue_orange"];
/// Which of an agent's tool calls its conversation shows.
const TOOL_CALLS: &[&str] = &["all", "hide_successful", "hide_all"];
/// The smallest and largest text sizes Settings offers, in pixels: for the interface, code and
/// the built-in terminal. `SIZES` in look-logic.ts holds the same ranges.
const INTERFACE_SIZES: RangeInclusive<f64> = 11.0..=16.0;
const CODE_SIZES: RangeInclusive<f64> = 9.0..=20.0;
const TERMINAL_SIZES: RangeInclusive<f64> = 9.0..=24.0;
/// The longest font name taken, in characters.
const MAX_FONT_NAME: usize = 100;
/// What agents may do without asking. Plan: they only plan until the user approves the plan.
pub const PERMISSION_MODES: &[&str] = &["auto", "acceptEdits", "default", "allowAll", crate::engine::plan::PLAN];
/// Whose tools Claude Code agents use: their own, or Vixen's (served over MCP, as engine agents use them).
pub const CLAUDE_CODE_TOOLS: &[&str] = &["own", "vixen"];
/// How many agents may work at once; empty is no limit.
pub const MAX_AGENTS: &[&str] = &["", "1", "2", "3", "4", "5", "6", "8", "10"];
/// After how many days in the archive a task is deleted by itself; empty is never.
pub const DELETE_ARCHIVED_AFTER: &[&str] = &["", "7", "14", "30", "60", "90"];
/// The most one agent may be allowed to spend in one go, in US dollars.
pub const MAX_BUDGET: f64 = 1000.0;
/// How many reviews may ask for changes before Vixen leaves the merge to the user.
pub const REVIEW_ROUNDS: &[&str] = &["1", "2", "3", "5", "10"];
/// How many projects' checks run at the same time.
pub const CHECKS_AT_ONCE: &[&str] = &["1", "2", "3", "4", "6", "8"];
/// After how many minutes a setup script or a check is stopped.
pub const SCRIPT_TIMEOUTS: &[&str] = &["5", "15", "30", "60", "120"];
/// How many caught mails, and how many caught webhooks, are kept.
pub const KEPT: &[&str] = &["100", "250", "500", "1000", "2500"];
/// How many of each are kept unless the user picks another number.
pub const DEFAULT_KEPT: usize = 1000;
/// Which key sends a message: Enter, or ⌘Enter with Enter for a new line.
pub const SEND_WITH: &[&str] = &["enter", "command_enter"];
/// What a project can let each of its agents spend, in US dollars, before it stops and asks.
/// Empty is no limit. The Settings page also takes other amounts (`is_budget`).
pub const BUDGETS: &[&str] = &["", "1", "5", "20", "50"];
/// The highest daily or weekly spending limit, in US dollars.
const MAX_AMOUNT: f64 = 1_000_000.0;

/// Whether `value` is an amount of US dollars above zero and at most `highest`, with at most two
/// decimals, such as `25` or `7.50`, or empty for no limit. Only digits and a point, so no
/// `inf`, `NaN` or `1e3`, which Rust would read as a number too.
fn is_dollars(value: &str, highest: f64) -> bool {
    let (dollars, cents) = value.split_once('.').unwrap_or((value, "0"));
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let plain = digits(dollars) && digits(cents) && cents.len() <= 2;
    value.is_empty() || (plain && value.parse().is_ok_and(|amount: f64| amount > 0.0 && amount <= highest))
}

/// Whether `value` is a daily or weekly spending limit.
fn is_amount(value: &str) -> bool {
    is_dollars(value, MAX_AMOUNT)
}

/// Whether `value` can be what one agent may spend before it stops and asks.
fn is_budget(value: &str) -> bool {
    is_dollars(value, MAX_BUDGET)
}

/// How many tokens a chat may hold before it is summarized; a smaller model does so sooner.
pub const COMPACT_AT: &[&str] = &["100000", "150000", "200000", "300000", "400000", "600000", "800000"];
/// Which model a Task subagent runs on: picked by the agent for each, or the agent's own.
pub const SUBAGENT_MODELS: &[&str] = &["", "same"];
/// Web search services for agents on Vixen's tools. Empty is none: agents then search with what
/// they run in, such as Claude Code's own search, if that can.
pub const WEB_SEARCH: &[&str] = &["", "brave", "tavily"];

/// The Keychain account of the Linear API key, for tasks started from Linear issues.
pub const LINEAR_ACCOUNT: &str = "linear";
/// The Keychain account of the Sentry token, for tasks started from Sentry errors.
pub const SENTRY_ACCOUNT: &str = "sentry";

/// The Keychain account of a web search service's key.
pub fn search_account(service: &str) -> String {
    format!("search_{service}")
}

/// The most shortcuts kept, and the longest an action's name and its keys may be, in bytes.
const MAX_SHORTCUTS: usize = 100;
const MAX_SHORTCUT_ACTION: usize = 40;
const MAX_SHORTCUT_KEYS: usize = 24;

/// Whether `keys` could be a shortcut's: short, and without control characters.
pub fn is_shortcut(keys: &str) -> bool {
    keys.len() <= MAX_SHORTCUT_KEYS && !keys.chars().any(char::is_control)
}

/// The longest instructions for every agent, in bytes.
pub const MAX_INSTRUCTIONS: usize = 10_000;

/// Claude Code's `--effort` levels; empty leaves it to Claude Code.
pub const EFFORTS: &[&str] = &["", "low", "medium", "high", "xhigh", "max"];
/// Editors Settings offers, when they're installed: for every stack, not one.
pub const EDITORS: &[&str] = &[
    "Visual Studio Code",
    "Cursor",
    "Windsurf",
    "Zed",
    "Sublime Text",
    "Nova",
    "Xcode",
    "IntelliJ IDEA",
    "IntelliJ IDEA CE",
    "WebStorm",
    "PyCharm",
    "PyCharm CE",
    "PhpStorm",
    "RubyMine",
    "GoLand",
    "RustRover",
    "Rider",
    "CLion",
    "Android Studio",
];
pub const TERMINALS: &[&str] = &["Terminal", "iTerm", "Warp", "Ghostty", "kitty", "WezTerm", "Alacritty"];
/// Vixen's own sounds, with the names Settings shows: the ones that rise suit a finished task,
/// the ones that repeat or fall a task that needs you. All but Ding ding are made by
/// `scripts/make-sounds.py` and shipped in `src-tauri/sounds`; Ding ding is macOS's Glass twice.
pub const VIXEN_SOUNDS: &[(&str, &str)] =
    &[("marimba", "Marimba"), ("kalimba", "Kalimba"), ("sparkle", "Sparkle"), ("ding-ding", "Ding ding"), ("doorbell", "Doorbell"), ("knock", "Knock knock")];

pub fn is_vixen_sound(name: &str) -> bool {
    VIXEN_SOUNDS.iter().any(|(id, _)| *id == name)
}

/// The macOS system sounds by file name, with the names Settings shows, in that name's order.
/// Glass sounds like a ding, not like glass. An empty sound means silence.
pub const SOUNDS: &[(&str, &str)] = &[
    ("", "None"),
    ("Basso", "Basso"),
    ("Blow", "Blow"),
    ("Bottle", "Bottle"),
    ("Glass", "Ding"),
    ("Frog", "Frog"),
    ("Funk", "Funk"),
    ("Hero", "Hero"),
    ("Morse", "Morse"),
    ("Ping", "Ping"),
    ("Pop", "Pop"),
    ("Purr", "Purr"),
    ("Sosumi", "Sosumi"),
    ("Submarine", "Submarine"),
    ("Tink", "Tink"),
];

/// A sound Settings offers: macOS's, Vixen's, or silence.
pub fn is_sound(name: &str) -> bool {
    SOUNDS.iter().any(|(id, _)| *id == name) || is_vixen_sound(name)
}

/// Whether `name` can be a font's name. The UI writes it as a CSS string, whatever is in it.
pub fn is_font_name(name: &str) -> bool {
    name.chars().count() <= MAX_FONT_NAME && !name.chars().any(char::is_control)
}

/// What a notification is for, which picks its sound and whether the user wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    /// A task finished its turn, or was merged on its own.
    Finished,
    /// Mail was caught.
    Mail,
    /// A task asks for permission.
    NeedsPermission,
    /// A task has a plan to approve.
    PlanReady,
    /// A task failed or stopped before it was done: on an error, at a Claude or spending limit, or because
    /// its check, its merge or bringing it back didn't work out.
    Stopped,
    /// A task's snooze ended.
    SnoozeOver,
    /// A task's pull request was found merged on GitHub: shown without a sound, as no task
    /// just finished or needs the user.
    MergedOnGitHub,
    /// Vixen deleted old archived tasks by itself: shown without a sound.
    CleanedUp,
}

impl Alert {
    /// What the end of a turn is: done, unless it stopped on an error or `waits` for an answer.
    /// Only a plan still waits for one then, as other questions expire with their turn.
    pub fn for_ended_turn(failed: bool, waits: bool) -> Self {
        if failed {
            Self::Stopped
        } else if waits {
            Self::PlanReady
        } else {
            Self::Finished
        }
    }
}

/// The choices on the Settings page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "each is its own switch on the Settings page")]
pub struct Preferences {
    pub appearance: String,
    /// The provider agents use by default: an id from `Config::providers`.
    /// `claude_code` (empty in older settings) is Claude Code's own sign-in.
    pub provider: String,
    /// Empty is the provider's default: for Claude Code, whatever it is set to.
    pub model: String,
    pub permission_mode: String,
    /// Whose tools Claude Code agents use: one of `CLAUDE_CODE_TOOLS`.
    pub claude_code_tools: String,
    /// Agents' commands run in a sandbox that keeps their writes inside the worktree.
    pub sandbox: bool,
    /// A new agent reads the project in place, and gets its worktree the first time it
    /// changes something, so a question costs no setup.
    #[serde(default = "yes")]
    pub worktree_when_needed: bool,
    /// How hard agents think: one of `EFFORTS`.
    pub effort: String,
    /// The web search service agents on Vixen's tools use: one of `WEB_SEARCH`.
    pub web_search: String,
    /// Added to every agent's system prompt.
    pub instructions: String,
    /// How many agents may work at once; more wait in the queue. Empty is no limit. One of `MAX_AGENTS`.
    #[serde(default)]
    pub max_agents: String,
    /// What one agent may spend before it stops, in US dollars such as `7.50` (`is_budget`).
    /// Empty is no limit.
    #[serde(default)]
    pub agent_budget: String,
    /// What all agents together may spend in a day, in US dollars: a preset or the user's own
    /// amount (`is_amount`). Empty, as in settings from before there was one, is no limit.
    #[serde(default)]
    pub daily_limit: String,
    /// The same for the last seven days.
    #[serde(default)]
    pub weekly_limit: String,
    /// How many tokens a chat may hold before it is summarized: one of `COMPACT_AT`. Settings
    /// from before it could be picked get the default.
    #[serde(default = "default_compact_at")]
    pub compact_at: String,
    /// Tell agents about failed checks and comments on their pull requests.
    #[serde(default = "yes")]
    pub watch_pull_requests: bool,
    /// Keep a merged task's conversation in the archive, rather than deleting the task.
    #[serde(default = "yes")]
    pub archive_merged: bool,
    /// Archive a task by itself once its pull request was merged on GitHub. Off unless the user
    /// turns it on, in older settings too.
    #[serde(default)]
    pub archive_merged_on_github: bool,
    /// Delete tasks this many days after they were archived: one of `DELETE_ARCHIVED_AFTER`.
    /// Empty, also in older settings, is never.
    #[serde(default)]
    pub delete_archived_after: String,
    /// Keep the Mac from going to sleep while a task works.
    #[serde(default = "yes")]
    pub keep_awake: bool,
    /// Tasks the Claude limit stopped go on by themselves once it resets.
    #[serde(default = "yes")]
    pub continue_after_limit: bool,
    /// How many reviews may ask for changes before merging is left to the user: one of `REVIEW_ROUNDS`.
    pub review_rounds: String,
    /// How many checks run at once, across every project: one of `CHECKS_AT_ONCE`.
    pub checks_at_once: String,
    /// How many minutes a setup script or a check may take: one of `SCRIPT_TIMEOUTS`.
    pub script_timeout: String,
    /// How many caught mails are kept: one of `KEPT`. Older settings keep 1000, as Vixen always did.
    pub mails_kept: String,
    /// How many caught webhooks are kept: one of `KEPT`, as for mail.
    pub webhooks_kept: String,
    /// Which model Task subagents run on: one of `SUBAGENT_MODELS`, empty for the agent's pick.
    #[serde(default)]
    pub subagent_model: String,
    /// What reviewers run on; None, also in settings from before it could be picked, is the
    /// model of the agent they review.
    #[serde(default)]
    pub reviewer: Option<ModelChoice>,
    /// Delete folders under the worktree root that no task owns, when nothing in them would be lost.
    #[serde(default = "yes")]
    pub clear_leftover_folders: bool,
    /// Show the Claude and Codex plans' limits at the top of the menu bar menu. On in older settings too.
    #[serde(default = "yes")]
    pub usage_in_menu_bar: bool,
    /// Agents look up the project's code in Vixen's code map instead of reading whole files.
    #[serde(default = "yes")]
    pub code_map: bool,
    /// A new task pulls the base branch first when the local one is only behind the remote's.
    #[serde(default = "yes")]
    pub pull_base_branch: bool,
    /// Agents suggest one task per feature when asked for several at once, and start them.
    #[serde(default = "yes")]
    pub split_requests: bool,
    /// Agents hear when their changes conflict with another task's. On in older settings too.
    #[serde(default = "yes")]
    pub tell_conflicts: bool,
    /// Offer to keep the user's corrections as instructions of the project. On in older settings too.
    #[serde(default = "yes")]
    pub offer_instructions: bool,
    /// Start a task's app when its worktree is ready and when the task is opened. Projects
    /// with their own setting keep it.
    #[serde(default)]
    pub auto_start_dev_servers: bool,
    /// Tasks' apps report their queries, logs, jobs, dumps and HTTP calls for agents to read.
    /// Off unless the user turns it on, in older settings too.
    #[serde(default)]
    pub runtime_context: bool,
    pub editor: String,
    pub terminal: String,
    /// Where the built-in terminal opens: one of `TERMINAL_POSITIONS`. Older settings get the side.
    pub terminal_position: String,
    /// Keyboard shortcuts the user changed, by action, as macOS writes them (`⇧⌘P`); empty for one
    /// they cleared. Only what differs from the defaults, which `ui/shortcuts-logic.ts` holds with
    /// the rules for them. Older settings have none.
    pub shortcuts: BTreeMap<String, String>,
    /// Which key sends a message: one of `SEND_WITH`. Older settings keep Enter.
    pub send_with: String,
    /// The interface's text size in pixels, within `INTERFACE_SIZES`. Settings from before sizes
    /// and the font could be picked get the ones Vixen always had.
    pub interface_size: f64,
    /// The text size of changes, code blocks and files, within `CODE_SIZES`.
    pub code_size: f64,
    /// The built-in terminal's text size, within `TERMINAL_SIZES`.
    pub terminal_size: f64,
    /// The font for code and the built-in terminal, as the user typed it; empty is Vixen's own.
    pub code_font: String,
    /// How changes are drawn: one of `DIFF_LAYOUTS`. Older settings get stacked.
    pub diff_layout: String,
    /// Leave whitespace changes out of the changes shown. Merging still takes them, and the view
    /// says how many it leaves out. Off in older settings.
    pub diff_hide_whitespace: bool,
    /// The colours of changes: one of `DIFF_COLORS`. Older settings get red and green.
    pub diff_colors: String,
    /// Which tool calls conversations show: one of `TOOL_CALLS`. Older settings show them all.
    pub tool_calls: String,
    /// Played when a task finishes, and for caught mail. It's one of `SOUNDS` or `VIXEN_SOUNDS`.
    pub sound: String,
    /// Played when a task needs you: it asks for permission, has a plan, or stopped with an
    /// error. Settings saved before there were two take the default.
    pub needs_you_sound: String,
    /// Show a macOS banner when an agent needs you and Vixen is in the background.
    pub banners: bool,
    /// Also notify when a mail is caught.
    pub mail_notifications: bool,
    /// Also notify on the phone, through `ntfy` or `pushover`; empty doesn't.
    #[serde(default)]
    pub phone: String,
    /// When the phone hears: empty is only while the user is away from the Mac, `always` is always.
    #[serde(default)]
    pub phone_when: String,
    /// Send reports of crashes and errors, without code, prompts or keys, to the people making Vixen.
    #[serde(default = "yes")]
    pub error_reports: bool,
    /// Look for a newer Vixen now and then, and download it to install on the next restart.
    #[serde(default = "yes")]
    pub check_for_updates: bool,
    /// Vixen's tools are added to Claude Code, Codex and Cursor as an MCP server. Only
    /// `set_coding_agents_mcp` changes it, since it edits their settings files.
    #[serde(default)]
    pub coding_agents_mcp: bool,
    /// Keep Claude Code, Codex and Gemini up to date, the way each was installed, while no agent
    /// uses them. Settings saved before there was this switch have it on.
    #[serde(default = "yes")]
    pub update_coding_tools: bool,
    /// The style of commit messages and pull requests: one of `writing::STYLES`. Older settings
    /// follow the repository's.
    pub writing_style: String,
    /// How to write them when the style is `own`; kept when another is picked.
    pub writing_instructions: String,
    /// Pull requests follow the repository's template when it has one. On in older settings too.
    pub follow_pull_request_template: bool,
    /// How pull requests merge: one of `MERGE_METHODS`. Older settings get `automatic`, which is
    /// how they merged. Projects with their own setting keep it.
    pub merge_method: String,
    /// What new tasks' branches start with, which may be nothing. Older settings get `vixen/`,
    /// as every branch had. Branches made before a change keep their names.
    pub branch_prefix: String,
    /// The message box has a button to dictate with. On in older settings too.
    pub dictation: bool,
    /// The language dictated in, such as `nl-BE`; empty, also in older settings, is the Mac's.
    pub dictation_language: String,
    /// The events the Mac notifies about, with a banner and a sound.
    pub mac_events: Events,
    /// The events the phone notifies about.
    pub phone_events: Events,
    /// Notify about nothing from `quiet_from` to `quiet_to`. Off in older settings.
    pub quiet_hours: bool,
    /// When quiet hours start, such as `22:00`.
    pub quiet_from: String,
    /// When quiet hours are over, on the next day when it's earlier than `quiet_from`.
    pub quiet_to: String,
    /// How many minutes this Mac goes unused before the user counts as away: one of
    /// `phone::AWAY_AFTER`. Older settings get five, as it always was.
    pub phone_away_after: String,
}

fn default_compact_at() -> String {
    crate::agents::DEFAULT_COMPACT_AT.to_string()
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: "system".into(),
            provider: providers::CLAUDE_CODE.into(),
            model: String::new(),
            permission_mode: "auto".into(),
            claude_code_tools: "vixen".into(),
            sandbox: true,
            worktree_when_needed: true,
            effort: String::new(),
            web_search: String::new(),
            instructions: String::new(),
            max_agents: String::new(),
            agent_budget: String::new(),
            daily_limit: String::new(),
            weekly_limit: String::new(),
            compact_at: default_compact_at(),
            watch_pull_requests: true,
            archive_merged: true,
            archive_merged_on_github: false,
            delete_archived_after: String::new(),
            keep_awake: true,
            continue_after_limit: true,
            review_rounds: crate::agents::auto_merge::DEFAULT_ROUNDS.to_string(),
            checks_at_once: crate::agents::test_runner::DEFAULT_CHECKS_AT_ONCE.to_string(),
            script_timeout: (crate::agents::setup::DEFAULT_SCRIPT_TIMEOUT.as_secs() / 60).to_string(),
            mails_kept: DEFAULT_KEPT.to_string(),
            webhooks_kept: DEFAULT_KEPT.to_string(),
            subagent_model: String::new(),
            reviewer: None,
            clear_leftover_folders: true,
            usage_in_menu_bar: true,
            code_map: true,
            pull_base_branch: true,
            split_requests: true,
            tell_conflicts: true,
            offer_instructions: true,
            auto_start_dev_servers: false,
            runtime_context: false,
            editor: "Visual Studio Code".into(),
            terminal: "Terminal".into(),
            terminal_position: "side".into(),
            shortcuts: BTreeMap::new(),
            send_with: "enter".into(),
            interface_size: 13.0,
            code_size: 12.0,
            terminal_size: 12.5,
            code_font: String::new(),
            diff_layout: "stacked".into(),
            diff_hide_whitespace: false,
            diff_colors: "red_green".into(),
            tool_calls: "all".into(),
            sound: "Glass".into(),
            needs_you_sound: "ding-ding".into(),
            banners: true,
            mail_notifications: false,
            phone: String::new(),
            phone_when: String::new(),
            error_reports: true,
            check_for_updates: true,
            coding_agents_mcp: false,
            update_coding_tools: true,
            writing_style: "repository".into(),
            writing_instructions: String::new(),
            follow_pull_request_template: true,
            merge_method: "automatic".into(),
            branch_prefix: branches::DEFAULT_PREFIX.into(),
            dictation: true,
            dictation_language: String::new(),
            mac_events: Events::default(),
            phone_events: Events::default(),
            quiet_hours: false,
            quiet_from: "22:00".into(),
            quiet_to: "08:00".into(),
            phone_away_after: "5".into(),
        }
    }
}

/// Whether `provider` can run agents on `model`: it's switched on and offers it.
fn check_model(provider: &str, model: &str, providers: &[Provider]) -> Result<(), String> {
    if providers::is_builtin(provider) {
        // Empty runs the CLI's own default; anything else must be switched on.
        let id = if providers::is_claude_code(provider) { providers::CLAUDE_CODE } else { provider };
        let models = match providers.iter().find(|candidate| candidate.id == id) {
            Some(builtin) => builtin.models.clone(),
            None if id == providers::CLAUDE_CODE => Provider::claude_code().models,
            None => return Err("That provider was removed. Add it again on the Settings page.".into()),
        };
        if !model.is_empty() && !models.iter().any(|offered| offered == model) {
            return Err(format!("Unknown model: {model}"));
        }
    } else {
        let provider = providers.iter().find(|candidate| candidate.id == provider).ok_or("That provider no longer exists.")?;
        if !provider.enabled {
            return Err(format!("{} can't run agents.", provider.name));
        }
        if !provider.models.iter().any(|offered| offered == model) {
            return Err(format!("Unknown model for {}: {model}", provider.name));
        }
    }
    Ok(())
}

impl Preferences {
    /// Reject anything the Settings page can't offer, so a bad value never reaches a command line.
    pub fn validate(&self, providers: &[Provider]) -> Result<(), String> {
        let check = |value: &str, allowed: &[&str], what: &str| {
            if allowed.contains(&value) { Ok(()) } else { Err(format!("Unknown {what}: {value}")) }
        };
        check(&self.appearance, APPEARANCES, "appearance")?;
        check_model(&self.provider, &self.model, providers)?;
        if let Some(reviewer) = &self.reviewer {
            check_model(&reviewer.provider, &reviewer.model, providers)?;
        }
        check(&self.permission_mode, PERMISSION_MODES, "permission mode")?;
        check(&self.claude_code_tools, CLAUDE_CODE_TOOLS, "choice of tools")?;
        check(&self.effort, EFFORTS, "effort")?;
        check(&self.web_search, WEB_SEARCH, "web search")?;
        check(&self.max_agents, MAX_AGENTS, "number of agents")?;
        check(&self.delete_archived_after, DELETE_ARCHIVED_AFTER, "age for deleting archived tasks")?;
        if !is_budget(&self.agent_budget) {
            return Err("Pick a spending limit from $0.01 to $1,000.".into());
        }
        check(&self.review_rounds, REVIEW_ROUNDS, "number of review rounds")?;
        check(&self.checks_at_once, CHECKS_AT_ONCE, "number of checks at once")?;
        check(&self.script_timeout, SCRIPT_TIMEOUTS, "time limit for scripts")?;
        check(&self.mails_kept, KEPT, "number of mails to keep")?;
        check(&self.webhooks_kept, KEPT, "number of webhooks to keep")?;
        check(&self.send_with, SEND_WITH, "key to send with")?;
        if !is_amount(&self.daily_limit) || !is_amount(&self.weekly_limit) {
            return Err("Choose a limit from $0.01 to $1,000,000, such as 25 or 7.50.".into());
        }
        check(&self.compact_at, COMPACT_AT, "chat length")?;
        check(&self.subagent_model, SUBAGENT_MODELS, "subagent model")?;
        check(&self.editor, EDITORS, "editor")?;
        check(&self.terminal, TERMINALS, "terminal")?;
        check(&self.terminal_position, TERMINAL_POSITIONS, "place for the terminal")?;
        check(&self.diff_layout, DIFF_LAYOUTS, "layout for changes")?;
        check(&self.diff_colors, DIFF_COLORS, "colours for changes")?;
        check(&self.tool_calls, TOOL_CALLS, "choice of tool calls to show")?;
        for (size, range, what) in [(self.interface_size, INTERFACE_SIZES, "interface"), (self.code_size, CODE_SIZES, "code"), (self.terminal_size, TERMINAL_SIZES, "terminal")] {
            if !range.contains(&size) {
                return Err(format!("Choose a size from {} to {} px for {what} text.", range.start(), range.end()));
            }
        }
        if !is_font_name(&self.code_font) {
            return Err("Choose a font name under 100 characters.".into());
        }
        check(&self.phone, crate::phone::SERVICES, "phone notification service")?;
        check(&self.phone_when, crate::phone::WHEN, "time to notify the phone")?;
        check(&self.phone_away_after, crate::phone::AWAY_AFTER, "time until you count as away")?;
        for time in [&self.quiet_from, &self.quiet_to] {
            if !notify_rules::is_offered_time(time) {
                return Err(format!("Unknown time for quiet hours: {time}"));
            }
        }
        for sound in [&self.sound, &self.needs_you_sound] {
            if !is_sound(sound) {
                return Err(format!("Unknown sound: {sound}"));
            }
        }
        if self.shortcuts.len() > MAX_SHORTCUTS || self.shortcuts.iter().any(|(action, keys)| action.len() > MAX_SHORTCUT_ACTION || !is_shortcut(keys)) {
            return Err("Those keys can't be a shortcut. Pick others.".into());
        }
        if self.instructions.len() > MAX_INSTRUCTIONS {
            return Err("Keep the instructions under 10,000 characters.".into());
        }
        check(&self.writing_style, writing::STYLES, "writing style")?;
        check(&self.merge_method, MERGE_METHODS, "way to merge")?;
        branches::check_prefix(&self.branch_prefix)?;
        if !dictation::is_language(&self.dictation_language) {
            return Err(format!("Unknown language for dictation: {}", self.dictation_language));
        }
        if self.writing_instructions.chars().count() > writing::MAX_INSTRUCTIONS {
            return Err("Keep the writing instructions to 2,000 characters.".into());
        }
        Ok(())
    }

    /// Put each setting a newer or older Vixen left with a value this one doesn't offer back
    /// to its default, leaving the others as they are: Claude Code's own sign-in if the
    /// default provider or model went away, the author's model if the reviewers' did, the
    /// default sound if Vixen no longer has the one picked. Afterwards `validate` passes. Returns whether anything changed.
    pub fn repair(&mut self, providers: &[Provider]) -> bool {
        let defaults = Self::default();
        let mut changed = false;
        let mut keep_offered = |value: &mut String, offered: &dyn Fn(&str) -> bool, default: String| {
            if !offered(value) {
                *value = default;
                changed = true;
            }
        };
        let listed = |allowed: &'static [&'static str]| move |value: &str| allowed.contains(&value);
        keep_offered(&mut self.appearance, &listed(APPEARANCES), defaults.appearance);
        keep_offered(&mut self.permission_mode, &listed(PERMISSION_MODES), defaults.permission_mode);
        keep_offered(&mut self.claude_code_tools, &listed(CLAUDE_CODE_TOOLS), defaults.claude_code_tools);
        keep_offered(&mut self.effort, &listed(EFFORTS), defaults.effort);
        keep_offered(&mut self.web_search, &listed(WEB_SEARCH), defaults.web_search);
        keep_offered(&mut self.max_agents, &listed(MAX_AGENTS), defaults.max_agents);
        keep_offered(&mut self.delete_archived_after, &listed(DELETE_ARCHIVED_AFTER), defaults.delete_archived_after);
        keep_offered(&mut self.agent_budget, &is_budget, defaults.agent_budget);
        keep_offered(&mut self.review_rounds, &listed(REVIEW_ROUNDS), defaults.review_rounds);
        keep_offered(&mut self.checks_at_once, &listed(CHECKS_AT_ONCE), defaults.checks_at_once);
        keep_offered(&mut self.script_timeout, &listed(SCRIPT_TIMEOUTS), defaults.script_timeout);
        keep_offered(&mut self.mails_kept, &listed(KEPT), defaults.mails_kept);
        keep_offered(&mut self.webhooks_kept, &listed(KEPT), defaults.webhooks_kept);
        keep_offered(&mut self.send_with, &listed(SEND_WITH), defaults.send_with);
        keep_offered(&mut self.daily_limit, &is_amount, defaults.daily_limit);
        keep_offered(&mut self.weekly_limit, &is_amount, defaults.weekly_limit);
        keep_offered(&mut self.compact_at, &listed(COMPACT_AT), defaults.compact_at);
        keep_offered(&mut self.subagent_model, &listed(SUBAGENT_MODELS), defaults.subagent_model);
        keep_offered(&mut self.editor, &listed(EDITORS), defaults.editor);
        keep_offered(&mut self.terminal, &listed(TERMINALS), defaults.terminal);
        keep_offered(&mut self.terminal_position, &listed(TERMINAL_POSITIONS), defaults.terminal_position);
        keep_offered(&mut self.phone, &listed(crate::phone::SERVICES), defaults.phone);
        keep_offered(&mut self.phone_when, &listed(crate::phone::WHEN), defaults.phone_when);
        keep_offered(&mut self.phone_away_after, &listed(crate::phone::AWAY_AFTER), defaults.phone_away_after);
        keep_offered(&mut self.quiet_from, &notify_rules::is_offered_time, defaults.quiet_from);
        keep_offered(&mut self.quiet_to, &notify_rules::is_offered_time, defaults.quiet_to);
        keep_offered(&mut self.sound, &is_sound, defaults.sound);
        keep_offered(&mut self.needs_you_sound, &is_sound, defaults.needs_you_sound);
        keep_offered(&mut self.writing_style, &listed(writing::STYLES), defaults.writing_style);
        keep_offered(&mut self.merge_method, &listed(MERGE_METHODS), defaults.merge_method);
        keep_offered(&mut self.branch_prefix, &|prefix| branches::check_prefix(prefix).is_ok(), defaults.branch_prefix);
        keep_offered(&mut self.dictation_language, &dictation::is_language, defaults.dictation_language);
        keep_offered(&mut self.diff_layout, &listed(DIFF_LAYOUTS), defaults.diff_layout);
        keep_offered(&mut self.diff_colors, &listed(DIFF_COLORS), defaults.diff_colors);
        keep_offered(&mut self.tool_calls, &listed(TOOL_CALLS), defaults.tool_calls);
        keep_offered(&mut self.code_font, &is_font_name, defaults.code_font);
        // Actions this Vixen doesn't know stay: a newer one saved them, and the screen passes them over.
        let shortcuts = self.shortcuts.len();
        self.shortcuts.retain(|action, keys| action.len() <= MAX_SHORTCUT_ACTION && is_shortcut(keys));
        while self.shortcuts.len() > MAX_SHORTCUTS {
            self.shortcuts.pop_last();
        }
        changed |= self.shortcuts.len() != shortcuts;
        for (size, range) in [(&mut self.interface_size, INTERFACE_SIZES), (&mut self.code_size, CODE_SIZES), (&mut self.terminal_size, TERMINAL_SIZES)] {
            if !range.contains(size) {
                *size = size.clamp(*range.start(), *range.end());
                changed = true;
            }
        }
        if let Some((end, _)) = self.writing_instructions.char_indices().nth(writing::MAX_INSTRUCTIONS) {
            self.writing_instructions.truncate(end);
            changed = true;
        }
        if self.instructions.len() > MAX_INSTRUCTIONS {
            let end = (0..=MAX_INSTRUCTIONS).rev().find(|end| self.instructions.is_char_boundary(*end)).unwrap_or(0);
            self.instructions.truncate(end);
            changed = true;
        }
        if check_model(&self.provider, &self.model, providers).is_err() {
            self.provider = providers::CLAUDE_CODE.into();
            self.model.clear();
            changed = true;
        }
        if self.reviewer.as_ref().is_some_and(|reviewer| check_model(&reviewer.provider, &reviewer.model, providers).is_err()) {
            self.reviewer = None;
            changed = true;
        }
        changed
    }

    /// How many caught mails to keep.
    pub fn mails_to_keep(&self) -> usize {
        self.mails_kept.parse().unwrap_or(DEFAULT_KEPT)
    }

    /// How many caught webhooks to keep.
    pub fn webhooks_to_keep(&self) -> usize {
        self.webhooks_kept.parse().unwrap_or(DEFAULT_KEPT)
    }

    /// The sound to play for this kind of notification; empty is silence.
    pub fn sound_for(&self, alert: Alert) -> &str {
        match alert {
            Alert::Finished | Alert::Mail => &self.sound,
            Alert::NeedsPermission | Alert::PlanReady | Alert::Stopped | Alert::SnoozeOver => &self.needs_you_sound,
            Alert::MergedOnGitHub | Alert::CleanedUp => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_from_before_they_had_keys_keep_their_settings() {
        let config: Config = serde_json::from_str(r#"{"services": {"typesense": {"port": 8200, "autostart": true}}}"#).unwrap();
        let service = config.service("typesense", 8108);
        assert_eq!((service.port, service.autostart, service.key), (8200, true, None));
    }

    #[test]
    fn a_config_that_wont_read_is_moved_aside_not_overwritten() {
        let folder = std::env::temp_dir().join(format!("vixen-config-unreadable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.json");
        std::fs::write(&path, r#"{"smtp_port": 2600, "schedules": [ broken"#).unwrap();
        let config = Config::load(&path);
        assert_eq!(config.smtp_port, DEFAULT_SMTP_PORT, "it starts from the defaults");
        config.save();
        let kept: Vec<String> = std::fs::read_dir(&folder).unwrap().filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        let aside = kept.iter().find(|name| name.starts_with("config.json.unreadable-")).cloned();
        let old = aside.map(|name| std::fs::read_to_string(folder.join(name)).unwrap());
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(old.as_deref(), Some(r#"{"smtp_port": 2600, "schedules": [ broken"#), "what it had is kept beside it: {kept:?}");
        assert!(kept.contains(&"config.json".to_string()), "and the new one saved");
    }

    #[test]
    fn a_config_that_cant_be_read_at_all_is_moved_aside_not_overwritten() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("vixen-config-unopenable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let (not_utf8, locked) = (folder.join("not-utf8.json"), folder.join("locked.json"));
        std::fs::write(&not_utf8, b"{\"smtp_port\": 2600, \"preferences\": {\"instructions\": \"\xff\"}}").unwrap();
        std::fs::write(&locked, r#"{"smtp_port": 2600}"#).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        Config::load(&not_utf8).save();
        Config::load(&locked).save();

        let kept: Vec<String> = std::fs::read_dir(&folder).unwrap().filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        for entry in std::fs::read_dir(&folder).unwrap().filter_map(Result::ok) {
            let _ = std::fs::set_permissions(entry.path(), std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::remove_dir_all(&folder);
        assert!(kept.iter().any(|name| name.starts_with("not-utf8.json.unreadable-")), "a file that isn't UTF-8 is kept: {kept:?}");
        assert!(kept.iter().any(|name| name.starts_with("locked.json.unreadable-")), "so is one Vixen may not open: {kept:?}");
    }

    #[test]
    fn debug_builds_keep_their_data_beside_the_installed_apps() {
        let standard = Path::new("/Users/me/Library/Application Support/be.vulpo.vixen");
        assert_eq!(with_suffix(standard, ""), standard, "the installed app keeps the folder macOS gives it");
        assert_eq!(with_suffix(standard, ".dev"), Path::new("/Users/me/Library/Application Support/be.vulpo.vixen.dev"));
        assert_eq!(data_folder(standard), Path::new("/Users/me/Library/Application Support/be.vulpo.vixen.dev"), "tests are a debug build");
    }

    #[test]
    fn a_data_folder_given_by_hand_keeps_its_worktrees_apart_from_the_installed_vixens() {
        let home = Path::new("/Users/me");
        assert_eq!(worktree_root(home, None), Path::new("/Users/me/.vixen/worktrees"), "installs keep the root they always had");
        assert_eq!(
            worktree_root(home, Some(Path::new("/tmp/smoke/fresh"))),
            Path::new("/tmp/smoke/fresh/worktrees"),
            "so clearing leftovers can't reach the installed Vixen's tasks"
        );
    }

    #[test]
    fn templates_are_kept_by_name_in_order_and_replaced_when_saved_again() {
        let mut config: Config = serde_json::from_str("{}").unwrap();
        assert!(config.templates.is_empty(), "a config from before templates has none");
        config.save_template("Upgrade deps", "Upgrade the dependencies.").unwrap();
        config.save_template("add tests", "Add tests for the last change.").unwrap();
        config.save_template("upgrade deps", "Upgrade them, one commit each.").unwrap();
        let names: Vec<&str> = config.templates.iter().map(|template| template.name.as_str()).collect();
        assert_eq!(names, ["add tests", "upgrade deps"]);
        assert_eq!(config.templates[1].text, "Upgrade them, one commit each.");
        assert!(config.save_template(" ", "x").unwrap_err().contains("name"));
        assert!(config.save_template("Empty", "  ").unwrap_err().contains("needs a prompt"));
        config.delete_template("add tests");
        assert_eq!(config.templates.len(), 1);
    }

    #[test]
    fn editing_a_template_renames_it_in_place_and_never_replaces_another() {
        let mut config: Config = serde_json::from_str("{}").unwrap();
        config.edit_template(None, "Tests", "Add tests.").unwrap();
        config.edit_template(None, "Écrire", "Write.").unwrap();
        let pairs = |config: &Config| config.templates.iter().map(|template| (template.name.clone(), template.text.clone())).collect::<Vec<_>>();

        let before = pairs(&config);
        assert_eq!(config.edit_template(None, " tests ", "Other.").unwrap_err(), "There is already a template called “Tests”. Pick another name.");
        assert!(config.edit_template(Some("Tests"), "écrire", "Other.").unwrap_err().contains("“Écrire”"), "nor by renaming, whatever the capitals");
        assert!(config.edit_template(Some("Tests"), " ", "Other.").unwrap_err().contains("name"));
        assert!(config.edit_template(Some("Gone"), "Gone", "Other.").unwrap_err().contains("removed meanwhile"));
        assert_eq!(pairs(&config), before, "a refusal changes nothing");

        config.edit_template(Some("Tests"), "Tests", "Add two tests.").unwrap();
        config.edit_template(Some("Tests"), "tests", "Add two tests.").unwrap();
        config.edit_template(Some("tests"), "Unit tests", "Add two tests.").unwrap();
        assert_eq!(pairs(&config), [("Unit tests".to_string(), "Add two tests.".to_string()), ("Écrire".to_string(), "Write.".to_string())], "the old name is gone");
    }

    #[test]
    fn settings_from_before_these_options_behave_as_they_did() {
        let mut saved: Preferences = serde_json::from_str(r#"{"agent_budget": "20", "terminal": "Ghostty", "compact_at": "200000", "archive_merged": false}"#).unwrap();
        assert_eq!((saved.review_rounds.as_str(), saved.checks_at_once.as_str(), saved.script_timeout.as_str()), ("3", "2", "15"));
        assert_eq!((saved.mails_to_keep(), saved.webhooks_to_keep(), saved.send_with.as_str()), (1000, 1000, "enter"));
        assert_eq!((saved.agent_budget.as_str(), saved.terminal.as_str()), ("20", "Ghostty"));
        assert!(saved.validate(&[]).is_ok() && !saved.repair(&[]));
    }

    #[test]
    fn a_change_that_cant_be_saved_isnt_made() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("unsaved");
        let folder = path.parent().unwrap();
        let mut config = Config::load(&path);
        config.change_and_save(|config| config.edit_template(None, "Tests", "Add tests.")).unwrap();

        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        let failed = config.change_and_save(|config| {
            config.preferences.mails_kept = "100".into();
            config.edit_template(Some("Tests"), "Other", "Add tests.")
        });
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert!(failed.is_err());
        assert_eq!((config.preferences.mails_to_keep(), config.templates[0].name.as_str()), (1000, "Tests"), "so no mail is deleted later either");
        let on_disk = Config::load(&path);
        assert_eq!((on_disk.preferences.mails_to_keep(), on_disk.templates[0].name.as_str()), (1000, "Tests"));
    }

    #[test]
    fn a_spending_limit_can_be_any_amount_to_the_cent_up_to_a_thousand_dollars() {
        let with = |amount: &str| Preferences { agent_budget: amount.into(), ..Preferences::default() };
        for amount in ["", "1", "5", "20", "50", "0.01", "7.5", "7.50", "1000", "1000.00"] {
            assert_eq!(with(amount).validate(&[]), Ok(()), "{amount}");
            assert!(!with(amount).repair(&[]), "{amount}");
        }
        for amount in ["0", "0.00", "-5", "+5", "inf", "NaN", "1e2", "1000.01", "99999999999", "7.505", "7,5", ".5", "5.", " 5", "$5", "five", "٣"] {
            assert!(with(amount).validate(&[]).unwrap_err().contains("spending limit"), "{amount}");
            let mut repaired = with(amount);
            assert!(repaired.repair(&[]), "{amount}");
            assert_eq!(repaired.agent_budget, "", "{amount}");
        }
    }

    #[test]
    fn choices_these_options_dont_offer_go_back_to_the_defaults_one_by_one() {
        let saved = r#"{"review_rounds": "0", "checks_at_once": "64", "script_timeout": "soon", "mails_kept": "0", "webhooks_kept": "250", "send_with": "tab"}"#;
        let mut preferences: Preferences = serde_json::from_str(saved).unwrap();
        assert!(preferences.repair(&[]));
        assert_eq!(preferences, Preferences { webhooks_kept: "250".into(), ..Preferences::default() });
        assert_eq!(preferences.validate(&[]), Ok(()));
    }

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-config-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.json")
    }

    #[test]
    fn an_old_config_without_preferences_gets_the_defaults() {
        let path = temp_path("old");
        std::fs::write(&path, r#"{"smtp_port": 2626, "services": {}}"#).unwrap();
        let config = Config::load(&path);
        assert_eq!(config.smtp_port, 2626);
        assert_eq!(config.preferences, Preferences::default());
        assert!(!config.local_https.on && config.local_https.port == 8443, "apps keep their plain addresses");
        assert!(!config.relay.is_set_up(), "no outgoing server until one is set up");
        assert!(config.service_versions.is_empty(), "only the usual versions until others are added");
        assert!(!config.setup_done, "the setup page hasn't been finished");
    }

    #[test]
    fn preferences_survive_a_save_and_load() {
        let path = temp_path("roundtrip");
        let mut config = Config::load(&path);
        config.preferences.model = "haiku".into();
        config.preferences.instructions = "Run Pint.".into();
        config.preferences.banners = false;
        config.save();
        assert_eq!(Config::load(&path).preferences, config.preferences);
    }

    #[test]
    fn missing_preference_fields_fall_back_to_their_defaults() {
        let path = temp_path("partial");
        std::fs::write(&path, r#"{"preferences": {"model": "opus"}}"#).unwrap();
        let preferences = Config::load(&path).preferences;
        assert_eq!(preferences.model, "opus");
        assert_eq!(preferences.permission_mode, "auto");
        assert_eq!(preferences.claude_code_tools, "vixen", "and Claude Code on Vixen’s tools");
        assert!(preferences.sandbox, "older settings get the sandbox");
        assert!(preferences.worktree_when_needed, "and worktrees only when needed");
        assert_eq!(preferences.agent_budget, "", "and no spending limit");
        assert_eq!(preferences.compact_at, "400000", "and long chats summarized at 400k");
        assert!(preferences.watch_pull_requests, "and pull requests watched");
        assert!(preferences.archive_merged, "and merged tasks kept in the archive");
        assert!(!preferences.archive_merged_on_github, "and tasks merged on GitHub left for the user to archive");
        assert_eq!(preferences.delete_archived_after, "", "and nothing in the archive deleted");
        assert!(preferences.keep_awake, "and the Mac kept awake while tasks work");
        assert!(preferences.continue_after_limit, "and tasks going on after the Claude limit");
        assert_eq!(preferences.subagent_model, "", "and subagents on the model their agent picks");
        assert!(preferences.clear_leftover_folders, "and leftover folders cleared");
        assert!(preferences.usage_in_menu_bar, "and the plan limits in the menu bar");
        assert!(preferences.code_map, "and the code map on");
        assert!(preferences.pull_base_branch, "and the base branch pulled before a task starts");
        assert!(preferences.split_requests, "and big requests split into tasks");
        assert!(preferences.tell_conflicts, "and agents told of conflicts");
        assert!(preferences.offer_instructions, "and corrections offered as instructions");
        assert!(!preferences.auto_start_dev_servers, "and no app started by itself");
        assert!(!preferences.runtime_context, "and runtime context off, so nothing is added to their apps");
        assert!(preferences.error_reports, "and error reports on, as the setup page says");
        assert!(preferences.check_for_updates, "and Vixen looking for updates");
        assert!(preferences.update_coding_tools, "and the coding tools kept up to date");
        assert_eq!((preferences.phone.as_str(), preferences.phone_when.as_str()), ("", ""), "and nothing sent to a phone");
        assert_eq!(preferences.sound, "Glass");
    }

    #[test]
    fn a_limit_for_all_agents_is_off_until_its_picked_and_only_takes_an_amount() {
        let old: Preferences = serde_json::from_str(r#"{"agent_budget": "20"}"#).unwrap();
        assert_eq!((old.agent_budget.as_str(), old.daily_limit.as_str(), old.weekly_limit.as_str()), ("20", "", ""));
        assert_eq!(crate::settings::agent_options(&old, &[], |_| None).total, crate::agents::spending::Limits::default());

        for amount in ["", "20", "7.50", "0.01", "1000000"] {
            let saved = Preferences { daily_limit: amount.into(), weekly_limit: amount.into(), ..Preferences::default() };
            assert_eq!(saved.validate(&[]), Ok(()), "{amount}");
            assert!(!saved.clone().repair(&[]), "{amount}");
        }
        for amount in ["0", "0.00", "-5", "NaN", "inf", "infinity", "1e3", "+5", " 5", "5.", ".5", "1.234", "1000000.01", "ten"] {
            for daily in [true, false] {
                let (day, week) = if daily { (amount, "50") } else { ("50", amount) };
                let mut saved = Preferences { daily_limit: day.into(), weekly_limit: week.into(), ..Preferences::default() };
                assert!(saved.validate(&[]).unwrap_err().contains("from $0.01"), "{amount}");
                assert!(saved.repair(&[]), "{amount}");
                assert_eq!((saved.daily_limit.as_str(), saved.weekly_limit.as_str()), if daily { ("", "50") } else { ("50", "") });
                assert_eq!(saved.validate(&[]), Ok(()));
            }
        }
        let set = Preferences { daily_limit: "7.50".into(), weekly_limit: "100".into(), ..Preferences::default() };
        let total = crate::settings::agent_options(&set, &[], |_| None).total;
        assert_eq!(total, crate::agents::spending::Limits { day: Some(7.5), week: Some(100.0) });
    }

    #[test]
    fn settings_from_before_the_coding_tools_switch_keep_them_up_to_date_even_with_vixen_updates_off() {
        let saved: Preferences = serde_json::from_str(r#"{"check_for_updates": false}"#).unwrap();
        assert!(!saved.check_for_updates);
        assert!(saved.update_coding_tools, "its own switch, on by default");
        let saved: Preferences = serde_json::from_str(r#"{"update_coding_tools": false}"#).unwrap();
        assert!(!saved.update_coding_tools);
    }

    #[test]
    fn settings_from_before_archived_tasks_could_delete_themselves_never_delete_any() {
        for (name, saved) in [
            ("before-delete-archived", r#"{"preferences": {"archive_merged": true, "archive_merged_on_github": true, "clear_leftover_folders": true}}"#),
            ("null-delete-archived", r#"{"preferences": {"delete_archived_after": null}}"#),
            ("number-delete-archived", r#"{"preferences": {"delete_archived_after": 7}}"#),
            ("unknown-delete-archived", r#"{"preferences": {"delete_archived_after": "0"}}"#),
            ("word-delete-archived", r#"{"preferences": {"delete_archived_after": "soon"}}"#),
        ] {
            let path = temp_path(name);
            std::fs::write(&path, saved).unwrap();
            assert_eq!(Config::load(&path).preferences.delete_archived_after, "", "{saved}");
        }
        let path = temp_path("chosen-delete-archived");
        std::fs::write(&path, r#"{"preferences": {"delete_archived_after": "30"}}"#).unwrap();
        assert_eq!(Config::load(&path).preferences.delete_archived_after, "30", "a choice is kept");
        assert!(Preferences { delete_archived_after: "1".into(), ..Preferences::default() }.validate(&[]).is_err());
    }

    #[test]
    fn the_defaults_are_valid() {
        assert!(Preferences::default().validate(&[]).is_ok());
    }

    #[test]
    fn values_the_settings_page_doesnt_offer_are_rejected() {
        type Case = (&'static str, Box<dyn Fn(&mut Preferences)>);
        let cases: Vec<Case> = vec![
            ("appearance", Box::new(|p| p.appearance = "neon".into())),
            ("model", Box::new(|p| p.model = "--dangerously".into())),
            ("permission mode", Box::new(|p| p.permission_mode = "bypassPermissions".into())),
            ("choice of tools", Box::new(|p| p.claude_code_tools = "mine".into())),
            ("effort", Box::new(|p| p.effort = "--yolo".into())),
            ("web search", Box::new(|p| p.web_search = "google".into())),
            ("editor", Box::new(|p| p.editor = "/bin/sh".into())),
            ("terminal", Box::new(|p| p.terminal = "Hyper".into())),
            ("place for the terminal", Box::new(|p| p.terminal_position = "top".into())),
            ("layout for changes", Box::new(|p| p.diff_layout = "unified".into())),
            ("colours for changes", Box::new(|p| p.diff_colors = "red".into())),
            ("choice of tool calls", Box::new(|p| p.tool_calls = "some".into())),
            ("interface text", Box::new(|p| p.interface_size = 40.0)),
            ("code text", Box::new(|p| p.code_size = f64::NAN)),
            ("terminal text", Box::new(|p| p.terminal_size = -1.0)),
            ("review rounds", Box::new(|p| p.review_rounds = "0".into())),
            ("checks at once", Box::new(|p| p.checks_at_once = "0".into())),
            ("time limit", Box::new(|p| p.script_timeout = "0".into())),
            ("mails to keep", Box::new(|p| p.mails_kept = "0".into())),
            ("webhooks to keep", Box::new(|p| p.webhooks_kept = "1".into())),
            ("key to send with", Box::new(|p| p.send_with = "tab".into())),
            ("font name", Box::new(|p| p.code_font = "Menlo\n".into())),
            ("sound", Box::new(|p| p.sound = "../../etc/passwd".into())),
            ("sound", Box::new(|p| p.needs_you_sound = "../../etc/passwd".into())),
            ("count as away", Box::new(|p| p.phone_away_after = "7".into())),
            ("quiet hours", Box::new(|p| p.quiet_from = "22:15".into())),
            ("quiet hours", Box::new(|p| p.quiet_to = "25:00".into())),
        ];
        for (what, change) in cases {
            let mut preferences = Preferences::default();
            change(&mut preferences);
            let error = preferences.validate(&[]).unwrap_err();
            assert!(error.contains(what), "{what}: {error}");
        }
    }

    #[test]
    fn a_provider_model_must_be_switched_on() {
        let openrouter = Provider::new("or".into(), providers::kind("openrouter").unwrap(), &[]);
        let openai = Provider::new("oa".into(), providers::kind("openai").unwrap(), &[]);
        let all = vec![openrouter.clone(), openai];

        let mut preferences = Preferences { provider: "or".into(), model: "openai/gpt-5".into(), ..Preferences::default() };
        assert!(preferences.validate(&all).is_ok());

        preferences.model = "opus".into();
        assert!(preferences.validate(&all).unwrap_err().contains("Unknown model"));

        preferences.provider = "oa".into();
        preferences.model = "gpt-5".into();
        assert!(preferences.validate(&all).is_ok(), "every provider runs agents now, through Vixen's engine");

        preferences.provider = "gone".into();
        assert!(preferences.validate(&all).is_err());
    }

    #[test]
    fn a_vanished_default_provider_falls_back_to_claude_codes_sign_in() {
        let mut openrouter = Provider::new("or".into(), providers::kind("openrouter").unwrap(), &[]);
        let mut preferences = Preferences { provider: "or".into(), model: "openai/gpt-5".into(), ..Preferences::default() };
        assert!(!preferences.repair(std::slice::from_ref(&openrouter)));

        openrouter.enabled = false;
        assert!(preferences.repair(&[openrouter]));
        assert_eq!((preferences.provider.as_str(), preferences.model.as_str()), (providers::CLAUDE_CODE, ""));
    }

    #[test]
    fn settings_from_before_reviewers_had_a_model_keep_them_on_the_authors() {
        let mut saved: Preferences = serde_json::from_str(r#"{"provider": "claude_code", "model": "opus", "subagent_model": "same"}"#).unwrap();
        assert_eq!((saved.reviewer.clone(), saved.model.as_str()), (None, "opus"));
        assert!(!saved.repair(&[]));
    }

    #[test]
    fn the_reviewers_model_must_be_switched_on_and_goes_back_to_the_authors_when_its_provider_goes() {
        let mut openrouter = Provider::new("or".into(), providers::kind("openrouter").unwrap(), &[]);
        let on = |provider: &str, model: &str| Preferences { reviewer: Some(ModelChoice { provider: provider.into(), model: model.into() }), ..Preferences::default() };
        let mut preferences = on("or", "openai/gpt-5");
        assert_eq!(preferences.validate(std::slice::from_ref(&openrouter)), Ok(()));
        assert!(!preferences.repair(std::slice::from_ref(&openrouter)));
        assert!(on("or", "opus").validate(std::slice::from_ref(&openrouter)).is_err());
        assert!(on("gone", "x").validate(std::slice::from_ref(&openrouter)).is_err());
        let codex = Provider::builtin(providers::kind(providers::CODEX).unwrap());
        assert_eq!(on(providers::CODEX, "").validate(&[codex]), Ok(()), "Codex's own default");
        assert!(on(providers::CODEX, "").validate(&[]).is_err(), "Codex was removed");

        openrouter.enabled = false;
        assert!(preferences.repair(std::slice::from_ref(&openrouter)));
        assert_eq!(preferences.reviewer, None);
        assert_eq!(preferences.validate(&[openrouter]), Ok(()), "so the next save of the settings works");
    }

    #[test]
    fn providers_survive_a_save_and_load_and_unknown_kinds_are_dropped() {
        let path = temp_path("providers");
        let _ = std::fs::remove_file(&path);
        let mut config = Config::load(&path);
        assert_eq!(config.providers[0].id, providers::CLAUDE_CODE, "a fresh config starts with Claude Code");
        assert_eq!(config.providers[1].id, providers::CODEX, "and Codex");
        assert_eq!(config.providers[2].id, providers::GEMINI_CLI, "and Gemini");
        config.providers.push(Provider::new("a1".into(), providers::kind("ollama").unwrap(), &[]));
        config.save();
        assert_eq!(Config::load(&path).providers, config.providers);

        std::fs::write(&path, r#"{"providers": [{"id": "x", "kind": "skynet", "name": "?"}]}"#).unwrap();
        let ids: Vec<String> = Config::load(&path).providers.into_iter().map(|provider| provider.id).collect();
        assert_eq!(ids, [providers::CLAUDE_CODE, providers::CODEX, providers::GEMINI_CLI]);
    }

    #[test]
    fn a_removed_cli_stays_removed_after_a_restart_until_its_added_again() {
        let path = temp_path("removed-cli");
        let _ = std::fs::remove_file(&path);
        let ids = |config: &Config| config.providers.iter().map(|provider| provider.id.clone()).collect::<Vec<_>>();
        let mut config = Config::load(&path);
        config.preferences.provider = providers::CODEX.into();
        config.preferences.reviewer = Some(ModelChoice { provider: providers::CODEX.into(), model: String::new() });

        let mut without = config.providers.clone();
        providers::remove(&mut without, providers::CODEX).unwrap();
        config.set_providers(without);
        config.save();
        let mut config = Config::load(&path);
        assert_eq!(ids(&config), [providers::CLAUDE_CODE, providers::GEMINI_CLI]);
        assert_eq!((config.preferences.provider.as_str(), &config.preferences.reviewer), (providers::CLAUDE_CODE, &None));

        let mut with = config.providers.clone();
        providers::add(&mut with, providers::kind(providers::CODEX).unwrap(), String::new()).unwrap();
        config.set_providers(with);
        config.save();
        assert_eq!(ids(&Config::load(&path)), [providers::CLAUDE_CODE, providers::CODEX, providers::GEMINI_CLI]);
    }

    #[test]
    fn claude_code_is_there_even_when_the_settings_file_says_it_was_removed() {
        let path = temp_path("removed-claude");
        std::fs::write(&path, r#"{"removed_clis": ["claude_code", "gemini_cli", "unknown"]}"#).unwrap();
        let config = Config::load(&path);
        let ids: Vec<&str> = config.providers.iter().map(|provider| provider.id.as_str()).collect();
        assert_eq!(ids, [providers::CLAUDE_CODE, providers::CODEX]);
    }

    #[test]
    fn older_settings_move_to_the_claude_code_provider_and_keep_it_first() {
        let path = temp_path("claude-first");
        std::fs::write(
            &path,
            r#"{"preferences": {"provider": "", "model": "opus"},
                "providers": [{"id": "or", "kind": "openrouter", "name": "OpenRouter"},
                              {"id": "claude_code", "kind": "claude_code", "name": "Claude Code", "models": ["opus"], "available": [{"id": "opus"}]}]}"#,
        )
        .unwrap();
        let config = Config::load(&path);
        let ids: Vec<&str> = config.providers.iter().map(|provider| provider.id.as_str()).collect();
        assert_eq!(ids, [providers::CLAUDE_CODE, providers::CODEX, providers::GEMINI_CLI, "or"], "the other CLIs arrive after Claude Code, before the user's own");
        assert_eq!(config.providers[0].models, Provider::claude_code().models, "new aliases and versions arrive switched on, in order");
        assert_eq!((config.preferences.provider.as_str(), config.preferences.model.as_str()), (providers::CLAUDE_CODE, "opus"));
    }

    #[test]
    fn codex_can_be_the_default_on_its_own_default_or_a_model_that_is_switched_on() {
        let all = [Provider::claude_code(), Provider::builtin(providers::kind(providers::CODEX).unwrap())];
        let mut preferences = Preferences { provider: providers::CODEX.into(), model: String::new(), ..Preferences::default() };
        assert!(preferences.validate(&all).is_ok(), "Codex's own default");
        preferences.model = "gpt-6.2-sol".into();
        assert!(preferences.validate(&all).is_ok());
        preferences.model = "opus".into();
        assert!(preferences.validate(&all).unwrap_err().contains("Unknown model"), "Claude Code's aliases aren't Codex's");
    }

    #[test]
    fn vixens_own_sounds_are_accepted_for_either_kind_of_notification() {
        let preferences = Preferences { sound: "marimba".into(), needs_you_sound: "knock".into(), ..Preferences::default() };
        assert!(preferences.validate(&[]).is_ok());
        for done in [Alert::Finished, Alert::Mail] {
            assert_eq!(preferences.sound_for(done), "marimba", "{done:?}");
        }
        for needs_you in [Alert::NeedsPermission, Alert::PlanReady, Alert::Stopped, Alert::SnoozeOver] {
            assert_eq!(preferences.sound_for(needs_you), "knock", "{needs_you:?}");
        }
        let silent = Preferences { needs_you_sound: String::new(), ..Preferences::default() };
        assert!(silent.validate(&[]).is_ok());
    }

    #[test]
    fn settings_from_before_notifications_could_be_picked_hear_everything_and_count_as_away_after_five_minutes() {
        let path = temp_path("before-notification-choices");
        std::fs::write(&path, r#"{"preferences": {"banners": false, "sound": "Hero", "phone": "ntfy", "phone_when": "always"}}"#).unwrap();
        let saved = Config::load(&path).preferences;
        let as_before = Preferences { banners: false, sound: "Hero".into(), phone: "ntfy".into(), phone_when: "always".into(), ..Preferences::default() };
        assert_eq!(saved, as_before);
        assert_eq!((saved.mac_events, saved.phone_events), (Events::default(), Events::default()));
        assert_eq!((saved.quiet_hours, saved.phone_away_after.as_str()), (false, "5"));
        let partly: Preferences = serde_json::from_str(r#"{"phone_events": {"finished": false}}"#).unwrap();
        assert_eq!(partly.phone_events, Events { finished: false, ..Events::default() }, "an event it doesn't name stays on");
    }

    #[test]
    fn a_turn_ends_done_stopped_or_with_a_plan_to_approve() {
        assert_eq!(Alert::for_ended_turn(false, false), Alert::Finished);
        assert_eq!(Alert::for_ended_turn(false, true), Alert::PlanReady);
        assert_eq!(Alert::for_ended_turn(true, false), Alert::Stopped);
        assert_eq!(Alert::for_ended_turn(true, true), Alert::Stopped, "the error is the news: its plan was told before");
    }

    #[test]
    fn quiet_times_and_an_away_time_this_vixen_doesnt_offer_go_back_and_the_switches_stay() {
        let saved = r#"{"quiet_hours": true, "quiet_from": "25:00", "quiet_to": "06:30", "phone_away_after": "0", "mac_events": {"plan_ready": false}}"#;
        let mut preferences: Preferences = serde_json::from_str(saved).unwrap();
        assert!(preferences.repair(&[]));
        assert_eq!((preferences.quiet_from.as_str(), preferences.quiet_to.as_str(), preferences.phone_away_after.as_str()), ("22:00", "06:30", "5"));
        assert!(preferences.quiet_hours && !preferences.mac_events.plan_ready);
        assert_eq!(preferences.validate(&[]), Ok(()));
        assert!(!preferences.repair(&[]));
    }

    #[test]
    fn settings_from_before_there_were_two_sounds_keep_theirs_for_finishing() {
        let saved: Preferences = serde_json::from_str(r#"{"sound": "Hero"}"#).unwrap();
        assert_eq!((saved.sound.as_str(), saved.needs_you_sound.as_str()), ("Hero", "ding-ding"));
    }

    #[test]
    fn settings_from_before_the_terminal_could_move_keep_it_on_the_side() {
        let saved: Preferences = serde_json::from_str(r#"{"terminal": "Ghostty"}"#).unwrap();
        assert_eq!((saved.terminal.as_str(), saved.terminal_position.as_str()), ("Ghostty", "side"));
    }

    #[test]
    fn settings_from_before_the_writing_style_follow_the_repository_and_its_template() {
        let saved: Preferences = serde_json::from_str(r#"{"instructions": "Use tabs.", "watch_pull_requests": false}"#).unwrap();
        assert_eq!((saved.writing_style.as_str(), saved.writing_instructions.as_str()), ("repository", ""));
        assert!(saved.follow_pull_request_template);
        assert_eq!(saved.validate(&[]), Ok(()));
    }

    #[test]
    fn settings_from_before_the_branch_prefix_keep_vixens_and_one_git_refuses_goes_back_to_it() {
        let saved: Preferences = serde_json::from_str(r#"{"pull_base_branch": false}"#).unwrap();
        assert_eq!(saved.branch_prefix, "vixen/");
        let mut empty: Preferences = serde_json::from_str(r#"{"branch_prefix": ""}"#).unwrap();
        assert!(empty.validate(&[]).is_ok() && !empty.repair(&[]), "an empty one is a choice");
        let mut refused = Preferences { branch_prefix: "--force ".into(), ..saved };
        assert!(refused.validate(&[]).unwrap_err().contains("branch prefix"));
        assert!(refused.repair(&[]));
        assert_eq!(refused.branch_prefix, "vixen/");
    }

    #[test]
    fn settings_from_before_the_way_to_merge_could_be_picked_merge_as_they_did() {
        let saved: Preferences = serde_json::from_str(r#"{"watch_pull_requests": true, "archive_merged": false}"#).unwrap();
        assert_eq!(saved.merge_method, "automatic");
        let mut unknown = Preferences { merge_method: "octopus".into(), ..saved };
        assert!(unknown.validate(&[]).unwrap_err().contains("way to merge"));
        assert!(unknown.repair(&[]));
        assert_eq!(unknown.merge_method, "automatic");
    }

    #[test]
    fn a_writing_style_vixen_doesnt_know_and_too_long_instructions_are_refused_and_repaired() {
        let mut preferences = Preferences { writing_style: "haiku".into(), ..Preferences::default() };
        assert!(preferences.validate(&[]).unwrap_err().contains("writing style"));
        assert!(preferences.repair(&[]));
        assert_eq!(preferences.writing_style, "repository");

        preferences.writing_instructions = "é".repeat(2_000);
        assert_eq!(preferences.validate(&[]), Ok(()), "counted in characters");
        preferences.writing_instructions.push('é');
        assert!(preferences.validate(&[]).unwrap_err().contains("2,000 characters"));
        assert!(preferences.repair(&[]));
        assert_eq!(preferences.writing_instructions, "é".repeat(2_000));
    }

    #[test]
    fn settings_from_before_shortcuts_could_be_changed_keep_the_defaults() {
        let saved: Preferences = serde_json::from_str(r#"{"sound": "Hero", "terminal_position": "bottom"}"#).unwrap();
        assert!(saved.shortcuts.is_empty());
        assert_eq!((saved.sound.as_str(), saved.terminal_position.as_str()), ("Hero", "bottom"));
    }

    #[test]
    fn changed_shortcuts_are_kept_and_ones_that_cant_be_are_dropped_without_losing_the_rest() {
        let json =
            r#"{"sound": "Hero", "shortcuts": {"mail": "⇧⌘M", "terminal": "", "from-a-newer-vixen": "⌘E", "stop": "⌘\u0007", "agents": "a whole sentence instead of keys"}}"#;
        let mut saved: Preferences = serde_json::from_str(json).unwrap();
        assert!(saved.validate(&[]).is_err());
        assert!(saved.repair(&[]));
        assert!(saved.validate(&[]).is_ok());
        let kept: Vec<(&str, &str)> = saved.shortcuts.iter().map(|(action, keys)| (action.as_str(), keys.as_str())).collect();
        assert_eq!(kept, [("from-a-newer-vixen", "⌘E"), ("mail", "⇧⌘M"), ("terminal", "")]);
        assert_eq!(saved.sound, "Hero");
    }

    #[test]
    fn a_terminal_position_vixen_doesnt_know_goes_back_to_the_side() {
        let mut preferences = Preferences { terminal_position: "top".into(), terminal: "Ghostty".into(), ..Preferences::default() };
        assert!(preferences.repair(&[]));
        assert_eq!((preferences.terminal_position.as_str(), preferences.terminal.as_str()), ("side", "Ghostty"));
    }

    #[test]
    fn settings_from_before_sizes_could_be_picked_look_as_they_did() {
        let saved: Preferences = serde_json::from_str(r#"{"appearance": "dark", "terminal_position": "bottom", "sound": "Hero"}"#).unwrap();
        assert_eq!((saved.interface_size, saved.code_size, saved.terminal_size, saved.code_font.as_str()), (13.0, 12.0, 12.5, ""));
        assert_eq!((saved.appearance.as_str(), saved.terminal_position.as_str()), ("dark", "bottom"));
        // A size without a fraction is written as a whole number by the UI.
        let whole: Preferences = serde_json::from_str(r#"{"interface_size": 14}"#).unwrap();
        assert!((whole.interface_size - 14.0).abs() < f64::EPSILON);
    }

    #[test]
    fn settings_from_before_changes_had_options_draw_them_as_they_did() {
        let saved: Preferences = serde_json::from_str(r#"{"appearance": "dark", "code_size": 14}"#).unwrap();
        assert_eq!((saved.diff_layout.as_str(), saved.diff_hide_whitespace, saved.diff_colors.as_str()), ("stacked", false, "red_green"));
        let mut newer: Preferences = serde_json::from_str(r#"{"diff_layout": "three_way", "diff_colors": "blue_orange"}"#).unwrap();
        assert!(newer.repair(&[]));
        assert_eq!((newer.diff_layout.as_str(), newer.diff_colors.as_str()), ("stacked", "blue_orange"));
    }

    #[test]
    fn settings_from_before_dictation_have_it_on_in_the_macs_language() {
        let saved: Preferences = serde_json::from_str(r#"{"appearance": "dark", "branch_prefix": "me/"}"#).unwrap();
        assert_eq!((saved.dictation, saved.dictation_language.as_str(), saved.branch_prefix.as_str()), (true, "", "me/"));
        let mut odd: Preferences = serde_json::from_str(r#"{"dictation": false, "dictation_language": "../nl"}"#).unwrap();
        assert!(odd.validate(&[]).is_err());
        assert!(odd.repair(&[]));
        assert_eq!((odd.dictation, odd.dictation_language.as_str()), (false, ""));
    }

    #[test]
    fn settings_from_before_tool_calls_could_be_hidden_show_them_all() {
        let saved: Preferences = serde_json::from_str(r#"{"appearance": "dark", "diff_layout": "side_by_side"}"#).unwrap();
        assert_eq!((saved.tool_calls.as_str(), saved.diff_layout.as_str()), ("all", "side_by_side"));
        let mut newer: Preferences = serde_json::from_str(r#"{"tool_calls": "only_edits"}"#).unwrap();
        assert!(newer.repair(&[]));
        assert_eq!(newer.tool_calls, "all", "a choice this Vixen doesn't know hides nothing");
    }

    #[test]
    fn a_text_size_out_of_range_goes_to_the_nearest_one_offered() {
        let mut preferences = Preferences { interface_size: 90.0, terminal_size: 1.0, code_font: "x".repeat(101), ..Preferences::default() };
        assert!(preferences.validate(&[]).unwrap_err().contains("from 11 to 16 px"));
        assert!(preferences.repair(&[]));
        assert_eq!((preferences.interface_size, preferences.code_size, preferences.terminal_size), (16.0, 12.0, 9.0));
        assert_eq!(preferences.code_font, "");
        assert_eq!(preferences.validate(&[]), Ok(()));
        assert!(!preferences.repair(&[]));
    }

    #[test]
    fn a_sound_vixen_no_longer_has_goes_back_to_the_default() {
        let mut preferences = Preferences { sound: "choo-choo".into(), needs_you_sound: "air-horn".into(), model: "sonnet".into(), ..Preferences::default() };
        assert!(preferences.validate(&[]).unwrap_err().contains("Unknown sound"));
        assert!(preferences.repair(&[]));
        assert_eq!((preferences.sound.as_str(), preferences.needs_you_sound.as_str()), ("Glass", "ding-ding"));
        assert_eq!(preferences.model, "sonnet", "the model stays: only the sounds were wrong");
        assert!(!preferences.repair(&[]));
    }

    #[test]
    fn a_setting_this_vixen_doesnt_offer_goes_back_to_its_default_and_leaves_the_rest() {
        let openrouter = Provider::new("or".into(), providers::kind("openrouter").unwrap(), &[]);
        // As a newer Vixen might write it: an effort, editor and limit this one doesn't know.
        let saved = r#"{"provider": "or", "model": "openai/gpt-5", "effort": "ultra", "editor": "Emacs", "max_agents": "12",
            "permission_mode": "yolo", "terminal": "Ghostty", "instructions": "Use tabs."}"#;
        let mut preferences: Preferences = serde_json::from_str(saved).unwrap();
        assert!(preferences.validate(std::slice::from_ref(&openrouter)).is_err());

        assert!(preferences.repair(std::slice::from_ref(&openrouter)));

        assert_eq!(preferences.validate(std::slice::from_ref(&openrouter)), Ok(()), "so the next save of the settings works");
        let defaults = Preferences::default();
        assert_eq!(
            (preferences.effort, preferences.editor, preferences.max_agents, preferences.permission_mode),
            (defaults.effort, defaults.editor, defaults.max_agents, defaults.permission_mode)
        );
        assert_eq!((preferences.provider.as_str(), preferences.model.as_str()), ("or", "openai/gpt-5"), "the provider and model were fine, so they stay");
        assert_eq!((preferences.terminal.as_str(), preferences.instructions.as_str()), ("Ghostty", "Use tabs."));
    }

    #[test]
    fn instructions_too_long_to_save_are_cut_at_the_limit_on_a_whole_character() {
        let mut preferences = Preferences { instructions: format!("{}é", "x".repeat(9_999)), ..Preferences::default() };
        assert!(preferences.repair(&[]));
        assert_eq!(preferences.instructions, "x".repeat(9_999));
        assert_eq!(preferences.validate(&[]), Ok(()));
    }

    #[test]
    fn very_long_instructions_are_rejected() {
        let preferences = Preferences { instructions: "x".repeat(10_001), ..Preferences::default() };
        assert!(preferences.validate(&[]).is_err());
    }

    #[test]
    fn triggers_read_back_and_one_from_a_newer_vixen_is_kept_as_it_was() {
        let dir = std::env::temp_dir().join(format!("vixen-config-triggers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"smtp_port": 2600}"#).unwrap();
        assert!(Config::load(&path).triggers.is_empty(), "settings from before there were triggers");

        let known = r#"{"id":"a","name":"Bugs","project_id":"shop","prompt":"Fix it.","when":"github_issue","label":"bug","daily_limit":5,"on":true,"since":"2026-12-25T10:00:00+01:00","round":3,"armed":true,"seen":["12"]}"#;
        let newer = r#"{"id":"b","when":"full_moon"}"#;
        std::fs::write(&path, format!(r#"{{"triggers": [{known}, {newer}]}}"#)).unwrap();
        let config = Config::load(&path);
        assert_eq!(config.triggers.iter().map(|trigger| (trigger.picked.id.as_str(), trigger.round)).collect::<Vec<_>>(), [("a", 3)]);
        let picked = &config.triggers[0].picked;
        assert_eq!((picked.severity, picked.webhook_path.as_str()), (crate::triggers::Severity::High, ""), "from before there were alerts and webhooks");
        config.try_save().unwrap();
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!((&saved["triggers"][0]["seen"][0], &saved["triggers"][1]["when"]), (&"12".into(), &"full_moon".into()));
    }
}

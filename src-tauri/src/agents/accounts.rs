//! The user's Claude accounts. The one Claude Code is signed in to by itself is the default; each
//! extra one is a config folder of its own (`CLAUDE_CONFIG_DIR`), which Claude Code keeps a
//! separate sign-in for, in the Keychain. `account_switch.rs` moves a task to another account.
//!
//! What always holds:
//! - Vixen never reads, copies or shows a sign-in: only `claude auth` handles them.
//! - The default account runs with the login shell's environment as it is. Naming its folder in
//!   `CLAUDE_CONFIG_DIR` would make it another, signed-out account to Claude Code.
//! - An extra account runs on its own sign-in only: API keys and tokens from the login shell,
//!   which Claude Code would use instead, are left out.
//! - An account a task uses can't be removed, and removing one deletes no conversations.
//!
//! An extra account shares the default folder's instructions, settings (with their hooks), skills,
//! commands, subagents and plugins, through links. Its MCP servers, memory, conversations and what
//! claude.ai syncs are its own: Claude Code keeps those beside its account details, or per account.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::stream::Usage;
use super::{AgentManager, Launch, Saved, cli, limits, new_id, plan_usage, write_atomically};

/// Where the list of extra accounts is kept in the data folder.
const FILE: &str = "claude-accounts.json";
/// The folder in the data folder with each extra account's config folder.
const FOLDER: &str = "claude-accounts";
/// The variable that tells Claude Code which config folder to use.
const CONFIG_VARIABLE: &str = "CLAUDE_CONFIG_DIR";
/// The variable that tells Claude Code where installed plugins are. What claude.ai syncs stays in
/// the config folder.
const PLUGINS_VARIABLE: &str = "CLAUDE_CODE_PLUGIN_CACHE_DIR";
/// What the default account is called.
const DEFAULT_NAME: &str = "Default";
/// How long an account's name may be, in characters.
const LONGEST_NAME: usize = 40;
/// How many of the tasks that use an account are named when it can't be removed.
const TASKS_NAMED: usize = 3;

/// Variables that have Claude Code use something else than the config folder's own sign-in.
pub const OTHER_SIGN_INS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

/// What an extra account shares with the default folder, besides skills and plugins.
const SHARED: &[&str] = &["CLAUDE.md", "settings.json", "rules", "commands", "agents", "output-styles", "workflows"];
/// The skills folder's part that Claude Code syncs from claude.ai, which is each account's own.
const SYNCED: &str = "synced";

/// An extra account, as saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Account {
    id: String,
    name: String,
    /// Its plan's usage, as last reported.
    #[serde(default)]
    usage: Option<Usage>,
    /// Its plan's limit is used up until then, in Unix seconds.
    #[serde(default)]
    limited_until: Option<i64>,
    /// Being signed out to be removed: no task may move to it any more.
    #[serde(skip)]
    removing: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Known {
    #[serde(default)]
    accounts: Vec<Account>,
    /// The default account's limit, as an extra one's.
    #[serde(default)]
    limited_until: Option<i64>,
}

impl Known {
    fn find(&self, id: &str) -> Result<&Account, String> {
        self.accounts.iter().find(|account| account.id == id).ok_or_else(|| GONE.to_string())
    }

    fn find_mut(&mut self, id: &str) -> Result<&mut Account, String> {
        self.accounts.iter_mut().find(|account| account.id == id).ok_or_else(|| GONE.to_string())
    }

    /// A name for an account other than `id`: tidied, and refused when another has it.
    fn free_name(&self, name: &str, id: Option<&str>) -> Result<String, String> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err("Give the account a name.".into());
        }
        if name.chars().count() > LONGEST_NAME {
            return Err(format!("Choose a name of at most {LONGEST_NAME} characters."));
        }
        let same = |other: &str| other.to_lowercase() == name.to_lowercase();
        if same(DEFAULT_NAME) || self.accounts.iter().any(|account| Some(account.id.as_str()) != id && same(&account.name)) {
            return Err(format!("There's already an account called “{name}”. Choose another name."));
        }
        Ok(name)
    }
}

const GONE: &str = "That Claude account is no longer in Vixen. Pick another one.";

/// The extra accounts, and what's known of every account's limit.
pub(super) struct Accounts {
    /// Taken after `agents` or on its own; nothing else is locked while it's held.
    known: Mutex<Known>,
    /// Held while the file is written, so the last write holds the latest. Taken before `known`.
    saving: Mutex<()>,
    /// Held while the list is announced, so the last announcement is the latest. Taken before
    /// the usage and `known`.
    announcing: Mutex<()>,
    file: PathBuf,
    folder: PathBuf,
}

impl Accounts {
    pub(super) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join(FILE);
        Self {
            known: Mutex::new(crate::config::read_or_set_aside(&file).unwrap_or_default()),
            saving: Mutex::default(),
            announcing: Mutex::default(),
            file,
            folder: data_dir.join(FOLDER),
        }
    }

    /// The config folder of extra account `id`.
    fn folder_of(&self, id: &str) -> PathBuf {
        self.folder.join(id)
    }

    /// Change the accounts and save them. An error leaves them as they were.
    fn change<T>(&self, change: impl FnOnce(&mut Known) -> Result<T, String>) -> Result<T, String> {
        let _saving = self.saving.lock().unwrap();
        let mut next = self.known.lock().unwrap().clone();
        let result = change(&mut next)?;
        let json = serde_json::to_string(&next).map_err(|e| format!("Vixen couldn't save the accounts: {e}"))?;
        write_atomically(&self.file, &json)?;
        let mut known = self.known.lock().unwrap();
        // Not saved, and changed without `saving`.
        for account in &mut next.accounts {
            account.removing = known.accounts.iter().any(|old| old.id == account.id && old.removing);
        }
        *known = next;
        Ok(result)
    }

    /// The name of `account`; None is the default one.
    pub(super) fn name(&self, account: Option<&str>) -> Result<String, String> {
        match account {
            None => Ok(DEFAULT_NAME.into()),
            Some(id) => self.known.lock().unwrap().find(id).map(|account| account.name.clone()),
        }
    }

    /// Whether a task may move to `account`. Asked while holding `agents`, so an account that's
    /// being removed can't get a task meanwhile.
    pub(super) fn check_open(&self, account: Option<&str>) -> Result<(), String> {
        let Some(id) = account else { return Ok(()) };
        if self.known.lock().unwrap().find(id)?.removing { Err(GONE.into()) } else { Ok(()) }
    }

    /// Until when the plan of `account` is known to be used up, if it is at `now`.
    pub(super) fn limited_until(&self, account: Option<&str>, now: i64) -> Option<i64> {
        let known = self.known.lock().unwrap();
        let until = match account {
            None => known.limited_until,
            Some(id) => known.find(id).ok()?.limited_until,
        };
        until.filter(|until| *until > now)
    }

    /// Note until when the plan of `account` is used up; None when it isn't. Whether that's news.
    pub(super) fn set_limited(&self, account: Option<&str>, until: Option<i64>) -> bool {
        let current = |known: &Known| match account {
            None => known.limited_until,
            Some(id) => known.find(id).ok().and_then(|account| account.limited_until),
        };
        if current(&self.known.lock().unwrap()) == until {
            return false;
        }
        let saved = self.change(|known| {
            match account {
                None => known.limited_until = until,
                Some(id) => known.find_mut(id)?.limited_until = until,
            }
            Ok(())
        });
        saved.is_ok()
    }

    pub(super) fn usage(&self, id: &str) -> Option<Usage> {
        self.known.lock().unwrap().find(id).ok()?.usage.clone()
    }

    /// Take a usage report of account `id`. Whether that's news.
    fn take_usage(&self, id: &str, report: Usage) -> bool {
        let now = limits::now();
        let before = self.usage(id);
        // Asked again for each turn's many repeats: only news is worth saving.
        if before.is_some() && before.as_ref() == Some(&plan_usage::after(before.as_ref(), report.clone(), now)) {
            return false;
        }
        self.change(|known| {
            let account = known.find_mut(id)?;
            account.usage = Some(plan_usage::after(account.usage.as_ref(), report, now));
            Ok(())
        })
        .is_ok()
    }

    /// Forget the usage of account `id`, if it's still `seen`. Whether it was.
    pub(super) fn forget_usage(&self, id: &str, seen: &Usage) -> bool {
        self.change(|known| {
            let account = known.find_mut(id)?;
            if account.usage.as_ref() != Some(seen) {
                return Err("Its usage was reported again.".into());
            }
            account.usage = None;
            Ok(())
        })
        .is_ok()
    }

    /// How Claude Code starts on extra account `id`, with what it shares linked into its folder.
    fn launch(&self, id: &str, launch: &Launch) -> Result<Launch, String> {
        self.known.lock().unwrap().find(id).map_err(|_| "The Claude account this task uses is no longer in Vixen, so it can't go on.".to_string())?;
        let folder = self.folder_of(id);
        make_private(&folder)?;
        let default = config_folder(&launch.env);
        if let Some(default) = &default {
            share_setup(default, &folder).map_err(|e| format!("Couldn't share your Claude Code settings with the account in {}: {e}", folder.display()))?;
        }
        Ok(Launch { claude: launch.claude.clone(), env: env_on(&launch.env, &folder, default.as_deref()) })
    }
}

/// Claude Code's config folder in `env`: the one it names, else `~/.claude`.
pub(super) fn config_folder(env: &[(String, String)]) -> Option<PathBuf> {
    let get = |key: &str| env.iter().find(|(name, _)| name == key).map(|(_, value)| value.clone()).filter(|value| !value.is_empty());
    get(CONFIG_VARIABLE).map(PathBuf::from).or_else(|| get("HOME").or_else(|| std::env::var("HOME").ok()).map(|home| PathBuf::from(home).join(".claude")))
}

/// `env` for the account in `folder`: its own sign-in, and the plugins of the default folder.
fn env_on(env: &[(String, String)], folder: &Path, default: Option<&Path>) -> Vec<(String, String)> {
    let mut own: Vec<(String, String)> = env.iter().filter(|(key, _)| key != CONFIG_VARIABLE && !OTHER_SIGN_INS.contains(&key.as_str())).cloned().collect();
    own.push((CONFIG_VARIABLE.into(), folder.display().to_string()));
    if let Some(default) = default
        && !own.iter().any(|(key, _)| key == PLUGINS_VARIABLE)
    {
        own.push((PLUGINS_VARIABLE.into(), default.join("plugins").display().to_string()));
    }
    own
}

/// Make an account's folder, which only the user may look in, as conversations are kept there.
fn make_private(folder: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder).map_err(|e| format!("Couldn't make {}: {e}", folder.display()))
}

/// Link what the account in `folder` shares into it. Whatever is there already stays.
fn share_setup(default: &Path, folder: &Path) -> std::io::Result<()> {
    for name in SHARED {
        link(&default.join(name), &folder.join(name))?;
    }
    // Skills one by one: beside them, Claude Code keeps those it syncs from each account's claude.ai.
    let (from, to) = (default.join("skills"), folder.join("skills"));
    std::fs::create_dir_all(&to)?;
    for entry in std::fs::read_dir(&to)?.flatten() {
        // A skill that's gone from the default folder leaves a link to nothing.
        let ours = std::fs::read_link(entry.path()).is_ok_and(|target| target.starts_with(&from));
        if ours && !entry.path().exists() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    for entry in std::fs::read_dir(&from).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if !text.starts_with('.') && !text.eq_ignore_ascii_case(SYNCED) {
            link(&entry.path(), &to.join(&name))?;
        }
    }
    Ok(())
}

/// Link `at` to `target`, unless there's nothing to link to or something is there already.
fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    if !target.exists() || at.symlink_metadata().is_ok() {
        return Ok(());
    }
    match std::os::unix::fs::symlink(target, at) {
        // Another task on the account started at the same moment.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        linked => linked,
    }
}

/// An account, as the screen lists it.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ClaudeAccount {
    /// Empty for the default one.
    pub id: String,
    pub name: String,
    /// Its plan's usage, as last reported.
    pub usage: Option<Usage>,
    /// Its plan is known to be used up until then, in Unix seconds.
    pub limited_until: Option<i64>,
}

/// What `claude auth status` says about an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ClaudeSignIn {
    /// The account's id; empty for the default one.
    pub id: String,
    pub signed_in: bool,
    /// Such as "Claude Max plan"; empty when it isn't signed in.
    pub plan: String,
    /// Who is signed in; empty when Claude Code doesn't say.
    pub email: String,
    /// The account listed before it that has the very same sign-in, and so the same limit.
    pub same_as: Option<String>,
    /// Which organization the sign-in is for, to tell two of one address apart.
    #[serde(skip)]
    #[ts(skip)]
    organization: String,
}

/// What `status`, the answer of `claude auth status --json`, says about an account. An extra one,
/// in `folder`, only counts as signed in on a Claude plan of its own: a key in the shared settings
/// would be used instead, whichever account is picked.
fn read_sign_in(id: &str, status: &str, folder: Option<&Path>) -> ClaudeSignIn {
    let (mut signed_in, plan) = crate::setup::sign_in(status);
    let status: Value = serde_json::from_str(status).unwrap_or_default();
    let text = |key: &str| status[key].as_str().unwrap_or_default().to_string();
    if let Some(folder) = folder {
        let elsewhere = status["configDirectory"].as_str().is_some_and(|used| Path::new(used) != folder);
        signed_in = signed_in && status["authMethod"] == "claude.ai" && !elsewhere;
    }
    if !signed_in {
        return ClaudeSignIn { id: id.into(), ..ClaudeSignIn::default() };
    }
    ClaudeSignIn { id: id.into(), signed_in, plan, email: text("email"), same_as: None, organization: text("orgId") }
}

/// Note which accounts have the same sign-in as one before them: the same person in the same
/// organization, which happens when the browser was still signed in to the other one.
fn mark_same(sign_ins: &mut [ClaudeSignIn], names: &[String]) {
    for at in 1..sign_ins.len() {
        let (before, rest) = sign_ins.split_at_mut(at);
        let this = &mut rest[0];
        let same = |other: &ClaudeSignIn| other.signed_in && other.email == this.email && other.organization == this.organization;
        if this.signed_in && !this.email.is_empty() {
            this.same_as = before.iter().position(same).and_then(|first| names.get(first).cloned());
        }
    }
}

/// The account the screen means: an empty id is the default one.
pub fn picked(id: &str) -> Option<&str> {
    (!id.is_empty()).then_some(id)
}

impl AgentManager {
    /// Every Claude account, the default one first.
    pub fn claude_accounts(&self) -> Vec<ClaudeAccount> {
        let default = self.usage();
        let now = limits::now();
        let known = self.accounts.known.lock().unwrap();
        let open = |until: Option<i64>| until.filter(|until| *until > now);
        let first = ClaudeAccount { id: String::new(), name: DEFAULT_NAME.into(), usage: default, limited_until: open(known.limited_until) };
        let extra = known.accounts.iter().map(|account| ClaudeAccount {
            id: account.id.clone(),
            name: account.name.clone(),
            usage: account.usage.clone(),
            limited_until: open(account.limited_until),
        });
        std::iter::once(first).chain(extra).collect()
    }

    pub(super) fn emit_accounts(&self) {
        let _announcing = self.accounts.announcing.lock().unwrap();
        self.host.emit("claude-accounts-changed", json!(self.claude_accounts()));
    }

    /// Whether each account is signed in, and to what, asked of Claude Code itself.
    pub async fn claude_sign_ins(&self) -> Result<Vec<ClaudeSignIn>, String> {
        let accounts = self.claude_accounts();
        let mut asked = Vec::new();
        for account in &accounts {
            let (this, id) = (self.this.upgrade().ok_or("Vixen is closing.")?, account.id.clone());
            asked.push(tauri::async_runtime::spawn(async move { this.sign_in_of(picked(&id)).await }));
        }
        let mut sign_ins = Vec::new();
        for (account, asked) in accounts.iter().zip(asked) {
            // One that can't be asked shows as not signed in; the others still show.
            let sign_in = asked.await.ok().and_then(Result::ok).unwrap_or_else(|| ClaudeSignIn { id: account.id.clone(), ..ClaudeSignIn::default() });
            sign_ins.push(sign_in);
        }
        let names: Vec<String> = accounts.into_iter().map(|account| account.name).collect();
        mark_same(&mut sign_ins, &names);
        Ok(sign_ins)
    }

    /// How `account` is signed in.
    pub(super) async fn sign_in_of(&self, account: Option<&str>) -> Result<ClaudeSignIn, String> {
        let launch = self.launch_ready_on(account).await?;
        let _lease = self.coding_tools.wait_to_use(cli::CLAUDE.program).await;
        let known = self.usage_of(account);
        let status = crate::setup::auth_status(&launch).await.ok_or("Claude Code didn't say whether the account is signed in. Try again in a moment.")?;
        let sign_in = read_sign_in(account.unwrap_or_default(), &status, account.map(|id| self.accounts.folder_of(id)).as_deref());
        if !sign_in.signed_in {
            self.forget_usage(account, known.as_ref());
        }
        Ok(sign_in)
    }

    /// How Claude Code starts on `account`, waiting for the login shell to be read.
    pub(super) fn launch_on(&self, account: Option<&str>) -> Result<Launch, String> {
        let launch = self.launch.wait();
        account.map_or_else(|| Ok(launch.clone()), |id| self.accounts.launch(id, launch))
    }

    async fn launch_ready_on(&self, account: Option<&str>) -> Result<Launch, String> {
        let launch = self.launch_ready().await?;
        account.map_or_else(|| Ok(launch.clone()), |id| self.accounts.launch(id, &launch))
    }

    /// How Claude Code starts for agent `id`, on the account it uses.
    pub(super) async fn launch_for(&self, id: &str) -> Result<Launch, String> {
        let account = self.with_agent(id, |saved| saved.agent.claude_account.clone())?;
        self.launch_ready_on(account.as_deref()).await
    }

    /// Take a usage report of `account`.
    pub(super) fn take_account_usage(&self, account: Option<&str>, report: Usage) {
        match account {
            None => self.take_usage(report),
            Some(id) if self.accounts.take_usage(id, report) => self.emit_accounts(),
            Some(_) => {}
        }
    }

    /// Note until when the plan of `account` is used up; None when it isn't any more.
    pub(super) fn set_account_limited(&self, account: Option<&str>, until: Option<i64>) {
        if self.accounts.set_limited(account, until) {
            self.emit_accounts();
        }
    }

    /// Add an account called `name`, and give its id. It still has to be signed in.
    pub fn add_claude_account(&self, name: &str) -> Result<String, String> {
        let id = new_id();
        make_private(&self.accounts.folder_of(&id))?;
        self.accounts
            .change(|known| {
                let name = known.free_name(name, None)?;
                known.accounts.push(Account { id: id.clone(), name, usage: None, limited_until: None, removing: false });
                Ok(())
            })
            // Nothing is in it yet.
            .inspect_err(|_| drop(std::fs::remove_dir(self.accounts.folder_of(&id))))?;
        self.emit_accounts();
        Ok(id)
    }

    pub fn rename_claude_account(&self, id: &str, name: &str) -> Result<(), String> {
        self.accounts.change(|known| {
            let name = known.free_name(name, Some(id))?;
            known.find_mut(id)?.name = name;
            Ok(())
        })?;
        self.emit_accounts();
        Ok(())
    }

    /// A file for Terminal that has Claude Code sign account `id` in.
    pub async fn claude_account_sign_in_script(&self, id: &str) -> Result<PathBuf, String> {
        let launch = self.launch_ready_on(Some(id)).await?;
        if !super::shell_env::is_executable(&launch.claude) {
            return Err("Claude Code isn't installed. Sign in to the default account first, which installs it.".into());
        }
        crate::setup::write_account_sign_in_script(&self.data_dir, &launch.claude, &self.accounts.folder_of(id), OTHER_SIGN_INS)
    }

    /// Sign account `id` out and take it off the list, unless a task uses it. Gives the folder
    /// its conversations stay in.
    pub async fn remove_claude_account(&self, id: &str) -> Result<PathBuf, String> {
        {
            // Under `agents`, as a move takes the account there: either that task is seen here, or
            // the move finds the account being removed.
            let agents = self.agents.lock().unwrap();
            let users: Vec<&Saved> = agents.values().filter(|saved| super::account_switch::uses(&saved.agent, id)).collect();
            let mut known = self.accounts.known.lock().unwrap();
            let account = known.find_mut(id)?;
            if !users.is_empty() {
                return Err(in_use(&account.name, &users));
            }
            if std::mem::replace(&mut account.removing, true) {
                return Err("Vixen is removing this account already.".into());
            }
        }
        let removed = match self.sign_out(id).await {
            Ok(()) => self.accounts.change(|known| {
                known.accounts.retain(|account| account.id != id);
                Ok(())
            }),
            Err(error) => Err(error),
        };
        if let Err(error) = removed {
            if let Ok(account) = self.accounts.known.lock().unwrap().find_mut(id) {
                account.removing = false;
            }
            return Err(error);
        }
        self.emit_accounts();
        Ok(self.accounts.folder_of(id))
    }

    /// Have Claude Code sign account `id` out. Only a plan's sign-in, which is kept per folder:
    /// others may be shared with the default account.
    async fn sign_out(&self, id: &str) -> Result<(), String> {
        if !self.sign_in_of(Some(id)).await?.signed_in {
            return Ok(());
        }
        let launch = self.launch_ready_on(Some(id)).await?;
        let _lease = self.coding_tools.wait_to_use(cli::CLAUDE.program).await;
        if crate::setup::sign_out(&launch).await { Ok(()) } else { Err("Claude Code couldn't sign the account out, so it's still here. Try again in a moment.".into()) }
    }
}

/// Why the account called `name` can't be removed: `users` run on it.
fn in_use(name: &str, users: &[&Saved]) -> String {
    let mut titles: Vec<String> =
        users.iter().take(TASKS_NAMED).map(|saved| format!("“{}”{}", saved.agent.title, if saved.agent.archived.is_some() { " (archived)" } else { "" })).collect();
    if users.len() > TASKS_NAMED {
        titles.push(format!("{} more", users.len() - TASKS_NAMED));
    }
    let what = if users.len() == 1 { "This task uses" } else { "These tasks use" };
    format!("{what} “{name}”: {}. Finish or discard them first.", titles.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::git::tests::TestRepo;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(key, value)| ((*key).to_string(), (*value).to_string())).collect()
    }

    #[test]
    fn accounts_saved_with_only_a_name_still_load() {
        let known: Known = serde_json::from_str(r#"{"accounts": [{"id": "a1", "name": "Work"}]}"#).unwrap();
        assert_eq!(known.accounts, [Account { id: "a1".into(), name: "Work".into(), usage: None, limited_until: None, removing: false }]);
        assert!(serde_json::from_str::<Known>("{}").unwrap().accounts.is_empty());
    }

    #[test]
    fn an_account_runs_on_its_own_sign_in_and_nothing_from_the_login_shell() {
        let shell = env(&[("HOME", "/Users/ann"), ("PATH", "/bin"), ("ANTHROPIC_API_KEY", "k"), ("CLAUDE_CODE_OAUTH_TOKEN", "t"), ("CLAUDE_CONFIG_DIR", "/shell")]);
        let own = env_on(&shell, Path::new("/data/work"), config_folder(&shell).as_deref());
        assert_eq!(own, env(&[("HOME", "/Users/ann"), ("PATH", "/bin"), ("CLAUDE_CONFIG_DIR", "/data/work"), ("CLAUDE_CODE_PLUGIN_CACHE_DIR", "/shell/plugins")]));
        assert_eq!(config_folder(&env(&[("HOME", "/Users/ann")])), Some(PathBuf::from("/Users/ann/.claude")));
    }

    #[test]
    fn an_account_shares_settings_and_skills_but_not_what_claude_ai_syncs_or_account_details() {
        let test = TestRepo::new("accounts-share");
        let (default, folder) = (test.root.join("default"), test.root.join("work"));
        for skill in ["fix", "old", "synced", ".trash"] {
            std::fs::create_dir_all(default.join("skills").join(skill)).unwrap();
        }
        std::fs::write(default.join("settings.json"), "{}").unwrap();
        std::fs::write(default.join(".claude.json"), "account details").unwrap();
        std::fs::write(default.join(".credentials.json"), "secret").unwrap();
        make_private(&folder).unwrap();
        std::fs::write(folder.join("CLAUDE.md"), "Its own").unwrap();
        std::fs::write(default.join("CLAUDE.md"), "Shared").unwrap();
        share_setup(&default, &folder).unwrap();

        assert_eq!(std::fs::read_link(folder.join("settings.json")).unwrap(), default.join("settings.json"));
        assert_eq!(std::fs::read_to_string(folder.join("CLAUDE.md")).unwrap(), "Its own", "what's there stays");
        assert!(!folder.join(".claude.json").exists() && !folder.join(".credentials.json").exists());
        assert!(!folder.join("rules").exists(), "nothing to share");

        std::fs::remove_dir(default.join("skills/old")).unwrap();
        std::fs::create_dir(default.join("skills/new")).unwrap();
        share_setup(&default, &folder).unwrap();
        let mut skills: Vec<_> = std::fs::read_dir(folder.join("skills")).unwrap().flatten().map(|entry| entry.file_name().into_string().unwrap()).collect();
        skills.sort();
        assert_eq!(skills, ["fix", "new"]);
    }

    #[test]
    fn an_extra_account_only_counts_as_signed_in_on_a_plan_in_its_own_folder() {
        let status = |method: &str, folder: &str| {
            format!(r#"{{"loggedIn": true, "authMethod": "{method}", "subscriptionType": "max", "email": "ann@example.com", "orgId": "o1", "configDirectory": "{folder}"}}"#)
        };
        let read = |status: &str| read_sign_in("a1", status, Some(Path::new("/work")));
        let signed_in = read(&status("claude.ai", "/work"));
        assert_eq!((signed_in.signed_in, signed_in.plan.as_str(), signed_in.email.as_str()), (true, "Claude Max plan", "ann@example.com"));
        assert!(!read(&status("api_key_helper", "/work")).signed_in, "a key in the shared settings");
        assert!(!read(&status("claude.ai", "/other")).signed_in, "the shared settings name another folder");
        assert!(!read(r#"{"loggedIn": false}"#).signed_in);
        assert!(read_sign_in("", &status("console_api_key", "/x"), None).signed_in, "the default account may use a key");
    }

    #[test]
    fn accounts_with_the_same_sign_in_are_told_apart_from_one_address_in_two_organizations() {
        let on = |email: &str, organization: &str| ClaudeSignIn { signed_in: true, email: email.into(), organization: organization.into(), ..ClaudeSignIn::default() };
        let mut sign_ins = [on("ann@example.com", "team"), on("ann@example.com", "own"), on("ann@example.com", "team"), ClaudeSignIn::default()];
        mark_same(&mut sign_ins, &["Default", "Own", "Again", "Out"].map(String::from));
        assert_eq!(sign_ins.map(|sign_in| sign_in.same_as), [None, None, Some("Default".into()), None]);
    }

    #[test]
    fn names_are_tidied_and_each_used_once() {
        let known: Known = serde_json::from_str(r#"{"accounts": [{"id": "a1", "name": "Work"}]}"#).unwrap();
        assert_eq!(known.free_name("  My   own ", None).unwrap(), "My own");
        assert!(known.free_name("work", None).is_err() && known.free_name("default", None).is_err() && known.free_name(" ", None).is_err());
        assert_eq!(known.free_name("work", Some("a1")).unwrap(), "work", "its own name, written differently");
        assert!(known.free_name(&"x".repeat(41), None).is_err());
    }
}

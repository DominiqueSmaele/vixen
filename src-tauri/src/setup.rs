//! What the setup page finds on this Mac: Claude Code and its sign-in, API keys in the login
//! shell, the git projects Claude Code has worked in, and the tools Vixen uses. Nothing here
//! changes anything; the page's buttons go through the usual commands.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command;

use crate::agents::{Launch, git, shell_env};
use crate::clock::Stamp;

/// How long a quick question to a tool (`--version`, `auth status`) may take.
const ASK_TIMEOUT: Duration = Duration::from_secs(10);
/// Session files read per project folder, newest first, looking for the folder they ran in.
const SESSIONS_READ: usize = 3;
/// Lines of a session file read looking for the folder it ran in.
const LINES_READ: usize = 50;
/// Folders `folders_in` lists.
const FOLDERS_LISTED: usize = 300;

/// The environment variables API keys are usually kept in, and the provider kind each is for.
pub const KEY_VARIABLES: &[(&str, &str)] = &[
    ("ANTHROPIC_API_KEY", "anthropic"),
    ("OPENAI_API_KEY", "openai"),
    ("GEMINI_API_KEY", "google"),
    ("GOOGLE_API_KEY", "google"),
    ("MISTRAL_API_KEY", "mistral"),
    ("XAI_API_KEY", "xai"),
    ("DEEPSEEK_API_KEY", "deepseek"),
    ("MOONSHOT_API_KEY", "moonshot"),
    ("GROQ_API_KEY", "groq"),
    ("OPENROUTER_API_KEY", "openrouter"),
];

/// Claude Code on this Mac.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ClaudeCodeStatus {
    pub installed: bool,
    /// Where it is, when it's installed.
    pub path: String,
    /// As `claude --version` gives it, such as `2.1.351`.
    pub version: String,
    pub signed_in: bool,
    /// What it runs on, for the page: "Claude Team plan", "Anthropic API key"; empty when unknown.
    pub plan: String,
}

/// An API key in the login shell's environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct FoundKey {
    /// The provider kind it's for, such as `openai`.
    pub kind: String,
    /// The variable it's in, such as `OPENAI_API_KEY`.
    pub variable: String,
}

/// A program Vixen uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Tool {
    /// `git`, `brew` or `gh`.
    pub id: String,
    pub found: bool,
    /// Its version, or what's missing, such as "Not signed in".
    pub detail: String,
}

/// A git project Claude Code has worked in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct FoundProject {
    pub path: String,
    pub name: String,
    /// Where it's pushed, shortened: `github.com/owner/repo`. Empty when it has no `origin`.
    pub remote: String,
    pub last_used: Stamp,
}

/// A folder in a folder, for typing a project's path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Folder {
    pub name: String,
    pub path: String,
    /// It's a git repository: it can be added as a project.
    pub repository: bool,
}

/// Claude Code's version and sign-in, asked of `claude` itself.
pub async fn claude_code(launch: &Launch) -> ClaudeCodeStatus {
    if !shell_env::is_executable(&launch.claude) {
        return ClaudeCodeStatus::default();
    }
    let version = ask(&launch.claude, &["--version"], &launch.env).await.unwrap_or_default();
    let auth = ask(&launch.claude, &["auth", "status", "--json"], &launch.env).await.unwrap_or_default();
    let (signed_in, plan) = sign_in(&auth);
    ClaudeCodeStatus { installed: true, path: launch.claude.display().to_string(), version: version.split_whitespace().next().unwrap_or_default().to_string(), signed_in, plan }
}

/// What `claude auth status --json` prints, signed in or not; None when it couldn't be asked.
pub async fn auth_status(launch: &Launch) -> Option<String> {
    let output = output_of(&launch.claude, &["auth", "status", "--json"], &launch.env).await?;
    let status = String::from_utf8_lossy(&output.stdout).trim().to_string();
    // Signed out, it says so and fails.
    serde_json::from_str::<Value>(&status).is_ok_and(|status| status["loggedIn"].is_boolean()).then_some(status)
}

/// Have Claude Code sign out of the account `launch` runs on. Whether it did.
pub async fn sign_out(launch: &Launch) -> bool {
    ask(&launch.claude, &["auth", "logout"], &launch.env).await.is_some()
}

/// Whether `claude auth status --json` says it's signed in, and to what.
pub fn sign_in(json: &str) -> (bool, String) {
    let Ok(status) = serde_json::from_str::<Value>(json) else { return (false, String::new()) };
    let signed_in = status["loggedIn"] == true;
    let subscription = status["subscriptionType"].as_str().unwrap_or_default();
    let method = status["authMethod"].as_str().unwrap_or_default();
    let provider = status["apiProvider"].as_str().unwrap_or_default();
    let plan = match (provider, subscription) {
        ("bedrock", _) => "Amazon Bedrock".to_string(),
        ("vertex", _) => "Google Vertex AI".to_string(),
        ("foundry", _) => "Microsoft Foundry".to_string(),
        (_, "") if method.contains("api") || method.contains("console") => "Anthropic API key".to_string(),
        (_, "") => String::new(),
        (_, plan) => format!("Claude {} plan", capitalized(plan)),
    };
    (signed_in, if signed_in { plan } else { String::new() })
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The API keys in `env` Vixen can set a provider up with, one per kind.
pub fn keys_in(env: &[(String, String)]) -> Vec<FoundKey> {
    let mut found: Vec<FoundKey> = Vec::new();
    for (variable, kind) in KEY_VARIABLES {
        let usable = env.iter().any(|(key, value)| key == variable && crate::providers::validate_key(value.trim()).is_ok());
        if usable && !found.iter().any(|key| key.kind == *kind) {
            found.push(FoundKey { kind: (*kind).to_string(), variable: (*variable).to_string() });
        }
    }
    found
}

/// The key in `env` for the provider `kind`, from the first of its variables that holds one.
pub fn key_for(env: &[(String, String)], kind: &str) -> Option<String> {
    KEY_VARIABLES
        .iter()
        .filter(|(_, for_kind)| *for_kind == kind)
        .find_map(|(variable, _)| env.iter().find(|(key, value)| key == variable && crate::providers::validate_key(value.trim()).is_ok()))
        .map(|(_, value)| value.trim().to_string())
}

/// git, Homebrew and the GitHub CLI: found, and their version.
pub async fn tools(env: &[(String, String)]) -> Vec<Tool> {
    let brew_places = [PathBuf::from("/opt/homebrew/bin/brew"), PathBuf::from("/usr/local/bin/brew")];
    let mut tools = Vec::new();
    for (id, fallbacks) in [("git", vec![PathBuf::from("/usr/bin/git")]), ("brew", brew_places.to_vec()), ("gh", vec![PathBuf::from("/opt/homebrew/bin/gh")])] {
        let Some(path) = shell_env::find_executable(id, env, &fallbacks) else {
            tools.push(Tool { id: id.into(), found: false, detail: String::new() });
            continue;
        };
        let version = ask(&path, &["--version"], env).await.unwrap_or_default();
        let mut detail = version_in(&version);
        if id == "gh" && ask(&path, &["auth", "status"], env).await.is_none() {
            detail = format!("{detail}, not signed in").trim_start_matches(", ").to_string();
        }
        tools.push(Tool { id: id.into(), found: true, detail });
    }
    tools
}

/// The version number in what a tool's `--version` printed: the first word of its first line
/// that starts with a digit, as in `git version 2.39.5` or `Homebrew 7.0.2`.
pub fn version_in(printed: &str) -> String {
    let first = printed.lines().next().unwrap_or_default();
    first.split_whitespace().find(|word| word.starts_with(|c: char| c.is_ascii_digit())).unwrap_or_default().trim_end_matches(',').to_string()
}

/// What `program args` prints, if it ends well within `ASK_TIMEOUT`.
async fn ask(program: &Path, args: &[&str], env: &[(String, String)]) -> Option<String> {
    let output = output_of(program, args, env).await?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// What `program` printed and how it ended; None when it didn't start or took too long.
async fn output_of(program: &Path, args: &[&str], env: &[(String, String)]) -> Option<std::process::Output> {
    let child = Command::new(program)
        .args(args)
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(ASK_TIMEOUT, child).await.ok()?.ok()
}

/// Where Claude Code keeps its sessions, one folder per folder it worked in.
pub fn claude_projects_dir(env: &[(String, String)], home: &Path) -> PathBuf {
    let config = env.iter().find(|(key, value)| key == "CLAUDE_CONFIG_DIR" && !value.is_empty()).map_or_else(|| home.join(".claude"), |(_, value)| PathBuf::from(value));
    config.join("projects")
}

/// The git projects Claude Code has worked in, most recently used first, leaving out those in
/// `known` (already added). Worktrees count as the project they belong to; folders that are
/// gone or not in a repository are left out.
pub fn find_projects(projects_dir: &Path, known: &[PathBuf]) -> Vec<FoundProject> {
    let mut latest: HashMap<PathBuf, Stamp> = HashMap::new();
    for (folder, used) in session_folders(projects_dir) {
        let entry = latest.entry(folder).or_insert(used);
        *entry = (*entry).max(used);
    }
    let mut repositories: HashMap<PathBuf, Stamp> = HashMap::new();
    for (folder, used) in latest {
        let Some(root) = repository_of(&folder) else { continue };
        let entry = repositories.entry(root).or_insert(used);
        *entry = (*entry).max(used);
    }
    let mut found: Vec<FoundProject> = repositories
        .into_iter()
        .filter(|(root, _)| !known.iter().any(|path| path == root))
        .map(|(root, last_used)| FoundProject {
            name: root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            remote: git::run(&root, &["remote", "get-url", "origin"]).map(|url| short_remote(url.trim())).unwrap_or_default(),
            path: root.display().to_string(),
            last_used,
        })
        .collect();
    found.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.name.cmp(&b.name)));
    found
}

/// Each folder Claude Code ran in, by its sessions in `projects_dir`, and when it last did.
fn session_folders(projects_dir: &Path) -> Vec<(PathBuf, Stamp)> {
    let mut folders = Vec::new();
    for project in std::fs::read_dir(projects_dir).into_iter().flatten().flatten() {
        let mut sessions: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(project.path())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "jsonl"))
            .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
            .collect();
        sessions.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
        let Some(newest) = sessions.first().map(|(modified, _)| *modified) else { continue };
        let Some(folder) = sessions.iter().take(SESSIONS_READ).find_map(|(_, path)| folder_of_session(path)) else { continue };
        let millis = newest.duration_since(std::time::UNIX_EPOCH).ok().and_then(|since| i64::try_from(since.as_millis()).ok()).unwrap_or_default();
        folders.push((folder, Stamp::from_millis(millis).unwrap_or_else(Stamp::now)));
    }
    folders
}

/// The folder a Claude Code session ran in: the `cwd` of its first lines that have one.
pub fn folder_of_session(path: &Path) -> Option<PathBuf> {
    use std::io::BufRead;
    let file = std::fs::File::open(path).ok()?;
    std::io::BufReader::new(file)
        .lines()
        .take(LINES_READ)
        .map_while(Result::ok)
        .find_map(|line| serde_json::from_str::<Value>(&line).ok()?["cwd"].as_str().filter(|cwd| cwd.starts_with('/')).map(PathBuf::from))
}

/// The main folder of the repository `folder` is in, the same for each of its worktrees.
pub fn repository_of(folder: &Path) -> Option<PathBuf> {
    if !folder.is_dir() {
        return None;
    }
    let common = git::run(folder, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    let common = PathBuf::from(common.trim());
    // A bare repository has no folder of files to work in.
    if common.file_name()? != ".git" {
        return None;
    }
    common.parent().map(Path::to_path_buf)
}

/// `git@github.com:owner/repo.git` and `https://github.com/owner/repo.git` are both
/// `github.com/owner/repo`.
pub fn short_remote(url: &str) -> String {
    let url = url.trim().trim_end_matches('/').trim_end_matches(".git");
    if let Some((_, rest)) = url.split_once("://") {
        return rest.rsplit_once('@').map_or(rest, |(_, rest)| rest).to_string();
    }
    // scp-like: `user@host:owner/repo`
    let without_user = url.rsplit_once('@').map_or(url, |(_, rest)| rest);
    without_user.split_once(':').map_or_else(|| without_user.to_string(), |(host, path)| format!("{host}/{}", path.trim_start_matches('/')))
}

/// The folders in `path` (`~` is `home`) whose names start with `prefix`, ignoring case; hidden
/// ones only when `prefix` starts with a dot.
pub fn folders_in(path: &Path, prefix: &str, home: &Path) -> Result<Vec<Folder>, String> {
    let path = expand_home(path, home);
    let entries = std::fs::read_dir(&path).map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    let prefix = prefix.to_lowercase();
    let mut folders: Vec<Folder> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && entry.path().is_dir())))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let shown = name.to_lowercase().starts_with(&prefix) && (prefix.starts_with('.') || !name.starts_with('.'));
            shown.then(|| Folder { repository: entry.path().join(".git").exists(), path: entry.path().display().to_string(), name })
        })
        .collect();
    folders.sort_by_key(|folder| folder.name.to_lowercase());
    folders.truncate(FOLDERS_LISTED);
    Ok(folders)
}

/// `~` and `~/…` start at `home`.
pub fn expand_home(path: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.to_path_buf(),
    }
}

/// A file Terminal opens and runs: `claude auth login` to sign in, or Claude Code's
/// installer when there's no `claude` yet. Returns its path.
pub fn write_sign_in_script(dir: &Path, claude: Option<&Path>) -> Result<PathBuf, String> {
    let body = match claude {
        Some(claude) => format!("{} auth login\n", quoted(&claude.display().to_string())),
        None => "curl -fsSL https://claude.ai/install.sh | bash && ~/.local/bin/claude auth login\n".to_string(),
    };
    write_terminal_script(dir, "Sign in to Claude Code.command", &body)
}

/// The same for an extra account, whose sign-in Claude Code keeps with its config folder
/// `config`. The variables `without` would have it use another sign-in.
pub fn write_account_sign_in_script(dir: &Path, claude: &Path, config: &Path, without: &[&str]) -> Result<PathBuf, String> {
    let [claude, folder] = [claude, config].map(|path| quoted(&path.display().to_string()));
    // Its own file, so signing in to two accounts at once can't mix them up.
    let name = format!("Sign in to Claude Code {}.command", config.file_name().unwrap_or_default().to_string_lossy());
    let body = format!("unset {}\nCLAUDE_CONFIG_DIR={folder} {claude} auth login --claudeai\n", without.join(" "));
    write_terminal_script(dir, &name, &body)
}

/// `text` as one word for the shell.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn write_terminal_script(dir: &Path, name: &str, body: &str) -> Result<PathBuf, String> {
    let script = format!("#!/bin/zsh -l\nclear\n{body}echo\necho 'You can close this window and go back to Vixen.'\n");
    std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    let path = dir.join(name);
    std::fs::write(&path, script).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("Couldn't make {} runnable: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::git::tests::TestRepo;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(key, value)| ((*key).to_string(), (*value).to_string())).collect()
    }

    #[test]
    fn claude_codes_sign_in_names_the_plan_it_runs_on() {
        let team = r#"{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty", "subscriptionType": "team", "email": "someone@example.com"}"#;
        assert_eq!(sign_in(team), (true, "Claude Team plan".into()));
        assert_eq!(sign_in(r#"{"loggedIn": true, "authMethod": "claude.ai", "subscriptionType": "max"}"#), (true, "Claude Max plan".into()));
        assert_eq!(sign_in(r#"{"loggedIn": true, "authMethod": "console_api_key", "apiProvider": "firstParty"}"#), (true, "Anthropic API key".into()));
        assert_eq!(sign_in(r#"{"loggedIn": true, "apiProvider": "bedrock"}"#), (true, "Amazon Bedrock".into()));
        assert_eq!(sign_in(r#"{"loggedIn": false, "subscriptionType": "pro"}"#), (false, String::new()));
        assert_eq!(sign_in("not json"), (false, String::new()));
    }

    #[test]
    fn api_keys_in_the_shell_are_found_once_per_provider_and_blank_ones_are_not() {
        let found = keys_in(&env(&[
            ("OPENAI_API_KEY", "sk-proj-abc123"),
            ("GOOGLE_API_KEY", "AIza-second"),
            ("GEMINI_API_KEY", "AIza-first"),
            ("ANTHROPIC_API_KEY", "  "),
            ("GROQ_API_KEY", "has a space"),
            ("PATH", "/usr/bin"),
        ]));
        let kinds: Vec<(&str, &str)> = found.iter().map(|key| (key.kind.as_str(), key.variable.as_str())).collect();
        assert_eq!(kinds, [("openai", "OPENAI_API_KEY"), ("google", "GEMINI_API_KEY")]);
        let shell = env(&[("GOOGLE_API_KEY", "AIza-second"), ("GEMINI_API_KEY", " AIza-first\n")]);
        assert_eq!(key_for(&shell, "google").as_deref(), Some("AIza-first"));
        assert_eq!(key_for(&shell, "openai"), None);
    }

    #[test]
    fn a_tools_version_is_read_from_what_it_prints() {
        assert_eq!(version_in("git version 2.39.5 (Apple Git-154)"), "2.39.5");
        assert_eq!(version_in("Homebrew 7.0.2\nHomebrew/homebrew-core (git revision 1)"), "7.0.2");
        assert_eq!(version_in("gh version 2.80.0 (2026-11-02)\nhttps://github.com/cli/cli/releases/tag/v2.80.0"), "2.80.0");
        assert_eq!(version_in(""), "");
    }

    #[test]
    fn remotes_are_shortened_to_host_owner_and_name() {
        assert_eq!(short_remote("git@github.com:vulpo/vixen.git"), "github.com/vulpo/vixen");
        assert_eq!(short_remote("https://github.com/vulpo/vixen.git"), "github.com/vulpo/vixen");
        assert_eq!(short_remote("https://user:token@gitlab.com/group/sub/repo/"), "gitlab.com/group/sub/repo");
        assert_eq!(short_remote("ssh://git@example.com:2222/repo.git"), "example.com:2222/repo");
    }

    #[test]
    fn claude_code_keeps_its_sessions_where_its_config_folder_says() {
        let home = Path::new("/Users/someone");
        assert_eq!(claude_projects_dir(&[], home), home.join(".claude/projects"));
        assert_eq!(claude_projects_dir(&env(&[("CLAUDE_CONFIG_DIR", "/elsewhere")]), home), PathBuf::from("/elsewhere/projects"));
    }

    /// A Claude Code session that ran in `folder`, as Claude Code writes it: a summary line
    /// without a folder, then messages that have one.
    fn session(projects: &Path, name: &str, folder: &Path) {
        let dir = projects.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            r#"{"type":"summary","summary":"Fixing the login"}"#.to_string(),
            "not json".to_string(),
            serde_json::json!({ "type": "user", "cwd": folder, "message": { "role": "user", "content": "hi" } }).to_string(),
        ];
        std::fs::write(dir.join(format!("{name}.jsonl")), lines.join("\n")).unwrap();
    }

    #[test]
    fn the_projects_claude_code_worked_in_are_found_once_each_with_their_remote() {
        let shop = TestRepo::new("setup-shop");
        let blog = TestRepo::new("setup-blog");
        let added = TestRepo::new("setup-added");
        git::run(&shop.repo, &["remote", "add", "origin", "git@github.com:acme/shop.git"]).unwrap();
        let worktree = shop.worktree("fix-login");
        git::run(&shop.repo, &["worktree", "add", "--quiet", "-b", "fix-login", worktree.to_str().unwrap()]).unwrap();
        std::fs::create_dir_all(blog.repo.join("posts")).unwrap();
        let plain = shop.root.join("not-a-repo");
        std::fs::create_dir_all(&plain).unwrap();

        let projects = shop.root.join("claude-projects");
        session(&projects, "-shop", &shop.repo);
        session(&projects, "-shop-worktree", &worktree);
        session(&projects, "-blog-posts", &blog.repo.join("posts"));
        session(&projects, "-added", &added.repo);
        session(&projects, "-plain", &plain);
        session(&projects, "-gone", &shop.root.join("deleted"));
        std::fs::create_dir_all(projects.join("-empty")).unwrap();

        let added_path = PathBuf::from(git::run(&added.repo, &["rev-parse", "--show-toplevel"]).unwrap().trim());
        let found = find_projects(&projects, &[added_path]);
        let mut names: Vec<(&str, &str)> = found.iter().map(|project| (project.name.as_str(), project.remote.as_str())).collect();
        names.sort_unstable();
        assert_eq!(names, [("project", ""), ("project", "github.com/acme/shop")], "the shop once for both its folders, the blog by its subfolder");
        let shop_root = git::run(&shop.repo, &["rev-parse", "--show-toplevel"]).unwrap();
        assert!(found.iter().any(|project| project.path == shop_root.trim()), "the worktree counts as the shop itself: {found:?}");
    }

    #[test]
    fn a_session_whose_first_lines_name_no_folder_names_none() {
        let test = TestRepo::new("setup-session");
        let file = test.root.join("session.jsonl");
        std::fs::write(&file, "{\"type\":\"summary\"}\n{\"cwd\":\"relative/path\"}\n").unwrap();
        assert_eq!(folder_of_session(&file), None);
        std::fs::write(&file, "{\"type\":\"summary\"}\n{\"cwd\":\"/Users/someone/shop\"}\n").unwrap();
        assert_eq!(folder_of_session(&file), Some(PathBuf::from("/Users/someone/shop")));
    }

    #[test]
    fn typing_a_path_lists_the_folders_in_it_and_marks_repositories() {
        let test = TestRepo::new("setup-folders");
        for folder in ["Apps", "api", ".hidden", "Blog"] {
            std::fs::create_dir_all(test.root.join(folder)).unwrap();
        }
        std::fs::write(test.root.join("apple.txt"), "").unwrap();
        let names = |prefix: &str| folders_in(&test.root, prefix, Path::new("/")).unwrap().into_iter().map(|folder| (folder.name, folder.repository)).collect::<Vec<_>>();
        assert_eq!(names("a"), [("api".to_string(), false), ("Apps".to_string(), false)]);
        assert_eq!(names("p"), [("project".to_string(), true)]);
        assert_eq!(names(".h"), [(".hidden".to_string(), false)]);
        assert!(names("").iter().all(|(name, _)| !name.starts_with('.')), "hidden folders only when asked for");

        let home_relative = folders_in(Path::new("~"), "proj", &test.root).unwrap();
        assert_eq!(home_relative.len(), 1);
        assert!(folders_in(&test.root.join("nothing-here"), "", Path::new("/")).unwrap_err().contains("nothing-here"));
    }

    #[test]
    fn an_accounts_sign_in_file_names_its_folder_and_leaves_out_other_sign_ins() {
        let test = TestRepo::new("setup-account-sign-in");
        let path = write_account_sign_in_script(&test.root, Path::new("/bin/claude"), Path::new("/My data/a1"), &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"]).unwrap();
        let script = std::fs::read_to_string(&path).unwrap();
        assert!(script.contains("unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN\nCLAUDE_CONFIG_DIR='/My data/a1' '/bin/claude' auth login --claudeai\n"), "{script}");
        assert!(path.ends_with("Sign in to Claude Code a1.command"));
    }

    #[test]
    fn the_sign_in_file_runs_claude_code_from_where_it_is_or_installs_it_first() {
        let test = TestRepo::new("setup-sign-in");
        let claude = test.root.join("it's here/claude");
        let script = std::fs::read_to_string(write_sign_in_script(&test.root, Some(&claude)).unwrap()).unwrap();
        assert!(script.contains(r"'/") && script.contains(r"it'\''s here/claude' auth login"), "quoted for the shell: {script}");
        let path = write_sign_in_script(&test.root, None).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("https://claude.ai/install.sh"));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o111, 0o111, "Terminal only runs it if it may");
    }
}

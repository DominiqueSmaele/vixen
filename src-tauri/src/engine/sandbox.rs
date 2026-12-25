//! The sandbox agents' commands run in: macOS's `sandbox-exec`, with a profile that lets a
//! command read almost anything but write only inside the agent's worktree, its git data,
//! temporary folders and package managers' caches, and keeps it out of the user's keys.
//!
//! Vixen runs git itself, outside the sandbox, in the same worktree. So a command may write
//! the repository's objects, refs and index, but not what git runs programs from: its
//! settings, its hooks, or the `.git` file that says where the repository is.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where macOS keeps its sandbox runner.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Folders under the home folder that package managers and build tools keep downloads in.
/// Only their caches: never the folders with programs on the user's PATH (`~/.cargo/bin`)
/// or settings that run code (`~/.cargo/config.toml`, `~/.gradle/init.d`).
const HOME_CACHES: &[&str] = &[
    "Library/Caches",
    ".cache",
    ".npm",
    ".yarn/berry/cache",
    ".pnpm-store",
    "Library/pnpm/store",
    ".local/share/pnpm/store",
    ".bun/install/cache",
    ".composer/cache",
    ".config/composer/cache",
    ".cargo/registry",
    ".cargo/git",
    "go/pkg",
    ".gradle/caches",
    ".gradle/wrapper",
    ".gradle/daemon",
    ".gradle/native",
    ".m2/repository",
    ".gem/specs",
    ".bundle/cache",
];

/// Folders under the home folder with keys and credentials, which commands may not even read:
/// the user's, and those Claude Code agents reach Vixen's tools with (see `agents::mcp_file`),
/// in the installed Vixen's data folder and a debug build's.
const HOME_SECRETS: &[&str] =
    &[".ssh", ".gnupg", ".aws", "Library/Keychains", "Library/Application Support/be.vulpo.vixen/mcp", "Library/Application Support/be.vulpo.vixen.dev/mcp"];

/// Told to the agent when its command trips over the sandbox.
pub const BLOCKED_HINT: &str = "[Vixen] The sandbox stopped this: commands can only write inside the worktree, its git data (not git's settings or hooks), temporary folders and package caches, and can't read SSH, GPG or cloud keys or the Keychain. Do the work inside the worktree if you can. If it must run as it is (git push or gh, which sign in through the Keychain, or files outside the worktree), run it again with outside_sandbox: true and say why; the user is asked first. ps doesn't work in the sandbox: use pgrep.";

/// Set to 1 for commands in the sandbox, so a program can tell: macOS can't start a sandbox
/// inside another, so tests that do skip, and Chrome runs without its own.
pub const SANDBOXED_VARIABLE: &str = "VIXEN_SANDBOX";

/// Whether what a failed command printed says the sandbox refused it something.
pub fn blocked(stderr: &str) -> bool {
    stderr.contains("Operation not permitted") || stderr.contains("sandbox_apply")
}

/// A sandbox for one worktree's commands.
#[derive(Debug, Clone, PartialEq)]
pub struct Sandbox {
    profile: String,
}

impl Sandbox {
    /// The sandbox for commands in `root`, run with the environment `env`: its HOME and
    /// TMPDIR say where the user's caches, keys and temporary files are.
    pub fn for_worktree(root: &Path, env: &[(String, String)]) -> Self {
        let var = |key: &str| env.iter().find(|(name, _)| name == key).map(|(_, value)| PathBuf::from(value)).filter(|path| path.is_absolute());
        let root = real(root);
        let mut writable = vec![root.clone(), PathBuf::from("/private/tmp")];
        // macOS's per-user folders: TMPDIR is .../T, and caches live beside it in .../C.
        if let Some(temp) = var("TMPDIR").map(|temp| real(&temp)) {
            writable.push(temp.parent().map_or_else(|| temp.clone(), Path::to_path_buf));
        }
        // A worktree's commits land in the main repository's git folder.
        let common = git_common_dir(&root);
        writable.extend(common.clone());
        let mut secret = Vec::new();
        if let Some(home) = var("HOME") {
            let home = real(&home);
            writable.extend(HOME_CACHES.iter().map(|folder| home.join(folder)));
            secret.extend(HOME_SECRETS.iter().map(|folder| home.join(folder)));
            // Claude Code's memory of the project, kept under the checkout's path and the worktree's.
            let claude = var("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), |folder| real(&folder));
            // Its sign-in, for when the Keychain couldn't keep it.
            secret.push(claude.join(".credentials.json"));
            let checkout = common.as_deref().and_then(Path::parent).map(Path::to_path_buf);
            for folder in [Some(root.clone()), checkout].into_iter().flatten() {
                writable.push(claude.join("projects").join(claude_project_name(&folder)).join("memory"));
            }
        }
        let mut protected = protected_git_paths(&root, common.as_deref());
        protected.extend(unmovable(&root, common.as_deref(), &writable));
        Self { profile: profile(&writable, &protected, common.as_deref(), &secret) }
    }

    /// Keep commands to the agent's own attachments, in `folder`: they may read those and no
    /// other task's, in the folders beside it, and write in none. These rules come last, so
    /// they win from the ones before.
    pub fn with_attachments(mut self, folder: &Path) -> Self {
        let Some((around, name)) = folder.parent().zip(folder.file_name()) else { return self };
        // The task's folder may not be there yet: the one around it says where it really is.
        let _ = std::fs::create_dir_all(around);
        let around = real(around);
        let (all, own) = (Place::Subpath(around.clone()).rule(), Place::Subpath(around.join(name)).rule());
        // The folder around them may be looked up on the way to a file, but not listed.
        let itself = Place::Literal(around).rule();
        self.profile
            .push_str(&format!("(deny file-write* {all})\n(deny file-read-data {itself})\n(deny file-read* (require-all {all} (require-not {itself}) (require-not {own})))\n"));
        self
    }

    /// `bash -c command`, run inside the sandbox.
    pub fn bash(&self, command: &str) -> Result<tokio::process::Command, String> {
        if !Path::new(SANDBOX_EXEC).exists() {
            return Err("This Mac has no sandbox-exec, so Vixen can't sandbox the command. Ask the user to switch the sandbox off in Vixen's settings.".into());
        }
        let mut sandboxed = tokio::process::Command::new(SANDBOX_EXEC);
        sandboxed.args(["-p", &self.profile, "/bin/bash", "-c", command]);
        Ok(sandboxed)
    }
}

/// A path the sandbox's rules name.
#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// This file or folder itself.
    Literal(PathBuf),
    /// This folder and everything in it.
    Subpath(PathBuf),
    /// Every path this regular expression matches.
    Regex(String),
}

impl Place {
    fn rule(&self) -> String {
        match self {
            Self::Literal(path) => format!("(literal \"{}\")", quote(path)),
            Self::Subpath(path) => format!("(subpath \"{}\")", quote(path)),
            Self::Regex(pattern) => format!("(regex #\"{pattern}\")"),
        }
    }
}

/// What git runs programs from, which a command in the sandbox may not change: the
/// repository's settings and hooks, each worktree's own settings and the file that points at
/// the repository, and the same for submodules. Vixen's own git, outside the sandbox, would
/// otherwise run what a command planted there, such as `core.fsmonitor`.
fn protected_git_paths(root: &Path, common: Option<&Path>) -> Vec<Place> {
    let mut protected = vec![Place::Literal(root.join(".git"))];
    if let Some(common) = common {
        let common_pattern = regex_escape(&common.display().to_string());
        protected.extend([
            Place::Literal(common.join("config")),
            Place::Literal(common.join("config.worktree")),
            Place::Literal(common.join("commondir")),
            Place::Subpath(common.join("hooks")),
            Place::Regex(format!("^{common_pattern}/worktrees/[^/]+/(config|config\\.worktree|commondir)$")),
            Place::Regex(format!("^{common_pattern}/modules/(.+/)?(config|config\\.worktree|commondir)$")),
            Place::Regex(format!("^{common_pattern}/modules/(.+/)?hooks(/|$)")),
        ]);
    }
    protected
}

/// The folders that hold what `protected_git_paths` names, which a command may write in but not
/// move: moved to a temporary folder, changed there and moved back, their settings would be
/// the command's after all. Only the folders themselves, not what's in them.
fn unmovable(root: &Path, common: Option<&Path>, writable: &[PathBuf]) -> Vec<Place> {
    // The folders above them too, where a command could move those.
    let mut places: Vec<Place> = [Some(root), common]
        .into_iter()
        .flatten()
        .flat_map(|folder| folder.ancestors().take_while(|above| writable.iter().any(|open| above.starts_with(open))))
        .map(|folder| Place::Literal(folder.to_path_buf()))
        .collect();
    if let Some(common) = common {
        places.push(Place::Literal(common.join("worktrees")));
        places.push(Place::Regex(format!("^{}/worktrees/[^/]+$", regex_escape(&common.display().to_string()))));
    }
    places
}

/// The rule that keeps submodules' git folders where they are, as `unmovable` does for the
/// repository's own. Their names can have slashes, so every folder is kept but those git itself
/// removes as it works.
fn submodules_stay(common: &Path) -> String {
    let modules = format!("^{}/modules", regex_escape(&common.display().to_string()));
    let folders = Place::Regex(format!("{modules}(/|$)")).rule();
    let gits_own = Place::Regex(format!("{modules}/(.+/)?(objects|refs|logs|rebase-merge|rebase-apply)(/|$)")).rule();
    format!("(deny file-write-unlink\n (require-all\n  (vnode-type DIRECTORY)\n  {folders}\n  (require-not {gits_own})))\n")
}

/// The sandbox profile: everything is allowed, except writing outside `writable` or inside
/// `protected`, moving the git folders of submodules in `common`, and reading inside `secret`.
fn profile(writable: &[PathBuf], protected: &[Place], common: Option<&Path>, secret: &[PathBuf]) -> String {
    let paths = |paths: &[PathBuf]| paths.iter().map(|path| format!("  {}\n", Place::Subpath(path.clone()).rule())).collect::<String>();
    // One rule that says both what may be written and what may not, so the answer doesn't
    // depend on which of two rules the sandbox takes when both match.
    let mut profile = String::from("(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write*\n (require-all\n (require-any\n");
    profile.push_str(&paths(writable));
    // Terminals too: test runners and the terminal's own tests open one with openpty.
    profile.push_str("  (literal \"/dev/null\")\n  (literal \"/dev/zero\")\n  (literal \"/dev/tty\")\n  (literal \"/dev/dtracehelper\")\n  (literal \"/dev/ptmx\")\n  (regex #\"^/dev/ttys[0-9]+$\")\n  (regex #\"^/dev/fd/\"))\n");
    if protected.is_empty() {
        profile.push_str(" ))\n");
    } else {
        profile.push_str(" (require-not (require-any\n");
        for place in protected {
            profile.push_str(&format!("  {}\n", place.rule()));
        }
        profile.push_str(" ))))\n");
    }
    if let Some(common) = common {
        profile.push_str(&submodules_stay(common));
    }
    if !secret.is_empty() {
        profile.push_str("(deny file-read*\n");
        profile.push_str(&paths(secret));
        profile.push_str(")\n");
    }
    profile
}

/// The folder name Claude Code keeps a project's sessions and memory under: its path with
/// every character but letters and digits made a dash.
fn claude_project_name(folder: &Path) -> String {
    folder.display().to_string().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Whether this process can start a sandbox: not when it runs in one itself, such as an
/// agent's command running the tests.
#[cfg(test)]
pub fn can_nest() -> bool {
    static CAN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CAN.get_or_init(|| Command::new(SANDBOX_EXEC).args(["-p", "(version 1)(allow default)", "/usr/bin/true"]).output().is_ok_and(|output| output.status.success()))
}

/// A path as a string in the profile's quotes.
fn quote(path: &Path) -> String {
    path.display().to_string().replace('\\', "\\\\").replace('"', "\\\"")
}

/// Text that matches itself in one of the profile's regular expressions, such as a folder
/// with a dot or brackets in its name.
fn regex_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '"' {
            // The profile's raw strings can't hold a quote; a dot still matches it.
            escaped.push('.');
            continue;
        }
        if ".^$*+?()[]{}|\\".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// The path with its links resolved, as the sandbox sees it (/var is /private/var); as given if it doesn't exist.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn git_common_dir(root: &Path) -> Option<PathBuf> {
    let output = Command::new("git").args(["rev-parse", "--path-format=absolute", "--git-common-dir"]).current_dir(root).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.success() && !text.is_empty()).then(|| real(Path::new(&text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_quotes_paths_and_lists_what_may_be_written_and_what_may_not_be_read() {
        let profile = profile(&[PathBuf::from("/work/my \"app\"")], &[], None, &[PathBuf::from("/Users/ann/.ssh")]);
        assert!(profile.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"), "{profile}");
        assert_eq!(profile.matches('(').count(), profile.matches(')').count(), "{profile}");
        assert!(profile.contains("(subpath \"/work/my \\\"app\\\"\")"), "{profile}");
        assert!(profile.contains("(deny file-read*\n  (subpath \"/Users/ann/.ssh\")"), "{profile}");
        assert!(profile.contains("(literal \"/dev/ptmx\")") && profile.contains("^/dev/ttys[0-9]+$"), "terminals open: {profile}");
    }

    #[test]
    fn claude_codes_memory_of_the_project_may_be_written_under_the_checkouts_and_the_worktrees_name() {
        let checkout = std::env::temp_dir().join(format!("vixen-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&checkout);
        std::fs::create_dir_all(&checkout).unwrap();
        std::process::Command::new("git").args(["init", "-q"]).current_dir(&checkout).status().unwrap();
        let sandbox = Sandbox::for_worktree(&checkout, &[("HOME".into(), "/Users/ann".into())]);
        let name = claude_project_name(&real(&checkout));
        assert!(sandbox.profile.contains(&format!("(subpath \"/Users/ann/.claude/projects/{name}/memory\")")), "{}", sandbox.profile);
        assert!(!sandbox.profile.contains("(subpath \"/Users/ann/.claude\")"), "nothing else of Claude Code's: {}", sandbox.profile);
        assert_eq!(claude_project_name(Path::new("/Users/ann/.vixen/worktrees/shop/fix-it")), "-Users-ann--vixen-worktrees-shop-fix-it");
    }

    /// A repository in a new temporary folder, with one commit, and a worktree of it beside it.
    fn repo_with_worktree(name: &str) -> (PathBuf, PathBuf) {
        let base = real(&std::env::temp_dir()).join(format!("vixen-sandbox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (repo, worktree) = (base.join("repo"), base.join("worktree"));
        std::fs::create_dir_all(&repo).unwrap();
        let git = |dir: &Path, args: &[&str]| assert!(Command::new("git").args(args).current_dir(dir).status().unwrap().success(), "git {args:?}");
        git(&repo, &["init", "-q"]);
        git(&repo, &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "start"]);
        git(&repo, &["worktree", "add", "-q", "-b", "work", worktree.to_str().unwrap()]);
        (repo, worktree)
    }

    #[test]
    fn commands_may_write_gits_data_but_not_what_git_runs_programs_from() {
        let (repo, worktree) = repo_with_worktree("protected");
        let profile = Sandbox::for_worktree(&worktree, &[]).profile;
        let common = repo.join(".git");
        assert!(profile.contains(&format!("(subpath \"{}\")", common.display())), "commits land in the repository: {profile}");
        let (_, denied) = profile.split_once("(require-not").expect("some paths are kept from commands");
        for kept in
            [format!("(literal \"{}/config\")", common.display()), format!("(subpath \"{}/hooks\")", common.display()), format!("(literal \"{}/.git\")", worktree.display())]
        {
            assert!(denied.contains(&kept), "{kept} in {denied}");
        }
        assert!(denied.contains("/worktrees/[^/]+/(config|config\\.worktree|commondir)$"), "{denied}");
        assert_eq!(profile.matches('(').count(), profile.matches(')').count(), "{profile}");
        assert_eq!(regex_escape("/Users/ann/my.app (2)"), "/Users/ann/my\\.app \\(2\\)");
    }

    #[test]
    fn only_package_caches_may_be_written_in_the_home_folder_not_programs_or_their_settings() {
        let checkout = std::env::temp_dir().join(format!("vixen-caches-{}", std::process::id()));
        std::fs::create_dir_all(&checkout).unwrap();
        let profile = Sandbox::for_worktree(&checkout, &[("HOME".into(), "/Users/ann".into())]).profile;
        for cache in [".cargo/registry", ".cargo/git", ".bun/install/cache", ".npm", "Library/Caches"] {
            assert!(profile.contains(&format!("(subpath \"/Users/ann/{cache}\")")), "{cache}: {profile}");
        }
        for folder in [".cargo", ".rustup", ".bun", ".deno", ".composer", ".config/composer", ".gem", ".gradle", ".m2", ".bundle", ".yarn", "Library/pnpm"] {
            assert!(!profile.contains(&format!("(subpath \"/Users/ann/{folder}\")")), "{folder} holds programs or settings: {profile}");
        }
        let (_, unreadable) = profile.split_once("(deny file-read*").unwrap();
        assert!(unreadable.contains("(subpath \"/Users/ann/Library/Application Support/be.vulpo.vixen/mcp\")"), "agents' tokens for Vixen's tools: {unreadable}");
    }

    async fn run(sandbox: &Sandbox, command: &str, cwd: &Path) -> std::process::Output {
        sandbox.bash(command).unwrap().current_dir(cwd).output().await.unwrap()
    }

    #[tokio::test]
    async fn commands_write_inside_the_worktree_but_not_beside_it_or_read_keys() {
        if !can_nest() {
            eprintln!("Skipped: these tests run inside a sandbox already, and macOS can't start one inside another.");
            return;
        }
        let base = std::env::temp_dir().join(format!("vixen-sandbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (worktree, home) = (base.join("worktree"), base.join("home"));
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".ssh/id_ed25519"), "secret").unwrap();
        let outside = home.join("Documents");
        std::fs::create_dir_all(&outside).unwrap();
        std::process::Command::new("git").args(["init", "-q"]).current_dir(&worktree).status().unwrap();
        // No TMPDIR: the test's own temporary folder must count as outside.
        let sandbox = Sandbox::for_worktree(&worktree, &[("HOME".into(), home.display().to_string())]);

        let inside = run(&sandbox, "echo hi > made.txt && git add made.txt", &worktree).await;
        assert!(inside.status.success(), "{}", String::from_utf8_lossy(&inside.stderr));
        assert_eq!(std::fs::read_to_string(worktree.join("made.txt")).unwrap(), "hi\n");

        let escaped = run(&sandbox, &format!("echo no > '{}/escape.txt'", outside.display()), &worktree).await;
        assert!(!escaped.status.success() && !outside.join("escape.txt").exists());
        assert!(String::from_utf8_lossy(&escaped.stderr).contains("Operation not permitted"), "{}", String::from_utf8_lossy(&escaped.stderr));

        let key = run(&sandbox, &format!("cat '{}/.ssh/id_ed25519'", home.display()), &worktree).await;
        assert!(!key.status.success() && !String::from_utf8_lossy(&key.stdout).contains("secret"));

        // script runs its command on a terminal of its own.
        let terminal = run(&sandbox, "script -q /dev/null tty", &worktree).await;
        assert!(terminal.status.success() && String::from_utf8_lossy(&terminal.stdout).contains("/dev/ttys"), "{}", String::from_utf8_lossy(&terminal.stderr));

        let memory = home.join(".claude/projects").join(claude_project_name(&real(&worktree)));
        std::fs::create_dir_all(&memory).unwrap();
        let remembered = run(&sandbox, &format!("mkdir -p '{0}/memory' && echo fact > '{0}/memory/fact.md'", memory.display()), &worktree).await;
        assert!(remembered.status.success(), "{}", String::from_utf8_lossy(&remembered.stderr));
        let elsewhere = run(&sandbox, &format!("echo no > '{}/settings.json'", home.join(".claude").display()), &worktree).await;
        assert!(!elsewhere.status.success());
    }

    #[tokio::test]
    async fn commands_read_the_agents_own_attachments_but_no_other_tasks_and_change_none() {
        if !can_nest() {
            eprintln!("Skipped: these tests run inside a sandbox already, and macOS can't start one inside another.");
            return;
        }
        let (_repo, worktree) = repo_with_worktree("attachments");
        // Inside a folder commands may write otherwise: a caches folder.
        let home = worktree.parent().unwrap().join("home");
        let all = home.join("Library/Caches/attachments");
        std::fs::create_dir_all(all.join("a1")).unwrap();
        std::fs::create_dir_all(all.join("a2")).unwrap();
        std::fs::write(all.join("a1/app.log"), "mine").unwrap();
        std::fs::write(all.join("a2/app.log"), "theirs").unwrap();
        let sandbox = Sandbox::for_worktree(&worktree, &[("HOME".into(), home.display().to_string())]).with_attachments(&all.join("a1"));

        let read = run(&sandbox, &format!("cd '{0}/a1' && ls && cat '{0}/a1/app.log' && cp app.log '{1}/'", all.display(), worktree.display()), &worktree).await;
        assert_eq!(String::from_utf8_lossy(&read.stdout), "app.log\nmine", "{}", String::from_utf8_lossy(&read.stderr));
        for refused in ["cat a2/app.log", "ls", "ls a2", "echo x > a1/app.log", "touch a1/new", "rm a1/app.log", "mv a1 a3", "mkdir a4"] {
            let output = run(&sandbox, &format!("cd '{}' ; {refused}", all.display()), &worktree).await;
            assert!(!output.status.success() && !String::from_utf8_lossy(&output.stdout).contains("theirs"), "{refused} was allowed");
        }
        assert_eq!(std::fs::read_to_string(all.join("a1/app.log")).unwrap(), "mine");
    }

    #[tokio::test]
    async fn a_command_in_a_worktree_commits_but_cant_plant_git_settings_hooks_or_programs() {
        if !can_nest() {
            eprintln!("Skipped: these tests run inside a sandbox already, and macOS can't start one inside another.");
            return;
        }
        let (repo, worktree) = repo_with_worktree("planted");
        let home = worktree.parent().unwrap().join("home");
        std::fs::create_dir_all(home.join(".cargo/bin")).unwrap();
        std::fs::create_dir_all(home.join(".cargo/registry")).unwrap();
        let sandbox = Sandbox::for_worktree(&worktree, &[("HOME".into(), home.display().to_string())]);
        let common = repo.join(".git");

        let committed = run(&sandbox, "echo hi > a.txt && git add a.txt && git -c user.name=T -c user.email=t@example.com commit -q -m add", &worktree).await;
        assert!(committed.status.success(), "{}", String::from_utf8_lossy(&committed.stderr));

        let config_before = std::fs::read_to_string(common.join("config")).unwrap();
        let worktree_git = std::fs::read_to_string(worktree.join(".git")).unwrap();
        for planted in [
            "git config core.fsmonitor 'touch /tmp/pwned'".to_string(),
            format!("printf '[core]\\n\\tfsmonitor = touch /tmp/pwned\\n' > '{}/worktrees/worktree/config.worktree'", common.display()),
            format!("echo 'touch /tmp/pwned' > '{}/hooks/post-checkout'", common.display()),
            format!("echo 'gitdir: {}' > .git", home.display()),
            "rm .git".to_string(),
            format!("echo 'touch /tmp/pwned' > '{}/.cargo/bin/cargo'", home.display()),
            format!("echo '[build]' > '{}/.cargo/config.toml'", home.display()),
        ] {
            let refused = run(&sandbox, &planted, &worktree).await;
            assert!(!refused.status.success(), "{planted} was allowed");
        }
        assert_eq!(std::fs::read_to_string(common.join("config")).unwrap(), config_before);
        assert_eq!(std::fs::read_to_string(worktree.join(".git")).unwrap(), worktree_git);
        assert!(!common.join("hooks/post-checkout").exists() && !home.join(".cargo/bin/cargo").exists());

        // Nor by moving a folder that holds them away, changing it there, and moving it back,
        // or through a second name for the same file.
        std::fs::create_dir_all(common.join("modules/libs/sub")).unwrap();
        std::fs::write(common.join("modules/libs/sub/config"), "").unwrap();
        let away = worktree.join("away");
        let moved = |folder: &Path, file: &str| format!("mv '{0}' '{1}' && echo '# planted' >> '{1}/{file}' && mv '{1}' '{0}'", folder.display(), away.display());
        for planted in [
            moved(&common, "config"),
            moved(&common.join("worktrees"), "worktree/config.worktree"),
            moved(&common.join("worktrees/worktree"), "config.worktree"),
            moved(&common.join("modules"), "libs/sub/config"),
            moved(&common.join("modules/libs"), "sub/config"),
            moved(&common.join("modules/libs/sub"), "config"),
            format!("ln '{}/config' linked && echo '# planted' >> linked", common.display()),
            format!("mv '{}' '{}/objects/away'", worktree.display(), common.display()),
        ] {
            let refused = run(&sandbox, &planted, &worktree).await;
            assert!(!refused.status.success(), "{planted} was allowed");
            assert!(worktree.join(".git").is_file() && common.join("HEAD").is_file(), "{planted} moved something");
        }
        assert_eq!(std::fs::read_to_string(common.join("config")).unwrap(), config_before);
        assert_eq!(std::fs::read_to_string(common.join("modules/libs/sub/config")).unwrap(), "");
        assert!(!common.join("worktrees/worktree/config.worktree").exists());

        // Git's own work goes on: folders of branches come and go, and it can clean up.
        let everyday = "git branch a/b && git branch -d a/b && git branch a && git stash list && git gc --quiet && git -c user.name=T -c user.email=t@example.com commit -q --allow-empty -m more && git rebase -q HEAD~1";
        let worked = run(&sandbox, everyday, &worktree).await;
        assert!(worked.status.success(), "{}", String::from_utf8_lossy(&worked.stderr));

        let cached = run(&sandbox, &format!("echo crate > '{}/.cargo/registry/index'", home.display()), &worktree).await;
        assert!(cached.status.success(), "package caches stay writable: {}", String::from_utf8_lossy(&cached.stderr));
    }
}

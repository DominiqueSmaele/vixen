//! The sandbox agents' commands run in: macOS's `sandbox-exec`, with a profile that lets a
//! command read almost anything but write only inside the agent's worktree, its git data,
//! temporary folders and package managers' caches, and keeps it out of the user's keys.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where macOS keeps its sandbox runner.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Folders under the home folder that package managers and build tools write to.
const HOME_CACHES: &[&str] = &[
    "Library/Caches",
    ".cache",
    ".npm",
    ".yarn",
    ".pnpm-store",
    "Library/pnpm",
    ".bun",
    ".deno",
    ".composer",
    ".config/composer",
    ".cargo",
    ".rustup",
    "go/pkg",
    ".gradle",
    ".m2",
    ".gem",
    ".bundle",
    ".local/share/pnpm",
];

/// Folders under the home folder with keys and credentials, which commands may not even read.
const HOME_SECRETS: &[&str] = &[".ssh", ".gnupg", ".aws", "Library/Keychains"];

/// Told to the agent when its command trips over the sandbox.
pub const BLOCKED_HINT: &str = "[Vixen] The sandbox stopped this: commands can only write inside the worktree, its git data, temporary folders and package caches, and can't read SSH, GPG or cloud keys or the Keychain. Do the work inside the worktree if you can. If it must run as it is (git push or gh, which sign in through the Keychain, or files outside the worktree), run it again with outside_sandbox: true and say why; the user is asked first. ps doesn't work in the sandbox: use pgrep.";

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
        let mut writable = vec![real(root), PathBuf::from("/private/tmp")];
        // macOS's per-user folders: TMPDIR is .../T, and caches live beside it in .../C.
        if let Some(temp) = var("TMPDIR").map(|temp| real(&temp)) {
            writable.push(temp.parent().map_or_else(|| temp.clone(), Path::to_path_buf));
        }
        // A worktree's commits land in the main repository's git folder.
        let common = git_common_dir(root);
        writable.extend(common.clone());
        let mut secret = Vec::new();
        if let Some(home) = var("HOME") {
            let home = real(&home);
            writable.extend(HOME_CACHES.iter().map(|folder| home.join(folder)));
            secret.extend(HOME_SECRETS.iter().map(|folder| home.join(folder)));
            // Claude Code's memory of the project, kept under the checkout's path and the worktree's.
            let claude = var("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), |folder| real(&folder));
            let checkout = common.as_deref().and_then(Path::parent).map(Path::to_path_buf);
            for folder in [Some(real(root)), checkout].into_iter().flatten() {
                writable.push(claude.join("projects").join(claude_project_name(&folder)).join("memory"));
            }
        }
        Self { profile: profile(&writable, &secret) }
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

/// The sandbox profile: everything is allowed, except writing outside `writable` and
/// reading inside `secret`.
fn profile(writable: &[PathBuf], secret: &[PathBuf]) -> String {
    let paths = |paths: &[PathBuf]| paths.iter().map(|path| format!("  (subpath \"{}\")\n", quote(path))).collect::<String>();
    let mut profile = String::from("(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write*\n");
    profile.push_str(&paths(writable));
    // Terminals too: test runners and the terminal's own tests open one with openpty.
    profile.push_str("  (literal \"/dev/null\")\n  (literal \"/dev/zero\")\n  (literal \"/dev/tty\")\n  (literal \"/dev/dtracehelper\")\n  (literal \"/dev/ptmx\")\n  (regex #\"^/dev/ttys[0-9]+$\")\n  (regex #\"^/dev/fd/\"))\n");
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
        let profile = profile(&[PathBuf::from("/work/my \"app\"")], &[PathBuf::from("/Users/ann/.ssh")]);
        assert!(profile.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"), "{profile}");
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
}

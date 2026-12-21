//! Apps opened from Finder get a bare PATH. Agents need the user's real shell
//! environment (Herd's php, composer, node, claude), so we ask their login shell for it.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const SHELL_TIMEOUT: Duration = Duration::from_secs(8);
/// How long to keep reading after the shell exited: helpers it started in the background
/// (a prompt's git status daemon, an agent) may hold its output open long after.
const AFTER_EXIT: Duration = Duration::from_millis(500);

/// Variables that describe the shell itself, or a Claude Code session Vixen
/// happens to be started from; passing them on would confuse the agents.
const SKIPPED: &[&str] = &["PWD", "OLDPWD", "SHLVL", "_", "CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT", "CLAUDE_AGENT_SDK_VERSION"];

pub fn login_environment() -> Vec<(String, String)> {
    environment_of(&std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()))
}

/// What `shell` sets up as a login shell, or Vixen's own environment if it can't be read.
/// A shell that ran but gave no PATH counts as unread: agents would get no commands at all.
fn environment_of(shell: &str) -> Vec<(String, String)> {
    capture(shell)
        .map(|bytes| parse(&bytes))
        .filter(|env| env.iter().any(|(key, value)| key == "PATH" && !value.is_empty()))
        .unwrap_or_else(|| std::env::vars().filter(|(key, _)| !SKIPPED.contains(&key.as_str())).collect())
}

/// Run `env -0` in `shell` as a login shell and give what it printed. Never waits longer than
/// `SHELL_TIMEOUT`: the output is read on its own thread, so a shell printing more than a pipe
/// holds can't block on it, and helpers that keep the pipe open don't keep Vixen waiting.
fn capture(shell: &str) -> Option<Vec<u8>> {
    let mut child = Command::new(shell).args(["-l", "-i", "-c", "env -0"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0).spawn().ok()?;
    let pid = child.id();
    let mut stdout = child.stdout.take()?;
    let output = Arc::new(Mutex::new(Vec::new()));
    let (ended, end) = mpsc::channel::<()>();
    let reading = output.clone();
    std::thread::spawn(move || {
        let mut chunk = [0; 8192];
        while let Ok(read @ 1..) = stdout.read(&mut chunk) {
            reading.lock().unwrap().extend_from_slice(&chunk[..read]);
        }
        let _ = ended.send(());
    });

    let deadline = Instant::now() + SHELL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                crate::process::signal_group(pid, libc::SIGKILL);
                let _ = child.wait();
                return None;
            }
        }
    }
    // `env -0` printed everything before the shell exited; what comes after is only waited for briefly.
    let _ = end.recv_timeout(AFTER_EXIT);
    Some(std::mem::take(&mut *output.lock().unwrap()))
}

/// Parse `env -0` output. Anything a noisy shell prints before the variables is dropped.
pub fn parse(bytes: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(bytes)
        .split('\0')
        .enumerate()
        .filter_map(|(index, pair)| {
            // A startup banner ends up glued to the first variable; keep only its last line.
            let pair = if index == 0 { pair.rsplit('\n').next().unwrap_or(pair) } else { pair };
            let (key, value) = pair.split_once('=')?;
            (looks_like_key(key) && !SKIPPED.contains(&key)).then(|| (key.to_string(), value.to_string()))
        })
        .collect()
}

fn looks_like_key(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !key.starts_with(|c: char| c.is_ascii_digit())
}

/// Find an executable on the given PATH, falling back to the usual install spots.
pub fn find_executable(name: &str, env: &[(String, String)], fallbacks: &[PathBuf]) -> Option<PathBuf> {
    let path = env.iter().find(|(key, _)| key == "PATH").map(|(_, value)| value.as_str()).unwrap_or_default();
    path.split(':').filter(|dir| !dir.is_empty()).map(|dir| PathBuf::from(dir).join(name)).chain(fallbacks.iter().cloned()).find(|candidate| is_executable(candidate))
}

pub fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_shell_that_gives_nothing_leaves_agents_vixens_own_environment() {
        let env = environment_of("/usr/bin/false");
        assert!(env.iter().any(|(key, value)| key == "PATH" && value == &std::env::var("PATH").unwrap()), "{env:?}");
        let read = environment_of("/bin/sh");
        assert!(read.iter().any(|(key, value)| key == "PATH" && !value.is_empty()), "a shell that works is read: {read:?}");
    }

    #[test]
    fn reads_the_environment_when_the_shell_leaves_a_helper_holding_its_output() {
        let dir = std::env::temp_dir().join(format!("vixen-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shell = dir.join("shell");
        // Like a prompt daemon: a background child keeps stdout open long after the shell exits.
        std::fs::write(&shell, "#!/bin/sh\n(sleep 30) &\nprintf 'PATH=/from/shell\\0'\n").unwrap();
        std::fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let started = Instant::now();
        let env = environment_of(shell.to_str().unwrap());
        assert!(started.elapsed() < Duration::from_secs(5), "took {:?}", started.elapsed());
        assert!(env.contains(&("PATH".into(), "/from/shell".into())), "{env:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_login_shell_that_never_ends_is_given_up_on() {
        let dir = std::env::temp_dir().join(format!("vixen-shell-hang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shell = dir.join("shell");
        // More than a pipe holds, then never exits.
        std::fs::write(&shell, "#!/bin/sh\nhead -c 200000 /dev/zero | tr '\\0' 'x'\nsleep 60\n").unwrap();
        std::fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let started = Instant::now();
        assert_eq!(capture(shell.to_str().unwrap()), None);
        assert!(started.elapsed() < SHELL_TIMEOUT + Duration::from_secs(2), "took {:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_nul_separated_variables() {
        let env = parse(b"PATH=/usr/bin:/bin\0HOME=/Users/me\0EMPTY=\0");
        assert_eq!(env, vec![("PATH".into(), "/usr/bin:/bin".into()), ("HOME".into(), "/Users/me".into()), ("EMPTY".into(), String::new()),]);
    }

    #[test]
    fn keeps_values_that_contain_newlines_and_equals_signs() {
        let env = parse(b"A=one=two\0B=first\nsecond\0");
        assert_eq!(env[0], ("A".into(), "one=two".into()));
        assert_eq!(env[1].0, "B");
    }

    #[test]
    fn drops_a_startup_banner_and_shell_bookkeeping() {
        let env = parse(b"Welcome back!\nPATH=/bin\0PWD=/tmp\0SHLVL=2\0CLAUDECODE=1\0HOME=/h\0");
        assert_eq!(env, vec![("PATH".into(), "/bin".into()), ("HOME".into(), "/h".into())]);
    }

    #[test]
    fn finds_executables_on_the_path_before_fallbacks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("vixen-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tool = dir.join("mytool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();

        let env = vec![("PATH".to_string(), format!("/nonexistent:{}", dir.display()))];
        assert_eq!(find_executable("mytool", &env, &[]), Some(tool.clone()));
        assert_eq!(find_executable("missing", &env, std::slice::from_ref(&tool)), Some(tool));
        assert_eq!(find_executable("missing", &env, &[]), None);

        let _ = std::fs::remove_dir_all(dir);
    }
}

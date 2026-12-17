//! Apps opened from Finder get a bare PATH. Agents need the user's real shell
//! environment (Herd's php, composer, node, claude), so we ask their login shell for it.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SHELL_TIMEOUT: Duration = Duration::from_secs(8);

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

fn capture(shell: &str) -> Option<Vec<u8>> {
    let mut child = Command::new(shell).args(["-l", "-i", "-c", "env -0"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;

    let deadline = Instant::now() + SHELL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }

    let mut output = Vec::new();
    child.stdout.take()?.read_to_end(&mut output).ok()?;
    Some(output)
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

//! Keeps a project's versions first on the PATH in login shells. macOS and the user's own shell
//! files rebuild the PATH as such a shell starts, in the built-in terminal and where Codex runs
//! its commands, which would put another version first. So the shell reads the user's files as
//! always, and then a few lines of Vixen's. The user's files are never changed: Vixen's are in
//! its own data folder, and the shell is pointed at them by variables.

use std::path::{Path, PathBuf};

/// The folders to put first, as a PATH has them. Gone from a shell once it has them.
pub const PATH_KEY: &str = "VIXEN_LANGUAGE_PATH";
/// Variables that would point a chosen version at another one's files, with spaces between.
pub const UNSET_KEY: &str = "VIXEN_LANGUAGE_UNSET";
/// Programs a shell file may have put a function in place of, as some do to load nvm late.
pub const PROGRAMS_KEY: &str = "VIXEN_LANGUAGE_PROGRAMS";
/// The user's own `ZDOTDIR` and `BASH_ENV`, while Vixen's stand in for them.
const USER_ZDOTDIR: &str = "VIXEN_USER_ZDOTDIR";
const USER_BASH_ENV: &str = "VIXEN_USER_BASH_ENV";
const ZDOTDIR: &str = "ZDOTDIR";
const BASH_ENV: &str = "BASH_ENV";

/// What the terminal says when its shell isn't one Vixen knows how to keep the versions in.
const UNKNOWN_SHELL: &str =
    "[Vixen] Vixen can't keep this project's language versions first in this shell. If a version is off, run: export PATH=\"$VIXEN_LANGUAGE_PATH:$PATH\"\r\n";

const HEADER: &str = "# Written by Vixen: reads your own shell files, then puts the project's language versions first.\n";

/// Point zsh back at the user's own folder, before one of their files is read.
const ZSH_BACK: &str = "VIXEN_ZDOTDIR=\"${ZDOTDIR-}\"\nif [[ -n \"${VIXEN_USER_ZDOTDIR-}\" ]]; then ZDOTDIR=\"$VIXEN_USER_ZDOTDIR\"; else unset ZDOTDIR; fi\n";
/// Come back for the next file. The user's may have moved their folder.
const ZSH_NEXT: &str = "export VIXEN_USER_ZDOTDIR=\"${ZDOTDIR-}\"\nexport ZDOTDIR=\"$VIXEN_ZDOTDIR\"\n";
/// The last file was read.
const ZSH_DONE: &str = "unset VIXEN_ZDOTDIR VIXEN_USER_ZDOTDIR\n";

/// Put the versions first, in any shell like sh. `eval` splits the lists in zsh too.
const FIRST: &str = r#"if [ -n "${VIXEN_LANGUAGE_PATH-}" ]; then
    export PATH="$VIXEN_LANGUAGE_PATH:$PATH"
    [ -n "${VIXEN_LANGUAGE_UNSET-}" ] && eval "unset $VIXEN_LANGUAGE_UNSET"
    [ -n "${VIXEN_LANGUAGE_PROGRAMS-}" ] && eval "unset -f $VIXEN_LANGUAGE_PROGRAMS" 2>/dev/null
    unset VIXEN_LANGUAGE_PATH VIXEN_LANGUAGE_UNSET VIXEN_LANGUAGE_PROGRAMS
fi
"#;

/// fish's way of the same.
const FISH_FIRST: &str = "if set -q VIXEN_LANGUAGE_PATH; \
    set -gx PATH (string split : -- $VIXEN_LANGUAGE_PATH) $PATH; \
    for name in (string split -n ' ' -- \"$VIXEN_LANGUAGE_UNSET\"); set -e $name; end; \
    for name in (string split -n ' ' -- \"$VIXEN_LANGUAGE_PROGRAMS\"); functions -e $name; end; \
    set -e VIXEN_LANGUAGE_PATH VIXEN_LANGUAGE_UNSET VIXEN_LANGUAGE_PROGRAMS; end";

/// Write Vixen's shell files in `dir`, and point the shells started with `env` at them.
pub fn keep_first(dir: &Path, env: &mut Vec<(String, String)>) -> Result<(), String> {
    let zsh = dir.join("zsh");
    let source = |file: &str| format!("[[ -f \"${{ZDOTDIR:-$HOME}}/{file}\" ]] && . \"${{ZDOTDIR:-$HOME}}/{file}\"\n");
    // A login shell reads .zlogin last, an interactive one .zshrc; any other only .zshenv, and
    // that one keeps the PATH it was given.
    let files = [
        (zsh.join(".zshenv"), format!("{HEADER}{ZSH_BACK}{}if [[ -o login || -o interactive ]]; then\n{ZSH_NEXT}else\n{ZSH_DONE}fi\n", source(".zshenv"))),
        (zsh.join(".zprofile"), format!("{HEADER}{ZSH_BACK}{}{ZSH_NEXT}", source(".zprofile"))),
        (
            zsh.join(".zshrc"),
            // macOS keeps the history in ZDOTDIR, which was Vixen's folder as it set that up.
            format!(
                "{HEADER}{ZSH_BACK}[[ \"${{HISTFILE-}}\" == \"$VIXEN_ZDOTDIR/.zsh_history\" ]] && HISTFILE=\"${{ZDOTDIR:-$HOME}}/.zsh_history\"\n{}if [[ -o login ]]; then\n{ZSH_NEXT}else\n{FIRST}{ZSH_DONE}fi\n",
                source(".zshrc")
            ),
        ),
        (zsh.join(".zlogin"), format!("{HEADER}{ZSH_BACK}{}{FIRST}{ZSH_DONE}", source(".zlogin"))),
        // Read by every bash that isn't interactive; only a login one rebuilt its PATH.
        (
            dir.join("bash_env.sh"),
            format!(
                "{HEADER}if [ -n \"${{VIXEN_USER_BASH_ENV-}}\" ] && [ -f \"$VIXEN_USER_BASH_ENV\" ]; then . \"$VIXEN_USER_BASH_ENV\"; fi\nif shopt -q login_shell; then\n{FIRST}fi\n"
            ),
        ),
        // bash takes no file of its own as a login shell, so this reads what one would.
        (
            bash_terminal(dir),
            format!(
                "{HEADER}[ -r /etc/profile ] && . /etc/profile\nfor file in ~/.bash_profile ~/.bash_login ~/.profile; do\n    if [ -r \"$file\" ]; then . \"$file\"; break; fi\ndone\nunset file\n{FIRST}"
            ),
        ),
        (sh_terminal(dir), format!("{HEADER}{FIRST}")),
    ];
    for (path, text) in files {
        write_once(&path, &text, false)?;
    }
    stand_in(env, ZDOTDIR, USER_ZDOTDIR, &zsh);
    stand_in(env, BASH_ENV, USER_BASH_ENV, &dir.join("bash_env.sh"));
    Ok(())
}

fn bash_terminal(dir: &Path) -> PathBuf {
    dir.join("bash_terminal.sh")
}

fn sh_terminal(dir: &Path) -> PathBuf {
    dir.join("sh_terminal.sh")
}

/// Set `key` to `ours`, keeping the user's own value in `kept`.
fn stand_in(env: &mut Vec<(String, String)>, key: &str, kept: &str, ours: &Path) {
    let users = env.iter().find(|(known, _)| known == key).map(|(_, value)| value.clone());
    env.retain(|(known, _)| known != key && known != kept);
    env.extend(users.map(|value| (kept.to_string(), value)));
    env.push((key.to_string(), ours.display().to_string()));
}

/// The arguments for the terminal's `shell`, and a line to show first when Vixen can't keep the
/// versions first in it. Without any in `env`, a login shell as ever.
pub fn terminal(shell: &Path, dir: &Path, env: &mut Vec<(String, String)>) -> (Vec<String>, &'static str) {
    let login = vec!["-l".to_string()];
    if !env.iter().any(|(key, _)| key == PATH_KEY) {
        return (login, "");
    }
    match shell.file_name().and_then(|name| name.to_str()).unwrap_or_default() {
        // Through ZDOTDIR.
        "zsh" => (login, ""),
        "bash" => (vec!["--init-file".into(), bash_terminal(dir).display().to_string(), "-i".into()], ""),
        "fish" => (vec!["-l".into(), "-C".into(), FISH_FIRST.into()], ""),
        "sh" | "dash" | "ksh" => {
            env.retain(|(key, _)| key != "ENV");
            env.push(("ENV".into(), sh_terminal(dir).display().to_string()));
            (login, "")
        }
        _ => (login, UNKNOWN_SHELL),
    }
}

/// Write `text` to `path` unless it holds that already. Moved in whole: a shell of another task
/// may be reading it.
pub fn write_once(path: &Path, text: &str, program: bool) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::read_to_string(path).is_ok_and(|known| known == text) {
        return Ok(());
    }
    let failed = |e: std::io::Error| format!("Couldn't write {}: {e}", path.display());
    let parent = path.parent().ok_or_else(|| format!("{} isn't a file in a folder.", path.display()))?;
    std::fs::create_dir_all(parent).map_err(failed)?;
    let mut aside = path.as_os_str().to_owned();
    aside.push(format!(".{}", crate::hub::random_token()));
    let aside = PathBuf::from(aside);
    std::fs::write(&aside, text).map_err(failed)?;
    if program {
        std::fs::set_permissions(&aside, std::fs::Permissions::from_mode(0o755)).map_err(failed)?;
    }
    std::fs::rename(&aside, path).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::super::tests::TempFolder;
    use super::*;
    use std::process::Command;

    /// A home whose shell files put another version first, and what `shell` started with `args`
    /// says its PATH starts with.
    struct Home {
        folder: TempFolder,
        env: Vec<(String, String)>,
    }

    impl Home {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let folder = TempFolder::new(name);
            for (file, text) in files {
                folder.write(&format!("home/{file}"), text);
            }
            let mut env = vec![
                ("HOME".to_string(), folder.path().join("home").display().to_string()),
                ("PATH".to_string(), "/chosen/bin:/usr/bin:/bin".to_string()),
                (PATH_KEY.to_string(), "/chosen/bin".to_string()),
                (UNSET_KEY.to_string(), "GOROOT GEM_HOME".to_string()),
                (PROGRAMS_KEY.to_string(), "node npm".to_string()),
            ];
            std::fs::create_dir_all(folder.path().join("home")).unwrap();
            keep_first(&folder.path().join("shell files"), &mut env).unwrap();
            Self { folder, env }
        }

        fn run(&self, shell: &str, args: &[&str]) -> String {
            let output = Command::new(shell).args(args).env_clear().envs(self.env.iter().cloned()).output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)).trim().to_string()
        }
    }

    const SAY: &str = r#"echo "$PATH" | cut -d: -f1; echo "[${GOROOT-}] [${ZDOTDIR-}] [${VIXEN_LANGUAGE_PATH-}] $(type node 2>&1 | grep -c function)""#;

    #[test]
    fn a_zsh_login_shell_reads_the_users_files_and_then_has_the_chosen_version_first() {
        let home = Home::new(
            "zsh",
            &[
                (".zshenv", "ENV_READ=1"),
                (".zprofile", "export PATH=/other/bin:$PATH GOROOT=/other"),
                (".zshrc", "RC_READ=1\nnode() { echo late; }\nexport PATH=/third/bin:$PATH"),
                (".zlogin", "echo \"$ENV_READ$RC_READ\""),
            ],
        );
        assert_eq!(home.run("/bin/zsh", &["-l", "-i", "-c", SAY]), "11\n/chosen/bin\n[] [] [] 0");
        assert_eq!(home.run("/bin/zsh", &["-l", "-c", SAY]), "1\n/chosen/bin\n[] [] [] 0", "as Codex runs its commands");
        assert_eq!(home.run("/bin/zsh", &["-i", "-c", SAY]), "/chosen/bin\n[] [] [] 0");
    }

    #[test]
    fn a_zsh_that_only_runs_a_command_keeps_the_path_it_was_given() {
        let mut home = Home::new("zsh-plain", &[(".zshenv", "")]);
        home.env.retain(|(key, _)| key != "PATH");
        home.env.push(("PATH".into(), "/project/venv/bin:/chosen/bin:/usr/bin:/bin".into()));
        assert!(home.run("/bin/zsh", &["-c", SAY]).starts_with("/project/venv/bin\n"));
        assert!(home.run("/bin/bash", &["-c", SAY]).starts_with("/project/venv/bin\n"));
    }

    #[test]
    fn zsh_files_kept_elsewhere_are_still_the_ones_read() {
        let folder = TempFolder::new("zdotdir");
        folder.write("home/.zshenv", "ZDOTDIR=$HOME/.config/zsh");
        folder.write("home/.config/zsh/.zshrc", "echo moved");
        let mut env = vec![
            ("HOME".to_string(), folder.path().join("home").display().to_string()),
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
            (PATH_KEY.to_string(), "/chosen/bin".to_string()),
        ];
        keep_first(&folder.path().join("shell"), &mut env).unwrap();
        let home = Home { folder, env };
        let said = home.run("/bin/zsh", &["-l", "-i", "-c", "echo $PATH | cut -d: -f1; echo $ZDOTDIR; echo $HISTFILE"]);
        let own = home.folder.path().join("home/.config/zsh").display().to_string();
        assert!(said.starts_with(&format!("moved\n/chosen/bin\n{own}")), "{said}");
        assert!(!said.contains(&home.folder.path().join("shell").display().to_string()), "history stays the user's: {said}");
    }

    #[test]
    fn bash_as_a_login_shell_and_in_the_terminal_has_the_chosen_version_first() {
        let home = Home::new("bash", &[(".bash_profile", "export PATH=/other/bin:$PATH GOROOT=/other\nnode() { echo late; }\necho read")]);
        assert_eq!(home.run("/bin/bash", &["-l", "-c", SAY]).lines().take(2).collect::<Vec<_>>(), ["read", "/chosen/bin"]);
        let (args, note) = terminal(Path::new("/bin/bash"), &home.folder.path().join("shell files"), &mut home.env.clone());
        let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
        args.extend(["-c", SAY]);
        assert!(home.run("/bin/bash", &args).contains("read\n/chosen/bin\n[]"), "{}", home.run("/bin/bash", &args));
        assert_eq!(note, "");
    }

    #[test]
    fn the_users_own_bash_env_is_still_read() {
        let folder = TempFolder::new("bash-env");
        folder.write("own.sh", "echo own");
        let mut env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string()), ("BASH_ENV".to_string(), folder.path().join("own.sh").display().to_string())];
        keep_first(&folder.path().join("shell"), &mut env).unwrap();
        assert_eq!(Home { folder, env }.run("/bin/bash", &["-c", "true"]), "own");
    }

    #[test]
    fn a_shell_vixen_doesnt_know_says_so_and_one_without_versions_starts_as_ever() {
        let mut env = vec![(PATH_KEY.to_string(), "/chosen/bin".to_string())];
        assert!(terminal(Path::new("/opt/homebrew/bin/nu"), Path::new("/x"), &mut env).1.contains("can't keep"));
        let mut plain = vec![("PATH".to_string(), "/bin".to_string())];
        for shell in ["/bin/bash", "/bin/zsh", "/bin/sh", "/opt/homebrew/bin/nu"] {
            assert_eq!(terminal(Path::new(shell), Path::new("/x"), &mut plain), (vec!["-l".to_string()], ""));
        }
        assert_eq!(plain.len(), 1);
    }
}

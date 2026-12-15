//! What the Settings page changes, turned into commands and files.

use crate::agents::AgentOptions;
use crate::config::Preferences;
use std::path::{Path, PathBuf};

pub const LOGIN_ITEM_LABEL: &str = "be.vulpo.vixen";

/// The agent launch settings these preferences ask for.
pub fn agent_options(preferences: &Preferences) -> AgentOptions {
    AgentOptions {
        model: (!preferences.model.is_empty()).then(|| preferences.model.clone()),
        permission_mode: preferences.permission_mode.clone(),
        instructions: preferences.instructions.clone(),
    }
}

/// How to tell the user something happened: a banner (with sound) when Vixen is in the
/// background, only the sound when they're looking at it. None means stay quiet.
pub fn notification_command(looking: bool, preferences: &Preferences, title: &str, body: &str) -> Option<(&'static str, Vec<String>)> {
    let sound = &preferences.sound;
    if looking || !preferences.banners {
        return (!sound.is_empty()).then(|| ("afplay", vec![sound_file(sound).display().to_string()]));
    }

    let sound_clause = if sound.is_empty() { String::new() } else { format!(" sound name \"{sound}\"") };
    // Title and body go in as arguments, never into the script text. The sound comes from a fixed list.
    let script = format!("display notification (item 2 of argv) with title (item 1 of argv) subtitle \"Vixen\"{sound_clause}");
    Some((
        "osascript",
        vec!["-e".into(), "on run argv".into(), "-e".into(), script, "-e".into(), "end run".into(), title.into(), body.into()],
    ))
}

pub fn sound_file(name: &str) -> PathBuf {
    Path::new("/System/Library/Sounds").join(format!("{name}.aiff"))
}

/// Arguments for `open` that show a worktree in the chosen editor, terminal or Finder.
pub fn open_arguments(target: &str, folder: &Path, preferences: &Preferences) -> Vec<String> {
    let folder = folder.display().to_string();
    match target {
        "editor" => vec!["-a".into(), preferences.editor.clone(), folder],
        "terminal" => vec!["-a".into(), preferences.terminal.clone(), folder],
        _ => vec![folder],
    }
}

/// The candidates that are installed in one of `roots`, keeping their order.
pub fn installed_apps(candidates: &[&str], roots: &[PathBuf]) -> Vec<String> {
    candidates
        .iter()
        .filter(|app| roots.iter().any(|root| root.join(format!("{app}.app")).exists()))
        .map(|app| app.to_string())
        .collect()
}

pub fn application_roots(home: &Path) -> Vec<PathBuf> {
    vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
        home.join("Applications"),
    ]
}

/// A launchd agent that opens Vixen when the user logs in.
pub fn login_item_plist(executable: &Path) -> String {
    let escaped = executable
        .display()
        .to_string()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LOGIN_ITEM_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{escaped}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
    )
}

pub fn login_item_path(home: &Path) -> PathBuf {
    home.join("Library").join("LaunchAgents").join(format!("{LOGIN_ITEM_LABEL}.plist"))
}

pub fn set_login_item(home: &Path, executable: &Path, enabled: bool) -> Result<(), String> {
    let path = login_item_path(home);
    if enabled {
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&path, login_item_plist(executable)).map_err(|e| e.to_string())
    } else if path.exists() {
        std::fs::remove_file(&path).map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_empty_model_leaves_the_choice_to_claude_code() {
        let mut preferences = Preferences::default();
        assert_eq!(agent_options(&preferences).model, None);
        preferences.model = "sonnet".into();
        preferences.permission_mode = "default".into();
        preferences.instructions = "Use Pest.".into();
        let options = agent_options(&preferences);
        assert_eq!(options.model.as_deref(), Some("sonnet"));
        assert_eq!(options.permission_mode, "default");
        assert_eq!(options.instructions, "Use Pest.");
    }

    #[test]
    fn notifies_with_a_banner_and_the_chosen_sound_in_the_background() {
        let preferences = Preferences { sound: "Hero".into(), ..Preferences::default() };
        let (program, args) = notification_command(false, &preferences, "Agent done", "Fix \"quotes\"").unwrap();
        assert_eq!(program, "osascript");
        assert!(args[3].contains("sound name \"Hero\""), "{args:?}");
        assert_eq!(&args[6..], ["Agent done", "Fix \"quotes\""], "title and body stay out of the script");
        assert!(!args[3].contains("quotes"));
    }

    #[test]
    fn only_plays_the_sound_while_you_are_looking() {
        let (program, args) = notification_command(true, &Preferences::default(), "t", "b").unwrap();
        assert_eq!(program, "afplay");
        assert_eq!(args, ["/System/Library/Sounds/Glass.aiff"]);
    }

    #[test]
    fn without_banners_only_the_sound_plays() {
        let preferences = Preferences { banners: false, ..Preferences::default() };
        assert_eq!(notification_command(false, &preferences, "t", "b").unwrap().0, "afplay");
    }

    #[test]
    fn a_silent_banner_has_no_sound_and_silence_while_looking_does_nothing() {
        let preferences = Preferences { sound: String::new(), ..Preferences::default() };
        let (_, args) = notification_command(false, &preferences, "t", "b").unwrap();
        assert!(!args[3].contains("sound name"));
        assert!(notification_command(true, &preferences, "t", "b").is_none());
        let quiet = Preferences { banners: false, ..preferences };
        assert!(notification_command(false, &quiet, "t", "b").is_none());
    }

    #[test]
    fn opens_worktrees_in_the_chosen_apps() {
        let preferences = Preferences { editor: "Cursor".into(), terminal: "Ghostty".into(), ..Preferences::default() };
        let folder = Path::new("/w/project");
        assert_eq!(open_arguments("editor", folder, &preferences), ["-a", "Cursor", "/w/project"]);
        assert_eq!(open_arguments("terminal", folder, &preferences), ["-a", "Ghostty", "/w/project"]);
        assert_eq!(open_arguments("finder", folder, &preferences), ["/w/project"]);
    }

    #[test]
    fn lists_only_installed_apps_in_order() {
        let root = temp_dir("apps");
        let other = temp_dir("apps-utilities");
        std::fs::create_dir_all(root.join("Zed.app")).unwrap();
        std::fs::create_dir_all(other.join("Cursor.app")).unwrap();
        let found = installed_apps(&["Visual Studio Code", "Cursor", "Zed"], &[root, other]);
        assert_eq!(found, ["Cursor", "Zed"]);
    }

    #[test]
    fn writes_and_removes_the_login_item() {
        let home = temp_dir("login");
        let executable = Path::new("/Applications/Vixen & Co.app/Contents/MacOS/vixen");
        set_login_item(&home, executable, true).unwrap();

        let plist = std::fs::read_to_string(login_item_path(&home)).unwrap();
        assert!(plist.contains("<string>be.vulpo.vixen</string>"));
        assert!(plist.contains("Vixen &amp; Co.app"), "escaped: {plist}");
        assert!(plist.contains("<key>RunAtLoad</key>"));

        set_login_item(&home, executable, false).unwrap();
        assert!(!login_item_path(&home).exists());
        set_login_item(&home, executable, false).unwrap();
    }
}

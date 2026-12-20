//! What the Settings page changes, turned into commands and files.

use crate::agents::AgentOptions;
use crate::config::{self, Preferences};
use crate::providers::{self, Provider};
use std::path::{Path, PathBuf};

/// A debug build has its own, so turning it on there doesn't replace the installed app's.
pub const LOGIN_ITEM_LABEL: &str = if cfg!(debug_assertions) { "be.vulpo.vixen.dev" } else { "be.vulpo.vixen" };

/// The agent launch settings these preferences ask for. `key_of` reads a provider's key.
pub fn agent_options(preferences: &Preferences, all: &[Provider], key_of: impl Fn(&str) -> Option<String>) -> AgentOptions {
    let endpoints = all
        .iter()
        .filter(|provider| provider.enabled)
        .filter_map(|provider| {
            let kind = provider.kind();
            let key = if kind.needs_key() {
                Some(key_of(&provider.id)?)
            } else if kind.takes_key() {
                key_of(&provider.id)
            } else {
                None
            };
            Some((provider.id.clone(), providers::endpoint(provider, key.as_deref())?))
        })
        .collect();
    AgentOptions {
        model: (!preferences.model.is_empty()).then(|| preferences.model.clone()),
        provider: (!providers::is_claude_code(&preferences.provider)).then(|| preferences.provider.clone()),
        permission_mode: preferences.permission_mode.clone(),
        vixen_tools: preferences.claude_code_tools == "vixen",
        sandbox: preferences.sandbox,
        worktree_when_needed: preferences.worktree_when_needed,
        effort: (!preferences.effort.is_empty()).then(|| preferences.effort.clone()),
        instructions: preferences.instructions.clone(),
        max_agents: preferences.max_agents.parse().ok().filter(|limit| *limit > 0),
        watch_pull_requests: preferences.watch_pull_requests,
        keep_awake: preferences.keep_awake,
        subagents_pick_model: preferences.subagent_model.is_empty(),
        clear_leftover_folders: preferences.clear_leftover_folders,
        code_map: preferences.code_map,
        pull_base: preferences.pull_base_branch,
        split_requests: preferences.split_requests,
        linear: key_of(config::LINEAR_ACCOUNT).map(|key| crate::agents::tickets::Linear { key, url: crate::agents::tickets::LINEAR_API.into() }),
        budget_usd: preferences.agent_budget.parse().ok().filter(|limit: &f64| *limit > 0.0),
        endpoints,
        search: (!preferences.web_search.is_empty())
            .then(|| key_of(&config::search_account(&preferences.web_search)))
            .flatten()
            .map(|key| crate::engine::Search { service: preferences.web_search.clone(), key }),
    }
}

/// A program and its arguments.
pub type Command = (&'static str, Vec<String>);

/// What to do to tell the user something happened.
#[derive(Debug, PartialEq, Default)]
pub struct Notification {
    pub banner: Option<Command>,
    /// Played one after the other.
    pub sound: Vec<Command>,
}

/// A banner (with sound) when Vixen is in the background, only the sound when the user is
/// looking. macOS banners only play system sounds, so Vixen's own play beside a silent banner.
pub fn notification(looking: bool, preferences: &Preferences, title: &str, body: &str, fun_sounds: &Path) -> Notification {
    let sound = &preferences.sound;
    let steps = || if sound.is_empty() { Vec::new() } else { sound_steps(sound, fun_sounds) };
    if looking || !preferences.banners {
        return Notification { banner: None, sound: steps() };
    }

    let fun = config::is_fun_sound(sound);
    let sound_clause = if sound.is_empty() || fun { String::new() } else { format!(" sound name \"{sound}\"") };
    // Title and body go in as arguments, never into the script text. The sound comes from a fixed list.
    let script = format!("display notification (item 2 of argv) with title (item 1 of argv) subtitle \"Vixen\"{sound_clause}");
    let banner = ("osascript", vec!["-e".into(), "on run argv".into(), "-e".into(), script, "-e".into(), "end run".into(), title.into(), body.into()]);
    Notification { banner: Some(banner), sound: if fun { steps() } else { Vec::new() } }
}

/// How to play a sound. Voices are spoken live by the Mac's own `say`, never shipped as
/// recordings: Apple's voices are licensed for use on the Mac, not for redistribution.
pub fn sound_steps(name: &str, fun_sounds: &Path) -> Vec<Command> {
    let play = |file: &str| ("afplay", vec![fun_sounds.join(format!("{file}.m4a")).display().to_string()]);
    let say = |voice: &str, rate: u32, text: &str| ("/usr/bin/say", vec!["-v".into(), voice.into(), "-r".into(), rate.to_string(), text.into()]);
    match name {
        "choo-choo" => vec![say("Ralph", 170, "All aboard!"), play("choo-choo")],
        "robot" => vec![play("robot"), say("Zarvox", 180, "Beep boop. Task complete.")],
        "good-news" => vec![say("Good News", 190, "Your agent is done!")],
        _ if config::is_fun_sound(name) => vec![play(name)],
        _ => vec![("afplay", vec![Path::new("/System/Library/Sounds").join(format!("{name}.aiff")).display().to_string()])],
    }
}

/// Run a notification: the banner at once, the sound steps in order on their own thread.
pub fn run_notification(notification: Notification) {
    if let Some((program, args)) = notification.banner {
        let _ = std::process::Command::new(program).args(args).spawn();
    }
    if !notification.sound.is_empty() {
        std::thread::spawn(move || {
            for (program, args) in notification.sound {
                // A missing voice just skips its line.
                let _ = std::process::Command::new(program).args(args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
            }
        });
    }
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
    candidates.iter().filter(|app| roots.iter().any(|root| root.join(format!("{app}.app")).exists())).map(std::string::ToString::to_string).collect()
}

pub fn application_roots(home: &Path) -> Vec<PathBuf> {
    vec![PathBuf::from("/Applications"), PathBuf::from("/System/Applications"), PathBuf::from("/System/Applications/Utilities"), home.join("Applications")]
}

/// A launchd agent that opens Vixen when the user logs in.
pub fn login_item_plist(executable: &Path) -> String {
    let escaped = executable.display().to_string().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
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
        assert_eq!(agent_options(&preferences, &[], |_| None).model, None);
        preferences.model = "sonnet".into();
        preferences.permission_mode = "default".into();
        preferences.instructions = "Use Pest.".into();
        let options = agent_options(&preferences, &[], |_| None);
        assert_eq!(options.model.as_deref(), Some("sonnet"));
        assert_eq!(options.permission_mode, "default");
        assert_eq!(options.instructions, "Use Pest.");
    }

    #[test]
    fn switched_on_providers_with_a_key_get_an_engine_endpoint() {
        let kind = |id| providers::kind(id).unwrap();
        let mut off = Provider::new("off".into(), kind("openrouter"), &[]);
        off.enabled = false;
        let all = vec![
            Provider::new("or".into(), kind("openrouter"), &[]),
            Provider::new("keyless".into(), kind("deepseek"), &[]),
            Provider::new("local".into(), kind("ollama"), &[]),
            Provider::new("oa".into(), kind("openai"), &[]),
            off,
        ];
        let preferences = Preferences { provider: "or".into(), model: "openai/gpt-5".into(), ..Preferences::default() };
        let options = agent_options(&preferences, &all, |id| (id != "keyless").then(|| "sk-test".to_string()));

        let mut ids: Vec<&String> = options.endpoints.keys().collect();
        ids.sort();
        assert_eq!(ids, ["local", "oa", "or"], "not the keyless, switched-off or Claude Code ones");
        assert_eq!(options.provider.as_deref(), Some("or"));
        assert_eq!(options.model.as_deref(), Some("openai/gpt-5"));
    }

    const FUN: &str = "/Applications/Vixen.app/Contents/Resources/sounds";

    fn notify(looking: bool, preferences: &Preferences) -> Notification {
        notification(looking, preferences, "Agent done", "Fix \"quotes\"", Path::new(FUN))
    }

    fn afplay(path: &str) -> Command {
        ("afplay", vec![path.to_string()])
    }

    #[test]
    fn notifies_with_a_banner_and_the_chosen_sound_in_the_background() {
        let preferences = Preferences { sound: "Hero".into(), ..Preferences::default() };
        let sent = notify(false, &preferences);
        let (program, args) = sent.banner.unwrap();
        assert_eq!(program, "osascript");
        assert!(args[3].contains("sound name \"Hero\""), "{args:?}");
        assert_eq!(&args[6..], ["Agent done", "Fix \"quotes\""], "title and body stay out of the script");
        assert!(!args[3].contains("quotes"));
        assert!(sent.sound.is_empty(), "the banner plays the system sound itself");
    }

    #[test]
    fn a_fun_sound_plays_beside_a_silent_banner() {
        let preferences = Preferences { sound: "ta-da".into(), ..Preferences::default() };
        let sent = notify(false, &preferences);
        assert!(!sent.banner.unwrap().1[3].contains("sound name"));
        assert_eq!(sent.sound, [afplay(&format!("{FUN}/ta-da.m4a"))]);
        assert_eq!(notify(true, &preferences), Notification { banner: None, sound: vec![afplay(&format!("{FUN}/ta-da.m4a"))] });
    }

    #[test]
    fn voices_are_spoken_live_never_played_from_a_recording() {
        let steps = sound_steps("choo-choo", Path::new(FUN));
        assert_eq!(steps[0].0, "/usr/bin/say");
        assert!(steps[0].1.contains(&"All aboard!".to_string()));
        assert_eq!(steps[1], afplay(&format!("{FUN}/choo-choo.m4a")));

        let robot = sound_steps("robot", Path::new(FUN));
        assert_eq!((robot[0].0, robot[1].0), ("afplay", "/usr/bin/say"));
        assert_eq!(sound_steps("good-news", Path::new(FUN)).len(), 1);
        assert_eq!(sound_steps("Glass", Path::new(FUN)), [afplay("/System/Library/Sounds/Glass.aiff")]);
    }

    #[test]
    fn every_fun_sound_file_it_plays_is_shipped() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("sounds");
        for (id, _) in config::FUN_SOUNDS {
            for (program, args) in sound_steps(id, &shipped) {
                if program == "afplay" {
                    assert!(Path::new(&args[0]).is_file(), "{id}: missing {}. Run scripts/make-sounds.py", args[0]);
                }
            }
        }
    }

    #[test]
    fn only_plays_the_sound_while_you_are_looking() {
        assert_eq!(notify(true, &Preferences::default()), Notification { banner: None, sound: vec![afplay("/System/Library/Sounds/Glass.aiff")] });
    }

    #[test]
    fn without_banners_only_the_sound_plays() {
        let preferences = Preferences { banners: false, ..Preferences::default() };
        let sent = notify(false, &preferences);
        assert!(sent.banner.is_none());
        assert_eq!(sent.sound.len(), 1);
    }

    #[test]
    fn a_silent_banner_has_no_sound_and_silence_while_looking_does_nothing() {
        let preferences = Preferences { sound: String::new(), ..Preferences::default() };
        let sent = notify(false, &preferences);
        assert!(!sent.banner.unwrap().1[3].contains("sound name"));
        assert_eq!(notify(true, &preferences), Notification::default());
        let quiet = Preferences { banners: false, ..preferences };
        assert_eq!(notify(false, &quiet), Notification::default());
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
        assert!(plist.contains("<string>be.vulpo.vixen.dev</string>"), "a debug build's own: {plist}");
        assert!(plist.contains("Vixen &amp; Co.app"), "escaped: {plist}");
        assert!(plist.contains("<key>RunAtLoad</key>"));

        set_login_item(&home, executable, false).unwrap();
        assert!(!login_item_path(&home).exists());
        set_login_item(&home, executable, false).unwrap();
    }
}

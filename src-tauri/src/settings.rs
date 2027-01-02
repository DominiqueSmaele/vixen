//! What the Settings page changes, turned into commands and files.

use crate::agents::writing::Writing;
use crate::agents::{AgentOptions, ModelChoice, auto_merge, setup, test_runner};
use crate::config::{self, Alert, Preferences};
use crate::providers::{self, Endpoint, Provider};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A debug build has its own, so turning it on there doesn't replace the installed app's.
pub const LOGIN_ITEM_LABEL: &str = if cfg!(debug_assertions) { "be.vulpo.vixen.dev" } else { "be.vulpo.vixen" };

/// The agent launch settings these preferences ask for. `key_of` reads a provider's key.
pub fn agent_options(preferences: &Preferences, all: &[Provider], key_of: impl Fn(&str) -> Option<String>) -> AgentOptions {
    let endpoints: HashMap<String, Endpoint> = all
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
    let models = all
        .iter()
        .filter(|provider| provider.enabled && (providers::is_builtin(&provider.id) || endpoints.contains_key(&provider.id)))
        .flat_map(|provider| provider.models.iter().map(|model| ModelChoice { provider: provider.id.clone(), model: model.clone() }))
        .collect();
    AgentOptions {
        models,
        removed_clis: providers::removed_clis(all),
        reviewer: preferences.reviewer.clone(),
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
        archive_merged: preferences.archive_merged,
        archive_merged_on_github: preferences.archive_merged_on_github,
        delete_archived_after: preferences.delete_archived_after.parse().ok().filter(|days| *days > 0),
        keep_awake: preferences.keep_awake,
        continue_after_limit: preferences.continue_after_limit,
        subagents_pick_model: preferences.subagent_model.is_empty(),
        clear_leftover_folders: preferences.clear_leftover_folders,
        code_map: preferences.code_map,
        pull_base: preferences.pull_base_branch,
        split_requests: preferences.split_requests,
        tell_conflicts: preferences.tell_conflicts,
        offer_instructions: preferences.offer_instructions,
        auto_start_dev_servers: preferences.auto_start_dev_servers,
        runtime_context: preferences.runtime_context,
        update_coding_tools: preferences.update_coding_tools,
        writing: Writing::from_settings(&preferences.writing_style, &preferences.writing_instructions, preferences.follow_pull_request_template),
        merge_method: preferences.merge_method.clone(),
        branch_prefix: preferences.branch_prefix.clone(),
        // Only a project's own settings can have picked one.
        project_model_gone: false,
        linear: key_of(config::LINEAR_ACCOUNT).map(|key| crate::agents::tickets::Linear { key, url: crate::agents::tickets::LINEAR_API.into() }),
        sentry: key_of(config::SENTRY_ACCOUNT).map(|token| crate::agents::events::Sentry { token, url: crate::agents::events::SENTRY.into() }),
        review_rounds: preferences.review_rounds.parse().unwrap_or(auto_merge::DEFAULT_ROUNDS),
        checks_at_once: preferences.checks_at_once.parse().unwrap_or(test_runner::DEFAULT_CHECKS_AT_ONCE),
        script_timeout: preferences.script_timeout.parse().map_or(setup::DEFAULT_SCRIPT_TIMEOUT, Duration::from_mins),
        budget_usd: preferences.agent_budget.parse().ok().filter(|limit: &f64| *limit > 0.0),
        total: crate::agents::spending::Limits { day: preferences.daily_limit.parse().ok(), week: preferences.weekly_limit.parse().ok() },
        compact_at: preferences.compact_at.parse().unwrap_or(crate::agents::DEFAULT_COMPACT_AT),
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
    pub sound: Vec<Play>,
}

/// A sound file to play, `after` the one before it started: they may ring together.
#[derive(Debug, PartialEq)]
pub struct Play {
    pub after: Duration,
    pub file: PathBuf,
}

/// Where macOS keeps its sounds.
const SYSTEM_SOUNDS: &str = "/System/Library/Sounds";

/// How long after the first ding the second one in Ding ding starts, like a bell on a counter.
const DING_DING_GAP: Duration = Duration::from_millis(170);

/// A banner (with sound) when Vixen is in the background, only the sound when the user is
/// looking. macOS banners only play system sounds, so Vixen's own play beside a silent banner.
pub fn notification(looking: bool, preferences: &Preferences, alert: Alert, title: &str, body: &str, vixen_sounds: &Path) -> Notification {
    let sound = preferences.sound_for(alert);
    if looking || !preferences.banners {
        return Notification { banner: None, sound: sound_files(sound, vixen_sounds) };
    }

    let vixens = config::is_vixen_sound(sound);
    let sound_clause = if sound.is_empty() || vixens { String::new() } else { format!(" sound name \"{sound}\"") };
    // Title and body go in as arguments, never into the script text, and after `--`: a title that
    // starts with -e, as a mail's subject may, would be run as script too. The sound comes from a fixed list.
    let script = format!("display notification (item 2 of argv) with title (item 1 of argv) subtitle \"Vixen\"{sound_clause}");
    let banner = ("osascript", vec!["-e".into(), "on run argv".into(), "-e".into(), script, "-e".into(), "end run".into(), "--".into(), title.into(), body.into()]);
    Notification { banner: Some(banner), sound: if vixens { sound_files(sound, vixen_sounds) } else { Vec::new() } }
}

/// The files a sound plays. Ding ding plays macOS's own Glass twice, so Vixen never ships a copy
/// of Apple's sound.
pub fn sound_files(name: &str, vixen_sounds: &Path) -> Vec<Play> {
    let now = |file: PathBuf| Play { after: Duration::ZERO, file };
    let system = |name: &str| Path::new(SYSTEM_SOUNDS).join(format!("{name}.aiff"));
    match name {
        "" => Vec::new(),
        "ding-ding" => vec![now(system("Glass")), Play { after: DING_DING_GAP, file: system("Glass") }],
        _ if config::is_vixen_sound(name) => vec![now(vixen_sounds.join(format!("{name}.m4a")))],
        _ => vec![now(system(name))],
    }
}

/// Run a notification: the banner at once, the sound on its own thread.
pub fn run_notification(notification: Notification) {
    if let Some((program, args)) = notification.banner
        && let Ok(child) = std::process::Command::new(program).args(args).spawn()
    {
        crate::process::reap_when_done(child);
    }
    if !notification.sound.is_empty() {
        std::thread::spawn(move || {
            let mut playing = Vec::new();
            for play in notification.sound {
                std::thread::sleep(play.after);
                playing.extend(std::process::Command::new("afplay").arg(&play.file).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn());
            }
            // Wait for each, so none is left behind as a zombie process.
            for mut child in playing {
                let _ = child.wait();
            }
        });
    }
}

/// How to tell a terminal its folder, for those that don't start in one `open` hands them:
/// Alacritty takes no folders at all, `WezTerm` runs what it's handed as a script, and what kitty
/// does with one is up to the user's own settings.
fn folder_arguments(terminal: &str) -> Option<&'static [&'static str]> {
    match terminal {
        "kitty" => Some(&["--directory"]),
        "WezTerm" => Some(&["start", "--cwd"]),
        "Alacritty" => Some(&["--working-directory"]),
        _ => None,
    }
}

/// Arguments for `open` that show a worktree in the chosen editor, terminal or Finder.
pub fn open_arguments(target: &str, folder: &Path, preferences: &Preferences) -> Vec<String> {
    if target == "terminal"
        && let Some(arguments) = folder_arguments(&preferences.terminal)
    {
        // As a new instance: one that runs already never sees the arguments.
        let mut open = vec!["-n".to_string(), "-a".into(), preferences.terminal.clone(), "--args".into()];
        open.extend(arguments.iter().map(ToString::to_string));
        open.push(folder.display().to_string());
        return open;
    }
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

/// What the login item runs. The installed app is opened by its bundle id, `installed_id`, so
/// the item keeps working after the app moves, and never points into the temporary copy macOS
/// runs an app from before it's moved out of Downloads. A debug build has no id of its own
/// that macOS knows, so it runs its executable.
pub fn login_item_program(executable: &Path, installed_id: Option<&str>) -> Vec<String> {
    match installed_id {
        Some(id) => vec!["/usr/bin/open".into(), "-b".into(), id.into()],
        None => vec![executable.display().to_string()],
    }
}

/// A launchd agent that runs `program` when the user logs in.
pub fn login_item_plist(program: &[String]) -> String {
    let arguments: String =
        program.iter().map(|argument| format!("        <string>{}</string>\n", argument.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))).collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LOGIN_ITEM_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
{arguments}    </array>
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

/// Turn the login item on, running `program`, or off.
pub fn set_login_item(home: &Path, program: &[String], enabled: bool) -> Result<(), String> {
    let path = login_item_path(home);
    if enabled {
        let folder = home.join("Library").join("LaunchAgents");
        std::fs::create_dir_all(&folder).map_err(|e| format!("Vixen couldn't make {}: {e}", folder.display()))?;
        crate::agents::write_atomically(&path, &login_item_plist(program))
    } else if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("Vixen couldn't remove {}: {e}", path.display()))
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
    fn the_branch_prefix_reaches_the_agents_an_empty_one_too() {
        let mut preferences = Preferences::default();
        assert_eq!(agent_options(&preferences, &[], |_| None).branch_prefix, "vixen/");
        preferences.branch_prefix = String::new();
        assert_eq!(agent_options(&preferences, &[], |_| None).branch_prefix, "");
    }

    #[test]
    fn how_pull_requests_merge_reaches_the_agents() {
        let mut preferences = Preferences::default();
        assert_eq!(agent_options(&preferences, &[], |_| None).merge_method, "automatic");
        preferences.merge_method = "squash".into();
        assert_eq!(agent_options(&preferences, &[], |_| None).merge_method, "squash");
    }

    #[test]
    fn the_writing_style_reaches_the_agents() {
        use crate::agents::writing::Style;
        let mut preferences = Preferences::default();
        assert_eq!(agent_options(&preferences, &[], |_| None).writing, Writing { style: Style::Repository, follow_template: true });
        preferences.writing_style = "own".into();
        preferences.writing_instructions = "Start with the ticket.".into();
        preferences.follow_pull_request_template = false;
        assert_eq!(agent_options(&preferences, &[], |_| None).writing, Writing { style: Style::Own("Start with the ticket.".into()), follow_template: false });
    }

    #[test]
    fn runtime_context_reaches_the_agents_only_once_switched_on() {
        let mut preferences = Preferences::default();
        assert!(!agent_options(&preferences, &[], |_| None).runtime_context);
        preferences.runtime_context = true;
        assert!(agent_options(&preferences, &[], |_| None).runtime_context);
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

        let mut offering: Vec<&str> = options.models.iter().map(|choice| choice.provider.as_str()).collect();
        offering.dedup();
        assert_eq!(offering, ["or", "oa"], "models only of providers that can run an agent; Ollama has none on yet");
    }

    const VIXENS: &str = "/Applications/Vixen.app/Contents/Resources/sounds";

    fn notify(looking: bool, preferences: &Preferences) -> Notification {
        notification(looking, preferences, Alert::Finished, "Agent done", "Fix \"quotes\"", Path::new(VIXENS))
    }

    fn now(file: &str) -> Play {
        Play { after: Duration::ZERO, file: file.into() }
    }

    const GLASS: &str = "/System/Library/Sounds/Glass.aiff";

    #[test]
    fn notifies_with_a_banner_and_the_chosen_sound_in_the_background() {
        let preferences = Preferences { sound: "Hero".into(), ..Preferences::default() };
        let sent = notify(false, &preferences);
        let (program, args) = sent.banner.unwrap();
        assert_eq!(program, "osascript");
        assert!(args[3].contains("sound name \"Hero\""), "{args:?}");
        assert_eq!(&args[6..], ["--", "Agent done", "Fix \"quotes\""], "title and body stay out of the script");
        assert!(!args[3].contains("quotes"));
        assert!(sent.sound.is_empty(), "the banner plays the system sound itself");
    }

    #[test]
    fn a_title_that_looks_like_an_option_is_shown_never_run() {
        let title = "-ereturn \"ran\"";
        let (program, mut args) = notification(false, &Preferences::default(), Alert::Finished, title, "-l", Path::new(VIXENS)).banner.unwrap();
        // The same arguments, with a script that answers with the title and body instead of showing them.
        args[3] = "return (item 1 of argv) & \"|\" & (item 2 of argv)".into();
        let output = std::process::Command::new(program).args(args).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim_end(), format!("{title}|-l"), "{}", String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    fn a_vixen_sound_plays_beside_a_silent_banner() {
        let preferences = Preferences { sound: "marimba".into(), ..Preferences::default() };
        let sent = notify(false, &preferences);
        assert!(!sent.banner.unwrap().1[3].contains("sound name"));
        assert_eq!(sent.sound, [now(&format!("{VIXENS}/marimba.m4a"))]);
        assert_eq!(notify(true, &preferences), Notification { banner: None, sound: vec![now(&format!("{VIXENS}/marimba.m4a"))] });
    }

    #[test]
    fn finishing_and_needing_you_each_play_their_own_sound() {
        let preferences = Preferences { sound: "Hero".into(), needs_you_sound: "Submarine".into(), ..Preferences::default() };
        let needs_you = notification(false, &preferences, Alert::NeedsPermission, "Agent needs you", "Allow Bash?", Path::new(VIXENS));
        assert!(needs_you.banner.unwrap().1[3].contains("sound name \"Submarine\""));
        let finished = notification(true, &preferences, Alert::Finished, "Agent done", "", Path::new(VIXENS));
        assert_eq!(finished.sound, [now("/System/Library/Sounds/Hero.aiff")]);
    }

    #[test]
    fn a_pull_request_merged_on_github_shows_a_banner_without_a_sound() {
        for sound in ["Hero", "marimba"] {
            let preferences = Preferences { sound: sound.into(), ..Preferences::default() };
            let sent = |looking| notification(looking, &preferences, Alert::MergedOnGitHub, "Agent", "Its pull request was merged.", Path::new(VIXENS));
            let background = sent(false);
            assert!(!background.banner.unwrap().1[3].contains("sound name") && background.sound.is_empty());
            assert_eq!(sent(true), Notification { banner: None, sound: vec![] });
        }
    }

    #[test]
    fn ding_ding_rings_macos_glass_twice_close_together() {
        let preferences = Preferences::default();
        let sent = notification(false, &preferences, Alert::NeedsPermission, "Agent needs you", "Allow Bash?", Path::new(VIXENS));
        assert!(!sent.banner.unwrap().1[3].contains("sound name"), "the banner can't ring twice, so Vixen does");
        assert_eq!(sent.sound, [now(GLASS), Play { after: DING_DING_GAP, file: GLASS.into() }]);
        assert!(DING_DING_GAP < Duration::from_millis(300), "the second starts while the first rings");
    }

    #[test]
    fn every_sound_on_offer_has_its_files() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("sounds");
        let all = config::VIXEN_SOUNDS.iter().chain(config::SOUNDS).map(|(id, _)| *id);
        for id in all {
            for play in sound_files(id, &shipped) {
                assert!(play.file.is_file(), "{id}: missing {}. Run scripts/make-sounds.py", play.file.display());
            }
        }
    }

    #[test]
    fn plays_only_the_files_vixen_offers() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("sounds");
        let files: std::collections::BTreeSet<String> = std::fs::read_dir(&shipped).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        let offered: std::collections::BTreeSet<String> = config::VIXEN_SOUNDS.iter().filter(|(id, _)| *id != "ding-ding").map(|(id, _)| format!("{id}.m4a")).collect();
        assert_eq!(files, offered, "no sound is shipped that Settings doesn't offer");
    }

    #[test]
    fn only_plays_the_sound_while_you_are_looking() {
        assert_eq!(notify(true, &Preferences::default()), Notification { banner: None, sound: vec![now(GLASS)] });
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
    fn terminals_that_dont_open_a_folder_they_are_handed_are_told_where_to_start() {
        let folder = Path::new("/w/my project");
        let opened = |terminal: &str| open_arguments("terminal", folder, &Preferences { terminal: terminal.into(), ..Preferences::default() });
        assert_eq!(opened("kitty"), ["-n", "-a", "kitty", "--args", "--directory", "/w/my project"]);
        assert_eq!(opened("WezTerm"), ["-n", "-a", "WezTerm", "--args", "start", "--cwd", "/w/my project"]);
        assert_eq!(opened("Alacritty"), ["-n", "-a", "Alacritty", "--args", "--working-directory", "/w/my project"]);
        for terminal in ["Terminal", "iTerm", "Warp", "Ghostty"] {
            assert_eq!(opened(terminal), ["-a", terminal, "/w/my project"], "as before");
        }
        let in_editor = Preferences { terminal: "kitty".into(), ..Preferences::default() };
        assert_eq!(open_arguments("editor", folder, &in_editor), ["-a", "Visual Studio Code", "/w/my project"]);
    }

    #[test]
    fn the_limits_picked_reach_the_agents_and_the_defaults_are_what_vixen_always_did() {
        let options = agent_options(&Preferences::default(), &[], |_| None);
        assert_eq!((options.review_rounds, options.checks_at_once, options.script_timeout, options.budget_usd), (3, 2, Duration::from_mins(15), None));
        let picked = Preferences { review_rounds: "5".into(), checks_at_once: "1".into(), script_timeout: "60".into(), agent_budget: "7.50".into(), ..Preferences::default() };
        let options = agent_options(&picked, &[], |_| None);
        assert_eq!((options.review_rounds, options.checks_at_once, options.script_timeout, options.budget_usd), (5, 1, Duration::from_hours(1), Some(7.5)));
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
        let program = login_item_program(Path::new("/Applications/Vixen & Co.app/Contents/MacOS/vixen"), None);
        set_login_item(&home, &program, true).unwrap();

        let plist = std::fs::read_to_string(login_item_path(&home)).unwrap();
        assert!(plist.contains("<string>be.vulpo.vixen.dev</string>"), "a debug build's own: {plist}");
        assert!(plist.contains("<string>/Applications/Vixen &amp; Co.app/Contents/MacOS/vixen</string>"), "escaped: {plist}");
        assert!(plist.contains("<key>RunAtLoad</key>"));

        set_login_item(&home, &program, false).unwrap();
        assert!(!login_item_path(&home).exists());
        set_login_item(&home, &program, false).unwrap();
    }

    #[test]
    fn the_installed_app_opens_at_login_by_its_id_wherever_it_was_started_from() {
        let translocated = Path::new("/private/var/folders/x/AppTranslocation/1234/d/Vixen.app/Contents/MacOS/vixen");
        let program = login_item_program(translocated, Some("be.vulpo.vixen"));
        assert_eq!(program, ["/usr/bin/open", "-b", "be.vulpo.vixen"]);
        let plist = login_item_plist(&program);
        assert!(plist.contains("<array>\n        <string>/usr/bin/open</string>\n        <string>-b</string>\n        <string>be.vulpo.vixen</string>\n    </array>"), "{plist}");
        assert!(!plist.contains("AppTranslocation"));
    }
}

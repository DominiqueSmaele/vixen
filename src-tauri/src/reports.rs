//! Error reports: panics in Vixen and errors in its window go to Vixen's Sentry project, so
//! the people making Vixen hear about problems on other people's Macs. Only release builds
//! send anything, and only while “Error reports” is on in Settings.
//! Every report is scrubbed before it leaves: no home folder, keys, computer name or user.

use sentry::protocol::{Event, Exception, Frame, Level, Stacktrace};
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// Vixen's Sentry project. Not a secret: every copy of the app carries it.
const SENTRY_DSN: &str = "https://fefee478764924a9dd42982bf2955928@o4512616231272448.ingest.de.sentry.io/4512616286126160";

/// Where this build sends reports: `VIXEN_SENTRY_DSN` when it was set for the build, otherwise
/// Vixen's project in release builds and nowhere in development, so `cargo tauri dev` stays quiet.
const DSN: Option<&str> = match option_env!("VIXEN_SENTRY_DSN") {
    Some(dsn) => Some(dsn),
    None if cfg!(debug_assertions) => None,
    None => Some(SENTRY_DSN),
};

/// The most reports one run of Vixen sends, so an error in a loop can't flood the project.
const MOST_REPORTS: usize = 50;

/// How long a panic waits for its report to leave before Vixen goes on, perhaps to quit.
const PANIC_FLUSH: Duration = Duration::from_secs(2);

/// Keys of the services Vixen talks to start with these.
const KEY_PREFIXES: &[&str] = &[
    "sk-",
    "gsk_",
    "xai-",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "lin_api_",
    "tvly-",
    "AIza",
    "BSA",
    "xoxb-",
    "xoxp-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "rk_test_",
    "whsec_",
];

/// A key prefix is followed by at least this many characters.
const KEY_TAIL: usize = 16;

/// In an error message, a run of letters and digits this long is taken for a key.
const LONG_RUN: usize = 32;

/// Whether the user lets Vixen send reports. It follows the Settings toggle.
static SENDING: AtomicBool = AtomicBool::new(false);

/// Reports sent in this run.
static SENT: AtomicUsize = AtomicUsize::new(0);

/// Start reporting, if this build has somewhere to send reports. Nothing is sent until
/// `set_sending(true)`. Keep the guard for the app's whole life: dropping it sends what's queued.
pub fn start() -> Option<sentry::ClientInitGuard> {
    DSN.filter(|dsn| !dsn.trim().is_empty()).map(start_with)
}

fn start_with(dsn: &str) -> sentry::ClientInitGuard {
    let home = std::env::var("HOME").unwrap_or_default();
    let guard = sentry::init((dsn, options(home)));
    // A panic on the main thread can take the app down before the report leaves.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        if let Some(client) = sentry::Hub::main().client() {
            client.flush(Some(PANIC_FLUSH));
        }
    }));
    guard
}

/// Turn sending on or off, as the Settings toggle says.
pub fn set_sending(on: bool) {
    SENDING.store(on, Ordering::Relaxed);
}

/// The client settings: no personal data, and every event scrubbed by `scrubbed`.
fn options(home: String) -> sentry::ClientOptions {
    let mut options = sentry::ClientOptions::default();
    options.release = sentry::release_name!();
    options.environment = Some(Cow::Borrowed(if cfg!(debug_assertions) { "development" } else { "production" }));
    options.send_default_pii = false;
    options.max_breadcrumbs = 0;
    options.before_send = Some(Arc::new(move |event| scrubbed(event, &home)));
    options
}

/// The event as it may leave this Mac, or `None` when it may not leave at all.
fn scrubbed(mut event: Event<'static>, home: &str) -> Option<Event<'static>> {
    if !SENDING.load(Ordering::Relaxed) || SENT.fetch_add(1, Ordering::Relaxed) >= MOST_REPORTS {
        return None;
    }
    event.server_name = None;
    event.user = None;
    event.request = None;
    // Every string, in fields there are now and in ones a later SDK adds.
    let mut value = serde_json::to_value(&event).ok()?;
    scrub_value(&mut value, home, false);
    serde_json::from_value(value).ok()
}

fn scrub_value(value: &mut Value, home: &str, is_message: bool) {
    match value {
        Value::String(text) => *text = scrub_text(text, home, is_message),
        Value::Array(items) => items.iter_mut().for_each(|item| scrub_value(item, home, is_message)),
        Value::Object(fields) => {
            for (name, field) in fields.iter_mut() {
                scrub_value(field, home, matches!(name.as_str(), "value" | "message" | "formatted"));
            }
        }
        _ => {}
    }
}

/// `text` with the home folder shown as `~`, keys as `[key]`, the user name and password in an
/// address as `[credentials]` and mail addresses as `[email]`. In a message, any long run of
/// letters and digits counts as a key too; elsewhere, such as in debug ids, it's kept.
fn scrub_text(text: &str, home: &str, is_message: bool) -> String {
    let text = if home.len() > 1 { text.replace(home, "~") } else { text.to_string() };
    scrub_keys(&scrub_emails(&scrub_credentials(&text)), is_message)
}

/// `text` without keys that look like one, and without user names and passwords in addresses.
pub(crate) fn hide_keys(text: &str) -> String {
    scrub_keys(&scrub_credentials(text), false)
}

fn scrub_keys(text: &str, is_message: bool) -> String {
    let mut scrubbed = String::with_capacity(text.len());
    let mut run = String::new();
    let mut after_bearer = false;
    let flush = |run: &mut String, scrubbed: &mut String, after_bearer: &mut bool| {
        if !run.is_empty() {
            let is_key = (*after_bearer && run.len() >= KEY_TAIL) || looks_like_key(run, is_message);
            *after_bearer = run == "Bearer";
            scrubbed.push_str(if is_key { "[key]" } else { run });
            run.clear();
        }
    };
    for character in text.chars() {
        if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
            run.push(character);
        } else {
            flush(&mut run, &mut scrubbed, &mut after_bearer);
            if character != ' ' {
                after_bearer = false;
            }
            scrubbed.push(character);
        }
    }
    flush(&mut run, &mut scrubbed, &mut after_bearer);
    scrubbed
}

/// Whether `text` looks like it holds a key, or an address with a user name and password in it.
pub fn holds_key(text: &str) -> bool {
    let scrubbed = scrub_text(text, "", true);
    ["[key]", "[credentials]"].iter().any(|mark| scrubbed.matches(mark).count() > text.matches(mark).count())
}

/// `text` with what comes between `scheme://` and `@` in an address, such as the user name
/// and password in `postgres://root:secret@127.0.0.1`, as `[credentials]`.
fn scrub_credentials(text: &str) -> String {
    let mut scrubbed = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(scheme_end) = rest.find("://") {
        let (before, after) = rest.split_at(scheme_end + 3);
        scrubbed.push_str(before);
        let host_end = after.find(|c: char| matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>') || c.is_whitespace()).unwrap_or(after.len());
        match after[..host_end].rfind('@') {
            Some(at) => {
                scrubbed.push_str("[credentials]");
                rest = &after[at..];
            }
            None => rest = after,
        }
    }
    scrubbed.push_str(rest);
    scrubbed
}

/// `text` with mail addresses as `[email]`. A name ending in a version, such as
/// `serde@1.0.0`, isn't one: the domain must end in letters.
fn scrub_emails(text: &str) -> String {
    let bytes = text.as_bytes();
    let is_local = |byte: u8| byte.is_ascii_alphanumeric() || b"._%+-".contains(&byte);
    let is_domain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-';
    let mut scrubbed = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in text.match_indices('@') {
        let start = (0..at).rev().take_while(|index| is_local(bytes[*index])).last().unwrap_or(at);
        let end = (at + 1..bytes.len()).take_while(|index| is_domain(bytes[*index])).last().map_or(at + 1, |last| last + 1);
        // A full stop after an address ends the sentence, not the address.
        let domain = text[at + 1..end].trim_end_matches('.');
        let top_level = domain.rsplit('.').next().unwrap_or_default();
        let is_address = start < at && start >= copied && domain.contains('.') && top_level.len() >= 2 && top_level.bytes().all(|byte| byte.is_ascii_alphabetic());
        if is_address {
            scrubbed.push_str(&text[copied..start]);
            scrubbed.push_str("[email]");
            copied = at + 1 + domain.len();
        }
    }
    scrubbed.push_str(&text[copied..]);
    scrubbed
}

fn looks_like_key(run: &str, is_message: bool) -> bool {
    if KEY_PREFIXES.iter().any(|prefix| run.starts_with(prefix) && run.len() >= prefix.len() + KEY_TAIL) {
        return true;
    }
    is_message && run.len() >= LONG_RUN && !is_uuid(run) && run.chars().any(|c| c.is_ascii_digit()) && run.chars().any(|c| c.is_ascii_alphabetic())
}

/// Agent and mail ids are UUIDs: worth keeping, and never secret.
fn is_uuid(run: &str) -> bool {
    let groups: Vec<&str> = run.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12]) && groups.iter().all(|group| group.chars().all(|c| c.is_ascii_hexdigit()))
}

/// An error thrown in Vixen's window, as `ui/errors-logic.ts` reads it.
#[derive(Debug, Deserialize)]
pub struct WindowError {
    pub name: String,
    pub message: String,
    /// Innermost call first, as JavaScript lists them.
    #[serde(default)]
    pub frames: Vec<WindowFrame>,
}

#[derive(Debug, Deserialize)]
pub struct WindowFrame {
    #[serde(default)]
    pub function: String,
    pub file: String,
    pub line: u64,
    #[serde(default)]
    pub column: u64,
}

/// Report an error thrown in Vixen's window.
pub fn window_error(error: &WindowError) {
    // Sentry lists frames outermost first.
    let frames: Vec<Frame> = error
        .frames
        .iter()
        .rev()
        .map(|frame| Frame {
            function: (!frame.function.is_empty()).then(|| frame.function.clone()),
            abs_path: Some(frame.file.clone()),
            lineno: Some(frame.line),
            colno: (frame.column > 0).then_some(frame.column),
            in_app: Some(true),
            ..Default::default()
        })
        .collect();
    let exception = Exception {
        ty: if error.name.is_empty() { "Error".into() } else { error.name.clone() },
        value: Some(error.message.clone()),
        stacktrace: (!frames.is_empty()).then(|| Stacktrace { frames, ..Default::default() }),
        ..Default::default()
    };
    sentry::capture_event(Event {
        exception: vec![exception].into(),
        level: Level::Error,
        platform: "javascript".into(),
        tags: [("part".to_string(), "window".to_string())].into(),
        ..Default::default()
    });
}

/// Report an error that isn't the user's to fix, such as a server that wouldn't start.
pub fn error(what: &str, error: &str) {
    sentry::capture_message(&format!("{what}: {error}"), Level::Error);
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/someone";

    fn captured(report: impl FnOnce()) -> Vec<Event<'static>> {
        set_sending(true);
        sentry::test::with_captured_events_options(report, options(HOME.into()))
    }

    #[test]
    fn home_folders_and_keys_are_left_out_of_reports() {
        let message = "Couldn't read /Users/someone/Code/shop/.env with sk-ant-api03-abcdefghijklmnopqrstuvwxyz and Bearer abcdefghijklmnopqrst";
        let events = captured(|| error("Vixen's hub couldn't start", message));
        let sent = events[0].message.clone().unwrap();
        assert_eq!(sent, "Vixen's hub couldn't start: Couldn't read ~/Code/shop/.env with [key] and Bearer [key]");
    }

    #[test]
    fn long_runs_count_as_keys_only_in_messages() {
        let key = "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8";
        assert_eq!(scrub_text(&format!("token={key}."), HOME, true), "token=[key].");
        assert_eq!(scrub_text(key, HOME, false), key, "a debug id stays as it is");
        let id = "123e4567-e89b-12d3-a456-426614174000";
        assert_eq!(scrub_text(&format!("No agent {id}."), HOME, true), format!("No agent {id}."), "an agent's id isn't a key");
        assert_eq!(scrub_text("Bearer  short", HOME, true), "Bearer  short", "a short word after Bearer is kept");
    }

    #[test]
    fn mail_addresses_and_passwords_in_addresses_are_left_out_of_reports() {
        let scrub = |text: &str| scrub_text(text, HOME, true);
        assert_eq!(scrub("Couldn't send to ann.peeters+shop@example.co.uk."), "Couldn't send to [email].");
        assert_eq!(scrub("git clone https://ann:hunter2@github.com/shop.git failed"), "git clone https://[credentials]@github.com/shop.git failed");
        assert_eq!(scrub("No database at postgres://root@127.0.0.1:5432/shop"), "No database at postgres://[credentials]@127.0.0.1:5432/shop");
        assert_eq!(scrub("Couldn't reach http://127.0.0.1:8101/login?next=/a@b"), "Couldn't reach http://127.0.0.1:8101/login?next=/a@b", "an @ after the host is no password");
        assert_eq!(scrub("serde@1.0.0 and render@tauri://localhost/app.js"), "serde@1.0.0 and render@tauri://localhost/app.js", "versions and stack frames stay");
        assert_eq!(scrub("Ünïcode bob@shop.test, then «x@y.be»"), "Ünïcode [email], then «[email]»");
    }

    #[test]
    fn reports_never_name_the_computer_or_the_user() {
        let events = captured(|| {
            sentry::configure_scope(|scope| scope.set_user(Some(sentry::User { username: Some("someone".into()), ..Default::default() })));
            sentry::capture_event(Event { server_name: Some("Someones-MacBook".into()), message: Some("boom".into()), ..Default::default() });
        });
        assert_eq!(events[0].server_name, None);
        assert_eq!(events[0].user, None);
    }

    #[test]
    fn nothing_is_sent_while_error_reports_are_off() {
        set_sending(false);
        let events = sentry::test::with_captured_events_options(|| error("Something", "went wrong."), options(HOME.into()));
        assert!(events.is_empty());
    }

    #[test]
    fn one_run_sends_at_most_fifty_reports() {
        let events = captured(|| (0..MOST_REPORTS + 10).for_each(|n| error("Loop", &n.to_string())));
        assert_eq!(events.len(), MOST_REPORTS);
    }

    #[test]
    fn a_window_error_arrives_with_its_frames_outermost_first() {
        let error: WindowError = serde_json::from_value(serde_json::json!({
            "name": "TypeError",
            "message": "undefined is not an object (evaluating 'agent.title')",
            "frames": [
                { "function": "renderTitle", "file": "tauri://localhost/assets/index.js", "line": 120, "column": 9 },
                { "function": "", "file": "tauri://localhost/assets/index.js", "line": 40, "column": 0 },
            ],
        }))
        .unwrap();
        let events = captured(|| window_error(&error));
        let exception = &events[0].exception.values[0];
        assert_eq!(exception.ty, "TypeError");
        assert_eq!(exception.value.as_deref(), Some("undefined is not an object (evaluating 'agent.title')"));
        let frames = &exception.stacktrace.as_ref().unwrap().frames;
        assert_eq!(frames[0].lineno, Some(40));
        assert_eq!(frames[0].function, None);
        assert_eq!(frames[0].colno, None);
        assert_eq!(frames[1].function.as_deref(), Some("renderTitle"));
        assert_eq!(events[0].platform, "javascript");
        assert_eq!(events[0].tags.get("part").map(String::as_str), Some("window"));
    }

    #[test]
    fn development_builds_send_no_reports() {
        if option_env!("VIXEN_SENTRY_DSN").is_none() {
            assert_eq!(DSN, None, "cargo tauri dev and the tests report nothing");
        }
    }

    /// Sends one report to Vixen's project, as a release build would: `npm run test:sentry`.
    #[test]
    #[ignore = "sends a report to Sentry"]
    fn real_sentry_receives_a_scrubbed_report() {
        let _guard = start_with(DSN.unwrap_or(SENTRY_DSN));
        set_sending(true);
        let home = std::env::var("HOME").unwrap();
        error("Test report from real_sentry_receives_a_scrubbed_report", &format!("Couldn't read {home}/.vixen/x with sk-ant-api03-abcdefghijklmnopqrstuvwxyz."));
        let client = sentry::Hub::main().client().unwrap();
        assert!(client.flush(Some(Duration::from_secs(10))), "the report left within 10 seconds");
    }

    #[test]
    fn a_panic_is_reported_with_its_message() {
        set_sending(true);
        let mut with_panics = options(HOME.into());
        with_panics.integrations.push(Arc::new(sentry::integrations::panic::PanicIntegration::new()));
        let events = sentry::test::with_captured_events_options(
            || {
                let hook = std::panic::take_hook();
                std::panic::set_hook(Box::new(sentry::integrations::panic::panic_handler));
                let _ = std::panic::catch_unwind(|| panic!("Lost the worktree at /Users/someone/.vixen/worktrees/a"));
                std::panic::set_hook(hook);
            },
            with_panics,
        );
        let exception = &events[0].exception.values[0];
        assert_eq!(exception.value.as_deref(), Some("Lost the worktree at ~/.vixen/worktrees/a"));
    }
}

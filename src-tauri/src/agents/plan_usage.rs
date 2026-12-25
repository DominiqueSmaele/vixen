//! What's known of the Claude and Codex plans' session and weekly limits. Vixen never asks for
//! it: Claude Code and Codex report it during a turn, and the last report of each account is
//! kept for the usage card, the menu bar and Settings.
//!
//! What always holds:
//! - One report is taken at a time, so what's saved and what's announced end on the same one.
//! - A report on a window that is over never replaces one that still runs.
//! - A Claude account that turns out to be signed out keeps no usage, unless a report came meanwhile.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::json;

use super::stream::{Usage, Window};
use super::{AgentManager, limits, write_atomically_or_log};

/// Where the default Claude account's usage is kept in the data folder.
pub(super) const CLAUDE_FILE: &str = "usage.json";
/// Where Codex's usage is kept in the data folder.
pub(super) const CODEX_FILE: &str = "codex-usage.json";

/// Seconds within which the same numbers reported again aren't news: Claude Code repeats them
/// all through a turn.
const SAME_REPORT: i64 = 60;

/// One plan's usage, as last reported, and the file it's saved in.
pub(super) struct PlanUsage {
    known: Mutex<Option<Usage>>,
    /// Held while a report is taken, saved and announced, so the last one is the latest. Taken
    /// before `known`, and never by what hears the announcement.
    saving: Mutex<()>,
    file: PathBuf,
}

impl PlanUsage {
    pub(super) fn load(file: PathBuf) -> Self {
        Self { known: Mutex::new(crate::config::read_or_set_aside(&file)), saving: Mutex::default(), file }
    }

    fn known(&self) -> Option<Usage> {
        self.known.lock().unwrap().clone()
    }

    /// Take a report, and `announce` what's known after it when that's news.
    fn take(&self, report: Usage, announce: impl FnOnce(&Usage)) {
        let _saving = self.saving.lock().unwrap();
        let known = self.known();
        let usage = after(known.as_ref(), report, limits::now());
        if known.as_ref() == Some(&usage) {
            return;
        }
        *self.known.lock().unwrap() = Some(usage.clone());
        if let Ok(json) = serde_json::to_string(&usage) {
            write_atomically_or_log(&self.file, &json);
        }
        announce(&usage);
    }

    /// Forget the usage if it's still `seen`, and `announce` that.
    fn forget(&self, seen: &Usage, announce: impl FnOnce()) {
        let _saving = self.saving.lock().unwrap();
        if self.known().as_ref() != Some(seen) {
            return;
        }
        *self.known.lock().unwrap() = None;
        if let Err(error) = std::fs::remove_file(&self.file)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Vixen couldn't forget the usage of a signed-out account: {error}");
        }
        announce();
    }
}

/// What's known after `report` came in at `now`: a window it leaves out keeps its last known value.
pub(super) fn after(known: Option<&Usage>, report: Usage, now: i64) -> Usage {
    Usage {
        session: window_after(known.and_then(|usage| usage.session.as_ref()), report.session, now),
        weekly: window_after(known.and_then(|usage| usage.weekly.as_ref()), report.weekly, now),
    }
}

fn window_after(known: Option<&Window>, report: Option<Window>, now: i64) -> Option<Window> {
    let Some(report) = report else { return known.cloned() };
    let report = Window { reported_at: Some(now), ..report };
    if let Some(known) = known {
        let is_late = report.resets_at <= now && known.resets_at > report.resets_at;
        let is_same = Window { reported_at: known.reported_at, ..report.clone() } == *known;
        let is_fresh = known.reported_at.is_some_and(|at| (now - at).abs() < SAME_REPORT);
        if is_late || (is_same && is_fresh) {
            return Some(known.clone());
        }
    }
    Some(report)
}

impl AgentManager {
    /// The default Claude account's usage, as last reported. None until an agent has run on
    /// Claude Code's sign-in.
    pub fn usage(&self) -> Option<Usage> {
        self.usage.known()
    }

    /// The Codex plan's usage, as last reported. None until an agent has run on one.
    pub fn codex_usage(&self) -> Option<Usage> {
        self.codex_usage.known()
    }

    /// Take a usage report of the default Claude account.
    pub(super) fn take_usage(&self, report: Usage) {
        self.usage.take(report, |usage| self.host.emit("usage-changed", json!(usage)));
    }

    /// Take a usage report of Codex.
    pub(super) fn take_codex_usage(&self, report: Usage) {
        self.codex_usage.take(report, |usage| self.host.emit("codex-usage-changed", json!(usage)));
    }

    /// The usage of `account`; None is the default one.
    pub(super) fn usage_of(&self, account: Option<&str>) -> Option<Usage> {
        account.map_or_else(|| self.usage(), |id| self.accounts.usage(id))
    }

    /// `account` turned out to be signed out: forget its usage, if that's still `seen`, what was
    /// known before Claude Code was asked. A report that came meanwhile is newer than its answer.
    pub(super) fn forget_usage(&self, account: Option<&str>, seen: Option<&Usage>) {
        let Some(seen) = seen else { return };
        if let Some(id) = account {
            if self.accounts.forget_usage(id, seen) {
                self.emit_accounts();
            }
            return;
        }
        self.usage.forget(seen, || self.host.emit("usage-changed", json!(null)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_325_445;

    fn window(utilization: f64, resets_at: i64, reported_at: Option<i64>) -> Window {
        Window { utilization, resets_at, status: "allowed".into(), reported_at }
    }

    #[test]
    fn a_report_is_dated_and_keeps_the_window_it_leaves_out() {
        let known = Usage { session: Some(window(0.2, NOW + 60, Some(NOW - 900))), weekly: Some(window(0.5, NOW + 900, Some(NOW - 900))) };
        let report = Usage { session: Some(window(0.3, NOW + 60, None)), weekly: None };
        assert_eq!(after(Some(&known), report, NOW), Usage { session: Some(window(0.3, NOW + 60, Some(NOW))), weekly: known.weekly });
    }

    #[test]
    fn a_late_report_on_a_window_that_is_over_never_replaces_the_one_that_runs() {
        let running = window(0.1, NOW + 600, Some(NOW - 5));
        assert_eq!(window_after(Some(&running), Some(window(1.0, NOW - 1, None)), NOW), Some(running.clone()));
        // Signed in to another account, whose window ends sooner: that one runs too, so it counts.
        assert_eq!(window_after(Some(&running), Some(window(0.7, NOW + 60, None)), NOW), Some(window(0.7, NOW + 60, Some(NOW))));
        assert_eq!(window_after(None, Some(window(1.0, NOW - 1, None)), NOW), Some(window(1.0, NOW - 1, Some(NOW))));
    }

    #[test]
    fn the_same_numbers_again_are_news_only_once_a_minute() {
        let known = window(0.1, NOW + 600, Some(NOW - 59));
        assert_eq!(window_after(Some(&known), Some(window(0.1, NOW + 600, None)), NOW), Some(known.clone()));
        assert_eq!(window_after(Some(&known), Some(window(0.1, NOW + 600, None)), NOW + 1), Some(window(0.1, NOW + 600, Some(NOW + 1))));
        let undated = window(0.1, NOW + 600, None);
        assert_eq!(window_after(Some(&undated), Some(undated.clone()), NOW), Some(window(0.1, NOW + 600, Some(NOW))));
    }

    #[test]
    fn usage_saved_before_reports_were_dated_still_loads() {
        let saved = r#"{"session":{"utilization":0.4,"resets_at":1797339600,"status":"allowed"},"weekly":null}"#;
        assert_eq!(serde_json::from_str::<Usage>(saved).unwrap(), Usage { session: Some(window(0.4, 1_797_339_600, None)), weekly: None });
    }
}

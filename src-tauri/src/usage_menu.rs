//! The Claude and Codex plans' limits at the top of the menu bar menu: a line for each account's
//! session and week, from the reports `agents/plan_usage.rs` keeps.
//!
//! What always holds:
//! - It asks nobody anything: the lines are what's already known, read when they're drawn. So an
//!   older report can't come back, and a removed account or the setting turned off takes its
//!   lines away at once.
//! - The menu changes on the main thread only, and only where a line differs. The menu itself is
//!   never replaced, which would close it while it's open.
//! - A step that fails leaves what's noted as shown the same as the menu, and the next refresh
//!   goes on from there.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use tauri::menu::{Menu, MenuItem, MenuItemKind, PredefinedMenuItem};
use tauri::{AppHandle, Manager, Wry};

use crate::agents::AgentManager;
use crate::agents::accounts::ClaudeAccount;
use crate::agents::stream::{Usage, Window};

/// What the ids of the usage lines start with; the row follows.
const ID: &str = "usage-";

/// How often the lines are looked at again, as limits reset and numbers get old by themselves.
const INTERVAL: Duration = Duration::from_secs(30);

/// Numbers reported this many seconds ago are marked as old.
const OLD_AFTER: i64 = 60 * 60;

/// A limit that reset this many seconds ago is left out: its plan is no longer used, or not here.
const GONE_AFTER: i64 = 7 * 24 * 60 * 60;

/// Whether the menu item `id` is a usage line.
pub fn is_line(id: &str) -> bool {
    id.starts_with(ID)
}

// ---- What the lines say -------------------------------------------------------

/// A plan's name and its usage, as last reported.
type Plan = (String, Option<Usage>);

/// The plans in the menu's order. Claude goes by its own name until it has several accounts.
fn plans(accounts: Vec<ClaudeAccount>, codex: Option<Usage>) -> Vec<Plan> {
    let is_only = accounts.len() == 1;
    let claude = accounts.into_iter().map(|account| (if is_only { "Claude".into() } else { account.name }, account.usage));
    claude.chain(codex.map(|usage| ("Codex".into(), Some(usage)))).collect()
}

/// The lines for `plans` at `now`, in Unix seconds; none with the setting off. A plan that never
/// reported has none, and one on its own isn't named.
fn lines(is_on: bool, plans: &[Plan], now: i64, zone: &TimeZone) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, usage) in plans.iter().filter(|_| is_on) {
        let Some(usage) = usage else { continue };
        let name = if plans.len() > 1 { format!("{name} · ") } else { String::new() };
        for (label, window) in [("Session", &usage.session), ("Weekly", &usage.weekly)] {
            if let Some(window) = window.as_ref().filter(|window| now - window.resets_at < GONE_AFTER) {
                lines.push(format!("{name}{label}: {}", standing(window, now, zone)));
            }
        }
    }
    lines
}

/// "42% used, resets 15:40", and since when that's known once it's old.
fn standing(window: &Window, now: i64, zone: &TimeZone) -> String {
    if window.resets_at <= now {
        return "has reset".into();
    }
    let percent = (window.utilization * 100.0).round();
    let resets = moment(window.resets_at, now, zone).map(|at| format!(", resets {at}")).unwrap_or_default();
    let old = match window.reported_at {
        Some(at) if now - at < OLD_AFTER => String::new(),
        Some(at) => moment(at, now, zone).map_or_else(|| " (old)".into(), |at| format!(" (old, from {at})")),
        None => " (old)".into(),
    };
    format!("{percent:.0}% used{resets}{old}")
}

/// `at` as short as it's clear at `now`: "15:40" today, "Mon 09:00" within a week, else "18 Dec 09:00".
fn moment(at: i64, now: i64, zone: &TimeZone) -> Option<String> {
    let local = |seconds: i64| -> Option<DateTime> { Some(zone.to_datetime(Timestamp::from_second(seconds).ok()?)) };
    let (at, now) = (local(at)?, local(now)?);
    let format = match (at.date() - now.date()).get_days().abs() {
        0 => "%H:%M",
        1..=6 => "%a %H:%M",
        _ => "%-d %b %H:%M",
    };
    Some(at.strftime(format).to_string())
}

// ---- The menu -----------------------------------------------------------------

/// The menu's rows, counted from its top.
trait Rows {
    fn insert_line(&self, row: usize, text: &str) -> tauri::Result<()>;
    fn insert_separator(&self, row: usize) -> tauri::Result<()>;
    fn rename(&self, row: usize, text: &str) -> tauri::Result<()>;
    fn remove(&self, row: usize) -> tauri::Result<()>;
}

/// macOS takes `&` in a menu item for a shortcut mark, unless it's doubled.
fn escaped(text: &str) -> String {
    text.replace('&', "&&")
}

impl Rows for Menu<Wry> {
    fn insert_line(&self, row: usize, text: &str) -> tauri::Result<()> {
        self.insert(&MenuItem::with_id(self.app_handle(), format!("{ID}{row}"), escaped(text), true, None::<&str>)?, row)
    }

    fn insert_separator(&self, row: usize) -> tauri::Result<()> {
        self.insert(&PredefinedMenuItem::separator(self.app_handle())?, row)
    }

    fn rename(&self, row: usize, text: &str) -> tauri::Result<()> {
        match self.items()?.get(row) {
            Some(MenuItemKind::MenuItem(item)) => item.set_text(escaped(text)),
            _ => Ok(()),
        }
    }

    fn remove(&self, row: usize) -> tauri::Result<()> {
        self.remove_at(row).map(|_| ())
    }
}

/// What the top of the menu shows now.
#[derive(Debug, Default, PartialEq)]
struct Shown {
    lines: Vec<String>,
    /// The separator under the lines, there only with them.
    separator: bool,
}

impl Shown {
    /// Have the menu show `wanted`, changing only the rows that differ.
    fn update(&mut self, rows: &impl Rows, wanted: &[String]) -> tauri::Result<()> {
        if !wanted.is_empty() && !self.separator {
            rows.insert_separator(0)?;
            self.separator = true;
        }
        for (row, text) in wanted.iter().enumerate() {
            match self.lines.get_mut(row) {
                Some(line) if line == text => {}
                Some(line) => {
                    rows.rename(row, text)?;
                    line.clone_from(text);
                }
                None => {
                    rows.insert_line(row, text)?;
                    self.lines.push(text.clone());
                }
            }
        }
        while self.lines.len() > wanted.len() {
            rows.remove(self.lines.len() - 1)?;
            self.lines.pop();
        }
        if self.lines.is_empty() && self.separator {
            rows.remove(0)?;
            self.separator = false;
        }
        Ok(())
    }
}

struct UsageMenu {
    menu: Menu<Wry>,
    /// Taken before the settings' and the accounts' locks: never refresh while holding those.
    shown: Mutex<Shown>,
}

/// The lines as they should be now: none with the setting off.
fn wanted(app: &AppHandle) -> Vec<String> {
    let Some(manager) = app.try_state::<Arc<AgentManager>>() else { return Vec::new() };
    let is_on = crate::preferences(app).usage_in_menu_bar;
    lines(is_on, &plans(manager.claude_accounts(), manager.codex_usage()), Timestamp::now().as_second(), &TimeZone::system())
}

/// Show the limits at the top of `menu`, for as long as Vixen runs.
pub fn start(app: &AppHandle, menu: Menu<Wry>) {
    app.manage(UsageMenu { menu, shown: Mutex::default() });
    refresh(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(INTERVAL).await;
            refresh(&app);
        }
    });
}

/// Refresh the lines when the event `name`, which Vixen's window hears too, is about them.
pub fn heard(app: &AppHandle, name: &str) {
    if matches!(name, "usage-changed" | "codex-usage-changed" | "claude-accounts-changed") {
        refresh(app);
    }
}

/// Bring the lines up to date, from any thread. The menu is left alone when nothing differs.
pub fn refresh(app: &AppHandle) {
    let Some(usage) = app.try_state::<UsageMenu>() else { return };
    let is_current = {
        let shown = usage.shown.lock().unwrap();
        shown.lines == wanted(app) && shown.separator != shown.lines.is_empty()
    };
    if is_current {
        return;
    }
    let main = app.clone();
    let _ = app.run_on_main_thread(move || {
        let usage = main.state::<UsageMenu>();
        let mut shown = usage.shown.lock().unwrap();
        // Read again here, so of several refreshes the last one draws the latest.
        if let Err(error) = shown.update(&usage.menu, &wanted(&main)) {
            eprintln!("Vixen couldn't show the plan limits in the menu bar: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// Tuesday 15 December 2026, 13:00 in Brussels.
    const NOW: i64 = 1_797_336_000;
    const HOUR: i64 = 3600;

    fn zone() -> TimeZone {
        TimeZone::fixed(jiff::tz::offset(1))
    }

    fn window(utilization: f64, resets_at: i64) -> Window {
        Window { utilization, resets_at, status: "allowed".into(), reported_at: Some(NOW - 60) }
    }

    fn account(name: &str, usage: Option<Usage>) -> ClaudeAccount {
        ClaudeAccount { id: name.into(), name: name.into(), usage, limited_until: None }
    }

    fn both() -> Usage {
        Usage { session: Some(window(0.42, NOW + 2 * HOUR + 2400)), weekly: Some(window(0.155, NOW + 6 * 24 * HOUR)) }
    }

    fn shown(accounts: &[ClaudeAccount], codex: Option<Usage>) -> Vec<String> {
        lines(true, &plans(accounts.to_vec(), codex), NOW, &zone())
    }

    #[test]
    fn one_account_shows_its_session_and_week_without_its_name() {
        assert_eq!(shown(&[account("Default", Some(both()))], None), ["Session: 42% used, resets 15:40", "Weekly: 16% used, resets Mon 13:00"]);
    }

    #[test]
    fn several_accounts_are_told_apart_by_name() {
        let only_session = Usage { weekly: None, ..both() };
        let accounts = [account("Default", Some(only_session.clone())), account("New", None), account("R&D", Some(only_session.clone()))];
        assert_eq!(shown(&accounts, None), ["Default · Session: 42% used, resets 15:40", "R&D · Session: 42% used, resets 15:40"]);
        assert_eq!(shown(&accounts[..1], Some(only_session)), ["Claude · Session: 42% used, resets 15:40", "Codex · Session: 42% used, resets 15:40"]);
        assert_eq!(escaped("R&D"), "R&&D");
    }

    #[test]
    fn nothing_is_shown_before_any_account_reported() {
        assert!(shown(&[account("Default", None)], None).is_empty());
        assert!(shown(&[account("Default", Some(Usage { session: None, weekly: None }))], None).is_empty());
    }

    #[test]
    fn the_setting_turned_off_and_a_removed_account_take_their_lines_away() {
        let mut accounts = vec![account("Default", Some(both())), account("Work", Some(both()))];
        assert_eq!(shown(&accounts, Some(both())).len(), 6);
        assert!(lines(false, &plans(accounts.clone(), Some(both())), NOW, &zone()).is_empty());
        accounts.pop();
        assert_eq!(shown(&accounts, None).len(), 2);
    }

    #[test]
    fn a_plan_not_used_for_a_week_after_its_reset_leaves_the_menu() {
        let reset = |ago: i64| Some(Usage { session: Some(window(1.0, NOW - ago)), weekly: None });
        assert_eq!(shown(&[account("Default", reset(GONE_AFTER - 1))], None), ["Session: has reset"]);
        assert!(shown(&[account("Default", reset(GONE_AFTER))], None).is_empty());
    }

    #[test]
    fn a_limit_past_its_reset_is_not_shown_as_used_up() {
        assert_eq!(standing(&window(1.0, NOW + 1), NOW, &zone()), "100% used, resets 13:00");
        assert_eq!(standing(&window(1.0, NOW), NOW, &zone()), "has reset");
    }

    #[test]
    fn numbers_are_marked_old_an_hour_after_they_were_reported() {
        let reported = |at: Option<i64>| standing(&Window { reported_at: at, ..window(0.42, NOW + HOUR) }, NOW, &zone());
        assert_eq!(reported(Some(NOW - HOUR + 1)), "42% used, resets 14:00");
        assert_eq!(reported(Some(NOW - HOUR)), "42% used, resets 14:00 (old, from 12:00)");
        assert_eq!(reported(Some(NOW - 24 * HOUR)), "42% used, resets 14:00 (old, from Mon 13:00)");
        assert_eq!(reported(None), "42% used, resets 14:00 (old)", "saved by an older Vixen");
    }

    #[test]
    fn a_moment_says_the_day_only_when_it_is_not_today() {
        let at = |seconds: i64| moment(seconds, NOW, &zone()).unwrap();
        assert_eq!(at(NOW + 10 * HOUR), "23:00");
        assert_eq!(at(NOW + 11 * HOUR), "Wed 00:00");
        assert_eq!(at(NOW + 7 * 24 * HOUR), "22 Dec 13:00", "the same weekday would read as today");
        assert_eq!(moment(i64::MAX, NOW, &zone()), None);
    }

    /// The menu as a list, with its changes counted, and a step that can fail.
    struct FakeMenu {
        rows: RefCell<Vec<String>>,
        changes: Cell<usize>,
        fails_at: Cell<Option<usize>>,
    }

    impl FakeMenu {
        fn new() -> Self {
            Self { rows: RefCell::new(vec!["Open Vixen".into()]), changes: Cell::new(0), fails_at: Cell::new(None) }
        }

        fn change(&self, change: impl FnOnce(&mut Vec<String>)) -> tauri::Result<()> {
            if self.fails_at.get() == Some(self.changes.get()) {
                return Err(tauri::Error::WindowNotFound);
            }
            self.changes.set(self.changes.get() + 1);
            change(&mut self.rows.borrow_mut());
            Ok(())
        }
    }

    impl Rows for FakeMenu {
        fn insert_line(&self, row: usize, text: &str) -> tauri::Result<()> {
            self.change(|rows| rows.insert(row, text.into()))
        }
        fn insert_separator(&self, row: usize) -> tauri::Result<()> {
            self.change(|rows| rows.insert(row, "---".into()))
        }
        fn rename(&self, row: usize, text: &str) -> tauri::Result<()> {
            self.change(|rows| rows[row] = text.into())
        }
        fn remove(&self, row: usize) -> tauri::Result<()> {
            self.change(|rows| drop(rows.remove(row)))
        }
    }

    fn texts(lines: &[&str]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn only_lines_that_differ_change_and_the_rest_of_the_menu_stays() {
        let (menu, mut shown) = (FakeMenu::new(), Shown::default());
        let mut show = |lines: &[&str]| {
            let before = menu.changes.get();
            shown.update(&menu, &texts(lines)).unwrap();
            (menu.rows.borrow().join(" | "), menu.changes.get() - before)
        };
        assert_eq!(show(&[]), ("Open Vixen".into(), 0));
        assert_eq!(show(&["a", "b", "c"]), ("a | b | c | --- | Open Vixen".into(), 4));
        assert_eq!(show(&["a", "b", "c"]).1, 0);
        assert_eq!(show(&["a", "B", "c"]), ("a | B | c | --- | Open Vixen".into(), 1));
        // An account was removed, then the setting turned off.
        assert_eq!(show(&["a", "c"]), ("a | c | --- | Open Vixen".into(), 2));
        assert_eq!(show(&[]), ("Open Vixen".into(), 3));
    }

    #[test]
    fn a_step_that_fails_is_made_good_by_the_next_refresh() {
        let steps = [texts(&["a", "b"]), texts(&["c"]), texts(&[])];
        for fails_at in 0..8 {
            let (menu, mut shown) = (FakeMenu::new(), Shown::default());
            menu.fails_at.set(Some(fails_at));
            let mut failures = 0;
            for wanted in &steps {
                if shown.update(&menu, wanted).is_err() {
                    failures += 1;
                    menu.fails_at.set(None);
                    shown.update(&menu, wanted).unwrap();
                }
                let mut rows = wanted.clone();
                rows.extend((!wanted.is_empty()).then(|| "---".to_string()));
                rows.push("Open Vixen".into());
                assert_eq!(*menu.rows.borrow(), rows, "step {fails_at} failed");
            }
            assert_eq!(failures, usize::from(fails_at < 7), "7 steps in all");
        }
    }
}

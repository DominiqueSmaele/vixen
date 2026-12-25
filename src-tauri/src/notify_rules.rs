//! Whether a notification may reach the user: which events they picked for the Mac and for the
//! phone, and their quiet hours. `settings.rs` turns what's allowed on the Mac into a banner and
//! a sound; `phone.rs` sends it to the phone.

use crate::config::{Alert, Preferences};
use jiff::civil::Time;
use serde::{Deserialize, Serialize};

/// The events one device notifies about. Older settings have them all on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "each is its own checkbox on the Settings page")]
pub struct Events {
    /// A task finished its turn, or was merged.
    pub finished: bool,
    /// A task asks for permission.
    pub needs_permission: bool,
    /// A task has a plan to approve.
    pub plan_ready: bool,
    /// A task failed, or stopped before it was done.
    pub stopped: bool,
}

impl Default for Events {
    fn default() -> Self {
        Self { finished: true, needs_permission: true, plan_ready: true, stopped: true }
    }
}

impl Events {
    fn include(self, alert: Alert) -> bool {
        match alert {
            Alert::Finished | Alert::MergedOnGitHub => self.finished,
            Alert::NeedsPermission => self.needs_permission,
            Alert::PlanReady => self.plan_ready,
            Alert::Stopped => self.stopped,
            // Mail and deleting old tasks have switches of their own, and a snooze's end is a
            // reminder the user asked for.
            Alert::Mail | Alert::CleanedUp | Alert::SnoozeOver => true,
        }
    }
}

/// Where a notification may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowed {
    /// A banner and a sound on the Mac, as far as those are on.
    pub mac: bool,
    /// The phone, if one is set up.
    pub phone: bool,
}

/// Where `preferences` let a notification go at `now`, the time of day on this Mac. Quiet hours
/// hold for the phone as well, which may lie beside the bed.
pub fn allowed(preferences: &Preferences, alert: Alert, now: Time) -> Allowed {
    let quiet = preferences.quiet_hours && is_quiet(&preferences.quiet_from, &preferences.quiet_to, now);
    Allowed { mac: !quiet && preferences.mac_events.include(alert), phone: !quiet && preferences.phone_events.include(alert) }
}

/// Whether `now` is in the hours that start at `from` and are over at `to`, on the next day when
/// `to` is the earlier one. The same time twice is the whole day.
fn is_quiet(from: &str, to: &str, now: Time) -> bool {
    // Times Settings can't offer silence nothing.
    let (Some(from), Some(to)) = (time_of(from), time_of(to)) else { return false };
    if from < to { from <= now && now < to } else { now >= from || now < to }
}

/// A time quiet hours can start or end at: every half hour, written as `22:00` or `07:30`.
fn time_of(text: &str) -> Option<Time> {
    let (hour, minute) = text.split_once(':')?;
    if hour.len() != 2 || !hour.bytes().all(|digit| digit.is_ascii_digit()) || !matches!(minute, "00" | "30") {
        return None;
    }
    Time::new(hour.parse().ok()?, minute.parse().ok()?, 0, 0).ok()
}

/// Whether Settings offers this time for quiet hours.
pub fn is_offered_time(text: &str) -> bool {
    time_of(text).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::time;

    const EVERY_ALERT: [Alert; 8] =
        [Alert::Finished, Alert::Mail, Alert::NeedsPermission, Alert::PlanReady, Alert::Stopped, Alert::SnoozeOver, Alert::MergedOnGitHub, Alert::CleanedUp];
    const EVERYWHERE: Allowed = Allowed { mac: true, phone: true };
    const NOWHERE: Allowed = Allowed { mac: false, phone: false };

    fn quiet(from: &str, to: &str) -> Preferences {
        Preferences { quiet_hours: true, quiet_from: from.into(), quiet_to: to.into(), ..Preferences::default() }
    }

    fn at(preferences: &Preferences, now: Time) -> Allowed {
        allowed(preferences, Alert::Stopped, now)
    }

    #[test]
    fn older_settings_notify_about_everything_at_any_hour() {
        let saved: Preferences = serde_json::from_str(r#"{"banners": true, "phone": "ntfy"}"#).unwrap();
        for alert in EVERY_ALERT {
            for hour in 0..24 {
                assert_eq!(allowed(&saved, alert, time(hour, 0, 0, 0)), EVERYWHERE, "{alert:?} at {hour}");
            }
        }
    }

    #[test]
    fn each_event_is_switched_off_by_itself_and_for_one_device_only() {
        let on = Events::default();
        let cases: [(Events, &[Alert]); 4] = [
            (Events { finished: false, ..on }, &[Alert::Finished, Alert::MergedOnGitHub]),
            (Events { needs_permission: false, ..on }, &[Alert::NeedsPermission]),
            (Events { plan_ready: false, ..on }, &[Alert::PlanReady]),
            (Events { stopped: false, ..on }, &[Alert::Stopped]),
        ];
        let noon = time(12, 0, 0, 0);
        for (events, muted) in cases {
            for alert in EVERY_ALERT {
                let heard = !muted.contains(&alert);
                let mac = Preferences { mac_events: events, ..Preferences::default() };
                assert_eq!(allowed(&mac, alert, noon), Allowed { mac: heard, phone: true }, "{alert:?}");
                let phone = Preferences { phone_events: events, ..Preferences::default() };
                assert_eq!(allowed(&phone, alert, noon), Allowed { mac: true, phone: heard }, "{alert:?}");
            }
        }
    }

    #[test]
    fn mail_and_a_snoozes_end_come_through_with_every_event_off() {
        let none = Events { finished: false, needs_permission: false, plan_ready: false, stopped: false };
        let preferences = Preferences { mac_events: none, phone_events: none, ..Preferences::default() };
        for alert in [Alert::Mail, Alert::SnoozeOver, Alert::CleanedUp] {
            assert_eq!(allowed(&preferences, alert, time(12, 0, 0, 0)), EVERYWHERE, "{alert:?}");
        }
    }

    #[test]
    fn quiet_hours_across_midnight_start_at_the_first_time_and_are_over_at_the_second() {
        let night = quiet("22:00", "07:30");
        assert_eq!(at(&night, time(21, 59, 59, 999_999_999)), EVERYWHERE);
        for now in [time(22, 0, 0, 0), time(23, 59, 59, 999_999_999), time(0, 0, 0, 0), time(7, 29, 59, 999_999_999)] {
            assert_eq!(at(&night, now), NOWHERE, "{now}");
        }
        assert_eq!(at(&night, time(7, 30, 0, 0)), EVERYWHERE);
        assert_eq!(at(&night, time(12, 0, 0, 0)), EVERYWHERE);
    }

    #[test]
    fn quiet_hours_within_a_day_leave_the_night_alone() {
        let meeting = quiet("09:00", "12:30");
        assert_eq!(at(&meeting, time(8, 59, 59, 0)), EVERYWHERE);
        assert_eq!(at(&meeting, time(9, 0, 0, 0)), NOWHERE);
        assert_eq!(at(&meeting, time(12, 29, 59, 0)), NOWHERE);
        assert_eq!(at(&meeting, time(12, 30, 0, 0)), EVERYWHERE);
        assert_eq!(at(&meeting, time(0, 0, 0, 0)), EVERYWHERE);
    }

    #[test]
    fn quiet_hours_can_end_or_start_at_midnight_and_the_same_time_twice_is_all_day() {
        assert_eq!(at(&quiet("20:00", "00:00"), time(23, 59, 59, 0)), NOWHERE);
        assert_eq!(at(&quiet("20:00", "00:00"), time(0, 0, 0, 0)), EVERYWHERE);
        assert_eq!(at(&quiet("00:00", "06:00"), time(0, 0, 0, 0)), NOWHERE);
        assert_eq!(at(&quiet("00:00", "06:00"), time(23, 59, 59, 0)), EVERYWHERE);
        for hour in 0..24 {
            assert_eq!(at(&quiet("08:00", "08:00"), time(hour, 0, 0, 0)), NOWHERE, "{hour}");
        }
    }

    #[test]
    fn quiet_hours_silence_every_kind_of_notification_and_nothing_once_switched_off() {
        let night = quiet("22:00", "08:00");
        let off = Preferences { quiet_hours: false, ..night.clone() };
        for alert in EVERY_ALERT {
            assert_eq!(allowed(&night, alert, time(3, 0, 0, 0)), NOWHERE, "{alert:?}");
            assert_eq!(allowed(&off, alert, time(3, 0, 0, 0)), EVERYWHERE, "{alert:?}");
        }
    }

    #[test]
    fn only_half_hours_written_as_settings_does_are_offered() {
        for offered in ["00:00", "07:30", "23:30"] {
            assert!(is_offered_time(offered), "{offered}");
        }
        for odd in ["", "7:30", "24:00", "22:15", "22:00:00", "+7:00", " 22:00", "22", "ab:00"] {
            assert!(!is_offered_time(odd), "{odd}");
        }
    }
}

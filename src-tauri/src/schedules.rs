//! Tasks that start on their own, on a schedule: a prompt for a project, every hour, day,
//! weekday or week at a time of the user's. A run missed while the Mac slept or Vixen was
//! closed starts once, when Vixen next looks.

use std::sync::{Arc, Mutex};

use jiff::civil::{Date, Weekday};
use jiff::{ToSpan, ZonedDateTime};
use serde::{Deserialize, Serialize};

use crate::clock::Stamp;
use crate::config::Config;

/// What a run skipped on purpose says first, rather than a reason it failed.
pub const SKIPPED: &str = "Skipped";

/// How often Vixen looks for schedules that are due.
pub const INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// How often a schedule starts its task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Repeat {
    /// Every hour, at the minute of `time`.
    Hourly,
    Daily,
    /// Monday to Friday.
    Weekdays,
    /// Once a week, on `weekday`.
    Weekly,
}

/// A task that starts on its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    pub project_id: String,
    pub prompt: String,
    pub repeat: Repeat,
    /// The local time it starts at, as `09:00`; only the minutes count for hourly ones.
    pub time: String,
    /// The day a weekly one starts on: 1 for Monday to 7 for Sunday.
    pub weekday: u8,
    /// Switched on; one that's off waits until it's switched on again.
    pub on: bool,
    /// Starts a run even while the task its last run started isn't done.
    #[serde(default)]
    pub overlap: bool,
    pub created_at: Stamp,
    #[serde(default)]
    pub last_run: Option<Stamp>,
    /// Why its last run didn't start, such as a project that's gone.
    #[serde(default)]
    pub last_error: Option<String>,
    /// The task its last run started.
    #[serde(default)]
    pub last_agent: Option<String>,
    /// Why its last run was skipped, such as the task before it still working.
    #[serde(default)]
    pub last_skipped: Option<String>,
    /// The moment its last run on its own stood for. A run missed while the Mac slept starts
    /// late, and stands for the next moment instead when that's only minutes away, so it
    /// doesn't start twice in a few minutes.
    #[serde(default)]
    #[ts(skip)]
    pub last_slot: Option<Stamp>,
}

/// A schedule as the screen shows it: with when it next starts.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ScheduleView {
    #[serde(flatten)]
    pub schedule: Schedule,
    pub next_run: Option<Stamp>,
}

/// What the user wrote for a new or changed schedule; an empty id makes a new one.
#[derive(Debug, Clone, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct ScheduleInput {
    pub id: String,
    pub name: String,
    pub project_id: String,
    pub prompt: String,
    pub repeat: Repeat,
    pub time: String,
    pub weekday: u8,
    pub on: bool,
    /// Older screens leave it out: runs then don't overlap.
    #[serde(default)]
    pub overlap: bool,
}

/// The schedules that read back, leaving out any that don't, such as one a newer Vixen saved.
pub fn readable<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Schedule>, D::Error> {
    let saved = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(saved.into_iter().filter_map(|schedule| serde_json::from_value(schedule).ok()).collect())
}

/// The hour and minute of a time written as `09:00`.
fn hour_minute(time: &str) -> Option<(i8, i8)> {
    let (hour, minute) = time.trim().split_once(':')?;
    let (hour, minute) = (hour.parse::<i8>().ok()?, minute.parse::<i8>().ok()?);
    ((0..24).contains(&hour) && (0..60).contains(&minute)).then_some((hour, minute))
}

fn weekday_of(number: u8) -> Weekday {
    Weekday::from_monday_one_offset(i8::try_from(number).unwrap_or(1)).unwrap_or(Weekday::Monday)
}

impl Schedule {
    /// Whether it starts on `date`, for the schedules that start once a day at most.
    fn runs_on(&self, date: Date) -> bool {
        match self.repeat {
            Repeat::Hourly | Repeat::Daily => true,
            Repeat::Weekdays => !matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday),
            Repeat::Weekly => date.weekday() == weekday_of(self.weekday),
        }
    }

    /// The moments it starts at around `now`, latest first going back or earliest first going on.
    fn moments(&self, now: &ZonedDateTime, forward: bool) -> Vec<ZonedDateTime> {
        let Some((hour, minute)) = hour_minute(&self.time) else { return Vec::new() };
        if self.repeat == Repeat::Hourly {
            let Ok(this_hour) = now.with().minute(minute).second(0).subsec_nanosecond(0).build() else { return Vec::new() };
            // Going on, the hour after next too: the next may be taken by a run that started early.
            let hours: &[i64] = if forward { &[-1, 0, 1, 2] } else { &[1, 0, -1] };
            return hours.iter().filter_map(|&hours| this_hour.checked_add(hours.hours()).ok()).collect();
        }
        let days: Vec<i64> = if forward { (-1..=8).collect() } else { (-8..=1).rev().collect() };
        days.into_iter()
            .filter_map(|days| now.date().checked_add(days.days()).ok())
            .filter(|date| self.runs_on(*date))
            .filter_map(|date| date.at(hour, minute, 0, 0).to_zoned_datetime(now.time_zone().clone()).ok())
            .collect()
    }

    /// The last moment it should have started, up to `now`.
    pub fn latest_due(&self, now: &ZonedDateTime) -> Option<ZonedDateTime> {
        self.moments(now, false).into_iter().find(|moment| moment <= now)
    }

    /// When it starts next, after `now` and after the moment its last run stood for; None
    /// while it's off.
    pub fn next_run(&self, now: &ZonedDateTime) -> Option<ZonedDateTime> {
        if !self.on {
            return None;
        }
        let taken = self.last_slot.map_or(i64::MIN, Stamp::millis);
        self.moments(now, true).into_iter().find(|moment| moment > now && moment.timestamp().as_millisecond() > taken)
    }

    /// Whether it should start now: on, and a moment it should have started at has passed since
    /// it was made and since it last ran.
    pub fn is_due(&self, now: &ZonedDateTime) -> bool {
        let Some(due) = self.latest_due(now).map(|due| due.timestamp().as_millisecond()) else { return false };
        let since = [Some(self.created_at), self.last_run, self.last_slot].into_iter().flatten().map(Stamp::millis).max().unwrap_or_default();
        self.on && due > since
    }

    /// The moment a run starting at `now` stands for: the one it's due for, or the next when
    /// that's nearer and only minutes away, as when the Mac woke just before it. A next run
    /// hours away still starts.
    fn slot(&self, now: &ZonedDateTime) -> Option<ZonedDateTime> {
        let due = self.latest_due(now)?;
        let next = self.moments(now, true).into_iter().find(|moment| moment > now);
        let since = |moment: &ZonedDateTime| (now.timestamp().as_millisecond() - moment.timestamp().as_millisecond()).abs();
        let close = if self.repeat == Repeat::Hourly { 15 * 60 * 1000 } else { 60 * 60 * 1000 };
        Some(match next {
            Some(next) if since(&next) < since(&due) && since(&next) <= close => next,
            _ => due,
        })
    }

    pub fn view(&self, now: &ZonedDateTime) -> ScheduleView {
        ScheduleView { schedule: self.clone(), next_run: self.next_run(now).and_then(|next| Stamp::from_millis(next.timestamp().as_millisecond())) }
    }
}

impl ScheduleInput {
    /// A schedule needs a project that's still there to run, but one whose project was removed
    /// can still be switched off.
    pub fn check_project(&self, exists: bool) -> Result<(), String> {
        if self.on && !exists {
            return Err("Pick a project for the schedule.".into());
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() || self.name.trim().chars().count() > 60 {
            return Err("Give the schedule a name of up to 60 characters.".into());
        }
        if self.prompt.trim().is_empty() || self.prompt.trim().chars().count() > 20_000 {
            return Err("A schedule needs a prompt, of up to 20,000 characters.".into());
        }
        if hour_minute(&self.time).is_none() {
            return Err("Write the time as hours and minutes, such as 09:00.".into());
        }
        if !(1..=7).contains(&self.weekday) {
            return Err("Pick the day of the week it starts on.".into());
        }
        Ok(())
    }
}

/// Add or change a schedule from what the user wrote. A changed one keeps when it last ran.
pub fn save(schedules: &mut Vec<Schedule>, input: ScheduleInput) -> Result<String, String> {
    input.validate()?;
    let id = if input.id.is_empty() { new_id() } else { input.id.clone() };
    let existing = schedules.iter().position(|schedule| schedule.id == id);
    if existing.is_none() && !input.id.is_empty() {
        return Err("That schedule is gone. Close this and make it again.".into());
    }
    let kept = existing.map(|index| schedules[index].clone());
    let (hour, minute) = hour_minute(&input.time).unwrap_or_default();
    // Switched on again, or moved to other times, it starts from now: what it missed while off,
    // or a moment of the new times that passed before they were picked, is left alone.
    let same_times = |old: &Schedule| old.repeat == input.repeat && hour_minute(&old.time) == Some((hour, minute)) && old.weekday == input.weekday;
    let created_at = match &kept {
        Some(old) if (old.on || !input.on) && same_times(old) => old.created_at,
        _ => Stamp::now(),
    };
    // Why the last run failed says nothing about a schedule changed since.
    let last_error =
        kept.as_ref().filter(|old| old.created_at == created_at && old.project_id == input.project_id && old.prompt == input.prompt.trim()).and_then(|old| old.last_error.clone());
    let schedule = Schedule {
        id: id.clone(),
        name: input.name.trim().to_string(),
        project_id: input.project_id,
        prompt: input.prompt.trim().to_string(),
        repeat: input.repeat,
        time: format!("{hour:02}:{minute:02}"),
        weekday: input.weekday,
        on: input.on,
        overlap: input.overlap,
        created_at,
        last_run: kept.as_ref().and_then(|old| old.last_run),
        last_error,
        // Moved to other times, the moment the last run stood for says nothing about the new ones.
        // Only switched off and on, it was still run for that moment, also when that's yet to come.
        last_slot: kept.as_ref().filter(|old| same_times(old)).and_then(|old| old.last_slot),
        last_skipped: kept.as_ref().and_then(|old| old.last_skipped.clone()),
        last_agent: kept.and_then(|old| old.last_agent),
    };
    match existing {
        Some(index) => schedules[index] = schedule,
        None => schedules.push(schedule),
    }
    schedules.sort_by_key(|schedule| schedule.name.to_lowercase());
    Ok(id)
}

/// Note a run of the schedule: the task it started, or why it couldn't.
pub fn note_run(schedule: &mut Schedule, at: Stamp, started: Result<String, String>) {
    schedule.last_run = Some(at);
    schedule.last_skipped = None;
    match started {
        Ok(agent) => {
            schedule.last_agent = Some(agent);
            schedule.last_error = None;
        }
        // Not a failure: the task before it keeps going, and the next run starts once it's done.
        Err(why) if why.starts_with(SKIPPED) => {
            schedule.last_skipped = Some(why);
            schedule.last_error = None;
        }
        Err(error) => schedule.last_error = Some(error),
    }
}

/// Start the schedules that are due with `start`, which starts a task for a project and prompt
/// and gives its id, and save when they ran. True when any ran. The config isn't held while
/// tasks start, so a schedule removed meanwhile stays removed.
pub fn run_due(config: &Mutex<Config>, now: &ZonedDateTime, mut start: impl FnMut(&Schedule) -> Result<String, String>) -> bool {
    let due: Vec<Schedule> = {
        let mut config = config.lock().unwrap();
        let due: Vec<Schedule> = config
            .schedules
            .iter_mut()
            .filter(|schedule| schedule.is_due(now))
            .map(|schedule| {
                // Taken before it starts, so Run Now meanwhile doesn't start it a second time.
                schedule.last_slot = schedule.slot(now).and_then(|slot| Stamp::from_millis(slot.timestamp().as_millisecond()));
                schedule.last_run = Stamp::from_millis(now.timestamp().as_millisecond());
                schedule.clone()
            })
            .collect();
        if due.is_empty() {
            return false;
        }
        // Before they start: should Vixen stop halfway, they don't start a second time.
        config.save();
        due
    };
    let results: Vec<(String, Result<String, String>)> = due.iter().map(|schedule| (schedule.id.clone(), start(schedule))).collect();
    let mut saved = config.lock().unwrap();
    for (id, started) in results {
        if let Some(schedule) = saved.schedules.iter_mut().find(|schedule| schedule.id == id) {
            note_run(schedule, Stamp::from_millis(now.timestamp().as_millisecond()).unwrap_or_else(Stamp::now), started);
        }
    }
    saved.save();
    true
}

/// Start schedule `id`'s task now with `start`, as Run Now does: the task's id, or why it
/// couldn't start. It's marked as run first, so the ticker doesn't start it meanwhile too.
pub fn run_now(config: &Mutex<Config>, id: &str, now: &ZonedDateTime, start: impl FnOnce(&Schedule) -> Result<String, String>) -> Result<String, String> {
    let at = Stamp::from_millis(now.timestamp().as_millisecond()).unwrap_or_else(Stamp::now);
    let schedule = {
        let mut config = config.lock().unwrap();
        let schedule = config.schedules.iter_mut().find(|schedule| schedule.id == id).ok_or("That schedule is gone.")?;
        schedule.last_run = Some(at);
        let schedule = schedule.clone();
        // Before it starts, as `run_due` does.
        config.save();
        schedule
    };
    let started = start(&schedule);
    let mut config = config.lock().unwrap();
    if let Some(saved) = config.schedules.iter_mut().find(|saved| saved.id == id) {
        note_run(saved, at, started.clone());
    }
    config.save();
    started
}

/// Look for due schedules every `INTERVAL` for as long as Vixen runs, starting their tasks with
/// `start` and calling `changed` after a run, so the screen can show it.
pub fn watch(config: Arc<Mutex<Config>>, start: impl Fn(&Schedule) -> Result<String, String> + Send + Sync + 'static, changed: impl Fn() + Send + 'static) {
    let start = Arc::new(start);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(INTERVAL).await;
            // Starting tasks runs git and saves files: off the async threads, as several may be
            // due at once when the Mac wakes.
            let (config, start) = (config.clone(), start.clone());
            if tokio::task::spawn_blocking(move || run_due(&config, &ZonedDateTime::now(), &*start)).await.unwrap_or(false) {
                changed();
            }
        }
    });
}

fn new_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_nanos()).unwrap_or_default();
    format!("schedule-{nanos:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> ZonedDateTime {
        format!("{text}[Europe/Brussels]").parse().unwrap()
    }

    fn schedule(repeat: Repeat, time: &str) -> Schedule {
        Schedule {
            id: "s".into(),
            name: "Nightly".into(),
            project_id: "shop".into(),
            prompt: "Update the dependencies".into(),
            repeat,
            time: time.into(),
            weekday: 1,
            on: true,
            overlap: false,
            created_at: Stamp::from_millis(at("2026-12-01T00:00").timestamp().as_millisecond()).unwrap(),
            last_run: None,
            last_error: None,
            last_agent: None,
            last_skipped: None,
            last_slot: None,
        }
    }

    #[test]
    fn a_skipped_run_is_noted_as_skipped_not_as_a_failure_and_keeps_the_task_it_waits_for() {
        let mut nightly = schedule(Repeat::Daily, "09:00");
        note_run(&mut nightly, stamp("2026-12-02T09:00"), Ok("task-1".into()));
        note_run(&mut nightly, stamp("2026-12-03T09:00"), Err(format!("{SKIPPED} a run, as “Nightly” isn't done yet.")));
        assert_eq!((nightly.last_agent.as_deref(), nightly.last_error.as_deref()), (Some("task-1"), None));
        assert!(nightly.last_skipped.as_deref().is_some_and(|why| why.starts_with("Skipped")));
        note_run(&mut nightly, stamp("2026-12-04T09:00"), Err("That project is gone.".into()));
        assert_eq!((nightly.last_skipped.as_deref(), nightly.last_error.as_deref()), (None, Some("That project is gone.")));
        note_run(&mut nightly, stamp("2026-12-05T09:00"), Ok("task-2".into()));
        assert_eq!((nightly.last_agent.as_deref(), nightly.last_error.as_deref(), nightly.last_skipped.as_deref()), (Some("task-2"), None, None));
    }

    fn config_with(schedules: Vec<Schedule>) -> Mutex<Config> {
        let mut config = Config::load(&std::env::temp_dir().join("vixen-no-such-folder").join("config.json"));
        config.schedules = schedules;
        Mutex::new(config)
    }

    fn stamp(text: &str) -> Stamp {
        Stamp::from_millis(at(text).timestamp().as_millisecond()).unwrap()
    }

    #[test]
    fn a_daily_schedule_is_due_once_its_time_has_passed_today_and_not_again_after_it_ran() {
        let mut daily = schedule(Repeat::Daily, "09:00");
        daily.last_run = Some(stamp("2026-12-17T09:00:20"));
        assert!(!daily.is_due(&at("2026-12-18T08:59")), "not yet");
        assert!(daily.is_due(&at("2026-12-18T09:00")));
        daily.last_run = Some(stamp("2026-12-18T09:00:10"));
        assert!(!daily.is_due(&at("2026-12-18T17:00")), "it ran");
        assert_eq!(daily.next_run(&at("2026-12-18T17:00")), Some(at("2026-12-19T09:00")));
    }

    #[test]
    fn a_run_missed_while_vixen_was_closed_starts_once_when_it_looks_again() {
        let mut daily = schedule(Repeat::Daily, "09:00");
        daily.last_run = Some(stamp("2026-12-14T09:00:05"));
        let now = at("2026-12-18T13:00");
        assert_eq!(daily.latest_due(&now), Some(at("2026-12-18T09:00")));
        let config = config_with(vec![daily]);
        let mut started = Vec::new();
        // `note_run` dates the run now, which is after the pretend `now`.
        assert!(run_due(&config, &now, |due| {
            started.push(due.prompt.clone());
            Ok("agent-1".into())
        }));
        assert_eq!(started, ["Update the dependencies"], "once, not once per missed day");
        assert!(!run_due(&config, &now, |_| Ok("agent-2".into())));
        assert_eq!(config.lock().unwrap().schedules[0].last_agent.as_deref(), Some("agent-1"));
    }

    #[test]
    fn a_new_schedule_waits_for_its_first_time_rather_than_starting_at_once() {
        let mut daily = schedule(Repeat::Daily, "09:00");
        daily.created_at = stamp("2026-12-18T10:00");
        assert!(!daily.is_due(&at("2026-12-18T10:00:30")));
        assert!(daily.is_due(&at("2026-12-19T09:00:30")));
    }

    #[test]
    fn weekday_and_weekly_schedules_skip_the_other_days() {
        let workdays = schedule(Repeat::Weekdays, "08:30");
        // Friday 18 December 2026, then the weekend.
        assert_eq!(workdays.next_run(&at("2026-12-18T09:00")), Some(at("2026-12-21T08:30")), "Monday after the weekend");
        assert_eq!(workdays.latest_due(&at("2026-12-20T12:00")), Some(at("2026-12-18T08:30")), "Sunday looks back to Friday");

        let mut weekly = schedule(Repeat::Weekly, "17:00");
        weekly.weekday = 5;
        assert_eq!(weekly.next_run(&at("2026-12-18T16:00")), Some(at("2026-12-18T17:00")));
        assert_eq!(weekly.next_run(&at("2026-12-18T17:00")), Some(at("2026-12-25T17:00")));
    }

    #[test]
    fn an_hourly_schedule_starts_at_its_minute_every_hour() {
        let hourly = schedule(Repeat::Hourly, "00:15");
        assert_eq!(hourly.latest_due(&at("2026-12-18T10:20")), Some(at("2026-12-18T10:15")));
        assert_eq!(hourly.latest_due(&at("2026-12-18T10:10")), Some(at("2026-12-18T09:15")));
        assert_eq!(hourly.next_run(&at("2026-12-18T10:15")), Some(at("2026-12-18T11:15")));
    }

    #[test]
    fn a_schedule_that_is_off_never_starts_and_switched_on_ignores_what_it_missed() {
        let mut schedules = vec![schedule(Repeat::Daily, "09:00")];
        let input = |on: bool| ScheduleInput {
            id: "s".into(),
            name: "Nightly".into(),
            project_id: "shop".into(),
            prompt: "Update the dependencies".into(),
            repeat: Repeat::Daily,
            time: "09:00".into(),
            weekday: 1,
            on,
            overlap: false,
        };
        save(&mut schedules, input(false)).unwrap();
        assert!(!schedules[0].is_due(&at("2026-12-18T12:00")));
        assert_eq!(schedules[0].next_run(&at("2026-12-18T12:00")), None);
        save(&mut schedules, input(true)).unwrap();
        assert!(!schedules[0].is_due(&ZonedDateTime::now()), "today's 9:00 passed while it was off");
    }

    #[test]
    fn a_schedule_that_ran_just_before_its_time_isnt_run_again_when_its_switched_off_and_on() {
        let now = ZonedDateTime::now();
        let soon = now.checked_add(10.minutes()).unwrap();
        let time = soon.strftime("%H:%M").to_string();
        let mut ran = schedule(Repeat::Daily, &time);
        // The Mac woke just before it, and it ran for the moment that was near.
        ran.last_run = Stamp::from_millis(now.timestamp().as_millisecond());
        ran.last_slot = Stamp::from_millis(soon.timestamp().as_millisecond());
        let mut schedules = vec![ran];
        let input = |on: bool| ScheduleInput {
            id: "s".into(),
            name: "Nightly".into(),
            project_id: "shop".into(),
            prompt: "Update the dependencies".into(),
            repeat: Repeat::Daily,
            time: time.clone(),
            weekday: 1,
            on,
            overlap: false,
        };
        save(&mut schedules, input(false)).unwrap();
        save(&mut schedules, input(true)).unwrap();
        assert!(!schedules[0].is_due(&soon), "it ran for this moment already");
        assert!(schedules[0].is_due(&soon.checked_add(1.day()).unwrap()), "tomorrow's is a new one");
    }

    #[test]
    fn a_schedule_moved_to_a_time_that_already_passed_today_waits_for_it_tomorrow() {
        let now = ZonedDateTime::now();
        // Its old time is half a day off, so never the same as five minutes ago.
        let mut ran = schedule(Repeat::Daily, &now.checked_add(12.hours()).unwrap().strftime("%H:%M").to_string());
        ran.last_run = Stamp::from_millis(now.timestamp().as_millisecond() - 10 * 60 * 1000);
        let mut schedules = vec![ran];
        let earlier = now.checked_sub(5.minutes()).unwrap().strftime("%H:%M").to_string();
        let moved = |repeat: Repeat, time: &str| ScheduleInput {
            id: "s".into(),
            name: "Nightly".into(),
            project_id: "shop".into(),
            prompt: "Update the dependencies".into(),
            repeat,
            time: time.into(),
            weekday: 1,
            on: true,
            overlap: false,
        };
        save(&mut schedules, moved(Repeat::Daily, &earlier)).unwrap();
        assert!(!schedules[0].is_due(&now), "its new time passed before it was picked");
        save(&mut schedules, moved(Repeat::Hourly, &earlier)).unwrap();
        assert!(!schedules[0].is_due(&now), "nor once it repeats more often");
    }

    #[test]
    fn a_failed_start_is_kept_to_show_and_a_bad_schedule_is_refused() {
        let config = config_with(vec![schedule(Repeat::Daily, "09:00")]);
        run_due(&config, &at("2026-12-18T09:01"), |_| Err("That project is gone.".into()));
        let mut schedules = config.lock().unwrap().schedules.clone();
        assert_eq!(schedules[0].last_error.as_deref(), Some("That project is gone."));

        let mut input = ScheduleInput {
            id: String::new(),
            name: "Lint".into(),
            project_id: "shop".into(),
            prompt: "Fix lint".into(),
            repeat: Repeat::Daily,
            time: "25:00".into(),
            weekday: 1,
            on: true,
            overlap: false,
        };
        assert!(save(&mut schedules, input.clone()).unwrap_err().contains("09:00"));
        input.time = "7:05".into();
        let id = save(&mut schedules, input).unwrap();
        assert_eq!(schedules.len(), 2);
        assert_eq!(schedules[0].id, id, "sorted by name");
        assert_eq!(schedules[0].time, "07:05", "kept as the screen writes it");
    }

    #[test]
    fn a_run_missed_while_the_mac_slept_starts_once_not_again_minutes_later() {
        let mut daily = schedule(Repeat::Daily, "09:00");
        daily.last_run = Stamp::from_millis(at("2026-12-16T09:00").timestamp().as_millisecond());
        let config = config_with(vec![daily]);
        let mut started = Vec::new();
        for tick in ["2026-12-18T08:45", "2026-12-18T08:45:30", "2026-12-18T09:00", "2026-12-18T09:00:30", "2026-12-19T09:00:30"] {
            run_due(&config, &at(tick), |_| {
                started.push(tick);
                Ok("task".into())
            });
        }
        assert_eq!(started, ["2026-12-18T08:45", "2026-12-19T09:00:30"], "yesterday's missed run stands for today's");

        let mut hourly = schedule(Repeat::Hourly, "00:55");
        hourly.last_run = Stamp::from_millis(at("2026-12-18T09:55").timestamp().as_millisecond());
        let config = config_with(vec![hourly]);
        let mut started = Vec::new();
        for tick in ["2026-12-18T12:20", "2026-12-18T12:50", "2026-12-18T12:55", "2026-12-18T13:55"] {
            run_due(&config, &at(tick), |_| {
                started.push(tick);
                Ok("task".into())
            });
        }
        assert_eq!(started, ["2026-12-18T12:20", "2026-12-18T12:55", "2026-12-18T13:55"], "nearer the missed run, the next still starts");
    }

    #[test]
    fn a_run_caught_up_hours_before_the_next_leaves_the_next_to_start_as_shown() {
        let mut daily = schedule(Repeat::Daily, "09:00");
        daily.last_run = Some(stamp("2026-12-17T09:00:05"));
        let config = config_with(vec![daily]);
        let mut started = Vec::new();
        for tick in ["2026-12-18T21:30", "2026-12-18T21:30:30", "2026-12-19T09:00:30"] {
            run_due(&config, &at(tick), |_| {
                started.push(tick);
                Ok("task".into())
            });
        }
        assert_eq!(started, ["2026-12-18T21:30", "2026-12-19T09:00:30"], "tomorrow's run still starts");

        // Friday 18 December 2026: caught up in the morning, it still starts at five.
        let mut weekly = schedule(Repeat::Weekly, "17:00");
        weekly.weekday = 5;
        weekly.last_run = Some(stamp("2026-12-04T17:00:05"));
        let config = config_with(vec![weekly]);
        assert!(run_due(&config, &at("2026-12-18T10:00"), |_| Ok("task".into())));
        assert_eq!(config.lock().unwrap().schedules[0].next_run(&at("2026-12-18T10:01")), Some(at("2026-12-18T17:00")));
        assert!(run_due(&config, &at("2026-12-18T17:00:30"), |_| Ok("task".into())));
    }

    #[test]
    fn a_run_that_stood_for_the_next_moment_shows_the_one_after_as_next() {
        let mut daily = schedule(Repeat::Daily, "09:00");
        daily.last_run = Some(stamp("2026-12-16T09:00:05"));
        let config = config_with(vec![daily]);
        assert!(run_due(&config, &at("2026-12-18T08:45"), |_| Ok("task".into())));
        assert_eq!(config.lock().unwrap().schedules[0].next_run(&at("2026-12-18T08:46")), Some(at("2026-12-19T09:00")));

        let mut hourly = schedule(Repeat::Hourly, "00:55");
        hourly.last_run = Some(stamp("2026-12-18T09:55:05"));
        let config = config_with(vec![hourly]);
        assert!(run_due(&config, &at("2026-12-18T12:45"), |_| Ok("task".into())));
        assert_eq!(config.lock().unwrap().schedules[0].next_run(&at("2026-12-18T12:46")), Some(at("2026-12-18T13:55")));
    }

    #[test]
    fn run_now_as_the_schedule_comes_due_starts_one_task_not_two() {
        let config = config_with(vec![schedule(Repeat::Daily, "09:00")]);
        let now = at("2026-12-18T09:00:10");
        let mut ticker_started = false;
        let started = run_now(&config, "s", &now, |_| {
            // The ticker looks while Run Now's task is starting.
            ticker_started = run_due(&config, &now, |_| Ok("second".into()));
            Ok("first".into())
        });
        assert_eq!(started, Ok("first".into()));
        assert!(!ticker_started);
        assert_eq!(config.lock().unwrap().schedules[0].last_agent.as_deref(), Some("first"));
        assert!(run_now(&config, "gone", &now, |_| Ok("x".into())).unwrap_err().contains("gone"));
    }

    #[test]
    fn a_schedule_whose_project_was_removed_can_still_be_switched_off() {
        let mut input = ScheduleInput {
            id: "s".into(),
            name: "Nightly".into(),
            project_id: "gone".into(),
            prompt: "Update the dependencies".into(),
            repeat: Repeat::Daily,
            time: "09:00".into(),
            weekday: 1,
            on: true,
            overlap: false,
        };
        assert!(input.check_project(false).is_err(), "it can't be switched on");
        input.on = false;
        assert_eq!(input.check_project(false), Ok(()));
        assert_eq!(input.check_project(true), Ok(()));
    }

    #[test]
    fn a_prompt_is_counted_in_characters_as_the_message_says() {
        let mut input = ScheduleInput {
            id: String::new(),
            name: "Nightly".into(),
            project_id: "shop".into(),
            prompt: "😀".repeat(20_000),
            repeat: Repeat::Daily,
            time: "09:00".into(),
            weekday: 1,
            on: true,
            overlap: false,
        };
        assert_eq!(input.validate(), Ok(()));
        input.prompt = "x".repeat(20_001);
        assert!(input.validate().unwrap_err().contains("20,000 characters"));
    }

    #[test]
    fn a_failed_run_stops_showing_once_the_schedule_is_changed() {
        let mut failed = schedule(Repeat::Daily, "09:00");
        failed.last_error = Some("That project is gone.".into());
        let input = |name: &str, project: &str, time: &str| ScheduleInput {
            id: "s".into(),
            name: name.into(),
            project_id: project.into(),
            prompt: "Update the dependencies".into(),
            repeat: Repeat::Daily,
            time: time.into(),
            weekday: 1,
            on: true,
            overlap: false,
        };
        let mut schedules = vec![failed.clone()];
        save(&mut schedules, input("Renamed", "shop", "9:00")).unwrap();
        assert_eq!(schedules[0].last_error, failed.last_error, "a new name, and the same time written differently, change nothing that failed");
        save(&mut schedules, input("Renamed", "blog", "09:00")).unwrap();
        assert_eq!(schedules[0].last_error, None, "another project may well work");
        let mut schedules = vec![failed];
        save(&mut schedules, input("Nightly", "shop", "10:00")).unwrap();
        assert_eq!(schedules[0].last_error, None, "nor does a new time keep it");
    }

    #[test]
    fn one_schedule_vixen_cant_read_leaves_the_others_and_the_rest_of_the_settings() {
        let good = serde_json::to_value(schedule(Repeat::Daily, "09:00")).unwrap();
        let mut newer = good.clone();
        newer["repeat"] = serde_json::json!("monthly");
        let json = serde_json::json!({ "smtp_port": 2600, "schedules": [newer, good] }).to_string();
        let path = std::env::temp_dir().join(format!("vixen-schedules-{}", std::process::id())).join("config.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, json).unwrap();
        let config = Config::load(&path);
        assert_eq!(config.smtp_port, 2600, "the rest of the settings stay");
        assert_eq!(config.schedules, vec![schedule(Repeat::Daily, "09:00")]);
        config.save();
        let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        assert_eq!(written["schedules"].as_array().map(Vec::len), Some(2), "saving keeps the one it couldn't read: {written}");
        assert!(written["schedules"].as_array().unwrap().contains(&newer));
    }

    #[test]
    fn a_schedule_saved_before_slots_were_kept_loads_and_counts_from_its_last_run() {
        let mut json = serde_json::to_value(schedule(Repeat::Daily, "09:00")).unwrap();
        json.as_object_mut().unwrap().remove("last_slot");
        json["last_run"] = serde_json::json!(Stamp::from_millis(at("2026-12-18T09:00").timestamp().as_millisecond()));
        let old: Schedule = serde_json::from_value(json).unwrap();
        assert_eq!(old.last_slot, None);
        assert!(!old.is_due(&at("2026-12-18T10:00")) && old.is_due(&at("2026-12-19T09:01")));
    }

    #[test]
    fn schedules_saved_before_overlapping_runs_load_without_them_and_saving_keeps_the_choice() {
        let mut json = serde_json::to_value(schedule(Repeat::Daily, "09:00")).unwrap();
        json.as_object_mut().unwrap().remove("overlap");
        let old: Schedule = serde_json::from_value(json).unwrap();
        assert!(!old.overlap);
        let input: ScheduleInput = serde_json::from_value(serde_json::json!({
            "id": "", "name": "Lint", "project_id": "shop", "prompt": "Run the linter", "repeat": "hourly", "time": "09:00", "weekday": 1, "on": true
        }))
        .unwrap();
        assert!(!input.overlap, "an older screen's input leaves it off");
        let mut schedules = Vec::new();
        let id = save(&mut schedules, ScheduleInput { overlap: true, ..input }).unwrap();
        assert!(schedules.iter().find(|saved| saved.id == id).unwrap().overlap);
    }

    #[test]
    fn schedules_read_what_they_write() {
        let saved = schedule(Repeat::Weekly, "09:00");
        let json = serde_json::to_string(&saved).unwrap();
        assert!(json.contains(r#""repeat":"weekly""#), "{json}");
        assert_eq!(serde_json::from_str::<Schedule>(&json).unwrap(), saved);
    }

    #[test]
    fn a_run_is_saved_before_its_task_starts_so_a_crash_doesnt_start_it_twice() {
        let folder = std::env::temp_dir().join(format!("vixen-schedule-crash-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.json");
        let mut config = Config::load(&path);
        config.schedules = vec![schedule(Repeat::Daily, "09:00")];
        let config = Mutex::new(config);
        let now = at("2026-12-18T09:00:05");
        let due_on_disk = || Config::load(&path).schedules.iter().any(|schedule| schedule.is_due(&now));
        config.lock().unwrap().save();
        assert!(due_on_disk());
        let mut starts = 0;
        run_due(&config, &now, |_| {
            starts += 1;
            assert!(!due_on_disk(), "a Vixen opened now leaves it");
            Ok("agent-1".into())
        });
        assert_eq!(starts, 1);
        std::fs::remove_dir_all(folder).unwrap();
    }
}

//! Deleting tasks archived long ago: when the user asks in Settings › Storage, and by itself
//! once a day when they chose an age there. A deleted task is gone for good, with its branch and
//! conversation, so what Vixen does by itself keeps these rules:
//!
//! - Nothing goes while the setting is Never. It's looked at again right before each task.
//! - Only a task that has been in the archive that long goes. A date that can't be right (in the
//!   future, or from before the task was made) means keep. A task file without a readable date
//!   never loads, so it's never deleted either.
//! - A task goes only while it's marked as being discarded, which restoring, archiving and
//!   deleting it also need, and only if it's still due once marked. So a task being restored
//!   stays, and is marked by one of them at a time. What takes long, as asking a remote, is done
//!   before marking, so a restore is hardly ever turned away.
//! - Work that is nowhere else stays: commits that are neither in the base branch nor on the
//!   remote, changes that were never committed, and files still in its folder. Whenever git can't
//!   tell, the task stays. Settings › Storage says why.
//! - A task another one builds on, belongs to or waits for stays until that one is gone.
//! - A task that fails doesn't stop the others, and is tried again only the next day.
//! - A clock that just jumped isn't believed (see `Rhythm`).
//!
//! When the user asks, they were told that the work goes too, so only the work rule is left out.

use super::{Agent, AgentManager, AgentStatus, Alert, Arc, DISCARDING, HashMap, Project, Role, Saved, Stamp, archive, git, json};
use serde::Serialize;
use std::collections::HashSet;
use std::time::Duration;

/// How long after Vixen starts it first looks, so opening it isn't slowed down.
const FIRST_LOOK: Duration = Duration::from_mins(1);

/// How often Vixen looks whether it's time. Short, since waiting stops while the Mac sleeps.
const LOOK_EVERY: Duration = Duration::from_mins(10);

/// How long between two clean-ups by itself.
const EVERY: Duration = Duration::from_hours(24);

/// How far the clock may move apart from the time that really passed between two looks. More is a jump.
const JUMP: Duration = Duration::from_hours(1);

/// How long nothing is deleted after the clock jumped, for it to be put right.
const AFTER_A_JUMP: Duration = Duration::from_hours(24);

/// Opened this long after any task last changed, Vixen can't tell a wrong clock from having been closed.
const AWAY: Duration = Duration::from_hours(24);

/// How long nothing is deleted then: a Mac puts a wrong clock right soon after it's online.
const AFTER_AWAY: Duration = Duration::from_hours(1);

/// What clearing out old archived tasks did. Also the "archive-cleaned-up" event.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CleanUp {
    pub removed: usize,
    /// A sentence to show when a task's teardown or removal went wrong.
    pub warning: Option<String>,
}

/// What Vixen would delete by itself now, and which old tasks it keeps.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CleanUpPreview {
    pub deletes: usize,
    pub kept: Vec<KeptTask>,
}

/// An archived task that is old enough to delete, but stays.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct KeptTask {
    pub id: String,
    pub title: String,
    /// Why, as a sentence.
    pub why: String,
}

/// Who a clean-up is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum For {
    /// The user asked, knowing the tasks' work goes too.
    User,
    /// Vixen does it by itself, so work that is nowhere else stays.
    Vixen,
}

/// The time by the clock, and how long the Mac has been on (`clock::since_boot`).
#[derive(Debug, Clone, Copy)]
pub(super) struct Moment {
    pub clock: Stamp,
    pub since_boot: Duration,
}

impl Moment {
    fn now() -> Self {
        Self { clock: Stamp::now(), since_boot: crate::clock::since_boot() }
    }
}

/// When Vixen cleans up by itself: once a day by the time that really passed, asleep too, and
/// not while the clock may be wrong. How old a task is can only be told from the clock.
pub(super) struct Rhythm {
    /// When any task last changed, as of when Vixen opened.
    last_change: Option<Stamp>,
    last_look: Option<Moment>,
    /// Nothing is deleted before the Mac has been on this long.
    held_until: Duration,
    /// When it last cleaned up, and with which age: another one picked is used right away.
    cleaned: Option<(Duration, u32)>,
}

impl Rhythm {
    pub fn new(last_change: Option<Stamp>) -> Self {
        Self { last_change, last_look: None, held_until: Duration::ZERO, cleaned: None }
    }

    /// Whether to clean up at `now`, with tasks deleted after `days` days. Counts as done if so.
    pub fn is_time(&mut self, now: Moment, days: Option<u32>) -> bool {
        match self.last_look.replace(now) {
            None => {
                if self.last_change.is_some_and(|change| millis_between(change, now.clock) > as_millis(AWAY)) {
                    self.held_until = now.since_boot + AFTER_AWAY;
                }
            }
            Some(last) => {
                let passed = as_millis(now.since_boot.saturating_sub(last.since_boot));
                if (millis_between(last.clock, now.clock) - passed).abs() > as_millis(JUMP) {
                    self.held_until = now.since_boot + AFTER_A_JUMP;
                }
            }
        }
        let Some(days) = days else {
            self.cleaned = None;
            return false;
        };
        let done = self.cleaned.is_some_and(|(at, with)| with == days && now.since_boot.saturating_sub(at) < EVERY);
        if done || now.since_boot < self.held_until {
            return false;
        }
        self.cleaned = Some((now.since_boot, days));
        true
    }
}

fn as_millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn millis_between(from: Stamp, to: Stamp) -> i64 {
    to.millis().saturating_sub(from.millis())
}

/// The milliseconds `days` days before `now`.
fn days_before(now: Stamp, days: u32) -> i64 {
    now.millis() - i64::from(days) * 86_400_000
}

/// Whether `agent` is a task of the archive's list, put away more than `days` days before `now`.
fn is_due(agents: &HashMap<String, Saved>, agent: &Agent, now: Stamp, days: u32) -> bool {
    agent.restoring.is_none()
        && !archive::is_with_its_task(agents, agent)
        && agent.archived.as_ref().is_some_and(|archived| {
            // Archived before it was made: the clock was wrong, so its age is unknown.
            archived.step != archive::Step::Saving && archived.at >= agent.created_at && archived.at.millis() < days_before(now, days)
        })
}

/// Task `id` with its workers and reviewers, and theirs: they're deleted with it.
fn team<'a>(agents: &'a HashMap<String, Saved>, id: &str) -> Vec<&'a Agent> {
    let mut team: Vec<&Agent> = agents.get(id).map(|saved| &saved.agent).into_iter().collect();
    let mut next = 0;
    while let Some(parent) = team.get(next).map(|agent| agent.id.as_str()) {
        let children = agents.values().map(|saved| &saved.agent).filter(|agent| agent.parent_id.as_deref() == Some(parent));
        let new: Vec<&Agent> = children.filter(|child| !team.iter().any(|member| member.id == child.id)).collect();
        team.extend(new);
        next += 1;
    }
    team
}

/// The task that still needs task `id`: a worker or reviewer of it that is open, or a task,
/// archived ones too, that builds on it, merges into its branch or waits for it. `gone` are
/// tasks deleted before it.
fn needed_by<'a>(agents: &'a HashMap<String, Saved>, id: &str, gone: &HashSet<String>) -> Option<&'a Agent> {
    let team = team(agents, id);
    if let Some(open) = team.iter().find(|member| member.id != id && member.archived.is_none()) {
        return Some(open);
    }
    let needs = |other: &Agent, member: &Agent| {
        let waits = other.status == AgentStatus::Queued && other.after.as_deref() == Some(&member.id);
        // A reviewer's branch is its author's, and stays when it goes.
        let into_its_branch = member.role != Role::Reviewer && other.project_id == member.project_id && other.base_branch == member.branch;
        waits || into_its_branch || other.stacked_on.as_deref() == Some(&member.id)
    };
    agents
        .values()
        .map(|saved| &saved.agent)
        .filter(|other| !gone.contains(&other.id) && !team.iter().any(|member| member.id == other.id))
        .find(|other| team.iter().any(|member| needs(other, member)))
}

/// Why deleting `agent` would lose work that is nowhere else, or None when it wouldn't. With
/// `ask`, its remote is asked whether it still has the branch.
fn work_at_risk(agent: &Agent, project: Option<&Project>, ask: bool) -> Option<String> {
    // It only read its author's work.
    if agent.role == Role::Reviewer {
        return None;
    }
    if agent.archived.as_ref().is_some_and(|archived| archived.work.is_some()) {
        return Some("It has changes that were never committed.".into());
    }
    let is_empty = match std::fs::read_dir(&agent.worktree) {
        Ok(mut entries) => entries.next().is_none(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    };
    if !is_empty {
        return Some(format!("There are still files in {}.", agent.worktree.display()));
    }
    // Its branch was there before it, and stays.
    if agent.existing_branch {
        return None;
    }
    let Some(project) = project else { return Some("Vixen can't find its project, so it can't check its work.".into()) };
    // One built on another task has that task's branch as its base, also once its work is in the project's.
    let bases = [agent.base_branch.as_str(), project.base_branch.as_str()];
    match git::has_unsaved_commits(&project.path, &agent.branch, &bases, agent.merged, ask) {
        Ok(false) => None,
        Ok(true) => Some(format!("Its commits aren’t in {} or on the remote.", agent.base_branch)),
        Err(_) => Some("Vixen couldn't check its work with git.".into()),
    }
}

/// Which old archived tasks go, those others need after the ones that need them, and which stay.
#[derive(Default)]
struct Sorted {
    goes: Vec<String>,
    kept: Vec<KeptTask>,
}

/// Sort out the tasks `due`, keeping those `at_risk` for the reason given. One deleted since it
/// was found due neither goes nor stays.
fn sort_out(agents: &HashMap<String, Saved>, due: &[String], at_risk: &HashMap<String, String>) -> Sorted {
    let mut sorted = Sorted::default();
    let mut gone = HashSet::new();
    while let Some(next) = due.iter().find(|id| agents.contains_key(*id) && !gone.contains(*id) && !at_risk.contains_key(*id) && needed_by(agents, id, &gone).is_none()) {
        sorted.goes.push(next.clone());
        gone.extend(team(agents, next).into_iter().map(|member| member.id.clone()));
    }
    for id in due.iter().filter(|id| !gone.contains(*id)) {
        let Some(saved) = agents.get(id) else { continue };
        let needed = || needed_by(agents, id, &gone).map(still_needed);
        if let Some(why) = at_risk.get(id).cloned().or_else(needed) {
            sorted.kept.push(KeptTask { id: id.clone(), title: saved.agent.title.clone(), why });
        }
    }
    sorted
}

fn still_needed(by: &Agent) -> String {
    format!("“{}” still needs it.", by.title)
}

impl AgentManager {
    /// Delete old archived tasks once a day, as the user chose in Settings, for as long as Vixen runs.
    pub fn clean_up_by_itself(self: &Arc<Self>) {
        let last_change = self.agents.lock().unwrap().values().map(|saved| saved.agent.updated_at.max(saved.agent.created_at)).max();
        let mut rhythm = Rhythm::new(last_change);
        let manager = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(FIRST_LOOK).await;
            while let Some(manager) = manager.upgrade() {
                manager.clean_up_if_time(&mut rhythm, Moment::now()).await;
                drop(manager);
                tokio::time::sleep(LOOK_EVERY).await;
            }
        });
    }

    /// Clean up if it's time to at `now`, and say once how many tasks went.
    pub(super) async fn clean_up_if_time(&self, rhythm: &mut Rhythm, now: Moment) {
        let days = self.options.lock().unwrap().delete_archived_after;
        let Some(days) = days.filter(|_| rhythm.is_time(now, days)) else { return };
        self.clean_up_failures.lock().unwrap().clear();
        let CleanUp { removed, .. } = self.clean_up(now.clock, days, For::Vixen).await;
        if removed > 0 {
            let tasks = if removed == 1 { "task" } else { "tasks" };
            self.host.notify(Alert::CleanedUp, &format!("Deleted {removed} archived {tasks}"), &format!("Archived more than {days} days ago."));
            self.host.emit("archive-cleaned-up", json!(CleanUp { removed, warning: None }));
        }
    }

    /// Delete the tasks archived more than `days` days ago, as Delete does one: their
    /// branches, conversations and images go, work that is nowhere else too.
    pub async fn clean_up_archived(&self, days: u32) -> CleanUp {
        self.clean_up(Stamp::now(), days, For::User).await
    }

    /// What Vixen would delete by itself now if the user chose `days` days, and what it would keep.
    pub async fn clean_up_preview(&self, days: u32) -> CleanUpPreview {
        let Sorted { goes, mut kept } = self.old_archived(Stamp::now(), days, For::Vixen).await;
        let failures = self.clean_up_failures.lock().unwrap().clone();
        for id in &goes {
            if let (Some(why), Ok(agent)) = (failures.get(id), self.agent(id)) {
                kept.push(KeptTask { id: id.clone(), title: agent.title, why: why.clone() });
            }
        }
        kept.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));
        CleanUpPreview { deletes: goes.len(), kept }
    }

    /// Sort out the tasks archived more than `days` days before `now`. Asks remotes, so it can take a while.
    async fn old_archived(&self, now: Stamp, days: u32, who: For) -> Sorted {
        let mut due: Vec<String> = {
            let agents = self.agents.lock().unwrap();
            agents.values().filter(|saved| is_due(&agents, &saved.agent, now, days)).map(|saved| saved.agent.id.clone()).collect()
        };
        due.sort();
        let mut at_risk = HashMap::new();
        if who == For::Vixen {
            for id in &due {
                if let Some(why) = self.team_at_risk(id, true).await {
                    at_risk.insert(id.clone(), why);
                }
            }
        }
        sort_out(&self.agents.lock().unwrap(), &due, &at_risk)
    }

    /// Why deleting task `id`, with its workers and reviewers, would lose work, if it would.
    async fn team_at_risk(&self, id: &str, ask: bool) -> Option<String> {
        let team: Vec<Agent> = team(&self.agents.lock().unwrap(), id).into_iter().cloned().collect();
        let team: Vec<(Agent, Option<Project>)> = team.into_iter().map(|agent| (agent.clone(), self.project(&agent.project_id).ok())).collect();
        tokio::task::spawn_blocking(move || team.iter().find_map(|(agent, project)| work_at_risk(agent, project.as_ref(), ask)))
            .await
            .unwrap_or_else(|_| Some("Vixen couldn't check its work.".into()))
    }

    /// Delete the tasks archived more than `days` days before `now`, one after another.
    async fn clean_up(&self, now: Stamp, days: u32, who: For) -> CleanUp {
        let Sorted { goes, kept } = self.old_archived(now, days, who).await;
        let mut removed = 0;
        let mut warnings: Vec<String> = kept.iter().map(|task| format!("“{}” stays. {}", task.title, task.why)).collect();
        for id in goes {
            match self.delete_if_still_due(&id, now, days, who).await {
                Ok(None) => {}
                Ok(Some(warning)) => {
                    removed += 1;
                    warnings.extend(warning);
                }
                Err(error) => {
                    if who == For::Vixen {
                        self.clean_up_failures.lock().unwrap().insert(id, format!("Vixen couldn't delete it: {error}"));
                    }
                    warnings.push(error);
                }
            }
        }
        CleanUp { removed, warning: (!warnings.is_empty()).then(|| warnings.join(" ")) }
    }

    /// Delete old archived task `id`, unless something changed since it was sorted out. Returns
    /// what `discard` does, or None when the task stays.
    pub(super) async fn delete_if_still_due(&self, id: &str, now: Stamp, days: u32, who: For) -> Result<Option<Option<String>>, String> {
        // Being restored or deleted already: whoever marked it goes first.
        let Ok(_discarding) = self.start_git_work_now(id, DISCARDING) else { return Ok(None) };
        if who == For::Vixen && self.team_at_risk(id, false).await.is_some() {
            return Ok(None);
        }
        let still_due = {
            let agents = self.agents.lock().unwrap();
            agents.get(id).is_some_and(|saved| is_due(&agents, &saved.agent, now, days)) && needed_by(&agents, id, &HashSet::new()).is_none()
        };
        // Turned off, or set to another age, while the tasks before it were deleted.
        let wanted = who == For::User || self.options.lock().unwrap().delete_archived_after == Some(days);
        if !still_due || !wanted {
            return Ok(None);
        }
        self.discard_held(id).await.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_deleted_since_it_was_found_due_is_passed_over() {
        let sorted = sort_out(&HashMap::new(), &["deleted".into()], &HashMap::new());
        assert!(sorted.goes.is_empty() && sorted.kept.is_empty());
    }

    const HOUR: u64 = 3600;
    const DAY: u64 = 24 * HOUR;

    /// `clock` seconds after a morning in 2026, with the Mac on for `since_boot` seconds.
    fn moment(clock: u64, since_boot: u64) -> Moment {
        Moment { clock: at(clock), since_boot: Duration::from_secs(since_boot) }
    }

    fn at(seconds: u64) -> Stamp {
        Stamp::from_millis(1_797_325_445_000 + i64::try_from(seconds).unwrap() * 1000).unwrap()
    }

    #[test]
    fn it_cleans_up_once_a_day_and_right_after_another_age_is_picked() {
        let mut rhythm = Rhythm::new(Some(at(0)));
        assert!(rhythm.is_time(moment(60, 60), Some(30)), "shortly after Vixen starts");
        assert!(!rhythm.is_time(moment(660, 660), Some(30)), "a failure isn't tried again on the next look");
        assert!(rhythm.is_time(moment(1260, 1260), Some(7)));
        assert!(!rhythm.is_time(moment(DAY, DAY), Some(7)));
        assert!(rhythm.is_time(moment(DAY + 1260, DAY + 1260), Some(7)), "a day later");
    }

    #[test]
    fn it_is_never_time_while_the_setting_is_never() {
        let mut rhythm = Rhythm::new(Some(at(0)));
        for day in 0..100 {
            assert!(!rhythm.is_time(moment(day * DAY, day * DAY), None));
        }
        assert!(rhythm.is_time(moment(99 * DAY + 600, 99 * DAY + 600), Some(30)), "turned on, it doesn't wait a day");
    }

    #[test]
    fn a_mac_that_slept_for_days_cleans_up_once_awake() {
        let mut rhythm = Rhythm::new(Some(at(0)));
        assert!(rhythm.is_time(moment(60, 60), Some(30)));
        assert!(rhythm.is_time(moment(9 * DAY, 9 * DAY), Some(30)), "the time since boot went on as the clock did");
        assert!(!rhythm.is_time(moment(9 * DAY + 600, 9 * DAY + 600), Some(30)), "once, not once for each day");
    }

    #[test]
    fn a_clock_that_jumps_is_not_believed_for_a_day() {
        for jumped in [400 * DAY, 2 * DAY + 3 * HOUR] {
            let mut rhythm = Rhythm::new(Some(at(0)));
            assert!(rhythm.is_time(moment(60, 60), Some(30)));
            assert!(!rhythm.is_time(moment(jumped, 2 * DAY), Some(30)), "the clock went further than the time that passed");
            assert!(!rhythm.is_time(moment(jumped + 23 * HOUR, 2 * DAY + 23 * HOUR), Some(30)));
            // Put right: that's a jump too.
            assert!(!rhythm.is_time(moment(3 * DAY, 3 * DAY), Some(30)));
            assert!(rhythm.is_time(moment(4 * DAY, 4 * DAY), Some(30)));
        }
    }

    #[test]
    fn a_clock_far_past_the_last_change_waits_an_hour_after_vixen_starts() {
        let mut rhythm = Rhythm::new(Some(at(0)));
        assert!(!rhythm.is_time(moment(400 * DAY, 60), Some(30)), "wrong, or Vixen was closed for a year");
        assert!(!rhythm.is_time(moment(400 * DAY + 600, 660), Some(30)));
        assert!(rhythm.is_time(moment(400 * DAY + HOUR, 60 + HOUR), Some(30)), "still the same an hour later");
    }

    #[test]
    fn thirty_days_before_is_counted_in_whole_days() {
        let now = Stamp::from_millis(100 * 86_400_000).unwrap();
        assert_eq!(days_before(now, 30), 70 * 86_400_000);
    }
}

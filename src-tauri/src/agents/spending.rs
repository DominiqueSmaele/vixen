//! What agents spent, by day, project, provider and model, and each task's cost and whether it
//! was merged, so the usage card can add up a week and the usage history any stretch of days.
//! An agent only keeps what it spent in all, without dates; this ledger dates each turn's
//! cost as it comes, from the version that started keeping it.

use std::collections::{HashMap, HashSet};

use jiff::ToSpan;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

/// How long a day's spending is kept: long enough for a year of history.
pub const KEEP_DAYS: i64 = 366;
/// The days a week adds up: today and the six before it.
const WEEK_DAYS: i64 = 7;
/// Tasks kept at most, the most recently busy ones.
const KEEP_TASKS: usize = 2000;
/// Tasks the history lists, the costliest first.
const TOP_TASKS: usize = 10;

/// What was spent on one day, in one project, on one provider and model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spent {
    /// The day where Vixen ran, as `2026-12-18`.
    pub day: String,
    pub project_id: String,
    /// A provider id from Settings: `claude_code` for Claude Code's own sign-in.
    pub provider: String,
    /// Empty is the provider's default model.
    #[serde(default)]
    pub model: String,
    /// The task it was spent on; empty in ledgers saved before tasks were dated.
    #[serde(default)]
    pub task_id: String,
    pub cost_usd: f64,
}

/// How a task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Outcome {
    Merged,
    Discarded,
}

/// One task's cost in all, and how it ended once it has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: String,
    pub title: String,
    pub project_id: String,
    pub cost_usd: f64,
    /// The last day it spent anything or ended.
    pub last_day: String,
    #[serde(default)]
    pub outcome: Option<Outcome>,
    /// The day it ended.
    #[serde(default)]
    pub ended_on: Option<String>,
}

/// What the code map saved on one day, in one project: tokens agents didn't read, and their price.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedDay {
    pub day: String,
    pub project_id: String,
    pub tokens: i64,
    pub cost_usd: f64,
}

/// A reply the user rated, and the model that wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rated {
    /// The day it was rated.
    pub day: String,
    pub agent_id: String,
    /// The reply's entry in that agent's transcript.
    pub entry: usize,
    pub provider: String,
    /// Empty is the provider's default model.
    pub model: String,
    pub good: bool,
}

/// Every day's spending Vixen still keeps, saved as `spending.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub days: Vec<Spent>,
    #[serde(default)]
    pub tasks: Vec<TaskRecord>,
    #[serde(default)]
    pub code_map: Vec<SavedDay>,
    /// Empty in ledgers saved before replies could be rated.
    #[serde(default)]
    pub ratings: Vec<Rated>,
}

/// What the code map saved over some days: tokens agents didn't have to read, and about what they'd have cost.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CodeMapSaved {
    #[ts(type = "number")]
    pub tokens: i64,
    pub cost_usd: f64,
}

/// What a turn cost, and whose it was.
pub struct Turn<'a> {
    pub project_id: &'a str,
    pub provider: &'a str,
    pub model: &'a str,
    pub task_id: &'a str,
    pub title: &'a str,
    pub cost_usd: f64,
}

/// One project's, provider's or model's part of the spending. A model's id is
/// `provider/model`, with nothing after the slash for the provider's default.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Share {
    pub id: String,
    pub cost_usd: f64,
}

/// How many of a model's replies the user rated good and bad. Its id is as in `Share`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ModelRating {
    pub id: String,
    pub good: u32,
    pub bad: u32,
}

/// The last seven days' spending, most first, for the usage card.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Spending {
    /// The first day counted, as `2026-12-12`.
    pub since: String,
    pub total_usd: f64,
    pub projects: Vec<Share>,
    pub providers: Vec<Share>,
    pub code_map: CodeMapSaved,
}

/// What one day cost.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DayCost {
    pub day: String,
    pub cost_usd: f64,
}

/// A task in the usage history: what it cost in all, and how it ended.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TaskCost {
    pub id: String,
    pub title: String,
    pub project_id: String,
    pub cost_usd: f64,
    pub outcome: Option<Outcome>,
}

/// The spending of a stretch of days and how its tasks ended, for the usage history.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct History {
    /// The first day counted, as `2026-11-20`.
    pub since: String,
    /// Every day to today, the ones nothing was spent on too: from `since`, or from the first
    /// day Vixen recorded spending when that's later, so days before it don't look like none.
    pub days: Vec<DayCost>,
    pub total_usd: f64,
    pub projects: Vec<Share>,
    pub providers: Vec<Share>,
    pub models: Vec<Share>,
    /// The costliest tasks that were busy in these days.
    pub tasks: Vec<TaskCost>,
    /// What was spent in these days before Vixen counted spending by task, so on none of `tasks`.
    pub before_tasks_usd: f64,
    /// Tasks that ended in these days: merged, or thrown away.
    pub merged: u32,
    pub discarded: u32,
    pub code_map: CodeMapSaved,
    /// The replies rated in these days, by model, the most rated first.
    pub ratings: Vec<ModelRating>,
}

fn date(day: &str) -> Option<Date> {
    day.parse().ok()
}

/// The first day of the `days` up to `today`.
fn first_day(today: &str, days: i64) -> Option<Date> {
    date(today).and_then(|today| today.checked_sub((days - 1).days()).ok())
}

/// Each key's part of what was spent, most first.
fn shares<'a>(counted: &[&'a Spent], key: impl Fn(&'a Spent) -> String) -> Vec<Share> {
    let mut shares: Vec<Share> = Vec::new();
    for spent in counted {
        let id = key(spent);
        match shares.iter_mut().find(|share| share.id == id) {
            Some(share) => share.cost_usd += spent.cost_usd,
            None => shares.push(Share { id, cost_usd: spent.cost_usd }),
        }
    }
    shares.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd).then_with(|| a.id.cmp(&b.id)));
    shares
}

impl Ledger {
    /// Add what a turn cost today, and forget days too old for any history.
    pub fn add(&mut self, today: &str, cost: &Turn) {
        if cost.cost_usd <= 0.0 || !cost.cost_usd.is_finite() {
            return;
        }
        let same = |spent: &&mut Spent| {
            spent.day == today && spent.project_id == cost.project_id && spent.provider == cost.provider && spent.model == cost.model && spent.task_id == cost.task_id
        };
        if let Some(spent) = self.days.iter_mut().find(same) {
            spent.cost_usd += cost.cost_usd;
        } else {
            self.days.push(Spent {
                day: today.into(),
                project_id: cost.project_id.into(),
                provider: cost.provider.into(),
                model: cost.model.into(),
                task_id: cost.task_id.into(),
                cost_usd: cost.cost_usd,
            });
        }
        let task = self.task(today, cost.task_id, cost.title, cost.project_id);
        task.cost_usd += cost.cost_usd;
        self.forget_old(today);
    }

    /// Note that a task ended today: merged or thrown away. Only its first ending counts.
    pub fn end(&mut self, today: &str, task_id: &str, title: &str, project_id: &str, outcome: Outcome) {
        let task = self.task(today, task_id, title, project_id);
        if task.outcome.is_none() {
            task.outcome = Some(outcome);
            task.ended_on = Some(today.into());
        }
        self.forget_old(today);
    }

    /// Add what the code map saved an agent today: negative when it read what a lookup stood in for after all.
    pub fn add_saved(&mut self, today: &str, project_id: &str, tokens: i64, cost_usd: f64) {
        if tokens == 0 {
            return;
        }
        let cost_usd = if cost_usd.is_finite() { cost_usd } else { 0.0 };
        if let Some(saved) = self.code_map.iter_mut().find(|saved| saved.day == today && saved.project_id == project_id) {
            saved.tokens += tokens;
            saved.cost_usd += cost_usd;
        } else {
            self.code_map.push(SavedDay { day: today.into(), project_id: project_id.into(), tokens, cost_usd });
        }
        self.forget_old(today);
    }

    /// Rate an agent's reply, in place of an earlier rating of it; None takes that back.
    pub fn rate(&mut self, today: &str, agent_id: &str, entry: usize, provider: &str, model: &str, good: Option<bool>) {
        self.ratings.retain(|rated| rated.agent_id != agent_id || rated.entry != entry);
        if let Some(good) = good {
            self.ratings.push(Rated { day: today.into(), agent_id: agent_id.into(), entry, provider: provider.into(), model: model.into(), good });
        }
        self.forget_old(today);
    }

    /// The ratings given on the days `in_range` takes, by model, the most rated first.
    fn rated(&self, in_range: impl Fn(&str) -> bool) -> Vec<ModelRating> {
        let mut models: Vec<ModelRating> = Vec::new();
        for rated in self.ratings.iter().filter(|rated| in_range(&rated.day)) {
            let id = format!("{}/{}", rated.provider, rated.model);
            let at = models.iter().position(|model| model.id == id).unwrap_or_else(|| {
                models.push(ModelRating { id, good: 0, bad: 0 });
                models.len() - 1
            });
            let count = if rated.good { &mut models[at].good } else { &mut models[at].bad };
            *count += 1;
        }
        models.sort_by(|a, b| (b.good + b.bad).cmp(&(a.good + a.bad)).then_with(|| a.id.cmp(&b.id)));
        models
    }

    /// What the code map saved from `days` ago to today. A stretch where agents read more than
    /// lookups stood in for saved nothing, rather than less than nothing.
    fn saved(&self, today: &str, days: i64) -> CodeMapSaved {
        let since = first_day(today, days);
        let counted = self.code_map.iter().filter(|saved| since.zip(date(&saved.day)).is_some_and(|(since, day)| day >= since && saved.day.as_str() <= today));
        let (tokens, cost_usd) = counted.fold((0, 0.0), |(tokens, cost), saved| (tokens + saved.tokens, cost + saved.cost_usd));
        if tokens <= 0 { CodeMapSaved::default() } else { CodeMapSaved { tokens, cost_usd: cost_usd.max(0.0) } }
    }

    /// The task's record, made if it has none, as busy today.
    fn task(&mut self, today: &str, id: &str, title: &str, project_id: &str) -> &mut TaskRecord {
        let at = if let Some(at) = self.tasks.iter().position(|task| task.id == id) {
            at
        } else {
            self.tasks.push(TaskRecord {
                id: id.into(),
                title: String::new(),
                project_id: project_id.into(),
                cost_usd: 0.0,
                last_day: String::new(),
                outcome: None,
                ended_on: None,
            });
            self.tasks.len() - 1
        };
        let task = &mut self.tasks[at];
        task.last_day = today.into();
        if !title.is_empty() {
            task.title = title.into();
        }
        task
    }

    fn forget_old(&mut self, today: &str) {
        if let Some(oldest) = first_day(today, KEEP_DAYS) {
            self.days.retain(|spent| date(&spent.day).is_some_and(|day| day >= oldest));
            self.tasks.retain(|task| date(&task.last_day).is_some_and(|day| day >= oldest));
            self.code_map.retain(|saved| date(&saved.day).is_some_and(|day| day >= oldest));
            self.ratings.retain(|rated| date(&rated.day).is_some_and(|day| day >= oldest));
        }
        if self.tasks.len() > KEEP_TASKS {
            self.tasks.sort_by(|a, b| b.last_day.cmp(&a.last_day));
            self.tasks.truncate(KEEP_TASKS);
        }
    }

    /// The spending from `days` ago to today.
    fn counted(&self, today: &str, days: i64) -> (Option<Date>, Vec<&Spent>) {
        let since = first_day(today, days);
        let counted = self.days.iter().filter(|spent| since.zip(date(&spent.day)).is_some_and(|(since, day)| day >= since && spent.day.as_str() <= today)).collect();
        (since, counted)
    }

    /// Today's and the six days before's spending, by project and by provider.
    pub fn week(&self, today: &str) -> Spending {
        let (since, counted) = self.counted(today, WEEK_DAYS);
        Spending {
            since: since.map(|day| day.to_string()).unwrap_or_default(),
            total_usd: counted.iter().map(|spent| spent.cost_usd).sum(),
            projects: shares(&counted, |spent| spent.project_id.clone()),
            providers: shares(&counted, |spent| spent.provider.clone()),
            code_map: self.saved(today, WEEK_DAYS),
        }
    }

    /// The last `days` days, today among them: each day's spending, by project, provider,
    /// model and task, and how many tasks were merged or thrown away.
    pub fn history(&self, today: &str, days: i64) -> History {
        let days = days.clamp(1, KEEP_DAYS);
        let (since, counted) = self.counted(today, days);
        let in_range = |day: &str| since.zip(date(day)).is_some_and(|(since, date)| date >= since && day <= today);
        let first_recorded = self.days.iter().filter_map(|spent| date(&spent.day)).min();
        let start = since.map(|since| first_recorded.map_or(since, |first| first.max(since)));
        let mut each_day = Vec::new();
        if let (Some(mut day), Some(last)) = (start, date(today)) {
            while day <= last {
                let name = day.to_string();
                let cost_usd = counted.iter().filter(|spent| spent.day == name).map(|spent| spent.cost_usd).sum();
                each_day.push(DayCost { day: name, cost_usd });
                let Ok(next) = day.tomorrow() else { break };
                day = next;
            }
        }
        // What each task spent on these days, not in all: one that spent weeks ago and ended
        // today spent nothing this week. A task from before tasks were dated counts as it did.
        let mut spent_in_range: HashMap<&str, f64> = HashMap::new();
        for spent in counted.iter().filter(|spent| !spent.task_id.is_empty()) {
            *spent_in_range.entry(spent.task_id.as_str()).or_default() += spent.cost_usd;
        }
        let dated: HashSet<&str> = self.days.iter().map(|spent| spent.task_id.as_str()).filter(|id| !id.is_empty()).collect();
        let cost_of = |task: &TaskRecord| {
            if dated.contains(task.id.as_str()) {
                spent_in_range.get(task.id.as_str()).copied().unwrap_or(0.0)
            } else if in_range(&task.last_day) {
                task.cost_usd
            } else {
                0.0
            }
        };
        let mut tasks: Vec<(&TaskRecord, f64)> = self.tasks.iter().map(|task| (task, cost_of(task))).filter(|(_, cost)| *cost > 0.0).collect();
        // Undated spending, less what tasks from before tasks were dated already count as theirs.
        let undated: f64 = counted.iter().filter(|spent| spent.task_id.is_empty()).map(|spent| spent.cost_usd).sum();
        let undated_tasks: f64 = tasks.iter().filter(|(task, _)| !dated.contains(task.id.as_str())).map(|(_, cost)| cost).sum();
        let before_tasks_usd = (undated - undated_tasks).max(0.0);
        tasks.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
        let ended = |outcome: Outcome| {
            let count = self.tasks.iter().filter(|task| task.outcome == Some(outcome) && task.ended_on.as_deref().is_some_and(in_range)).count();
            u32::try_from(count).unwrap_or(u32::MAX)
        };
        History {
            since: since.map(|day| day.to_string()).unwrap_or_default(),
            days: each_day,
            total_usd: counted.iter().map(|spent| spent.cost_usd).sum(),
            projects: shares(&counted, |spent| spent.project_id.clone()),
            providers: shares(&counted, |spent| spent.provider.clone()),
            models: shares(&counted, |spent| format!("{}/{}", spent.provider, spent.model)),
            tasks: tasks
                .into_iter()
                .take(TOP_TASKS)
                .map(|(task, cost_usd)| TaskCost { id: task.id.clone(), title: task.title.clone(), project_id: task.project_id.clone(), cost_usd, outcome: task.outcome })
                .collect(),
            before_tasks_usd,
            merged: ended(Outcome::Merged),
            discarded: ended(Outcome::Discarded),
            code_map: self.saved(today, days),
            ratings: self.rated(in_range),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(ledger: &mut Ledger, day: &str, project_id: &str, provider: &str, cost_usd: f64) {
        ledger.add(day, &Turn { project_id, provider, model: "", task_id: "t", title: "A task", cost_usd });
    }

    #[test]
    fn a_week_adds_up_the_last_seven_days_by_project_and_by_provider() {
        let mut ledger = Ledger::default();
        add(&mut ledger, "2026-12-18", "shop", "claude_code", 1.5);
        add(&mut ledger, "2026-12-18", "shop", "claude_code", 0.5);
        add(&mut ledger, "2026-12-15", "blog", "openrouter", 3.0);
        add(&mut ledger, "2026-12-12", "shop", "openrouter", 1.0);
        add(&mut ledger, "2026-12-11", "shop", "claude_code", 9.0);
        add(&mut ledger, "2026-12-18", "shop", "codex", 0.0);

        assert_eq!(ledger.days.len(), 4, "same day, project and provider share a line; nothing spent adds none");
        let week = ledger.week("2026-12-18");
        assert_eq!(week.since, "2026-12-12");
        assert!((week.total_usd - 6.0).abs() < 1e-9, "the 11th is a day too early: {week:?}");
        assert_eq!(week.projects, [Share { id: "blog".into(), cost_usd: 3.0 }, Share { id: "shop".into(), cost_usd: 3.0 }]);
        assert_eq!(week.providers, [Share { id: "openrouter".into(), cost_usd: 4.0 }, Share { id: "claude_code".into(), cost_usd: 2.0 }]);
    }

    #[test]
    fn days_too_old_for_any_week_are_forgotten_and_a_saved_ledger_reads_back() {
        let mut ledger = Ledger::default();
        add(&mut ledger, "2025-10-01", "shop", "claude_code", 1.0);
        add(&mut ledger, "2026-12-18", "shop", "claude_code", 1.0);
        assert_eq!(ledger.days.iter().map(|spent| spent.day.as_str()).collect::<Vec<_>>(), ["2026-12-18"]);

        let saved = r#"{"days":[{"day":"2026-12-17","project_id":"shop","provider":"claude_code","cost_usd":0.25}]}"#;
        let read: Ledger = serde_json::from_str(saved).unwrap();
        assert!((read.week("2026-12-18").total_usd - 0.25).abs() < 1e-9);
        assert_eq!(serde_json::from_str::<Ledger>("{}").unwrap(), Ledger::default(), "an empty file reads as nothing spent");
    }

    #[test]
    fn a_history_adds_up_each_day_model_and_task_and_counts_how_tasks_ended() {
        let mut ledger = Ledger::default();
        let cost = |task_id, model, cost_usd| Turn { project_id: "shop", provider: "claude_code", model, task_id, title: "", cost_usd };
        ledger.add("2026-12-16", &Turn { title: "Fix the cart", ..cost("cart", "opus", 2.0) });
        ledger.add("2026-12-18", &cost("cart", "opus", 1.0));
        ledger.add("2026-12-18", &Turn { title: "Add RSS", ..cost("rss", "", 0.5) });
        ledger.add("2026-12-01", &Turn { title: "Old work", ..cost("old", "opus", 9.0) });
        ledger.end("2026-12-18", "cart", "", "shop", Outcome::Merged);
        ledger.end("2026-12-18", "cart", "", "shop", Outcome::Discarded);
        ledger.end("2026-12-17", "rss", "Add RSS", "shop", Outcome::Discarded);
        ledger.end("2026-12-17", "quiet", "Spent nothing", "shop", Outcome::Merged);

        let history = ledger.history("2026-12-18", 3);
        assert_eq!(history.since, "2026-12-16");
        assert_eq!(
            history.days,
            [DayCost { day: "2026-12-16".into(), cost_usd: 2.0 }, DayCost { day: "2026-12-17".into(), cost_usd: 0.0 }, DayCost { day: "2026-12-18".into(), cost_usd: 1.5 }]
        );
        assert!((history.total_usd - 3.5).abs() < 1e-9);
        assert_eq!(history.models, [Share { id: "claude_code/opus".into(), cost_usd: 3.0 }, Share { id: "claude_code/".into(), cost_usd: 0.5 }]);
        assert_eq!(
            history.tasks.iter().map(|task| (task.title.as_str(), task.cost_usd, task.outcome)).collect::<Vec<_>>(),
            [("Fix the cart", 3.0, Some(Outcome::Merged)), ("Add RSS", 0.5, Some(Outcome::Discarded))]
        );
        assert_eq!((history.merged, history.discarded), (2, 1), "a task's first ending counts, and one that spent nothing counts too");
        assert_eq!(ledger.history("2026-12-18", 30).tasks.len(), 3, "older tasks show for a longer stretch");
    }

    #[test]
    fn a_task_counts_what_it_spent_in_the_days_shown_not_in_all() {
        let mut ledger = Ledger::default();
        let cost = |task_id, cost_usd| Turn { project_id: "shop", provider: "claude_code", model: "", task_id, title: "Long job", cost_usd };
        ledger.add("2026-11-27", &cost("long", 40.0));
        ledger.add("2026-12-17", &cost("long", 1.5));
        ledger.end("2026-12-18", "long", "", "shop", Outcome::Merged);
        let week = ledger.history("2026-12-18", 7);
        assert_eq!(week.tasks.iter().map(|task| task.cost_usd).collect::<Vec<_>>(), [1.5], "this week's part, under the week's total");
        assert!((week.total_usd - 1.5).abs() < 1e-9);
        assert!((ledger.history("2026-12-18", 30).tasks[0].cost_usd - 41.5).abs() < 1e-9);

        ledger.add("2026-11-27", &cost("old-only", 3.0));
        assert!(ledger.history("2026-12-18", 7).tasks.iter().all(|task| task.id != "old-only"), "it spent nothing this week");
    }

    #[test]
    fn a_task_in_a_ledger_saved_before_tasks_were_dated_counts_its_whole_cost_while_it_was_busy() {
        let saved = r#"{"days":[{"day":"2026-12-17","project_id":"shop","provider":"claude_code","model":"","cost_usd":2.0}],
            "tasks":[{"id":"cart","title":"Fix the cart","project_id":"shop","cost_usd":2.0,"last_day":"2026-12-17"}]}"#;
        let read: Ledger = serde_json::from_str(saved).unwrap();
        assert_eq!(read.days[0].task_id, "");
        assert_eq!(read.history("2026-12-18", 7).tasks.iter().map(|task| (task.id.as_str(), task.cost_usd)).collect::<Vec<_>>(), [("cart", 2.0)]);
    }

    #[test]
    fn a_history_starts_on_the_first_day_vixen_recorded_spending_not_before() {
        let mut ledger = Ledger::default();
        add(&mut ledger, "2026-12-18", "shop", "claude_code", 1.0);
        add(&mut ledger, "2026-12-20", "shop", "claude_code", 2.0);
        let month = ledger.history("2026-12-20", 30);
        assert_eq!(month.since, "2026-11-21", "the stretch asked for");
        assert_eq!(month.days.iter().map(|day| day.day.as_str()).collect::<Vec<_>>(), ["2026-12-18", "2026-12-19", "2026-12-20"]);
        assert_eq!(ledger.history("2026-12-20", 2).days.len(), 2, "a stretch inside what was recorded shows all of it");
        assert_eq!(Ledger::default().history("2026-12-20", 7).days.len(), 7, "with nothing recorded, every day shows empty");
    }

    #[test]
    fn spending_from_before_tasks_were_dated_is_told_apart_from_the_tasks() {
        let saved = r#"{"days":[{"day":"2026-12-18","project_id":"shop","provider":"claude_code","cost_usd":10.0},
            {"day":"2026-12-19","project_id":"shop","provider":"claude_code","cost_usd":5.0}],
            "tasks":[{"id":"cart","title":"Fix the cart","project_id":"shop","cost_usd":4.0,"last_day":"2026-12-19"}]}"#;
        let mut ledger: Ledger = serde_json::from_str(saved).unwrap();
        ledger.add("2026-12-20", &Turn { project_id: "shop", provider: "claude_code", model: "", task_id: "rss", title: "Add RSS", cost_usd: 3.0 });
        let history = ledger.history("2026-12-20", 30);
        assert_eq!(history.tasks.iter().map(|task| (task.id.as_str(), task.cost_usd)).collect::<Vec<_>>(), [("cart", 4.0), ("rss", 3.0)]);
        assert!((history.before_tasks_usd - 11.0).abs() < 1e-9, "15 undated, 4 of it the cart's: {history:?}");
        assert!(ledger.history("2026-12-20", 1).before_tasks_usd.abs() < 1e-9, "today's spending is all on a task");
    }

    #[test]
    fn a_ledger_saved_before_models_and_tasks_reads_back_with_neither() {
        let saved = r#"{"days":[{"day":"2026-12-17","project_id":"shop","provider":"claude_code","cost_usd":0.25}]}"#;
        let read: Ledger = serde_json::from_str(saved).unwrap();
        assert_eq!(read.days[0].model, "");
        assert!(read.tasks.is_empty());
        assert_eq!(read.history("2026-12-18", 7).models, [Share { id: "claude_code/".into(), cost_usd: 0.25 }]);
    }

    #[test]
    fn ratings_count_by_model_once_per_reply_and_can_be_taken_back() {
        let mut ledger = Ledger::default();
        ledger.rate("2026-12-01", "cart", 2, "claude_code", "opus", Some(true));
        ledger.rate("2026-12-18", "cart", 6, "claude_code", "opus", Some(true));
        ledger.rate("2026-12-18", "cart", 6, "claude_code", "opus", Some(false));
        ledger.rate("2026-12-18", "rss", 6, "claude_code", "", Some(true));
        ledger.rate("2026-12-18", "rss", 9, "claude_code", "", Some(true));
        ledger.rate("2026-12-18", "rss", 9, "claude_code", "", None);
        let rating = |id: &str, good, bad| ModelRating { id: id.into(), good, bad };
        assert_eq!(ledger.history("2026-12-18", 30).ratings, [rating("claude_code/opus", 1, 1), rating("claude_code/", 1, 0)]);
        assert_eq!(ledger.history("2026-12-18", 7).ratings, [rating("claude_code/", 1, 0), rating("claude_code/opus", 0, 1)], "only the days shown");

        let old = r#"{"days":[{"day":"2026-12-17","project_id":"shop","provider":"claude_code","cost_usd":0.25}],"tasks":[],"code_map":[]}"#;
        assert!(serde_json::from_str::<Ledger>(old).unwrap().ratings.is_empty(), "a ledger saved before ratings reads back with none");
    }

    #[test]
    fn what_the_code_map_saved_adds_up_by_day_and_never_below_nothing() {
        let mut ledger = Ledger::default();
        ledger.add_saved("2026-12-18", "shop", 12_000, 0.03);
        ledger.add_saved("2026-12-18", "shop", -2_000, -0.005);
        ledger.add_saved("2026-12-10", "blog", 50_000, 0.10);
        ledger.add_saved("2026-12-18", "blog", 0, 1.0);
        assert_eq!(ledger.code_map.len(), 2, "nothing saved adds no line");
        let week = ledger.week("2026-12-18").code_map;
        assert_eq!(week.tokens, 10_000);
        assert!((week.cost_usd - 0.025).abs() < 1e-12);
        assert_eq!(ledger.history("2026-12-18", 30).code_map.tokens, 60_000);

        let mut worse = Ledger::default();
        worse.add_saved("2026-12-18", "shop", -5_000, -0.01);
        assert_eq!(worse.week("2026-12-18").code_map, CodeMapSaved::default());
        assert!(serde_json::from_str::<Ledger>(r#"{"days":[]}"#).unwrap().code_map.is_empty(), "a ledger saved before reads back with nothing saved");
    }
}

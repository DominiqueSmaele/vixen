//! What agents spent, by day, project, provider and model, and each task's cost and whether it
//! was merged, so the usage card can add up a week and the usage history any stretch of days.
//! An agent only keeps what it spent in all, without dates; this ledger dates each turn's
//! cost as it comes, from the version that started keeping it.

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

/// Every day's spending Vixen still keeps, saved as `spending.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub days: Vec<Spent>,
    #[serde(default)]
    pub tasks: Vec<TaskRecord>,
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

/// The last seven days' spending, most first, for the usage card.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Spending {
    /// The first day counted, as `2026-12-12`.
    pub since: String,
    pub total_usd: f64,
    pub projects: Vec<Share>,
    pub providers: Vec<Share>,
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
    /// Every day from `since` to today, the ones nothing was spent on too.
    pub days: Vec<DayCost>,
    pub total_usd: f64,
    pub projects: Vec<Share>,
    pub providers: Vec<Share>,
    pub models: Vec<Share>,
    /// The costliest tasks that were busy in these days.
    pub tasks: Vec<TaskCost>,
    /// Tasks that ended in these days: merged, or thrown away.
    pub merged: u32,
    pub discarded: u32,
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
        let same = |spent: &&mut Spent| spent.day == today && spent.project_id == cost.project_id && spent.provider == cost.provider && spent.model == cost.model;
        if let Some(spent) = self.days.iter_mut().find(same) {
            spent.cost_usd += cost.cost_usd;
        } else {
            self.days.push(Spent { day: today.into(), project_id: cost.project_id.into(), provider: cost.provider.into(), model: cost.model.into(), cost_usd: cost.cost_usd });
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
        }
    }

    /// The last `days` days, today among them: each day's spending, by project, provider,
    /// model and task, and how many tasks were merged or thrown away.
    pub fn history(&self, today: &str, days: i64) -> History {
        let days = days.clamp(1, KEEP_DAYS);
        let (since, counted) = self.counted(today, days);
        let in_range = |day: &str| since.zip(date(day)).is_some_and(|(since, date)| date >= since && day <= today);
        let mut each_day = Vec::new();
        if let (Some(mut day), Some(last)) = (since, date(today)) {
            while day <= last {
                let name = day.to_string();
                let cost_usd = counted.iter().filter(|spent| spent.day == name).map(|spent| spent.cost_usd).sum();
                each_day.push(DayCost { day: name, cost_usd });
                let Ok(next) = day.tomorrow() else { break };
                day = next;
            }
        }
        let mut tasks: Vec<&TaskRecord> = self.tasks.iter().filter(|task| task.cost_usd > 0.0 && in_range(&task.last_day)).collect();
        tasks.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd).then_with(|| a.id.cmp(&b.id)));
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
                .map(|task| TaskCost { id: task.id.clone(), title: task.title.clone(), project_id: task.project_id.clone(), cost_usd: task.cost_usd, outcome: task.outcome })
                .collect(),
            merged: ended(Outcome::Merged),
            discarded: ended(Outcome::Discarded),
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
    fn a_ledger_saved_before_models_and_tasks_reads_back_with_neither() {
        let saved = r#"{"days":[{"day":"2026-12-17","project_id":"shop","provider":"claude_code","cost_usd":0.25}]}"#;
        let read: Ledger = serde_json::from_str(saved).unwrap();
        assert_eq!(read.days[0].model, "");
        assert!(read.tasks.is_empty());
        assert_eq!(read.history("2026-12-18", 7).models, [Share { id: "claude_code/".into(), cost_usd: 0.25 }]);
    }
}

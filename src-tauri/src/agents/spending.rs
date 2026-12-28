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
/// Amounts this close are the same.
const SAME_USD: f64 = 1e-9;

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
    /// By agent, what `days` has of a turn whose end wasn't told yet, so the end counts only the
    /// rest. Empty in ledgers saved when only ended turns were counted.
    #[serde(default)]
    pub open: HashMap<String, Open>,
    /// The daily and weekly limits the user went on over, each for one day.
    #[serde(default)]
    pub lifted: Vec<Lifted>,
}

/// What was counted of an agent's turn while it ran.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// Of the turn that runs now.
    #[serde(default)]
    counted: f64,
    /// It's worked out from tokens, so the turn's end may say it was less.
    #[serde(default)]
    estimate: bool,
    /// Of turns that stopped without telling their cost, as when Vixen closed. The next total
    /// Claude Code reports may have it in it.
    #[serde(default)]
    left: f64,
    /// How much of `left` is in the agent's own cost already. Nothing for what an older Vixen left.
    #[serde(default)]
    in_cost: f64,
}

impl Open {
    /// The turn that runs won't tell its cost anymore. What was counted of it, for the agent's own cost.
    fn leave(&mut self) -> f64 {
        let counted = std::mem::take(&mut self.counted);
        self.left += counted;
        self.in_cost += counted;
        counted
    }
}

/// What the end of a turn says about the agent's own cost, besides the turn's cost itself.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Settled {
    /// The turn told no cost: what was counted while it ran.
    pub unfinished: f64,
    /// The turn's cost has this in it from an earlier one, which the agent's cost has already.
    pub told_again: f64,
}

/// The stretch a spending limit is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Day,
    /// Today and the six days before it, as the usage card adds up.
    Week,
}

/// A limit the user went on over: that amount no longer holds anything on that day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lifted {
    pub day: String,
    pub period: Period,
    pub limit_usd: f64,
}

/// What all agents together may spend, in US dollars; None is no limit.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Limits {
    pub day: Option<f64>,
    pub week: Option<f64>,
}

/// A daily or weekly limit that's used up.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
pub struct Reached {
    pub period: Period,
    pub limit_usd: f64,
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
    /// The daily or weekly limit that holds agents now, if one does.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reached: Option<Reached>,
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

impl Reached {
    /// Why nothing starts, and what the user can do.
    pub fn why(&self) -> String {
        let period = match self.period {
            Period::Day => "daily",
            Period::Week => "weekly",
        };
        format!("Your agents reached the {period} limit of ${:.2}. Go on today anyway, or raise it in Settings, under Agents.", self.limit_usd)
    }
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
            reached: None,
        }
    }

    /// Count part of what the turn agent `id` is in costs, as soon as it's known. `estimate` when
    /// its end may say it was less.
    pub fn charge(&mut self, today: &str, id: &str, cost: &Turn, estimate: bool) {
        if cost.cost_usd <= 0.0 || !cost.cost_usd.is_finite() {
            return;
        }
        let open = self.open.entry(id.into()).or_default();
        open.counted += cost.cost_usd;
        open.estimate = estimate;
        self.add(today, cost);
    }

    /// Agent `id`'s turn ended, and cost `cost` in all: count what wasn't yet.
    pub fn settle(&mut self, today: &str, id: &str, cost: &Turn) -> Settled {
        // An error that says nothing of the cost: what was counted stands, until a total has it.
        if cost.cost_usd <= 0.0 || !cost.cost_usd.is_finite() {
            return Settled { unfinished: self.run_ended(id), told_again: 0.0 };
        }
        let open = self.open.remove(id).unwrap_or_default();
        let mut rest = cost.cost_usd - open.counted;
        // More than this turn's requests told: Claude Code restored what an earlier one spent, which
        // counts already. Without a restored total there's next to nothing here.
        let mut told_again = 0.0;
        if rest > 0.0 {
            told_again = rest.min(open.in_cost);
            rest -= rest.min(open.left);
        }
        if rest > 0.0 {
            self.add(today, &Turn { cost_usd: rest, ..*cost });
        } else if open.estimate {
            self.take_back(today, &Turn { cost_usd: -rest, ..*cost });
        }
        Settled { unfinished: 0.0, told_again }
    }

    /// Agent `id`'s process ended: what was counted of a turn it didn't finish stays spent.
    /// Returns that, for the agent's own cost.
    pub fn run_ended(&mut self, id: &str) -> f64 {
        self.open.get_mut(id).map_or(0.0, Open::leave)
    }

    /// Vixen opened again: no turn runs. `exists` tells the agents there still are. Returns what
    /// was counted of the turn each didn't finish, for the agents' own costs.
    pub fn settle_after_closing(&mut self, exists: impl Fn(&str) -> bool) -> Vec<(String, f64)> {
        self.open.retain(|id, _| exists(id));
        self.open.iter_mut().map(|(id, open)| (id.clone(), open.leave())).filter(|(_, counted)| *counted > 0.0).collect()
    }

    /// Take back what was estimated too high, from the latest days it was counted on.
    fn take_back(&mut self, today: &str, cost: &Turn) {
        let mut much = cost.cost_usd;
        for spent in self.days.iter_mut().rev() {
            let same = spent.project_id == cost.project_id && spent.provider == cost.provider && spent.model == cost.model && spent.task_id == cost.task_id;
            if much > 0.0 && same && spent.day.as_str() <= today {
                let less = much.min(spent.cost_usd);
                spent.cost_usd -= less;
                much -= less;
            }
        }
        self.days.retain(|spent| spent.cost_usd > 0.0);
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == cost.task_id) {
            task.cost_usd = (task.cost_usd - cost.cost_usd).max(0.0);
        }
    }

    /// Each limit that holds today, with what's left of it.
    fn left_of(&self, today: &str, limits: Limits) -> Vec<(Reached, f64)> {
        // The week first: it holds longer.
        let set = [(Period::Week, WEEK_DAYS, limits.week), (Period::Day, 1, limits.day)];
        set.into_iter()
            .filter_map(|(period, days, limit)| Some((period, days, limit?)))
            .filter(|(period, _, limit)| !self.lifted.iter().any(|lifted| lifted.day == today && lifted.period == *period && lifted.limit_usd.total_cmp(limit).is_eq()))
            .map(|(period, days, limit_usd)| {
                let spent: f64 = self.counted(today, days).1.iter().map(|spent| spent.cost_usd).sum();
                (Reached { period, limit_usd }, limit_usd - spent)
            })
            .collect()
    }

    /// The limit that's used up and that the user didn't go on over today, if there is one.
    pub fn reached(&self, today: &str, limits: Limits) -> Option<Reached> {
        // Dollars added up one by one end a hair below the whole.
        self.left_of(today, limits).into_iter().find(|(_, left)| *left < SAME_USD).map(|(reached, _)| reached)
    }

    /// What may still be spent today; None without a limit.
    pub fn left(&self, today: &str, limits: Limits) -> Option<f64> {
        self.left_of(today, limits).into_iter().map(|(_, left)| left).min_by(f64::total_cmp)
    }

    /// Go on over every limit that's used up now, for the rest of today.
    pub fn lift(&mut self, today: &str, limits: Limits) {
        self.lifted.retain(|lifted| lifted.day == today);
        while let Some(Reached { period, limit_usd }) = self.reached(today, limits) {
            self.lifted.push(Lifted { day: today.into(), period, limit_usd });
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

    const TODAY: &str = "2026-12-18";

    fn turn(cost_usd: f64) -> Turn<'static> {
        Turn { project_id: "shop", provider: "claude_code", model: "", task_id: "task", title: "Task", cost_usd }
    }

    fn total(ledger: &Ledger) -> f64 {
        (ledger.week(TODAY).total_usd * 1e6).round() / 1e6
    }

    #[test]
    fn a_turn_counts_once_whether_its_requests_told_too_little_or_too_much() {
        let mut ledger = Ledger::default();
        ledger.charge(TODAY, "a", &turn(1.0), true);
        ledger.charge(TODAY, "a", &turn(0.5), true);
        assert_eq!(total(&ledger), 1.5, "while it runs");
        ledger.settle(TODAY, "a", &turn(2.0));
        assert_eq!(total(&ledger), 2.0);
        ledger.charge(TODAY, "a", &turn(3.0), true);
        ledger.settle(TODAY, "a", &turn(1.0));
        assert_eq!(total(&ledger), 3.0, "an estimate comes down");
        assert_eq!(ledger.history(TODAY, 7).tasks[0].cost_usd, 3.0, "on its task too");

        // What a provider told of a request that was stopped stays, though the turn leaves it out.
        ledger.charge(TODAY, "b", &turn(1.0), false);
        ledger.settle(TODAY, "b", &turn(0.4));
        assert_eq!(total(&ledger), 4.0);
        ledger.settle(TODAY, "c", &turn(1.0));
        assert_eq!(total(&ledger), 5.0, "one that told nothing while it ran");
    }

    #[test]
    fn a_turn_vixen_closed_on_counts_once_whether_or_not_the_next_total_has_it() {
        for next in [3.0, 1.0] {
            let mut ledger = Ledger::default();
            ledger.charge(TODAY, "a", &turn(2.0), true);
            let mut ledger: Ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
            ledger.settle_after_closing(|_| true);
            assert_eq!(total(&ledger), 2.0, "still spent");
            ledger.charge(TODAY, "a", &turn(1.0), true);
            ledger.settle(TODAY, "a", &turn(next));
            assert_eq!(total(&ledger), 3.0, "{next}");
        }
        // An error that says it cost nothing takes nothing back.
        let mut ledger = Ledger::default();
        ledger.charge(TODAY, "a", &turn(2.0), true);
        ledger.settle(TODAY, "a", &turn(0.0));
        assert_eq!(total(&ledger), 2.0);
        ledger.settle_after_closing(|_| false);
        assert_eq!((total(&ledger), ledger.open.len()), (2.0, 0), "its agent is gone, what it spent isn't");
    }

    #[test]
    fn a_turn_over_midnight_counts_on_the_days_it_was_spent() {
        let mut ledger = Ledger::default();
        ledger.charge("2026-12-17", "a", &turn(2.0), true);
        ledger.settle(TODAY, "a", &turn(3.0));
        assert_eq!(ledger.history(TODAY, 1).total_usd, 1.0);
        ledger.charge("2026-12-17", "b", &turn(2.0), true);
        ledger.settle(TODAY, "b", &turn(0.5));
        assert_eq!(total(&ledger), 3.5, "in all it's what they cost");
    }

    #[test]
    fn limits_count_a_local_day_and_the_seven_days_of_the_usage_card() {
        let mut ledger = Ledger::default();
        for day in ["2026-12-11", "2026-12-12", "2026-12-18"] {
            ledger.add(day, &turn(10.0));
        }
        let reached = |day, week| ledger.reached(TODAY, Limits { day, week }).map(|reached| (reached.period, reached.limit_usd));
        assert_eq!(reached(None, None), None);
        assert_eq!(reached(Some(10.0), None), Some((Period::Day, 10.0)), "at the limit is reached");
        assert_eq!(reached(Some(10.01), Some(20.01)), None);
        assert_eq!(reached(Some(10.0), Some(20.0)), Some((Period::Week, 20.0)), "the week holds longer");
        let week = Limits { day: None, week: Some(20.0) };
        assert_eq!(ledger.reached("2026-12-19", week), None, "the oldest day left the week");
        assert_eq!(ledger.left(TODAY, Limits { day: Some(15.0), week: Some(22.0) }), Some(2.0), "the tighter one");

        let mut cents = Ledger::default();
        (0..10).for_each(|_| cents.add(TODAY, &turn(0.1)));
        assert!(cents.reached(TODAY, Limits { day: Some(1.0), week: None }).is_some(), "added up in tenths too");
    }

    #[test]
    fn going_on_anyway_is_for_that_limit_that_amount_and_that_day() {
        let mut ledger = Ledger::default();
        ledger.add(TODAY, &turn(20.0));
        let day = |limit| Limits { day: Some(limit), week: None };
        ledger.lift(TODAY, day(10.0));
        let read: Ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        assert_eq!(read, ledger, "also after a restart");
        assert_eq!(ledger.reached(TODAY, day(10.0)), None);
        assert!(ledger.reached(TODAY, day(15.0)).is_some(), "another amount");
        assert!(ledger.reached(TODAY, Limits { day: Some(10.0), week: Some(20.0) }).is_some(), "another limit");
        ledger.add("2026-12-19", &turn(10.0));
        assert!(ledger.reached("2026-12-19", day(10.0)).is_some(), "another day");
        ledger.lift(TODAY, day(100.0));
        assert_eq!(ledger.lifted.len(), 1, "nothing to go on over");
    }

    #[test]
    fn a_ledger_from_before_there_were_limits_reads_back_with_nothing_open() {
        let old = r#"{"days":[{"day":"2026-12-17","project_id":"shop","provider":"claude_code","model":"","task_id":"t","cost_usd":0.25}],"tasks":[],"code_map":[],"ratings":[]}"#;
        let ledger: Ledger = serde_json::from_str(old).unwrap();
        assert!(ledger.open.is_empty() && ledger.lifted.is_empty());
        assert_eq!(total(&ledger), 0.25);
    }

    #[test]
    fn a_turn_that_never_told_its_cost_counts_once_towards_its_tasks_own_cost() {
        let mut ledger = Ledger::default();
        ledger.charge(TODAY, "a", &turn(2.0), true);
        assert_eq!(ledger.run_ended("a"), 2.0);
        assert_eq!(ledger.run_ended("a"), 0.0, "ending twice, as a kill and its exit, adds it once");
        // The next total has it in it: the task's cost has that part already.
        assert_eq!(ledger.settle(TODAY, "a", &turn(3.0)), Settled { unfinished: 0.0, told_again: 2.0 });
        assert_eq!(ledger.settle(TODAY, "a", &turn(1.0)), Settled::default());

        ledger.charge(TODAY, "b", &turn(2.0), true);
        assert_eq!(ledger.settle(TODAY, "b", &turn(0.0)), Settled { unfinished: 2.0, told_again: 0.0 }, "an error that tells no cost");
    }

    #[test]
    fn a_turn_an_older_vixen_left_open_reads_back_as_not_in_its_tasks_cost() {
        let old = r#"{"days":[],"open":{"a":{"counted":0.0,"estimate":true,"left":2.0}}}"#;
        let mut ledger: Ledger = serde_json::from_str(old).unwrap();
        assert_eq!(ledger.settle(TODAY, "a", &turn(3.0)), Settled::default(), "nothing to take off");
        assert_eq!(total(&ledger), 1.0);
    }
}

//! What agents spent, by day, project and provider, so the usage card can add up a week.
//! An agent only keeps what it spent in all, without dates; this ledger dates each turn's
//! cost as it comes, from the version that started keeping it.

use jiff::ToSpan;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

/// How long a day's spending is kept: long enough for any week the card shows.
const KEEP_DAYS: i64 = 62;
/// The days a week adds up: today and the six before it.
const WEEK_DAYS: i64 = 7;

/// What was spent on one day, in one project, on one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spent {
    /// The day where Vixen ran, as `2026-12-18`.
    pub day: String,
    pub project_id: String,
    /// A provider id from Settings: `claude_code` for Claude Code's own sign-in.
    pub provider: String,
    pub cost_usd: f64,
}

/// Every day's spending Vixen still keeps, saved as `spending.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub days: Vec<Spent>,
}

/// One project's or provider's part of a week's spending.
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

fn date(day: &str) -> Option<Date> {
    day.parse().ok()
}

impl Ledger {
    /// Add what a turn cost today, and forget days too old for any week the card shows.
    pub fn add(&mut self, today: &str, project_id: &str, provider: &str, cost_usd: f64) {
        if cost_usd <= 0.0 || !cost_usd.is_finite() {
            return;
        }
        if let Some(spent) = self.days.iter_mut().find(|spent| spent.day == today && spent.project_id == project_id && spent.provider == provider) {
            spent.cost_usd += cost_usd;
        } else {
            self.days.push(Spent { day: today.into(), project_id: project_id.into(), provider: provider.into(), cost_usd });
        }
        if let Some(oldest) = date(today).and_then(|today| today.checked_sub((KEEP_DAYS - 1).days()).ok()) {
            self.days.retain(|spent| date(&spent.day).is_some_and(|day| day >= oldest));
        }
    }

    /// Today's and the six days before's spending, by project and by provider.
    pub fn week(&self, today: &str) -> Spending {
        let since = date(today).and_then(|today| today.checked_sub((WEEK_DAYS - 1).days()).ok());
        let counted: Vec<&Spent> = self.days.iter().filter(|spent| since.zip(date(&spent.day)).is_some_and(|(since, day)| day >= since && spent.day.as_str() <= today)).collect();
        let shares = |key: fn(&Spent) -> &str| {
            let mut shares: Vec<Share> = Vec::new();
            for spent in &counted {
                match shares.iter_mut().find(|share| share.id == key(spent)) {
                    Some(share) => share.cost_usd += spent.cost_usd,
                    None => shares.push(Share { id: key(spent).into(), cost_usd: spent.cost_usd }),
                }
            }
            shares.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd).then_with(|| a.id.cmp(&b.id)));
            shares
        };
        Spending {
            since: since.map(|day| day.to_string()).unwrap_or_default(),
            total_usd: counted.iter().map(|spent| spent.cost_usd).sum(),
            projects: shares(|spent| &spent.project_id),
            providers: shares(|spent| &spent.provider),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_week_adds_up_the_last_seven_days_by_project_and_by_provider() {
        let mut ledger = Ledger::default();
        ledger.add("2026-12-18", "shop", "claude_code", 1.5);
        ledger.add("2026-12-18", "shop", "claude_code", 0.5);
        ledger.add("2026-12-15", "blog", "openrouter", 3.0);
        ledger.add("2026-12-12", "shop", "openrouter", 1.0);
        ledger.add("2026-12-11", "shop", "claude_code", 9.0);
        ledger.add("2026-12-18", "shop", "codex", 0.0);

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
        ledger.add("2026-10-01", "shop", "claude_code", 1.0);
        ledger.add("2026-12-18", "shop", "claude_code", 1.0);
        assert_eq!(ledger.days.iter().map(|spent| spent.day.as_str()).collect::<Vec<_>>(), ["2026-12-18"]);

        let saved = r#"{"days":[{"day":"2026-12-17","project_id":"shop","provider":"claude_code","cost_usd":0.25}]}"#;
        let read: Ledger = serde_json::from_str(saved).unwrap();
        assert!((read.week("2026-12-18").total_usd - 0.25).abs() < 1e-9);
        assert_eq!(serde_json::from_str::<Ledger>("{}").unwrap(), Ledger::default(), "an empty file reads as nothing spent");
    }
}

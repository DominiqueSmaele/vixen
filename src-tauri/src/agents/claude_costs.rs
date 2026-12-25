//! What each Claude Code turn cost. Claude Code reports a running total with every turn: of the
//! process so far, and of the conversation's earlier processes when it restored their spend.
//! Only the increase since the total before is the turn's own.
//!
//! That comes when the turn ends. For the daily and weekly limits, `Meter` works out what the
//! turn's requests cost while it runs, from the tokens they report.

use super::stream::Entry;
use super::{AgentManager, Saved};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// Totals this close are the same: a total saved and read back can differ in its last digit.
const SAME_USD: f64 = 1e-6;

/// The spend Claude Code may restore when an agent's conversation is resumed. Saved with the agent.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SessionTotal {
    /// The latest total: what a process that ended normally leaves for the next one.
    last: f64,
    /// What the latest process started from: still what's restored if that process crashed.
    started_from: f64,
    /// The process that reported `last`, by its token. Tokens start over with Vixen, so it isn't saved.
    #[serde(skip)]
    process: u64,
}

impl SessionTotal {
    /// The total of an agent saved before Vixen kept it: its turns then had Claude Code's running
    /// totals as their costs, so the last one is the total.
    fn from_old_turns(entries: &[Entry]) -> Self {
        let last = entries.iter().rev().find_map(|entry| match entry {
            Entry::TurnEnded { cost_usd, .. } if *cost_usd > 0.0 => Some(*cost_usd),
            _ => None,
        });
        Self { last: last.unwrap_or(0.0), ..Self::default() }
    }

    /// What a process that resumed the conversation started from, going by its first total.
    ///
    /// Claude Code doesn't say what it restored: the last total after a normal exit, an earlier
    /// one after a crash, nothing before version 2.1.277. A total below one of these can't
    /// include it, so the highest that fits is taken. The one case this gets wrong is a process
    /// that started from zero and spent more in its first turn than the whole conversation
    /// before it: that turn counts for too little, once. The other choice would charge the whole
    /// conversation again at every resume.
    fn restored_in(&self, total: f64) -> f64 {
        [self.last, self.started_from].into_iter().filter(|restored| *restored <= total + SAME_USD).fold(0.0, f64::max)
    }
}

impl Saved {
    /// The total of the agent's Claude Code conversation so far.
    pub(super) fn claude_total(&self) -> SessionTotal {
        self.claude_total.clone().unwrap_or_else(|| SessionTotal::from_old_turns(&self.transcript.entries))
    }
}

/// The running total of one Claude Code process. Each process has its own, so what a stopped
/// one still reports isn't measured against the total of the one that took its place.
pub(super) struct ProcessTotal {
    token: u64,
    /// It resumed a conversation, or forked one, so its first total may include earlier spend.
    resumed: bool,
    /// The conversation it's in, once it said.
    session: Option<String>,
    started_from: f64,
    /// None until it reported a total.
    last: Option<f64>,
}

impl ProcessTotal {
    pub(super) fn new(token: u64, resumed: bool) -> Self {
        Self { token, resumed, session: None, started_from: 0.0, last: None }
    }

    /// Note the conversation the process is in. Another one than before means the user cleared
    /// it (/clear, /reset, /new), which starts the total over.
    pub(super) fn in_session(&mut self, session: &str) {
        if session.is_empty() || self.session.as_deref() == Some(session) {
            return;
        }
        if self.session.replace(session.to_string()).is_some() {
            self.started_from = 0.0;
            self.last = Some(0.0);
        }
    }

    /// What was spent since the total before `total`, which is remembered in `saved` too.
    fn increase(&mut self, saved: &mut SessionTotal, total: f64) -> f64 {
        // An error after a crash may carry a zeroed total. It says nothing, so the next total is
        // still measured from the one before it.
        if !total.is_finite() || total <= 0.0 {
            return 0.0;
        }
        let before = match self.last {
            Some(last) if total + SAME_USD >= last => last,
            // It went down: it started over.
            Some(_) => {
                self.started_from = 0.0;
                0.0
            }
            None => {
                self.started_from = if self.resumed { saved.restored_in(total) } else { 0.0 };
                self.started_from
            }
        };
        self.last = Some(total);
        // A stopped process that reports late leaves the total of the one after it alone.
        if saved.process <= self.token {
            *saved = SessionTotal { last: total, started_from: self.started_from, process: self.token };
        }
        (total - before).max(0.0)
    }
}

/// What the requests of a running turn cost so far, its subagents' too.
#[derive(Default)]
pub(super) struct Meter {
    /// Each request's model, usage and what was counted for it, by its message's id.
    requests: HashMap<String, (String, Map<String, Value>, f64)>,
    /// The message being received, by the call of the subagent it's for; empty for the agent's own.
    receiving: HashMap<String, String>,
}

impl Meter {
    /// What a line of Claude Code's output adds, in dollars. Its requests tell their usage more
    /// than once, first without all of the reply.
    pub(super) fn read(&mut self, line: &str) -> f64 {
        // Most lines are pieces of text.
        if !line.contains(r#""usage""#) && !line.contains(r#""result""#) {
            return 0.0;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else { return 0.0 };
        if value["type"] == "result" {
            *self = Self::default();
            return 0.0;
        }
        let by = value["parent_tool_use_id"].as_str().unwrap_or_default().to_string();
        let event = &value["event"];
        let (message, usage) = match (value["type"].as_str(), event["type"].as_str()) {
            (Some("assistant"), _) => (&value["message"], &value["message"]["usage"]),
            (Some("stream_event"), Some("message_start")) => (&event["message"], &event["message"]["usage"]),
            (Some("stream_event"), Some("message_delta")) => (&Value::Null, &event["usage"]),
            _ => return 0.0,
        };
        let id = match message["id"].as_str() {
            Some(id) => {
                self.receiving.insert(by, id.to_string());
                id.to_string()
            }
            None => match self.receiving.get(&by) {
                Some(id) => id.clone(),
                None => return 0.0,
            },
        };
        let (model, known, counted) = self.requests.entry(id).or_default();
        if let Some(said) = message["model"].as_str() {
            *model = said.to_string();
        }
        for (key, now) in usage.as_object().into_iter().flatten() {
            // A later report may leave out, or repeat from before, what an earlier one said.
            let less = now.is_null() || now.as_u64().zip(known.get(key).and_then(Value::as_u64)).is_some_and(|(now, before)| now < before);
            if !less {
                known.insert(key.clone(), now.clone());
            }
        }
        let cost = crate::engine::prices::claude_request(model, &Value::Object(known.clone())).unwrap_or(0.0);
        let more = (cost - *counted).max(0.0);
        *counted += more;
        more
    }
}

impl AgentManager {
    /// What the turn that ended with the running total `total` cost. The total is saved together
    /// with that cost, when the turn's end is recorded, so a crash can't save one without the other.
    pub(super) fn turn_cost(&self, id: &str, process: &mut ProcessTotal, total: f64) -> f64 {
        self.change(id, false, |saved| {
            let mut known = saved.claude_total();
            let cost = process.increase(&mut known, total);
            saved.claude_total = Some(known);
            cost
        })
        .unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::stream::Tokens;
    use super::*;
    use serde_json::json;

    /// The costs a process counts for the totals it reports.
    fn costs(process: &mut ProcessTotal, saved: &mut SessionTotal, totals: &[f64]) -> Vec<f64> {
        totals.iter().map(|total| (process.increase(saved, *total) * 100.0).round() / 100.0).collect()
    }

    fn known(last: f64, started_from: f64) -> SessionTotal {
        SessionTotal { last, started_from, process: 0 }
    }

    #[test]
    fn each_turn_of_a_process_costs_what_its_total_went_up() {
        let mut saved = SessionTotal::default();
        assert_eq!(costs(&mut ProcessTotal::new(1, false), &mut saved, &[1.0, 2.0, 3.5]), [1.0, 1.0, 1.5]);
        assert_eq!(saved, SessionTotal { last: 3.5, started_from: 0.0, process: 1 });
    }

    #[test]
    fn a_resumed_process_counts_only_what_it_spent_itself() {
        assert_eq!(costs(&mut ProcessTotal::new(2, true), &mut known(3.0, 0.0), &[4.0, 5.0]), [1.0, 1.0], "earlier spend restored");
        assert_eq!(costs(&mut ProcessTotal::new(2, true), &mut known(3.0, 0.0), &[1.0, 2.0]), [1.0, 1.0], "started from zero");
        assert_eq!(costs(&mut ProcessTotal::new(2, true), &mut known(3.0, 1.0), &[1.5, 2.0]), [0.5, 0.5], "the spend from before the crashed process");
        assert_eq!(costs(&mut ProcessTotal::new(2, false), &mut known(3.0, 0.0), &[4.0]), [4.0], "a new conversation restores nothing");
    }

    #[test]
    fn a_restored_total_that_differs_in_its_last_digit_is_the_same_total() {
        assert_eq!(costs(&mut ProcessTotal::new(2, true), &mut known(0.3, 0.0), &[0.299_999_999_999_999_9]), [0.0]);
    }

    #[test]
    fn a_zeroed_total_costs_nothing_and_the_next_one_counts_from_the_total_before_it() {
        let mut saved = SessionTotal::default();
        assert_eq!(costs(&mut ProcessTotal::new(1, false), &mut saved, &[2.0, 0.0, 3.0]), [2.0, 0.0, 1.0]);
        assert_eq!(costs(&mut ProcessTotal::new(2, true), &mut saved, &[0.0, 4.0]), [0.0, 1.0], "as the first of a resumed process too");
        assert_eq!(costs(&mut ProcessTotal::new(3, true), &mut saved, &[f64::NAN]), [0.0]);
    }

    #[test]
    fn a_total_that_starts_over_counts_from_zero() {
        let mut saved = SessionTotal::default();
        let mut process = ProcessTotal::new(1, false);
        assert_eq!(costs(&mut process, &mut saved, &[3.0, 1.0, 1.5]), [3.0, 1.0, 0.5], "it went down");

        process.in_session("a");
        process.in_session("a");
        assert_eq!(costs(&mut process, &mut saved, &[2.0]), [0.5], "the same conversation goes on");
        process.in_session("b");
        assert_eq!(costs(&mut process, &mut saved, &[0.0, 5.0]), [0.0, 5.0], "cleared: more than before, but all of it new");
    }

    #[test]
    fn a_conversation_cleared_first_thing_after_a_resume_counts_from_zero() {
        let mut process = ProcessTotal::new(2, true);
        process.in_session("a");
        process.in_session("b");
        assert_eq!(costs(&mut process, &mut known(1.0, 0.0), &[1.5]), [1.5]);
    }

    #[test]
    fn a_stopped_process_that_reports_late_leaves_the_newer_ones_total_alone() {
        let mut saved = SessionTotal::default();
        let (mut old, mut new) = (ProcessTotal::new(1, false), ProcessTotal::new(2, true));
        assert_eq!(costs(&mut old, &mut saved, &[1.0]), [1.0]);
        assert_eq!(costs(&mut new, &mut saved, &[3.0]), [2.0]);
        assert_eq!(costs(&mut old, &mut saved, &[1.5]), [0.5], "measured from its own total");
        assert_eq!(costs(&mut new, &mut saved, &[4.0]), [1.0]);
        assert_eq!((saved.last, saved.process), (4.0, 2));
    }

    #[test]
    fn a_running_turns_requests_count_once_each_with_its_subagents_and_the_whole_reply() {
        let mut meter = Meter::default();
        let mut read = |line: Value| (meter.read(&line.to_string()) * 1e6).round();
        let start = json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": { "id": "m1", "model": "claude-opus-5-5", "usage": { "input_tokens": 1000, "output_tokens": 1 } } } });
        assert_eq!(read(start), 4020.0, "$4 a million in, $20 out");
        let said = |id: &str, by: Value, out: u64| json!({ "type": "assistant", "parent_tool_use_id": by, "message": { "id": id, "model": "claude-opus-5-5", "usage": { "input_tokens": 1000, "output_tokens": out } } });
        assert_eq!(read(said("m1", Value::Null, 1)), 0.0, "the same request again");
        assert_eq!(read(said("s1", json!("t1"), 100)), 6000.0, "a subagent's");
        let delta = json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_delta", "usage": { "input_tokens": 0, "output_tokens": 201 } } });
        assert_eq!(read(delta), 4000.0, "the rest of the reply, on the agent's own request");
        let unknown = json!({ "type": "assistant", "message": { "id": "x", "model": "<synthetic>", "usage": { "input_tokens": 9 } } });
        assert_eq!(read(unknown), 0.0);
        assert_eq!(read(json!({ "type": "result", "usage": { "input_tokens": 9000 } })), 0.0, "the turn's end repeats them all");
    }

    #[test]
    fn an_older_agents_last_nonzero_turn_holds_its_total() {
        let turn = |cost_usd| Entry::TurnEnded { is_error: false, cost_usd, tokens: Tokens::default(), duration_ms: 1 };
        assert_eq!(SessionTotal::from_old_turns(&[turn(1.0), turn(3.0), turn(0.0)]), known(3.0, 0.0));
        assert_eq!(SessionTotal::from_old_turns(&[]), SessionTotal::default());
    }
}

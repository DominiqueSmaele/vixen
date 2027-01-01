//! What an agent's Task subagents did: each question, and the tools used to answer it. A subagent's
//! own conversation isn't kept, and only its answer reaches the agent's. This is what tells how
//! subagents find their way in the code. It's kept with the agent and not shown on the screen.

use super::AgentManager;
use super::stream::tool_summary;
use crate::clock::Stamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most subagents kept for one agent; the oldest go first.
const MAX_SUBAGENTS: usize = 200;
/// The most calls kept for one subagent, its first ones.
const MAX_CALLS: usize = 300;
/// The most characters kept of a question, and of what a call was about.
const MAX_PROMPT: usize = 500;
const MAX_SUMMARY: usize = 200;

/// One subagent, from its question to its end, however that came.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subagent {
    pub started_at: Stamp,
    /// The start of what it was asked.
    pub prompt: String,
    pub calls: Vec<SubagentCall>,
    /// How many calls it made after those kept.
    #[serde(default)]
    pub more_calls: usize,
}

/// A tool a subagent used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubagentCall {
    pub name: String,
    /// What it was about, in one line: the file read, the pattern searched for.
    pub summary: String,
    /// How many characters came back.
    pub characters: usize,
    #[serde(default)]
    pub is_error: bool,
}

fn start_of(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

impl Subagent {
    pub fn asked(prompt: &str) -> Self {
        Self { started_at: Stamp::now(), prompt: start_of(prompt, MAX_PROMPT), calls: Vec::new(), more_calls: 0 }
    }

    /// It used tool `name` with `input`, which answered `output`.
    pub fn used(&mut self, name: &str, input: &Value, output: &str, is_error: bool) {
        if self.calls.len() == MAX_CALLS {
            self.more_calls += 1;
            return;
        }
        let name = name.to_string();
        let summary = match name.as_str() {
            // Their summary in the conversation is only their name.
            "code_outline" | "code_related" | "code_map" => input["path"].as_str().unwrap_or_default().to_string(),
            "code_symbols" | "code_references" => input["name"].as_str().unwrap_or_default().to_string(),
            "code_search" => input["question"].as_str().unwrap_or_default().to_string(),
            _ => tool_summary(&name, input, ""),
        };
        self.calls.push(SubagentCall { name, summary: start_of(&summary, MAX_SUMMARY), characters: output.chars().count(), is_error });
    }
}

impl AgentManager {
    /// Keep what a subagent of agent `id` did. Written with the agent's next change, such as
    /// the answer its Task call gets.
    pub fn note_subagent(&self, id: &str, subagent: Subagent) {
        let _ = self.change(id, false, |saved| {
            saved.subagents.push(subagent);
            let past = saved.subagents.len().saturating_sub(MAX_SUBAGENTS);
            saved.subagents.drain(..past);
        });
    }

    /// What agent `id`'s subagents did.
    #[cfg(test)]
    pub fn subagents(&self, id: &str) -> Vec<Subagent> {
        self.agents.lock().unwrap().get(id).map(|saved| saved.subagents.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_is_kept_by_what_it_was_about_and_how_much_came_back() {
        let mut subagent = Subagent::asked(&"é".repeat(MAX_PROMPT + 1));
        subagent.used("Read", &json!({"file_path": "src/cart.rs"}), "één", false);
        subagent.used("code_symbols", &json!({"name": "Cart, checkout"}), "", true);
        assert_eq!(subagent.prompt.chars().count(), MAX_PROMPT);
        let call = |name: &str, summary: &str, characters, is_error| SubagentCall { name: name.into(), summary: summary.into(), characters, is_error };
        assert_eq!(subagent.calls, [call("Read", "src/cart.rs", 3, false), call("code_symbols", "Cart, checkout", 0, true)]);
    }

    #[test]
    fn a_subagent_that_goes_on_and_on_keeps_its_first_calls_and_counts_the_rest() {
        let mut subagent = Subagent::asked("Look");
        for _ in 0..MAX_CALLS + 7 {
            subagent.used("Grep", &json!({"pattern": "x"}), "", false);
        }
        assert_eq!((subagent.calls.len(), subagent.more_calls), (MAX_CALLS, 7));
    }
}

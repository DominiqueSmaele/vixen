//! Which messages Claude Code was given and hasn't answered yet. One sent late in a turn is
//! answered by a turn of its own, which Claude Code starts by itself: until then the agent isn't
//! done, though the turn before it ended.

use std::collections::VecDeque;

use serde_json::Value;

/// The messages one process was given and hasn't answered, by id, oldest first.
#[derive(Debug, Default)]
pub(super) struct Unanswered(VecDeque<String>);

impl Unanswered {
    /// Note a message that goes to Claude Code now. Returns the id to send along.
    pub fn sent(&mut self) -> String {
        let id = message_id();
        self.0.push_back(id.clone());
        id
    }

    /// Whether a turn follows the one that ended with `result`: a message waits that it doesn't
    /// name among those it answered.
    pub fn goes_on_after(&mut self, result: &Value) -> bool {
        let answered: Vec<&str> = result["user_message_uuids"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        // They're answered in order, so those before the last one it names won't be named later.
        if let Some(last) = self.0.iter().rposition(|id| answered.contains(&id.as_str())) {
            self.0.drain(..=last);
        } else if result["is_error"] != true && result["queued_turn_count"].as_u64().unwrap_or(0) == 0 {
            // An older version names none. Waiting for an answer that was given already would
            // leave the agent working for ever.
            self.0.clear();
        }
        !self.0.is_empty()
    }
}

/// An id for a message, in the form Claude Code takes: a random UUID.
fn message_id() -> String {
    let random = crate::hub::random_token();
    format!("{}-{}-4{}-a{}-{}", &random[..8], &random[8..12], &random[13..16], &random[17..20], &random[20..32])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_turn_follows_while_a_message_waits_that_no_result_named() {
        let mut waiting = Unanswered::default();
        let (first, second, third) = (waiting.sent(), waiting.sent(), waiting.sent());
        assert!(waiting.goes_on_after(&json!({ "is_error": false, "user_message_uuids": [first, second] })), "the third waits");
        assert!(!waiting.goes_on_after(&json!({ "is_error": false, "user_message_uuids": [third] })));
    }

    #[test]
    fn a_message_before_one_that_was_answered_isnt_waited_for() {
        let mut waiting = Unanswered::default();
        let (_, second) = (waiting.sent(), waiting.sent());
        assert!(!waiting.goes_on_after(&json!({ "is_error": false, "user_message_uuids": [second] })));
    }

    #[test]
    fn a_version_that_names_no_messages_never_leaves_the_agent_working() {
        let mut waiting = Unanswered::default();
        waiting.sent();
        waiting.sent();
        assert!(!waiting.goes_on_after(&json!({ "is_error": false })));
        waiting.sent();
        assert!(waiting.goes_on_after(&json!({ "is_error": false, "user_message_uuids": [], "queued_turn_count": 1 })), "it says itself that one waits");
    }

    #[test]
    fn message_ids_are_uuids_and_differ() {
        let (one, other) = (message_id(), message_id());
        assert_ne!(one, other);
        assert_eq!(one.split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
    }
}

//! Questions an agent puts to the user with `ask_user`, a tool on Vixen's hub: the question shows
//! as a card in the conversation with options to click, and the call waits for the answer, so the
//! agent goes on in the same turn. Every runtime calls it the same way.
//!
//! What must always hold:
//! - A question is answered once, and its answer reaches only the call that asked.
//! - Answering a question allows nothing, and allowing or denying a request answers no question.
//! - Once the call that asked is gone (the agent was stopped, its turn ended, its program gave up
//!   waiting or Vixen quit), the card closes and can't be answered any more.
//! - A question only waits while its agent is in a turn, and the agent needs the user as long as
//!   one does.

use super::{AgentManager, AgentStatus, Entry, Role, Transcript};
use crate::config::Alert;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;

/// The tool an agent asks with.
pub const ASK_USER: &str = "ask_user";
/// The most options a question can have: more are too many to weigh at a glance.
pub const MAX_OPTIONS: usize = 6;

/// What an agent hears when nobody can answer its question any more.
const NOT_ANSWERED: &str = "The user didn't answer: the agent was stopped. Don't take that as a yes to anything.";
/// What a user hears who answers a question nobody waits on any more.
const GONE: &str = "The agent no longer waits for this answer. Send it as a message instead.";

/// A question as it's put to the user. The card's `input` holds it in this shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    #[serde(default, rename = "question")]
    text: String,
    /// What the user can pick from. Without any, they write their answer.
    #[serde(default)]
    options: Vec<Choice>,
    /// Whether they can pick more than one.
    #[serde(default)]
    multiple: bool,
}

/// One option of a question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Choice {
    label: String,
    /// What picking it means.
    #[serde(default)]
    description: String,
}

/// The user's answer to a question: the options they picked, what they wrote, or both.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
pub struct QuestionAnswer {
    /// The labels of the options they picked.
    pub picked: Vec<String>,
    pub text: String,
}

impl Question {
    /// Read the question from a call's input. The error is for the agent that asked.
    pub fn read(input: &Value) -> Result<Self, String> {
        let mut question: Self = serde_json::from_value(input.clone())
            .map_err(|e| format!("Vixen couldn't read the question: {e}. Each option is an object with a label, and a description if it needs one."))?;
        question.text = question.text.trim().to_string();
        for option in &mut question.options {
            option.label = option.label.trim().to_string();
            option.description = option.description.trim().to_string();
        }
        if question.text.is_empty() {
            return Err("question is required: what the user should decide.".into());
        }
        if question.options.len() == 1 || question.options.len() > MAX_OPTIONS {
            return Err(format!("Give 2 to {MAX_OPTIONS} options, or none to let the user write their answer."));
        }
        let labels: std::collections::HashSet<&str> = question.options.iter().map(|option| option.label.as_str()).collect();
        if labels.contains("") || labels.len() < question.options.len() {
            return Err("Give every option a label of its own.".into());
        }
        Ok(question)
    }

    /// Check the user's answer against what was asked. The error is for the user.
    fn check(&self, answer: QuestionAnswer) -> Result<QuestionAnswer, String> {
        let answer = QuestionAnswer { picked: answer.picked, text: answer.text.trim().to_string() };
        if answer.picked.is_empty() && answer.text.is_empty() {
            return Err("Pick an option or write an answer.".into());
        }
        if !self.multiple && answer.picked.len() > 1 {
            return Err("Pick one option.".into());
        }
        if !answer.picked.iter().all(|label| self.options.iter().any(|option| option.label == *label)) {
            return Err("That isn't one of the options. Pick another, or write your answer.".into());
        }
        Ok(answer)
    }
}

impl QuestionAnswer {
    /// What the agent hears.
    fn told(&self) -> String {
        let picked = self.picked.iter().map(|label| format!("“{label}”")).collect::<Vec<_>>().join(", ");
        match (picked.is_empty(), self.text.is_empty()) {
            (false, true) => format!("The user picked {picked}."),
            (false, false) => format!("The user picked {picked}, and wrote:\n\n{}", self.text),
            (true, _) => format!("The user answered:\n\n{}", self.text),
        }
    }
}

impl Transcript {
    /// The question waiting for an answer as request `request_id`: its index and what was asked.
    pub fn pending_question(&self, request_id: &str) -> Option<(usize, &Value)> {
        self.entries.iter().enumerate().find_map(|(index, entry)| match entry {
            Entry::Permission { request_id: id, tool_name, input, decision: None, .. } if id == request_id && tool_name == ASK_USER => Some((index, input)),
            _ => None,
        })
    }

    /// Close the question `request_id` with the user's answer, or without one. Returns its index.
    fn close_question(&mut self, request_id: &str, given: Option<QuestionAnswer>) -> Option<usize> {
        let (index, _) = self.pending_question(request_id)?;
        if let Entry::Permission { decision, answer, .. } = &mut self.entries[index] {
            *decision = Some(given.is_some());
            *answer = given;
        }
        Some(index)
    }
}

/// A question a call on the hub waits on. Dropped when the call ends, however it ends, which
/// closes a card that wasn't answered.
struct Waiting<'a> {
    manager: &'a AgentManager,
    agent: &'a str,
    request_id: String,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.manager.questions.lock().unwrap().remove(&self.request_id);
        let closed = self.manager.update(self.agent, |saved| {
            let index = saved.transcript.close_question(&self.request_id, None)?;
            // Only the call is gone: the turn it was made in goes on, or its end says so.
            if saved.agent.status == AgentStatus::NeedsYou && saved.transcript.pending_permissions() == 0 {
                saved.agent.status = AgentStatus::Working;
            }
            Some(index)
        });
        if let Ok(Some(index)) = closed {
            self.manager.emit_entry(self.agent, index);
            self.manager.emit_agent(self.agent);
            self.manager.host.attention_changed();
        }
    }
}

impl AgentManager {
    /// Whether agent `id` may ask the user: one the user started. A worker or reviewer answers to
    /// its lead, and a side conversation is an answer already.
    pub fn may_ask_user(&self, id: &str) -> bool {
        self.agent(id).is_ok_and(|agent| matches!(agent.role, Role::Solo | Role::Lead)) && !self.only_reads(id)
    }

    /// Put a question of agent `id` to the user and wait for their answer: what the agent hears.
    pub async fn ask_user(&self, id: &str, input: &Value) -> Result<String, String> {
        let question = Question::read(input)?;
        let request_id = format!("question-{}", super::new_token());
        let (sender, answered) = oneshot::channel();
        let waiting = Waiting { manager: self, agent: id, request_id: request_id.clone() };

        // In one step with the look at its status, as a turn's end lets go of its questions in
        // one step too: a question asked just then would wait with nobody to hear the answer.
        let asked = self.change_held(id, true, |saved, on_hold| {
            if on_hold || !matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou) {
                return None;
            }
            self.questions.lock().unwrap().insert(request_id.clone(), (id.to_string(), sender));
            let index = saved.transcript.push(Entry::Permission {
                request_id,
                tool_name: ASK_USER.into(),
                summary: question.text.clone(),
                input: json!(question),
                decision: None,
                review: None,
                answer: None,
            });
            saved.agent.status = AgentStatus::NeedsYou;
            saved.agent.unseen = true;
            Some((index, saved.agent.title.clone()))
        })?;
        let (index, title) = asked.ok_or(NOT_ANSWERED)?;
        // A thought that was going on is over, as the question came after it.
        if let Some(settled) = self.update(id, |saved| saved.transcript.take_settled())? {
            self.emit_entry(id, settled);
        }
        self.emit_entry(id, index);
        self.emit_agent(id);
        self.host.attention_changed();
        self.host.notify(Alert::NeedsPermission, &format!("{title} has a question"), &question.text);

        let answer = answered.await;
        drop(waiting);
        answer.map(|answer| answer.told()).map_err(|_| NOT_ANSWERED.to_string())
    }

    /// Give the user's answer to the question agent `id` asked as `request_id`, and let it go on.
    pub fn answer_question(&self, id: &str, request_id: &str, answer: QuestionAnswer) -> Result<(), String> {
        let index = self.update(id, |saved| {
            let (_, input) = saved.transcript.pending_question(request_id).ok_or("That question was already answered, or the agent stopped.")?;
            let answer = Question::read(input)?.check(answer)?;
            // Taken only now that the answer is good: a refused one can be given again.
            let (_, sender) = self.questions.lock().unwrap().remove(request_id).ok_or(GONE)?;
            sender.send(answer.clone()).map_err(|_| GONE)?;
            let index = saved.transcript.close_question(request_id, Some(answer));
            if saved.transcript.pending_permissions() == 0 {
                saved.agent.status = AgentStatus::Working;
            }
            Ok::<_, String>(index)
        })??;
        if let Some(index) = index {
            self.emit_entry(id, index);
        }
        self.emit_agent(id);
        self.host.attention_changed();
        Ok(())
    }

    /// Let go of the questions agent `id` waits on: their calls end without an answer, which
    /// closes their cards. When it's stopped, and once its turn or its program ended.
    pub(super) fn forget_questions(&self, id: &str) {
        self.questions.lock().unwrap().retain(|_, (agent, _)| agent != id);
    }

    /// Let go of the question the failed call `tool_use_id` asked, if it is one: the agent's
    /// program gave up waiting on it, and may not have told the hub.
    pub(super) fn forget_question_of(&self, id: &str, tool_use_id: &str) {
        let requests: Vec<String> = self
            .with_agent(id, |saved| {
                let call = saved.transcript.entries.iter().rfind(|entry| matches!(entry, Entry::Tool { id, .. } if id == tool_use_id));
                let Some(Entry::Tool { name, input, .. }) = call else { return Vec::new() };
                if name.strip_prefix("mcp__vixen__").unwrap_or(name) != ASK_USER {
                    return Vec::new();
                }
                let Ok(asked) = Question::read(input).map(|question| json!(question)) else { return Vec::new() };
                let waits = |entry: &Entry| match entry {
                    Entry::Permission { request_id, tool_name, input, decision: None, .. } if tool_name == ASK_USER && *input == asked => Some(request_id.clone()),
                    _ => None,
                };
                saved.transcript.entries.iter().filter_map(waits).collect()
            })
            .unwrap_or_default();
        self.questions.lock().unwrap().retain(|request, _| !requests.contains(request));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colours(multiple: bool) -> Question {
        Question::read(&json!({ "question": " Which colour? ", "options": [{ "label": "Red" }, { "label": "Blue", "description": "As the logo" }], "multiple": multiple })).unwrap()
    }

    fn answer(picked: &[&str], text: &str) -> QuestionAnswer {
        QuestionAnswer { picked: picked.iter().map(ToString::to_string).collect(), text: text.into() }
    }

    #[test]
    fn a_question_needs_words_and_options_that_can_be_told_apart() {
        assert_eq!(colours(false).text, "Which colour?");
        assert!(Question::read(&json!({ "question": "Which name?" })).unwrap().options.is_empty(), "the user writes the answer");
        let many: Vec<Value> = (0..=MAX_OPTIONS).map(|n| json!({ "label": n.to_string() })).collect();
        for refused in [
            json!({}),
            json!({ "question": "  " }),
            json!({ "question": "Go?", "options": [{ "label": "Yes" }] }),
            json!({ "question": "Go?", "options": many }),
            json!({ "question": "Go?", "options": [{ "label": "Yes" }, { "label": " Yes" }] }),
            json!({ "question": "Go?", "options": [{ "label": "Yes" }, { "label": "" }] }),
            json!({ "question": "Go?", "options": ["Yes", "No"] }),
        ] {
            assert!(Question::read(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn an_answer_is_one_of_the_options_or_the_users_own_words() {
        assert!(colours(false).check(answer(&[], " ")).is_err());
        assert!(colours(false).check(answer(&["Green"], "")).is_err());
        assert!(colours(false).check(answer(&["Red", "Blue"], "")).is_err());
        assert_eq!(colours(true).check(answer(&["Red", "Blue"], "")).unwrap().told(), "The user picked “Red”, “Blue”.");
        assert_eq!(colours(false).check(answer(&["Red"], " but darker ")).unwrap().told(), "The user picked “Red”, and wrote:\n\nbut darker");
        assert_eq!(colours(false).check(answer(&[], "Green")).unwrap().told(), "The user answered:\n\nGreen");
    }

    #[test]
    fn an_answer_survives_a_restart_and_a_question_still_open_closes() {
        let mut transcript = Transcript::default();
        for request_id in ["answered", "open"] {
            let input = json!(colours(false));
            transcript.push(Entry::Permission {
                request_id: request_id.into(),
                tool_name: ASK_USER.into(),
                summary: String::new(),
                input,
                decision: None,
                review: None,
                answer: None,
            });
        }
        assert_eq!(transcript.close_question("answered", Some(answer(&["Red"], ""))), Some(0));
        assert_eq!(transcript.close_question("answered", None), None, "an answer is final");
        let mut loaded: Transcript = serde_json::from_str(&serde_json::to_string(&transcript).unwrap()).unwrap();
        assert_eq!(loaded.entries, transcript.entries);
        loaded.expire_permissions();
        assert!(matches!(&loaded.entries[0], Entry::Permission { decision: Some(true), answer: Some(_), .. }));
        assert!(loaded.pending_question("open").is_none(), "nobody waits for it after a restart");
    }
}

//! The tool an agent the user started asks them something with: they answer on a card in the
//! conversation, and the agent goes on in the same turn (see `agents/question.rs`).

use super::Hub;
use super::team::Def;
use crate::agents::question::{ASK_USER, MAX_OPTIONS};
use crate::engine::tools::Spec;
use serde_json::json;

pub const DEFS: &[Def] = &[Def {
    name: ASK_USER,
    description: "Ask the user one question and wait for their answer, which you get as the result. They click an option or write their own answer, so leave out an “other” option. \
For a decision only they can make and that changes what you do next. Look up what you can find out yourself, and don't ask for permission to go on or to run something: Vixen asks for that.",
    schema: || {
        json!({"type": "object", "properties": {
            "question": {"type": "string", "description": "The question, complete by itself, with what they need to know to decide."},
            "options": {
                "type": "array",
                "maxItems": MAX_OPTIONS,
                "description": "What they can pick from, the one you'd choose first. Leave it out when they can only answer in their own words.",
                "items": {"type": "object", "properties": {
                    "label": {"type": "string", "description": "A few words."},
                    "description": {"type": "string", "description": "What picking it means, in a sentence."}
                }, "required": ["label"]}
            },
            "multiple": {"type": "boolean", "description": "They may pick more than one."}
        }, "required": ["question"]})
    },
    // It changes nothing: asking whether it may ask would be a question too many.
    read_only: true,
}];

/// For the agent's system prompt, when the tool is offered.
pub const INSTRUCTIONS: &str = "\n- ask_user puts a question to the user, with options to click, and waits for the answer. \
Use it when you need a decision only they can make, rather than guessing or ending your turn with the question.";

pub fn offered(hub: &Hub, agent: &str) -> bool {
    hub.agents().is_some_and(|agents| agents.may_ask_user(agent))
}

pub fn is_question_tool(name: &str) -> bool {
    name == ASK_USER
}

pub fn specs() -> impl Iterator<Item = Spec> {
    DEFS.iter().map(|def| Spec { name: def.name.into(), description: def.description.into(), schema: (def.schema)() })
}

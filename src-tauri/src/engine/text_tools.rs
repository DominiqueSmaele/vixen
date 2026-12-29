//! Tools for models that can't call them natively (small local models, mostly). The tools are
//! described in the system prompt, the model writes `<tool name="...">{json}</tool>` blocks,
//! and results go back as `<result>` blocks in a user message. Less reliable than native
//! tool calling, but it lets those models work at all.

use super::tools::Spec;
use super::{Call, Item};
use serde_json::{Value, json};

/// Call ids made from text blocks, so they're told apart from native calls.
pub const ID_PREFIX: &str = "vixen_text_";
const OPEN: &str = "<tool";
const CLOSE: &str = "</tool>";

/// Whether `calls` were written as text blocks rather than made natively.
pub fn wrote_calls(calls: &[Call]) -> bool {
    calls.iter().any(|call| call.id.starts_with(ID_PREFIX))
}

/// The part of the system prompt that teaches the format.
pub fn instructions(tools: &[Spec]) -> String {
    let mut text = String::from(
        "# Calling tools\n\
         Use a tool by writing a block like this in your reply:\n\n\
         <tool name=\"Read\">\n{\"file_path\": \"src/main.rs\"}\n</tool>\n\n\
         The block holds exactly one JSON object: the tool's input. You may write several blocks; they run in order. \
         After your blocks, stop and wait. The results come back in the next message, each in a <result name=\"...\"> block. \
         Never write a <result> block yourself. When the task is done, answer without any block.\n\n\
         # Tools\n",
    );
    for tool in tools {
        text.push_str(&format!("\n## {}\n{}\nInput (JSON schema): {}\n", tool.name, tool.description, tool.schema));
    }
    text
}

/// What a reply written in this format holds.
pub struct Extracted {
    /// The reply as the model meant it: anything it wrote past its tool blocks, where it
    /// was guessing at their results, is cut off.
    pub text: String,
    /// The reply without its tool blocks, for the screen.
    pub shown: String,
    pub calls: Vec<Call>,
}

/// Where the first tool block opens: `<tool` as a whole word, so `<toolbar>` in the text is none.
fn opening(text: &str) -> Option<usize> {
    text.match_indices(OPEN).map(|(at, _)| at).find(|at| text[at + OPEN.len()..].chars().next().is_none_or(|next| next == '>' || next.is_whitespace()))
}

pub fn extract(reply: &str) -> Extracted {
    let mut calls = Vec::new();
    let mut shown = String::new();
    let mut rest = reply;
    let mut consumed = 0;
    while let Some(start) = opening(rest) {
        let after = &rest[start + OPEN.len()..];
        let (Some(head_end), Some(close)) = (after.find('>'), after.find(CLOSE)) else { break };
        if head_end > close {
            break;
        }
        shown.push_str(&rest[..start]);
        let name = attribute_name(&after[..head_end]);
        let body = strip_fence(after[head_end + 1..close].trim());
        let input = match serde_json::from_str::<Value>(body) {
            Ok(value) if value.is_object() => value,
            _ => json!({ "unparsed_arguments": body }),
        };
        calls.push(Call { id: format!("{ID_PREFIX}{}", calls.len()), name, input });
        let used = start + OPEN.len() + close + CLOSE.len();
        consumed += used;
        rest = &rest[used..];
    }
    let mut text = reply.to_string();
    if calls.is_empty() {
        shown = reply.to_string();
    } else if let Some(made_up) = rest.find("<result") {
        // The model went on to imagine the results: drop that part.
        text.truncate(consumed + made_up);
        shown.push_str(&rest[..made_up]);
    } else {
        shown.push_str(rest);
    }
    Extracted { text: text.trim().to_string(), shown: tidy(&shown), calls }
}

/// `name="Read"`, `name='Read'` or `name=Read`.
fn attribute_name(head: &str) -> String {
    let Some(at) = head.find("name") else { return String::new() };
    let value = head[at + 4..].trim_start().trim_start_matches('=').trim_start();
    let value = value.trim_start_matches(['"', '\'']);
    value.split(|c: char| c == '"' || c == '\'' || c.is_whitespace() || c == '/').next().unwrap_or_default().to_string()
}

/// Small models often wrap the JSON in a Markdown code fence.
fn strip_fence(body: &str) -> &str {
    let Some(inner) = body.strip_prefix("```") else { return body };
    let inner = inner.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    inner.trim().strip_suffix("```").unwrap_or(inner).trim()
}

/// Close the gaps left where blocks were taken out.
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in text.trim().lines() {
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    out
}

/// The conversation as plain text, which every model can read: tool calls as blocks, their
/// results as a user message.
pub fn as_text(history: &[Item]) -> Vec<Item> {
    history
        .iter()
        .map(|item| match item {
            Item::User { text } => Item::User { text: text.clone() },
            Item::Image { .. } => item.clone(),
            Item::Assistant { api, text, calls, .. } => {
                let mut text = text.clone();
                // Calls written as blocks are in the text already; native ones (from before
                // a switch) are written out.
                for call in calls.iter().filter(|call| !call.id.starts_with(ID_PREFIX)) {
                    text.push_str(&format!("\n\n<tool name=\"{}\">\n{}\n</tool>", call.name, call.input));
                }
                Item::Assistant { api: *api, from: None, raw: Value::Null, text: text.trim().to_string(), calls: Vec::new() }
            }
            Item::Results { outputs } => Item::User {
                text: outputs
                    .iter()
                    .map(|out| format!("<result name=\"{}\"{}>\n{}\n</result>", out.name, if out.is_error { " error=\"true\"" } else { "" }, out.output))
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            },
        })
        .collect()
}

/// How much of a reply being written can be shown: everything before its first tool block,
/// holding back an ending that may be the start of one.
pub fn showable(text: &str) -> usize {
    if let Some(start) = opening(text) {
        return start;
    }
    let held = (1..OPEN.len()).rev().find(|length| text.ends_with(&OPEN[..*length])).unwrap_or(0);
    text.len() - held
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::ToolOutput;
    use crate::providers::Api;

    #[test]
    fn reads_tool_blocks_in_the_forms_small_models_write() {
        let reply = "I'll look.\n\n<tool name=\"Read\">\n{\"file_path\": \"a.rs\"}\n</tool>\n<tool name='Glob'>```json\n{\"pattern\": \"*.rs\"}\n```</tool>\n<tool name=Bash>not json</tool>";
        let extracted = extract(reply);
        assert_eq!(extracted.shown, "I'll look.");
        let names: Vec<&str> = extracted.calls.iter().map(|call| call.name.as_str()).collect();
        assert_eq!(names, ["Read", "Glob", "Bash"]);
        assert_eq!(extracted.calls[0].input, json!({"file_path": "a.rs"}));
        assert_eq!(extracted.calls[1].input, json!({"pattern": "*.rs"}));
        assert_eq!(extracted.calls[2].input, json!({"unparsed_arguments": "not json"}));
        assert_eq!(extracted.calls[0].id, "vixen_text_0");
        assert_eq!(extracted.text, reply);
    }

    #[test]
    fn drops_results_the_model_made_up() {
        let extracted = extract("<tool name=\"Read\">{\"file_path\": \"a\"}</tool>\n<result name=\"Read\">fn main</result>\nAll good!");
        assert_eq!(extracted.calls.len(), 1);
        assert_eq!(extracted.text, "<tool name=\"Read\">{\"file_path\": \"a\"}</tool>");
        assert_eq!(extracted.shown, "");
    }

    #[test]
    fn a_reply_without_blocks_is_left_alone() {
        let extracted = extract("All done.\n\nThe <toolbar> is fixed.");
        assert!(extracted.calls.is_empty());
        assert_eq!(extracted.shown, "All done.\n\nThe <toolbar> is fixed.");
    }

    #[test]
    fn writes_the_conversation_as_text() {
        let history = vec![
            Item::User { text: "Fix it".into() },
            Item::Assistant {
                from: None,
                api: Api::OpenAi,
                raw: json!({"role": "assistant"}),
                text: "Looking.".into(),
                calls: vec![Call { id: "call_1".into(), name: "Read".into(), input: json!({"file_path": "a"}) }],
            },
            Item::Results { outputs: vec![ToolOutput { id: "call_1".into(), name: "Read".into(), output: "no such file".into(), is_error: true }] },
        ];
        let text = as_text(&history);
        assert!(
            matches!(&text[1], Item::Assistant { text, calls, raw, .. } if text == "Looking.\n\n<tool name=\"Read\">\n{\"file_path\":\"a\"}\n</tool>" && calls.is_empty() && raw.is_null())
        );
        assert!(matches!(&text[2], Item::User { text } if text == "<result name=\"Read\" error=\"true\">\nno such file\n</result>"));
    }

    #[test]
    fn shows_text_up_to_a_tool_block_as_it_streams() {
        assert_eq!(showable("Let me check"), 12);
        assert_eq!(showable("Let me check <to"), 13);
        assert_eq!(showable("Let me check <tool name"), 13);
        assert_eq!(showable("a < b"), 5);
    }

    #[test]
    fn describes_every_tool() {
        let tools: Vec<Spec> = crate::engine::tools::TOOLS.iter().map(crate::engine::tools::Tool::spec).collect();
        let text = instructions(&tools);
        assert!(text.contains("## Read") && text.contains("## Bash") && text.contains("file_path"));
    }

    #[test]
    fn a_word_that_only_starts_like_a_tool_block_hides_no_call() {
        let reply = "I'll fix the <toolbar> now.\n<tool name=\"Read\">\n{\"file_path\": \"a\"}\n</tool>";
        let found = extract(reply);
        assert_eq!((found.calls.len(), found.calls[0].name.as_str()), (1, "Read"));
        assert_eq!(&reply[..showable(reply)], "I'll fix the <toolbar> now.\n");
        assert_eq!(showable("Look <tool"), 5, "it may still become one");
    }
}

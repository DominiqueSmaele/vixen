//! Points agents at the code map at the moment they read a lot of code without it. Told only in
//! their instructions, agents mostly print long files anyway, and what they print is sent
//! again with every later turn. So a long code file read whole comes back as its outline, and
//! a shell command that printed a lot of code says what would have cost less.
//!
//! What an agent asked for precisely is never held back: Read with an offset or a limit, and
//! what a command printed, always come through whole. Where the map has no answer (it's off,
//! slow, or doesn't know the file), the tool's own answer stays as it was.

use super::{Hub, code};
use crate::code_map::{Snapshot, lookup};
use crate::engine::tools::Outcome;
use serde_json::Value;
use std::time::Duration;

/// An answer with more characters than this is long: about 3,000 tokens, or 300 lines of code.
const LONG: usize = 12_000;
/// An outline replaces a file only when it's at least this many times shorter than the answer.
const WORTH_IT: usize = 2;
/// The longest a tool's answer waits for the map: a project's first map can take a while.
const MAP_WAIT: Duration = Duration::from_secs(3);

/// `outcome`, what tool `name` answered agent `agent`, steered to the code map if it should be.
pub async fn steer(hub: &Hub, agent: &str, name: &str, input: &Value, outcome: Outcome) -> Outcome {
    if !wants_steering(name, input, &outcome) || !code::offered(hub) {
        return outcome;
    }
    let Some(agents) = hub.agents() else { return outcome };
    let Ok(Ok(snapshot)) = tokio::time::timeout(MAP_WAIT, agents.code_snapshot(agent)).await else { return outcome };
    let shown = outcome.output.chars().count();
    let outcome = steered(&snapshot, name, input, outcome);
    if name == "Read"
        && outcome.output.starts_with(lookup::OUTLINE_INSTEAD)
        && let Some(path) = input["file_path"].as_str()
    {
        // It measures the file: reading it is no work for the runtime's threads. Waited for, so
        // it's known before the agent has its answer.
        let (agent, path, answer) = (agent.to_string(), path.to_string(), outcome.output.chars().count());
        let _ = tokio::task::spawn_blocking(move || agents.note_outlined(&agent, &path, shown, answer)).await;
    }
    outcome
}

/// Whether an answer is a long one the map may have something to say about.
fn wants_steering(name: &str, input: &Value, outcome: &Outcome) -> bool {
    let steerable = match name {
        "Read" => !outcome.is_error && input["offset"].is_null() && input["limit"].is_null(),
        "Bash" => input["command"].as_str().is_some_and(lookup::prints_files),
        _ => false,
    };
    steerable && outcome.image.is_none() && outcome.output.chars().count() > LONG
}

fn steered(snapshot: &Snapshot, name: &str, input: &Value, mut outcome: Outcome) -> Outcome {
    if name == "Read" {
        let outline = input["file_path"].as_str().and_then(|path| lookup::outline_of_code(snapshot, path));
        if let Some(outline) = outline.filter(|outline| outline.chars().count() * WORTH_IT <= outcome.output.chars().count()) {
            outcome.output = format!(
                "{} Get the code of its definitions by name with code_symbols, several at once, or Read the lines you need with offset and limit; that always shows the text itself.\n\n{outline}",
                lookup::OUTLINE_INSTEAD
            );
        }
        return outcome;
    }
    let files = lookup::files_named(snapshot, input["command"].as_str().unwrap_or_default());
    if let Some(first) = files.first() {
        outcome.output.push_str(&format!(
            "\n\n[Vixen: this printed a lot of code, which stays in your context for every later turn. Next time, get only what you need: code_symbols gives the code of definitions by name, several at once, and code_outline on {first} lists what it defines.]"
        ));
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tools::{fail, ok};
    use serde_json::json;

    #[test]
    fn only_long_answers_nobody_asked_for_precisely_are_steered() {
        let long = || ok("x".repeat(LONG + 1));
        assert!(wants_steering("Read", &json!({"file_path": "a.rs"}), &long()));
        assert!(!wants_steering("Read", &json!({"file_path": "a.rs"}), &ok("x".repeat(LONG))), "a short file is read as it is");
        assert!(!wants_steering("Read", &json!({"file_path": "a.rs", "offset": 1}), &long()));
        assert!(!wants_steering("Read", &json!({"file_path": "a.rs", "limit": 2000}), &long()));
        assert!(!wants_steering("Read", &json!({"file_path": "a.rs"}), &fail("x".repeat(LONG + 1))));
        assert!(wants_steering("Bash", &json!({"command": "cd src && sed -n 1,900p a.rs"}), &long()));
        assert!(!wants_steering("Bash", &json!({"command": "cargo test"}), &long()), "a build's output isn't code");
        assert!(!wants_steering("Grep", &json!({"pattern": "a"}), &long()));
    }
}

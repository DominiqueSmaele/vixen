//! The code map's tools: an agent's lookups in Vixen's index of the code it works on (see
//! `crate::code_map`). They only look, so they run without asking in every mode, and a
//! research subagent gets them too.

use super::Hub;
use super::team::Def;
use crate::code_map::languages::{KINDS, Kind};
use crate::code_map::{lookup, search};
use serde_json::{Value, json};

pub const DEFS: &[Def] = &[
    Def {
        name: "code_map",
        description: "Vixen's map of the project's code, without reading it: its folders and files, what each is for, and the types and functions each file defines. Start here in a project you don't know, then narrow down with path. It's up to date with your worktree, uncommitted changes included.",
        schema: || json!({"type": "object", "properties": {"path": {"type": "string", "description": "A folder (or file) relative to the project root; leave it out for the whole project."}}}),
        read_only: true,
    },
    Def {
        name: "code_outline",
        description: "The outline of a file from Vixen's code map: each type, function, method and constant with its line range, how it's declared and the first line of its doc comment. Use it instead of reading a long file, then Read only the lines you need.",
        schema: || json!({"type": "object", "properties": {"path": {"type": "string", "description": "The file, relative to the project root."}}, "required": ["path"]}),
        read_only: true,
    },
    Def {
        name: "code_symbols",
        description: "Get the code of types, functions, methods or constants by name, from Vixen's code map: each with its file and numbered lines, ready to edit, and with what uses it, which tests do, and what it calls. Ask for several names at once instead of searching for each and then printing its lines. Type::method finds a method of one type; part of a name lists what is named like it. A test with a title, as in test('pays back', …), is found by that title.",
        schema: || {
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "The name, part of it, or Type::name. Several go between commas, such as Cart, Cart::total, checkout."},
                "kind": {"type": "string", "enum": KINDS, "description": "Only definitions of this kind."}
            }, "required": ["name"]})
        },
        read_only: true,
    },
    Def {
        name: "code_search",
        description: "Ask Vixen's code map about the project in plain words, such as “how is a refund paid out?”: get the code of the few definitions that fit best, and a list of others likely. One call instead of several searches when you don't know the names yet. It matches words, so use ones the code would.",
        schema: || {
            json!({"type": "object", "properties": {
                "question": {"type": "string", "description": "What you want to find or understand, in a few specific words."},
                "path": {"type": "string", "description": "Only code in this folder or file."}
            }, "required": ["question"]})
        },
        read_only: true,
    },
    Def {
        name: "code_references",
        description: "Where a name (a function, type, method or constant) is used in the project's code, each line with the function or type it's in. Leaves out comments, strings and the definitions themselves. Use it to see who calls something before changing it.",
        schema: || {
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "One name, such as save_settings or AgentManager."},
                "path": {"type": "string", "description": "Only uses in this folder or file."}
            }, "required": ["name"]})
        },
        read_only: true,
    },
    Def {
        name: "code_related",
        description: "What a file imports, resolved to the project's files (and the packages from outside it), and which of the project's files import it.",
        schema: || json!({"type": "object", "properties": {"path": {"type": "string", "description": "The file, relative to the project root."}}, "required": ["path"]}),
        read_only: true,
    },
];

/// Whether agents get these tools: the code map is on in Settings.
pub fn offered(hub: &Hub) -> bool {
    hub.agents().is_some_and(|agents| agents.code_map_on())
}

pub fn is_code_tool(name: &str) -> bool {
    DEFS.iter().any(|def| def.name == name)
}

/// Answer a lookup. `credit` counts what it saved toward the code map's savings: not for a
/// research subagent, whose reads never reach its agent's tally to take credit back.
pub async fn call(hub: &Hub, agent: &str, name: &str, input: &Value, credit: bool) -> Result<String, String> {
    let Some(agents) = hub.agents() else {
        return Err("Vixen's agents aren't available.".into());
    };
    let text = |key: &str| input[key].as_str().map(str::trim).unwrap_or_default().to_string();
    let snapshot = agents.code_snapshot(agent).await?;
    // What the agent would have read without this lookup, for what the code map saves.
    let kind = Kind::from_name(&text("kind"));
    let stands_in = lookup::stands_in_for(&snapshot, name, &text("path"), &text("name"), kind);
    let answer = answer(snapshot, name, input).await;
    if let Ok(found) = &answer
        && credit
    {
        // It measures the files it stood in for: reading them is no work for the runtime's threads.
        let (agent, chars) = (agent.to_string(), found.chars().count());
        let _ = tokio::task::spawn_blocking(move || agents.credit_lookup(&agent, &stands_in, chars)).await;
    }
    answer
}

/// Answer a lookup in `snapshot`. Those that read files, or resolve every file's imports, run
/// off the async runtime's threads.
pub async fn answer(snapshot: crate::code_map::Snapshot, name: &str, input: &Value) -> Result<String, String> {
    let text = |key: &str| input[key].as_str().map(str::trim).unwrap_or_default().to_string();
    match name {
        "code_map" => lookup::map(&snapshot, &text("path")),
        "code_outline" => match text("path") {
            path if path.is_empty() => Err("path is required: the file to outline.".into()),
            path => lookup::outline(&snapshot, &path),
        },
        "code_symbols" => {
            let kind = match text("kind") {
                kind if kind.is_empty() => None,
                kind => Some(Kind::from_name(&kind).ok_or_else(|| format!("kind is one of {}.", KINDS.join(", ")))?),
            };
            let name = text("name");
            off_runtime(move || lookup::definitions(&snapshot, &name, kind)).await
        }
        "code_search" => {
            let (question, path) = (text("question"), text("path"));
            off_runtime(move || search::search(&snapshot, &question, &path)).await
        }
        "code_references" => {
            let (name, path) = (text("name"), text("path"));
            off_runtime(move || lookup::references(&snapshot, &name, &path)).await
        }
        "code_related" => match text("path") {
            path if path.is_empty() => Err("path is required: the file whose imports to show.".into()),
            path => off_runtime(move || lookup::related(&snapshot, &path)).await,
        },
        _ => Err(format!("There is no Vixen tool called {name}.")),
    }
}

async fn off_runtime(lookup: impl FnOnce() -> Result<String, String> + Send + 'static) -> Result<String, String> {
    tokio::task::spawn_blocking(lookup).await.map_err(|_| "The lookup stopped before it finished.".to_string())?
}

/// The code map's tools as a model is told about them.
pub fn specs() -> Vec<crate::engine::tools::Spec> {
    DEFS.iter().map(|def| crate::engine::tools::Spec { name: def.name.into(), description: def.description.into(), schema: (def.schema)() }).collect()
}

//! The skill tools: an agent finds the project's and the user's skills, and reads the one that
//! fits its task (see `agents/skills.rs`). They only look, so they run without asking in every
//! mode. Only for agents whose runtime has no skills of its own.

use super::Hub;
use super::team::Def;
use crate::engine::tools::Spec;
use serde_json::{Value, json};

pub const DEFS: &[Def] = &[
    Def {
        name: "skills_search",
        description: "List the skills you can use, with what each is for: step-by-step instructions the project and the user keep for certain kinds of work. Leave out query for all of them. Then read the one that fits with skills_read.",
        schema: || json!({"type": "object", "properties": {"query": {"type": "string", "description": "A few words about the work, such as “release notes”: only skills with one of them in their name or description."}}}),
        read_only: true,
    },
    Def {
        name: "skills_read",
        description: "Read a skill's full instructions by its name, with the folder it's kept in and the other files there. With file, read one of those files instead; Read can't reach the user's skills.",
        schema: || {
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "The skill's name from skills_search."},
                "file": {"type": "string", "description": "Another file of the skill, relative to its folder, such as scripts/check.sh."},
                "offset": {"type": "integer", "description": "First line to read, counting from 1, to read on in a long one."}
            }, "required": ["name"]})
        },
        read_only: true,
    },
];

/// Whether agent `agent` gets these tools: its runtime doesn't find skills itself.
pub fn offered(hub: &Hub, agent: &str) -> bool {
    hub.agents().is_some_and(|agents| agents.has_skill_tools(agent))
}

pub fn is_skill_tool(name: &str) -> bool {
    DEFS.iter().any(|def| def.name == name)
}

pub fn specs() -> impl Iterator<Item = Spec> {
    DEFS.iter().map(|def| Spec { name: def.name.into(), description: def.description.into(), schema: (def.schema)() })
}

/// For the agent's system prompt: the skills themselves too, as an agent rarely looks for what
/// it doesn't know about. Empty when there are none, or the tools aren't offered.
pub fn instructions(hub: &Hub, agent: &str) -> String {
    let skills = hub.agents().filter(|agents| agents.has_skill_tools(agent)).and_then(|agents| agents.skills_prompt(agent));
    skills.map_or_else(String::new, |skills| {
        format!(
            "\n- skills_search and skills_read find and read skills: step-by-step instructions the project and the user keep for certain kinds of work. Before you start on a task, check whether one fits; if so, read it with skills_read and follow it. The skills now:\n{skills}"
        )
    })
}

pub async fn call(hub: &Hub, agent: &str, name: &str, input: &Value) -> Result<String, String> {
    let agents = hub.agents().ok_or("Vixen's agents aren't available.")?;
    let text = |key: &str| input[key].as_str().map(str::trim).filter(|value| !value.is_empty()).map(str::to_string);
    match name {
        "skills_search" => agents.search_skills(agent, text("query").unwrap_or_default()).await,
        "skills_read" => {
            let skill = text("name").ok_or("name is required: the skill to read, as skills_search lists it.")?;
            let offset = input["offset"].as_u64().and_then(|offset| usize::try_from(offset).ok()).unwrap_or(1);
            agents.read_skill(agent, skill, text("file"), offset).await
        }
        _ => Err(format!("There is no Vixen tool called {name}.")),
    }
}

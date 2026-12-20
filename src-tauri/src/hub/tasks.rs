//! The tool an agent the user started uses to split a request with several separate
//! features into one task each, once the user agrees: small branches are reviewed and merged
//! sooner than one branch with everything.

use super::Hub;
use super::team::Def;
use crate::agents::{AgentManager, Role};
use crate::engine::tools::Spec;
use serde_json::{Value, json};
use std::sync::Arc;

pub const DEFS: &[Def] = &[Def {
    name: "task_start",
    description: "Start a separate task for the user: a new agent with its own worktree and branch from your base branch, on your model. \
Only once the user agreed to split their request. It can't see your conversation, so give it the whole task. Returns at once.",
    schema: || {
        json!({"type": "object", "properties": {
            "task": {"type": "string", "description": "The complete task: what to build or fix, where, how to check it, and what to leave to other tasks."}
        }, "required": ["task"]})
    },
    read_only: false,
}];

/// For the agent's system prompt, when the tool is offered.
pub const INSTRUCTIONS: &str = "\n- task_start starts a separate task. When the user asks for several separate features or fixes in one message, \
suggest one task per feature before you start: small branches get reviewed and merged sooner. \
Start them only once the user agrees, and keep one of them here yourself.";

/// Only to agents the user started, while the setting is on.
pub fn offered(hub: &Hub, agent: &str) -> bool {
    hub.agents().filter(|agents| agents.split_requests_on()).and_then(|agents| agents.agent(agent).ok()).is_some_and(|agent| matches!(agent.role, Role::Solo | Role::Lead))
}

pub fn is_task_tool(name: &str) -> bool {
    DEFS.iter().any(|def| def.name == name)
}

pub fn specs() -> impl Iterator<Item = Spec> {
    DEFS.iter().map(|def| Spec { name: def.name.into(), description: def.description.into(), schema: (def.schema)() })
}

pub fn call(agents: &Arc<AgentManager>, agent: &str, input: &Value) -> Result<String, String> {
    let task = input["task"].as_str().map(str::trim).filter(|task| !task.is_empty()).ok_or("task is required: say what the new task should do.")?;
    let started = agents.start_task(agent, task)?.agent;
    Ok(format!("Started the task “{}” on branch {}. The user follows it in Vixen's task list.", started.title, started.branch))
}

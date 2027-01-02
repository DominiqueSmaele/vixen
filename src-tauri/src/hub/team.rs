//! The tools a lead agent uses to run its team: start workers and reviewers, see how they're
//! doing, wait for them, talk to them, and merge or discard their work.

use super::Hub;
use crate::agents::handoff::REPORT_FILES;
use crate::agents::team::ChildView;
use crate::agents::{AgentManager, AgentStatus, Role};
use crate::engine::tools::Spec;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_WAIT: u64 = 300;
const MAX_WAIT: u64 = 600;
const POLL: Duration = Duration::from_millis(400);

pub struct Def {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
    pub read_only: bool,
}

pub const DEFS: &[Def] = &[
    Def {
        name: "agent_spawn",
        description: "Start a worker agent on part of your task. It gets its own worktree on a new branch from your branch's last commit, its own app port and database, and your model unless you name another. Returns its id at once; it works in the background and you're told when it finishes. With reviewer set, it instead reviews the changes in your worktree without editing anything.",
        schema: || {
            json!({"type": "object", "properties": {
                "task": {"type": "string", "description": "The complete task: what to do, where, how to check it, and what to leave alone. It can't see your conversation."},
                "reviewer": {"type": "boolean", "description": "Start a reviewer of your own changes instead of a worker."},
                "model": {"type": "string", "description": "The model it runs on, as Provider/model. Leave it out for the usual one: your own, or for a reviewer the one the user picked for reviews. Name another when the user asks for it, or when the task clearly suits it better; it may cost the user more."}
            }, "required": ["task"]})
        },
        read_only: false,
    },
    Def {
        name: "agent_list",
        description: "List the agents you started: their ids, status (preparing, working, needs_you, idle, failed), the start of their last message and any conflicts.",
        schema: || json!({"type": "object", "properties": {}}),
        read_only: true,
    },
    Def {
        name: "agent_wait",
        description: "Wait until the agents you name (by default all your busy ones) have finished their turns, then give their reports. Gives up after timeout_seconds. With nothing else to do meanwhile, end your turn instead of waiting again: each report reaches you as a message when its agent finishes.",
        schema: || {
            json!({"type": "object", "properties": {
                "ids": {"type": "array", "items": {"type": "string"}, "description": "The agents to wait for."},
                "timeout_seconds": {"type": "integer", "description": "How long to wait (default 300, at most 600)."}
            }})
        },
        read_only: true,
    },
    Def {
        name: "agent_read",
        description: "Read one of your agents' last message in full, with every file it changed, how the project's check stands on them and what they conflict with. Its worktree path is included, so you can read its files too.",
        schema: || json!({"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}),
        read_only: true,
    },
    Def {
        name: "agent_send",
        description: "Send one of your agents a follow-up message, such as a correction or the next step. It starts working again.",
        schema: || json!({"type": "object", "properties": {"id": {"type": "string"}, "message": {"type": "string"}}, "required": ["id", "message"]}),
        read_only: false,
    },
    Def {
        name: "agent_merge",
        description: "Commit a finished worker's changes and merge its branch into yours (in your worktree), then remove its worktree. Fails without merging anything if the branches conflict.",
        schema: || {
            json!({"type": "object", "properties": {
                "id": {"type": "string"},
                "message": {"type": "string", "description": "The commit message for its changes."}
            }, "required": ["id", "message"]})
        },
        read_only: false,
    },
    Def {
        name: "agent_discard",
        description: "Stop one of your agents and throw its work away: its worktree, branch and database.",
        schema: || json!({"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}),
        read_only: false,
    },
];

/// Only leads run teams.
pub fn offered(hub: &Hub, agent: &str) -> bool {
    hub.agents().and_then(|agents| agents.agent(agent).ok()).is_some_and(|agent| agent.role == Role::Lead)
}

/// The team tools, with `models` as the ones `agent_spawn` can name; without any, it can't name one.
pub fn specs(models: &[String]) -> impl Iterator<Item = Spec> {
    DEFS.iter().map(move |def| {
        let mut schema = (def.schema)();
        if let Some(properties) = schema["properties"].as_object_mut().filter(|properties| properties.contains_key("model")) {
            if models.is_empty() {
                properties.remove("model");
            } else {
                properties["model"]["enum"] = json!(models);
            }
        }
        Spec { name: def.name.into(), description: def.description.into(), schema }
    })
}

pub async fn call(agents: &Arc<AgentManager>, lead: &str, name: &str, input: &Value) -> Result<String, String> {
    let text = |key: &str| input[key].as_str().map(str::trim).filter(|value| !value.is_empty()).map(str::to_string);
    let id = || text("id").ok_or_else(|| "id is required.".to_string());
    // Every id must be one of its own.
    let own = |id: &str| agents.child(lead, id);
    match name {
        "agent_spawn" => {
            let task = text("task").ok_or("task is required: say what the agent should do.")?;
            let reviewer = input["reviewer"].as_bool().unwrap_or(false);
            let view = agents.spawn(lead, &task, reviewer, text("model").as_deref())?;
            let agent = view.agent;
            Ok(if reviewer {
                format!("Started reviewer {} (“{}”). You'll be told when its review is ready.", agent.id, agent.title)
            } else {
                format!("Started worker {} (“{}”) on branch {}. You'll be told when it finishes.", agent.id, agent.title, agent.branch)
            })
        }
        "agent_list" => {
            let children = agents.children(lead);
            if children.is_empty() {
                return Ok("You haven't started any agents.".into());
            }
            let views: Vec<ChildView> = children.iter().filter_map(|child| own(&child.id).ok()).collect();
            Ok(views.iter().map(|view| with_facts(line(view, 200), &agents.worker_conflicts(&view.id))).collect::<Vec<_>>().join("\n"))
        }
        "agent_wait" => {
            let ids: Vec<String> = match input["ids"].as_array() {
                Some(ids) if !ids.is_empty() => ids.iter().filter_map(|id| id.as_str().map(str::to_string)).collect(),
                _ => agents.children(lead).into_iter().filter(|child| busy(child.status, child.limit_wait.is_some())).map(|child| child.id).collect(),
            };
            if ids.is_empty() {
                return Ok("None of your agents is working.".into());
            }
            for id in &ids {
                own(id)?;
            }
            let timeout = Duration::from_secs(input["timeout_seconds"].as_u64().unwrap_or(DEFAULT_WAIT).clamp(1, MAX_WAIT));
            let started = Instant::now();
            loop {
                let views: Vec<ChildView> = ids.iter().filter_map(|id| own(id).ok()).collect();
                let done = views.iter().all(|view| !busy(view.status, view.waits_for_limit));
                if done || started.elapsed() >= timeout {
                    let settled: Vec<String> = views.iter().filter(|view| !busy(view.status, view.waits_for_limit)).map(|view| view.id.clone()).collect();
                    agents.mark_reported(&settled);
                    let gone = ids.len() - views.len();
                    let mut out = if done {
                        String::new()
                    } else {
                        format!(
                            "Still working after {} seconds. If you have nothing else to do, end your turn: their reports come to you as a message when they finish.\n\n",
                            timeout.as_secs()
                        )
                    };
                    let mut lines = Vec::new();
                    for view in &views {
                        lines.push(if busy(view.status, view.waits_for_limit) {
                            line(view, 200)
                        } else {
                            with_facts(line(view, 4_000), &agents.handoff_now(&view.id, REPORT_FILES).await)
                        });
                    }
                    out.push_str(&lines.join("\n\n"));
                    if gone > 0 {
                        out.push_str(&format!("\n\n{gone} of them no longer exist (merged or discarded)."));
                    }
                    return Ok(out);
                }
                tokio::time::sleep(POLL).await;
            }
        }
        "agent_read" => {
            let view = own(&id()?)?;
            agents.mark_reported(std::slice::from_ref(&view.id));
            let facts = agents.handoff_now(&view.id, usize::MAX).await;
            let worktree = agents.worktree_of(&view.id).map(|path| path.display().to_string()).unwrap_or_default();
            Ok(with_facts(format!("{}\n\nWorktree: {worktree}", line(&view, usize::MAX)), &facts))
        }
        "agent_send" => {
            let view = own(&id()?)?;
            let message = text("message").ok_or("message is required.")?;
            agents.send(&view.id, &message)?;
            Ok(format!("Sent to {}. It's working on it.", view.id))
        }
        "agent_merge" => {
            let view = own(&id()?)?;
            if view.role != Role::Worker {
                return Err("Only a worker's changes can be merged. A reviewer changes nothing.".into());
            }
            if view.waits_for_limit {
                return Err("It isn't done: a limit of the user's stopped it part-way. It goes on by itself after that, and you'll be told when it finishes.".into());
            }
            let message = text("message").ok_or("message is required: the commit message.")?;
            agents.merge(&view.id, &message).await
        }
        "agent_discard" => {
            let view = own(&id()?)?;
            Ok(match agents.discard(&view.id).await? {
                Some(warning) => format!("Discarded “{}”. {warning}", view.title),
                None => format!("Discarded “{}”.", view.title),
            })
        }
        _ => Err(format!("There is no Vixen tool called {name}.")),
    }
}

/// Not done yet: at work, waiting to start, or stopped at the Claude or spending limit until that lets it go on.
fn busy(status: AgentStatus, waits_for_limit: bool) -> bool {
    waits_for_limit || matches!(status, AgentStatus::Queued | AgentStatus::Preparing | AgentStatus::Working)
}

/// What Vixen knows about an agent's work under what it said itself.
fn with_facts(said: String, facts: &str) -> String {
    if facts.is_empty() { said } else { format!("{said}\n{facts}") }
}

/// An agent's status as another agent reads it.
pub(super) fn status_words(status: AgentStatus, waits_for_limit: bool) -> &'static str {
    match status {
        AgentStatus::Queued => "queued (waits for room: the user limits how many agents work at once)",
        AgentStatus::Preparing => "preparing",
        AgentStatus::Working => "working",
        AgentStatus::NeedsYou => "needs_you (waiting for the user to allow or answer something)",
        AgentStatus::Idle if waits_for_limit => "stopped part-way at a limit of the user's (goes on by itself after that)",
        AgentStatus::Idle => "idle (turn finished)",
        AgentStatus::Failed => "failed",
    }
}

fn line(view: &ChildView, max: usize) -> String {
    let status = status_words(view.status, view.waits_for_limit);
    let kind = if view.role == Role::Reviewer { "reviewer" } else { "worker" };
    let mut out = format!("- {} [{kind}] “{}” on {}: {status}", view.id, view.title, view.branch);
    if let Some(error) = &view.error {
        out.push_str(&format!("\n  Error: {error}"));
    }
    if let Some(message) = &view.last_message {
        let clipped: String = message.chars().take(max).collect();
        let more = if message.chars().count() > max { "…" } else { "" };
        out.push_str(&format!("\n  Last message: {clipped}{more}"));
    }
    out
}

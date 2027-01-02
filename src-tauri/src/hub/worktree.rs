//! The engine's worktree tools (Read, Write, Edit, Glob, Grep, WebFetch, WebSearch, Bash and
//! Task), served over MCP to Claude Code agents that run on Vixen's tools instead of their own.
//! Task starts a research session: a one-off Claude Code run whose only tools are the ones
//! here that look. Without a search service both search the web with Claude Code's own
//! WebSearch, which isn't served here. An agent that plans also gets `ExitPlanMode`, to hand the
//! user its plan.

use super::Hub;
use super::steer::steer;
use crate::agents::{OWN_SEARCH, VixenTools};
use crate::engine::plan;
use crate::engine::rules::Rules;
use crate::engine::tools::{self as engine_tools, Outcome, Spec, fail, ok};
use serde_json::Value;

/// What a research session may use: looking only, so it can't step on the agent's work.
const RESEARCH_TOOLS: &[&str] = &["Read", "Glob", "Grep", "WebFetch", "WebSearch"];
/// The models a Claude Code agent may pick for a research session, by Claude Code's names for
/// the latest of each, quickest first.
const RESEARCH_MODELS: &[&str] = &["haiku", "sonnet", "opus"];

pub fn research_models() -> Vec<String> {
    RESEARCH_MODELS.iter().map(|model| (*model).to_string()).collect()
}

/// Whether `name` is one of the worktree tools.
pub fn is_worktree_tool(name: &str) -> bool {
    name == "Task" || name == plan::EXIT_PLAN || engine_tools::TOOLS.iter().any(|tool| tool.name == name)
}

/// The tools an agent on Vixen's tools gets: all of them, but no Write or Edit for a reviewer.
/// One that plans keeps them, refused until its plan is approved: Claude Code reads the list
/// once, when it starts, and an approved plan goes on in the same run.
pub fn specs(vixen: &VixenTools) -> Vec<Spec> {
    let mut specs: Vec<Spec> = vixen.toolbox.tools(false).into_iter().filter(|spec| !(vixen.read_only && changes_files(&spec.name))).collect();
    specs.push(engine_tools::task_spec(&vixen.subagent_models));
    if vixen.permission_mode == plan::PLAN {
        specs.push(plan::exit_plan_spec());
    }
    specs
}

/// The tools a research session gets: looking only, and the web only where the agent's
/// permission mode lets it go there without asking.
pub fn research_specs(vixen: &VixenTools) -> Vec<Spec> {
    vixen
        .toolbox
        .tools(false)
        .into_iter()
        .filter(|spec| RESEARCH_TOOLS.contains(&spec.name.as_str()) && (vixen.permission_mode != "default" || !spec.name.starts_with("Web")))
        .collect()
}

/// Whether a research session searches the web with Claude Code's own WebSearch. It has nobody to
/// ask and Vixen doesn't see its searches, so it only gets the tool where no mode or rule has a
/// say in what is searched for.
fn research_searches_with_claude_code(vixen: &VixenTools, rules: &Rules) -> bool {
    vixen.searches_with_claude_code() && vixen.permission_mode != "default" && !rules.deny_some(OWN_SEARCH)
}

pub async fn call(hub: &Hub, agent: &str, vixen: &VixenTools, name: &str, input: &Value) -> Outcome {
    if vixen.read_only && changes_files(name) {
        return fail("This agent reviews only: it can't change files. Describe the change in your review instead.");
    }
    if name == "Task" {
        return research(hub, agent, vixen, input).await;
    }
    // Claude Code asks Vixen before each call, and Vixen hands the plan to the user: a call
    // that gets here was approved.
    if name == plan::EXIT_PLAN {
        return ok(plan::approved(input));
    }
    if vixen.permission_mode == plan::PLAN
        && let Some(refusal) = plan::planning_refusal(name, input, vixen.looking)
    {
        return fail(refusal);
    }
    // Vixen sets the worktree up when it's asked about the first change; this covers a change
    // that wasn't asked about.
    if vixen.looking && engine_tools::needs_worktree(name, input) {
        let Some(agents) = hub.agents() else {
            return fail("Vixen's agents aren't available.");
        };
        return fail(agents.set_up_now(agent).await.unwrap_or_else(|error| format!("Vixen couldn't set up this task's worktree, so nothing ran. {error}")));
    }
    let outcome = engine_tools::run(name, input, &vixen.toolbox).await;
    steer(hub, agent, name, input, outcome).await
}

/// A call from a research session of agent `agent`: only the tools it was given.
pub async fn call_for_research(hub: &Hub, agent: &str, vixen: &VixenTools, name: &str, input: &Value) -> Outcome {
    if !research_specs(vixen).iter().any(|spec| spec.name == name) {
        return fail(format!("{name} isn't available to a subagent: it can only read, search and look things up."));
    }
    let outcome = engine_tools::run(name, input, &vixen.toolbox).await;
    steer(hub, agent, name, input, outcome).await
}

/// Run Task: a one-off Claude Code session that reaches the hub with its own token, which
/// only offers the looking tools. Its token is gone once it answers or is cancelled.
async fn research(hub: &Hub, agent: &str, vixen: &VixenTools, input: &Value) -> Outcome {
    let prompt = input["prompt"].as_str().unwrap_or_default().trim();
    if prompt.is_empty() {
        return fail("prompt is required: say what to find out.");
    }
    let Some(agents) = hub.agents() else {
        return fail("Vixen's agents aren't available.");
    };
    let model = match engine_tools::task_model(input, &vixen.subagent_models) {
        Ok(picked) => picked.or_else(|| vixen.model.clone()),
        Err(error) => return fail(error),
    };
    // Revoked when dropped, so a Task cancelled midway doesn't leave it working.
    let token = hub.research_token(agent, prompt);
    let code = if super::code::offered(hub) { super::code::specs() } else { Vec::new() };
    let mut allowed: Vec<String> = research_specs(vixen).iter().chain(&code).map(|spec| format!("mcp__{}__{}", super::SERVER_NAME, spec.name)).collect();
    if agents.rules_for(agent).is_some_and(|(rules, _)| research_searches_with_claude_code(vixen, &rules)) {
        allowed.push(OWN_SEARCH.into());
    }
    let answer = agents.research(agent, &hub.mcp_config(&token), &allowed, model.as_deref(), prompt).await;
    drop(token);
    match answer {
        Ok(answer) => ok(answer),
        Err(error) => fail(error),
    }
}

fn changes_files(name: &str) -> bool {
    matches!(name, "Write" | "Edit")
}

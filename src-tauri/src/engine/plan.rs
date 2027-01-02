//! Plan mode, as Vixen's own tools apply it: while an agent plans it reads, searches and runs
//! commands that only look, and changes nothing. It hands the user its plan with `ExitPlanMode`;
//! the agent manager shows it, and once the user approves it the agent carries on in the mode
//! the user picked. Claude Code on its own tools has its own plan mode, with a tool of the same name.

use super::tools::{Spec, only_looks};
use serde_json::{Value, json};

/// The permission mode in which the agent only plans until the user approves its plan.
pub const PLAN: &str = "plan";

/// The tool that hands the user the plan: Claude Code's own name for it, which Vixen's tools share.
pub const EXIT_PLAN: &str = "ExitPlanMode";

/// The tools that change files: refused while planning.
const EDITS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

/// Told to agents on Vixen's tools that plan, in their system prompt. Claude Code on its own
/// tools gets its own plan mode's instructions instead.
pub const PLAN_PROMPT: &str = "\n\nYou are planning: the user wants to see your plan before anything changes. \
Read and search the project, and run only commands that look, to work out how to do the task. \
Don't change files or run commands that change anything: Vixen refuses them until the user approves your plan. \
When the plan is ready, call ExitPlanMode with the whole plan in Markdown as `plan`: what changes in which files, in what order, and how to check it works. \
Write it for someone who will carry it out without asking you anything. \
The user then approves it, perhaps edited, or tells you what to change; carry on as their answer says. \
If the task needs no changes, such as a question, just answer it without a plan.";

/// `ExitPlanMode`, for agents on Vixen's tools while they plan.
pub fn exit_plan_spec() -> Spec {
    Spec {
        name: EXIT_PLAN.into(),
        description: "Hand the user your plan for approval, once you have worked it out. Nothing changes until they approve it; then you carry it out. If they want changes, you get their feedback: revise the plan and call this again.".into(),
        schema: json!({
            "type": "object",
            "properties": {
                "plan": { "type": "string", "description": "The whole plan, in Markdown: what changes in which files, in what order, and how to check it works." }
            },
            "required": ["plan"]
        }),
    }
}

/// The plan an `ExitPlanMode` call hands over; empty if it names none.
pub fn plan_of(input: &Value) -> &str {
    input["plan"].as_str().unwrap_or_default()
}

/// Why a call can't run while the agent plans; None lets it go on to the usual checks, where
/// what only looks runs and the rest asks the user. An agent that is only looking has no
/// worktree for a command that changes something to run in, and planning sets none up.
/// A follow-up to another task has work done before the user approved any.
/// Every edit is refused: only Claude Code's own plan mode may write its plan file, which its
/// caller allows first (see `is_claude_codes_plan_file`).
pub fn planning_refusal(name: &str, input: &Value, looking: bool) -> Option<String> {
    let name = name.strip_prefix("mcp__vixen__").unwrap_or(name);
    if is_edit(name) {
        return Some(
            "You're planning, so nothing changes yet: Vixen refused this edit. Finish working out the plan, then hand it to the user with ExitPlanMode. Once they approve it, make the changes.".into(),
        );
    }
    if name == "task_send" {
        return Some(NO_FOLLOW_UPS.into());
    }
    if name == "Bash" && looking && !only_looks(input["command"].as_str().unwrap_or_default()) {
        return Some(
            "You're planning, so only commands that look run, such as ls, cat, grep or git log: Vixen refused this one. Put it in your plan instead, and hand the plan to the user with ExitPlanMode.".into(),
        );
    }
    None
}

/// Why an agent that plans can't message a task it started.
pub const NO_FOLLOW_UPS: &str = "You're planning, so nothing changes yet, in the tasks you started either: your message wasn't sent. Put it in your plan instead.";

/// Whether a tool changes files, by Claude Code's names or Vixen's.
pub fn is_edit(name: &str) -> bool {
    EDITS.contains(&name.strip_prefix("mcp__vixen__").unwrap_or(name))
}

/// Whether an edit is of the file Claude Code keeps its plan in, which its own plan mode lets
/// it write: one file in a `.claude/plans` folder, that doesn't climb out of it.
pub fn is_claude_codes_plan_file(input: &Value) -> bool {
    let Some(path) = input["file_path"].as_str() else { return false };
    let only_one = input.get("paths").is_none() && input.get("notebook_path").is_none();
    let climbs = std::path::Path::new(path).components().any(|part| part == std::path::Component::ParentDir);
    only_one && !climbs && path.contains("/.claude/plans/")
}

/// What an agent hears when the user approves its plan: the plan to follow, as the user left it.
pub fn approved(input: &Value) -> String {
    let plan = plan_of(input).trim();
    if plan.is_empty() {
        return "The user approved your plan. Carry it out now.".into();
    }
    format!("The user approved your plan. Carry it out now. Follow it as written here, which may include the user's own edits:\n\n{plan}")
}

/// What an agent hears when the user keeps it planning, with what they want changed.
pub fn revise(feedback: &str) -> String {
    format!("The user didn't approve the plan yet. They want this changed:\n\n{}\n\nRevise the plan, and hand it to them again with ExitPlanMode.", feedback.trim())
}

/// What an agent that isn't planning hears when it calls `ExitPlanMode`.
pub const NOT_PLANNING: &str = "You aren't planning now: the user already approved a plan, or never asked for one. Carry on with the task.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_refused_while_planning_but_reading_and_looking_go_on() {
        assert!(planning_refusal("Write", &json!({ "file_path": "a.rs", "content": "" }), false).is_some());
        assert!(planning_refusal("mcp__vixen__Edit", &json!({ "file_path": "a.rs" }), false).is_some(), "Vixen's tools by Claude Code's name for them");
        assert!(planning_refusal("mcp__vixen__task_send", &json!({ "id": "a", "message": "Go" }), false).is_some(), "nor is work handed to another task");
        assert!(planning_refusal("task_read", &json!({ "id": "a" }), true).is_none());
        assert!(planning_refusal("Read", &json!({ "file_path": "a.rs" }), true).is_none());
        assert!(planning_refusal("Bash", &json!({ "command": "git log --oneline | head" }), true).is_none());
        assert!(planning_refusal(EXIT_PLAN, &json!({ "plan": "1. Do it" }), true).is_none());
    }

    #[test]
    fn a_command_that_changes_something_is_refused_while_planning_without_a_worktree_and_asks_with_one() {
        let install = json!({ "command": "npm install stripe" });
        assert!(planning_refusal("Bash", &install, true).unwrap().contains("only commands that look"));
        assert!(planning_refusal("Bash", &install, false).is_none(), "with a worktree it goes on to the usual checks, which ask the user");
    }

    #[test]
    fn only_a_single_file_in_claude_codes_plans_folder_is_its_plan_file() {
        let plan_file = json!({ "file_path": "/Users/me/.claude/plans/quiet-fox.md", "content": "# Plan" });
        assert!(is_claude_codes_plan_file(&plan_file));
        assert!(planning_refusal("Write", &plan_file, true).is_some(), "refused unless the caller is Claude Code's own plan mode");
        assert!(!is_claude_codes_plan_file(&json!({ "file_path": "/Users/me/.claude/plans/../../work/a.rs" })), "it doesn't climb out");
        assert!(
            !is_claude_codes_plan_file(&json!({ "file_path": "/Users/me/.claude/plans/p.md", "paths": ["/Users/me/.claude/plans/p.md", "/work/a.rs"] })),
            "nor take another file along"
        );
        assert!(!is_claude_codes_plan_file(&json!({ "file_path": "/work/src/plans.rs" })));
    }

    #[test]
    fn the_agent_hears_the_plan_it_follows_and_what_to_change() {
        let heard = approved(&json!({ "plan": "1. Add shout()\n2. Test it" }));
        assert!(heard.contains("approved") && heard.ends_with("1. Add shout()\n2. Test it"), "{heard}");
        assert_eq!(approved(&json!({})), "The user approved your plan. Carry it out now.");
        let told = revise("  Use a table instead.  ");
        assert!(told.contains("Use a table instead.\n\n") && told.contains("ExitPlanMode"), "{told}");
    }
}

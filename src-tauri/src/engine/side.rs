//! What a side conversation may do, whatever it runs in: read, search and run commands that
//! only look. It reads the worktree another agent is working in, so anything else is refused,
//! without asking the user, and so is any tool this file doesn't know.

use super::tools::{leaves_sandbox, only_looks};
use serde_json::Value;

/// The tools that only look, by Vixen's names and the coding CLIs' own.
const LOOKS: &[&str] =
    &["Read", "Glob", "Grep", "LS", "NotebookRead", "WebFetch", "WebSearch", "Task", "Agent", "TodoWrite", "ToolSearch", "BashOutput", "TaskOutput", "KillBash", "TaskStop"];

/// Why a side conversation can't make this call; None for one that only looks.
pub fn refusal(name: &str, input: &Value) -> Option<String> {
    let bare = name.strip_prefix("mcp__vixen__").unwrap_or(name);
    if bare == "Bash" {
        let looks = only_looks(input["command"].as_str().unwrap_or_default()) && !leaves_sandbox(bare, input);
        return (!looks).then(|| "This is a side conversation, so only commands that look run, such as ls, cat, grep or git log: Vixen refused this one. Answer from what you can read, and say which command you would run.".into());
    }
    let looks = LOOKS.contains(&bare) || crate::hub::side_may_call(bare, input);
    (!looks).then(|| format!("This is a side conversation, which only reads: Vixen refused {bare}. Answer from what you can read, and say what you would change."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_side_conversation_reads_searches_and_runs_commands_that_look() {
        for (name, input) in [
            ("Read", json!({ "file_path": "a.rs" })),
            ("mcp__vixen__Grep", json!({ "pattern": "x" })),
            ("WebFetch", json!({ "url": "https://example.com" })),
            ("Bash", json!({ "command": "git log --oneline | head" })),
            ("mail_list", json!({})),
            ("task_list", json!({})),
            ("mcp__vixen__task_read", json!({ "id": "a" })),
            ("conversation_search", json!({ "query": "refund" })),
            ("conversation_read", json!({ "task": "a", "entry": 1 })),
            ("mcp__vixen__code_search", json!({ "question": "refund" })),
            ("dev_server", json!({ "action": "logs" })),
            ("mcp__vixen__github_read", json!({ "target": "12" })),
            ("github_search", json!({ "query": "login" })),
            ("skills_search", json!({})),
            ("mcp__vixen__skills_read", json!({ "name": "fix" })),
        ] {
            assert_eq!(refusal(name, &input), None, "{name}");
        }
    }

    #[test]
    fn everything_else_is_refused_also_tools_vixen_doesnt_know() {
        for (name, input) in [
            ("Write", json!({ "file_path": "a.rs" })),
            ("mcp__vixen__Edit", json!({ "file_path": "a.rs" })),
            ("NotebookEdit", json!({})),
            ("Bash", json!({ "command": "touch a" })),
            ("Bash", json!({ "command": "ls", "outside_sandbox": true })),
            ("Bash", json!({})),
            ("Permissions", json!({})),
            ("ExitPlanMode", json!({ "plan": "1." })),
            ("mcp__other__deploy", json!({})),
            ("dev_server", json!({ "action": "start" })),
            ("service_stop", json!({ "service": "mysql" })),
            ("mail_clear", json!({})),
            // The main agent may be waiting for that very mail.
            ("mail_wait", json!({})),
            ("webhook_wait", json!({})),
            ("task_start", json!({ "task": "x" })),
            ("agent_send", json!({})),
            ("task_send", json!({ "id": "a", "message": "x" })),
            ("browser_open", json!({ "url": "/" })),
        ] {
            assert!(refusal(name, &input).is_some(), "{name} {input}");
        }
    }
}

//! How well `search` answers questions agents really asked while working on Vixen, asked of
//! Vixen's own code. Not part of the normal tests: the code it searches changes all the time.
//! Run it before and after changing how `search` weighs things:
//! `cargo test search_quality -- --ignored --nocapture`.

use super::CodeMaps;
use super::search::search;
use std::path::Path;

/// Questions from agents' conversations, the folder they asked in, and where the answer was: any
/// of these files, or definitions as `file#name`.
const ASKED: &[(&str, &str, &[&str])] = &[
    ("settings for commit, push, merge and create pull request when finishing a task", "", &["ui/settings.ts", "src-tauri/src/agents/finish.rs", "ui/finish-logic.ts"]),
    ("read a file from the agent's worktree for the UI, path stays inside worktree", "src-tauri/src", &["src-tauri/src/agents/files.rs"]),
    ("archive task delete archived restore worktree branch cleanup", "", &["src-tauri/src/agents/archive.rs", "src-tauri/src/agents/clean_up.rs"]),
    ("model picker list of Claude models and reasoning effort choices", "", &["src-tauri/src/providers.rs", "ui/settings-logic.ts"]),
    ("sidebar agent card row rendering with project badge, title, status Working Settled sections", "", &["ui/agents.ts"]),
    ("agent title menu in header: rename, pin, archive, delete, copy", "", &["ui/agents.ts"]),
    ("start a new task on an existing branch or an open pull request", "", &["src-tauri/src/agents/existing_branch.rs"]),
    (
        "message sent while agent is working: queued or delivered during the running turn",
        "",
        &["src-tauri/src/agents/mod.rs#send", "src-tauri/src/agents/mod.rs#send_message", "src-tauri/src/engine/mod.rs#Waiting", "src-tauri/src/engine/mod.rs#until_interrupted"],
    ),
    ("before after screenshot comparison slider side by side changes outlined", "", &["ui/comparisons.ts"]),
    ("pull request state gh pr view head commit merge method", "", &["src-tauri/src/agents/pull_request.rs"]),
    ("redo task with another model, compare results of the same prompt", "", &["src-tauri/src/agents/redo.rs"]),
    ("open debug window menu item webview window", "", &["src-tauri/src/main.rs", "src-tauri/src/missing_page.rs"]),
    ("context window tokens used percent, summarize automatically compact when full", "", &["ui/agents-logic.ts"]),
    ("code map usage statistics recorded per agent lookup tool calls versus Read and Grep", "", &["src-tauri/src/agents/savings.rs"]),
    ("settings struct fields and settings page sections", "", &["src-tauri/src/config.rs", "ui/settings.ts"]),
    (
        "per project settings overrides setup script, default model, permission mode for a project",
        "",
        &["src-tauri/src/agents/project_defaults.rs", "ui/project-defaults-logic.ts"],
    ),
    ("dictation speech transcript inserted into the prompt composer", "", &["ui/dictation.ts", "ui/dictation-logic.ts", "src-tauri/src/dictation.rs"]),
    ("resize browser panel width drag handle splitter", "", &["ui/resize.ts", "ui/resize-logic.ts"]),
    ("settings code font input and select dropdown component", "", &["ui/settings.ts"]),
    ("dictation languages list options names locale supported", "", &["src-tauri/src/dictation/apple.rs"]),
    (
        "merge pull request branch into main, resolve conflicts, push to GitHub",
        "",
        &["src-tauri/src/agents/git.rs", "src-tauri/src/agents/finish.rs", "src-tauri/src/agents/sync.rs", "src-tauri/src/agents/pull_request_status.rs"],
    ),
    ("chat conversation scroll to bottom when opened", "", &["ui/agents.ts"]),
    (
        "where are agent chats and their tool calls stored on disk or database",
        "",
        &["src-tauri/src/agents/mod.rs#Saved", "src-tauri/src/agents/stream.rs#Transcript", "src-tauri/src/agents/mod.rs#write_saved"],
    ),
    ("code map tools code_search code_symbols answer for agent", "", &["src-tauri/src/hub/code.rs"]),
    (
        "run a Task subagent for Claude Code research with allowed tools and no session persistence",
        "",
        &["src-tauri/src/agents/mod.rs#research", "src-tauri/src/hub/worktree.rs#research"],
    ),
];

/// Questions nobody tuned `search` on: what helps `ASKED` has to help these too, or at least not
/// hurt them.
const CONTROL: &[(&str, &str, &[&str])] = &[
    ("stop an agent when its spending limit is reached", "", &["src-tauri/src/agents/total_limit.rs", "src-tauri/src/agents/spending.rs"]),
    ("how does the public tunnel for webhooks start and stop", "", &["src-tauri/src/webhooks/tunnel.rs", "src-tauri/src/webhooks/mod.rs"]),
    ("attachments and links of a caught email", "", &["src-tauri/src/mail.rs"]),
    ("work out which command runs the project's app for a preview", "", &["src-tauri/src/agents/dev_server.rs"]),
    ("mark a file in the diff as viewed", "", &["ui/viewed-logic.ts", "src-tauri/src/agents/diff.rs"]),
    ("download and install a new version of the app", "", &["src-tauri/src/updates.rs"]),
    ("keep the Mac from sleeping while agents work", "", &["src-tauri/src/agents/awake.rs"]),
    ("make a branch name from the task's prompt", "", &["src-tauri/src/agents/branches.rs"]),
    ("when does a scheduled task run next", "", &["src-tauri/src/schedules.rs", "ui/schedules-logic.ts"]),
    ("recall earlier messages with the arrow keys", "", &["ui/recall-logic.ts"]),
    ("sandbox that keeps a command's writes inside the worktree", "", &["src-tauri/src/engine/sandbox.rs"]),
    ("switch a task to another Claude account at the limit", "", &["src-tauri/src/agents/account_switch.rs", "src-tauri/src/agents/accounts.rs"]),
    ("where are API keys kept", "", &["src-tauri/src/secrets.rs"]),
    ("split a changed file into hunks and lines", "", &["ui/diff-logic.ts", "src-tauri/src/agents/diff.rs"]),
];

/// The place, from 1, of the first of `wanted` in an answer.
fn place(answer: &str, wanted: &[&str]) -> Option<usize> {
    let mut found = Vec::new();
    let mut lines = answer.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((path, rest)) = line.split_once(':').filter(|(path, rest)| path.contains('.') && !path.contains(' ') && rest.starts_with(|first: char| first.is_ascii_digit()))
        else {
            continue;
        };
        // A listed definition has its signature beside it; one shown as code has it below.
        let mut text = rest.to_string();
        while let Some(code) = lines.next_if(|line| line.starts_with(' ')) {
            text.push_str(code);
            text.push('\n');
        }
        found.push((path.to_string(), text));
    }
    let named = |text: &str, name: &str| {
        ["fn ", "struct ", "enum ", "const ", "function "]
            .iter()
            .any(|kind| text.match_indices(&format!("{kind}{name}")).any(|(at, whole)| !text[at + whole.len()..].starts_with(|next: char| next.is_alphanumeric() || next == '_')))
    };
    found.iter().position(|(path, text)| wanted.iter().any(|want| want.split_once('#').map_or(*want == path, |(file, name)| file == path && named(text, name)))).map(|at| at + 1)
}

#[tokio::test]
#[ignore = "measures code_search on Vixen's own code, which keeps changing"]
async fn search_quality() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let maps = tempfile_folder();
    let snapshot = CodeMaps::new(maps.clone()).snapshot("vixen", project).await.unwrap();
    for (set, questions) in [("asked", ASKED), ("control", CONTROL)] {
        let (mut first, mut shown, mut anywhere, mut reciprocal) = (0, 0, 0, 0.0);
        for (question, within, wanted) in questions {
            let place = place(&search(&snapshot, question, within).unwrap(), wanted);
            println!("{:>4}  {question}", place.map_or("-".into(), |place| place.to_string()));
            if let Some(place) = place {
                first += u32::from(place == 1);
                shown += u32::from(place <= 6);
                anywhere += 1;
                reciprocal += 1.0 / f64::from(u32::try_from(place).unwrap());
            }
        }
        let all = questions.len();
        println!("{set}: first {first}, in the first six {shown}, anywhere {anywhere} of {all}; mean reciprocal rank {:.3}", reciprocal / f64::from(u32::try_from(all).unwrap()));
    }
    let _ = std::fs::remove_dir_all(maps);
}

fn tempfile_folder() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("vixen-search-quality-{}", std::process::id()))
}

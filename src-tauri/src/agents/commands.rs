//! Commands typed in an agent's conversation, such as /compact or the name of a skill: which
//! ones there are, and what each runtime is told for one. Claude Code runs its own and says
//! which it has. In the other runtimes Vixen reads the skills and commands kept in the
//! project's and the user's folders, and gives the agent a skill's text when the user names it.
//!
//! What must always hold:
//! - The conversation shows what the user typed, never the text Vixen made of it.
//! - Vixen reads commands only in the user's own words, not in what a lead, a reviewer or a pull
//!   request tells an agent.
//! - A conversation is compacted between turns, one turn at a time.
//! - Asking Claude Code for its commands touches no conversation, and its process always ends.
//! - A note that waits for the agent is never lost to a command, nor keeps one from running.

use super::{AgentManager, ModelChoice, Role, Runtime, cli};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

/// Summarizes the conversation so far to make room in it.
pub(super) const COMPACT: &str = "compact";
/// What a user hears who compacts a conversation in the middle of a turn.
pub(super) const COMPACT_WHILE_BUSY: &str = "The agent is still working. Stop it, or wait for its turn to end, then compact the conversation.";
/// ... or in Gemini, which has no request for it.
const CANT_COMPACT: &str = "Gemini compacts its conversations itself when they grow long, so Vixen can't ask it to. Start a new task for a clean one.";
/// ... or with instructions in Codex, which takes none.
const NO_INSTRUCTIONS: &str = "Codex takes no instructions for compacting. Send /compact on its own.";

/// How long Claude Code may take to say which commands it has.
const ASK_TIMEOUT: Duration = Duration::from_secs(15);

/// Claude Code's commands about the conversation itself. A new task has none yet, and a note
/// for the agent would be lost in them.
const ABOUT_CONVERSATION: &[&str] = &[COMPACT, "clear", "reset", "new", "context", "usage", "cost", "stats", "recap", "rename", "name"];

/// Claude Code's commands Vixen leaves out: those for its own terminal screen, and those Vixen
/// has its own place for, such as the model menu.
const NOT_OFFERED: &[&str] = &[
    "agents",
    "auto-mode-setup",
    "autocompact",
    "color",
    "config",
    "effort",
    "fast",
    "focus",
    "heapdump",
    "import",
    "mcp",
    "model",
    "output-style",
    "rename",
    "workflow-launch-exec",
];

/// Whether a command comes with the runtime or is a skill of the user's or the project's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum CommandKind {
    Command,
    Skill,
}

/// A command the message box offers after a slash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ChatCommand {
    /// What is typed after the slash.
    pub name: String,
    pub description: String,
    /// What may follow the name, such as `[issue]`; empty when it doesn't say.
    pub argument_hint: String,
    pub kind: CommandKind,
}

/// A message that starts with a command: its name, and what follows it.
#[derive(Debug, PartialEq)]
pub(super) struct Typed<'a> {
    pub name: &'a str,
    pub arguments: &'a str,
}

/// Read the command a message starts with. None for any other message, also one that starts
/// with a path such as /Users/me.
pub(super) fn typed(text: &str) -> Option<Typed<'_>> {
    let rest = text.trim().strip_prefix('/')?;
    let (name, arguments) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let named = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'));
    named.then(|| Typed { name, arguments: arguments.trim() })
}

/// The instructions of a message that asks to compact the conversation, empty without any;
/// None for any other message.
pub(super) fn compact_instructions(text: &str) -> Option<&str> {
    typed(text).filter(|typed| typed.name == COMPACT).map(|typed| typed.arguments)
}

/// Why a conversation in `runtime` can't be compacted with these instructions, if it can't.
pub(super) fn compact_refusal(runtime: Runtime, instructions: &str) -> Option<&'static str> {
    match runtime {
        Runtime::Gemini => Some(CANT_COMPACT),
        Runtime::Codex if !instructions.is_empty() => Some(NO_INSTRUCTIONS),
        _ => None,
    }
}

/// A skill or a custom command kept as a file.
pub(super) struct Skill {
    pub file: PathBuf,
    /// The folder that is the skill's own; None for a custom command, a file among others.
    pub folder: Option<PathBuf>,
    text: String,
}

impl Skill {
    /// What the message box shows of it; None when it says it isn't for the user to run.
    fn offered(&self, name: &str) -> Option<ChatCommand> {
        let (head, body) = front_matter(&self.text);
        if head.get("user-invocable").is_some_and(|value| value == "false") {
            return None;
        }
        Some(ChatCommand {
            name: name.to_string(),
            description: description(&head, body),
            argument_hint: head.get("argument-hint").cloned().unwrap_or_default(),
            kind: CommandKind::Skill,
        })
    }

    /// What the agent is told when the user runs it. The user's own words come last, as in any
    /// message, so a fork still finds where the message is.
    fn told(&self, typed: &Typed, message: &str) -> String {
        let (_, body) = front_matter(&self.text);
        let body = body.replace("$ARGUMENTS", typed.arguments);
        let folder = self.file.parent().unwrap_or(&self.file).display();
        format!(
            "[Vixen] The user runs the skill “{}”, kept in {folder}. Follow its instructions:\n\n<skill>\n{}\n</skill>\n\nThe user's message:\n\n{}",
            typed.name,
            body.trim(),
            message.trim()
        )
    }
}

/// What a skill says it's for, or else its first line.
pub(super) fn description(head: &BTreeMap<String, String>, body: &str) -> String {
    let first_line = || body.lines().map(|line| line.trim_start_matches('#').trim()).find(|line| !line.is_empty()).unwrap_or_default().to_string();
    head.get("description").cloned().unwrap_or_else(first_line)
}

/// The settings at the top of a skill's file, between two lines of dashes, and the text after
/// them. Reads the plain `key: value` lines and the text blocks skills use, not all of YAML.
pub(super) fn front_matter(text: &str) -> (BTreeMap<String, String>, &str) {
    let text = text.trim_start_matches('\u{feff}');
    let parts = text.strip_prefix("---").and_then(|rest| rest.split_once('\n')).filter(|(dashes, _)| dashes.trim().is_empty());
    let Some((head, body)) = parts.and_then(|(_, rest)| rest.split_once("\n---")) else { return (BTreeMap::new(), text) };
    let body = body.split_once('\n').map_or("", |(_, body)| body);

    let mut settings = BTreeMap::new();
    let mut key: Option<String> = None;
    for line in head.lines() {
        if line.starts_with(char::is_whitespace) {
            // More of the value above, as in a block after `>` or `|`.
            if let Some(value) = key.as_ref().and_then(|key| settings.get_mut(key)) {
                let value: &mut String = value;
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(line.trim());
            }
            continue;
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        let value = if matches!(value, ">" | "|" | ">-" | "|-" | ">+" | "|+") { "" } else { value };
        let unquoted = ['"', '\''].iter().find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote)).unwrap_or(value);
        settings.insert(name.trim().to_string(), unquoted.to_string());
        key = Some(name.trim().to_string());
    }
    (settings, body)
}

/// The skills and custom commands in `folders`, by name. The first folder that has a name wins.
pub(super) fn skills_in(folders: &[PathBuf]) -> BTreeMap<String, Skill> {
    let mut found = BTreeMap::new();
    for folder in folders {
        let entries = |kind: &str| std::fs::read_dir(folder.join(kind)).into_iter().flatten().flatten().map(|entry| entry.path());
        let skills = entries("skills").map(|path| (path.file_name().map(std::ffi::OsStr::to_os_string), path.join("SKILL.md"), Some(path)));
        let commands = entries("commands")
            .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
            .map(|path| (path.file_stem().map(std::ffi::OsStr::to_os_string), path, None));
        for (name, file, folder) in skills.chain(commands) {
            let Some(name) = name.and_then(|name| name.into_string().ok()) else { continue };
            // A name that can't be typed as a command isn't offered as one.
            let slashed = format!("/{name}");
            if found.contains_key(&name) || typed(&slashed).is_none_or(|typed| typed.name != name) {
                continue;
            }
            // Reading a pipe would wait forever for someone to write to it.
            if file.is_file()
                && let Ok(text) = std::fs::read_to_string(&file)
            {
                found.insert(name, Skill { file, folder, text });
            }
        }
    }
    found
}

/// Where a project keeps its skills.
pub(super) fn project_folders(project: &Path) -> Vec<PathBuf> {
    [".claude", ".agents"].map(|folder| project.join(folder)).to_vec()
}

/// Where the user keeps the skills for all their projects.
pub(super) fn user_folders(env: &[(String, String)]) -> Vec<PathBuf> {
    let get = |key: &str| env.iter().find(|(name, _)| name == key).map(|(_, value)| PathBuf::from(value)).filter(|path| path.is_absolute());
    let home = get("HOME");
    let claude = get("CLAUDE_CONFIG_DIR").or_else(|| home.as_ref().map(|home| home.join(".claude")));
    claude.into_iter().chain(home.map(|home| home.join(".agents"))).collect()
}

/// The commands in Claude Code's answer to `initialize`; None when it's something else it said.
fn claude_commands(line: &str) -> Option<Vec<ChatCommand>> {
    let answer: Value = serde_json::from_str(line).ok()?;
    let listed = answer["response"]["response"]["commands"].as_array()?;
    let text = |command: &Value, key: &str| command[key].as_str().unwrap_or_default().trim().to_string();
    let commands = listed.iter().filter_map(|command| {
        let name = text(command, "name");
        if name.is_empty() || name.starts_with("__") || NOT_OFFERED.contains(&name.as_str()) {
            return None;
        }
        let description = text(command, "description");
        let ending = text(command, "descriptionEnding");
        let short = Some(text(command, "menuDescription")).filter(|short| !short.is_empty());
        let description = short.unwrap_or_else(|| description.strip_suffix(ending.as_str()).unwrap_or(&description).trim().to_string());
        let kind = if command["builtin"] == true { CommandKind::Command } else { CommandKind::Skill };
        Some(ChatCommand { name, description, argument_hint: text(command, "argumentHint"), kind })
    });
    Some(commands.collect())
}

impl AgentManager {
    /// The commands agent `id` takes; without one, those a new task in the project takes on
    /// the model picked for it.
    pub async fn chat_commands(&self, id: Option<&str>, project_id: &str, choice: Option<&ModelChoice>) -> Result<Vec<ChatCommand>, String> {
        let (folder, runtime) = match id {
            Some(id) => (self.workplace(id)?, self.runs_in(id)?),
            None => (self.project(project_id)?.path, self.options_for(project_id).runtime(choice)),
        };
        let from_claude = if runtime == Runtime::ClaudeCode { self.ask_claude_for_commands(&folder).await } else { None };
        let mut commands = match from_claude {
            Some(commands) => commands,
            None => self.own_commands(&folder, runtime).await?,
        };
        if id.is_none() {
            commands.retain(|command| command.kind == CommandKind::Skill || !ABOUT_CONVERSATION.contains(&command.name.as_str()));
        }
        Ok(commands)
    }

    /// The runtime agent `id` runs in from its next message.
    pub(super) fn runs_in(&self, id: &str) -> Result<Runtime, String> {
        let choice = self.with_agent(id, |saved| saved.agent.choice.clone())?;
        Ok(self.options_of(id).runtime(choice.as_ref()))
    }

    /// The commands Vixen knows without asking: compacting, and the skills in the folders.
    async fn own_commands(&self, folder: &Path, runtime: Runtime) -> Result<Vec<ChatCommand>, String> {
        let mut folders = project_folders(folder);
        folders.extend(self.launch.get().map(|launch| user_folders(&launch.env)).unwrap_or_default());
        let skills = tokio::task::spawn_blocking(move || skills_in(&folders).iter().filter_map(|(name, skill)| skill.offered(name)).collect::<Vec<_>>())
            .await
            .map_err(|e| format!("Couldn't read the skills: {e}"))?;
        let compact = ChatCommand { name: COMPACT.into(), description: "Summarize the conversation to make room".into(), argument_hint: String::new(), kind: CommandKind::Command };
        Ok((runtime != Runtime::Gemini).then_some(compact).into_iter().chain(skills).collect())
    }

    /// Ask Claude Code which commands it has in `folder`. It answers before any conversation
    /// starts, without asking a model. None when it can't say now, as while it updates.
    async fn ask_claude_for_commands(&self, folder: &Path) -> Option<Vec<ChatCommand>> {
        let launch = self.launch.get()?.clone();
        let _lease = self.coding_tools.try_use(cli::CLAUDE.program)?;
        // The folder for chats without a project is only made with the first of them.
        let folder = if folder.is_dir() { folder } else { &self.data_dir };
        let mut child = Command::new(&launch.claude)
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--no-session-persistence"])
            // The user's MCP servers would only slow it down.
            .args(["--strict-mcp-config", "--mcp-config", r#"{"mcpServers":{}}"#])
            .current_dir(folder)
            .env_clear()
            .envs(launch.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let pid = child.id();
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let answer = tokio::time::timeout(ASK_TIMEOUT, async move {
            // Kept open until it answered: it stops when its input ends.
            let mut stdin = stdin?;
            let request = json!({ "type": "control_request", "request_id": "commands", "request": { "subtype": "initialize" } });
            stdin.write_all(format!("{request}\n").as_bytes()).await.ok()?;
            stdin.flush().await.ok()?;
            let mut lines = BufReader::new(stdout?).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(commands) = claude_commands(&line) {
                    return Some(commands);
                }
            }
            None
        })
        .await
        .ok()
        .flatten();
        // Before it's waited for, while its process group is certainly still its own.
        if let Some(pid) = pid {
            crate::process::signal_group(pid, libc::SIGKILL);
        }
        let _ = child.wait().await;
        answer
    }

    /// What agent `id` is told for a message the user wrote: a skill's text when it names one
    /// the agent's runtime wouldn't find itself, else the message as it is.
    pub(super) fn told_for(&self, id: &str, message: &str) -> String {
        let Some(typed) = typed(message) else { return message.to_string() };
        let Ok((role, looking)) = self.with_agent(id, |saved| (saved.agent.role, saved.agent.looking)) else { return message.to_string() };
        let (Ok(folder), Ok(runtime)) = (self.workplace(id), self.runs_in(id)) else { return message.to_string() };
        // A worker's or reviewer's first message comes from an agent, not from the user.
        let from_agent = matches!(role, Role::Worker | Role::Reviewer) && self.is_first_message(id);
        // Claude Code finds skills itself, but for the project's while it only looks: then it
        // runs in the empty folder its worktree will be in.
        if from_agent || (runtime == Runtime::ClaudeCode && !looking) {
            return message.to_string();
        }
        let mut folders = project_folders(&folder);
        if runtime != Runtime::ClaudeCode {
            folders.extend(self.launch.get().map(|launch| user_folders(&launch.env)).unwrap_or_default());
        }
        skills_in(&folders).get(typed.name).map_or_else(|| message.to_string(), |skill| skill.told(&typed, message))
    }

    /// Whether the agent has had no message but the one it starts with.
    fn is_first_message(&self, id: &str) -> bool {
        self.with_agent(id, |saved| saved.transcript.entries.iter().filter(|entry| matches!(entry, super::Entry::User { .. })).count() <= 1).unwrap_or(false)
    }

    /// `text` with the note that waits for agent `id`, if any, and conflicts it hasn't heard of.
    /// Claude Code only runs a command a message starts with, so the note follows it there; one
    /// about the conversation itself leaves the note for the next message.
    pub(super) fn with_note_beside(&self, id: &str, text: String) -> String {
        let command = typed(&text).filter(|_| self.runs_in(id) == Ok(Runtime::ClaudeCode)).map(|typed| typed.name.to_string());
        match command {
            // Conflicts go with plain messages only: a command would take them for its arguments.
            None => {
                let text = self.with_note(id, text);
                self.conflict_note(id).map_or(text.clone(), |conflicts| format!("{conflicts}\n\n{text}"))
            }
            Some(name) if ABOUT_CONVERSATION.contains(&name.as_str()) => text,
            Some(_) => match self.update(id, |saved| saved.agent.note.take()) {
                Ok(Some(note)) => format!("{text}\n\n{note}"),
                _ => text,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_a_command_only_when_a_name_follows_the_slash() {
        assert_eq!(typed("/compact"), Some(Typed { name: "compact", arguments: "" }));
        assert_eq!(typed("  /plugin:fix-issue 12 now\nplease "), Some(Typed { name: "plugin:fix-issue", arguments: "12 now\nplease" }));
        for text in ["/Users/me/app is broken", "/", "/ compact", "Run /compact", "// a comment", "/*"] {
            assert_eq!(typed(text), None, "{text}");
        }
        assert_eq!(compact_instructions("/compact keep the API design"), Some("keep the API design"));
        assert_eq!(compact_instructions("/compactor"), None);
        assert!(compact_refusal(Runtime::Codex, "").is_none() && compact_refusal(Runtime::Codex, "keep it").is_some());
    }

    #[test]
    fn reads_a_skills_settings_on_one_line_quoted_or_in_a_block() {
        let (head, body) = front_matter("---\nname: fix\ndescription: >-\n  Fix an issue:\n  quickly\nargument-hint: \"[issue]\"\nmetadata:\n  type: x\n---\n\n# Fix\nDo it.\n");
        assert_eq!(head["description"], "Fix an issue: quickly");
        assert_eq!(head["argument-hint"], "[issue]");
        assert_eq!(body.trim(), "# Fix\nDo it.");

        let (head, body) = front_matter("# Only text\n---\nmore");
        assert!(head.is_empty());
        assert_eq!(body, "# Only text\n---\nmore");
    }

    #[test]
    fn finds_skills_and_commands_and_the_projects_own_win() {
        let root = std::env::temp_dir().join(format!("vixen-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("project/.claude/skills/fix/SKILL.md", "---\ndescription: The project's\n---\nFix $ARGUMENTS.");
        write("project/.claude/commands/ship.md", "# Ship it\nPush.");
        write("project/.claude/skills/hidden/SKILL.md", "---\nuser-invocable: false\n---\nx");
        write("project/.claude/skills/not a name/SKILL.md", "x");
        write("home/.claude/skills/fix/SKILL.md", "---\ndescription: The user's\n---\nx");
        write("home/.agents/skills/tidy/SKILL.md", "---\ndescription: Tidy\n---\nx");

        let mut folders = project_folders(&root.join("project"));
        folders.extend(user_folders(&[("HOME".into(), root.join("home").display().to_string())]));
        let skills = skills_in(&folders);
        let offered: Vec<_> = skills.iter().filter_map(|(name, skill)| skill.offered(name)).map(|command| (command.name, command.description)).collect();
        let expected = [("fix", "The project's"), ("ship", "Ship it"), ("tidy", "Tidy")].map(|(name, description)| (name.to_string(), description.to_string()));
        assert_eq!(offered, expected);

        let message = "/fix issue 12";
        let told = skills["fix"].told(&typed(message).unwrap(), message);
        assert!(told.contains("Fix issue 12.") && !told.contains("description:"), "{told}");
        assert!(told.ends_with(message), "a fork finds the message by its end: {told}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn takes_claude_codes_commands_without_those_for_its_own_screen() {
        // Recorded from Claude Code 2.1.357.
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"commands","response":{"commands":[
            {"name":"tidy","description":"Tidy up. (user)","argumentHint":"","source":"user","descriptionEnding":" (user)"},
            {"name":"compact","description":"Free up context","argumentHint":"<instructions>","builtin":true},
            {"name":"verify","description":"A long text","argumentHint":"","builtin":true,"menuDescription":"Try your change"},
            {"name":"color","description":"Set the color","argumentHint":"","builtin":true},
            {"name":"__remote-workflow","description":"x","argumentHint":"","builtin":true}]}}}"#;
        let commands = claude_commands(line).unwrap();
        let seen: Vec<_> = commands.iter().map(|command| (command.name.as_str(), command.description.as_str(), command.kind)).collect();
        assert_eq!(seen, [("tidy", "Tidy up.", CommandKind::Skill), ("compact", "Free up context", CommandKind::Command), ("verify", "Try your change", CommandKind::Command)]);
        assert_eq!(claude_commands(r#"{"type":"system","subtype":"init"}"#), None);
    }
}

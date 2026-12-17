//! Turns Claude Code's `--output-format stream-json` lines into a readable
//! transcript: user messages, assistant text, tool calls with their results,
//! permission requests and the end-of-turn summary.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_OUTPUT_CHARS: usize = 20_000;
/// How `browser_screenshot`'s answer starts: the saved picture's path follows, which the
/// conversation shows.
pub const SCREENSHOT_SAVED: &str = "Screenshot saved as ";
/// How the answer to an agent's first change begins: Vixen set up its worktree and nothing
/// ran. The call is to be made again, not counted as failed.
pub const SET_UP_NOTE: &str = "Vixen has now set up this task's own git worktree";

/// One thing Claude Code reported, reduced to what Vixen shows or acts on.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Init {
        session_id: String,
        /// The model Claude Code runs on, such as claude-opus-5-5, whatever alias it was given.
        model: Option<String>,
    },
    Text(String),
    /// A piece of text still being written; the whole text follows as `Text`.
    TextDelta(String),
    /// Drop the text being written: the request is being made again.
    TextRestart,
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        output: String,
        is_error: bool,
    },
    PermissionRequest {
        request_id: String,
        tool_name: String,
        input: Value,
    },
    TurnEnded {
        is_error: bool,
        cost_usd: f64,
        tokens: Tokens,
        duration_ms: u64,
        summary: String,
    },
    /// How much of the Claude plan's session and weekly limits is used.
    Usage(Usage),
    /// A line for the user from Vixen's engine, such as a provider's error.
    Notice {
        text: String,
        is_error: bool,
    },
    /// Claude Code's id for a message it added to the conversation: a fork can cut the
    /// conversation after it.
    Message {
        id: String,
    },
}

/// The tokens a turn used, as the provider counted them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct Tokens {
    /// Input read fresh.
    pub input: u64,
    /// Input read back from the provider's cache, which costs much less.
    pub cache_read: u64,
    /// Input written to the provider's cache.
    pub cache_write: u64,
    pub output: u64,
}

impl Tokens {
    /// How big the request was.
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }

    /// The counts in an Anthropic-style `usage` object, which Claude Code reports too.
    pub fn from_anthropic(usage: &Value) -> Self {
        let count = |key: &str| usage[key].as_u64().unwrap_or(0);
        Self { input: count("input_tokens"), cache_read: count("cache_read_input_tokens"), cache_write: count("cache_creation_input_tokens"), output: count("output_tokens") }
    }
}

impl std::ops::AddAssign for Tokens {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.output += other.output;
    }
}

/// One limit window of the Claude plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
pub struct Window {
    /// 0.0 to 1.0.
    pub utilization: f64,
    /// Unix seconds.
    pub resets_at: i64,
    /// "allowed", "`allowed_warning`" or "rejected".
    pub status: String,
}

/// The plan usage Claude Code reports with every turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct Usage {
    /// The five-hour session window.
    pub session: Option<Window>,
    /// The seven-day window.
    pub weekly: Option<Window>,
}

fn window(value: &Value) -> Option<Window> {
    Some(Window {
        utilization: value["utilization"].as_f64()?.clamp(0.0, 1.0),
        resets_at: value["resetsAt"].as_i64().or_else(|| value["resets_at"].as_i64())?,
        status: value["status"].as_str().unwrap_or("allowed").to_string(),
    })
}

/// Parse one stdout line. Lines Vixen doesn't show (thinking, rate limits,
/// sub-agent chatter, partial chunks) give no events.
pub fn parse_line(line: &str) -> Vec<Event> {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    // Sub-agents report through their parent's tool call; keep the chat to the main agent.
    if !value["parent_tool_use_id"].is_null() {
        return Vec::new();
    }

    match value["type"].as_str() {
        Some("system") if value["subtype"] == "init" => value["session_id"]
            .as_str()
            .map(|id| vec![Event::Init { session_id: id.to_string(), model: value["model"].as_str().filter(|model| !model.is_empty()).map(str::to_string) }])
            .unwrap_or_default(),
        Some("assistant") => message_id(&value)
            .into_iter()
            .chain(content_blocks(&value).filter_map(|block| match block["type"].as_str() {
                Some("text") => block["text"].as_str().filter(|text| !text.trim().is_empty()).map(|text| Event::Text(text.to_string())),
                Some("tool_use") => Some(Event::ToolUse {
                    id: block["id"].as_str().unwrap_or_default().to_string(),
                    name: tool_name(block["name"].as_str().unwrap_or_default()),
                    input: block["input"].clone(),
                }),
                _ => None,
            }))
            .collect(),
        Some("user") => message_id(&value)
            .into_iter()
            .chain(content_blocks(&value).filter(|block| block["type"] == "tool_result").map(|block| Event::ToolResult {
                tool_use_id: block["tool_use_id"].as_str().unwrap_or_default().to_string(),
                output: truncate(&tool_result_text(&block["content"])),
                is_error: block["is_error"].as_bool().unwrap_or(false),
            }))
            .collect(),
        Some("rate_limit_event") => {
            let windows = &value["rate_limit_info"]["unifiedWindows"];
            let usage = Usage { session: window(&windows["five_hour"]), weekly: window(&windows["seven_day"]) };
            if usage.session.is_some() || usage.weekly.is_some() { vec![Event::Usage(usage)] } else { Vec::new() }
        }
        Some("control_request") if value["request"]["subtype"] == "can_use_tool" => vec![Event::PermissionRequest {
            request_id: value["request_id"].as_str().unwrap_or_default().to_string(),
            tool_name: tool_name(value["request"]["tool_name"].as_str().unwrap_or_default()),
            input: value["request"]["input"].clone(),
        }],
        Some("result") => vec![Event::TurnEnded {
            is_error: value["is_error"].as_bool().unwrap_or(false),
            cost_usd: value["total_cost_usd"].as_f64().unwrap_or(0.0),
            tokens: Tokens::from_anthropic(&value["usage"]),
            duration_ms: value["duration_ms"].as_u64().unwrap_or(0),
            summary: value["result"].as_str().unwrap_or_default().to_string(),
        }],
        _ => Vec::new(),
    }
}

/// The id Claude Code gave a message of the conversation, first, so the events after it save it.
fn message_id(value: &Value) -> Option<Event> {
    value["uuid"].as_str().filter(|id| !id.is_empty()).map(|id| Event::Message { id: id.to_string() })
}

/// Vixen's own tools reach Claude Code as the MCP server `vixen`; they're shown by their own
/// names, as the engine's are.
fn tool_name(name: &str) -> String {
    name.strip_prefix("mcp__vixen__").unwrap_or(name).to_string()
}

fn content_blocks(value: &Value) -> impl Iterator<Item = &Value> {
    value["message"]["content"].as_array().into_iter().flatten()
}

fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks.iter().filter_map(|block| block["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

fn truncate(text: &str) -> String {
    if text.chars().count() <= MAX_OUTPUT_CHARS {
        return text.to_string();
    }
    let kept: String = text.chars().take(MAX_OUTPUT_CHARS).collect();
    format!("{kept}\n… (output cut off)")
}

// ---- Messages Vixen writes to Claude Code's stdin ----------------------------

pub fn user_message(message: &crate::engine::Message) -> String {
    if message.images.is_empty() {
        return json!({ "type": "user", "message": { "role": "user", "content": message.text } }).to_string();
    }
    let mut content: Vec<Value> = message
        .images
        .iter()
        .filter_map(|image| image.base64().map(|data| json!({ "type": "image", "source": { "type": "base64", "media_type": image.media_type, "data": data } })))
        .collect();
    content.push(json!({ "type": "text", "text": message.text }));
    json!({ "type": "user", "message": { "role": "user", "content": content } }).to_string()
}

pub fn permission_response(request_id: &str, allow: bool, input: &Value) -> String {
    if !allow {
        return refusal_response(request_id, "The user denied this in Vixen.");
    }
    control_response(request_id, &json!({ "behavior": "allow", "updatedInput": input }))
}

/// Deny a permission request, telling Claude why.
pub fn refusal_response(request_id: &str, message: &str) -> String {
    control_response(request_id, &json!({ "behavior": "deny", "message": message }))
}

fn control_response(request_id: &str, decision: &Value) -> String {
    json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": decision }
    })
    .to_string()
}

pub fn interrupt_request(request_id: &str) -> String {
    json!({ "type": "control_request", "request_id": request_id, "request": { "subtype": "interrupt" } }).to_string()
}

// ---- Transcript ---------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Entry {
    User {
        text: String,
        /// Images attached to it, saved in Vixen's data folder.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<std::path::PathBuf>,
    },
    Assistant {
        text: String,
        /// Still being written. Not saved: after a restart the text is final.
        #[serde(skip)]
        live: bool,
    },
    Tool {
        id: String,
        name: String,
        summary: String,
        input: Value,
        output: Option<String>,
        is_error: bool,
        /// A screenshot the tool took, saved in Vixen's data folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        image: Option<std::path::PathBuf>,
    },
    Permission {
        request_id: String,
        tool_name: String,
        summary: String,
        input: Value,
        decision: Option<bool>,
    },
    TurnEnded {
        is_error: bool,
        cost_usd: f64,
        #[serde(default)]
        tokens: Tokens,
        duration_ms: u64,
    },
    Notice {
        text: String,
        is_error: bool,
    },
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Transcript {
    pub entries: Vec<Entry>,
}

impl Transcript {
    pub fn push(&mut self, entry: Entry) -> usize {
        self.entries.push(entry);
        self.entries.len() - 1
    }

    /// Fold an event into the transcript, returning the index of the entry it
    /// added or changed. Tool results land on the tool call they belong to.
    pub fn apply(&mut self, event: &Event, worktree: &str) -> Option<usize> {
        match event {
            Event::Init { .. } | Event::Usage(_) | Event::Message { .. } => None,
            Event::Text(text) => match self.live_text() {
                Some(index) => {
                    self.entries[index] = Entry::Assistant { text: text.clone(), live: false };
                    Some(index)
                }
                None => Some(self.push(Entry::Assistant { text: text.clone(), live: false })),
            },
            Event::TextDelta(piece) => match self.live_text() {
                Some(index) => {
                    if let Entry::Assistant { text, .. } = &mut self.entries[index] {
                        text.push_str(piece);
                    }
                    Some(index)
                }
                None => Some(self.push(Entry::Assistant { text: piece.clone(), live: true })),
            },
            Event::TextRestart => {
                let index = self.live_text()?;
                if let Entry::Assistant { text, .. } = &mut self.entries[index] {
                    text.clear();
                }
                Some(index)
            }
            Event::ToolUse { id, name, input } => Some(self.push(Entry::Tool {
                id: id.clone(),
                name: name.clone(),
                summary: tool_summary(name, input, worktree),
                input: input.clone(),
                output: None,
                is_error: false,
                image: None,
            })),
            Event::ToolResult { tool_use_id, output, is_error } => {
                let index = self.entries.iter().rposition(|entry| matches!(entry, Entry::Tool { id, .. } if id == tool_use_id))?;
                if let Entry::Tool { name, output: slot, is_error: error_slot, image, .. } = &mut self.entries[index] {
                    *slot = Some(output.clone());
                    *error_slot = *is_error && !output.starts_with(SET_UP_NOTE);
                    if name == "browser_screenshot" && !*is_error {
                        *image = output.lines().next().and_then(|line| line.strip_prefix(SCREENSHOT_SAVED)).map(std::path::PathBuf::from);
                    }
                }
                Some(index)
            }
            Event::PermissionRequest { request_id, tool_name, input } => Some(self.push(Entry::Permission {
                request_id: request_id.clone(),
                tool_name: tool_name.clone(),
                summary: tool_summary(tool_name, input, worktree),
                input: input.clone(),
                decision: None,
            })),
            Event::Notice { text, is_error } => Some(self.push(Entry::Notice { text: text.clone(), is_error: *is_error })),
            Event::TurnEnded { is_error, cost_usd, tokens, duration_ms, .. } => {
                Some(self.push(Entry::TurnEnded { is_error: *is_error, cost_usd: *cost_usd, tokens: *tokens, duration_ms: *duration_ms }))
            }
        }
    }

    /// The text being written, if the last entry is one.
    fn live_text(&self) -> Option<usize> {
        match self.entries.last() {
            Some(Entry::Assistant { live: true, .. }) => Some(self.entries.len() - 1),
            _ => None,
        }
    }

    /// Record the user's answer on a permission card; returns its index and the tool input.
    pub fn decide(&mut self, request_id: &str, allow: bool) -> Option<(usize, Value)> {
        self.entries.iter_mut().enumerate().find_map(|(index, entry)| match entry {
            Entry::Permission { request_id: id, decision, input, .. } if id == request_id && decision.is_none() => {
                *decision = Some(allow);
                Some((index, input.clone()))
            }
            _ => None,
        })
    }

    pub fn pending_permissions(&self) -> usize {
        self.entries.iter().filter(|entry| matches!(entry, Entry::Permission { decision: None, .. })).count()
    }

    /// Permission cards can't be answered once the process that asked is gone.
    pub fn expire_permissions(&mut self) {
        for entry in &mut self.entries {
            if let Entry::Permission { decision, .. } = entry
                && decision.is_none()
            {
                *decision = Some(false);
            }
        }
    }
}

/// A one-line description of a tool call: the command, the file, the pattern.
pub fn tool_summary(name: &str, input: &Value, worktree: &str) -> String {
    let field = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let path = |key: &str| relative_path(&field(key), worktree);

    // Transcripts saved before tool names were shortened still have the MCP server's prefix.
    let name = name.strip_prefix("mcp__vixen__").unwrap_or(name);
    let summary = match name {
        "Bash" => field("command"),
        "Setup" => field("name"),
        "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => path("file_path"),
        "Grep" => {
            let pattern = field("pattern");
            match input["path"].as_str() {
                Some(dir) => format!("{pattern} in {}", relative_path(dir, worktree)),
                None => pattern,
            }
        }
        "Glob" => field("pattern"),
        "WebFetch" | "browser_open" => field("url"),
        "WebSearch" => field("query"),
        "Task" | "Agent" => field("description"),
        "TodoWrite" => "Updated the task list".to_string(),
        "browser_click" => element(input),
        "browser_type" => {
            let typed = if field("text").is_empty() { format!("Cleared {}", element(input)) } else { format!("“{}” into {}", field("text"), element(input)) };
            if input["submit"].as_bool().unwrap_or(false) { format!("{typed}, then Enter") } else { typed }
        }
        "browser_select" => format!("{} in {}", field("option"), element(input)),
        "browser_press" => field("key"),
        "browser_screenshot" if input["full_page"].as_bool().unwrap_or(false) => "Whole page".to_string(),
        _ => ["title", "prompt", "service", "id", "to", "subject", "action", "name"].iter().map(|key| field(key)).find(|value| !value.is_empty()).unwrap_or_default(),
    };

    let summary = summary.lines().next().unwrap_or_default().trim().to_string();
    if summary.is_empty() { name.to_string() } else { summary }
}

/// What a browser action acted on: the agent's description of it, or its ref.
fn element(input: &Value) -> String {
    let described = input["element"].as_str().map(str::trim).filter(|element| !element.is_empty());
    described.or_else(|| input["ref"].as_str()).unwrap_or_default().to_string()
}

fn relative_path(path: &str, worktree: &str) -> String {
    let prefix = format!("{}/", worktree.trim_end_matches('/'));
    path.strip_prefix(&prefix).unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INIT: &str = r#"{"type":"system","subtype":"init","cwd":"/w","session_id":"f04eb1eb-fbf2","tools":["Bash"],"model":"claude-haiku-5-5"}"#;
    const TOOL_USE: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"git status --short","description":"Show status"}}]},"parent_tool_use_id":null}"#;
    const PERMISSION: &str = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Bash","display_name":"Bash","input":{"command":"printf 'hello\\n' > b.txt"},"tool_use_id":"toolu_1"}}"#;
    const TOOL_RESULT: &str =
        r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_1","type":"tool_result","content":"?? b.txt","is_error":false}]},"parent_tool_use_id":null}"#;
    const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":2529,"total_cost_usd":0.0053,"usage":{"input_tokens":3,"cache_read_input_tokens":12000,"cache_creation_input_tokens":800,"output_tokens":95},"result":"Created b.txt","session_id":"f04eb1eb-fbf2"}"#;

    #[test]
    fn parses_plan_usage_from_rate_limit_events() {
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797339600,"rateLimitType":"five_hour",
            "unifiedWindows":{"five_hour":{"utilization":0.27,"resetsAt":1797339600,"status":"allowed"},
                              "seven_day":{"utilization":0.15,"resetsAt":1797814800,"status":"allowed_warning"}}},"session_id":"s"}"#;
        assert_eq!(
            parse_line(line),
            vec![Event::Usage(Usage {
                session: Some(Window { utilization: 0.27, resets_at: 1_797_339_600, status: "allowed".into() }),
                weekly: Some(Window { utilization: 0.15, resets_at: 1_797_814_800, status: "allowed_warning".into() }),
            })]
        );
        // Older Claude Code versions without the windows give nothing.
        assert!(parse_line(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}"#).is_empty());
    }

    #[test]
    fn vixens_tools_are_named_as_the_engine_names_them() {
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__vixen__Edit","input":{"file_path":"a.rs"}}]},"parent_tool_use_id":null}"#;
        assert!(matches!(&parse_line(call)[0], Event::ToolUse { name, .. } if name == "Edit"));
        let asked = r#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"mcp__vixen__Bash","input":{"command":"ls"}}}"#;
        assert!(matches!(&parse_line(asked)[0], Event::PermissionRequest { tool_name, .. } if tool_name == "Bash"));
        let other = r#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"mcp__github__merge","input":{}}}"#;
        assert!(matches!(&parse_line(other)[0], Event::PermissionRequest { tool_name, .. } if tool_name == "mcp__github__merge"), "other servers keep their names");
    }

    #[test]
    fn parses_the_session_id_from_init() {
        assert_eq!(parse_line(INIT), vec![Event::Init { session_id: "f04eb1eb-fbf2".into(), model: Some("claude-haiku-5-5".into()) }]);
    }

    #[test]
    fn parses_assistant_text_and_tool_calls_but_skips_thinking() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"On it."},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/w/a.php"}}]},"parent_tool_use_id":null}"#;
        let events = parse_line(line);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], Event::Text("On it.".into()));
        assert!(matches!(&events[1], Event::ToolUse { name, .. } if name == "Read"));
    }

    #[test]
    fn notes_the_id_of_each_message_claude_code_adds_to_the_conversation() {
        let reply = r#"{"type":"assistant","uuid":"m-1","message":{"content":[{"type":"text","text":"On it."}]},"parent_tool_use_id":null}"#;
        assert_eq!(parse_line(reply), vec![Event::Message { id: "m-1".into() }, Event::Text("On it.".into())]);
        let result = r#"{"type":"user","uuid":"m-2","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]},"parent_tool_use_id":null}"#;
        assert!(matches!(&parse_line(result)[..], [Event::Message { id }, Event::ToolResult { .. }] if id == "m-2"));
        let sub_agent = r#"{"type":"assistant","uuid":"m-3","message":{"content":[]},"parent_tool_use_id":"t9"}"#;
        assert!(parse_line(sub_agent).is_empty(), "a sub-agent's messages aren't the conversation's");
    }

    #[test]
    fn parses_permission_requests() {
        let events = parse_line(PERMISSION);
        assert!(matches!(&events[0], Event::PermissionRequest { request_id, tool_name, .. } if request_id == "req-1" && tool_name == "Bash"));
    }

    #[test]
    fn parses_tool_results_given_as_text_blocks() {
        let line = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"line one"},{"type":"text","text":"line two"}],"is_error":true}]},"parent_tool_use_id":null}"#;
        assert_eq!(parse_line(line), vec![Event::ToolResult { tool_use_id: "t1".into(), output: "line one\nline two".into(), is_error: true }]);
    }

    #[test]
    fn parses_the_end_of_a_turn() {
        assert_eq!(
            parse_line(RESULT),
            vec![Event::TurnEnded {
                is_error: false,
                cost_usd: 0.0053,
                tokens: Tokens { input: 3, cache_read: 12000, cache_write: 800, output: 95 },
                duration_ms: 2529,
                summary: "Created b.txt".into()
            }]
        );
    }

    #[test]
    fn ignores_sub_agent_messages_noise_and_garbage() {
        let sub_agent = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"inside"}]},"parent_tool_use_id":"toolu_9"}"#;
        assert!(parse_line(sub_agent).is_empty());
        assert!(parse_line(r#"{"type":"rate_limit_event"}"#).is_empty());
        assert!(parse_line(r#"{"type":"system","subtype":"thinking_tokens"}"#).is_empty());
        assert!(parse_line("not json").is_empty());
    }

    #[test]
    fn cuts_off_huge_tool_output() {
        let long = "x".repeat(MAX_OUTPUT_CHARS + 10);
        let line = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":long}]},"parent_tool_use_id":null}).to_string();
        let Event::ToolResult { output, .. } = &parse_line(&line)[0] else { panic!() };
        assert!(output.ends_with("(output cut off)"));
    }

    #[test]
    fn builds_a_transcript_with_results_attached_to_their_tool_call() {
        let mut transcript = Transcript::default();
        for line in [INIT, TOOL_USE, PERMISSION, TOOL_RESULT, RESULT] {
            for event in parse_line(line) {
                transcript.apply(&event, "/w");
            }
        }

        assert_eq!(transcript.entries.len(), 3);
        let Entry::Tool { summary, output, .. } = &transcript.entries[0] else { panic!() };
        assert_eq!(summary, "git status --short");
        assert_eq!(output.as_deref(), Some("?? b.txt"));
        assert!(matches!(transcript.entries[1], Entry::Permission { decision: None, .. }));
        assert!(matches!(transcript.entries[2], Entry::TurnEnded { is_error: false, .. }));
    }

    #[test]
    fn a_call_held_back_while_vixen_sets_up_the_worktree_does_not_count_as_failed() {
        let mut transcript = Transcript::default();
        transcript.apply(&Event::ToolUse { id: "t1".into(), name: "Bash".into(), input: json!({ "command": "make" }) }, "/w");
        transcript.apply(&Event::ToolResult { tool_use_id: "t1".into(), output: format!("{SET_UP_NOTE} at /w. Nothing ran yet: do it again there."), is_error: true }, "/w");
        transcript.apply(&Event::ToolUse { id: "t2".into(), name: "Bash".into(), input: json!({ "command": "make" }) }, "/w");
        transcript.apply(&Event::ToolResult { tool_use_id: "t2".into(), output: "make: *** No targets.".into(), is_error: true }, "/w");
        let errors: Vec<bool> = transcript.entries.iter().filter_map(|entry| if let Entry::Tool { is_error, .. } = entry { Some(*is_error) } else { None }).collect();
        assert_eq!(errors, [false, true]);
    }

    #[test]
    fn a_screenshot_shows_in_the_conversation_and_older_transcripts_still_load() {
        let mut transcript = Transcript::default();
        let path = "/data/attachments/a1/screenshot-1.jpg";
        transcript.apply(&Event::ToolUse { id: "t1".into(), name: "browser_screenshot".into(), input: json!({}) }, "/w");
        transcript.apply(&Event::ToolResult { tool_use_id: "t1".into(), output: format!("{SCREENSHOT_SAVED}{path}\nThe picture follows."), is_error: false }, "/w");
        let Entry::Tool { image, .. } = &transcript.entries[0] else { panic!() };
        assert_eq!(image.as_deref(), Some(std::path::Path::new(path)));

        let saved = serde_json::to_value(&transcript.entries[0]).unwrap();
        assert_eq!(saved["image"], path);
        let older = r#"{"kind": "tool", "id": "t1", "name": "Bash", "summary": "ls", "input": {}, "output": "a", "is_error": false}"#;
        let Entry::Tool { image, .. } = serde_json::from_str::<Entry>(older).unwrap() else { panic!() };
        assert_eq!(image, None);
        assert!(
            !serde_json::to_string(&Entry::Tool { id: "t".into(), name: "Bash".into(), summary: String::new(), input: json!({}), output: None, is_error: false, image: None })
                .unwrap()
                .contains("image")
        );
    }

    #[test]
    fn records_and_expires_permission_decisions() {
        let mut transcript = Transcript::default();
        for event in parse_line(PERMISSION) {
            transcript.apply(&event, "/w");
        }
        assert_eq!(transcript.pending_permissions(), 1);

        let (index, input) = transcript.decide("req-1", true).unwrap();
        assert_eq!(index, 0);
        assert_eq!(input["command"], "printf 'hello\\n' > b.txt");
        assert_eq!(transcript.pending_permissions(), 0);
        assert!(transcript.decide("req-1", false).is_none(), "a decision is final");

        transcript.apply(&parse_line(PERMISSION)[0], "/w");
        transcript.expire_permissions();
        assert_eq!(transcript.pending_permissions(), 0);
    }

    #[test]
    fn summarises_tool_calls() {
        assert_eq!(tool_summary("Bash", &json!({"command": "php artisan test\n--compact"}), "/w"), "php artisan test");
        assert_eq!(tool_summary("Edit", &json!({"file_path": "/w/app/Mail.php"}), "/w"), "app/Mail.php");
        assert_eq!(tool_summary("Read", &json!({"file_path": "/elsewhere/x.php"}), "/w"), "/elsewhere/x.php");
        assert_eq!(tool_summary("Grep", &json!({"pattern": "Outbox", "path": "/w/app"}), "/w"), "Outbox in app");
        assert_eq!(tool_summary("SomethingNew", &json!({}), "/w"), "SomethingNew");
        assert_eq!(tool_summary("browser_open", &json!({"url": "http://127.0.0.1:8001/register"}), "/w"), "http://127.0.0.1:8001/register");
        assert_eq!(tool_summary("browser_click", &json!({"ref": "e12", "element": "Sign up button"}), "/w"), "Sign up button");
        assert_eq!(tool_summary("browser_click", &json!({"ref": "e12"}), "/w"), "e12");
        assert_eq!(
            tool_summary("browser_type", &json!({"ref": "e3", "element": "email field", "text": "ada@example.com", "submit": true}), "/w"),
            "“ada@example.com” into email field, then Enter"
        );
        assert_eq!(tool_summary("browser_type", &json!({"ref": "e3", "text": ""}), "/w"), "Cleared e3");
        assert_eq!(tool_summary("browser_select", &json!({"ref": "e5", "option": "Pro"}), "/w"), "Pro in e5");
        assert_eq!(tool_summary("browser_screenshot", &json!({"full_page": true}), "/w"), "Whole page");
        assert_eq!(tool_summary("browser_snapshot", &json!({}), "/w"), "browser_snapshot");
    }

    #[test]
    fn writes_stdin_messages_in_the_stream_json_format() {
        let message: Value = serde_json::from_str(&user_message(&"Fix the mail filter".to_string().into())).unwrap();
        assert_eq!(message["type"], "user");
        assert_eq!(message["message"]["content"], "Fix the mail filter");

        let allow: Value = serde_json::from_str(&permission_response("req-1", true, &json!({"command": "ls"}))).unwrap();
        assert_eq!(allow["response"]["request_id"], "req-1");
        assert_eq!(allow["response"]["response"]["behavior"], "allow");
        assert_eq!(allow["response"]["response"]["updatedInput"]["command"], "ls");

        let deny: Value = serde_json::from_str(&permission_response("req-2", false, &json!({}))).unwrap();
        assert_eq!(deny["response"]["response"]["behavior"], "deny");

        let interrupt: Value = serde_json::from_str(&interrupt_request("int-1")).unwrap();
        assert_eq!(interrupt["request"]["subtype"], "interrupt");
    }
}

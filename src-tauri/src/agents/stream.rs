//! Turns Claude Code's `--output-format stream-json` lines into a readable
//! transcript: user messages, assistant text, the model's thinking, tool calls
//! with their results, permission requests and the end-of-turn summary.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Instant;

use super::comparison::Compared;

pub const MAX_OUTPUT_CHARS: usize = 20_000;
/// How `browser_screenshot`'s answer starts: the saved picture's path follows, which the
/// conversation shows.
pub const SCREENSHOT_SAVED: &str = "Screenshot saved as ";
/// How the answer to an agent's first change begins: Vixen set up its worktree and nothing
/// ran. The call is to be made again, not counted as failed.
pub const SET_UP_NOTE: &str = "Vixen has now set up this task's own git worktree";

/// What the conversation says once the user cleared it.
const CLEARED: &str = "The conversation was cleared. The agent no longer knows what was said above.";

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
    /// A request went out with the whole conversation. Codex and Gemini don't say when.
    Requested,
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
    /// What a request of Vixen's engine cost, right after it. `TurnEnded` has the whole turn's.
    Spent(f64),
    /// What a subagent of Vixen's engine did, once it ended or was stopped.
    Subagent(super::subagents::Subagent),
    /// The turn is about to end because the user's spending limit for all agents was reached.
    OverLimit,
    /// What Claude Code spent so far, just before the turn it came with ends: see `claude_costs`.
    RunningTotal {
        /// The conversation it's the total of: another one once the user cleared it.
        session_id: String,
        total_usd: f64,
    },
    TurnEnded {
        is_error: bool,
        /// What this turn alone cost. 0 from `parse_line`, as Claude Code reports a running total.
        cost_usd: f64,
        tokens: Tokens,
        duration_ms: u64,
        summary: String,
        /// Another turn starts right away, on messages sent during this one: the agent isn't done.
        goes_on: bool,
    },
    /// How much of the Claude plan's session and weekly limits is used.
    Usage(Usage),
    /// The same of the Codex plan.
    CodexUsage(Usage),
    /// Whether the Claude plan still lets this agent work: the limit it's at, or None when
    /// it's under them all.
    PlanLimit(Option<PlanLimit>),
    /// The turn is about to end because the Claude plan's limit was reached.
    LimitReached,
    /// How full the conversation is now.
    Context(Context),
    /// Whether the conversation is being summarized right now, which takes up to minutes. False
    /// also when that failed; `Compacted` alone ends it as well.
    Compacting(bool),
    /// The conversation was summarized to make room, and goes on from the summary.
    Compacted,
    /// A line for the user from Vixen's engine, such as a provider's error.
    Notice {
        text: String,
        is_error: bool,
    },
    /// A piece of the model's thinking still being written; the whole thought follows as
    /// `Thinking`. Empty when a thought starts that the provider keeps hidden.
    ThinkingDelta(String),
    /// The model's finished thought. Empty when the provider keeps it hidden and sends only
    /// a signature, as Claude Code often does.
    Thinking(String),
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

/// How full an agent's conversation is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct Context {
    /// The tokens the model reads with the next message.
    pub used: u64,
    /// How many it holds before it's summarized. None while the provider doesn't say.
    pub limit: Option<u64>,
}

/// Said in the conversation once it was summarized, by whichever program runs the agent.
pub(super) const COMPACTED: &str = "The conversation was summarized to make room. The agent carries on from the summary.";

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
    /// When Vixen heard it, in Unix seconds. Unknown in what older versions saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reported_at: Option<i64>,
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

/// A limit of the Claude plan that's used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanLimit {
    /// Unix seconds.
    pub resets_at: i64,
    /// It stops every model, rather than one model's own weekly limit.
    pub whole_plan: bool,
}

/// What a rate limit report says about going on: a limit that's used up, or none. Nothing when
/// it doesn't say, and when only buying credits helps, as no reset ends that.
fn plan_limit(info: &Value) -> Option<Event> {
    if info["status"].as_str()? != "rejected" {
        return Some(Event::PlanLimit(None));
    }
    if info["errorCode"] == "credits_required" {
        return Some(Event::PlanLimit(None));
    }
    let used_up = ["five_hour", "seven_day"].into_iter().filter_map(|key| window(&info["unifiedWindows"][key])).filter(|window| window.status == "rejected");
    let windows: Vec<i64> = used_up.map(|window| window.resets_at).collect();
    let resets_at = windows.iter().copied().chain(info["resetsAt"].as_i64()).max()?;
    let whole_plan = !windows.is_empty() || matches!(info["rateLimitType"].as_str(), Some("five_hour" | "seven_day"));
    Some(Event::PlanLimit(Some(PlanLimit { resets_at, whole_plan })))
}

fn window(value: &Value) -> Option<Window> {
    Some(Window {
        utilization: value["utilization"].as_f64()?.clamp(0.0, 1.0),
        resets_at: value["resetsAt"].as_i64().or_else(|| value["resets_at"].as_i64())?,
        status: value["status"].as_str().unwrap_or("allowed").to_string(),
        reported_at: None,
    })
}

/// Parse one stdout line. Lines Vixen doesn't show (rate limits without windows,
/// sub-agent chatter, pieces of tool input) give no events.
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
        Some("conversation_reset") => vec![Event::Notice { text: CLEARED.into(), is_error: false }],
        Some("stream_event") => {
            let requested = (value["event"]["type"] == "message_start").then_some(Event::Requested);
            requested.into_iter().chain(partial_message(&value["event"])).collect()
        }
        Some("system") if value["subtype"] == "compact_boundary" => vec![Event::Compacted],
        Some("system") if value["subtype"] == "status" => compacting(&value).into_iter().collect(),
        Some("control_response") => context_answer(&value["response"]["response"]).into_iter().collect(),
        Some("assistant") => message_id(&value)
            .into_iter()
            .chain(context_after(&value["message"]["usage"]))
            .chain(content_blocks(&value).filter_map(|block| match block["type"].as_str() {
                Some("text") => block["text"].as_str().filter(|text| !text.trim().is_empty()).map(|text| Event::Text(text.to_string())),
                Some("thinking") => Some(Event::Thinking(block["thinking"].as_str().unwrap_or_default().trim().to_string())),
                Some("redacted_thinking") => Some(Event::Thinking(String::new())),
                Some("tool_use") => Some(Event::ToolUse {
                    id: block["id"].as_str().unwrap_or_default().to_string(),
                    name: tool_name(block["name"].as_str().unwrap_or_default()),
                    input: block["input"].clone(),
                }),
                _ => None,
            }))
            .chain((value["error"] == "rate_limit").then_some(Event::LimitReached))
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
            let info = &value["rate_limit_info"];
            let windows = &info["unifiedWindows"];
            let usage = Usage { session: window(&windows["five_hour"]), weekly: window(&windows["seven_day"]) };
            let usage = (usage.session.is_some() || usage.weekly.is_some()).then_some(Event::Usage(usage));
            usage.into_iter().chain(plan_limit(info)).collect()
        }
        Some("control_request") if value["request"]["subtype"] == "can_use_tool" => vec![Event::PermissionRequest {
            request_id: value["request_id"].as_str().unwrap_or_default().to_string(),
            tool_name: tool_name(value["request"]["tool_name"].as_str().unwrap_or_default()),
            input: value["request"]["input"].clone(),
        }],
        Some("result") => vec![
            Event::RunningTotal { session_id: value["session_id"].as_str().unwrap_or_default().to_string(), total_usd: value["total_cost_usd"].as_f64().unwrap_or(0.0) },
            Event::TurnEnded {
                is_error: value["is_error"].as_bool().unwrap_or(false),
                cost_usd: 0.0,
                tokens: Tokens::from_anthropic(&value["usage"]),
                duration_ms: value["duration_ms"].as_u64().unwrap_or(0),
                summary: value["result"].as_str().unwrap_or_default().to_string(),
                goes_on: false,
            },
        ],
        _ => Vec::new(),
    }
}

/// A piece of a message Claude Code is still receiving (`--include-partial-messages`): the
/// text and thinking as they're written. The whole blocks follow as `assistant` lines.
fn partial_message(event: &Value) -> Option<Event> {
    match event["type"].as_str()? {
        // A new request: text left unfinished by the one before won't be finished.
        "message_start" => Some(Event::TextRestart),
        "content_block_start" => matches!(event["content_block"]["type"].as_str(), Some("thinking" | "redacted_thinking")).then(|| Event::ThinkingDelta(String::new())),
        "content_block_delta" => match event["delta"]["type"].as_str()? {
            "text_delta" => Some(Event::TextDelta(event["delta"]["text"].as_str()?.to_string())),
            "thinking_delta" => Some(Event::ThinkingDelta(event["delta"]["thinking"].as_str()?.to_string())),
            _ => None,
        },
        _ => None,
    }
}

/// How full the conversation is after a reply, from what its request read and wrote. None for
/// the lines Claude Code writes itself, which no request was made for.
fn context_after(usage: &Value) -> Option<Event> {
    let tokens = Tokens::from_anthropic(usage);
    (tokens.prompt() > 0).then(|| Event::Context(Context { used: tokens.prompt() + tokens.output, limit: None }))
}

/// Whether a status line of Claude Code says it starts or stops summarizing the conversation. Its
/// other statuses, such as `requesting`, say nothing about that: the summary is a request too.
fn compacting(status: &Value) -> Option<Event> {
    if status["status"] == "compacting" {
        return Some(Event::Compacting(true));
    }
    status["compact_result"].is_string().then_some(Event::Compacting(false))
}

/// Claude Code's answer to `context_request`. Its answers to other requests, and a version that
/// doesn't know this one, give nothing.
fn context_answer(answer: &Value) -> Option<Event> {
    let used = answer["totalTokens"].as_u64()?;
    let threshold = answer["autoCompactThreshold"].as_u64().filter(|_| answer["isAutoCompactEnabled"] != false);
    Some(Event::Context(Context { used, limit: threshold.or_else(|| answer["maxTokens"].as_u64()) }))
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

pub(super) fn truncate(text: &str) -> String {
    if text.chars().count() <= MAX_OUTPUT_CHARS {
        return text.to_string();
    }
    let kept: String = text.chars().take(MAX_OUTPUT_CHARS).collect();
    format!("{kept}\n… (output cut off)")
}

// ---- Messages Vixen writes to Claude Code's stdin ----------------------------

/// A message for the agent, as `id`, which the result of the turn that answers it names.
pub fn user_message(message: &crate::engine::Message, id: &str) -> String {
    if message.images.is_empty() {
        return json!({ "type": "user", "uuid": id, "message": { "role": "user", "content": message.text } }).to_string();
    }
    let mut content: Vec<Value> = message
        .images
        .iter()
        .filter_map(|image| image.data().map(|(media_type, data)| json!({ "type": "image", "source": { "type": "base64", "media_type": media_type, "data": data } })))
        .collect();
    content.push(json!({ "type": "text", "text": message.text }));
    json!({ "type": "user", "uuid": id, "message": { "role": "user", "content": content } }).to_string()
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

/// Stop the turn. With `drop_waiting`, messages it hasn't read yet start no turn of their own
/// after it either; versions that don't know that still stop the turn.
pub fn interrupt_request(request_id: &str, drop_waiting: bool) -> String {
    let mut request = json!({ "subtype": "interrupt" });
    if drop_waiting {
        request["cancel_queued"] = true.into();
    }
    json!({ "type": "control_request", "request_id": request_id, "request": request }).to_string()
}

/// Ask Claude Code how full the conversation is and when it summarizes it. `summary` has it
/// answer from what it knows, without a request to the API.
pub fn context_request(request_id: &str) -> String {
    json!({ "type": "control_request", "request_id": request_id, "request": { "subtype": "get_context_usage", "detail": "summary" } }).to_string()
}

/// Approve the plan Claude Code handed over with `ExitPlanMode`, with the plan as the user left
/// it: Claude Code leaves plan mode only when the approval carries the plan. It takes `mode`
/// with the approval, as its own plan dialog sets it.
pub fn plan_approval(request_id: &str, input: &Value, mode: &str) -> String {
    control_response(request_id, &json!({ "behavior": "allow", "updatedInput": input, "updatedPermissions": [{ "type": "setMode", "mode": mode, "destination": "session" }] }))
}

/// Switch Claude Code's permission mode for the rest of the session.
pub fn permission_mode_request(request_id: &str, mode: &str) -> String {
    json!({ "type": "control_request", "request_id": request_id, "request": { "subtype": "set_permission_mode", "mode": mode } }).to_string()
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
        /// Other files attached to it. None in conversations from before any file could be.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<super::AttachedFile>,
        /// Whether the user typed this text, rather than Vixen or a lead agent writing it or a
        /// reply being redone. None in conversations saved before Vixen kept it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        typed_by_user: Option<bool>,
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
        /// What the screenshot shows, when it was taken for the user to compare before and
        /// after. None in conversations from before there were such pictures.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        compared: Option<Compared>,
    },
    /// A call waiting for the user's say-so; for `ExitPlanMode`, the agent's plan, and for
    /// `ask_user`, its question.
    Permission {
        request_id: String,
        tool_name: String,
        summary: String,
        input: Value,
        decision: Option<bool>,
        /// How the user answered a plan. Its `input` holds the plan as they left it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        review: Option<PlanReview>,
        /// How the user answered a question. None for other cards, and while it waits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        answer: Option<super::question::QuestionAnswer>,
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
    /// What the model thought before it went on. Not part of its answer.
    Thinking {
        /// Empty when the provider kept the thought hidden.
        text: String,
        /// How long it thought; 0 when Vixen couldn't tell.
        #[serde(default)]
        duration_ms: u64,
        /// Still being thought.
        #[serde(default)]
        live: bool,
    },
}

/// The user's answer to a plan an agent handed over.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum PlanReview {
    /// The agent went on in `mode`, with the plan as the user left it.
    Approved {
        mode: String,
        /// The user changed the plan before approving it.
        #[serde(default)]
        edited: bool,
    },
    /// The user kept it planning, and asked for this to change.
    Revised { feedback: String },
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Transcript {
    pub entries: Vec<Entry>,
    /// When an entry was last added or changed: a thought that arrives whole took the time
    /// since then. Not saved.
    #[serde(skip)]
    changed_at: Option<Instant>,
    /// When the thought being written began. Not saved.
    #[serde(skip)]
    thinking_since: Option<Instant>,
    /// A thought written piece by piece whose whole text hasn't come yet. Claude Code may
    /// send it only once the rest of the message is written.
    #[serde(skip)]
    unconfirmed_thought: Option<usize>,
    /// A thought that finished because something else began, for the screen to hear of.
    #[serde(skip)]
    settled: Option<usize>,
}

impl Transcript {
    pub fn push(&mut self, entry: Entry) -> usize {
        self.settle_thinking();
        self.entries.push(entry);
        self.changed_at = Some(Instant::now());
        self.entries.len() - 1
    }

    /// Fold an event into the transcript, returning the index of the entry it
    /// added or changed. Tool results land on the tool call they belong to.
    pub fn apply(&mut self, event: &Event, worktree: &str) -> Option<usize> {
        let index = self.fold(event, worktree);
        if index.is_some() {
            self.changed_at = Some(Instant::now());
        }
        index
    }

    /// The thought that finished while applying the last event because something else
    /// began, besides the entry `apply` returned.
    pub fn take_settled(&mut self) -> Option<usize> {
        self.settled.take()
    }

    fn fold(&mut self, event: &Event, worktree: &str) -> Option<usize> {
        if !matches!(
            event,
            Event::Init { .. }
                | Event::Usage(_)
                | Event::CodexUsage(_)
                | Event::PlanLimit(_)
                | Event::LimitReached
                | Event::Context(_)
                | Event::Compacting(_)
                | Event::TextRestart
                | Event::Requested
                | Event::Spent(_)
                | Event::Subagent(_)
                | Event::OverLimit
                | Event::ThinkingDelta(_)
                | Event::Thinking(_)
        ) {
            self.settle_thinking();
        }
        match event {
            Event::Init { .. }
            | Event::Usage(_)
            | Event::CodexUsage(_)
            | Event::PlanLimit(_)
            | Event::LimitReached
            | Event::Context(_)
            | Event::Compacting(_)
            | Event::Requested
            | Event::Spent(_)
            | Event::Subagent(_)
            | Event::OverLimit
            | Event::RunningTotal { .. }
            | Event::Message { .. } => None,
            Event::ThinkingDelta(piece) => {
                if let Some(index) = self.live_thinking() {
                    if let Entry::Thinking { text, .. } = &mut self.entries[index] {
                        text.push_str(piece);
                    }
                    return Some(index);
                }
                self.thinking_since = Some(self.changed_at.unwrap_or_else(Instant::now));
                let index = self.push(Entry::Thinking { text: piece.clone(), duration_ms: 0, live: true });
                self.unconfirmed_thought = Some(index);
                Some(index)
            }
            Event::Thinking(whole) => {
                let streamed = self.live_thinking().or(self.unconfirmed_thought.take());
                self.unconfirmed_thought = None;
                let Some(index) = streamed else {
                    let duration_ms = self.changed_at.map(elapsed_ms).unwrap_or_default();
                    return Some(self.push(Entry::Thinking { text: whole.clone(), duration_ms, live: false }));
                };
                self.settle_thinking();
                self.settled = None;
                if let Entry::Thinking { text, .. } = &mut self.entries[index]
                    && !whole.is_empty()
                {
                    text.clone_from(whole);
                }
                Some(index)
            }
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
                let index = self.live_text().or_else(|| self.live_thinking())?;
                if let Entry::Assistant { text, .. } | Entry::Thinking { text, .. } = &mut self.entries[index] {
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
                compared: None,
            })),
            Event::ToolResult { tool_use_id, output, is_error } => {
                let index = self.entries.iter().rposition(|entry| matches!(entry, Entry::Tool { id, .. } if id == tool_use_id))?;
                if let Entry::Tool { name, output: slot, is_error: error_slot, image, compared, .. } = &mut self.entries[index] {
                    *slot = Some(output.clone());
                    *error_slot = *is_error && !output.starts_with(SET_UP_NOTE);
                    if name == "browser_screenshot" && !*is_error {
                        *image = output.lines().next().and_then(|line| line.strip_prefix(SCREENSHOT_SAVED)).map(std::path::PathBuf::from);
                        *compared = image.as_ref().and_then(|_| Compared::in_answer(output));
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
                review: None,
                answer: None,
            })),
            Event::Compacted => Some(self.push(Entry::Notice { text: COMPACTED.into(), is_error: false })),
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

    /// The thought being written, if the last entry is one.
    fn live_thinking(&self) -> Option<usize> {
        match self.entries.last() {
            Some(Entry::Thinking { live: true, .. }) => Some(self.entries.len() - 1),
            _ => None,
        }
    }

    /// The thought being written is over: something else began, or it was sent whole.
    fn settle_thinking(&mut self) {
        let Some(index) = self.live_thinking() else { return };
        let since = self.thinking_since.take();
        if let Entry::Thinking { live, duration_ms, .. } = &mut self.entries[index] {
            *live = false;
            *duration_ms = since.map(elapsed_ms).unwrap_or_default();
        }
        self.settled = Some(index);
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

    /// The plan waiting for an answer as request `request_id`: its index and the call's input.
    pub fn pending_plan(&self, request_id: &str) -> Option<(usize, &Value)> {
        self.entries.iter().enumerate().find_map(|(index, entry)| match entry {
            Entry::Permission { request_id: id, tool_name, input, decision: None, .. } if id == request_id && tool_name == crate::engine::plan::EXIT_PLAN => Some((index, input)),
            _ => None,
        })
    }

    /// Record the user's answer to a plan, with the plan as they left it; returns its index.
    pub fn review_plan(&mut self, request_id: &str, answer: PlanReview, plan: Value) -> Option<usize> {
        let (index, _) = self.pending_plan(request_id)?;
        if let Entry::Permission { decision, review, input, .. } = &mut self.entries[index] {
            *decision = Some(matches!(answer, PlanReview::Approved { .. }));
            *review = Some(answer);
            *input = plan;
        }
        Some(index)
    }

    pub fn pending_permissions(&self) -> usize {
        self.entries.iter().filter(|entry| matches!(entry, Entry::Permission { decision: None, .. })).count()
    }

    /// Expire the permission cards a coding CLI's turn left unanswered, once it ended or was
    /// stopped: the CLI no longer waits for them. Plans stay, since their answer reaches the
    /// agent as a new message. Returns the expired cards' indices.
    pub fn expire_permissions_but_plans(&mut self) -> Vec<usize> {
        let mut expired = Vec::new();
        for (index, entry) in self.entries.iter_mut().enumerate() {
            if let Entry::Permission { decision, tool_name, .. } = entry
                && decision.is_none()
                && tool_name != crate::engine::plan::EXIT_PLAN
            {
                *decision = Some(false);
                expired.push(index);
            }
        }
        expired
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
        "Bash" | "Check" => field("command"),
        "Setup" | "Teardown" => field("name"),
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
        "WebSearch" | "github_search" | "conversation_search" => field("query"),
        "github_read" => github_target(input),
        "Task" | "Agent" => field("description"),
        "task_list" => "Tasks it started".to_string(),
        "task_start" => field("task"),
        "task_read" => "A task it started".to_string(),
        "task_send" => field("message"),
        "conversation_read" => "An earlier conversation".to_string(),
        "TodoWrite" => "Updated the task list".to_string(),
        "ExitPlanMode" => "Handed you its plan".to_string(),
        "ask_user" => field("question"),
        "skills_search" if !field("query").is_empty() => format!("“{}”", field("query")),
        "skills_read" if !field("file").is_empty() => format!("{}: {}", field("name"), field("file")),
        "browser_click" | "browser_hover" => element(input),
        "browser_type" => {
            let typed = if field("text").is_empty() { format!("Cleared {}", element(input)) } else { format!("“{}” into {}", field("text"), element(input)) };
            if input["submit"].as_bool().unwrap_or(false) { format!("{typed}, then Enter") } else { typed }
        }
        "browser_select" => format!("{} in {}", field("option"), element(input)),
        "browser_upload" => {
            let files: Vec<String> = input["files"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|path| relative_path(path, worktree)).collect();
            format!("{} into {}", files.join(", "), element(input))
        }
        "browser_press" => field("key"),
        "browser_size" => match (input["width"].as_u64(), input["height"].as_u64()) {
            (None, None) => field("size"),
            (Some(width), Some(height)) => format!("{} {width}×{height}", field("size")),
            (Some(width), None) => format!("{}, {width} wide", field("size")),
            (None, Some(height)) => format!("{}, {height} high", field("size")),
        },
        "browser_screenshot" if !field("before").is_empty() => format!("{}, before", field("before")),
        "browser_screenshot" if !field("after").is_empty() => format!("{}, after", field("after")),
        "browser_screenshot" if input["full_page"].as_bool().unwrap_or(false) => "Whole page".to_string(),
        _ => ["title", "prompt", "service", "id", "to", "subject", "action", "name"].iter().map(|key| field(key)).find(|value| !value.is_empty()).unwrap_or_default(),
    };

    let summary = summary.lines().next().unwrap_or_default().trim().to_string();
    if summary.is_empty() { name.to_string() } else { summary }
}

/// What is read on GitHub, as in `#12`, `run 130` or `acme/app/pull/7`.
fn github_target(input: &Value) -> String {
    let target = input["target"].as_u64().map_or_else(|| input["target"].as_str().unwrap_or_default().trim().to_string(), |number| number.to_string());
    let number = target.trim_start_matches('#');
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return target.strip_prefix("https://github.com/").unwrap_or(&target).to_string();
    }
    match input["kind"].as_str() {
        Some(kind @ ("run" | "job")) => format!("{kind} {number}"),
        _ => format!("#{number}"),
    }
}

/// What a browser action acted on: the agent's description of it, or its ref.
fn element(input: &Value) -> String {
    let described = input["element"].as_str().map(str::trim).filter(|element| !element.is_empty());
    described.or_else(|| input["ref"].as_str()).unwrap_or_default().to_string()
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn relative_path(path: &str, worktree: &str) -> String {
    let prefix = format!("{}/", worktree.trim_end_matches('/'));
    path.strip_prefix(&prefix).unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan::plan_of;

    const INIT: &str = r#"{"type":"system","subtype":"init","cwd":"/w","session_id":"f04eb1eb-fbf2","tools":["Bash"],"model":"claude-haiku-5-5"}"#;
    const TOOL_USE: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"git status --short","description":"Show status"}}]},"parent_tool_use_id":null}"#;
    const PERMISSION: &str = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Bash","display_name":"Bash","input":{"command":"printf 'hello\\n' > b.txt"},"tool_use_id":"toolu_1"}}"#;
    const TOOL_RESULT: &str =
        r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_1","type":"tool_result","content":"?? b.txt","is_error":false}]},"parent_tool_use_id":null}"#;
    const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":2529,"total_cost_usd":0.0053,"usage":{"input_tokens":3,"cache_read_input_tokens":12000,"cache_creation_input_tokens":800,"output_tokens":95},"result":"Created b.txt","session_id":"f04eb1eb-fbf2"}"#;

    #[test]
    fn a_call_to_github_shows_what_is_read_or_searched_for() {
        let read = |input: Value| tool_summary("mcp__vixen__github_read", &input, "/w");
        assert_eq!(read(json!({"target": "12"})), "#12");
        assert_eq!(read(json!({"target": 12, "kind": "pull_request"})), "#12");
        assert_eq!(read(json!({"target": "130", "kind": "run"})), "run 130");
        assert_eq!(read(json!({"target": "https://github.com/acme/app/pull/7"})), "acme/app/pull/7");
        assert_eq!(read(json!({})), "github_read");
        assert_eq!(tool_summary("github_search", &json!({"query": "login is:open"}), "/w"), "login is:open");
    }

    #[test]
    fn parses_plan_usage_from_rate_limit_events() {
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797339600,"rateLimitType":"five_hour",
            "unifiedWindows":{"five_hour":{"utilization":0.27,"resetsAt":1797339600,"status":"allowed"},
                              "seven_day":{"utilization":0.15,"resetsAt":1797814800,"status":"allowed_warning"}}},"session_id":"s"}"#;
        assert_eq!(
            parse_line(line),
            vec![
                Event::Usage(Usage {
                    session: Some(Window { utilization: 0.27, resets_at: 1_797_339_600, status: "allowed".into(), reported_at: None }),
                    weekly: Some(Window { utilization: 0.15, resets_at: 1_797_814_800, status: "allowed_warning".into(), reported_at: None }),
                }),
                Event::PlanLimit(None),
            ]
        );
        // Older Claude Code versions without the windows give no usage.
        assert_eq!(parse_line(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}"#), vec![Event::PlanLimit(None)]);
    }

    #[test]
    fn a_used_up_limit_says_when_it_resets_and_whether_it_stops_every_model() {
        let limit = |info: &str| {
            parse_line(&format!(r#"{{"type":"rate_limit_event","rate_limit_info":{info}}}"#)).into_iter().find_map(|event| match event {
                Event::PlanLimit(limit) => Some(limit),
                _ => None,
            })
        };
        // Both used up: only the later reset lets it go on.
        let both = r#"{"status":"rejected","resetsAt":100,"rateLimitType":"five_hour","unifiedWindows":{
            "five_hour":{"utilization":1.0,"resetsAt":100,"status":"rejected"},"seven_day":{"utilization":1.0,"resetsAt":900,"status":"rejected"}}}"#;
        assert_eq!(limit(both), Some(Some(PlanLimit { resets_at: 900, whole_plan: true })));
        // Without the windows, as older versions report it.
        assert_eq!(limit(r#"{"status":"rejected","resetsAt":100,"rateLimitType":"five_hour"}"#), Some(Some(PlanLimit { resets_at: 100, whole_plan: true })));
        // One model's own limit leaves the other models working.
        assert_eq!(limit(r#"{"status":"rejected","resetsAt":100,"rateLimitType":"seven_day_opus"}"#), Some(Some(PlanLimit { resets_at: 100, whole_plan: false })));
        // Waiting doesn't help when credits have to be bought, or when no reset is known.
        assert_eq!(limit(r#"{"status":"rejected","resetsAt":100,"errorCode":"credits_required"}"#), Some(None));
        assert_eq!(limit(r#"{"status":"rejected"}"#), None);
    }

    #[test]
    fn a_reply_that_is_the_limits_error_says_the_limit_was_reached_after_its_text() {
        let line = r#"{"type":"assistant","error":"rate_limit","message":{"content":[{"type":"text","text":"You've hit your limit"}]},"parent_tool_use_id":null}"#;
        assert_eq!(parse_line(line), vec![Event::Text("You've hit your limit".into()), Event::LimitReached]);
        let other = r#"{"type":"assistant","error":"server_error","message":{"content":[{"type":"text","text":"Oops"}]},"parent_tool_use_id":null}"#;
        assert_eq!(parse_line(other), vec![Event::Text("Oops".into())]);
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
    fn parses_assistant_thinking_text_and_tool_calls() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hmm\n","signature":"EqQB"},{"type":"text","text":"On it."},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/w/a.php"}}]},"parent_tool_use_id":null}"#;
        let events = parse_line(line);
        assert_eq!(events.len(), 3);
        assert_eq!(events[0], Event::Thinking("hmm".into()));
        assert_eq!(events[1], Event::Text("On it.".into()));
        assert!(matches!(&events[2], Event::ToolUse { name, .. } if name == "Read"));
    }

    #[test]
    fn a_hidden_thought_with_only_a_signature_gives_an_empty_thinking_event() {
        let signed = r#"{"type":"assistant","message":{"id":"msg_01","role":"assistant","model":"claude-opus-5-5","content":[{"type":"thinking","thinking":"","signature":"EpYCCkgIBxABGAIqQ"}]},"parent_tool_use_id":null,"session_id":"s","uuid":"u1"}"#;
        assert_eq!(parse_line(signed), vec![Event::Message { id: "u1".into() }, Event::Thinking(String::new())], "the message's id comes first, for forks");
        let redacted = r#"{"type":"assistant","message":{"content":[{"type":"redacted_thinking","data":"EmwKAhgBEgy3va3"}]},"parent_tool_use_id":null}"#;
        assert_eq!(parse_line(redacted), vec![Event::Thinking(String::new())]);
    }

    #[test]
    fn parses_thinking_and_text_as_claude_code_streams_them() {
        let lines = [
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_01","type":"message","role":"assistant","content":[],"model":"claude-sonnet-5-5"}},"session_id":"s","parent_tool_use_id":null,"uuid":"u1"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}},"session_id":"s","parent_tool_use_id":null,"uuid":"u2"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"391 is 17"}},"session_id":"s","parent_tool_use_id":null,"uuid":"u3"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"EqQB"}},"session_id":"s","parent_tool_use_id":null,"uuid":"u4"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}},"session_id":"s","parent_tool_use_id":null,"uuid":"u5"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"No."}},"session_id":"s","parent_tool_use_id":null,"uuid":"u6"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"co"}},"session_id":"s","parent_tool_use_id":null,"uuid":"u7"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"inside"}},"session_id":"s","parent_tool_use_id":"toolu_9","uuid":"u8"}"#,
            r#"{"type":"stream_event","event":{"type":"message_stop"},"session_id":"s","parent_tool_use_id":null,"uuid":"u9"}"#,
        ];
        let events: Vec<Event> = lines.iter().flat_map(|line| parse_line(line)).collect();
        assert_eq!(
            events,
            vec![Event::Requested, Event::TextRestart, Event::ThinkingDelta(String::new()), Event::ThinkingDelta("391 is 17".into()), Event::TextDelta("No.".into())]
        );
    }

    #[test]
    fn a_streamed_thought_finishes_with_its_duration_when_the_text_begins() {
        let mut transcript = Transcript::default();
        transcript.push(Entry::User { text: "Is 391 prime?".into(), images: Vec::new(), files: Vec::new(), typed_by_user: None });
        assert_eq!(transcript.apply(&Event::ThinkingDelta(String::new()), "/w"), Some(1));
        assert_eq!(transcript.apply(&Event::ThinkingDelta("391 is ".into()), "/w"), Some(1));
        assert_eq!(transcript.apply(&Event::ThinkingDelta("17 × 23".into()), "/w"), Some(1));
        assert!(matches!(&transcript.entries[1], Entry::Thinking { text, live: true, .. } if text == "391 is 17 × 23"));
        assert_eq!(transcript.take_settled(), None);

        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(transcript.apply(&Event::TextDelta("No".into()), "/w"), Some(2));
        assert_eq!(transcript.take_settled(), Some(1), "the screen hears the thought finished");
        let Entry::Thinking { live, duration_ms, .. } = &transcript.entries[1] else { panic!() };
        assert!(!live);
        assert!(*duration_ms >= 20, "timed from the user's message: {duration_ms}");

        // Claude Code may send the whole thought only with the rest of the message.
        assert_eq!(transcript.apply(&Event::Thinking("391 is 17 × 23.".into()), "/w"), Some(1));
        assert_eq!(transcript.apply(&Event::Text("No: 17 × 23.".into()), "/w"), Some(2));
        assert_eq!(transcript.entries.len(), 3, "no second thought");
        assert!(matches!(&transcript.entries[1], Entry::Thinking { text, live: false, .. } if text == "391 is 17 × 23."));
        assert!(matches!(&transcript.entries[2], Entry::Assistant { text, .. } if text == "No: 17 × 23."));
    }

    #[test]
    fn a_hidden_thought_keeps_no_text_but_still_its_time() {
        let mut transcript = Transcript::default();
        transcript.push(Entry::User { text: "Go".into(), images: Vec::new(), files: Vec::new(), typed_by_user: None });
        transcript.apply(&Event::ThinkingDelta(String::new()), "/w");
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(transcript.apply(&Event::Thinking(String::new()), "/w"), Some(1));
        assert_eq!(transcript.take_settled(), None, "the entry the event changed is told anyway");
        let Entry::Thinking { text, live, duration_ms } = &transcript.entries[1] else { panic!() };
        assert!(text.is_empty() && !live && *duration_ms >= 20);

        // A thought that arrives whole took the time since the last thing that happened.
        transcript.apply(&Event::ToolUse { id: "t1".into(), name: "Bash".into(), input: json!({ "command": "ls" }) }, "/w");
        transcript.apply(&Event::ToolResult { tool_use_id: "t1".into(), output: "a".into(), is_error: false }, "/w");
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(transcript.apply(&Event::Thinking("Done.".into()), "/w"), Some(3));
        assert!(matches!(&transcript.entries[3], Entry::Thinking { live: false, duration_ms, .. } if *duration_ms >= 20));
    }

    #[test]
    fn a_retried_request_drops_the_thought_it_was_writing() {
        let mut transcript = Transcript::default();
        transcript.apply(&Event::ThinkingDelta("first try".into()), "/w");
        assert_eq!(transcript.apply(&Event::TextRestart, "/w"), Some(0));
        transcript.apply(&Event::ThinkingDelta("second".into()), "/w");
        assert!(matches!(&transcript.entries[..], [Entry::Thinking { text, live: true, .. }] if text == "second"));
        // A message Vixen adds ends the thought too.
        transcript.push(Entry::Notice { text: "Stopped.".into(), is_error: false });
        assert!(matches!(&transcript.entries[0], Entry::Thinking { live: false, .. }));
    }

    #[test]
    fn transcripts_saved_before_thinking_was_shown_still_load() {
        let older = r#"{"entries": [
            {"kind": "user", "text": "Fix the mail filter"},
            {"kind": "assistant", "text": "On it."},
            {"kind": "tool", "id": "t1", "name": "Bash", "summary": "ls", "input": {"command": "ls"}, "output": "a", "is_error": false},
            {"kind": "turn_ended", "is_error": false, "cost_usd": 0.01, "duration_ms": 2500},
            {"kind": "notice", "text": "Vixen was closed while this agent was working.", "is_error": false}
        ]}"#;
        let transcript: Transcript = serde_json::from_str(older).unwrap();
        assert_eq!(transcript.entries.len(), 5);
        assert!(!transcript.entries.iter().any(|entry| matches!(entry, Entry::Thinking { .. })));

        let thought: Entry = serde_json::from_str(r#"{"kind": "thinking", "text": "hmm"}"#).unwrap();
        assert_eq!(thought, Entry::Thinking { text: "hmm".into(), duration_ms: 0, live: false });
        let saved = serde_json::to_value(Entry::Thinking { text: String::new(), duration_ms: 1200, live: false }).unwrap();
        assert_eq!(saved, json!({"kind": "thinking", "text": "", "duration_ms": 1200, "live": false}));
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
            vec![
                Event::RunningTotal { session_id: "f04eb1eb-fbf2".into(), total_usd: 0.0053 },
                Event::TurnEnded {
                    is_error: false,
                    cost_usd: 0.0,
                    tokens: Tokens { input: 3, cache_read: 12000, cache_write: 800, output: 95 },
                    duration_ms: 2529,
                    summary: "Created b.txt".into(),
                    goes_on: false,
                }
            ]
        );
    }

    #[test]
    fn a_reply_says_how_full_the_conversation_is() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"}],"usage":{"input_tokens":3,"cache_read_input_tokens":12000,"cache_creation_input_tokens":800,"output_tokens":95}},"parent_tool_use_id":null}"#;
        assert_eq!(parse_line(line), [Event::Context(Context { used: 12_898, limit: None }), Event::Text("Hi".into())]);
        let sub_agent = line.replace(r#""parent_tool_use_id":null"#, r#""parent_tool_use_id":"t9""#);
        assert!(parse_line(&sub_agent).is_empty(), "a sub-agent's conversation is its own");
        let written_by_claude_code = r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"Hi"}],"usage":{"input_tokens":0,"output_tokens":0}},"parent_tool_use_id":null}"#;
        assert_eq!(parse_line(written_by_claude_code), [Event::Text("Hi".into())]);
    }

    #[test]
    fn claude_code_says_when_it_summarizes_the_conversation() {
        // Recorded from Claude Code 2.1.357, without the breakdown.
        let answer = r#"{"type":"control_response","response":{"subtype":"success","request_id":"c1","response":{"totalTokens":17744,"maxTokens":1000000,"rawMaxTokens":1000000,"percentage":2,"autoCompactThreshold":967000,"isAutoCompactEnabled":true}}}"#;
        assert_eq!(parse_line(answer), [Event::Context(Context { used: 17_744, limit: Some(967_000) })]);
        let off = answer.replace(r#""isAutoCompactEnabled":true"#, r#""isAutoCompactEnabled":false"#);
        assert_eq!(parse_line(&off), [Event::Context(Context { used: 17_744, limit: Some(1_000_000) })], "never summarized: the whole window");
        let refused = r#"{"type":"control_response","response":{"subtype":"error","request_id":"c1","error":"Unsupported control request subtype: get_context_usage"}}"#;
        assert!(parse_line(refused).is_empty(), "an older version");
        assert!(parse_line(r#"{"type":"control_response","response":{"subtype":"success","request_id":"int-1"}}"#).is_empty(), "another request's answer");
        let boundary = r#"{"type":"system","subtype":"compact_boundary","session_id":"s","compact_metadata":{"trigger":"auto","pre_tokens":967100}}"#;
        assert_eq!(parse_line(boundary), [Event::Compacted]);
    }

    #[test]
    fn claude_code_says_while_it_summarizes_the_conversation() {
        // Recorded from Claude Code 2.1.358.
        let status = |rest: &str| parse_line(&format!(r#"{{"type":"system","subtype":"status",{rest},"session_id":"s"}}"#));
        assert_eq!(status(r#""status":"compacting""#), [Event::Compacting(true)]);
        assert_eq!(status(r#""status":null,"compact_result":"failed","compact_error":"Not enough messages to compact.""#), [Event::Compacting(false)]);
        assert!(status(r#""status":"requesting""#).is_empty(), "a request says nothing about it");
        assert!(status(r#""status":null"#).is_empty());
    }

    #[test]
    fn ignores_sub_agent_messages_noise_and_garbage() {
        let sub_agent = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"inside"}]},"parent_tool_use_id":"toolu_9"}"#;
        assert!(parse_line(sub_agent).is_empty());
        assert!(parse_line(r#"{"type":"rate_limit_event"}"#).is_empty());
        assert!(parse_line(r#"{"type":"system","subtype":"thinking_tokens"}"#).is_empty());
        let sub_agent_thought = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"inside"}]},"parent_tool_use_id":"toolu_9"}"#;
        assert!(parse_line(sub_agent_thought).is_empty());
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
    fn a_message_from_before_vixen_kept_who_typed_it_still_loads() {
        let Entry::User { text, typed_by_user, .. } = serde_json::from_str::<Entry>(r#"{"kind": "user", "text": "Fix it"}"#).unwrap() else { panic!() };
        assert_eq!((text.as_str(), typed_by_user), ("Fix it", None));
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
        let Entry::Tool { image, compared, .. } = serde_json::from_str::<Entry>(older).unwrap() else { panic!() };
        assert_eq!((image, compared), (None, None));
        assert!(
            !serde_json::to_string(&Entry::Tool {
                id: "t".into(),
                name: "Bash".into(),
                summary: String::new(),
                input: json!({}),
                output: None,
                is_error: false,
                image: None,
                compared: None
            })
            .unwrap()
            .contains("image")
        );
    }

    #[test]
    fn a_before_picture_is_kept_as_one_even_when_the_cli_leaves_out_what_was_asked() {
        let mut transcript = Transcript::default();
        let kept = Compared { side: crate::agents::comparison::Side::Before, page: "Checkout".into(), size: Some("phone 390×844".into()) };
        let answer = format!("{SCREENSHOT_SAVED}/shot.jpg\n{}\nThe picture follows.", kept.note());
        transcript.apply(&Event::ToolUse { id: "t1".into(), name: "browser_screenshot".into(), input: json!({"title": "browser_screenshot"}) }, "/w");
        transcript.apply(&Event::ToolResult { tool_use_id: "t1".into(), output: answer.clone(), is_error: false }, "/w");
        transcript.apply(&Event::ToolUse { id: "t2".into(), name: "Bash".into(), input: json!({"command": "cat notes"}) }, "/w");
        transcript.apply(&Event::ToolResult { tool_use_id: "t2".into(), output: answer, is_error: false }, "/w");

        let saved: Transcript = serde_json::from_str(&serde_json::to_string(&transcript).unwrap()).unwrap();
        let compared: Vec<Option<Compared>> =
            saved.entries.iter().filter_map(|entry| if let Entry::Tool { compared, .. } = entry { Some(compared.clone()) } else { None }).collect();
        assert_eq!(compared, [Some(kept), None], "only a screenshot's own answer counts");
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
        assert_eq!(tool_summary("skills_search", &json!({"query": "release notes"}), "/w"), "“release notes”");
        assert_eq!(tool_summary("skills_search", &json!({}), "/w"), "skills_search");
        assert_eq!(tool_summary("skills_read", &json!({"name": "fix"}), "/w"), "fix");
        assert_eq!(tool_summary("skills_read", &json!({"name": "fix", "file": "scripts/run.sh"}), "/w"), "fix: scripts/run.sh");
        assert_eq!(tool_summary("SomethingNew", &json!({}), "/w"), "SomethingNew");
        assert_eq!(tool_summary("browser_open", &json!({"url": "http://127.0.0.1:8001/register"}), "/w"), "http://127.0.0.1:8001/register");
        assert_eq!(tool_summary("browser_click", &json!({"ref": "e12", "element": "Sign up button"}), "/w"), "Sign up button");
        assert_eq!(tool_summary("browser_click", &json!({"ref": "e12"}), "/w"), "e12");
        assert_eq!(tool_summary("browser_hover", &json!({"ref": "e12", "element": "Products menu"}), "/w"), "Products menu");
        assert_eq!(
            tool_summary("browser_type", &json!({"ref": "e3", "element": "email field", "text": "ada@example.com", "submit": true}), "/w"),
            "“ada@example.com” into email field, then Enter"
        );
        assert_eq!(tool_summary("browser_type", &json!({"ref": "e3", "text": ""}), "/w"), "Cleared e3");
        assert_eq!(tool_summary("browser_select", &json!({"ref": "e5", "option": "Pro"}), "/w"), "Pro in e5");
        assert_eq!(tool_summary("browser_screenshot", &json!({"full_page": true}), "/w"), "Whole page");
        assert_eq!(tool_summary("browser_screenshot", &json!({"before": "Checkout", "full_page": true}), "/w"), "Checkout, before");
        assert_eq!(
            tool_summary("browser_upload", &json!({"ref": "e7", "element": "photo field", "files": ["/w/tests/cat.png", "dog.png"]}), "/w"),
            "tests/cat.png, dog.png into photo field"
        );
        assert_eq!(tool_summary("browser_size", &json!({"size": "phone"}), "/w"), "phone");
        assert_eq!(tool_summary("browser_size", &json!({"size": "phone", "width": 320}), "/w"), "phone, 320 wide");
        assert_eq!(tool_summary("browser_snapshot", &json!({}), "/w"), "browser_snapshot");
        assert_eq!(tool_summary("task_start", &json!({"task": "Add search\nwith tests"}), "/w"), "Add search");
        assert_eq!(tool_summary("mcp__vixen__task_send", &json!({"id": "a1", "message": "Add a test too\nplease"}), "/w"), "Add a test too");
        assert_eq!(tool_summary("task_list", &json!({}), "/w"), "Tasks it started");
        assert_eq!(tool_summary("conversation_search", &json!({"query": "billing migration"}), "/w"), "billing migration");
    }

    #[test]
    fn writes_stdin_messages_in_the_stream_json_format() {
        let message: Value = serde_json::from_str(&user_message(&"Fix the mail filter".to_string().into(), "message-1")).unwrap();
        assert_eq!(message["type"], "user");
        assert_eq!(message["uuid"], "message-1");
        assert_eq!(message["message"]["content"], "Fix the mail filter");

        let allow: Value = serde_json::from_str(&permission_response("req-1", true, &json!({"command": "ls"}))).unwrap();
        assert_eq!(allow["response"]["request_id"], "req-1");
        assert_eq!(allow["response"]["response"]["behavior"], "allow");
        assert_eq!(allow["response"]["response"]["updatedInput"]["command"], "ls");

        let deny: Value = serde_json::from_str(&permission_response("req-2", false, &json!({}))).unwrap();
        assert_eq!(deny["response"]["response"]["behavior"], "deny");

        let interrupt: Value = serde_json::from_str(&interrupt_request("int-1", true)).unwrap();
        assert_eq!(interrupt["request"], json!({ "subtype": "interrupt", "cancel_queued": true }));
        let paused: Value = serde_json::from_str(&interrupt_request("int-2", false)).unwrap();
        assert_eq!(paused["request"], json!({ "subtype": "interrupt" }));
    }

    #[test]
    fn approving_a_plan_gives_claude_code_the_plan_back_and_its_new_mode() {
        let approval: Value = serde_json::from_str(&plan_approval("req-1", &json!({ "plan": "1. Edited" }), "acceptEdits")).unwrap();
        assert_eq!(approval["response"]["request_id"], "req-1");
        assert_eq!(approval["response"]["response"]["behavior"], "allow");
        assert_eq!(approval["response"]["response"]["updatedInput"]["plan"], "1. Edited", "Claude Code stays in plan mode without it");
        assert_eq!(approval["response"]["response"]["updatedPermissions"][0], json!({ "type": "setMode", "mode": "acceptEdits", "destination": "session" }));
        let switch: Value = serde_json::from_str(&permission_mode_request("mode-1", "acceptEdits")).unwrap();
        assert_eq!(switch["type"], "control_request");
        assert_eq!(switch["request"], json!({ "subtype": "set_permission_mode", "mode": "acceptEdits" }));
    }

    const PLAN: &str = r#"{"type":"control_request","request_id":"req-7","request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","input":{"plan":"1. Add shout()"}}}"#;

    #[test]
    fn a_plan_is_answered_once_and_keeps_the_answer_and_the_plan_as_approved() {
        let mut transcript = Transcript::default();
        transcript.apply(&parse_line(PLAN)[0], "/w");
        assert!(transcript.pending_plan("req-7").is_some());
        assert_eq!(transcript.pending_permissions(), 1, "it waits for the user like any request");

        let approved = PlanReview::Approved { mode: "acceptEdits".into(), edited: true };
        assert_eq!(transcript.review_plan("req-7", approved.clone(), json!({ "plan": "1. Add shout() and test it" })), Some(0));
        assert!(transcript.review_plan("req-7", PlanReview::Revised { feedback: "x".into() }, json!({})).is_none(), "an answer is final");
        let Entry::Permission { decision, review, input, .. } = &transcript.entries[0] else { panic!() };
        assert_eq!((*decision, review.as_ref(), plan_of(input)), (Some(true), Some(&approved), "1. Add shout() and test it"));

        let mut ordinary = Transcript::default();
        ordinary.apply(&parse_line(PERMISSION)[0], "/w");
        assert!(ordinary.pending_plan("req-1").is_none(), "only a plan is reviewed as one");
    }

    #[test]
    fn a_reviewed_plan_survives_a_restart_and_older_permission_cards_still_load() {
        let mut transcript = Transcript::default();
        transcript.apply(&parse_line(PLAN)[0], "/w");
        transcript.review_plan("req-7", PlanReview::Revised { feedback: "Use a table.".into() }, json!({ "plan": "1. Add shout()" }));
        let saved = serde_json::to_string(&transcript).unwrap();
        assert!(saved.contains(r#""review":{"answer":"revised","feedback":"Use a table."}"#), "{saved}");
        let loaded: Transcript = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.entries, transcript.entries);

        // Written by Vixen 0.0.2, before plans.
        let older = r#"{"entries":[{"kind":"permission","request_id":"req-1","tool_name":"Bash","summary":"ls","input":{"command":"ls"},"decision":true}]}"#;
        let loaded: Transcript = serde_json::from_str(older).unwrap();
        assert!(matches!(&loaded.entries[0], Entry::Permission { review: None, decision: Some(true), .. }));
        assert!(!serde_json::to_string(&loaded).unwrap().contains("review"), "a card that isn't a plan saves as before");
    }
}

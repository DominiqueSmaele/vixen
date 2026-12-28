//! The three request formats Vixen's engine speaks: Anthropic Messages, OpenAI Chat
//! Completions (which most providers copy) and Google Gemini. Each turns the same
//! conversation into a request body and a reply back into text and tool calls.

use super::tools::Spec;
use super::{Call, Item, ToolOutput};
use crate::agents::stream::Tokens;
use crate::providers::{Api, Endpoint};
use serde_json::{Value, json};

/// What one request needs besides the conversation.
pub struct Ask<'a> {
    pub endpoint: &'a Endpoint,
    pub model: &'a str,
    pub system: &'a str,
    /// One of Claude Code's levels: low, medium, high, xhigh, max.
    pub effort: Option<&'a str>,
    /// Settings a provider may refuse (effort, caching): dropped after a refusal.
    pub extras: bool,
    /// Only Anthropic's API needs a cap; the others default to the model's own.
    pub max_tokens: u32,
    /// The tools to offer; none for a summary.
    pub tools: &'a [Spec],
    /// Offer the provider's own web search (Anthropic's API only).
    pub native_search: bool,
}

#[derive(Debug, PartialEq)]
pub enum Stop {
    /// The model answered and wants nothing run.
    Done,
    /// The model wants its tool calls run.
    Tools,
    /// The reply hit the length limit.
    Length,
    /// The provider declined, with its reason.
    Refused(String),
    /// The provider paused a long server-side step (its own web search); ask again to go on.
    Pause,
}

#[derive(Debug)]
pub struct Reply {
    /// The assistant message as the provider sent it, replayed unchanged next time
    /// (thinking blocks and signatures included).
    pub raw: Value,
    pub text: String,
    pub calls: Vec<Call>,
    pub stop: Stop,
    /// The tokens the request used, as the provider counted them; zeros if it didn't say.
    pub usage: Tokens,
    /// What the request cost in US dollars, when the provider says (OpenRouter does).
    pub cost: Option<f64>,
    /// The model that answered, when the provider names it.
    pub model: Option<String>,
}

/// The URL, extra headers and body of a request.
pub fn request(ask: &Ask, history: &[Item]) -> (String, Vec<(String, String)>, Value) {
    match ask.endpoint.api {
        Api::Anthropic => anthropic_request(ask, history),
        Api::Google => google_request(ask, history),
        Api::OpenAi | Api::ClaudeCode | Api::Codex | Api::GeminiCli => openai_request(ask, history),
    }
}

pub fn parse(api: Api, body: &Value) -> Result<Reply, String> {
    match api {
        Api::Anthropic => anthropic_reply(body),
        Api::Google => Ok(google_reply(body)),
        Api::OpenAi | Api::ClaudeCode | Api::Codex | Api::GeminiCli => openai_reply(body),
    }
}

/// Whether a reply `from` a provider goes back to that same one, which takes it as it came. Any
/// other gets it written anew: it may refuse another's signed thinking, or fields it doesn't know.
fn is_from(from: Option<&str>, ask: &Ask) -> bool {
    from.is_none_or(|from| from == ask.endpoint.url)
}

/// Add a message, merging it into the previous one if that has the same role: Anthropic
/// and Gemini want user and assistant turns to alternate.
fn push(messages: &mut Vec<Value>, role: &str, key: &str, parts: Vec<Value>) {
    if parts.is_empty() {
        return;
    }
    if let Some(last) = messages.last_mut()
        && last["role"] == role
        && let Some(existing) = last[key].as_array_mut()
    {
        existing.extend(parts);
        return;
    }
    messages.push(json!({ "role": role, key: parts }));
}

// ---- Anthropic ------------------------------------------------------------------------

fn anthropic_request(ask: &Ask, history: &[Item]) -> (String, Vec<(String, String)>, Value) {
    let mut messages = Vec::new();
    for item in history {
        match item {
            Item::User { text } => push(&mut messages, "user", "content", vec![json!({ "type": "text", "text": text })]),
            Item::Image { attachment } => {
                let blocks = attachment.data().map(|(media_type, data)| json!({ "type": "image", "source": { "type": "base64", "media_type": media_type, "data": data } }));
                push(&mut messages, "user", "content", blocks.into_iter().collect());
            }
            Item::Assistant { api: Api::Anthropic, from, raw, .. } if raw.is_array() && is_from(from.as_deref(), ask) => {
                push(&mut messages, "assistant", "content", raw.as_array().cloned().unwrap_or_default());
            }
            Item::Assistant { text, calls, .. } => {
                let mut blocks = Vec::new();
                if !text.is_empty() {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
                blocks.extend(calls.iter().map(|call| json!({ "type": "tool_use", "id": call.id, "name": call.name, "input": call.input })));
                push(&mut messages, "assistant", "content", blocks);
            }
            Item::Results { outputs } => push(
                &mut messages,
                "user",
                "content",
                outputs.iter().map(|out| json!({ "type": "tool_result", "tool_use_id": out.id, "content": out.output, "is_error": out.is_error })).collect(),
            ),
        }
    }
    let mut tools: Vec<Value> = ask.tools.iter().map(|tool| json!({ "name": tool.name, "description": tool.description, "input_schema": tool.schema })).collect();
    if ask.native_search && !ask.tools.is_empty() {
        tools.push(json!({ "type": anthropic_search_tool(ask.model), "name": "web_search", "max_uses": 5 }));
    }
    let mut body = json!({
        "model": ask.model,
        "max_tokens": ask.max_tokens,
        "system": ask.system,
        "messages": messages,
        "stream": true,
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    let mut headers = Vec::new();
    if ask.extras {
        if let Some(effort) = ask.effort {
            body["output_config"] = json!({ "effort": effort });
        }
        if ask.endpoint.kind == "anthropic" {
            // The conversation only grows, so caching it makes each step much cheaper.
            body["cache_control"] = json!({ "type": "ephemeral" });
            // When a model declines, let Anthropic retry on one that can answer.
            body["fallbacks"] = json!("default");
            headers.push(("anthropic-beta".to_string(), "server-side-fallback-2026-07-01".to_string()));
        }
    }
    (ask.endpoint.url.clone(), headers, body)
}

/// Anthropic's web search: the newer version needs Claude 4.6 or later.
fn anthropic_search_tool(model: &str) -> &'static str {
    let older = ["claude-3", "-4-0", "-4-1", "-4-5", "-4-2025", "opus-4-2", "sonnet-4-2"];
    if older.iter().any(|marker| model.contains(marker)) { "web_search_20250305" } else { "web_search_20260318" }
}

fn anthropic_reply(body: &Value) -> Result<Reply, String> {
    let content = body["content"].as_array().ok_or("The provider's answer had no content.")?;
    let mut texts = Vec::new();
    let mut calls = Vec::new();
    for block in content {
        match block["type"].as_str() {
            Some("text") => texts.push(block["text"].as_str().unwrap_or_default().to_string()),
            Some("tool_use") => calls.push(Call {
                id: block["id"].as_str().unwrap_or_default().to_string(),
                name: block["name"].as_str().unwrap_or_default().to_string(),
                input: block["input"].clone(),
            }),
            _ => {}
        }
    }
    let stop = match body["stop_reason"].as_str() {
        Some("refusal") => Stop::Refused(body["stop_details"]["explanation"].as_str().unwrap_or("The model declined to continue.").to_string()),
        Some("pause_turn") if calls.is_empty() => Stop::Pause,
        // The second when the reply filled up the model's context window.
        Some("max_tokens" | "model_context_window_exceeded") if calls.is_empty() => Stop::Length,
        _ if !calls.is_empty() => Stop::Tools,
        _ => Stop::Done,
    };
    Ok(Reply {
        raw: Value::Array(content.clone()),
        text: join(texts),
        calls,
        stop,
        usage: Tokens::from_anthropic(&body["usage"]),
        cost: None,
        model: body["model"].as_str().map(str::to_string),
    })
}

// ---- OpenAI Chat Completions -------------------------------------------------------------

fn openai_request(ask: &Ask, history: &[Item]) -> (String, Vec<(String, String)>, Value) {
    let mut messages = vec![json!({ "role": "system", "content": ask.system })];
    for item in history {
        match item {
            Item::User { text } => messages.push(json!({ "role": "user", "content": text })),
            Item::Image { attachment } => {
                if let Some((media_type, data)) = attachment.data() {
                    let url = format!("data:{media_type};base64,{data}");
                    messages.push(json!({ "role": "user", "content": [{ "type": "image_url", "image_url": { "url": url } }] }));
                }
            }
            Item::Assistant { api: Api::OpenAi, from, raw, .. } if raw.is_object() && is_from(from.as_deref(), ask) => messages.push(raw.clone()),
            Item::Assistant { text, calls, .. } => messages.push(openai_message(text, calls)),
            Item::Results { outputs } => {
                messages.extend(outputs.iter().map(|out| json!({ "role": "tool", "tool_call_id": out.id, "content": out.output })));
            }
        }
    }
    let tools: Vec<Value> =
        ask.tools.iter().map(|tool| json!({ "type": "function", "function": { "name": tool.name, "description": tool.description, "parameters": tool.schema } })).collect();
    let mut body = json!({ "model": ask.model, "messages": messages, "stream": true });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    if ask.extras {
        // Token counts come in a last chunk, but only when asked for.
        body["stream_options"] = json!({ "include_usage": true });
    }
    if ask.endpoint.kind == "openrouter" {
        // Ask OpenRouter to report what each request cost.
        body["usage"] = json!({ "include": true });
    }
    if let (true, Some(effort)) = (ask.extras, ask.effort) {
        // OpenAI's reasoning levels stop at high.
        let level = match effort {
            "low" => "low",
            "medium" => "medium",
            _ => "high",
        };
        if ask.endpoint.kind == "openrouter" {
            body["reasoning"] = json!({ "effort": level });
        } else {
            body["reasoning_effort"] = json!(level);
        }
    }
    (ask.endpoint.url.clone(), Vec::new(), body)
}

fn openai_message(text: &str, calls: &[Call]) -> Value {
    let mut message = json!({ "role": "assistant", "content": text });
    if !calls.is_empty() {
        message["tool_calls"] =
            calls.iter().map(|call| json!({ "id": call.id, "type": "function", "function": { "name": call.name, "arguments": call.input.to_string() } })).collect();
    }
    message
}

fn openai_reply(body: &Value) -> Result<Reply, String> {
    let choice = body["choices"].get(0).ok_or("The provider's answer had no reply.")?;
    let message = &choice["message"];
    let text = match &message["content"] {
        Value::String(text) => text.clone(),
        // Some providers send content as parts.
        Value::Array(parts) => join(parts.iter().filter_map(|part| part["text"].as_str().map(str::to_string)).collect()),
        _ => String::new(),
    };
    let calls: Vec<Call> = message["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, call)| {
            let arguments = call["function"]["arguments"].as_str().unwrap_or_default();
            let input = if arguments.trim().is_empty() {
                json!({})
            } else {
                // Badly formed arguments come back to the model as an error from the tool.
                serde_json::from_str(arguments).unwrap_or_else(|_| json!({ "unparsed_arguments": arguments }))
            };
            Call {
                id: call["id"].as_str().map(str::to_string).unwrap_or_else(|| format!("call_{index}")),
                name: call["function"]["name"].as_str().unwrap_or_default().to_string(),
                input,
            }
        })
        .collect();

    // Replay only what the conversation needs; reasoning fields some providers require back.
    let mut raw = openai_message(&text, &calls);
    for key in ["reasoning_content", "reasoning_details"] {
        if !message[key].is_null() {
            raw[key] = message[key].clone();
        }
    }
    let stop = match choice["finish_reason"].as_str() {
        Some("content_filter") => Stop::Refused("The provider's content filter stopped the reply.".into()),
        Some("length") if calls.is_empty() => Stop::Length,
        _ if !calls.is_empty() => Stop::Tools,
        _ => Stop::Done,
    };
    // prompt_tokens includes the cached part.
    let usage = &body["usage"];
    let prompt = usage["prompt_tokens"].as_u64().unwrap_or(0);
    let cached = usage["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0).min(prompt);
    let tokens = Tokens { input: prompt - cached, cache_read: cached, cache_write: 0, output: usage["completion_tokens"].as_u64().unwrap_or(0) };
    Ok(Reply { raw, text, calls, stop, usage: tokens, cost: usage["cost"].as_f64(), model: body["model"].as_str().map(str::to_string) })
}

// ---- Google Gemini -----------------------------------------------------------------------

/// Gemini wants a signature on every function call it made; calls made by another
/// provider (after a fallback) carry the documented placeholder instead.
const NO_SIGNATURE: &str = "skip_thought_signature_validator";
/// Prefix for call ids Vixen makes up, since Gemini doesn't always send one.
const OWN_ID: &str = "vixen_";

fn google_request(ask: &Ask, history: &[Item]) -> (String, Vec<(String, String)>, Value) {
    let mut contents = Vec::new();
    for item in history {
        match item {
            Item::User { text } => push(&mut contents, "user", "parts", vec![json!({ "text": text })]),
            Item::Image { attachment } => {
                let parts = attachment.data().map(|(media_type, data)| json!({ "inline_data": { "mime_type": media_type, "data": data } }));
                push(&mut contents, "user", "parts", parts.into_iter().collect());
            }
            Item::Assistant { api: Api::Google, raw, .. } if raw["parts"].is_array() => push(&mut contents, "model", "parts", raw["parts"].as_array().cloned().unwrap_or_default()),
            Item::Assistant { text, calls, .. } => {
                let mut parts = Vec::new();
                if !text.is_empty() {
                    parts.push(json!({ "text": text }));
                }
                parts.extend(calls.iter().map(|call| json!({ "functionCall": { "name": call.name, "args": call.input }, "thoughtSignature": NO_SIGNATURE })));
                push(&mut contents, "model", "parts", parts);
            }
            Item::Results { outputs } => push(&mut contents, "user", "parts", outputs.iter().map(google_result).collect()),
        }
    }
    let declarations: Vec<Value> = ask.tools.iter().map(|tool| json!({ "name": tool.name, "description": tool.description, "parameters": tool.schema })).collect();
    let mut body = json!({
        "systemInstruction": { "parts": [{ "text": ask.system }] },
        "contents": contents,
    });
    if !declarations.is_empty() {
        body["tools"] = json!([{ "functionDeclarations": declarations }]);
    }
    let model = ask.model.trim_start_matches("models/");
    if let (true, Some(effort)) = (ask.extras, ask.effort) {
        // Gemini 2.x thinks in token budgets, later models in levels.
        let thinking = if model.starts_with("gemini-2") {
            let budget = match effort {
                "low" => 1024,
                "medium" => 8192,
                _ => 24576,
            };
            json!({ "thinkingBudget": budget })
        } else {
            json!({ "thinkingLevel": if effort == "low" { "low" } else { "high" } })
        };
        body["generationConfig"] = json!({ "thinkingConfig": thinking });
    }
    (format!("{}/models/{model}:streamGenerateContent?alt=sse", ask.endpoint.url), Vec::new(), body)
}

fn google_result(out: &ToolOutput) -> Value {
    let key = if out.is_error { "error" } else { "output" };
    let mut response = json!({ "name": out.name, "response": { key: out.output } });
    if !out.id.starts_with(OWN_ID) {
        response["id"] = json!(out.id);
    }
    json!({ "functionResponse": response })
}

fn google_reply(body: &Value) -> Reply {
    let Some(candidate) = body["candidates"].get(0) else {
        let reason = body["promptFeedback"]["blockReason"].as_str().unwrap_or("no reply");
        return Reply {
            raw: json!({ "role": "model", "parts": [] }),
            text: String::new(),
            calls: Vec::new(),
            stop: Stop::Refused(format!("Gemini blocked the request ({reason}).")),
            usage: Tokens::default(),
            cost: None,
            model: None,
        };
    };
    let content = &candidate["content"];
    let mut texts = Vec::new();
    let mut calls = Vec::new();
    for (index, part) in content["parts"].as_array().into_iter().flatten().enumerate() {
        if let Some(call) = part.get("functionCall") {
            calls.push(Call {
                id: call["id"].as_str().map(str::to_string).unwrap_or_else(|| format!("{OWN_ID}{index}")),
                name: call["name"].as_str().unwrap_or_default().to_string(),
                input: if call["args"].is_object() { call["args"].clone() } else { json!({}) },
            });
        } else if let (Some(text), false) = (part["text"].as_str(), part["thought"].as_bool().unwrap_or(false)) {
            texts.push(text.to_string());
        }
    }
    let raw = if content["parts"].is_array() { json!({ "role": "model", "parts": content["parts"] }) } else { json!({ "role": "model", "parts": [] }) };
    let stop = match candidate["finishReason"].as_str() {
        Some("SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII") => Stop::Refused("Gemini stopped the reply for safety reasons.".into()),
        Some("MAX_TOKENS") if calls.is_empty() => Stop::Length,
        _ if !calls.is_empty() => Stop::Tools,
        _ => Stop::Done,
    };
    // promptTokenCount includes the cached part; thinking is billed as output.
    let usage = &body["usageMetadata"];
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    let cached = count("cachedContentTokenCount").min(count("promptTokenCount"));
    let tokens = Tokens { input: count("promptTokenCount") - cached, cache_read: cached, cache_write: 0, output: count("candidatesTokenCount") + count("thoughtsTokenCount") };
    Reply { raw, text: join(texts), calls, stop, usage: tokens, cost: None, model: body["modelVersion"].as_str().map(str::to_string) }
}

/// What the model thought before it answered, from a reply's `raw` message in `api`'s format.
/// Empty when it thought but the provider kept the thought hidden; None when it didn't think.
pub fn thinking(api: Api, raw: &Value) -> Option<String> {
    let thoughts: Vec<String> = match api {
        Api::Anthropic => raw
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| match block["type"].as_str() {
                Some("thinking") => Some(block["thinking"].as_str().unwrap_or_default().to_string()),
                Some("redacted_thinking") => Some(String::new()),
                _ => None,
            })
            .collect(),
        Api::Google => raw["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["thought"].as_bool().unwrap_or(false))
            .map(|part| part["text"].as_str().unwrap_or_default().to_string())
            .collect(),
        Api::OpenAi | Api::ClaudeCode | Api::Codex | Api::GeminiCli => match raw["reasoning_content"].as_str().filter(|text| !text.trim().is_empty()) {
            Some(text) => vec![text.to_string()],
            None => raw["reasoning_details"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|detail| detail["text"].as_str().or_else(|| detail["summary"].as_str()).unwrap_or_default().to_string())
                .collect(),
        },
    };
    (!thoughts.is_empty()).then(|| join(thoughts))
}

fn join(texts: Vec<String>) -> String {
    texts.into_iter().map(|text| text.trim().to_string()).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// Unused keys a provider may add to a body are fine; this keeps tests honest about ours.
#[cfg(test)]
fn keys(value: &Value) -> Vec<String> {
    value.as_object().map(serde_json::Map::keys).into_iter().flatten().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    static ALL: std::sync::LazyLock<Vec<Spec>> = std::sync::LazyLock::new(|| super::super::tools::TOOLS.iter().map(super::super::tools::Tool::spec).collect());

    fn endpoint(api: Api, kind: &'static str, url: &str) -> Endpoint {
        Endpoint { api, kind, name: kind.into(), url: url.into(), headers: Vec::new(), models: Vec::new(), windows: std::collections::HashMap::new() }
    }

    fn ask<'a>(endpoint: &'a Endpoint, effort: Option<&'a str>) -> Ask<'a> {
        Ask { endpoint, model: "m", system: "Be good.", effort, extras: true, max_tokens: 16000, tools: &ALL, native_search: false }
    }

    fn conversation(api: Api, raw: Value) -> Vec<Item> {
        vec![
            Item::User { text: "Fix it".into() },
            Item::Assistant { from: None, api, raw, text: "Looking".into(), calls: vec![Call { id: "c1".into(), name: "Read".into(), input: json!({"file_path": "a.rs"}) }] },
            Item::Results { outputs: vec![ToolOutput { id: "c1".into(), name: "Read".into(), output: "fn a() {}".into(), is_error: false }] },
            Item::User { text: "Also b".into() },
        ]
    }

    #[test]
    fn an_attached_image_goes_to_each_provider_in_its_own_format_with_the_text() {
        let path = std::env::temp_dir().join(format!("vixen-wire-{}.png", std::process::id()));
        std::fs::write(&path, b"png!").unwrap();
        let attachment = crate::engine::Attachment::from_path(&path).unwrap();
        let history = vec![Item::Image { attachment: attachment.clone() }, Item::User { text: "What's wrong here?".into() }];

        let anthropic = endpoint(Api::Anthropic, "anthropic", "https://api.anthropic.com/v1/messages");
        let (_, _, body) = request(&ask(&anthropic, None), &history);
        assert_eq!(body["messages"].as_array().unwrap().len(), 1, "image and text are one message");
        assert_eq!(body["messages"][0]["content"][0], json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "cG5nIQ=="}}));
        assert_eq!(body["messages"][0]["content"][1]["text"], "What's wrong here?");

        let openai = endpoint(Api::OpenAi, "openai", "https://api.openai.com/v1/chat/completions");
        let (_, _, body) = request(&ask(&openai, None), &history);
        assert_eq!(body["messages"][1]["content"][0]["image_url"]["url"], "data:image/png;base64,cG5nIQ==");

        let google = endpoint(Api::Google, "google", "https://generativelanguage.googleapis.com/v1beta/models");
        let (_, _, body) = request(&ask(&google, None), &history);
        assert_eq!(body["contents"][0]["parts"][0]["inline_data"]["data"], "cG5nIQ==");
        assert_eq!(body["contents"][0]["parts"][1]["text"], "What's wrong here?");

        std::fs::remove_file(&path).unwrap();
        let (_, _, body) = request(&ask(&anthropic, None), &history);
        assert_eq!(body["messages"][0]["content"].as_array().unwrap().len(), 1, "a deleted image is left out");
        assert_eq!(attachment.media_type, "image/png");
    }

    #[test]
    fn a_screenshot_a_tool_took_follows_its_answer_on_the_users_side() {
        let path = std::env::temp_dir().join(format!("vixen-wire-shot-{}.jpg", std::process::id()));
        std::fs::write(&path, b"jpg!").unwrap();
        let attachment = crate::engine::Attachment::from_path(&path).unwrap();
        let call = Call { id: "c1".into(), name: "browser_screenshot".into(), input: json!({}) };
        let results = Item::Results { outputs: vec![ToolOutput { id: "c1".into(), name: "browser_screenshot".into(), output: "The screenshot follows.".into(), is_error: false }] };
        let history = |api: Api, raw: Value| {
            vec![
                Item::User { text: "Check the page".into() },
                Item::Assistant { from: None, api, raw, text: String::new(), calls: vec![call.clone()] },
                results.clone(),
                Item::Image { attachment: attachment.clone() },
            ]
        };

        let anthropic = endpoint(Api::Anthropic, "anthropic", "https://api.anthropic.com/v1/messages");
        let raw = json!({"role": "assistant", "content": [{"type": "tool_use", "id": "c1", "name": "browser_screenshot", "input": {}}]});
        let (_, _, body) = request(&ask(&anthropic, None), &history(Api::Anthropic, raw));
        let last = &body["messages"][2];
        assert_eq!(body["messages"].as_array().unwrap().len(), 3, "the answer and the picture are one user turn");
        assert_eq!(last["content"][0]["type"], "tool_result");
        assert_eq!(last["content"][1]["source"]["media_type"], "image/jpeg");

        let openai = endpoint(Api::OpenAi, "openai", "https://api.openai.com/v1/chat/completions");
        let raw = json!({"role": "assistant", "content": null, "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "browser_screenshot", "arguments": "{}"}}]});
        let (_, _, body) = request(&ask(&openai, None), &history(Api::OpenAi, raw));
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[messages.len() - 2]["role"], "tool");
        assert_eq!(messages[messages.len() - 1]["role"], "user");
        assert_eq!(messages[messages.len() - 1]["content"][0]["image_url"]["url"], "data:image/jpeg;base64,anBnIQ==");

        let google = endpoint(Api::Google, "google", "https://generativelanguage.googleapis.com/v1beta/models");
        let raw = json!({"role": "model", "parts": [{"functionCall": {"name": "browser_screenshot", "args": {}}}]});
        let (_, _, body) = request(&ask(&google, None), &history(Api::Google, raw));
        let contents = body["contents"].as_array().unwrap();
        let parts = contents[contents.len() - 1]["parts"].as_array().unwrap();
        assert!(parts[0].get("functionResponse").is_some() || parts[0].get("function_response").is_some(), "{parts:?}");
        assert_eq!(parts[1]["inline_data"]["data"], "anBnIQ==");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn finds_what_the_model_thought_or_that_it_kept_it_hidden() {
        let signed = json!([{"type": "thinking", "thinking": "", "signature": "sig"}, {"type": "text", "text": "Hi"}]);
        assert_eq!(thinking(Api::Anthropic, &signed).as_deref(), Some(""), "a hidden thought still counts");
        assert_eq!(thinking(Api::Anthropic, &json!([{"type": "redacted_thinking", "data": "x"}])).as_deref(), Some(""));
        assert_eq!(thinking(Api::Anthropic, &json!([{"type": "text", "text": "Hi"}])), None);
        assert_eq!(thinking(Api::OpenAi, &json!({"role": "assistant", "content": "Hi", "reasoning_content": ""})), None, "an empty field isn't a thought");
        assert_eq!(thinking(Api::OpenAi, &json!({"reasoning_details": [{"type": "reasoning.encrypted", "data": "x"}]})).as_deref(), Some(""));
        assert_eq!(thinking(Api::OpenAi, &json!({"reasoning_details": [{"type": "reasoning.summary", "summary": "Plan"}]})).as_deref(), Some("Plan"));
        assert_eq!(thinking(Api::Google, &json!({"role": "model", "parts": [{"text": "Hi"}]})), None);
    }

    #[test]
    fn anthropic_replays_thinking_unchanged_and_merges_user_turns() {
        let raw = json!([{"type": "thinking", "thinking": "", "signature": "sig"}, {"type": "text", "text": "Looking"}, {"type": "tool_use", "id": "c1", "name": "Read", "input": {"file_path": "a.rs"}}]);
        let end = endpoint(Api::Anthropic, "anthropic", "https://api.anthropic.com/v1/messages");
        let (url, headers, body) = request(&ask(&end, Some("xhigh")), &conversation(Api::Anthropic, raw.clone()));
        assert_eq!(url, "https://api.anthropic.com/v1/messages");
        assert_eq!(headers[0].0, "anthropic-beta");
        assert_eq!(body["output_config"]["effort"], "xhigh");
        assert_eq!(body["cache_control"]["type"], "ephemeral");
        assert_eq!(body["system"], "Be good.");
        assert!(body.get("thinking").is_none() && body.get("temperature").is_none());
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3, "the follow-up joins the tool results: {messages:?}");
        assert_eq!(messages[1]["content"], raw);
        assert_eq!(messages[2]["content"][0]["type"], "tool_result");
        assert_eq!(messages[2]["content"][1]["text"], "Also b");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");

        let plain = request(&Ask { extras: false, ..ask(&end, Some("high")) }, &conversation(Api::Anthropic, raw)).2;
        assert!(keys(&plain).iter().all(|key| ["model", "max_tokens", "system", "messages", "tools", "stream"].contains(&key.as_str())), "{:?}", keys(&plain));

        let gateway = endpoint(Api::Anthropic, "deepseek", "https://api.deepseek.com/anthropic/v1/messages");
        let (_, headers, body) = request(&ask(&gateway, None), &[]);
        assert!(headers.is_empty() && body.get("cache_control").is_none(), "Anthropic-only extras stay with Anthropic");
    }

    #[test]
    fn offers_anthropics_own_web_search_and_leaves_tools_out_of_summaries() {
        let end = endpoint(Api::Anthropic, "anthropic", "https://api.anthropic.com/v1/messages");
        let body = request(&Ask { native_search: true, model: "claude-opus-5-5", ..ask(&end, None) }, &[]).2;
        let last = body["tools"].as_array().unwrap().last().unwrap().clone();
        assert_eq!((last["type"].as_str(), last["name"].as_str()), (Some("web_search_20260318"), Some("web_search")));
        let older = request(&Ask { native_search: true, model: "claude-haiku-4-5", ..ask(&end, None) }, &[]).2;
        assert_eq!(older["tools"].as_array().unwrap().last().unwrap()["type"], "web_search_20250305");

        for api in [Api::Anthropic, Api::OpenAi, Api::Google] {
            let plain = endpoint(api, "x", "https://x");
            let body = request(&Ask { tools: &[], native_search: true, ..ask(&plain, None) }, &[]).2;
            assert!(body.get("tools").is_none(), "{api:?}: {body}");
        }
    }

    #[test]
    fn reads_how_big_each_request_was() {
        let anthropic = json!({"model": "claude-opus-5-5", "content": [{"type": "text", "text": "hi"}], "stop_reason": "end_turn", "usage": {"input_tokens": 10, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 5, "output_tokens": 3}});
        let reply = parse(Api::Anthropic, &anthropic).unwrap();
        assert_eq!(reply.usage, Tokens { input: 10, cache_read: 1000, cache_write: 5, output: 3 });
        assert_eq!((reply.usage.prompt(), reply.model.as_deref(), reply.cost), (1015, Some("claude-opus-5-5"), None));

        let openai = json!({"choices": [{"message": {"content": "hi"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 42, "completion_tokens": 8, "prompt_tokens_details": {"cached_tokens": 40}, "cost": 0.0012}});
        let reply = parse(Api::OpenAi, &openai).unwrap();
        assert_eq!(reply.usage, Tokens { input: 2, cache_read: 40, cache_write: 0, output: 8 });
        assert_eq!(reply.cost, Some(0.0012));

        let google = json!({"candidates": [{"content": {"parts": [{"text": "hi"}]}, "finishReason": "STOP"}], "usageMetadata": {"promptTokenCount": 7, "cachedContentTokenCount": 4, "candidatesTokenCount": 2, "thoughtsTokenCount": 5}});
        assert_eq!(parse(Api::Google, &google).unwrap().usage, Tokens { input: 3, cache_read: 4, cache_write: 0, output: 7 });
        let paused = json!({"content": [{"type": "server_tool_use", "id": "s", "name": "web_search", "input": {}}], "stop_reason": "pause_turn"});
        assert_eq!(parse(Api::Anthropic, &paused).unwrap().stop, Stop::Pause);
    }

    #[test]
    fn parses_anthropic_replies() {
        let body = json!({"content": [{"type": "thinking", "thinking": "hmm"}, {"type": "text", "text": "Let me look."}, {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}}], "stop_reason": "tool_use"});
        let reply = parse(Api::Anthropic, &body).unwrap();
        assert_eq!((reply.text.as_str(), reply.stop), ("Let me look.", Stop::Tools));
        assert_eq!(reply.calls[0].input["command"], "ls");
        assert_eq!(reply.raw.as_array().unwrap().len(), 3, "thinking is kept for the next request");

        let refused = parse(Api::Anthropic, &json!({"content": [], "stop_reason": "refusal", "stop_details": {"explanation": "Nope."}})).unwrap();
        assert_eq!(refused.stop, Stop::Refused("Nope.".into()));
    }

    #[test]
    fn openai_sends_tool_messages_and_reasoning_effort() {
        let end = endpoint(Api::OpenAi, "openai", "https://api.openai.com/v1/chat/completions");
        let raw = json!({"role": "assistant", "content": "Looking", "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "Read", "arguments": "{\"file_path\":\"a.rs\"}"}}]});
        let (_, _, body) = request(&ask(&end, Some("max")), &conversation(Api::OpenAi, raw.clone()));
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[0], json!({"role": "system", "content": "Be good."}));
        assert_eq!(messages[2], raw);
        assert_eq!(messages[3], json!({"role": "tool", "tool_call_id": "c1", "content": "fn a() {}"}));
        assert_eq!(messages[4]["content"], "Also b");
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["tools"][0]["function"]["name"], "Read");

        let router = endpoint(Api::OpenAi, "openrouter", "https://openrouter.ai/api/v1/chat/completions");
        let routed = request(&ask(&router, Some("low")), &[]).2;
        assert_eq!(routed["reasoning"]["effort"], "low");
        assert_eq!(routed["usage"]["include"], true);
        assert!(body.get("usage").is_none());
    }

    #[test]
    fn parses_openai_replies_keeping_reasoning_some_providers_need_back() {
        let body = json!({"choices": [{"message": {"role": "assistant", "content": null, "reasoning_content": "think", "refusal": null, "tool_calls": [
            {"id": "a", "type": "function", "function": {"name": "Write", "arguments": "{\"file_path\":\"x\",\"content\":\"y\"}"}},
            {"id": "b", "type": "function", "function": {"name": "Bash", "arguments": "{not json"}}
        ]}, "finish_reason": "tool_calls"}]});
        let reply = parse(Api::OpenAi, &body).unwrap();
        assert_eq!(reply.stop, Stop::Tools);
        assert_eq!(reply.calls[0].input["file_path"], "x");
        assert!(reply.calls[1].input["unparsed_arguments"].is_string());
        assert_eq!(reply.raw["reasoning_content"], "think");
        assert!(reply.raw.get("refusal").is_none(), "only fields the API takes back");
    }

    #[test]
    fn gemini_replays_signatures_and_answers_function_calls() {
        let end = endpoint(Api::Google, "google", "https://generativelanguage.googleapis.com/v1beta");
        let raw = json!({"role": "model", "parts": [{"text": "Looking"}, {"functionCall": {"name": "Read", "args": {"file_path": "a.rs"}}, "thoughtSignature": "abc"}]});
        let history = vec![
            Item::User { text: "Fix it".into() },
            Item::Assistant {
                from: None,
                api: Api::Google,
                raw: raw.clone(),
                text: "Looking".into(),
                calls: vec![Call { id: "vixen_1".into(), name: "Read".into(), input: json!({}) }],
            },
            Item::Results { outputs: vec![ToolOutput { id: "vixen_1".into(), name: "Read".into(), output: "boom".into(), is_error: true }] },
        ];
        let (url, _, body) = request(&Ask { model: "models/gemini-2.5-pro", ..ask(&end, Some("medium")) }, &history);
        assert_eq!(url, "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse");
        assert_eq!(body["contents"][1]["parts"], raw["parts"]);
        assert_eq!(body["contents"][2]["parts"][0], json!({"functionResponse": {"name": "Read", "response": {"error": "boom"}}}));
        assert_eq!(body["generationConfig"]["thinkingConfig"]["thinkingBudget"], 8192);
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "Be good.");

        let three = request(&Ask { model: "gemini-3-pro-preview", ..ask(&end, Some("high")) }, &[]).2;
        assert_eq!(three["generationConfig"]["thinkingConfig"]["thinkingLevel"], "high");

        // Calls another provider made get the placeholder signature.
        let moved = conversation(Api::OpenAi, json!({}));
        let body = request(&ask(&end, None), &moved).2;
        assert_eq!(body["contents"][1]["parts"][1]["thoughtSignature"], NO_SIGNATURE);
        assert!(body.get("generationConfig").is_none());
    }

    #[test]
    fn parses_gemini_replies() {
        let body = json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "plan", "thought": true}, {"text": "Done."}, {"functionCall": {"name": "Glob", "args": {"pattern": "*.rs"}}, "thoughtSignature": "s"}]}, "finishReason": "STOP"}]});
        let reply = parse(Api::Google, &body).unwrap();
        assert_eq!((reply.text.as_str(), reply.stop), ("Done.", Stop::Tools));
        assert_eq!(reply.calls[0].name, "Glob");
        assert!(reply.calls[0].id.starts_with(OWN_ID));
        assert_eq!(reply.raw["parts"][2]["thoughtSignature"], "s");

        let blocked = parse(Api::Google, &json!({"promptFeedback": {"blockReason": "SAFETY"}})).unwrap();
        assert!(matches!(blocked.stop, Stop::Refused(_)));
    }

    #[test]
    fn a_reply_goes_back_as_it_came_only_to_the_provider_it_is_from() {
        let raw = json!([{"type": "thinking", "thinking": "Hm.", "signature": "sig"}, {"type": "tool_use", "id": "c1", "name": "Read", "input": {"file_path": "a.rs"}}]);
        let mut history = conversation(Api::Anthropic, raw);
        let end = endpoint(Api::Anthropic, "anthropic", "https://api.anthropic.com/v1/messages");
        let sent = |history: &[Item]| request(&ask(&end, None), history).2["messages"][1]["content"].clone();
        for (from, thinks) in [(None, true), (Some("https://api.anthropic.com/v1/messages"), true), (Some("https://api.deepseek.com/anthropic/v1/messages"), false)] {
            if let Item::Assistant { from: known, .. } = &mut history[1] {
                *known = from.map(str::to_string);
            }
            let content = sent(&history).to_string();
            assert_eq!(content.contains("\"thinking\""), thinks, "{from:?}: {content}");
            assert!(content.contains("\"tool_use\"") && content.contains("c1"), "its call stays");
        }
    }
}

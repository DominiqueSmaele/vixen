//! Streamed replies. Each provider sends its answer as server-sent events; the assembler
//! puts them back together into the body the provider would have sent without streaming,
//! so `wire::parse` reads both the same way, and hands out the text as it arrives.

use crate::providers::Api;
use serde_json::{Map, Value, json};

/// One server-sent event.
#[derive(Debug, PartialEq)]
pub struct Event {
    pub name: String,
    pub data: String,
}

/// Splits a byte stream into events. Works on bytes, so a character split between two
/// chunks of the stream stays whole.
#[derive(Default)]
pub struct Parser {
    buffer: Vec<u8>,
}

impl Parser {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        self.buffer.extend(bytes.iter().filter(|byte| **byte != b'\r'));
        let mut events = Vec::new();
        while let Some(end) = self.buffer.windows(2).position(|pair| pair == b"\n\n") {
            let block: Vec<u8> = self.buffer.drain(..end + 2).collect();
            events.extend(parse_block(&block));
        }
        events
    }

    /// The last event, if the stream ended without a blank line after it.
    pub fn finish(&mut self) -> Option<Event> {
        let block = std::mem::take(&mut self.buffer);
        parse_block(&block)
    }
}

fn parse_block(block: &[u8]) -> Option<Event> {
    let text = String::from_utf8_lossy(block);
    let mut name = String::new();
    let mut data = Vec::new();
    for line in text.lines() {
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => name = value.to_string(),
            "data" => data.push(value),
            _ => {} // comments (": keep-alive"), ids and retry hints
        }
    }
    (!data.is_empty()).then(|| Event { name, data: data.join("\n") })
}

/// The stream broke off or reported an error.
#[derive(Debug, PartialEq)]
pub struct Broken {
    pub message: String,
    /// Asking again may well work (overloaded, connection dropped).
    pub retry: bool,
}

impl Broken {
    fn new(message: impl Into<String>, retry: bool) -> Self {
        Self { message: message.into(), retry }
    }
}

/// The most tool calls one streamed reply may number.
const MAX_TOOL_CALLS: usize = 256;

pub struct Assembler {
    api: Api,
    /// The reply so far, in the provider's non-streaming shape.
    body: Value,
    /// Tool inputs arrive as pieces of JSON text: Anthropic per block, OpenAI per call.
    pieces: Vec<String>,
    /// Text has been shown; the next text block starts a new paragraph.
    shown: bool,
    finished: bool,
    /// Thinking that arrived since `take_thinking` was last called.
    thinking: String,
}

impl Assembler {
    pub fn new(api: Api) -> Self {
        let body = match api {
            Api::Anthropic => json!({ "content": [] }),
            Api::Google => json!({}),
            Api::OpenAi | Api::ClaudeCode | Api::Codex | Api::GeminiCli => json!({ "message": { "role": "assistant", "content": null } }),
        };
        Self { api, body, pieces: Vec::new(), shown: false, finished: false, thinking: String::new() }
    }

    /// The model's thinking that arrived since the last call, to show as it's written.
    pub fn take_thinking(&mut self) -> String {
        std::mem::take(&mut self.thinking)
    }

    /// Take in one event; returns any text to show now.
    pub fn take(&mut self, event: &Event) -> Result<Option<String>, Broken> {
        if event.data.trim() == "[DONE]" {
            self.finished = true;
            return Ok(None);
        }
        let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
            return Ok(None);
        };
        let text = match self.api {
            Api::Anthropic => self.anthropic(&event.name, &data)?,
            Api::Google => self.google(&data)?,
            Api::OpenAi | Api::ClaudeCode | Api::Codex | Api::GeminiCli => self.openai(&data)?,
        };
        Ok(text.filter(|text| !text.is_empty()))
    }

    /// The whole reply, in the shape `wire::parse` reads.
    pub fn finish(mut self) -> Result<Value, Broken> {
        match self.api {
            Api::Anthropic if !self.finished => Err(Broken::new("The reply broke off before it finished.", true)),
            Api::Anthropic => Ok(self.body),
            Api::Google => {
                if self.body.get("candidates").is_none() && self.body.get("promptFeedback").is_none() {
                    return Err(Broken::new("The reply broke off before it started.", true));
                }
                // Neither an answer nor a call Vixen could run: asked again, it mostly goes right.
                let reason = self.body["candidates"][0]["finishReason"].as_str().unwrap_or_default();
                let calls = self.body["candidates"][0]["content"]["parts"].as_array().is_some_and(|parts| parts.iter().any(|part| part["functionCall"].is_object()));
                if !calls && matches!(reason, "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" | "TOO_MANY_TOOL_CALLS" | "MALFORMED_RESPONSE" | "OTHER") {
                    return Err(Broken::new(format!("Gemini stopped part-way ({reason})."), true));
                }
                // Gemini always says why it stopped: without that the connection closed part-way.
                if !calls && reason.is_empty() && !self.body["promptFeedback"]["blockReason"].is_string() {
                    return Err(Broken::new("The reply broke off before it finished.", true));
                }
                Ok(self.body)
            }
            Api::OpenAi | Api::ClaudeCode | Api::Codex | Api::GeminiCli => {
                if !self.finished && self.body.get("finish_reason").is_none() {
                    return Err(Broken::new("The reply broke off before it finished.", true));
                }
                let mut message = self.body["message"].take();
                let calls: Vec<Value> = message["tool_calls"].as_array().cloned().unwrap_or_default();
                if !calls.is_empty() {
                    let calls = calls
                        .into_iter()
                        .zip(&self.pieces)
                        // A number skipped in the stream leaves a slot no call came for.
                        .filter(|(call, _)| call["function"]["name"].as_str().is_some_and(|name| !name.is_empty()))
                        .map(|(mut call, arguments)| {
                            call["function"]["arguments"] = json!(arguments);
                            call
                        })
                        .collect();
                    message["tool_calls"] = Value::Array(calls);
                }
                let mut body = json!({ "choices": [{ "message": message, "finish_reason": self.body["finish_reason"] }] });
                for key in ["usage", "model"] {
                    if let Some(value) = self.body.get(key) {
                        body[key] = value.clone();
                    }
                }
                Ok(body)
            }
        }
    }

    // ---- Anthropic -----------------------------------------------------------------------

    fn anthropic(&mut self, name: &str, data: &Value) -> Result<Option<String>, Broken> {
        let kind = if name.is_empty() { data["type"].as_str().unwrap_or_default() } else { name };
        let index = data["index"].as_u64().and_then(|index| usize::try_from(index).ok()).unwrap_or(0);
        match kind {
            "message_start" => {
                self.body = data["message"].clone();
                self.body["content"] = json!([]);
            }
            "content_block_start" => {
                let mut block = data["content_block"].clone();
                if block["type"] == "text" {
                    block["text"] = json!("");
                }
                let content = self.body["content"].as_array_mut().ok_or_else(|| Broken::new("The reply was out of order.", true))?;
                while content.len() <= index {
                    content.push(Value::Null);
                }
                content[index] = block;
                while self.pieces.len() <= index {
                    self.pieces.push(String::new());
                }
                if data["content_block"]["type"] == "text" && self.shown {
                    return Ok(Some("\n\n".into()));
                }
            }
            "content_block_delta" => {
                let delta = &data["delta"];
                let Some(block) = self.body["content"].get_mut(index) else { return Ok(None) };
                match delta["type"].as_str() {
                    Some("text_delta") => {
                        let piece = delta["text"].as_str().unwrap_or_default();
                        append(block, "text", piece);
                        self.shown |= !piece.is_empty();
                        return Ok(Some(piece.to_string()));
                    }
                    Some("thinking_delta") => {
                        let piece = delta["thinking"].as_str().unwrap_or_default();
                        append(block, "thinking", piece);
                        self.thinking.push_str(piece);
                    }
                    Some("signature_delta") => block["signature"] = delta["signature"].clone(),
                    Some("citations_delta") => {
                        if !block["citations"].is_array() {
                            block["citations"] = json!([]);
                        }
                        if let Some(citations) = block["citations"].as_array_mut() {
                            citations.push(delta["citation"].clone());
                        }
                    }
                    Some("input_json_delta") => {
                        if let Some(piece) = self.pieces.get_mut(index) {
                            piece.push_str(delta["partial_json"].as_str().unwrap_or_default());
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let piece = self.pieces.get(index).cloned().unwrap_or_default();
                if let Some(block) = self.body["content"].get_mut(index)
                    && block.get("input").is_some()
                    && !piece.trim().is_empty()
                {
                    block["input"] = serde_json::from_str(&piece).unwrap_or_else(|_| json!({ "unparsed_arguments": piece }));
                }
            }
            "message_delta" => {
                if let Some(delta) = data["delta"].as_object() {
                    for (key, value) in delta {
                        if !value.is_null() {
                            self.body[key.as_str()] = value.clone();
                        }
                    }
                }
                if let Some(usage) = data["usage"].as_object() {
                    if !self.body["usage"].is_object() {
                        self.body["usage"] = json!({});
                    }
                    for (key, value) in usage {
                        if !value.is_null() {
                            self.body["usage"][key.as_str()] = value.clone();
                        }
                    }
                }
            }
            "message_stop" => self.finished = true,
            "error" => {
                let error = &data["error"];
                let retry = matches!(error["type"].as_str(), Some("overloaded_error" | "api_error" | "rate_limit_error"));
                return Err(Broken::new(error["message"].as_str().unwrap_or("The provider reported an error."), retry));
            }
            _ => {} // ping
        }
        Ok(None)
    }

    // ---- OpenAI ----------------------------------------------------------------------------

    fn openai(&mut self, data: &Value) -> Result<Option<String>, Broken> {
        if let Some(error) = data.get("error").filter(|error| !error.is_null()) {
            let message = error["message"].as_str().or(error.as_str()).unwrap_or("The provider reported an error.");
            // OpenRouter says so in the reply when the provider behind it dropped out.
            let code = error["code"].as_u64().or_else(|| error["code"].as_str().and_then(|code| code.parse().ok()));
            let passing = data["choices"][0]["finish_reason"] == "error" || code.is_some_and(|code| matches!(code, 408 | 429 | 500..=599));
            return Err(Broken::new(message, passing && !super::says_overflow(message)));
        }
        for key in ["usage", "model"] {
            if let Some(value) = data.get(key).filter(|value| !value.is_null()) {
                self.body[key] = value.clone();
            }
        }
        let Some(choice) = data["choices"].get(0) else { return Ok(None) };
        if let Some(reason) = choice["finish_reason"].as_str() {
            if reason == "error" {
                return Err(Broken::new("The provider stopped the reply with an error.", true));
            }
            self.body["finish_reason"] = json!(reason);
        }
        let delta = &choice["delta"];
        let message = &mut self.body["message"];
        if let Some(reasoning) = delta["reasoning_content"].as_str() {
            append(message, "reasoning_content", reasoning);
            self.thinking.push_str(reasoning);
        } else if let Some(details) = delta["reasoning_details"].as_array() {
            // OpenRouter sends both for some models; the details only for others.
            for detail in details {
                self.thinking.push_str(detail["text"].as_str().or_else(|| detail["summary"].as_str()).unwrap_or_default());
            }
        }
        if let Some(details) = delta["reasoning_details"].as_array() {
            merge_reasoning(message, details);
        }
        for call in delta["tool_calls"].as_array().into_iter().flatten() {
            let calls = message["tool_calls"].as_array().map_or(0, Vec::len);
            // Most providers number the calls; some send each one whole without a number.
            let index = match call["index"].as_u64() {
                Some(index) => usize::try_from(index).unwrap_or(usize::MAX),
                None if call["id"].is_string() => calls,
                None => calls.saturating_sub(1),
            };
            // A number far past any real reply would have Vixen make room for all the calls before it.
            if index >= MAX_TOOL_CALLS {
                return Err(Broken::new("The reply numbered its tool calls past what Vixen takes.", false));
            }
            if !message["tool_calls"].is_array() {
                message["tool_calls"] = json!([]);
            }
            let list = message["tool_calls"].as_array_mut().expect("just made");
            while list.len() <= index {
                list.push(json!({ "id": "", "type": "function", "function": { "name": "", "arguments": "" } }));
                self.pieces.push(String::new());
            }
            let slot = &mut list[index];
            if let Some(id) = call["id"].as_str().filter(|id| !id.is_empty()) {
                slot["id"] = json!(id);
            }
            if let Some(name) = call["function"]["name"].as_str().filter(|name| !name.is_empty())
                && slot["function"]["name"] == ""
            {
                slot["function"]["name"] = json!(name);
            }
            match &call["function"]["arguments"] {
                Value::String(piece) => self.pieces[index].push_str(piece),
                Value::Object(whole) => self.pieces[index] = Value::Object(whole.clone()).to_string(),
                _ => {}
            }
        }
        match delta["content"].as_str() {
            Some(piece) => {
                if message["content"].is_null() {
                    message["content"] = json!("");
                }
                append(message, "content", piece);
                Ok(Some(piece.to_string()))
            }
            None => Ok(None),
        }
    }

    // ---- Gemini ----------------------------------------------------------------------------

    fn google(&mut self, data: &Value) -> Result<Option<String>, Broken> {
        if let Some(error) = data.get("error") {
            let retry = matches!(error["code"].as_u64(), Some(429 | 500..=599));
            return Err(Broken::new(error["message"].as_str().unwrap_or("Gemini reported an error."), retry));
        }
        for key in ["usageMetadata", "modelVersion", "promptFeedback"] {
            if let Some(value) = data.get(key) {
                self.body[key] = value.clone();
            }
        }
        let Some(candidate) = data["candidates"].get(0) else { return Ok(None) };
        if !self.body["candidates"].is_array() {
            self.body["candidates"] = json!([{ "content": { "role": "model", "parts": [] } }]);
        }
        let merged = &mut self.body["candidates"][0];
        if let Some(reason) = candidate["finishReason"].as_str() {
            merged["finishReason"] = json!(reason);
        }
        let mut shown = String::new();
        for part in candidate["content"]["parts"].as_array().into_iter().flatten() {
            let parts = merged["content"]["parts"].as_array_mut().expect("made above");
            let thought = part["thought"].as_bool().unwrap_or(false);
            if let Some(text) = part["text"].as_str() {
                if thought {
                    self.thinking.push_str(text);
                } else {
                    shown.push_str(text);
                }
                // Text arrives in pieces; join a piece to the text before it, unless a
                // signature already closed that part.
                if let Some(last) =
                    parts.last_mut().filter(|last| last["text"].is_string() && last["thought"].as_bool().unwrap_or(false) == thought && last.get("thoughtSignature").is_none())
                {
                    append(last, "text", text);
                    if let Some(signature) = part.get("thoughtSignature") {
                        last["thoughtSignature"] = signature.clone();
                    }
                    continue;
                }
            }
            parts.push(part.clone());
        }
        Ok(Some(shown))
    }
}

/// Append a piece of text to a string field, making the field if needed.
fn append(object: &mut Value, key: &str, piece: &str) {
    let existing = object[key].as_str().unwrap_or_default();
    object[key] = json!(format!("{existing}{piece}"));
}

/// OpenRouter streams reasoning as numbered pieces; join the pieces of each.
fn merge_reasoning(message: &mut Value, details: &[Value]) {
    if !message["reasoning_details"].is_array() {
        message["reasoning_details"] = json!([]);
    }
    let list = message["reasoning_details"].as_array_mut().expect("just made");
    for detail in details {
        let same = list.last().is_some_and(|last| last["index"] == detail["index"] && last["type"] == detail["type"] && !detail["index"].is_null());
        if !same {
            list.push(detail.clone());
            continue;
        }
        let last = list.last_mut().expect("checked");
        let fields: Map<String, Value> = detail.as_object().cloned().unwrap_or_default();
        for (key, value) in fields {
            match (key.as_str(), &value) {
                ("text" | "summary" | "data", Value::String(piece)) => append(last, &key, piece),
                (_, Value::Null) => {}
                _ => last[key.as_str()] = value,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::stream::Tokens;
    use crate::engine::wire::{Stop, parse};

    /// The whole reply, the text shown as it came, and the thinking shown as it came.
    fn assemble(api: Api, stream: &str) -> (Value, String, String) {
        let mut parser = Parser::default();
        let mut assembler = Assembler::new(api);
        let (mut shown, mut thinking) = (String::new(), String::new());
        // Feed in small pieces, as a network would.
        for chunk in stream.as_bytes().chunks(7) {
            for event in parser.feed(chunk) {
                if let Some(text) = assembler.take(&event).unwrap() {
                    shown.push_str(&text);
                }
                thinking.push_str(&assembler.take_thinking());
            }
        }
        if let Some(event) = parser.finish()
            && let Some(text) = assembler.take(&event).unwrap()
        {
            shown.push_str(&text);
        }
        (assembler.finish().unwrap(), shown, thinking)
    }

    #[test]
    fn splits_events_across_chunks_and_skips_comments() {
        let mut parser = Parser::default();
        assert!(parser.feed(b": keep-alive\r\n\r\nevent: ping\r\nda").is_empty());
        let events = parser.feed("ta: {\"x\":\"é\"}\r\n\r\ndata: a\ndata: b\n\n".as_bytes());
        assert_eq!(events, vec![Event { name: "ping".into(), data: "{\"x\":\"é\"}".into() }, Event { name: String::new(), data: "a\nb".into() }]);
        parser.feed(b"data: [DONE]");
        assert_eq!(parser.finish(), Some(Event { name: String::new(), data: "[DONE]".into() }));
    }

    #[test]
    fn assembles_an_anthropic_stream_with_thinking_and_a_tool_call() {
        let stream = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"role\":\"assistant\",\"content\":[],\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":500,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Read a.\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: ping\ndata: {\"type\":\"ping\"}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Reading \"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"it.\"}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Read\",\"input\":{}}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"file_path\\\": \\\"a\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\".rs\\\"}\"}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":42}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        );
        let (body, shown, thinking) = assemble(Api::Anthropic, stream);
        assert_eq!(shown, "Reading it.");
        assert_eq!(thinking, "Read a.", "the thinking shows as it's written");
        assert_eq!(body["content"][0], json!({"type": "thinking", "thinking": "Read a.", "signature": "sig"}));
        assert_eq!(crate::engine::wire::thinking(Api::Anthropic, &parse(Api::Anthropic, &body).unwrap().raw).as_deref(), Some("Read a."));
        let reply = parse(Api::Anthropic, &body).unwrap();
        assert_eq!(reply.text, "Reading it.");
        assert_eq!(reply.stop, Stop::Tools);
        assert_eq!(reply.calls[0].input, json!({"file_path": "a.rs"}));
        assert_eq!(reply.usage, Tokens { input: 10, cache_read: 500, cache_write: 0, output: 42 });
        assert_eq!(reply.model.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn an_anthropic_stream_that_breaks_off_or_errors_can_be_retried() {
        let mut assembler = Assembler::new(Api::Anthropic);
        let start = Event { name: "message_start".into(), data: r#"{"message":{"content":[]}}"#.into() };
        assembler.take(&start).unwrap();
        assert!(assembler.finish().unwrap_err().retry);

        let mut assembler = Assembler::new(Api::Anthropic);
        let error = Event { name: "error".into(), data: r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#.into() };
        assert_eq!(assembler.take(&error), Err(Broken::new("Overloaded", true)));
    }

    #[test]
    fn assembles_an_openai_stream_with_pieces_of_tool_calls_and_usage() {
        let stream = concat!(
            ": OPENROUTER PROCESSING\n\n",
            "data: {\"model\":\"gpt-x\",\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\",\"reasoning_details\":[{\"type\":\"reasoning.text\",\"index\":0,\"text\":\"Hm\"}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_details\":[{\"type\":\"reasoning.text\",\"index\":0,\"text\":\"m.\",\"signature\":\"s\"}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"On \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"it.\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"Read\",\"arguments\":\"\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"file_path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"a.rs\\\"}\"}},{\"index\":1,\"id\":\"c2\",\"function\":{\"name\":\"Glob\",\"arguments\":\"{\\\"pattern\\\":\\\"*\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":20,\"cost\":0.004}}\n\n",
            "data: [DONE]\n\n",
        );
        let (body, shown, thinking) = assemble(Api::OpenAi, stream);
        assert_eq!(shown, "On it.");
        assert_eq!(thinking, "Hmm.", "OpenRouter's reasoning shows as it's written");
        assert_eq!(body["choices"][0]["message"]["reasoning_details"], json!([{"type": "reasoning.text", "index": 0, "text": "Hmm.", "signature": "s"}]));
        let reply = parse(Api::OpenAi, &body).unwrap();
        assert_eq!(crate::engine::wire::thinking(Api::OpenAi, &reply.raw).as_deref(), Some("Hmm."));
        assert_eq!((reply.text.as_str(), &reply.stop), ("On it.", &Stop::Tools));
        assert_eq!(reply.calls.len(), 2);
        assert_eq!(reply.calls[0].input, json!({"file_path": "a.rs"}));
        assert_eq!((reply.calls[1].id.as_str(), reply.calls[1].name.as_str()), ("c2", "Glob"));
        assert_eq!((reply.usage.output, reply.cost, reply.model.as_deref()), (20, Some(0.004), Some("gpt-x")));
    }

    #[test]
    fn an_openai_stream_skipping_call_numbers_keeps_only_real_calls_and_refuses_absurd_numbers() {
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":2,\"id\":\"c3\",\"function\":{\"name\":\"Read\",\"arguments\":\"{}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let (body, _, _) = assemble(Api::OpenAi, stream);
        let reply = parse(Api::OpenAi, &body).unwrap();
        assert_eq!(reply.calls.len(), 1, "{body}");
        assert_eq!((reply.calls[0].id.as_str(), reply.calls[0].name.as_str()), ("c3", "Read"));

        let mut assembler = Assembler::new(Api::OpenAi);
        let huge = Event { name: String::new(), data: r#"{"choices":[{"delta":{"tool_calls":[{"index":18446744073709551615,"id":"x","function":{"name":"Read"}}]}}]}"#.into() };
        assert!(!assembler.take(&huge).unwrap_err().retry, "refused at once, without making room for it");
    }

    #[test]
    fn an_openai_stream_that_reports_an_error_says_why() {
        let mut assembler = Assembler::new(Api::OpenAi);
        let event = Event { name: String::new(), data: r#"{"error":{"message":"Provider returned error","code":502}}"#.into() };
        assert_eq!(assembler.take(&event).unwrap_err().message, "Provider returned error");
        assert!(Assembler::new(Api::OpenAi).finish().unwrap_err().retry, "nothing arrived");
    }

    #[test]
    fn a_gemini_reply_cut_off_by_a_call_it_got_wrong_is_asked_again() {
        let finish = |reason: &str, parts: &str| {
            let mut assembler = Assembler::new(Api::Google);
            let data = format!(r#"{{"candidates":[{{"content":{{"role":"model","parts":[{parts}]}},"finishReason":"{reason}"}}]}}"#);
            assembler.take(&Event { name: String::new(), data }).unwrap();
            assembler.finish()
        };
        let broken = finish("MALFORMED_FUNCTION_CALL", "").unwrap_err();
        assert!(broken.retry && broken.message.contains("MALFORMED_FUNCTION_CALL"));
        assert!(finish("STOP", r#"{"text":"Done."}"#).is_ok());
        assert!(finish("OTHER", r#"{"functionCall":{"name":"Read","args":{}}}"#).is_ok(), "a call that came through still runs");
    }

    #[test]
    fn assembles_a_gemini_stream_keeping_thought_signatures() {
        let stream = concat!(
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Plan\",\"thought\":true}]}}]}\r\n\r\n",
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Look\"}]}}]}\r\n\r\n",
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"ing.\",\"thoughtSignature\":\"sig\"}]}}]}\r\n\r\n",
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"functionCall\":{\"name\":\"Read\",\"args\":{\"file_path\":\"a\"}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":9,\"candidatesTokenCount\":4},\"modelVersion\":\"gemini-3-pro\"}\r\n\r\n",
        );
        let (body, shown, thinking) = assemble(Api::Google, stream);
        assert_eq!(shown, "Looking.");
        assert_eq!(thinking, "Plan", "Gemini's thoughts show as they're written");
        assert_eq!(
            body["candidates"][0]["content"]["parts"],
            json!([{"text": "Plan", "thought": true}, {"text": "Looking.", "thoughtSignature": "sig"}, {"functionCall": {"name": "Read", "args": {"file_path": "a"}}}])
        );
        let reply = parse(Api::Google, &body).unwrap();
        assert_eq!(crate::engine::wire::thinking(Api::Google, &reply.raw).as_deref(), Some("Plan"));
        assert_eq!((reply.text.as_str(), reply.calls.len(), reply.usage.output), ("Looking.", 1, 4));
    }

    #[test]
    fn an_openai_stream_shows_deepseek_style_reasoning_content_as_it_is_written() {
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":null,\"reasoning_content\":\"Two \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"steps.\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Done.\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let (body, shown, thinking) = assemble(Api::OpenAi, stream);
        assert_eq!((shown.as_str(), thinking.as_str()), ("Done.", "Two steps."));
        let reply = parse(Api::OpenAi, &body).unwrap();
        assert_eq!(crate::engine::wire::thinking(Api::OpenAi, &reply.raw).as_deref(), Some("Two steps."));
    }

    #[test]
    fn a_reply_that_breaks_off_is_asked_again_only_when_that_can_help() {
        let broken = |data: &str| Assembler::new(Api::OpenAi).take(&Event { name: String::new(), data: data.into() }).unwrap_err();
        assert!(broken(r#"{"error":{"code":502,"message":"Provider disconnected"},"choices":[{"delta":{},"finish_reason":"error"}]}"#).retry);
        assert!(broken(r#"{"error":{"code":"429","message":"Slow down"}}"#).retry);
        assert!(!broken(r#"{"error":{"code":400,"message":"Bad request"}}"#).retry);
        assert!(!broken(r#"{"error":{"code":502,"message":"maximum context length exceeded"},"choices":[{"finish_reason":"error"}]}"#).retry, "that needs a shorter conversation");

        let gemini = |data: &str| {
            let mut assembler = Assembler::new(Api::Google);
            assembler.take(&Event { name: String::new(), data: data.into() }).unwrap();
            assembler.finish()
        };
        assert!(gemini(r#"{"candidates":[{"content":{"parts":[{"text":"Half a"}]}}]}"#).unwrap_err().retry);
        assert!(gemini(r#"{"candidates":[{"content":{"parts":[{"text":"All"}]},"finishReason":"STOP"}]}"#).is_ok());
    }
}

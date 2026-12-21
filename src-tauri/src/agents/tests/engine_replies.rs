//! How Vixen's engine copes with unusual answers from a provider, end to end through
//! `MockApi`: errors it retries around, replies it refuses, and overflow mid-stream.

use super::*;

/// Waits until the agent's conversation shows `text`.
async fn until_shown(fixture: &Fixture, id: &str, text: &str) -> String {
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(id).unwrap()).contains(text)).await;
    entry_texts(&fixture.manager.transcript(id).unwrap())
}

#[tokio::test]
async fn optional_settings_come_back_when_dropping_them_didnt_help() {
    let refused = json!({ "error": { "message": "The image is not valid." } });
    let api = MockApi::start(vec![(400, refused.clone()), (400, refused), (200, text_reply("Hello."))]).await;
    let fixture = Fixture::new("engine-extras-back");
    fixture.manager.set_options(AgentOptions { effort: Some("max".into()), ..api.options() });
    let id = fixture.manager.create_with(&fixture.project.id, "Look at this", Some(on_test("gpt-4o")), None).unwrap().agent.id;
    until_shown(&fixture, &id, "The image is not valid.").await;
    assert_eq!(api.request(0)["reasoning_effort"], "high");
    assert!(api.request(1).get("reasoning_effort").is_none(), "asked once more without them");

    fixture.wait_until(|| matches!(fixture.agent(&id).agent.status, AgentStatus::Idle | AgentStatus::Failed)).await;
    fixture.manager.send(&id, "Try again").unwrap();
    until_shown(&fixture, &id, "Hello.").await;
    assert_eq!(api.request(2)["reasoning_effort"], "high", "they weren't to blame, so the next request has them");
}

#[tokio::test]
async fn tool_calls_in_a_refused_reply_are_answered_so_the_conversation_can_go_on() {
    let mut refused = tool_reply("", "Bash", json!({ "command": "ls" }));
    refused["choices"][0]["finish_reason"] = json!("content_filter");
    let api = MockApi::start(vec![(200, refused), (200, text_reply("Carrying on."))]).await;
    let fixture = Fixture::new("engine-refused-calls");
    fixture.manager.set_options(api.options());
    let id = fixture.manager.create_with(&fixture.project.id, "List files", Some(on_test("m")), None).unwrap().agent.id;
    until_shown(&fixture, &id, "content filter").await;
    assert!(!fixture.agent(&id).agent.worktree.join("ls").exists());

    fixture.wait_until(|| matches!(fixture.agent(&id).agent.status, AgentStatus::Idle | AgentStatus::Failed)).await;
    fixture.manager.send(&id, "Go on").unwrap();
    until_shown(&fixture, &id, "Carrying on.").await;
    let messages = api.request(1)["messages"].as_array().cloned().unwrap();
    let answer = messages.iter().position(|message| message["role"] == "tool").expect("the call has an answer");
    assert_eq!(messages[answer]["tool_call_id"], "call_1");
    assert!(messages[answer]["content"].as_str().unwrap().starts_with("Not run"), "{messages:?}");
    assert_eq!(messages[answer - 1]["tool_calls"][0]["id"], "call_1", "right after the call");
    assert_eq!(messages.last().unwrap()["content"], "Go on");
}

#[tokio::test]
async fn a_stream_that_says_mid_way_the_conversation_is_too_long_gets_it_summarized() {
    let overflow = "data: {\"choices\":[{\"delta\":{\"content\":\"\"}}]}\n\ndata: {\"error\":{\"message\":\"This model's maximum context length is 8192 tokens.\"}}\n\n";
    let api = MockApi::start(vec![(200, json!(overflow)), (200, text_reply("SUMMARY: the user said hi.")), (200, text_reply("Hello again."))]).await;
    let fixture = Fixture::new("engine-stream-overflow");
    fixture.manager.set_options(api.options());
    let id = fixture.manager.create_with(&fixture.project.id, "Hi there", Some(on_test("small")), None).unwrap().agent.id;
    let transcript = until_shown(&fixture, &id, "Hello again.").await;
    assert!(api.request(1).get("tools").is_none(), "the second request is the summary: {}", api.request(1));
    assert!(transcript.contains("summarized"), "{transcript}");
}

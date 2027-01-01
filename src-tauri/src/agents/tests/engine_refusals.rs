//! What Vixen's engine does when a provider refuses part of a conversation, or the project's
//! rules refuse a subagent: the task goes on, now and with every message after it.

use super::*;

/// An Anthropic reply that thought first, signed with `signature`.
fn thought(signature: &str, block: Value) -> Value {
    let stop = if block["type"] == "tool_use" { "tool_use" } else { "end_turn" };
    json!({ "model": "claude-test", "stop_reason": stop, "content": [{ "type": "thinking", "thinking": "Hm.", "signature": signature }, block] })
}

fn said(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn refused_thinking() -> (u16, Value) {
    let message = "messages.1.content.0: `thinking` block is bound to a different conversation";
    (400, json!({ "type": "error", "error": { "type": "invalid_request_error", "message": message } }))
}

fn anthropic(api: &MockApi) -> AgentOptions {
    let endpoint = Endpoint {
        api: crate::providers::Api::Anthropic,
        kind: "custom_anthropic",
        name: "Test Claude".into(),
        url: format!("{}/v1/messages", api.url),
        headers: Vec::new(),
        models: Vec::new(),
        windows: HashMap::new(),
    };
    AgentOptions { endpoints: HashMap::from([("test".to_string(), endpoint)]), ..AgentOptions::default() }
}

async fn ask(fixture: &Fixture, prompt: &str) -> String {
    let id = fixture.manager.create_with(&fixture.project.id, prompt, Some(on_test("m")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    id
}

async fn say(fixture: &Fixture, id: &str, text: &str) {
    fixture.manager.send(id, text).unwrap();
    fixture.wait_for(id, AgentStatus::Idle).await;
}

#[tokio::test]
async fn thinking_the_provider_no_longer_takes_is_left_out_and_the_task_goes_on() {
    let api = MockApi::start(vec![
        (200, thought("sig-one", said("First."))),
        refused_thinking(),
        (200, thought("sig-two", said("Second."))),
        (200, thought("sig-three", said("Third."))),
    ])
    .await;
    let fixture = Fixture::new("refused-thinking");
    fixture.manager.set_options(anthropic(&api));
    let id = ask(&fixture, "One").await;
    say(&fixture, &id, "Two").await;
    say(&fixture, &id, "Three").await;

    assert_eq!(api.count(), 4, "asked again once, and never refused after that");
    assert!(api.request(1).to_string().contains("sig-one"));
    let again = api.request(2)["messages"].to_string();
    assert!(!again.contains("sig-one") && again.contains("First.") && again.contains("Two"), "only the thinking is gone: {again}");
    let next = api.request(3)["messages"].to_string();
    assert!(!next.contains("sig-one") && next.contains("sig-two"), "later thinking goes back again: {next}");
    assert!(entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Third."));
}

#[tokio::test]
async fn a_subagent_whose_thinking_is_refused_answers_without_it() {
    let call = |name: &str, input: Value| json!({ "type": "tool_use", "id": format!("toolu_{name}"), "name": name, "input": input });
    let api = MockApi::start(vec![
        (200, thought("sig-lead", call("Task", json!({ "prompt": "What does it say?" })))),
        (200, thought("sig-sub", call("Read", json!({ "file_path": "README.md" })))),
        refused_thinking(),
        (200, thought("sig-sub-two", said("It says hello."))),
        (200, thought("sig-lead-two", said("Done."))),
    ])
    .await;
    let fixture = Fixture::new("refused-thinking-task");
    fixture.manager.set_options(anthropic(&api));
    ask(&fixture, "Look into it").await;

    assert_eq!(api.count(), 5);
    assert!(!api.request(3).to_string().contains("sig-sub"));
    let back = api.request(4)["messages"].to_string();
    assert!(back.contains("It says hello.") && back.contains("sig-lead"), "the agent's own thinking stays: {back}");
}

#[tokio::test]
async fn an_image_the_model_cant_read_is_left_out_and_the_task_goes_on() {
    let refusal = json!({ "error": { "message": "Could not process image", "type": "invalid_request_error" } });
    let api = MockApi::start(vec![(400, refusal), (200, text_reply("I can't see it.")), (200, text_reply("Sure."))]).await;
    let fixture = Fixture::new("refused-image");
    fixture.manager.set_options(api.options());
    let picks = Picks { choice: Some(on_test("m")), images: vec![Upload { media_type: "image/png".into(), data: RED_SQUARE.into() }], ..Picks::default() };
    let id = fixture.manager.create_picked(&fixture.project.id, "What is this?", picks).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    say(&fixture, &id, "Go on").await;

    assert_eq!(api.count(), 3, "refused once");
    assert!(api.request(0).to_string().contains("image_url"));
    for asked in [api.request(1), api.request(2)] {
        let asked = asked["messages"].to_string();
        assert!(!asked.contains("image_url") && asked.contains("it was left out") && asked.contains("What is this?"), "{asked}");
    }
    let shown = entry_texts(&fixture.manager.transcript(&id).unwrap());
    assert!(shown.contains("The model couldn't read an image") && shown.contains("Could not process image"), "the user hears why: {shown}");
}

#[tokio::test]
async fn a_rule_that_never_allows_task_starts_no_subagent_alone_or_side_by_side() {
    let task = |id: &str| json!({ "id": id, "type": "function", "function": { "name": "Task", "arguments": json!({ "prompt": "Look" }).to_string() } });
    let two = json!({ "choices": [{ "message": { "role": "assistant", "content": "", "tool_calls": [task("a"), task("b")] }, "finish_reason": "tool_calls" }] });
    let api = MockApi::start(vec![(200, tool_reply("", "Task", json!({ "prompt": "Look" }))), (200, two), (200, text_reply("I'll look myself."))]).await;
    let fixture = Fixture::new("denied-task");
    fixture.manager.set_options(api.options());
    set_rules(&fixture, &[], &["Task"]);
    ask(&fixture, "Look into it").await;

    assert_eq!(api.count(), 3, "no subagent asked anything");
    let asked = api.request(2);
    let answers: Vec<&str> = asked["messages"].as_array().unwrap().iter().filter(|message| message["role"] == "tool").filter_map(|message| message["content"].as_str()).collect();
    assert_eq!(answers.len(), 3, "{asked}");
    assert!(answers.iter().all(|answer| answer.contains("never allow")), "{answers:?}");
}

#[tokio::test]
async fn what_a_subagent_spent_counts_when_the_user_stops_it() {
    let event = format!("data: {}\n\n", json!({ "choices": [{ "delta": { "content": "Still looking. " } }] }));
    let api = MockApi::start(vec![
        (200, costly(tool_reply("", "Task", json!({ "prompt": "Look" })), 0.25)),
        (200, costly(tool_reply("", "Read", json!({ "file_path": "README.md" })), 0.5)),
        // Goes on far longer than the test does.
        (200, Value::String(event.repeat(500))),
    ])
    .await;
    let fixture = Fixture::new("stopped-task");
    fixture.manager.set_options(api.options());
    let id = fixture.manager.create_with(&fixture.project.id, "Look into it", Some(on_test("m")), None).unwrap().agent.id;
    fixture.wait_until(|| api.count() == 3).await;
    fixture.manager.stop(&id).unwrap();
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    assert!((agent.cost_usd - 0.75).abs() < 1e-9, "{}", agent.cost_usd);
    let did = fixture.manager.subagents(&id);
    assert_eq!((did.len(), did[0].calls.len(), did[0].calls[0].summary.as_str()), (1, 1, "README.md"), "what it did until then is kept");
}

#[tokio::test]
async fn the_providers_own_web_search_is_only_offered_when_no_rule_or_mode_needs_to_see_it() {
    for (name, mode, deny, offered) in
        [("free", "auto", None, true), ("asks", "default", None, false), ("denied", "auto", Some("WebSearch"), false), ("some", "auto", Some("WebSearch(*secret*)"), false)]
    {
        let api = MockApi::start(vec![(200, json!({ "model": "claude-test", "stop_reason": "end_turn", "content": [said("Done.")] }))]).await;
        let fixture = Fixture::new(&format!("web-search-{name}"));
        let mut options = anthropic(&api);
        options.endpoints.get_mut("test").unwrap().kind = "anthropic";
        fixture.manager.set_options(AgentOptions { permission_mode: mode.into(), ..options });
        let rules = Rules { allow: vec![], deny: deny.into_iter().map(String::from).collect() };
        fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { rules, ..setup::ProjectSettings::default() }).unwrap();
        ask(&fixture, "Look it up").await;
        assert_eq!(api.request(0)["tools"].to_string().contains("web_search_2"), offered, "{name}: {}", api.request(0)["tools"]);
    }
}

#[tokio::test]
async fn what_a_web_search_read_over_and_over_isnt_taken_for_the_size_of_the_conversation() {
    let searched = json!([{ "type": "server_tool_use", "id": "s", "name": "web_search", "input": {} }, said("Found it.")]);
    let api = MockApi::start(vec![(
        200,
        json!({ "model": "claude-test", "stop_reason": "end_turn", "content": searched, "usage": { "input_tokens": 1000, "cache_read_input_tokens": 400_000, "output_tokens": 50 } }),
    )])
    .await;
    let fixture = Fixture::new("web-search-size");
    fixture.manager.set_options(anthropic(&api));
    let id = ask(&fixture, "Look it up").await;
    assert!(fixture.manager.agent(&id).unwrap().context.is_none_or(|context| context.used < 10_000));
}

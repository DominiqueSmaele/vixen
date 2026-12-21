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

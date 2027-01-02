//! Questions agents ask with `ask_user`, by the rules at the top of `agents/question.rs`.

use super::super::question::{ASK_USER, QuestionAnswer};
use super::*;

fn colours() -> Value {
    json!({ "question": "Which colour?", "options": [{ "label": "Red" }, { "label": "Blue", "description": "As the logo" }] })
}

fn picked(label: &str) -> QuestionAnswer {
    QuestionAnswer { picked: vec![label.into()], text: String::new() }
}

/// The questions in an agent's conversation: the request, what was asked and how it stands.
fn questions(fixture: &Fixture, id: &str) -> Vec<(String, String, Option<bool>)> {
    let entries = fixture.manager.transcript(id).unwrap();
    let question = |entry: Entry| match entry {
        Entry::Permission { request_id, tool_name, summary, decision, .. } if tool_name == ASK_USER => Some((request_id, summary, decision)),
        _ => None,
    };
    entries.into_iter().filter_map(question).collect()
}

/// A task in the middle of a turn that only ends when it's stopped.
async fn working(fixture: &Fixture) -> String {
    let id = fixture.manager.create(&fixture.project.id, "please-hang on it").unwrap().agent.id;
    fixture.wait_until(|| matches!(fixture.manager.transcript(&id).unwrap().last(), Some(Entry::Assistant { live: true, .. }))).await;
    id
}

/// Call `ask_user` as the agent's program does, as its JSON-RPC request `call`.
fn ask(port: u16, token: &str, call: u64, question: &str) -> tokio::task::JoinHandle<String> {
    let body = json!({ "jsonrpc": "2.0", "id": call, "method": "tools/call", "params": { "name": ASK_USER, "arguments": { "question": question } } });
    let request = reqwest::Client::new().post(format!("http://127.0.0.1:{port}/mcp")).bearer_auth(token).json(&body);
    tokio::spawn(async move {
        let answer: Value = request.send().await.unwrap().json().await.unwrap();
        answer["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string()
    })
}

#[tokio::test]
async fn an_agent_goes_on_with_the_users_answer_in_the_same_turn() {
    let turn = || [(200, tool_reply("", ASK_USER, colours())), (200, text_reply("Blue it is."))];
    let api = MockApi::start([turn(), turn()].concat()).await;
    let fixture = Fixture::new("question");
    let (_hub, _) = with_hub(&fixture, false).await;
    fixture.manager.set_options(AgentOptions { worktree_when_needed: true, ..api.options() });
    // It asks the same while it plans, and where everything else needs the user's say-so.
    for (turn, mode) in ["default", "plan"].into_iter().enumerate() {
        let picks = Picks { choice: Some(on_test("gpt-test")), permission_mode: Some(mode.into()), ..Picks::default() };
        let id = fixture.manager.create_picked(&fixture.project.id, "Paint the button", picks).unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::NeedsYou).await;
        let asked = questions(&fixture, &id);
        let [(request, question, None)] = &asked[..] else { panic!("{asked:?}") };
        assert_eq!(question, "Which colour?");
        assert_eq!(fixture.agent(&id).pending_permissions, 1, "the card is all there is to answer");

        for allow in [true, false] {
            assert!(fixture.manager.answer_permission(&id, request, allow).unwrap_err().contains("This is a question"));
        }
        assert!(fixture.manager.answer_question(&id, request, picked("Green")).is_err());
        assert_eq!(fixture.agent(&id).agent.status, AgentStatus::NeedsYou, "a refused answer can be given again");
        fixture.manager.answer_question(&id, request, picked("Blue")).unwrap();
        assert!(fixture.manager.answer_question(&id, request, picked("Red")).unwrap_err().contains("already answered"));

        let view = fixture.wait_for(&id, AgentStatus::Idle).await;
        assert!(api.request(turn * 2 + 1).to_string().contains("The user picked “Blue”."), "{}", api.request(turn * 2 + 1));
        assert!(view.agent.looking, "asking sets up no worktree");
        let entries = fixture.manager.transcript(&id).unwrap();
        assert!(entries.iter().any(|entry| matches!(entry, Entry::Permission { answer: Some(answer), decision: Some(true), .. } if *answer == picked("Blue"))));
        assert_eq!(kinds(&entries).iter().filter(|kind| **kind == "turn_ended").count(), 1);
    }
}

#[tokio::test]
async fn two_questions_at_once_each_get_their_own_answer() {
    let fixture = Fixture::new("questions");
    let (hub, port) = with_hub(&fixture, false).await;
    let id = working(&fixture).await;
    let token = hub.token_for(&id);
    let first = ask(port, &token, 1, "First?");
    fixture.wait_until(|| questions(&fixture, &id).len() == 1).await;
    let second = ask(port, &token, 2, "Second?");
    fixture.wait_until(|| questions(&fixture, &id).len() == 2).await;
    let asked = questions(&fixture, &id);

    let written = |text: &str| QuestionAnswer { picked: Vec::new(), text: text.into() };
    fixture.manager.answer_question(&id, &asked[1].0, written("two")).unwrap();
    assert!(second.await.unwrap().ends_with("two"));
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::NeedsYou, "the first still waits");
    fixture.manager.answer_question(&id, &asked[0].0, written("one")).unwrap();
    assert!(first.await.unwrap().ends_with("one"));
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Working);
}

#[tokio::test]
async fn a_question_closes_once_nobody_waits_for_its_answer() {
    let fixture = Fixture::new("question-gone");
    let (hub, port) = with_hub(&fixture, false).await;
    let id = working(&fixture).await;
    let token = hub.token_for(&id);
    let late = |request: &str| fixture.manager.answer_question(&id, request, QuestionAnswer { picked: Vec::new(), text: "Yes".into() });

    // Its program gives up on the call: the turn goes on without the answer.
    let call = ask(port, &token, 7, "Given up?");
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    let cancel = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 7 } });
    reqwest::Client::new().post(format!("http://127.0.0.1:{port}/mcp")).bearer_auth(&token).json(&cancel).send().await.unwrap();
    call.await.unwrap();
    fixture.wait_until(|| questions(&fixture, &id)[0].2 == Some(false)).await;
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Working);
    assert!(late(&questions(&fixture, &id)[0].0).is_err());

    // The user stops the agent instead of answering.
    let call = ask(port, &token, 8, "Stopped?");
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    fixture.manager.stop(&id).unwrap();
    assert!(call.await.unwrap().contains("didn't answer"));
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(questions(&fixture, &id)[1].2, Some(false));
    assert!(late(&questions(&fixture, &id)[1].0).is_err());

    // Between turns there's nobody to hear an answer, so nothing is put to the user.
    assert!(ask(port, &token, 9, "Idle?").await.unwrap().contains("didn't answer"));
    assert_eq!(questions(&fixture, &id).len(), 2);
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Idle);
    assert!(fixture.manager.questions.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_call_closes_only_the_question_it_asked() {
    let fixture = Fixture::new("question-failed-call");
    let (hub, port) = with_hub(&fixture, false).await;
    let id = working(&fixture).await;
    let token = hub.token_for(&id);
    let (_gone, _waits) = (ask(port, &token, 1, "Gone?"), ask(port, &token, 2, "Still there?"));
    fixture.wait_until(|| questions(&fixture, &id).len() == 2).await;
    fixture.manager.record_event(&id, Event::ToolUse { id: "call".into(), name: ASK_USER.into(), input: json!({ "question": "Gone?" }) });
    fixture.manager.forget_question_of(&id, "call");
    let stands = |question: &str| questions(&fixture, &id).into_iter().find(|(_, asked, _)| asked == question).unwrap().2;
    fixture.wait_until(|| stands("Gone?") == Some(false)).await;
    assert_eq!(stands("Still there?"), None);
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::NeedsYou);
}

#[tokio::test]
async fn only_an_agent_the_user_started_asks_them() {
    let fixture = Fixture::new("question-who");
    let (hub, port) = with_hub(&fixture, false).await;
    let lead = fixture.manager.create_picked(&fixture.project.id, "Lead", Picks { lead: true, ..Picks::default() }).unwrap().agent.id;
    fixture.wait_for(&lead, AgentStatus::Idle).await;
    assert!(tool_names(port, &hub.token_for(&lead)).await.contains(&ASK_USER.to_string()));
    assert!(fixture.log().contains("ask_user puts a question to the user"), "it hears when to use it");

    crate::hub::team::call(&fixture.manager, &lead, "agent_spawn", &json!({ "task": "Tidy the readme" })).await.unwrap();
    let worker = fixture.manager.children(&lead)[0].id.clone();
    fixture.wait_for(&worker, AgentStatus::Idle).await;
    let side = fixture.manager.ask_side(&lead, "Why?").unwrap().agent.id;
    for other in [&worker, &side] {
        let token = hub.token_for(other);
        assert!(!tool_names(port, &token).await.contains(&ASK_USER.to_string()));
        ask(port, &token, 1, "May I?").await.unwrap();
        assert!(questions(&fixture, other).is_empty());
    }
    fixture.wait_for(&side, AgentStatus::Idle).await;
}

//! Rating replies, and having the last one redone.

use super::*;
use crate::agents::spending::ModelRating;

/// The entry of the agent's last reply.
fn last_reply(fixture: &Fixture, id: &str) -> usize {
    fixture.manager.transcript(id).unwrap().iter().rposition(|entry| matches!(entry, Entry::Assistant { .. })).expect("a reply")
}

/// The user's messages in the agent's conversation.
fn messages(fixture: &Fixture, id: &str) -> Vec<String> {
    fixture.manager.transcript(id).unwrap().into_iter().filter_map(|entry| if let Entry::User { text, .. } = entry { Some(text) } else { None }).collect()
}

/// An agent that wrote a file in its second turn, and has ended it.
async fn wrote_a_file(fixture: &Fixture) -> String {
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send_from_user(&id, "please-write a file", &[]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    id
}

#[tokio::test]
async fn redoing_a_reply_puts_the_files_back_and_asks_the_same_again() {
    let fixture = Fixture::new("redo");
    let id = wrote_a_file(&fixture).await;
    let worktree = fixture.agent(&id).agent.worktree;
    std::fs::write(worktree.join("later.txt"), "later\n").unwrap();

    fixture.manager.redo_reply(&id, last_reply(&fixture, &id)).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(!worktree.join("later.txt").exists(), "the files went back first");
    assert!(worktree.join("made.txt").exists(), "and the agent did the work again");
    assert_eq!(messages(&fixture, &id), ["Look around", "please-write a file", "please-write a file"]);
    assert_eq!(typed_by_user(&fixture.manager.transcript(&id).unwrap()), [Some(true), Some(true), Some(false)], "asked again, not typed again");
    let sent = std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap();
    assert_eq!(sent.matches("wasn't what they wanted").count(), 1, "{sent}");
    assert_eq!(fixture.agent(&id).agent.note, None);
}

#[tokio::test]
async fn a_refused_redo_leaves_the_files_and_the_conversation_as_they_were() {
    let fixture = Fixture::new("redo-refused");
    let id = wrote_a_file(&fixture).await;
    let worktree = fixture.agent(&id).agent.worktree;
    let before = fixture.manager.transcript(&id).unwrap().len();
    let reply = last_reply(&fixture, &id);

    assert!(fixture.manager.redo_reply(&id, 1).unwrap_err().contains("went on"), "an earlier reply");
    fixture.manager.update(&id, |saved| saved.agent.budget_usd = Some(0.0)).unwrap();
    assert!(fixture.manager.redo_reply(&id, reply).unwrap_err().contains("limit"));
    fixture.manager.update(&id, |saved| saved.agent.budget_usd = None).unwrap();
    // Spent beside the task counts too.
    let side = fixture.manager.ask_side(&id, "Why?").unwrap().agent.id;
    fixture.wait_for(&side, AgentStatus::Idle).await;
    let spent = fixture.agent(&id).agent.cost_usd;
    fixture.manager.update(&side, |saved| saved.agent.cost_usd = 1.0).unwrap();
    fixture.manager.update(&id, |saved| saved.agent.budget_usd = Some(spent + 0.5)).unwrap();
    assert!(fixture.manager.redo_reply(&id, reply).unwrap_err().contains("limit"));
    fixture.manager.update(&id, |saved| saved.agent.budget_usd = None).unwrap();
    fixture.manager.update(&id, |saved| saved.agent.role = Role::Reviewer).unwrap();
    assert!(fixture.manager.redo_reply(&id, reply).unwrap_err().contains("review"), "its files are the author's");
    fixture.manager.update(&id, |saved| saved.agent.role = Role::Solo).unwrap();

    // Being merged: the files can't go back, so nothing is asked either.
    let merging = fixture.manager.start_git_work_now(&id, "Being merged.").unwrap();
    assert_eq!(fixture.manager.redo_reply(&id, reply).unwrap_err(), "Being merged.");
    drop(merging);
    fixture.manager.update(&id, |saved| saved.agent.checkpoints.clear()).unwrap();
    assert!(fixture.manager.redo_reply(&id, reply).unwrap_err().contains("no snapshot"));

    assert!(worktree.join("made.txt").exists());
    assert_eq!(fixture.manager.transcript(&id).unwrap().len(), before);
    assert_eq!(fixture.agent(&id).agent.note, None);
}

#[tokio::test]
async fn a_message_sent_while_the_files_go_back_keeps_the_reply_from_being_asked_again() {
    let fixture = Fixture::new("redo-overtaken");
    let id = wrote_a_file(&fixture).await;
    let reply = last_reply(&fixture, &id);
    // What `redo_reply` does last, once another message came first.
    fixture.manager.send_from_user(&id, "Something else", &[]).unwrap();
    let error = fixture.manager.send_message(&id, "please-write a file", Along::default(), Sender::Redo { reply }).unwrap_err();
    assert!(error.contains("went on"), "{error}");
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(messages(&fixture, &id), ["Look around", "please-write a file", "Something else"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_redone_from_two_places_at_once_is_asked_once() {
    let fixture = Fixture::new("redo-once");
    let id = wrote_a_file(&fixture).await;
    let reply = last_reply(&fixture, &id);
    let redone = std::thread::scope(|scope| {
        let both = [(); 2].map(|()| scope.spawn(|| fixture.manager.redo_reply(&id, reply)));
        both.map(|redo| redo.join().unwrap())
    });
    assert_eq!(redone.iter().filter(|redo| redo.is_ok()).count(), 1, "{redone:?}");
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(messages(&fixture, &id).len(), 3);
}

#[tokio::test]
async fn a_rating_counts_for_the_model_that_wrote_the_reply_also_after_the_task_is_gone() {
    let fixture = Fixture::new("ratings");
    let id = wrote_a_file(&fixture).await;
    let reply = last_reply(&fixture, &id);
    // Another model is picked before the reply is rated.
    fixture.manager.update(&id, |saved| saved.agent.choice = Some(ModelChoice { provider: "claude_code".into(), model: "opus".into() })).unwrap();
    fixture.manager.rate_reply(&id, reply, Some(true)).unwrap();
    fixture.manager.rate_reply(&id, reply, Some(false)).unwrap();
    assert_eq!(fixture.agent(&id).agent.ratings, [RatedReply { entry: reply, good: false }], "the last one counts");
    let counted = [ModelRating { id: "claude_code/".into(), good: 0, bad: 1 }];
    assert_eq!(fixture.manager.usage_history(7).ratings, counted);
    assert!(fixture.manager.rate_reply(&id, 0, Some(true)).is_err(), "the user's own message");

    fixture.manager.discard(&id).await.unwrap();
    assert_eq!(fixture.manager.usage_history(7).ratings, counted);
}

#[test]
fn an_agent_saved_before_ratings_loads_without_any() {
    let saved = r#"{"agent":{"id":"a1","project_id":"p1","title":"Old","branch":"vixen/old","worktree":"/tmp/old","base_branch":"main","base_commit":"abc","session_id":null,"status":"idle","error":null,"cost_usd":0.0,"unseen":false,"checkpoints":[{"entry":0,"commit":"c0"}],"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"},"transcript":{"entries":[{"kind":"user","text":"Hi"}]}}"#;
    let saved: Saved = serde_json::from_str(saved).unwrap();
    assert!(saved.agent.ratings.is_empty() && saved.agent.writers.is_empty());
}

#[tokio::test]
async fn an_agent_that_only_looked_answers_again_without_files_to_put_back() {
    let fixture = looking_fixture("redo-looking", "auto");
    let id = fixture.manager.create(&fixture.project.id, "How does it work?").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(fixture.agent(&id).agent.looking);

    fixture.manager.redo_reply(&id, last_reply(&fixture, &id)).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(messages(&fixture, &id), ["How does it work?", "How does it work?"]);
    assert!(fixture.agent(&id).agent.looking, "nothing was set up for it");
}

#[test]
fn a_redo_asks_everything_the_user_said_in_the_turn_with_its_images_but_nothing_vixen_said() {
    let user = |text: &str, image: &str| Entry::User { text: text.into(), images: vec![image.into()], files: Vec::new(), typed_by_user: None };
    let reply = || Entry::Assistant { text: "Done.".into(), live: false };
    let saved = r#"{"agent":{"id":"a1","project_id":"p1","title":"Old","branch":"b","worktree":"/tmp/old","base_branch":"main","base_commit":"abc","session_id":null,"status":"idle","error":null,"cost_usd":0.0,"unseen":false,"checkpoints":[{"entry":0,"commit":"c0"},{"entry":2,"commit":"c2"}],"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"},"transcript":{"entries":[]}}"#;
    let agent = serde_json::from_str::<Saved>(saved).unwrap().agent;
    let mut entries = vec![user("Earlier", "0.png"), reply(), user("Fix it", "1.png"), user("The tests too", "2.png"), reply()];
    let asked = crate::agents::redo::asked(&agent, &entries, 4).unwrap();
    assert_eq!((asked.first, asked.text.as_str()), (2, "Fix it\n\nThe tests too"));
    assert_eq!(asked.images, [PathBuf::from("1.png"), PathBuf::from("2.png")]);
    entries[2] = user("[Check] npm test failed", "1.png");
    assert_eq!(crate::agents::redo::asked(&agent, &entries, 4), None);
}

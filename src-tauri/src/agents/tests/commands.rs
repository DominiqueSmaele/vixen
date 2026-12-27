//! Commands typed in the conversation, end to end: what each runtime is told for one, and what
//! the conversation shows of it.

use super::super::commands::{ChatCommand, CommandKind};
use super::super::stream::COMPACTED;
use super::*;

/// Keep a skill in the project, committed so every worktree has it.
fn add_skill(fixture: &Fixture, name: &str, text: &str) {
    let folder = fixture.test.repo.join(".claude/skills").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("SKILL.md"), text).unwrap();
    git::run(&fixture.test.repo, &["add", "."]).unwrap();
    git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Add a skill"]).unwrap();
}

fn names(commands: &[ChatCommand]) -> Vec<&str> {
    commands.iter().map(|command| command.name.as_str()).collect()
}

fn on_test(model: &str) -> ModelChoice {
    ModelChoice { provider: "test".into(), model: model.into() }
}

/// What the fake Claude Code was sent, as the text of each message.
fn told_claude(fixture: &Fixture) -> Vec<String> {
    let sent = std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap_or_default();
    sent.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()?["message"]["content"].as_str().map(str::to_string)).collect()
}

#[tokio::test]
async fn claude_code_says_which_commands_it_has_without_touching_the_conversation() {
    let fixture = Fixture::new("commands-claude");
    fixture.wait_until(|| fixture.manager.claude_path().is_some()).await;
    let new_task = fixture.manager.chat_commands(None, &fixture.project.id, None).await.unwrap();
    assert_eq!(names(&new_task), ["tidy"], "a new task has no conversation to compact");
    assert_eq!((new_task[0].kind, new_task[0].argument_hint.as_str(), new_task[0].description.as_str()), (CommandKind::Skill, "[folder]", "Tidy up"));

    let id = fixture.manager.create(&fixture.project.id, "Hello").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let before = fixture.manager.transcript(&id).unwrap();
    let open = fixture.manager.chat_commands(Some(&id), &fixture.project.id, None).await.unwrap();
    assert_eq!(names(&open), ["tidy", "compact"], "the model menu is Vixen's own");
    assert_eq!(fixture.manager.transcript(&id).unwrap(), before);
    let asked = std::fs::read_to_string(fixture.test.root.join("claude.log.commands")).unwrap();
    assert!(asked.lines().last().unwrap().contains("worktrees"), "asked where the agent works: {asked}");
    assert!(fixture.log().contains("--no-session-persistence"), "{}", fixture.log());
}

#[tokio::test]
async fn without_an_answer_from_claude_code_the_skills_in_the_folders_are_offered() {
    let fixture = Fixture::new("commands-silent");
    add_skill(&fixture, "fix", "---\ndescription: Fix an issue\n---\nFix it.");
    fixture.wait_until(|| fixture.manager.claude_path().is_some()).await;
    std::fs::write(fixture.test.root.join("fake-claude"), "#!/bin/sh\nexit 1\n").unwrap();
    let commands = fixture.manager.chat_commands(None, &fixture.project.id, None).await.unwrap();
    assert_eq!(names(&commands), ["fix"]);
}

#[tokio::test]
async fn claude_code_compacts_and_clears_and_the_conversation_says_so() {
    let fixture = Fixture::new("commands-compact");
    let id = fixture.manager.create(&fixture.project.id, "Hello").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    fixture.manager.send_from_user(&id, "/compact keep the names", &[]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(told_claude(&fixture).last().unwrap(), "/compact keep the names");
    let entries = fixture.manager.transcript(&id).unwrap();
    assert!(entries.iter().any(|entry| matches!(entry, Entry::Notice { text, is_error: false } if text == COMPACTED)), "{entries:?}");
    fixture.wait_until(|| fixture.agent(&id).agent.context.is_some_and(|context| context.used == 5_000)).await;

    assert!(fixture.manager.agent(&id).unwrap().last_message.is_some());
    fixture.manager.send_from_user(&id, "/clear", &[]).unwrap();
    let cleared = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(cleared.agent.session_id.as_deref(), Some("sess-1-cleared"));
    assert_eq!(cleared.agent.last_message, None, "a fork can't be cut after a message of the cleared conversation");
    assert!(entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("The conversation was cleared."));
}

#[tokio::test]
async fn a_waiting_note_neither_stops_a_command_nor_is_lost_to_it() {
    let fixture = Fixture::new("commands-note");
    let id = fixture.manager.create(&fixture.project.id, "Hello").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.update(&id, |saved| saved.agent.note = Some("[Vixen] Look again.".into())).unwrap();

    fixture.manager.send_from_user(&id, "/compact", &[]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(told_claude(&fixture).last().unwrap(), "/compact");
    fixture.manager.send_from_user(&id, "/tidy src", &[]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(told_claude(&fixture).last().unwrap(), "/tidy src\n\n[Vixen] Look again.");
    assert_eq!(fixture.manager.agent(&id).unwrap().note, None, "told once");
}

#[tokio::test]
async fn compacting_in_the_middle_of_a_turn_is_refused_and_leaves_the_turn_alone() {
    let fixture = Fixture::new("commands-busy");
    let id = fixture.manager.create(&fixture.project.id, "please-ask").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    let before = fixture.manager.transcript(&id).unwrap();
    assert!(fixture.manager.send_from_user(&id, "/compact", &[]).unwrap_err().contains("still working"));
    assert_eq!(fixture.manager.transcript(&id).unwrap(), before);
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::NeedsYou);
}

#[tokio::test]
async fn the_engine_compacts_when_asked_and_goes_on_from_the_summary() {
    let api = MockApi::start(vec![(200, text_reply("Hi.")), (200, text_reply("SUMMARY: said hi.")), (200, text_reply("Going on."))]).await;
    let fixture = Fixture::new("commands-engine");
    fixture.manager.set_options(api.options());
    let id = fixture.manager.create_with(&fixture.project.id, "Say hi", Some(on_test("m")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    fixture.manager.send_from_user(&id, "/compact keep the names", &[]).unwrap();
    // Sent while it may still be compacting: it waits, and goes to the summarized conversation.
    fixture.manager.send_from_user(&id, "Go on", &[]).unwrap();
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Going on.")).await;

    let asked = api.request(1)["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(asked.contains("keep the names") && asked.contains("Say hi"), "{asked}");
    let after = api.request(2)["messages"].to_string();
    assert!(after.contains("SUMMARY: said hi.") && after.contains("Go on") && !after.contains("Say hi"), "{after}");
    assert!(entry_texts(&fixture.manager.transcript(&id).unwrap()).contains(COMPACTED));
}

#[tokio::test]
async fn a_compaction_that_fails_leaves_the_engines_conversation_whole() {
    let api = MockApi::start(vec![(200, text_reply("Hi.")), (401, json!({ "error": { "message": "no" } })), (200, text_reply("Still here."))]).await;
    let fixture = Fixture::new("commands-engine-fails");
    fixture.manager.set_options(api.options());
    let id = fixture.manager.create_with(&fixture.project.id, "Say hi", Some(on_test("m")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send_from_user(&id, "/compact", &[]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send_from_user(&id, "And now?", &[]).unwrap();
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Still here.")).await;
    let after = api.request(2)["messages"].to_string();
    assert!(after.contains("Say hi") && after.contains("Hi.") && after.contains("And now?"), "{after}");
}

#[tokio::test]
async fn the_engine_gets_a_skills_text_and_the_conversation_shows_what_was_typed() {
    let api = MockApi::start(vec![(200, text_reply("Fixed.")), (200, text_reply("Again.")), (200, text_reply("Read it."))]).await;
    let fixture = Fixture::new("commands-skill");
    add_skill(&fixture, "fix", "---\ndescription: Fix an issue\n---\nFix issue $ARGUMENTS with a test.");
    fixture.manager.set_options(api.options());
    let offered = fixture.manager.chat_commands(None, &fixture.project.id, Some(&on_test("m"))).await.unwrap();
    assert_eq!(names(&offered), ["fix"]);

    let id = fixture.manager.create_with(&fixture.project.id, "/fix 12", Some(on_test("m")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(api.request(0)["messages"].to_string().contains("Fix issue 12 with a test."), "a task can start with a skill");
    fixture.manager.send_from_user(&id, "/fix 13", &[]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(api.request(1)["messages"].to_string().contains("Fix issue 13 with a test."));
    let shown: Vec<_> = fixture.manager.transcript(&id).unwrap().into_iter().filter_map(|entry| if let Entry::User { text, .. } = entry { Some(text) } else { None }).collect();
    assert_eq!(shown, ["/fix 12", "/fix 13"]);

    // What another agent or a pull request tells it isn't a command.
    fixture.manager.send(&id, "/fix 14").unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(!api.request(2)["messages"].to_string().contains("Fix issue 14"));
}

#[tokio::test]
async fn stopping_a_compaction_leaves_the_engines_conversation_whole() {
    // A summary that streams for longer than the test waits before it stops it.
    let slow = Value::String("data: {\"choices\":[{\"delta\":{\"content\":\"SUMMARY\"}}]}\n\n".repeat(60));
    let api = MockApi::start(vec![(200, text_reply("Hi.")), (200, slow), (200, text_reply("Still here."))]).await;
    let fixture = Fixture::new("commands-engine-stopped");
    fixture.manager.set_options(api.options());
    let id = fixture.manager.create_with(&fixture.project.id, "Say hi", Some(on_test("m")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send_from_user(&id, "/compact", &[]).unwrap();
    fixture.wait_until(|| api.count() == 2).await;
    fixture.manager.stop(&id).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;

    fixture.manager.send_from_user(&id, "And now?", &[]).unwrap();
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Still here.")).await;
    let after = api.request(2)["messages"].to_string();
    assert!(after.contains("Say hi") && !after.contains("SUMMARY"), "{after}");
}

/// What a provider answers to a conversation that doesn't fit its model.
fn too_long() -> (u16, Value) {
    (400, json!({ "error": { "message": "This model's maximum context length is 8192 tokens." } }))
}

#[tokio::test]
async fn a_message_too_long_for_the_model_leaves_the_summary_before_it_whole() {
    // Right after a summary the user asked for, and after one made to fit the message itself.
    for asked in [true, false] {
        let mut replies = vec![(200, text_reply("Hi.")), (200, text_reply("SUMMARY: said hi.")), too_long(), (200, text_reply("Going on."))];
        if !asked {
            replies.insert(1, too_long());
        }
        let count = replies.len();
        let api = MockApi::start(replies).await;
        let fixture = Fixture::new(&format!("commands-too-long-{asked}"));
        fixture.manager.set_options(api.options());
        let id = fixture.manager.create_with(&fixture.project.id, "Say hi", Some(on_test("m")), None).unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::Idle).await;
        if asked {
            fixture.manager.send_from_user(&id, "/compact", &[]).unwrap();
            fixture.wait_until(|| api.count() == 2 && fixture.agent(&id).agent.status == AgentStatus::Idle).await;
        }
        fixture.manager.send_from_user(&id, &"x".repeat(9_000), &[]).unwrap();
        fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("too long for this model, so it wasn't sent")).await;
        fixture.wait_for(&id, AgentStatus::Idle).await;

        fixture.manager.send_from_user(&id, "Go on", &[]).unwrap();
        fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Going on.")).await;
        let last = api.request(count - 1)["messages"].to_string();
        assert!(last.contains("SUMMARY: said hi.") && last.contains("Go on") && !last.contains("xxx"), "{last}");
    }
}

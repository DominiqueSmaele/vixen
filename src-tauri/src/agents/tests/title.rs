//! Renaming a task, having it named again, pinning it and marking it unread.

use super::*;

/// How the task `id` is saved on disk.
fn on_disk(fixture: &Fixture, id: &str) -> Agent {
    serde_json::from_str::<Saved>(&std::fs::read_to_string(fixture.manager.agent_file(id)).unwrap()).unwrap().agent
}

#[tokio::test]
async fn a_renamed_task_keeps_its_branch_and_its_place_in_the_list() {
    let fixture = Fixture::new("rename-task");
    let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    // After a restart nothing measures the finished turn any more, which would count as an update.
    fixture.manager.stop_all();
    let reopened = Fixture::manager(&fixture.test, fixture.host.clone());
    let before = reopened.agent(&id).unwrap();

    reopened.rename(&id, "  Tidy \n the   settings ").unwrap();
    reopened.set_pinned(&id, true).unwrap();
    let after = reopened.agent(&id).unwrap();
    assert_eq!(after.title, "Tidy the settings", "spaces are tidied");
    assert_eq!((after.branch, after.updated_at), (before.branch, before.updated_at));
    reopened.stop_all();
}

#[tokio::test]
async fn a_task_cant_be_renamed_to_nothing_or_to_a_whole_paragraph() {
    let fixture = Fixture::new("rename-refused");
    let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    assert!(fixture.manager.rename(&id, "  ").unwrap_err().contains("Give the task a name"));
    assert!(fixture.manager.rename(&id, &"a".repeat(121)).unwrap_err().contains("at most 120"));
    assert!(fixture.manager.rename("gone", "Name").unwrap_err().contains("no longer exists"));
}

#[tokio::test]
async fn a_name_a_model_comes_up_with_late_never_replaces_the_users() {
    let fixture = Fixture::new("rename-late");
    let id = fixture.manager.create(&fixture.project.id, "Tidy the settings page").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.rename(&id, "My own name").unwrap();

    // What naming in the background does once the model answers, before and after setup.
    fixture.manager.retitle(&id, "Late but fitting name".into());
    fixture.manager.rename_before_setup(&id, &fixture.project, "Late but fitting name");
    assert_eq!(fixture.agent(&id).agent.title, "My own name");
}

#[tokio::test]
async fn a_task_the_user_named_keeps_that_name_when_a_follow_up_makes_the_first_change() {
    let fixture = looking_fixture("rename-looking", "acceptEdits");
    let id = fixture.manager.create(&fixture.project.id, "Hello there").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.rename(&id, "My own name").unwrap();

    fixture.manager.send(&id, "please-change a file, name-this").unwrap();
    fixture.wait_until(|| !fixture.agent(&id).agent.base_commit.is_empty()).await;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    assert_eq!((agent.title.as_str(), agent.branch.as_str()), ("My own name", "vixen/my-own-name"));
}

#[tokio::test]
async fn a_task_is_named_again_after_what_was_asked_in_it() {
    let fixture = Fixture::new("retitle");
    let id = fixture.manager.create(&fixture.project.id, "Hello there").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(fixture.manager.regenerate_title(&id).await.unwrap_err().contains("rename the task yourself"), "the model had no answer");
    assert_eq!(fixture.agent(&id).agent.title, "Hello there");

    fixture.manager.send(&id, "Now name-this").unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.rename(&id, "My own name").unwrap();
    fixture.manager.regenerate_title(&id).await.unwrap();
    assert_eq!(fixture.agent(&id).agent.title, "Mail filter: ignore case", "asked for, so it replaces the user's");
}

#[tokio::test]
async fn a_name_typed_while_the_model_thinks_of_one_wins() {
    let fixture = Fixture::new("retitle-race");
    let id = fixture.manager.create(&fixture.project.id, "name-late: tidy the settings page").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let (named, renamed) = tokio::join!(fixture.manager.regenerate_title(&id), async { fixture.manager.rename(&id, "My own name") });
    named.unwrap();
    renamed.unwrap();
    assert_eq!(fixture.agent(&id).agent.title, "My own name");
}

#[tokio::test]
async fn a_pinned_task_is_saved_as_pinned_and_its_fork_is_not() {
    let fixture = Fixture::new("pin");
    let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.set_pinned(&id, true).unwrap();

    assert!(on_disk(&fixture, &id).pinned);
    let fork = fixture.manager.fork(&id, None).unwrap().agent;
    assert!(!fork.pinned);
    fixture.manager.set_pinned(&id, false).unwrap();
    assert!(!on_disk(&fixture, &id).pinned);
}

#[tokio::test]
async fn a_finished_task_marked_unread_asks_to_be_looked_at_again() {
    let fixture = Fixture::new("unread");
    let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.mark_seen(&id).unwrap();
    fixture.manager.mark_unseen(&id).unwrap();
    assert!(fixture.agent(&id).agent.unseen);

    fixture.manager.update(&id, |saved| saved.agent.status = AgentStatus::Working).unwrap();
    assert!(fixture.manager.mark_unseen(&id).unwrap_err().contains("Wait for the task to finish"));
    fixture.manager.update(&id, |saved| saved.agent.status = AgentStatus::Idle).unwrap();

    fixture.manager.archive(&id).await.unwrap();
    assert!(fixture.manager.mark_unseen(&id).unwrap_err().contains("archived"));
    assert!(fixture.manager.rename(&id, "Name").unwrap_err().contains("archived"));
    assert!(fixture.manager.regenerate_title(&id).await.unwrap_err().contains("archived"));
}

#[test]
fn an_agent_saved_before_tasks_could_be_renamed_or_pinned_is_neither() {
    let saved = r#"{"agent":{"id":"a1","project_id":"p1","title":"Old","branch":"vixen/old","worktree":"/tmp/old","base_branch":"main","base_commit":"abc","session_id":null,"status":"idle","error":null,"cost_usd":0.0,"unseen":false,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"},"transcript":{"entries":[]}}"#;
    let saved: Saved = serde_json::from_str(saved).unwrap();
    assert!(!saved.agent.named_by_user && !saved.agent.pinned);
}

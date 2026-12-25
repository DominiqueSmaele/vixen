//! Marking files of a task's changes as viewed, through the manager.

use super::*;

/// Whether the file at `path` still has the changes it was marked as viewed with.
async fn is_viewed(manager: &AgentManager, id: &str, path: &str) -> bool {
    let diff = manager.diff(id).await.unwrap();
    let file = diff.files.iter().find(|file| file.path == path).expect("the file is among the changes");
    diff.viewed.get(path) == Some(&file.fingerprint)
}

/// Mark the file at `path` as viewed, as its changes are now.
async fn view(manager: &AgentManager, id: &str, path: &str) {
    let diff = manager.diff(id).await.unwrap();
    let file = diff.files.into_iter().find(|file| file.path == path).expect("the file is among the changes");
    manager.set_file_viewed(id, path.into(), Some(file.fingerprint)).unwrap();
}

#[tokio::test]
async fn a_viewed_file_stays_viewed_over_a_restart_until_its_own_changes_change() {
    let fixture = Fixture::new("viewed");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    let task = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    std::fs::write(task.worktree.join("other.txt"), "other\n").unwrap();
    view(&fixture.manager, &id, "made.txt").await;
    view(&fixture.manager, &id, "other.txt").await;
    fixture.manager.stop_all();

    let restarted = Fixture::manager(&fixture.test, fixture.host.clone());
    assert!(is_viewed(&restarted, &id, "made.txt").await && is_viewed(&restarted, &id, "other.txt").await);

    let made = std::fs::read_to_string(task.worktree.join("made.txt")).unwrap();
    std::fs::write(task.worktree.join("made.txt"), "changed since\n").unwrap();
    assert!(!is_viewed(&restarted, &id, "made.txt").await);
    assert!(is_viewed(&restarted, &id, "other.txt").await, "the other file keeps its mark");

    git::run(&task.worktree, &["add", "."]).unwrap();
    git::run(&task.worktree, &["commit", "--quiet", "-m", "Commit the work"]).unwrap();
    assert!(is_viewed(&restarted, &id, "other.txt").await, "committing doesn't change what was viewed");

    std::fs::write(task.worktree.join("made.txt"), made).unwrap();
    assert!(is_viewed(&restarted, &id, "made.txt").await, "it's what was viewed again");
    let updated = || restarted.agent(&id).unwrap().updated_at;
    let before = updated();
    restarted.set_file_viewed(&id, "made.txt".into(), None).unwrap();
    assert_eq!(updated(), before, "the task doesn't move up the list");
    assert!(!is_viewed(&restarted, &id, "made.txt").await);
    restarted.stop_all();
}

#[tokio::test]
async fn a_file_marked_as_it_changes_isnt_viewed_as_it_became() {
    let fixture = Fixture::new("viewed-late");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    let task = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    let on_screen = fixture.manager.diff(&id).await.unwrap().files.remove(0);

    std::fs::write(task.worktree.join("made.txt"), "changed since\n").unwrap();
    fixture.manager.set_file_viewed(&id, on_screen.path, Some(on_screen.fingerprint)).unwrap();

    assert!(!is_viewed(&fixture.manager, &id, "made.txt").await);
}

#[tokio::test]
async fn a_discarded_task_takes_its_marks_along_and_a_late_one_brings_nothing_back() {
    let fixture = Fixture::new("viewed-discard");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    view(&fixture.manager, &id, "made.txt").await;
    let file = fixture.test.root.join("data/agents").join(format!("{id}.json"));
    assert!(std::fs::read_to_string(&file).unwrap().contains("viewed"));

    fixture.manager.discard(&id).await.unwrap();

    assert!(fixture.manager.set_file_viewed(&id, "made.txt".into(), Some("seen".into())).is_err());
    assert!(!file.exists());
}

#[test]
fn an_agent_saved_before_files_could_be_viewed_loads_with_none_viewed() {
    let old = r#"{"agent":{"id":"a1","project_id":"p1","title":"Old","branch":"vixen/old","worktree":"/tmp/old","base_branch":"main","base_commit":"abc","session_id":null,"status":"idle","error":null,"cost_usd":0.0,"unseen":false,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"},"transcript":{"entries":[]}}"#;
    let old: Saved = serde_json::from_str(old).unwrap();
    assert!(old.viewed.is_empty());
}

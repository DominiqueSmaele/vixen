//! Turns that ended without being done: stopped part way, or followed by one for a message that
//! came late. What they leave isn't merged on its own, and the agent isn't called finished.

use super::*;

#[tokio::test]
async fn work_of_a_stopped_turn_isnt_merged_after_a_review_until_the_user_asks_again() {
    let fixture = Fixture::new("stopped-not-merged");
    let checks = fixture.test.root.join("checks");
    with_check(&fixture, &format!("echo ran >> '{}'", checks.display()), 3);
    let id = fixture.manager.create(&fixture.project.id, "Hello").unwrap().agent.id;
    let worktree = fixture.wait_for(&id, AgentStatus::Idle).await.agent.worktree;
    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();

    fixture.manager.send(&id, "please-hang").unwrap();
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Halfway")).await;
    std::fs::write(worktree.join("half.txt"), "half\n").unwrap();
    fixture.manager.stop(&id).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;

    // The user has the half-done work looked at, which tells merging to go on once it's over.
    let reviewer = fixture.manager.review(&id).unwrap().agent.id;
    fixture.wait_for(&reviewer, AgentStatus::Idle).await;
    fixture.manager.advance(&id).await;
    assert!(fixture.manager.agent(&id).is_ok() && !fixture.test.repo.join("half.txt").exists(), "half-done work isn't merged");
    assert!(!checks.exists());

    // Switched on again, it's the user's word that this is what they want, once the check saw it.
    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();
    fixture.wait_until(|| fixture.manager.agent(&id).is_err()).await;
    assert!(fixture.test.repo.join("half.txt").exists());
    assert_eq!(std::fs::read_to_string(&checks).unwrap(), "ran\n");
}

#[tokio::test]
async fn a_message_sent_as_claude_ends_its_turn_is_answered_before_the_task_counts_as_done() {
    let fixture = Fixture::new("late-message");
    let log = |name: &str| fixture.test.root.join(format!("claude.log.{name}"));
    let id = fixture.manager.create(&fixture.project.id, "Hello").unwrap().agent.id;
    let worktree = fixture.wait_for(&id, AgentStatus::Idle).await.agent.worktree;
    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();
    fixture.host.notifications.lock().unwrap().clear();

    std::fs::write(log("hold-turn"), "").unwrap();
    std::fs::write(log("hold-next"), "").unwrap();
    fixture.manager.send(&id, "please-wait-and-name").unwrap();
    std::fs::write(worktree.join("first.txt"), "first\n").unwrap();
    fixture.manager.send(&id, "please-write the rest").unwrap();
    std::fs::remove_file(log("hold-turn")).unwrap();
    // What the first turn cost is counted as it ends.
    fixture.wait_until(|| fixture.manager.agent(&id).unwrap().cost_usd > 0.05).await;
    fixture.manager.advance(&id).await;
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Working, "its next turn is about to start");
    assert!(fixture.host.notifications.lock().unwrap().is_empty());
    assert!(!fixture.test.repo.join("first.txt").exists());

    std::fs::remove_file(log("hold-next")).unwrap();
    fixture.wait_until(|| fixture.manager.agent(&id).is_err()).await;
    assert!(fixture.test.repo.join("first.txt").exists() && fixture.test.repo.join("made.txt").exists(), "both are merged together");
}

#[tokio::test]
async fn stopping_claude_drops_the_messages_it_hadnt_read() {
    let fixture = Fixture::new("stop-drops");
    let id = fixture.manager.create(&fixture.project.id, "please-hang").unwrap().agent.id;
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Halfway")).await;
    fixture.manager.stop(&id).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let sent = std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap();
    assert!(sent.contains("\"cancel_queued\":true"), "{sent}");
}

#[tokio::test]
async fn a_change_of_model_never_stops_a_turn_that_started_meanwhile() {
    let fixture = Fixture::new("reconfigure-race");
    let id = fixture.manager.create(&fixture.project.id, "Hello").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send(&id, "please-hang").unwrap();
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Halfway")).await;

    // The change was made while it was idle, and only now gets to stopping it.
    fixture.manager.stop_if_idle(&id);
    assert!(fixture.manager.running.lock().unwrap().contains_key(&id), "the turn goes on");

    fixture.manager.stop(&id).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.stop_if_idle(&id);
    assert!(!fixture.manager.running.lock().unwrap().contains_key(&id));
}

//! Things happening at once: two callers starting the same agent or task, agents set up side
//! by side, a discard during setup, and the locks the background threads take.

use super::*;

/// How many fake Claude Code processes were started.
fn starts(fixture: &Fixture) -> usize {
    fixture.log().lines().filter(|line| line.contains("--verbose")).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_task_made_room_for_from_many_places_at_once_starts_once() {
    let fixture = Fixture::new("queue-once");
    fixture.manager.set_options(AgentOptions { max_agents: Some(1), ..AgentOptions::default() });
    let busy = fixture.manager.create(&fixture.project.id, "please-ask first").unwrap().agent.id;
    fixture.wait_for(&busy, AgentStatus::NeedsYou).await;
    let waiting = fixture.manager.create(&fixture.project.id, "Second task").unwrap().agent.id;
    assert_eq!(fixture.agent(&waiting).agent.status, AgentStatus::Queued);

    // Room comes, and every place that hears of it (turns ending, agents removed) looks at once.
    fixture.manager.options.lock().unwrap().max_agents = Some(2);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| fixture.manager.start_queued());
        }
    });

    let view = fixture.wait_for(&waiting, AgentStatus::Idle).await;
    assert_eq!(starts(&fixture), 2, "the waiting task started once");
    assert!(view.agent.error.is_none(), "{:?}", view.agent.error);
    // A caller that picked it before it started, and claims it only now, is turned away.
    assert!(fixture.manager.begin(&waiting).unwrap_err().contains("started already"));
    assert_eq!(fixture.agent(&waiting).agent.status, AgentStatus::Idle);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_messages_at_once_to_a_stopped_agent_start_it_once() {
    let fixture = Fixture::new("start-once");
    let id = fixture.manager.create(&fixture.project.id, "First task").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    // Its process ended, as after a restart: the next message starts a new one.
    fixture.manager.kill(&id);
    fixture.wait_until(|| fixture.manager.killed.lock().unwrap().is_empty()).await;

    std::thread::scope(|scope| {
        scope.spawn(|| fixture.manager.send(&id, "One thing").unwrap());
        scope.spawn(|| fixture.manager.send(&id, "And another").unwrap());
    });

    fixture.wait_until(|| fixture.manager.transcript(&id).unwrap().iter().filter(|entry| matches!(entry, Entry::TurnEnded { .. })).count() == 3).await;
    assert_eq!(starts(&fixture), 2, "one process for the first task, one for both messages");
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Idle);
}

#[tokio::test]
async fn stopping_an_agent_that_waits_for_permission_leaves_it_idle_and_the_question_closed() {
    let fixture = Fixture::new("stop-asking");
    let id = fixture.manager.create(&fixture.project.id, "please-ask first").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;

    fixture.manager.stop(&id).unwrap();

    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(view.pending_permissions, 0);
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(transcript.iter().any(|entry| matches!(entry, Entry::Permission { decision: Some(false), .. })), "the card shows it can't be answered");
    assert!(fixture.manager.answer_permission(&id, "req-1", true).is_err(), "Claude Code no longer waits for it");
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Idle);
}

#[tokio::test]
async fn a_run_vixen_stops_on_purpose_is_not_reported_as_a_failure() {
    let fixture = Fixture::new("killed-run");
    let id = fixture.manager.create(&fixture.project.id, "please-ask first").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;

    // As when a run is replaced by one with a new model: stopped, before the new one starts.
    fixture.manager.kill(&id);
    fixture.wait_until(|| fixture.manager.killed.lock().unwrap().is_empty()).await;

    let view = fixture.agent(&id);
    assert_ne!(view.agent.status, AgentStatus::Failed, "{:?}", view.agent.error);
    assert!(!entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("exited unexpectedly"));
}

#[tokio::test]
async fn agents_set_up_at_the_same_time_get_their_own_ports_and_redis_databases() {
    let fixture = Fixture::new("ports-at-once");
    std::fs::write(fixture.test.repo.join(".env"), "PORT=3000\nREDIS_URL=redis://127.0.0.1:6379\n").unwrap();
    let ids: Vec<String> = (0..4).map(|n| fixture.manager.create(&fixture.project.id, &format!("Task number {n}")).unwrap().agent.id).collect();

    let mut ports = Vec::new();
    let mut redis = Vec::new();
    for id in &ids {
        let view = fixture.wait_for(id, AgentStatus::Idle).await;
        ports.push(view.agent.env.port.expect("a port"));
        redis.push(view.agent.env.redis_db.expect("a Redis database"));
    }
    ports.sort_unstable();
    ports.dedup();
    redis.sort_unstable();
    redis.dedup();
    assert_eq!((ports.len(), redis.len()), (4, 4), "ports {ports:?}, Redis databases {redis:?}");
}

#[tokio::test]
async fn discarding_a_task_while_its_database_is_made_leaves_nothing_behind() {
    let fixture = Fixture::new("discard-in-setup");
    std::fs::write(fixture.test.repo.join(".env"), "DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_DATABASE=shop\n").unwrap();
    *fixture.host.create_delay.lock().unwrap() = Duration::from_secs(1);
    let id = fixture.manager.create(&fixture.project.id, "Add a checkout page").unwrap().agent.id;
    fixture.wait_until(|| fixture.host.databases.lock().unwrap().iter().any(|line| line.starts_with("create "))).await;
    let worktree = fixture.manager.agent(&id).unwrap().worktree;

    fixture.manager.discard(&id).await.unwrap();

    fixture.wait_until(|| fixture.host.databases.lock().unwrap().iter().any(|line| line.starts_with("drop "))).await;
    fixture.wait_until(|| !worktree.exists() && !branches(&fixture).contains("vixen/")).await;
    assert!(fixture.manager.agent(&id).is_err());
}

#[tokio::test]
async fn a_save_that_waited_never_brings_back_an_older_version_or_a_discarded_agent() {
    let fixture = Fixture::new("saves");
    let id = fixture.manager.create(&fixture.project.id, "First task").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let file = fixture.manager.agent_file(&id);

    let older = fixture.manager.with_agent(&id, AgentManager::serialize).unwrap().unwrap();
    fixture.manager.update(&id, |saved| saved.agent.title = "Renamed".into()).unwrap();
    fixture.manager.write_saved(older);
    assert!(std::fs::read_to_string(&file).unwrap().contains("Renamed"), "the newer version stays");

    let late = fixture.manager.with_agent(&id, AgentManager::serialize).unwrap().unwrap();
    fixture.manager.discard(&id).await.unwrap();
    fixture.manager.write_saved(late);
    assert!(!file.exists(), "a discarded agent stays gone");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_paste_into_a_terminal_that_isnt_reading_never_blocks_vixen() {
    let fixture = Fixture::new("terminal-paste");
    let id = fixture.manager.create(&fixture.project.id, "Fix the login form").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.open_terminal(&id, 80, 24).unwrap();
    // The shell runs a program that never reads what's typed, so the terminal's input fills up.
    fixture.manager.write_terminal(&id, "sleep 600\n").unwrap();

    let manager = fixture.manager.clone();
    let agent = id.clone();
    let typing = tokio::task::spawn_blocking(move || {
        let line = format!("{}\n", "x".repeat(1023));
        for _ in 0..1024 {
            manager.write_terminal(&agent, &line).unwrap();
        }
        // Still answers while the paste waits.
        manager.resize_terminal(&agent, 100, 30).unwrap();
    });
    tokio::time::timeout(Duration::from_secs(10), typing).await.expect("typing returned at once").unwrap();
    fixture.manager.close_terminal(&id);
    fixture.wait_until(|| terminal_exited(&fixture, &id)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn keeping_the_mac_awake_and_showing_agents_at_once_never_deadlock() {
    let fixture = Fixture::new("awake-locks");
    let id = fixture.manager.create(&fixture.project.id, "First task").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.options.lock().unwrap().keep_awake = true;

    let (done, finished) = std::sync::mpsc::channel();
    let awake = fixture.manager.clone();
    let shown = fixture.manager.clone();
    let done_too = done.clone();
    std::thread::spawn(move || {
        for _ in 0..20_000 {
            awake.wants_awake();
        }
        let _ = done.send(());
    });
    std::thread::spawn(move || {
        for _ in 0..20_000 {
            shown.emit_agent(&id);
        }
        let _ = done_too.send(());
    });
    tokio::task::spawn_blocking(move || {
        for _ in 0..2 {
            finished.recv_timeout(Duration::from_secs(30)).expect("the threads finished: no deadlock");
        }
    })
    .await
    .unwrap();
}

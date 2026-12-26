//! Side conversations, by the rules at the top of `agents/side.rs`: a question beside a task
//! leaves the task alone, only reads, and never outlives its task unseen.

use super::*;

/// What a task is that a side question may not change: its session, status, messages and the rest.
fn untouched(fixture: &Fixture, id: &str) -> Value {
    fixture.manager.with_agent(id, |saved| json!({ "agent": saved.agent, "transcript": saved.transcript.entries })).unwrap()
}

/// A task in the middle of its reply, with a worktree of its own.
async fn working(fixture: &Fixture) -> String {
    let id = fixture.manager.create(&fixture.project.id, "Fix the login").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send_from_user(&id, "please-hang on it", &[]).unwrap();
    fixture.wait_until(|| matches!(fixture.manager.transcript(&id).unwrap().last(), Some(Entry::Assistant { live: true, .. }))).await;
    // Measured after its first turn: that settles before anything is compared.
    let _ = fixture.manager.measure(&id).await;
    id
}

/// The lines Vixen wrote to every fake Claude.
fn told(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap_or_default().lines().map(str::to_string).collect()
}

fn ask(fixture: &Fixture, id: &str, question: &str) -> String {
    fixture.manager.ask_side(id, question).unwrap().agent.id
}

fn turns(manager: &AgentManager, id: &str) -> usize {
    kinds(&manager.transcript(id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count()
}

fn is_running(fixture: &Fixture, id: &str) -> bool {
    fixture.manager.running.lock().unwrap().contains_key(id)
}

#[tokio::test]
async fn a_side_question_is_answered_while_the_task_works_and_leaves_it_as_it_was() {
    let fixture = Fixture::new("side");
    let main = working(&fixture).await;
    let before = untouched(&fixture, &main);
    let files = git::fingerprint(&fixture.agent(&main).agent.worktree).unwrap();

    let side = ask(&fixture, &main, "Why this approach?");
    let view = fixture.wait_for(&side, AgentStatus::Idle).await;

    assert_eq!(untouched(&fixture, &main), before, "not a word, not a status");
    assert_eq!(git::fingerprint(&fixture.agent(&main).agent.worktree).unwrap(), files);
    assert_eq!(view.agent.side_of.as_deref(), Some(main.as_str()));
    let transcript = fixture.manager.transcript(&side).unwrap();
    assert_eq!(kinds(&transcript), ["user", "assistant", "turn_ended"]);
    assert!(matches!(&transcript[0], Entry::User { text, .. } if text == "Why this approach?"), "only what the user typed shows");

    let asked = told(&fixture).into_iter().find(|line| line.contains("Why this approach?")).unwrap();
    assert!(asked.contains("Background, not a request") && asked.contains("The user: Fix the login") && asked.contains("(still writing): Halfway through"), "{asked}");
    let log = fixture.log();
    let started = log.lines().rfind(|line| line.contains("--append-system-prompt")).unwrap();
    assert!(!started.contains("--resume") && !started.contains("--fork-session"), "a session of its own: {started}");
    assert!(started.contains("--strict-mcp-config") && started.contains("--disallowedTools=Edit,Write") && started.contains("in a side conversation"), "{started}");
    assert!(started.contains(&fixture.agent(&main).agent.worktree.display().to_string()), "it reads the task's worktree: {started}");
}

#[tokio::test]
async fn a_follow_up_goes_to_the_same_conversation_without_the_snapshot_again() {
    let fixture = Fixture::new("side-follow-up");
    let main = working(&fixture).await;
    let side = ask(&fixture, &main, "Why this approach?");
    fixture.wait_for(&side, AgentStatus::Idle).await;
    assert_eq!(ask(&fixture, &main, "And the tests?"), side);
    fixture.wait_until(|| turns(&fixture.manager, &side) == 2).await;
    let asked = told(&fixture).into_iter().find(|line| line.contains("And the tests?")).unwrap();
    assert!(!asked.contains("Background"), "{asked}");
}

#[tokio::test]
async fn a_side_conversation_changes_nothing_and_gets_no_worktree() {
    let fixture = Fixture::new("side-reads");
    let main = working(&fixture).await;
    let worktree = fixture.agent(&main).agent.worktree;
    let files = git::fingerprint(&worktree).unwrap();
    let side = ask(&fixture, &main, "please-change a file");
    fixture.wait_until(|| told(&fixture).iter().filter(|line| line.contains(r#""behavior":"deny""#) && line.contains("which only reads")).count() == 2).await;
    fixture.wait_for(&side, AgentStatus::Idle).await;
    fixture.manager.ask_side(&main, "please-ask to run something").unwrap();
    fixture.wait_until(|| turns(&fixture.manager, &side) == 2).await;
    fixture.manager.ask_side(&main, "please-list the files").unwrap();
    fixture.wait_until(|| turns(&fixture.manager, &side) == 3).await;
    assert!(told(&fixture).last().unwrap().contains(r#""behavior":"allow""#), "a command that looks runs");

    let agent = fixture.agent(&side).agent;
    assert!(agent.looking && agent.base_commit.is_empty() && !agent.worktree.join(".git").exists() && !agent.worktree.join("made.txt").exists());
    assert!(fixture.manager.set_up_now(&side).await.unwrap_err().contains("only reads"));
    assert_eq!(git::fingerprint(&worktree).unwrap(), files);
    assert!(!kinds(&fixture.manager.transcript(&side).unwrap()).contains(&"permission"), "refused without asking the user");
}

#[tokio::test]
async fn a_side_question_takes_no_room_shows_in_no_count_and_isnt_searched() {
    let fixture = Fixture::new("side-room");
    fixture.manager.set_options(AgentOptions { max_agents: Some(1), ..AgentOptions::default() });
    let main = working(&fixture).await;
    let waiting = fixture.manager.create(&fixture.project.id, "Next in line").unwrap().agent.id;
    let before = fixture.manager.attention_count();
    let side = ask(&fixture, &main, "Whatisthisabout?");
    fixture.wait_for(&side, AgentStatus::Idle).await;
    assert_eq!(fixture.agent(&waiting).agent.status, AgentStatus::Queued, "the queue waits for the task, as it did");
    assert_eq!(fixture.manager.attention_count(), before);
    assert!(fixture.manager.search_conversations("Whatisthisabout").is_empty());
    assert!(!fixture.host.notifications.lock().unwrap().iter().any(|(title, _)| title.contains("Whatisthisabout")));
}

#[tokio::test]
async fn two_questions_at_once_open_one_conversation() {
    let fixture = Fixture::new("side-twice");
    let main = working(&fixture).await;
    let asked: Vec<_> = ["One?", "Two?"]
        .map(|question| {
            let (manager, main) = (fixture.manager.clone(), main.clone());
            tokio::task::spawn_blocking(move || manager.ask_side(&main, question).unwrap().agent.id)
        })
        .into_iter()
        .collect();
    let mut ids = Vec::new();
    for asked in asked {
        ids.push(asked.await.unwrap());
    }
    assert_eq!(ids[0], ids[1]);
    fixture.wait_until(|| turns(&fixture.manager, &ids[0]) == 2).await;
    assert_eq!(fixture.manager.views().len(), 2);
}

#[tokio::test]
async fn asking_while_vixen_lists_its_agents_never_has_the_two_wait_for_each_other() {
    let fixture = Fixture::new("side-locks");
    let main = working(&fixture).await;
    let side = ask(&fixture, &main, "Why this approach?");
    fixture.wait_for(&side, AgentStatus::Idle).await;
    let (done, finished) = std::sync::mpsc::channel();
    let (asking, listing) = (fixture.manager.clone(), fixture.manager.clone());
    let listed = done.clone();
    std::thread::spawn(move || {
        (0..5_000).for_each(|_| asking.catch_up(&side));
        let _ = done.send(());
    });
    std::thread::spawn(move || {
        (0..5_000).for_each(|_| drop(listing.views()));
        let _ = listed.send(());
    });
    for _ in 0..2 {
        finished.recv_timeout(Duration::from_secs(30)).expect("each waits for a lock the other holds");
    }
}

#[tokio::test]
async fn the_tasks_turn_ending_while_a_question_is_asked_disturbs_neither() {
    let fixture = Fixture::new("side-turn-ends");
    let main = working(&fixture).await;
    let (manager, id) = (fixture.manager.clone(), main.clone());
    let asking = tokio::task::spawn_blocking(move || manager.ask_side(&id, "Why?").unwrap().agent.id);
    fixture.manager.stop(&main).unwrap();
    let side = asking.await.unwrap();
    fixture.wait_for(&main, AgentStatus::Idle).await;
    fixture.wait_for(&side, AgentStatus::Idle).await;
    assert_eq!((turns(&fixture.manager, &main), turns(&fixture.manager, &side)), (2, 1));
    fixture.manager.send_from_user(&main, "Carry on", &[]).unwrap();
    fixture.wait_until(|| turns(&fixture.manager, &main) == 3).await;
}

#[tokio::test]
async fn kept_as_a_task_it_goes_on_in_its_own_worktree_when_it_changes_something() {
    let fixture = Fixture::new("side-keep");
    fixture.manager.set_options(AgentOptions { budget_usd: Some(5.0), permission_mode: "acceptEdits".into(), ..AgentOptions::default() });
    let main = working(&fixture).await;
    let side = ask(&fixture, &main, "Why this approach?");
    fixture.wait_for(&side, AgentStatus::Idle).await;
    let before = untouched(&fixture, &main);
    let kept = fixture.manager.keep_side(&side).unwrap().agent;
    assert_eq!((kept.side_of, kept.budget_usd), (None, Some(5.0)));
    assert!(fixture.manager.keep_side(&side).unwrap_err().contains("already"));

    fixture.manager.send_from_user(&side, "please-change a file", &[]).unwrap();
    fixture.wait_until(|| turns(&fixture.manager, &side) == 2).await;
    let agent = fixture.agent(&side).agent;
    assert!(!agent.looking && agent.worktree.join("made.txt").exists(), "{:?}", fixture.manager.transcript(&side));
    assert!(told(&fixture).iter().any(|line| line.contains("now a task of its own")), "it hears so");
    assert!(last_start(&fixture.log()).contains("--resume sess-1"), "with its history");
    assert_eq!(untouched(&fixture, &main), before);
    let another = ask(&fixture, &main, "Something else?");
    assert_ne!(another, side, "the task can have a new one");
}

#[tokio::test]
async fn kept_during_a_turn_the_turn_goes_on_and_still_only_reads() {
    let fixture = Fixture::new("side-keep-busy");
    let main = working(&fixture).await;
    // Waits for the user, in the middle of its turn.
    let side = ask(&fixture, &main, "please-peek at a file");
    fixture.wait_for(&side, AgentStatus::NeedsYou).await;
    fixture.manager.keep_side(&side).unwrap();
    assert!(is_running(&fixture, &side), "its turn goes on");
    assert!(fixture.manager.only_reads(&side));
    fixture.manager.answer_permission(&side, "req-1", true).unwrap();
    fixture.wait_for(&side, AgentStatus::Idle).await;
    fixture.manager.send_from_user(&side, "Go on", &[]).unwrap();
    fixture.wait_until(|| turns(&fixture.manager, &side) == 2).await;
    assert!(!fixture.manager.only_reads(&side), "its next turn is a task's");
}

#[tokio::test]
async fn archiving_or_discarding_the_task_stops_its_side_agent_and_keeps_the_conversation() {
    for discard in [false, true] {
        let fixture = Fixture::new(if discard { "side-discard" } else { "side-archive" });
        let main = working(&fixture).await;
        let side = ask(&fixture, &main, "please-peek at a file");
        fixture.wait_for(&side, AgentStatus::NeedsYou).await;
        let pid = fixture.manager.running.lock().unwrap()[&side].pid;
        if discard {
            fixture.manager.discard(&main).await.unwrap()
        } else {
            fixture.manager.archive(&main).await.unwrap()
        };

        assert!(!is_running(&fixture, &side));
        fixture.wait_until(|| !crate::process::alive(pid)).await;
        let view = fixture.agent(&side);
        assert_eq!((view.agent.side_of, view.agent.status, view.pending_permissions), (None, AgentStatus::Idle, 0));
        assert!(view.agent.interrupted, "it can be continued");
        assert!(fixture.manager.ask_side(&main, "Still there?").is_err());
        fixture.manager.send_from_user(&side, "Go on", &[]).unwrap();
        fixture.wait_until(|| turns(&fixture.manager, &side) == 1).await;
    }
}

#[tokio::test]
async fn an_agent_that_cant_start_keeps_the_question_and_the_snapshot_for_the_next_try() {
    let fixture = Fixture::new("side-fails");
    let main = working(&fixture).await;
    let before = untouched(&fixture, &main);
    let (claude, away) = (fixture.test.root.join("fake-claude"), fixture.test.root.join("away"));
    std::fs::rename(&claude, &away).unwrap();
    let side = fixture.manager.ask_side(&main, "Why?").unwrap().agent;
    assert_eq!(side.status, AgentStatus::Failed, "the conversation opens and says what went wrong");
    assert_eq!(untouched(&fixture, &main), before);
    std::fs::rename(&away, &claude).unwrap();
    assert_eq!(ask(&fixture, &main, "Why, again?"), side.id);
    fixture.wait_for(&side.id, AgentStatus::Idle).await;
    assert!(told(&fixture).iter().any(|line| line.contains("Why, again?") && line.contains("The user: Fix the login")));
}

#[tokio::test]
async fn what_it_spends_counts_towards_the_tasks_limit_and_a_refused_question_opens_nothing() {
    let fixture = Fixture::new("side-budget");
    fixture.manager.set_options(AgentOptions { budget_usd: Some(1.0), ..AgentOptions::default() });
    let main = fixture.manager.create(&fixture.project.id, "please-spend-40").unwrap().agent.id;
    fixture.wait_for(&main, AgentStatus::Idle).await;
    // The snapshot quotes the task's own message, which the fake would act on.
    fixture.manager.update(&main, |saved| saved.transcript = Transcript::default()).unwrap();
    let side = ask(&fixture, &main, "please-spend-60");
    assert!(last_start(&fixture.log()).contains("--max-budget-usd 0.60"), "what the task has left: {}", fixture.log());
    fixture.wait_for(&side, AgentStatus::Idle).await;

    assert_eq!(fixture.manager.allowance(&main), Some((1.0, 1.0)));
    assert!((fixture.agent(&main).agent.cost_usd - 0.4).abs() < 1e-9, "the task's own cost stays its own");
    assert_eq!(fixture.manager.task_of(&side).0, main, "the usage history counts it to the task");
    assert!(fixture.manager.ask_side(&main, "More?").unwrap_err().contains("$1.00 limit"));
    assert!(fixture.manager.send_from_user(&main, "More", &[]).unwrap_err().contains("limit"));
    fixture.manager.raise_budget(&main, 1.0).unwrap();
    assert_eq!(fixture.manager.allowance(&side), Some((2.0, 1.0)));
    // Its process was told what was left before: it starts again, with what there is now.
    assert_eq!(ask(&fixture, &main, "More?"), side);
    fixture.wait_until(|| last_start(&fixture.log()).contains("--max-budget-usd 1.00")).await;
    fixture.wait_for(&side, AgentStatus::Idle).await;

    fixture.manager.discard(&side).await.unwrap();
    fixture.manager.update(&main, |saved| saved.agent.budget_usd = Some(0.1)).unwrap();
    assert!(fixture.manager.ask_side(&main, "More?").is_err());
    assert_eq!(fixture.manager.views().len(), 1, "nothing half open");
}

#[tokio::test]
async fn a_restart_keeps_the_conversation_beside_its_task_and_frees_one_whose_task_is_gone() {
    let fixture = Fixture::new("side-restart");
    let main = working(&fixture).await;
    let side = ask(&fixture, &main, "Why?");
    fixture.wait_for(&side, AgentStatus::Idle).await;
    // The end of the turn shows a moment before it's on disk.
    let file = fixture.test.root.join("data/agents").join(format!("{side}.json"));
    fixture.wait_until(|| std::fs::read_to_string(&file).is_ok_and(|saved| saved.contains("turn_ended"))).await;
    fixture.manager.stop_all();

    let again = Fixture::manager(&fixture.test, fixture.host.clone());
    assert_eq!(again.agent(&side).unwrap().side_of.as_deref(), Some(main.as_str()));
    assert_eq!(again.ask_side(&main, "And now?").unwrap().agent.id, side, "it's found again");
    let deadline = std::time::Instant::now() + WAIT_LIMIT;
    while turns(&again, &side) < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(turns(&again, &side), 2);
    again.stop_all();

    // Vixen closed right after the task's file went, before its side conversation was kept.
    std::fs::remove_file(fixture.test.root.join("data/agents").join(format!("{main}.json"))).unwrap();
    let after = Fixture::manager(&fixture.test, fixture.host.clone());
    let kept = after.agent(&side).unwrap();
    assert_eq!(kept.side_of, None, "it's in the task list");
    assert!(kinds(&after.transcript(&side).unwrap()).starts_with(&["user", "assistant", "turn_ended"]));
    after.stop_all();
}

#[tokio::test]
async fn agents_saved_before_side_conversations_still_load() {
    let fixture = Fixture::new("side-old-file");
    let id = fixture.manager.create(&fixture.project.id, "Hello").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.stop_all();
    let file = fixture.test.root.join("data/agents").join(format!("{id}.json"));
    let mut saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    // As the version before wrote it.
    assert!(saved["agent"].as_object_mut().unwrap().remove("side_of").is_some());
    assert!(saved.as_object_mut().unwrap().remove("background").is_some());
    std::fs::write(&file, saved.to_string()).unwrap();
    let again = Fixture::manager(&fixture.test, fixture.host.clone());
    assert_eq!(again.agent(&id).unwrap().side_of, None);
    again.stop_all();
}

#[tokio::test]
async fn an_engine_side_conversation_only_reads_in_the_tasks_worktree() {
    let api = MockApi::start(vec![
        (200, text_reply("Done.")),
        (200, tool_reply("", "Write", json!({ "file_path": "made.txt", "content": "x" }))),
        (200, tool_reply("", "Bash", json!({ "command": "touch made.txt" }))),
        (200, tool_reply("", "Read", json!({ "file_path": "only-here.txt" }))),
        (200, text_reply("It says so.")),
    ])
    .await;
    let fixture = Fixture::new("side-engine");
    fixture.manager.set_options(AgentOptions { permission_mode: "allowAll".into(), ..api.options() });
    let main = fixture.manager.create_with(&fixture.project.id, "Start", Some(on_test("gpt-test")), None).unwrap().agent.id;
    let worktree = fixture.wait_for(&main, AgentStatus::Idle).await.agent.worktree;
    std::fs::write(worktree.join("only-here.txt"), "the task's own words\n").unwrap();

    let side = ask(&fixture, &main, "What does it say?");
    fixture.wait_until(|| api.count() >= 5).await;
    let view = fixture.wait_for(&side, AgentStatus::Idle).await;
    assert!(api.request(1).to_string().contains("Background, not a request"));
    assert!(!api.request(1)["tools"].to_string().contains(r#""name":"Write""#), "not offered");
    assert!(api.request(2).to_string().contains("which only reads"), "nor allowed");
    assert!(api.request(3).to_string().contains("only commands that look run"));
    assert!(api.request(4).to_string().contains("the task's own words"));
    assert!(!worktree.join("made.txt").exists() && !view.agent.worktree.join("made.txt").exists() && view.agent.looking);
}

#[tokio::test]
async fn vixens_tools_that_change_things_are_neither_offered_to_a_side_conversation_nor_run() {
    for vixen_tools in [false, true] {
        let fixture = Fixture::new(&format!("side-hub-{vixen_tools}"));
        let (hub, port) = with_hub(&fixture, vixen_tools).await;
        let main = working(&fixture).await;
        let side = ask(&fixture, &main, "Why?");
        fixture.wait_for(&side, AgentStatus::Idle).await;
        let token = hub.token_for(&side);

        let offered = tool_names(port, &token).await;
        assert!(offered.iter().any(|name| name == "mail_list"), "{offered:?}");
        for name in ["Write", "Edit", "service_start", "mail_clear", "mail_wait", "database_create", "task_start", "browser_open"] {
            assert!(!offered.iter().any(|offered| offered == name), "{name}: {offered:?}");
        }
        for (name, arguments) in [
            ("Write", json!({ "file_path": "made.txt", "content": "x" })),
            ("Bash", json!({ "command": "touch made.txt" })),
            ("dev_server", json!({ "action": "start" })),
            ("task_start", json!({ "task": "please-write" })),
        ] {
            let answer = mcp(port, &token, "tools/call", json!({ "name": name, "arguments": arguments })).await;
            assert!(answer.to_string().contains("side conversation"), "{name}: {answer}");
        }
        let environment = mcp(port, &token, "tools/call", json!({ "name": "environment", "arguments": {} })).await;
        let worktree = fixture.agent(&main).agent.worktree;
        assert!(environment.to_string().contains(&worktree.display().to_string()), "it looks at the task's app: {environment}");
        assert!(!worktree.join("made.txt").exists() && fixture.agent(&side).agent.looking);
        assert_eq!(fixture.manager.views().len(), 2);
    }
}

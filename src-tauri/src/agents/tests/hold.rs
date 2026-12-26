//! Tasks on hold and snoozed: what stops, what stays, what brings one back, and what doesn't.

use super::*;

/// `seconds` after a morning in 2026.
fn at(seconds: i64) -> Stamp {
    Stamp::from_millis(1_797_325_445_000 + seconds * 1000).unwrap()
}

/// A task whose first turn is over.
async fn idle(fixture: &Fixture, prompt: &str) -> String {
    let id = fixture.manager.create(&fixture.project.id, prompt).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    id
}

async fn hold(fixture: &Fixture, id: &str) {
    assert_eq!(fixture.manager.hold(id, None, at(0)).await, Ok(None));
    assert!(is_held(fixture, id));
}

fn is_held(fixture: &Fixture, id: &str) -> bool {
    fixture.manager.is_on_hold(id)
}

fn turns(fixture: &Fixture, id: &str) -> usize {
    fixture.manager.transcript(id).unwrap().iter().filter(|entry| matches!(entry, Entry::TurnEnded { .. })).count()
}

fn told(fixture: &Fixture, id: &str) -> Vec<String> {
    user_texts(&fixture.manager.transcript(id).unwrap())
}

/// How often the user was told a snooze ended.
fn snoozes_told(fixture: &Fixture) -> usize {
    fixture.host.alerts.lock().unwrap().iter().filter(|(alert, body)| *alert == Alert::SnoozeOver && body == "Its snooze is over.").count()
}

fn dev_command(fixture: &Fixture, command: &str) {
    let settings = setup::ProjectSettings { dev_command: command.into(), ..setup::ProjectSettings::default() };
    fixture.manager.save_project_settings(&fixture.project.id, settings).unwrap();
}

const SERVER: &str = "exec python3 -m http.server $PORT --bind 127.0.0.1";

#[tokio::test]
async fn holding_stops_the_agent_and_its_app_and_changes_nothing_else() {
    let fixture = Fixture::new("hold");
    dev_command(&fixture, SERVER);
    let id = idle(&fixture, "please-write a file").await;
    fixture.manager.start_dev_server(&id).unwrap();
    let agent_pid = fixture.manager.running.lock().unwrap()[&id].pid;
    let app_pid = fixture.manager.dev.lock().unwrap()[&id].pid;
    let before = fixture.agent(&id).agent;
    let files = || git::fingerprint(&before.worktree).unwrap();
    let (was, commit, said) = (files(), git::run(&before.worktree, &["rev-parse", &before.branch]).unwrap(), fixture.manager.transcript(&id).unwrap().len());

    hold(&fixture, &id).await;

    assert!(!crate::process::group_alive(agent_pid) && !crate::process::group_alive(app_pid), "both are gone");
    let view = fixture.agent(&id);
    assert!(!view.running && !view.dev_server && !view.agent.unseen);
    assert_eq!((view.agent.status, &view.agent.worktree, &view.agent.branch, &view.agent.env), (AgentStatus::Idle, &before.worktree, &before.branch, &before.env));
    assert_eq!((files(), git::run(&before.worktree, &["rev-parse", &before.branch]).unwrap()), (was, commit));
    assert_eq!(fixture.manager.transcript(&id).unwrap().len(), said);
    assert!(!fixture.host.databases.lock().unwrap().iter().any(|done| done.starts_with("drop")));

    // Opening it doesn't start its app; brought back, it goes on as before.
    fixture.manager.set_options(AgentOptions { auto_start_dev_servers: true, ..AgentOptions::default() });
    fixture.manager.auto_start_dev_server(&id);
    assert!(!fixture.agent(&id).dev_server);
    fixture.manager.take_off_hold(&id).unwrap();
    assert!(!is_held(&fixture, &id));
    fixture.manager.take_off_hold(&id).unwrap();
    fixture.manager.send_from_user(&id, "Go on", &[]).unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert_eq!(fixture.manager.agent(&id).unwrap().session_id, before.session_id, "the same conversation");
}

#[tokio::test]
async fn a_task_that_is_busy_is_not_put_on_hold_and_says_what_to_do() {
    let fixture = Fixture::new("hold-busy");
    let id = fixture.manager.create(&fixture.project.id, "please-ask first").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    let refused = async |id: &str| fixture.manager.hold(id, None, at(0)).await.unwrap_err();
    assert!(refused(&id).await.contains("Answer or stop it"));
    fixture.manager.update(&id, |saved| saved.agent.status = AgentStatus::Working).unwrap();
    assert!(refused(&id).await.contains("Stop it, or wait"));
    fixture.manager.update(&id, |saved| saved.agent.status = AgentStatus::Preparing).unwrap();
    assert!(refused(&id).await.contains("once it's ready"));
    fixture.manager.update(&id, |saved| saved.agent.status = AgentStatus::Idle).unwrap();
    {
        let _committing = fixture.manager.start_git_work(&id, COMMITTING).await.unwrap();
        assert_eq!(refused(&id).await, COMMITTING);
    }
    fixture.manager.settling.lock().unwrap().insert(id.clone());
    assert!(refused(&id).await.contains("updating this task's branch"));
    fixture.manager.settling.lock().unwrap().remove(&id);
    assert!(fixture.manager.hold(&id, Some(at(0)), at(0)).await.unwrap_err().contains("still to come"));
    assert!(!is_held(&fixture, &id));
    assert!(fixture.manager.running.lock().unwrap().contains_key(&id), "a refused hold stops nothing");

    hold(&fixture, &id).await;
    fixture.manager.archive(&id).await.unwrap();
    assert_eq!(refused(&id).await, ARCHIVED);
    assert_eq!(fixture.manager.agent(&id).unwrap().on_hold, None, "the archive takes it over");
}

#[tokio::test]
async fn a_snooze_ends_once_at_its_time_unread_and_with_a_notification() {
    let fixture = Fixture::new("snooze");
    let id = idle(&fixture, "Look around").await;
    fixture.manager.hold(&id, Some(at(3600)), at(0)).await.unwrap();
    fixture.manager.end_snoozes(at(3599));
    assert!(is_held(&fixture, &id));
    assert_eq!(snoozes_told(&fixture), 0);

    fixture.manager.end_snoozes(at(3600));
    fixture.manager.end_snoozes(at(3630));
    let agent = fixture.agent(&id).agent;
    assert_eq!((agent.on_hold, agent.unseen, agent.status), (None, true, AgentStatus::Idle));
    assert_eq!(snoozes_told(&fixture), 1);
    assert_eq!(turns(&fixture, &id), 1, "it comes back without starting the agent");
}

#[tokio::test]
async fn bringing_a_task_back_by_hand_cancels_its_snooze() {
    let fixture = Fixture::new("snooze-cancelled");
    let id = idle(&fixture, "Look around").await;
    fixture.manager.hold(&id, Some(at(60)), at(0)).await.unwrap();
    fixture.manager.take_off_hold(&id).unwrap();
    // On hold again without a time: the first one's doesn't count for it.
    hold(&fixture, &id).await;
    fixture.manager.end_snoozes(at(3600));
    assert!(is_held(&fixture, &id));
    assert_eq!(snoozes_told(&fixture), 0);
}

#[tokio::test]
async fn a_snooze_due_while_vixen_was_closed_ends_once_when_it_next_looks() {
    let fixture = Fixture::new("snooze-closed");
    let (snoozed, held) = (idle(&fixture, "Look around").await, idle(&fixture, "Look again").await);
    fixture.manager.hold(&snoozed, Some(at(60)), at(0)).await.unwrap();
    hold(&fixture, &held).await;
    fixture.manager.stop_all();

    let reopened = Fixture::manager(&fixture.test, fixture.host.clone());
    assert!(reopened.is_on_hold(&snoozed) && reopened.is_on_hold(&held));
    reopened.end_snoozes(at(86_400));
    assert!(!reopened.is_on_hold(&snoozed) && reopened.is_on_hold(&held));
    drop(reopened);

    let again = Fixture::manager(&fixture.test, fixture.host.clone());
    again.end_snoozes(at(90_000));
    assert!(again.agent(&snoozed).unwrap().unseen);
    assert_eq!(snoozes_told(&fixture), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_snooze_that_ends_as_the_user_brings_it_back_ends_once() {
    let fixture = Fixture::new("snooze-race");
    let id = idle(&fixture, "Look around").await;
    fixture.manager.hold(&id, Some(at(60)), at(0)).await.unwrap();
    std::thread::scope(|scope| {
        for turn in 0..8 {
            let (manager, id) = (&fixture.manager, &id);
            scope.spawn(move || if turn == 4 { manager.take_off_hold(id).unwrap() } else { manager.end_snoozes(at(60)) });
        }
    });
    assert!(!is_held(&fixture, &id));
    assert!(snoozes_told(&fixture) <= 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_at_the_same_moment_as_a_hold_is_answered_and_never_leaves_a_held_task_working() {
    let fixture = Fixture::new("hold-race");
    let id = idle(&fixture, "Look around").await;
    for round in 0..12 {
        let (manager, task) = (fixture.manager.clone(), id.clone());
        let holding = tokio::spawn(async move { manager.hold(&task, None, at(round)).await });
        let (manager, task) = (fixture.manager.clone(), id.clone());
        let sending = tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(u64::try_from(round).unwrap() * 2));
            manager.send_from_user(&task, "Go on", &[])
        });
        sending.await.unwrap().unwrap();
        // Refused or not, depending on which came first.
        let _ = holding.await.unwrap();
        fixture
            .wait_until(|| {
                let agent = fixture.manager.agent(&id).unwrap();
                assert!(agent.on_hold.is_none() || agent.status == AgentStatus::Idle, "on hold and {:?}", agent.status);
                turns(&fixture, &id) == usize::try_from(round).unwrap() + 2
            })
            .await;
        fixture.wait_for(&id, AgentStatus::Idle).await;
        fixture.manager.take_off_hold(&id).unwrap();
    }
}

#[tokio::test]
async fn a_message_that_came_before_the_processes_were_taken_keeps_its_agent() {
    let fixture = Fixture::new("hold-late-stop");
    let id = idle(&fixture, "Look around").await;
    // Between a hold and its stopping of processes, a message ended the hold.
    fixture.manager.update(&id, |saved| saved.agent.status = AgentStatus::Working).unwrap();
    assert!(fixture.manager.take_processes(&id).is_empty());
    assert!(fixture.manager.running.lock().unwrap().contains_key(&id));
}

#[tokio::test]
async fn what_a_stopped_agent_still_says_doesnt_set_a_held_task_working() {
    let fixture = Fixture::new("hold-late-words");
    let id = idle(&fixture, "Look around").await;
    hold(&fixture, &id).await;
    with_check(&fixture, "touch checked.txt", 3);
    fixture.manager.record_event(&id, Event::Text("One more thing".into()));
    fixture.manager.record_event(&id, Event::TurnEnded { is_error: false, cost_usd: 0.0, tokens: Tokens::default(), duration_ms: 1, summary: String::new(), goes_on: false });
    assert!(fixture.manager.checks.lock().unwrap().is_empty(), "nor does it start the project's check");
    assert!(is_held(&fixture, &id));
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Idle);
}

#[tokio::test]
async fn an_app_that_ignores_being_stopped_is_killed_and_the_task_is_on_hold() {
    let fixture = Fixture::new("hold-stubborn");
    let ready = fixture.test.root.join("ready");
    dev_command(&fixture, &format!("trap '' TERM; touch '{}'; while true; do sleep 1; done", ready.display()));
    let id = idle(&fixture, "Look around").await;
    fixture.manager.start_dev_server(&id).unwrap();
    fixture.wait_until(|| ready.exists()).await;
    let pid = fixture.manager.dev.lock().unwrap()[&id].pid;
    hold(&fixture, &id).await;
    assert!(!crate::process::group_alive(pid));
    assert!(!fixture.agent(&id).dev_server);
}

#[tokio::test]
async fn a_hold_that_cant_be_saved_changes_and_stops_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("hold-unsaved");
    let id = idle(&fixture, "Look around").await;
    fixture.wait_until(|| fixture.agent(&id).agent.unseen).await;
    let folder = fixture.test.root.join("data").join("agents");
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    let refused = fixture.manager.hold(&id, None, at(0)).await;
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(refused.unwrap_err().starts_with("The task wasn't put on hold."));
    assert!(!is_held(&fixture, &id));
    let view = fixture.agent(&id);
    assert!(view.running && view.agent.unseen, "as it was");
}

#[tokio::test]
async fn a_team_goes_on_hold_and_comes_back_together() {
    let fixture = Fixture::new("hold-team");
    let (lead, worker) = lead_with_worker(&fixture).await;
    let refused = fixture.manager.hold(&worker, None, at(0)).await.unwrap_err();
    assert!(refused.contains("A worker goes on hold with its lead."), "{refused}");
    fixture.manager.update(&worker, |saved| saved.agent.status = AgentStatus::Working).unwrap();
    assert!(fixture.manager.hold(&lead, None, at(0)).await.unwrap_err().contains("“Tidy the readme” is working"));
    fixture.manager.update(&worker, |saved| saved.agent.status = AgentStatus::Idle).unwrap();

    hold(&fixture, &lead).await;
    assert!(is_held(&fixture, &worker));
    assert!(!fixture.agent(&lead).running && !fixture.agent(&worker).running);

    // A message to the worker brings the whole team back.
    fixture.manager.send_from_user(&worker, "Go on", &[]).unwrap();
    assert!(!is_held(&fixture, &lead) && !is_held(&fixture, &worker));
}

#[tokio::test]
async fn a_workers_report_waits_until_its_lead_is_back() {
    let fixture = Fixture::new("hold-report");
    let (lead, worker) = lead_with_worker(&fixture).await;
    let heard = told(&fixture, &lead).len();
    hold(&fixture, &lead).await;
    fixture.manager.update(&worker, |saved| saved.agent.unreported = true).unwrap();
    fixture.manager.report_after_turn(&worker);
    assert!(is_held(&fixture, &lead), "a report doesn't bring it back");
    assert!(fixture.manager.agent(&worker).unwrap().unreported, "nor is it lost");

    fixture.manager.take_off_hold(&lead).unwrap();
    fixture.wait_until(|| told(&fixture, &lead).len() == heard + 1).await;
    assert!(!fixture.manager.agent(&worker).unwrap().unreported);
}

#[tokio::test]
async fn a_queued_task_on_hold_isnt_started_until_its_back() {
    let fixture = Fixture::new("hold-queued");
    fixture.manager.set_options(AgentOptions { max_agents: Some(0), ..AgentOptions::default() });
    let held = fixture.manager.create(&fixture.project.id, "First").unwrap().agent.id;
    let next = fixture.manager.create(&fixture.project.id, "Second").unwrap().agent.id;
    hold(&fixture, &held).await;
    fixture.manager.set_options(AgentOptions::default());
    fixture.wait_for(&next, AgentStatus::Idle).await;
    assert_eq!((fixture.agent(&held).agent.status, is_held(&fixture, &held)), (AgentStatus::Queued, true));

    fixture.manager.take_off_hold(&held).unwrap();
    fixture.wait_for(&held, AgentStatus::Idle).await;
}

#[tokio::test]
async fn a_task_behind_one_on_hold_waits_for_its_merge_and_starting_a_held_one_brings_it_back() {
    let fixture = Fixture::new("hold-followed");
    let first = idle(&fixture, "please-write").await;
    let then = fixture.manager.create_picked(&fixture.project.id, "After it", Picks { after: Some(first.clone()), ..Picks::default() }).unwrap().agent.id;
    hold(&fixture, &first).await;
    hold(&fixture, &then).await;
    fixture.manager.start_queued();
    assert_eq!(fixture.agent(&then).agent.status, AgentStatus::Queued);

    // Merging by hand still works, and the one behind it stays on hold until it's back.
    fixture.manager.merge(&first, "Add made.txt").await.unwrap();
    assert!(is_held(&fixture, &then));
    assert_eq!(fixture.agent(&then).agent.status, AgentStatus::Queued);
    fixture.manager.start_now(&then).unwrap();
    assert!(!is_held(&fixture, &then));
    fixture.wait_for(&then, AgentStatus::Idle).await;
}

#[tokio::test]
async fn a_task_stopped_at_the_claude_limit_goes_on_only_once_its_back() {
    let fixture = Fixture::new("hold-limit");
    let id = idle(&fixture, "Work all night").await;
    let wait = serde_json::from_str(r#"{"until": 1}"#).unwrap();
    fixture.manager.update(&id, |saved| saved.agent.limit_wait = Some(wait)).unwrap();
    hold(&fixture, &id).await;
    fixture.manager.go_on_after_resets();
    assert!(fixture.manager.go_on_after_limit(&id).is_err());
    assert_eq!((turns(&fixture, &id), is_held(&fixture, &id)), (1, true));
    assert!(fixture.agent(&id).agent.limit_wait.is_some(), "it still waits");

    fixture.manager.take_off_hold(&id).unwrap();
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;

    // Continue now is the user's own word, so it brings the task back.
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.update(&id, |saved| saved.agent.limit_wait = Some(wait)).unwrap();
    hold(&fixture, &id).await;
    fixture.manager.continue_agent(&id).unwrap();
    assert!(!is_held(&fixture, &id));
}

#[tokio::test]
async fn merging_when_ready_pauses_on_hold_and_takes_its_step_after() {
    let fixture = Fixture::new("hold-merge");
    let id = idle(&fixture, "please-write").await;
    hold(&fixture, &id).await;
    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();
    fixture.manager.advance(&id).await;
    assert!(is_held(&fixture, &id) && !fixture.test.repo.join("made.txt").exists());

    fixture.manager.take_off_hold(&id).unwrap();
    fixture.wait_until(|| fixture.manager.agent(&id).is_err()).await;
    assert!(fixture.test.repo.join("made.txt").exists(), "merged once it was back");
}

#[tokio::test]
async fn a_task_that_owed_no_step_isnt_merged_for_coming_back() {
    let fixture = Fixture::new("hold-no-merge");
    let id = idle(&fixture, "please-write").await;
    // Its last turn was stopped, say, so nothing asked for a step.
    fixture.manager.update(&id, |saved| saved.agent.merge_when_ready.on = true).unwrap();
    hold(&fixture, &id).await;
    fixture.manager.take_off_hold(&id).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(fixture.manager.agent(&id).is_ok() && !fixture.test.repo.join("made.txt").exists());
}

#[tokio::test]
async fn a_reviewers_verdict_waits_for_the_task_to_be_back() {
    let fixture = Fixture::new("hold-verdict");
    let id = idle(&fixture, "please-write").await;
    let reviewer = fixture.manager.review(&id).unwrap().agent.id;
    fixture.wait_for(&reviewer, AgentStatus::Idle).await;
    fixture
        .manager
        .update(&id, |saved| saved.agent.merge_when_ready = auto_merge::MergeWhenReady { on: true, review: true, reviewer: Some(reviewer.clone()), ..Default::default() })
        .unwrap();
    hold(&fixture, &id).await;
    fixture.manager.ready(&reviewer);
    fixture.wait_until(|| fixture.manager.agent(&id).unwrap().on_hold.is_some_and(|hold| hold.owes_step)).await;
    assert!(fixture.manager.pass_review(&reviewer, Sender::ByItself).is_err(), "one already on its way is refused too");
    assert_eq!((turns(&fixture, &id), is_held(&fixture, &id)), (1, true));

    // It asked for changes, which the agent makes once it's back; the next review approves.
    fixture.manager.take_off_hold(&id).unwrap();
    fixture.wait_until(|| fixture.manager.agent(&id).is_err()).await;
    assert!(fixture.test.repo.join("approve.txt").exists());
}

#[tokio::test]
async fn asking_for_a_review_brings_a_task_back() {
    let fixture = Fixture::new("hold-review");
    let id = idle(&fixture, "please-write").await;
    hold(&fixture, &id).await;
    assert!(fixture.manager.start_review(&id).is_err(), "Vixen doesn't start one by itself");
    assert!(fixture.manager.children(&id).is_empty());
    let reviewer = fixture.manager.review(&id).unwrap().agent.id;
    assert!(!is_held(&fixture, &id));
    fixture.wait_for(&reviewer, AgentStatus::Idle).await;
}

#[tokio::test]
async fn a_held_tasks_branch_follows_its_stack_only_once_its_back() {
    let fixture = Fixture::new("hold-stack");
    let below = idle(&fixture, "please-write").await;
    let above = fixture.manager.create_picked(&fixture.project.id, "Look around", stacked_on(&below)).unwrap().agent.id;
    let worktree = fixture.wait_for(&above, AgentStatus::Idle).await.agent.worktree;
    hold(&fixture, &above).await;
    fixture.manager.discard(&below).await.unwrap();
    fixture.manager.settle_when_idle(&above).await;
    assert!(worktree.join("made.txt").exists(), "its files stay as they are");
    assert!(is_held(&fixture, &above) && fixture.manager.agent(&above).unwrap().restack.drop.is_some());

    fixture.manager.take_off_hold(&above).unwrap();
    fixture.wait_until(|| fixture.manager.agent(&above).is_ok_and(|agent| agent.restack.is_empty())).await;
    assert!(!worktree.join("made.txt").exists());
}

#[tokio::test]
async fn news_on_its_pull_request_brings_a_task_back_and_silence_doesnt() {
    let fixture = Fixture::new("hold-news");
    let (root, id) = task_to_merge_on_github(&fixture, "please-write").await;
    hold(&fixture, &id).await;
    fixture.manager.check_pull_requests().await;
    assert!(is_held(&fixture, &id), "nothing new");

    let failed = json!({"state": "OPEN", "headRefOid": "abc", "reviews": [], "comments": [], "reviewDecision": "",
        "statusCheckRollup": [{"name": "tests", "status": "COMPLETED", "conclusion": "FAILURE"}]});
    std::fs::write(root.join("pr.json"), failed.to_string()).unwrap();
    fixture.manager.check_pull_requests().await;
    assert!(!is_held(&fixture, &id));
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert!(told(&fixture, &id)[1].contains("“tests” failed"));

    // News the agent can't take, as it spent its limit, is for the user.
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.update(&id, |saved| saved.agent.budget_usd = Some(0.0)).unwrap();
    hold(&fixture, &id).await;
    std::fs::write(root.join("pr.json"), failed.to_string().replace("tests", "lint")).unwrap();
    fixture.manager.check_pull_requests().await;
    let agent = fixture.agent(&id).agent;
    assert!(agent.on_hold.is_none() && agent.unseen);
}

#[tokio::test]
async fn a_held_task_closed_on_github_comes_back_and_one_isnt_archived_by_itself() {
    let fixture = Fixture::new("hold-github");
    let (root, id) = task_to_merge_on_github(&fixture, "please-write").await;
    hold(&fixture, &id).await;
    pr_in(&root, "CLOSED", "abc");
    fixture.manager.check_pull_requests().await;
    let agent = fixture.agent(&id).agent;
    assert!(agent.on_hold.is_none() && agent.unseen);

    // Merged, but put on hold before Vixen got to archive it.
    hold(&fixture, &id).await;
    fixture
        .manager
        .update(&id, |saved| {
            saved.agent.merged = true;
            saved.agent.pull_request_watch.state = "MERGED".into();
            saved.agent.pull_request_watch.archive = true;
        })
        .unwrap();
    fixture.manager.archive_merged_on_github().await;
    assert!(is_held(&fixture, &id) && agent.worktree.exists());
    fixture.manager.take_off_hold(&id).unwrap();
    fixture.manager.archive_merged_on_github().await;
    assert!(fixture.manager.is_archived(&id));
}

#[test]
fn a_task_saved_before_there_was_a_hold_loads_without_one_and_a_hold_reads_back() {
    let old = r#"{"agent":{"id":"a1","project_id":"p1","title":"Old","branch":"vixen/old","worktree":"/tmp/old","base_branch":"main","base_commit":"abc","session_id":null,"status":"idle","error":null,"cost_usd":0.0,"unseen":false,"pinned":true,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"},"transcript":{"entries":[]}}"#;
    let old: Saved = serde_json::from_str(old).unwrap();
    assert!(old.agent.on_hold.is_none() && old.agent.pinned);
    let bare: super::super::hold::OnHold = serde_json::from_str(r#"{"at":"2026-12-15T10:04:05+01:00"}"#).unwrap();
    assert_eq!((bare.until, bare.owes_step), (None, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_is_reported_once_however_many_look_at_the_same_moment() {
    let fixture = Fixture::new("report-once");
    let (lead, worker) = lead_with_worker(&fixture).await;
    for _ in 0..10 {
        fixture.wait_for(&lead, AgentStatus::Idle).await;
        let heard = told(&fixture, &lead).len();
        fixture.manager.update(&worker, |saved| saved.agent.unreported = true).unwrap();
        for _ in 0..8 {
            fixture.manager.report_soon(&lead);
        }
        fixture.wait_until(|| told(&fixture, &lead).len() > heard).await;
        fixture.wait_for(&lead, AgentStatus::Idle).await;
        assert_eq!(told(&fixture, &lead).len(), heard + 1);
    }
}

#[tokio::test]
async fn a_workers_report_waits_until_the_git_step_on_its_lead_is_done() {
    let fixture = Fixture::new("report-git-work");
    let (lead, worker) = lead_with_worker(&fixture).await;
    let heard = told(&fixture, &lead).len();
    let committing = fixture.manager.start_git_work(&lead, super::super::COMMITTING).await.unwrap();
    fixture.manager.update(&worker, |saved| saved.agent.unreported = true).unwrap();
    fixture.manager.report_after_turn(&worker);
    assert!(fixture.manager.agent(&worker).unwrap().unreported, "it isn't lost");
    assert_eq!(told(&fixture, &lead).len(), heard);

    drop(committing);
    fixture.wait_until(|| told(&fixture, &lead).len() == heard + 1).await;
    assert!(!fixture.manager.agent(&worker).unwrap().unreported);
}

#[tokio::test]
async fn a_lead_that_spent_its_limit_hears_of_its_workers_once_its_allowed_more() {
    let fixture = Fixture::new("report-over-limit");
    let (lead, worker) = lead_with_worker(&fixture).await;
    let before = told(&fixture, &lead).len();
    fixture
        .manager
        .update(&lead, |saved| {
            saved.agent.budget_usd = Some(0.01);
            saved.agent.cost_usd = 0.02;
        })
        .unwrap();
    fixture.manager.update(&worker, |saved| saved.agent.unreported = true).unwrap();
    fixture.manager.report_after_turn(&worker);
    assert!(fixture.manager.agent(&worker).unwrap().unreported, "it isn't lost");

    fixture.manager.raise_budget(&lead, 5.0).unwrap();
    fixture.wait_until(|| told(&fixture, &lead).len() == before + 1).await;
    assert!(!fixture.manager.agent(&worker).unwrap().unreported);
}

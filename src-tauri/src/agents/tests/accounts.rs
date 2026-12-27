//! Several Claude accounts: moving a task the limit stopped to another one, what brings it back
//! when that fails, and each account's own limit.

use super::limits::{make_due, reset, stopped, turns, use_up, waits, went_on};
use super::*;
use crate::agents::{account_switch, limits as claude_limits};

/// The config folder of an account in the fixture.
fn folder(fixture: &Fixture, account: &str) -> PathBuf {
    if account.is_empty() { fixture.test.root.join("claude-config") } else { fixture.test.root.join("data/claude-accounts").join(account) }
}

/// Tell the fake Claude Code how `account` behaves: `signed-in`, `limited`, `refuses` or `hold`.
fn set(fixture: &Fixture, account: &str, what: &str, value: &str) {
    std::fs::write(folder(fixture, account).join(what), value).unwrap();
}

fn unset(fixture: &Fixture, account: &str, what: &str) {
    std::fs::remove_file(folder(fixture, account).join(what)).unwrap();
}

/// An extra account that's signed in.
fn account(fixture: &Fixture, name: &str) -> String {
    let id = fixture.manager.add_claude_account(name).unwrap();
    set(fixture, &id, "signed-in", name);
    id
}

/// How often a task was told to go on on another account.
fn moved_on(fixture: &Fixture, id: &str) -> usize {
    user_texts(&fixture.manager.transcript(id).unwrap()).iter().filter(|text| text.contains("Vixen moved you to the Claude account")).count()
}

/// Every conversation file of an account, with what's in it.
fn conversations(fixture: &Fixture, account: &str) -> BTreeMap<PathBuf, String> {
    let projects = folder(fixture, account).join("projects");
    let folders = std::fs::read_dir(&projects).into_iter().flatten().flatten();
    let files = folders.flat_map(|folder| std::fs::read_dir(folder.path()).unwrap().flatten());
    files.map(|file| (file.path().strip_prefix(&projects).unwrap().to_path_buf(), std::fs::read_to_string(file.path()).unwrap())).collect()
}

/// The task is on `account`, stopped at the limit, with nothing of a move left.
fn assert_waits_on(fixture: &Fixture, id: &str, account: Option<&str>) {
    let agent = fixture.agent(id).agent;
    assert_eq!((agent.claude_account.as_deref(), agent.status), (account, AgentStatus::Idle));
    assert!(agent.limit_wait.is_some_and(|wait| !wait.going_on) && agent.account_move.is_none() && agent.session_fork.is_none());
}

#[tokio::test]
async fn a_stopped_task_goes_on_on_the_picked_account_and_only_that_task_moves() {
    let fixture = Fixture::new("accounts-move");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let other = fixture.manager.create(&fixture.project.id, "Another").unwrap().agent.id;
    fixture.manager.start_now(&other).unwrap();
    fixture.wait_until(|| waits(&fixture, &other)).await;
    let work = account(&fixture, "Work");
    let before = conversations(&fixture, "");

    fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let agent = fixture.agent(&id).agent;
    assert_eq!((agent.claude_account.as_deref(), agent.session_id.as_deref()), (Some(work.as_str()), Some("sess-fork")));
    assert!(agent.limit_wait.is_none() && agent.account_move.is_none());
    assert_eq!(moved_on(&fixture, &id), 1);
    let log = fixture.log();
    let launch = log.lines().rfind(|line| line.contains("--resume")).unwrap();
    assert!(launch.contains("--resume sess-1 --fork-session"), "{launch}");
    assert!(log.lines().last().unwrap().ends_with(&format!("CONFIG={}", folder(&fixture, &work).display())), "{log}");
    assert_eq!(conversations(&fixture, ""), before, "the original stays as it was");

    // It stays there, and the reset doesn't have it go on again.
    fixture.manager.send_from_user(&id, "And then?", &[]).unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 3).await;
    reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &other) == 2).await;
    assert_eq!((went_on(&fixture, &id), went_on(&fixture, &other)), (0, 1));
    assert_eq!(fixture.agent(&other).agent.claude_account, None);
}

#[tokio::test]
async fn a_task_can_move_back_to_the_default_account_with_all_it_did_elsewhere() {
    let fixture = Fixture::new("accounts-back");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let work = account(&fixture, "Work");
    fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    set(&fixture, &work, "limited", &limited_for(7200));
    fixture.manager.send(&id, "More").unwrap();
    fixture.wait_until(|| waits(&fixture, &id)).await;

    set(&fixture, "", "signed-in", "own");
    let refused = fixture.manager.continue_on_account(&id, None).await.unwrap_err();
    assert!(refused.contains("“Default” is at its Claude limit too"), "still remembered though no task waits for it: {refused}");
    std::fs::remove_file(fixture.test.root.join("claude.log.limited")).unwrap();
    fixture.manager.set_account_limited(None, None);
    fixture.manager.continue_on_account(&id, None).await.unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 4).await;
    assert_eq!(fixture.agent(&id).agent.claude_account, None);
}

fn limited_for(seconds: i64) -> String {
    format!(r#"{{"status":"rejected","resetsAt":{},"rateLimitType":"five_hour"}}"#, claude_limits::now() + seconds)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reset_during_a_move_has_the_task_go_on_once() {
    for round in 0..6 {
        let fixture = Fixture::new(&format!("accounts-reset-{round}"));
        use_up(&fixture, 3600);
        let id = stopped(&fixture, "Work all night").await;
        let work = account(&fixture, "Work");
        reset(&fixture);
        std::thread::scope(|scope| {
            let (manager, id, work) = (&fixture.manager, &id, &work);
            scope.spawn(move || drop(manager.move_to(id, Some(work.clone()))));
            for _ in 0..3 {
                scope.spawn(move || manager.go_on_after_resets());
                scope.spawn(move || drop(manager.continue_agent(id)));
            }
        });
        fixture.wait_until(|| turns(&fixture, &id) == 2).await;
        fixture.manager.go_on_after_resets();
        assert_eq!(went_on(&fixture, &id) + moved_on(&fixture, &id), 1);
        let on_work = fixture.agent(&id).agent.claude_account.is_some();
        assert_eq!(on_work, moved_on(&fixture, &id) == 1, "the account the turn ran on is the one it says");
        assert!(!waits(&fixture, &id) && fixture.manager.agent(&id).unwrap().account_move.is_none());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_moves_of_one_task_at_once_leave_it_on_one_account() {
    for round in 0..6 {
        let fixture = Fixture::new(&format!("accounts-two-{round}"));
        use_up(&fixture, 3600);
        let id = stopped(&fixture, "Work all night").await;
        let accounts = [account(&fixture, "Work"), account(&fixture, "Own")];
        let moved: Vec<bool> = std::thread::scope(|scope| {
            let moves: Vec<_> = accounts.iter().map(|to| scope.spawn(|| fixture.manager.move_to(&id, Some(to.clone())).is_ok())).collect();
            moves.into_iter().map(|moving| moving.join().unwrap()).collect()
        });
        assert_eq!(moved.iter().filter(|moved| **moved).count(), 1, "{moved:?}");
        fixture.wait_until(|| turns(&fixture, &id) == 2).await;
        assert_eq!(moved_on(&fixture, &id), 1);
        let winner = &accounts[usize::from(moved[1])];
        assert_eq!(fixture.agent(&id).agent.claude_account.as_ref(), Some(winner));
    }
}

#[tokio::test]
async fn a_start_that_fails_brings_the_task_back_with_its_conversation_and_its_wait() {
    // Claude refuses there, the account is at its limit too, or Claude Code doesn't even start.
    for (what, value, says) in [("refuses", "", "Please sign in again"), ("limited", limited_for(7200).as_str(), "at its Claude limit too"), ("crashes", "", "crashed on start")] {
        let fixture = Fixture::new(&format!("accounts-fails-{what}"));
        use_up(&fixture, 3600);
        let id = stopped(&fixture, "Work all night").await;
        let work = account(&fixture, "Work");
        set(&fixture, &work, what, value);
        let (before, was) = (conversations(&fixture, ""), fixture.agent(&id).agent);

        fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
        let told = |fixture: &Fixture| {
            let entries = fixture.manager.transcript(&id).unwrap();
            entries.iter().any(|entry| matches!(entry, Entry::Notice { text, .. } if text.contains(says) && text.contains("stays on “Default”")))
        };
        fixture.wait_until(|| told(&fixture)).await;
        assert_waits_on(&fixture, &id, None);
        assert!(!fixture.manager.running.lock().unwrap().contains_key(&id), "nothing runs on the other account");
        let now = fixture.agent(&id).agent;
        assert_eq!((now.session_id, now.last_message, now.limit_wait), (was.session_id, was.last_message, was.limit_wait));
        assert_eq!(conversations(&fixture, ""), before);
        let limited = fixture.manager.claude_accounts()[1].limited_until;
        assert_eq!(limited.is_some(), what == "limited", "known from now on, so it can't be picked again");

        // The reset it waited for has it go on where it was.
        reset(&fixture);
        fixture.manager.go_on_after_resets();
        fixture.wait_until(|| turns(&fixture, &id) == 2).await;
        assert_eq!((went_on(&fixture, &id), fixture.agent(&id).agent.claude_account), (1, None));
    }
}

#[tokio::test]
async fn what_the_agent_was_told_on_an_account_that_refused_it_hears_on_its_own() {
    let fixture = Fixture::new("accounts-note");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let work = account(&fixture, "Work");
    set(&fixture, &work, "refuses", "");
    fixture.manager.update(&id, |saved| saved.agent.note = Some("[Vixen] The files went back.".into())).unwrap();
    fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
    fixture.wait_until(|| waits(&fixture, &id) && fixture.manager.agent(&id).unwrap().account_move.is_none()).await;
    assert_eq!(fixture.agent(&id).agent.note.as_deref(), Some("[Vixen] The files went back."));
}

#[tokio::test]
async fn a_move_works_after_one_that_failed_and_a_turn_on_the_old_account() {
    let fixture = Fixture::new("accounts-retry");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let work = account(&fixture, "Work");
    set(&fixture, &work, "refuses", "");
    fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
    fixture.wait_until(|| waits(&fixture, &id)).await;
    reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    use_up(&fixture, 3600);
    fixture.manager.send(&id, "More").unwrap();
    fixture.wait_until(|| waits(&fixture, &id)).await;

    unset(&fixture, &work, "refuses");
    fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 4).await;
    assert_eq!(fixture.agent(&id).agent.claude_account, Some(work));
}

#[tokio::test]
async fn a_different_copy_on_the_other_account_stops_the_move_and_changes_nothing() {
    let fixture = Fixture::new("accounts-conflict");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let work = account(&fixture, "Work");
    let before = conversations(&fixture, "");
    let copy = folder(&fixture, &work).join("projects").join(before.keys().next().unwrap());
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, "something else").unwrap();

    assert!(fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap_err().contains("a different copy"));
    assert_waits_on(&fixture, &id, None);
    assert_eq!((std::fs::read_to_string(&copy).unwrap().as_str(), conversations(&fixture, "")), ("something else", before));
    assert_eq!(moved_on(&fixture, &id), 0);
    // It isn't stuck: the reset still has it go on.
    reset(&fixture);
    fixture.manager.go_on_after_resets();
    assert_eq!(went_on(&fixture, &id), 1);
}

#[tokio::test]
async fn an_account_that_is_signed_out_at_its_limit_or_in_use_already_is_refused() {
    let fixture = Fixture::new("accounts-refused");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let work = fixture.manager.add_claude_account("Work").unwrap();
    assert!(fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap_err().contains("isn't signed in"));
    set(&fixture, &work, "signed-in", "work");
    fixture.manager.set_account_limited(Some(&work), Some(claude_limits::now() + 60));
    assert!(fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap_err().contains("at its Claude limit too"));
    assert!(fixture.manager.continue_on_account(&id, Some("gone")).await.is_err());
    assert!(fixture.manager.move_to(&id, None).unwrap_err().contains("on that account already"));
    assert_waits_on(&fixture, &id, None);

    fixture.manager.set_account_limited(Some(&work), None);
    fixture.manager.cancel_limit_wait(&id).unwrap();
    assert_eq!(fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap_err(), claude_limits::NOT_WAITING);
}

/// A task told to go on on an account where Claude hasn't answered yet.
async fn on_its_way(fixture: &Fixture) -> (String, String) {
    use_up(fixture, 3600);
    let id = stopped(fixture, "Work all night").await;
    let work = account(fixture, "Work");
    set(fixture, &work, "hold", "");
    fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
    fixture.wait_until(|| fixture.log().contains(&format!("CONFIG={}", folder(fixture, &work).display()))).await;
    (id, work)
}

#[tokio::test]
async fn messages_wait_until_claude_answers_on_the_new_account() {
    let fixture = Fixture::new("accounts-messages");
    let (id, work) = on_its_way(&fixture).await;
    assert_eq!(fixture.manager.send_from_user(&id, "Also this", &[]).unwrap_err(), account_switch::MOVING);
    assert_eq!(fixture.manager.send(&id, "A report").unwrap_err(), account_switch::MOVING);
    unset(&fixture, &work, "hold");
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.manager.send_from_user(&id, "Also this", &[]).unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 3).await;
}

#[tokio::test]
async fn vixen_closing_before_claude_answered_leaves_the_task_waiting_on_its_old_account() {
    let fixture = Fixture::new("accounts-closed");
    let (id, _) = on_its_way(&fixture).await;
    fixture.manager.stop_all();
    let reopened = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    let agent = reopened.agent(&id).unwrap();
    assert_eq!((agent.claude_account, agent.session_id.as_deref(), agent.status, agent.interrupted), (None, Some("sess-1"), AgentStatus::Idle, false));
    assert!(agent.limit_wait.is_some() && agent.account_move.is_none() && agent.session_fork.is_none());
    reopened.stop_all();
}

#[tokio::test]
async fn one_accounts_limit_holds_only_the_tasks_on_it() {
    let fixture = Fixture::new("accounts-queue");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let work = account(&fixture, "Work");
    fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;

    // The default account is still at its limit, though no task waits for it any more.
    let held = fixture.manager.create(&fixture.project.id, "Next task").unwrap().agent.id;
    assert_eq!(fixture.agent(&held).agent.status, AgentStatus::Queued);
    fixture.manager.go_on_after_resets();
    assert_eq!(fixture.agent(&held).agent.status, AgentStatus::Queued);

    // Now only Work is: tasks on the default account start, and the one on Work waits.
    set(&fixture, &work, "limited", &limited_for(3600));
    fixture.manager.send(&id, "More").unwrap();
    fixture.wait_until(|| waits(&fixture, &id)).await;
    std::fs::remove_file(fixture.test.root.join("claude.log.limited")).unwrap();
    fixture.manager.set_account_limited(None, None);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &held) == 1).await;
    assert!(waits(&fixture, &id));
}

#[tokio::test]
async fn usage_is_kept_for_each_account_and_across_restarts() {
    let fixture = Fixture::new("accounts-usage");
    let (id, work) = on_its_way(&fixture).await;
    unset(&fixture, &work, "hold");
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.manager.send(&id, "usage-report").unwrap();
    let used = |manager: &AgentManager| {
        manager.claude_accounts().iter().map(|account| account.usage.as_ref().and_then(|usage| usage.session.as_ref()).map(|window| window.utilization)).collect::<Vec<_>>()
    };
    fixture.wait_until(|| used(&fixture.manager) == [None, Some(0.4)]).await;
    let reopened = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    assert_eq!((used(&reopened), reopened.agent(&id).unwrap().claude_account), (vec![None, Some(0.4)], Some(work)));
}

fn session(utilization: f64, resets_at: i64) -> Usage {
    Usage { session: Some(stream::Window { utilization, resets_at, status: "allowed".into(), reported_at: None }), weekly: None }
}

/// What an account's session was last reported as.
fn used(usage: Option<&Usage>) -> Option<f64> {
    usage?.session.as_ref().map(|window| window.utilization)
}

#[tokio::test]
async fn reports_at_the_same_time_end_with_one_usage_known_saved_and_announced() {
    let fixture = Fixture::new("usage-at-once");
    let work = account(&fixture, "Work");
    let later = claude_limits::now() + 3600;
    std::thread::scope(|scope| {
        for report in 0..8 {
            let (manager, work) = (&fixture.manager, &work);
            scope.spawn(move || {
                for account in [None, Some(work.as_str())] {
                    manager.take_account_usage(account, session(f64::from(report) / 10.0, later));
                }
            });
        }
    });
    let known = fixture.manager.claude_accounts();
    let last = |name: &str| fixture.host.events.lock().unwrap().iter().rfind(|(event, _)| event == name).unwrap().1.clone();
    assert_eq!(last("usage-changed"), json!(known[0].usage));
    assert_eq!(last("claude-accounts-changed")[1], json!(known[1]));
    let reopened = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    assert_eq!(reopened.claude_accounts(), known);
}

#[tokio::test]
async fn a_late_report_on_a_window_that_is_over_changes_no_account() {
    let fixture = Fixture::new("usage-late");
    let work = account(&fixture, "Work");
    let now = claude_limits::now();
    for account in [None, Some(work.as_str())] {
        fixture.manager.take_account_usage(account, session(0.1, now + 3600));
        fixture.manager.take_account_usage(account, session(1.0, now - 1));
        assert_eq!(used(fixture.manager.usage_of(account).as_ref()), Some(0.1));
    }
}

#[tokio::test]
async fn an_account_found_signed_out_keeps_no_usage() {
    let fixture = Fixture::new("usage-signed-out");
    set_up_default(&fixture);
    let work = account(&fixture, "Work");
    let later = claude_limits::now() + 3600;
    for account in [None, Some(work.as_str())] {
        fixture.manager.take_account_usage(account, session(0.4, later));
    }
    fixture.manager.claude_sign_ins().await.unwrap();
    assert!(fixture.manager.claude_accounts().iter().all(|account| account.usage.is_some()), "signed in, it stays");

    unset(&fixture, "", "signed-in");
    unset(&fixture, &work, "signed-in");
    fixture.manager.claude_sign_ins().await.unwrap();
    assert!(fixture.manager.claude_accounts().iter().all(|account| account.usage.is_none()));
    let reopened = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    assert!(reopened.claude_accounts().iter().all(|account| account.usage.is_none()), "after a restart too");
}

#[tokio::test]
async fn a_report_while_the_sign_in_is_asked_outlives_the_answer() {
    let fixture = Fixture::new("usage-meanwhile");
    let work = account(&fixture, "Work");
    let later = claude_limits::now() + 3600;
    for account in [None, Some(work.as_str())] {
        fixture.manager.take_account_usage(account, session(0.4, later));
        let asked = fixture.manager.usage_of(account);
        fixture.manager.take_account_usage(account, session(0.5, later));
        fixture.manager.forget_usage(account, asked.as_ref());
        assert_eq!(used(fixture.manager.usage_of(account).as_ref()), Some(0.5));
    }
}

#[tokio::test]
async fn a_removed_account_is_gone_from_the_list_and_a_last_report_does_not_bring_it_back() {
    let fixture = Fixture::new("usage-removed");
    let work = account(&fixture, "Work");
    let later = claude_limits::now() + 3600;
    fixture.manager.take_account_usage(Some(&work), session(0.4, later));
    // The fake Claude Code can't sign out; it's signed out already.
    unset(&fixture, &work, "signed-in");
    fixture.manager.remove_claude_account(&work).await.unwrap();
    fixture.manager.take_account_usage(Some(&work), session(0.5, later));
    let names: Vec<String> = fixture.manager.claude_accounts().into_iter().map(|account| account.name).collect();
    assert_eq!(names, ["Default"]);
}

#[tokio::test]
async fn an_account_in_use_stays_and_removing_one_keeps_its_conversations() {
    let fixture = Fixture::new("accounts-remove");
    let (id, work) = on_its_way(&fixture).await;
    let refused = fixture.manager.remove_claude_account(&work).await.unwrap_err();
    assert!(refused.contains("“Work”: “Work all night”"), "{refused}");
    unset(&fixture, &work, "hold");
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.manager.archive(&id).await.unwrap();
    assert!(fixture.manager.remove_claude_account(&work).await.unwrap_err().contains("(archived)"));

    fixture.manager.discard(&id).await.unwrap();
    let kept = conversations(&fixture, &work);
    assert!(!kept.is_empty());
    let left = fixture.manager.remove_claude_account(&work).await.unwrap();
    assert_eq!((left, conversations(&fixture, &work)), (folder(&fixture, &work), kept));
    assert!(!folder(&fixture, &work).join("signed-in").exists(), "Claude Code signed it out");
    assert_eq!(fixture.manager.claude_accounts().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_removed_while_a_task_moves_to_it_ends_one_way_or_the_other() {
    for round in 0..6 {
        let fixture = Fixture::new(&format!("accounts-remove-race-{round}"));
        use_up(&fixture, 3600);
        let id = stopped(&fixture, "Work all night").await;
        let work = account(&fixture, "Work");
        let (moved, removed) = tokio::join!(fixture.manager.continue_on_account(&id, Some(&work)), fixture.manager.remove_claude_account(&work));
        assert_ne!(moved.is_ok(), removed.is_ok(), "{moved:?} {removed:?}");
        if removed.is_ok() {
            assert_waits_on(&fixture, &id, None);
        } else {
            fixture.wait_until(|| turns(&fixture, &id) == 2).await;
            assert_eq!(fixture.agent(&id).agent.claude_account.as_ref(), Some(&work));
        }
    }
}

#[tokio::test]
async fn forks_and_questions_about_a_task_use_its_account() {
    let fixture = Fixture::new("accounts-fork");
    let (id, work) = on_its_way(&fixture).await;
    unset(&fixture, &work, "hold");
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let launch = fixture.manager.launch_for(&id).await.unwrap();
    assert!(launch.env.contains(&("CLAUDE_CONFIG_DIR".into(), folder(&fixture, &work).display().to_string())));

    let fork = fixture.manager.fork(&id, None).unwrap().agent.id;
    fixture.wait_for(&fork, AgentStatus::Idle).await;
    fixture.manager.send(&fork, "Try it differently").unwrap();
    fixture.wait_until(|| turns(&fixture, &fork) == 3).await;
    let fork = fixture.agent(&fork).agent;
    assert_eq!((fork.claude_account, fork.note), (Some(work), None), "it has the whole conversation");
}

#[tokio::test]
async fn moving_a_task_on_hold_brings_it_back_and_a_refused_move_leaves_it_there() {
    let fixture = Fixture::new("accounts-hold");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let (work, out) = (account(&fixture, "Work"), fixture.manager.add_claude_account("Later").unwrap());
    fixture.manager.hold(&id, None, Stamp::now()).await.unwrap();

    fixture.manager.continue_on_account(&id, Some(&out)).await.unwrap_err();
    assert!(fixture.manager.is_on_hold(&id));
    assert_waits_on(&fixture, &id, None);

    fixture.manager.continue_on_account(&id, Some(&work)).await.unwrap();
    assert!(!fixture.manager.is_on_hold(&id));
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert_eq!((fixture.agent(&id).agent.claude_account, moved_on(&fixture, &id)), (Some(work), 1));
}

#[tokio::test]
async fn a_task_on_its_way_to_another_account_is_not_put_on_hold() {
    let fixture = Fixture::new("accounts-no-hold");
    let (id, work) = on_its_way(&fixture).await;
    assert_eq!(fixture.manager.hold(&id, None, Stamp::now()).await.unwrap_err(), account_switch::MOVING);
    unset(&fixture, &work, "hold");
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert_eq!(fixture.agent(&id).agent.claude_account, Some(work));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hold_at_the_same_moment_as_a_move_never_leaves_a_held_task_working_or_half_moved() {
    for round in 0..6 {
        let fixture = Fixture::new(&format!("accounts-hold-race-{round}"));
        use_up(&fixture, 3600);
        let id = stopped(&fixture, "Work all night").await;
        let work = account(&fixture, "Work");
        let moving = {
            let (manager, id, work) = (fixture.manager.clone(), id.clone(), work.clone());
            tokio::task::spawn_blocking(move || manager.move_to(&id, Some(work)))
        };
        let _ = fixture.manager.hold(&id, None, Stamp::now()).await;
        // The move is the user's own click: it goes through, whichever came first.
        moving.await.unwrap().unwrap();
        fixture.wait_until(|| turns(&fixture, &id) == 2).await;
        let agent = fixture.agent(&id).agent;
        assert_eq!((agent.claude_account, agent.account_move.is_none(), moved_on(&fixture, &id)), (Some(work), true, 1));
        assert!(!fixture.manager.is_on_hold(&id));
    }
}

#[tokio::test]
async fn a_side_question_is_asked_on_its_tasks_account_and_stays_there() {
    let fixture = Fixture::new("accounts-side");
    let (id, work) = on_its_way(&fixture).await;
    unset(&fixture, &work, "hold");
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;

    let side = fixture.manager.ask_side(&id, "Why this approach?").unwrap().agent.id;
    fixture.wait_until(|| turns(&fixture, &side) == 1).await;
    assert_eq!(fixture.agent(&side).agent.claude_account.as_deref(), Some(work.as_str()));
    let log = fixture.log();
    let launch = log.lines().rfind(|line| line.contains("CONFIG=")).unwrap();
    assert!(launch.ends_with(&format!("CONFIG={}", folder(&fixture, &work).display())), "{launch}");

    // Its task goes back to the default account: only the task moves.
    set_up_default(&fixture);
    std::fs::remove_file(fixture.test.root.join("claude.log.limited")).unwrap();
    fixture.manager.set_account_limited(None, None);
    set(&fixture, &work, "limited", &limited_for(7200));
    fixture.manager.send(&id, "More").unwrap();
    fixture.wait_until(|| waits(&fixture, &id)).await;
    fixture.manager.continue_on_account(&id, None).await.unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 4).await;
    assert_eq!((fixture.agent(&id).agent.claude_account, fixture.agent(&side).agent.claude_account.as_deref()), (None, Some(work.as_str())));
    assert!(fixture.manager.remove_claude_account(&work).await.is_err(), "the side conversation still uses it");
}

#[tokio::test]
async fn sign_ins_are_asked_of_claude_code_per_account() {
    let fixture = Fixture::new("accounts-sign-ins");
    set_up_default(&fixture);
    let (work, own) = (account(&fixture, "Work"), account(&fixture, "Own"));
    let out = fixture.manager.add_claude_account("Later").unwrap();
    // The browser was still signed in to the default account's.
    set(&fixture, &own, "signed-in", "default");
    let sign_ins = fixture.manager.claude_sign_ins().await.unwrap();
    let seen: Vec<_> = sign_ins.iter().map(|sign_in| (sign_in.id.as_str(), sign_in.signed_in, sign_in.same_as.as_deref())).collect();
    assert_eq!(seen, [("", true, None), (work.as_str(), true, None), (own.as_str(), true, Some("Default")), (out.as_str(), false, None)]);
}

fn set_up_default(fixture: &Fixture) {
    std::fs::create_dir_all(folder(fixture, "")).unwrap();
    set(fixture, "", "signed-in", "default");
}

#[tokio::test]
async fn a_task_due_while_it_was_put_back_goes_on_at_the_next_look() {
    let fixture = Fixture::new("accounts-due");
    let (id, _) = on_its_way(&fixture).await;
    // Stopped by the user before Claude answered there.
    assert!(fixture.manager.give_up_move(&id, "You stopped it."));
    assert_waits_on(&fixture, &id, None);
    make_due(&fixture);
    std::fs::remove_file(fixture.test.root.join("claude.log.limited")).unwrap();
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert_eq!((went_on(&fixture, &id), fixture.agent(&id).agent.claude_account), (1, None));
}

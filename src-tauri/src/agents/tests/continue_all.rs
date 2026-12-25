//! Continuing every interrupted task at once: each at most once, while there's room, and one
//! that can't leaves the others alone.

use super::limits::{stopped, waits};
use super::*;

/// `count` idle tasks, oldest first, marked as Vixen having closed on them.
async fn interrupted(fixture: &Fixture, count: usize) -> Vec<String> {
    let mut ids = Vec::new();
    for number in 0..count {
        let id = fixture.manager.create(&fixture.project.id, &format!("Task {number}")).unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::Idle).await;
        interrupt(fixture, &id);
        ids.push(id);
    }
    ids
}

fn interrupt(fixture: &Fixture, id: &str) {
    fixture
        .manager
        .update(id, |saved| {
            saved.agent.interrupted = true;
            // The next turn waits for the user, so it takes up room until it's stopped.
            saved.agent.note = Some("please-ask first".into());
        })
        .unwrap();
}

/// How often the task was told to carry on.
fn continued(fixture: &Fixture, id: &str) -> usize {
    user_texts(&fixture.manager.transcript(id).unwrap()).iter().filter(|text| text.starts_with("Vixen was closed while you were working")).count()
}

fn all_continued(fixture: &Fixture, ids: &[String]) -> Vec<usize> {
    ids.iter().map(|id| continued(fixture, id)).collect()
}

fn at_once(limit: usize) -> AgentOptions {
    AgentOptions { max_agents: Some(limit), ..AgentOptions::default() }
}

fn waits_its_turn(fixture: &Fixture, id: &str) -> bool {
    fixture.agent(id).waits_to_continue
}

/// End the turn of a task that asks something, which makes room.
async fn finish(fixture: &Fixture, id: &str) {
    fixture.wait_for(id, AgentStatus::NeedsYou).await;
    fixture.manager.stop(id).unwrap();
    fixture.wait_for(id, AgentStatus::Idle).await;
}

#[tokio::test]
async fn every_task_vixen_closed_on_goes_on_with_one_click_and_none_before_it() {
    let fixture = Fixture::new("continue-all-restart");
    let mut ids = Vec::new();
    for prompt in ["please-ask one", "please-ask two"] {
        let id = fixture.manager.create(&fixture.project.id, prompt).unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::NeedsYou).await;
        ids.push(id);
    }
    let restarted = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    fixture.manager.stop_all();
    restarted.set_options(AgentOptions::default());
    restarted.go_on_after_resets();
    assert!(restarted.views().iter().all(|view| view.agent.interrupted && !view.waits_to_continue), "nothing goes on by itself");

    assert_eq!(restarted.continue_all(), None);
    for id in &ids {
        fixture.wait_until(|| restarted.agent(id).unwrap().status == AgentStatus::Idle).await;
        assert!(!restarted.agent(id).unwrap().interrupted);
        assert_eq!(user_texts(&restarted.transcript(id).unwrap()).len(), 2);
    }
    restarted.stop_all();
}

#[tokio::test(flavor = "multi_thread")]
async fn clicking_twice_a_tasks_own_continue_and_room_coming_at_once_continue_each_task_once() {
    let fixture = Fixture::new("continue-all-once");
    let ids = interrupted(&fixture, 3).await;
    std::thread::scope(|scope| {
        for turn in 0..9 {
            let (manager, ids) = (&fixture.manager, &ids);
            scope.spawn(move || match turn % 3 {
                0 => assert_eq!(manager.continue_all(), None, "one that went on meanwhile isn't told as refused"),
                1 => drop(manager.continue_agent(&ids[turn / 3])),
                _ => manager.start_queued(),
            });
        }
    });
    for id in &ids {
        fixture.wait_for(id, AgentStatus::NeedsYou).await;
    }
    assert_eq!(all_continued(&fixture, &ids), [1, 1, 1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_meanwhile_takes_the_place_of_continuing_or_joins_it() {
    let fixture = Fixture::new("continue-all-message");
    fixture.manager.set_options(at_once(1));
    let ids = interrupted(&fixture, 2).await;
    fixture.manager.continue_all();
    assert!(waits_its_turn(&fixture, &ids[1]));
    fixture.manager.send_from_user(&ids[1], "Do this instead", &[]).unwrap();
    assert!(!waits_its_turn(&fixture, &ids[1]));
    finish(&fixture, &ids[0]).await;
    fixture.manager.start_queued();
    assert_eq!(all_continued(&fixture, &ids), [1, 0], "the message had it go on already");

    // At the very same moment, either may come first, but it's never told to carry on twice.
    fixture.manager.set_options(AgentOptions::default());
    finish(&fixture, &ids[1]).await;
    let before = continued(&fixture, &ids[1]);
    interrupt(&fixture, &ids[1]);
    std::thread::scope(|scope| {
        scope.spawn(|| fixture.manager.continue_all());
        scope.spawn(|| fixture.manager.send_from_user(&ids[1], "And this", &[]).unwrap());
    });
    assert!(continued(&fixture, &ids[1]) <= before + 1);
    assert!(!fixture.agent(&ids[1]).agent.interrupted);
}

#[tokio::test]
async fn tasks_without_room_wait_and_go_on_by_themselves_ahead_of_queued_ones() {
    let fixture = Fixture::new("continue-all-room");
    let ids = interrupted(&fixture, 3).await;
    fixture.manager.set_options(at_once(1));
    assert_eq!(fixture.manager.continue_all(), None);
    let queued = fixture.manager.create(&fixture.project.id, "Queued").unwrap().agent.id;
    assert_eq!(all_continued(&fixture, &ids), [1, 0, 0]);
    assert!(!waits_its_turn(&fixture, &ids[0]) && waits_its_turn(&fixture, &ids[1]) && waits_its_turn(&fixture, &ids[2]));

    finish(&fixture, &ids[0]).await;
    fixture.wait_until(|| continued(&fixture, &ids[1]) == 1).await;
    assert_eq!((continued(&fixture, &ids[2]), fixture.agent(&queued).agent.status), (0, AgentStatus::Queued));
    finish(&fixture, &ids[1]).await;
    fixture.wait_until(|| continued(&fixture, &ids[2]) == 1).await;
    assert_eq!(fixture.agent(&queued).agent.status, AgentStatus::Queued);
    finish(&fixture, &ids[2]).await;
    fixture.wait_for(&queued, AgentStatus::Idle).await;
    assert_eq!(all_continued(&fixture, &ids), [1, 1, 1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_limit_holds_when_room_is_looked_for_from_many_places_at_once() {
    let fixture = Fixture::new("continue-all-limit");
    let ids = interrupted(&fixture, 4).await;
    fixture.manager.set_options(at_once(2));
    std::thread::scope(|scope| {
        for turn in 0..8 {
            let manager = &fixture.manager;
            scope.spawn(move || if turn % 2 == 0 { drop(manager.continue_all()) } else { manager.start_queued() });
        }
    });
    fixture.wait_until(|| ids.iter().filter(|id| fixture.agent(id).agent.status == AgentStatus::NeedsYou).count() == 2).await;
    assert_eq!(all_continued(&fixture, &ids).iter().sum::<usize>(), 2);
    assert_eq!(ids.iter().filter(|id| waits_its_turn(&fixture, id)).count(), 2);
}

#[tokio::test]
async fn tasks_that_cant_go_on_are_told_in_one_message_and_dont_stop_the_others() {
    let fixture = Fixture::new("continue-all-refused");
    let ids = interrupted(&fixture, 5).await;
    let [held, spent, busy, archived, fine] = ids.as_slice() else { unreachable!() };
    fixture.manager.hold(held, None, Stamp::now()).await.unwrap();
    let _ = fixture.manager.update(spent, |saved| (saved.agent.budget_usd, saved.agent.cost_usd) = (Some(1.0), 2.0));
    fixture.manager.archive(archived).await.unwrap();
    let committing = fixture.manager.start_finishing(busy).unwrap();

    let told = fixture.manager.continue_all().unwrap();
    assert!(told.starts_with("Couldn't continue “Task 0” (on hold), “Task 1” (over its $1.00 limit), “Task 2” ("), "{told}");
    assert!(!told.contains("Task 3") && !told.contains("Task 4"), "{told}");
    assert_eq!(all_continued(&fixture, &ids), [0, 0, 0, 0, 1]);
    assert!(fixture.manager.is_on_hold(held), "it stays on hold");
    fixture.wait_for(fine, AgentStatus::NeedsYou).await;

    // Refused, it's still there to continue, but only by another click.
    drop(committing);
    fixture.manager.start_queued();
    assert!(fixture.agent(busy).agent.interrupted && !waits_its_turn(&fixture, busy));
    fixture.manager.continue_all();
    assert_eq!(continued(&fixture, busy), 1);
}

#[tokio::test]
async fn agents_that_fail_to_start_are_all_in_the_one_message_and_give_their_room_back() {
    let fixture = Fixture::new("continue-all-fails");
    let ids = interrupted(&fixture, 3).await;
    fixture.manager.set_options(at_once(1));
    for id in &ids[..2] {
        fixture.manager.kill(id);
        std::fs::remove_dir_all(fixture.agent(id).agent.worktree).unwrap();
    }
    let told = fixture.manager.continue_all().unwrap();
    assert!(told.contains("“Task 0” (") && told.contains("“Task 1” (") && !told.contains("Task 2"), "{told}");
    assert_eq!(all_continued(&fixture, &ids), [1, 1, 1]);
    fixture.wait_for(&ids[2], AgentStatus::NeedsYou).await;
}

#[tokio::test]
async fn one_refused_when_its_turn_comes_says_so_and_lets_the_next_go_on() {
    let fixture = Fixture::new("continue-all-later");
    let ids = interrupted(&fixture, 3).await;
    fixture.manager.set_options(at_once(1));
    assert_eq!(fixture.manager.continue_all(), None);
    let committing = fixture.manager.start_finishing(&ids[1]).unwrap();
    finish(&fixture, &ids[0]).await;
    fixture.wait_until(|| continued(&fixture, &ids[2]) == 1).await;
    drop(committing);
    assert_eq!(all_continued(&fixture, &ids), [1, 0, 1]);
    assert!(fixture.agent(&ids[1]).agent.interrupted && !waits_its_turn(&fixture, &ids[1]));
    fixture.wait_until(|| fixture.host.notifications.lock().unwrap().iter().any(|(title, body)| title == "Task 1" && body == "It couldn't continue.")).await;
    assert!(entry_texts(&fixture.manager.transcript(&ids[1]).unwrap()).contains("Couldn't continue this task."));
}

#[tokio::test]
async fn a_waiting_task_put_on_hold_or_archived_doesnt_go_on_once_its_back() {
    let fixture = Fixture::new("continue-all-aside");
    let ids = interrupted(&fixture, 3).await;
    fixture.manager.set_options(at_once(1));
    fixture.manager.continue_all();
    fixture.manager.hold(&ids[1], None, Stamp::now()).await.unwrap();
    fixture.manager.archive(&ids[2]).await.unwrap();
    fixture.manager.take_off_hold(&ids[1]).unwrap();
    assert!(!waits_its_turn(&fixture, &ids[1]));
    assert!(fixture.manager.agent(&ids[2]).unwrap().continuing.is_none());
    finish(&fixture, &ids[0]).await;
    fixture.manager.start_queued();
    assert_eq!(all_continued(&fixture, &ids), [1, 0, 0]);
}

#[tokio::test]
async fn a_turn_taken_away_just_after_it_was_claimed_no_longer_counts() {
    let fixture = Fixture::new("continue-all-claimed");
    let ids = interrupted(&fixture, 1).await;
    let _ = fixture.manager.update(&ids[0], |saved| saved.agent.continuing = Some(crate::agents::continue_all::Turn::Starts));
    fixture.manager.hold(&ids[0], None, Stamp::now()).await.unwrap();
    fixture.manager.take_off_hold(&ids[0]).unwrap();
    let late = fixture.manager.send_message(&ids[0], "Carry on", Along::default(), Sender::ContinueAll);
    assert_eq!(late.unwrap_err(), crate::agents::continue_all::NOTHING_TO_CONTINUE);
    assert!(fixture.agent(&ids[0]).agent.interrupted, "still there to continue");
}

#[tokio::test]
async fn tasks_waiting_for_the_claude_limit_keep_waiting_and_those_on_the_same_plan_wait_with_them() {
    let fixture = Fixture::new("continue-all-claude");
    let ids = interrupted(&fixture, 2).await;
    limits::use_up(&fixture, 3600);
    let limited = stopped(&fixture, "Work all night").await;
    assert_eq!(fixture.manager.continue_all(), None);
    assert!(waits(&fixture, &limited) && limits::went_on(&fixture, &limited) == 0);
    assert_eq!(all_continued(&fixture, &ids), [0, 0]);
    assert!(ids.iter().all(|id| waits_its_turn(&fixture, id)));

    limits::reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| all_continued(&fixture, &ids) == [1, 1]).await;
    assert_eq!(limits::went_on(&fixture, &limited), 1);
}

#[tokio::test]
async fn a_turn_to_continue_isnt_kept_when_vixen_closes_again() {
    let fixture = Fixture::new("continue-all-closed");
    let ids = interrupted(&fixture, 2).await;
    fixture.manager.set_options(at_once(0));
    fixture.manager.continue_all();
    assert!(waits_its_turn(&fixture, &ids[1]));
    let _ = fixture.manager.update(&ids[1], |_| ());
    fixture.manager.stop_all();
    let restarted = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    restarted.set_options(AgentOptions::default());
    assert!(restarted.views().iter().all(|view| view.agent.interrupted && !view.waits_to_continue));
}

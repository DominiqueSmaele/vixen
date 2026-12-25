//! Tasks the Claude limit stops: waiting for the reset, going on after it, and what ends the wait.

use super::*;

/// Have every message end at the plan's session limit, which resets in `seconds`.
pub(super) fn use_up(fixture: &Fixture, seconds: i64) {
    use_up_as(fixture, seconds, "five_hour");
}

fn use_up_as(fixture: &Fixture, seconds: i64, kind: &str) {
    let resets_at = Stamp::now().millis() / 1000 + seconds;
    std::fs::write(fixture.test.root.join("claude.log.limited"), format!(r#"{{"status":"rejected","resetsAt":{resets_at},"rateLimitType":"{kind}"}}"#)).unwrap();
}

/// The limit resets: messages are answered again, and every waiting task is due.
pub(super) fn reset(fixture: &Fixture) {
    std::fs::remove_file(fixture.test.root.join("claude.log.limited")).unwrap();
    make_due(fixture);
}

pub(super) fn make_due(fixture: &Fixture) {
    for saved in fixture.manager.agents.lock().unwrap().values_mut() {
        if let Some(wait) = saved.agent.limit_wait.as_mut() {
            wait.until = Stamp::now().millis() / 1000 - 1;
        }
    }
}

pub(super) fn waits(fixture: &Fixture, id: &str) -> bool {
    fixture.manager.agent(id).unwrap().limit_wait.is_some()
}

/// How often the task was told to go on.
pub(super) fn went_on(fixture: &Fixture, id: &str) -> usize {
    user_texts(&fixture.manager.transcript(id).unwrap()).iter().filter(|text| text.starts_with("Your Claude limit stopped")).count()
}

pub(super) fn turns(fixture: &Fixture, id: &str) -> usize {
    fixture.manager.transcript(id).unwrap().iter().filter(|entry| matches!(entry, Entry::TurnEnded { .. })).count()
}

/// A new task the limit stopped.
pub(super) async fn stopped(fixture: &Fixture, prompt: &str) -> String {
    let id = fixture.manager.create(&fixture.project.id, prompt).unwrap().agent.id;
    fixture.wait_until(|| waits(fixture, &id)).await;
    id
}

#[tokio::test]
async fn a_task_the_limit_stops_goes_on_once_after_the_reset_and_not_before() {
    let fixture = Fixture::new("limit-goes-on");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let agent = fixture.agent(&id).agent;
    assert_eq!((agent.status, agent.unseen), (AgentStatus::Idle, false));
    let ahead = agent.limit_wait.unwrap().until - Stamp::now().millis() / 1000;
    assert!((3600..3700).contains(&ahead), "just after the reset: {ahead}");
    // The user hears of it a moment after.
    let told = "Stopped at the Claude limit. It goes on once that resets.";
    fixture.wait_until(|| fixture.host.notifications.lock().unwrap().iter().any(|(_, body)| body == told)).await;

    fixture.manager.go_on_after_resets();
    assert_eq!((went_on(&fixture, &id), waits(&fixture, &id)), (0, true), "not before the reset");

    reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.manager.go_on_after_resets();
    assert_eq!((went_on(&fixture, &id), waits(&fixture, &id)), (1, false));
    assert!(fixture.agent(&id).agent.unseen, "now it's ready to look at");
}

#[tokio::test]
async fn a_task_stopped_again_waits_for_the_next_reset() {
    let fixture = Fixture::new("limit-again");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    use_up(&fixture, 7200);
    make_due(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &id) == 2 && waits(&fixture, &id)).await;
    let ahead = fixture.agent(&id).agent.limit_wait.unwrap().until - Stamp::now().millis() / 1000;
    assert!(ahead > 7000, "{ahead}");
}

#[tokio::test(flavor = "multi_thread")]
async fn looking_from_many_places_at_once_has_a_task_go_on_once() {
    let fixture = Fixture::new("limit-once");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    reset(&fixture);
    std::thread::scope(|scope| {
        for turn in 0..8 {
            let (manager, id) = (&fixture.manager, &id);
            // The user's Continue now comes in between too.
            scope.spawn(move || if turn % 2 == 0 { manager.go_on_after_resets() } else { drop(manager.continue_agent(id)) });
        }
    });
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert_eq!(went_on(&fixture, &id), 1);
}

#[tokio::test]
async fn a_message_from_the_user_ends_the_wait() {
    let fixture = Fixture::new("limit-message");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    reset(&fixture);
    fixture.manager.send_from_user(&id, "Do this instead", &[]).unwrap();
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert_eq!((went_on(&fixture, &id), waits(&fixture, &id)), (0, false));
    assert_eq!(fixture.manager.go_on_after_limit(&id).unwrap_err(), crate::agents::limits::NOT_WAITING);
}

#[tokio::test]
async fn a_task_vixen_works_on_with_git_keeps_waiting_and_goes_on_after() {
    let fixture = Fixture::new("limit-git-busy");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    reset(&fixture);
    let committing = fixture.manager.start_finishing(&id).unwrap();
    fixture.manager.go_on_after_resets();
    assert_eq!((went_on(&fixture, &id), waits(&fixture, &id)), (0, true));
    drop(committing);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert_eq!(went_on(&fixture, &id), 1);
}

#[tokio::test]
async fn a_task_still_waits_after_vixen_was_closed_and_goes_on_when_it_opens() {
    let fixture = Fixture::new("limit-restart");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    reset(&fixture);
    let _ = fixture.manager.update(&id, |_| ());
    fixture.manager.stop_all();

    let reopened = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    let agent = reopened.agent(&id).unwrap();
    assert!(agent.limit_wait.is_some() && !agent.interrupted);
    reopened.go_on_after_resets();
    fixture.wait_until(|| reopened.transcript(&id).unwrap().iter().filter(|entry| matches!(entry, Entry::TurnEnded { .. })).count() == 2).await;
    assert!(reopened.agent(&id).unwrap().limit_wait.is_none());
    reopened.stop_all();
}

#[tokio::test]
async fn tasks_go_on_only_while_there_is_room_the_one_due_first_ahead() {
    let fixture = Fixture::new("limit-room");
    use_up(&fixture, 3600);
    let first = stopped(&fixture, "First").await;
    // The queue holds the second, so it's started by hand.
    let second = fixture.manager.create(&fixture.project.id, "Second").unwrap().agent.id;
    fixture.manager.start_now(&second).unwrap();
    fixture.wait_until(|| waits(&fixture, &second)).await;
    reset(&fixture);
    fixture.manager.agents.lock().unwrap().get_mut(&first).unwrap().agent.limit_wait.as_mut().unwrap().until -= 60;
    fixture.manager.set_options(AgentOptions { max_agents: Some(1), ..AgentOptions::default() });
    let busy = fixture.manager.create(&fixture.project.id, "please-ask first").unwrap().agent.id;
    fixture.wait_for(&busy, AgentStatus::NeedsYou).await;

    fixture.manager.go_on_after_resets();
    assert_eq!((went_on(&fixture, &first), went_on(&fixture, &second)), (0, 0), "no room");
    fixture.manager.discard(&busy).await.unwrap();
    fixture.manager.go_on_after_resets();
    assert_eq!(went_on(&fixture, &first), 1);
    fixture.wait_for(&first, AgentStatus::Idle).await;
    fixture.manager.go_on_after_resets();
    assert_eq!(went_on(&fixture, &second), 1);
}

#[tokio::test]
async fn new_tasks_on_the_plan_wait_for_the_reset_and_those_on_a_provider_do_not() {
    let api = MockApi::start(vec![(200, text_reply("Done."))]).await;
    let fixture = Fixture::new("limit-queue");
    fixture.manager.set_options(api.options());
    use_up(&fixture, 3600);
    stopped(&fixture, "Work all night").await;

    let held = fixture.manager.create(&fixture.project.id, "Next task").unwrap().agent.id;
    let started = fixture.manager.create_with(&fixture.project.id, "On a provider", Some(on_test("m")), None).unwrap().agent.id;
    fixture.wait_for(&started, AgentStatus::Idle).await;
    fixture.manager.start_queued();
    assert_eq!(fixture.agent(&held).agent.status, AgentStatus::Queued);

    reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_for(&held, AgentStatus::Idle).await;
    assert_eq!(turns(&fixture, &held), 1);
}

#[tokio::test]
async fn a_task_held_by_the_limit_starts_once_its_project_picks_a_provider() {
    let api = MockApi::start(vec![(200, text_reply("Done."))]).await;
    let fixture = Fixture::new("limit-project-model");
    fixture.manager.set_options(api.options());
    use_up(&fixture, 3600);
    stopped(&fixture, "Work all night").await;
    let held = fixture.manager.create(&fixture.project.id, "Next task").unwrap().agent.id;
    assert_eq!(fixture.agent(&held).agent.status, AgentStatus::Queued);

    let mut settings = setup::ProjectSettings::default();
    settings.defaults.model = Some(on_test("m"));
    fixture.manager.save_project_settings(&fixture.project.id, settings).unwrap();
    fixture.wait_for(&held, AgentStatus::Idle).await;
    assert_eq!(fixture.agent(&held).runtime, Some(Runtime::Engine), "it ran on the provider, not in Claude Code");
}

#[tokio::test]
async fn one_models_own_limit_does_not_hold_other_tasks() {
    let fixture = Fixture::new("limit-one-model");
    use_up_as(&fixture, 3600, "seven_day_opus");
    stopped(&fixture, "Work all night").await;
    let next = fixture.manager.create(&fixture.project.id, "Next task").unwrap().agent.id;
    assert_ne!(fixture.agent(&next).agent.status, AgentStatus::Queued);
}

#[tokio::test]
async fn a_task_the_limit_stopped_is_not_merged_on_its_own_or_sent_its_teams_reports() {
    let fixture = Fixture::new("limit-merge");
    let id = fixture.manager.create(&fixture.project.id, "please-write").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    use_up(&fixture, 3600);
    fixture.manager.send(&id, "Now the other half").unwrap();
    fixture.wait_until(|| waits(&fixture, &id)).await;

    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();
    fixture.manager.advance(&id).await;
    assert!(fixture.manager.agent(&id).is_ok_and(|agent| agent.merge_when_ready.on), "it's half done");
    assert!(!fixture.test.repo.join("made.txt").exists());

    // Finished after the reset, it is merged.
    reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| fixture.manager.agent(&id).is_err()).await;
    assert!(fixture.test.repo.join("made.txt").is_file());
}

#[tokio::test]
async fn a_lead_hears_of_a_worker_only_once_it_really_finished() {
    let fixture = Fixture::new("limit-worker");
    let (lead, worker) = lead_with_worker(&fixture).await;
    use_up(&fixture, 3600);
    fixture.manager.send(&worker, "More work").unwrap();
    fixture.wait_until(|| waits(&fixture, &worker)).await;
    assert!(!fixture.manager.agent(&worker).unwrap().unreported);
    assert!(fixture.manager.child(&lead, &worker).unwrap().waits_for_limit);
    let heard = user_texts(&fixture.manager.transcript(&lead).unwrap()).len();

    reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| user_texts(&fixture.manager.transcript(&lead).unwrap()).len() == heard + 1).await;
}

#[tokio::test]
async fn a_lead_that_waits_itself_gets_its_reports_after_it_went_on() {
    let fixture = Fixture::new("limit-lead");
    let (lead, worker) = lead_with_worker(&fixture).await;
    use_up(&fixture, 3600);
    fixture.manager.send(&lead, "More work").unwrap();
    fixture.wait_until(|| waits(&fixture, &lead)).await;
    let _ = fixture.manager.update(&worker, |saved| saved.agent.unreported = true);
    fixture.manager.report_after_turn(&worker);
    assert!(waits(&fixture, &lead), "a report doesn't end its wait");

    reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| !fixture.manager.agent(&worker).unwrap().unreported).await;
    assert_eq!(went_on(&fixture, &lead), 1);
}

#[tokio::test]
async fn a_reviewer_the_limit_stopped_still_reviews_and_cancelling_it_hands_merging_back() {
    let fixture = Fixture::new("limit-reviewer");
    let id = fixture.manager.create(&fixture.project.id, "please-write").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    use_up(&fixture, 3600);
    fixture.manager.set_merge_when_ready(&id, true, true).unwrap();
    fixture.wait_until(|| fixture.manager.children(&id).iter().any(|reviewer| reviewer.limit_wait.is_some())).await;
    fixture.wait_until(|| fixture.manager.agent(&id).unwrap().merge_when_ready.reviewer.is_some()).await;
    assert!(fixture.manager.agent(&id).unwrap().merge_when_ready.on);
    assert!(fixture.manager.review(&id).is_err(), "its review isn't over");

    let reviewer = fixture.manager.children(&id)[0].id.clone();
    fixture.manager.cancel_limit_wait(&reviewer).unwrap();
    assert!(!fixture.manager.agent(&id).unwrap().merge_when_ready.on);
    assert!(fixture.manager.cancel_limit_wait(&reviewer).is_err(), "cancelled once");
}

#[tokio::test]
async fn an_archived_task_does_not_go_on() {
    let fixture = Fixture::new("limit-archive");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    reset(&fixture);
    fixture.manager.archive(&id).await.unwrap();
    assert!(!waits(&fixture, &id));
    fixture.manager.go_on_after_resets();
    assert_eq!(went_on(&fixture, &id), 0);
}

#[tokio::test]
async fn turning_the_setting_off_ends_every_wait_and_starts_the_queue() {
    let fixture = Fixture::new("limit-off");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let held = fixture.manager.create(&fixture.project.id, "Next task").unwrap().agent.id;
    assert_eq!(fixture.agent(&held).agent.status, AgentStatus::Queued);

    fixture.manager.set_options(AgentOptions { continue_after_limit: false, ..AgentOptions::default() });
    assert!(!waits(&fixture, &id));
    fixture.wait_until(|| turns(&fixture, &held) == 1).await;
    assert!(!waits(&fixture, &held), "stopped at the limit too, it's left to the user");
}

#[tokio::test]
async fn a_task_that_came_to_wait_just_as_the_setting_was_turned_off_does_not_go_on() {
    let fixture = Fixture::new("limit-off-late");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    reset(&fixture);
    fixture.manager.options.lock().unwrap().continue_after_limit = false;
    fixture.manager.go_on_after_resets();
    assert_eq!((went_on(&fixture, &id), waits(&fixture, &id)), (0, false));
}

#[tokio::test]
async fn a_turn_the_user_stops_or_a_limit_without_a_reset_does_not_wait() {
    let fixture = Fixture::new("limit-not");
    let id = fixture.manager.create(&fixture.project.id, "please-ask first").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    fixture.manager.stop(&id).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(!waits(&fixture, &id));

    std::fs::write(fixture.test.root.join("claude.log.limited"), r#"{"status":"rejected","resetsAt":1,"errorCode":"credits_required"}"#).unwrap();
    fixture.manager.send(&id, "Go on").unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert!(!waits(&fixture, &id));
}

#[tokio::test]
async fn the_mac_stays_awake_for_a_task_that_goes_on_within_hours_but_not_days() {
    let fixture = Fixture::new("limit-awake");
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    fixture.manager.options.lock().unwrap().keep_awake = true;
    assert!(fixture.manager.wants_awake());
    fixture.manager.agents.lock().unwrap().get_mut(&id).unwrap().agent.limit_wait.as_mut().unwrap().until += 3 * 24 * 3600;
    assert!(!fixture.manager.wants_awake());
}

#[tokio::test]
async fn a_task_merged_on_github_that_waits_for_the_limit_is_archived_only_once_it_went_on() {
    let fixture = Fixture::new("limit-archive");
    fixture.manager.set_options(AgentOptions { archive_merged_on_github: true, ..AgentOptions::default() });
    use_up(&fixture, 3600);
    let id = stopped(&fixture, "Work all night").await;
    let merged = |saved: &mut Saved| {
        saved.agent.merged = true;
        saved.agent.pull_request_watch.archive = true;
    };
    fixture.manager.change(&id, true, merged).unwrap();
    fixture.manager.archive_merged_on_github().await;
    assert!(!fixture.manager.is_archived(&id) && waits(&fixture, &id), "its turn isn't over");

    reset(&fixture);
    fixture.manager.go_on_after_resets();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.archive_merged_on_github().await;
    assert!(fixture.manager.is_archived(&id));
}

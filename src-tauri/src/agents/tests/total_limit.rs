//! The daily and weekly limits over all agents: what they count, whom they hold, and what has
//! held work go on, once.

use super::*;
use crate::agents::spending::{Ledger, Limits, Period, Turn};

fn daily(limit: f64) -> AgentOptions {
    AgentOptions { total: Limits { day: Some(limit), week: None }, ..AgentOptions::default() }
}

/// Another agent spends `cost_usd` today.
fn spend(fixture: &Fixture, cost_usd: f64) {
    let turn = Turn { project_id: "other", provider: "claude_code", model: "", task_id: "other", title: "Other", cost_usd };
    fixture.manager.spending.lock().unwrap().add(&crate::clock::today(), &turn);
}

/// A day goes by: everything spent, and gone on over, was a day earlier.
fn a_day_passes(manager: &AgentManager) {
    let earlier = |day: &str| day.parse::<jiff::civil::Date>().unwrap().yesterday().unwrap().to_string();
    let mut ledger = manager.spending.lock().unwrap();
    ledger.days.iter_mut().for_each(|spent| spent.day = earlier(&spent.day));
    ledger.lifted.iter_mut().for_each(|lifted| lifted.day = earlier(&lifted.day));
}

fn spent(manager: &AgentManager) -> f64 {
    (manager.spending().total_usd * 1e6).round() / 1e6
}

fn has_spent(fixture: &Fixture, usd: f64) -> bool {
    (spent(&fixture.manager) - usd).abs() < 1e-9
}

/// Whether the agent waits for the spending limit.
fn held(fixture: &Fixture, id: &str) -> bool {
    let agent = fixture.manager.agent(id).unwrap();
    agent.status == AgentStatus::Idle && agent.limit_wait.is_some_and(|wait| wait.spending)
}

fn told(fixture: &Fixture, id: &str) -> Vec<String> {
    user_texts(&fixture.manager.transcript(id).unwrap())
}

fn turns(fixture: &Fixture, id: &str) -> usize {
    kinds(&fixture.manager.transcript(id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count()
}

fn start(fixture: &Fixture, prompt: &str) -> String {
    fixture.manager.create(&fixture.project.id, prompt).unwrap().agent.id
}

async fn idle(fixture: &Fixture, prompt: &str) -> String {
    let id = start(fixture, prompt);
    fixture.wait_until(|| turns(fixture, &id) == 1).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    id
}

/// The messages the fake Claude Code was given, without what Vixen asks it itself.
fn given(fixture: &Fixture) -> String {
    std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap_or_default()
}

#[tokio::test]
async fn engine_agents_at_work_share_the_limit_and_go_on_by_themselves_the_next_day() {
    let step = || (200, costly(tool_reply("", "Bash", json!({ "command": "ls" })), 0.6));
    let api = MockApi::start(vec![step(), step(), step(), step(), step(), step()]).await;
    let fixture = Fixture::new("total-engine");
    fixture.manager.set_options(AgentOptions { total: Limits { day: Some(1.0), week: None }, ..api.options() });
    let ids: Vec<String> = ["One", "Two"].into_iter().map(|prompt| fixture.manager.create_with(&fixture.project.id, prompt, Some(on_test("m")), None).unwrap().agent.id).collect();
    fixture.wait_until(|| ids.iter().all(|id| held(&fixture, id))).await;
    // At $0.60 a request two reach it, and a third may have been under way by then.
    let asked = api.count();
    assert!((2..=3).contains(&asked), "{asked}");
    let asked_usd = [0.0, 0.6, 1.2, 1.8][asked];
    assert_eq!(spent(&fixture.manager), asked_usd, "each request once, also after the turns ended");
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&ids[0]).unwrap()).contains("the spending limit for all agents is reached")).await;
    assert_eq!(fixture.manager.spending().reached.map(|reached| (reached.period, reached.limit_usd)), Some((Period::Day, 1.0)));

    let refused = fixture.manager.send_from_user(&ids[0], "Go on", &[]).unwrap_err();
    assert!(refused.contains("daily limit of $1.00"), "{refused}");
    fixture.manager.look_at_limits();
    assert_eq!(api.count(), asked, "nothing goes on meanwhile");

    a_day_passes(&fixture.manager);
    fixture.manager.look_at_limits();
    fixture.wait_until(|| api.count() > asked).await;
    fixture.wait_until(|| ids.iter().all(|id| turns(&fixture, id) == 2)).await;
}

#[tokio::test]
async fn a_message_sent_during_the_turn_the_limit_stops_waits_with_it() {
    let fixture = Fixture::new("total-waiting-message");
    let gate = fixture.test.root.join("go");
    let command = format!("until [ -e '{}' ]; do sleep 0.05; done", gate.display());
    let api = MockApi::start(vec![(200, tool_reply("", "Bash", json!({ "command": command }))), (200, text_reply("Both done."))]).await;
    fixture.manager.set_options(AgentOptions { total: Limits { day: Some(1.0), week: None }, permission_mode: "allowAll".into(), ..api.options() });
    let id = fixture.manager.create_with(&fixture.project.id, "One", Some(on_test("m")), None).unwrap().agent.id;
    fixture.wait_until(|| kinds(&fixture.manager.transcript(&id).unwrap()).contains(&"tool")).await;
    fixture.manager.send(&id, "And two").unwrap();
    spend(&fixture, 2.0);
    std::fs::write(&gate, "").unwrap();
    fixture.wait_until(|| held(&fixture, &id)).await;
    assert_eq!(api.count(), 1, "the message makes no request either");
    let told = fixture.host.notifications.lock().unwrap().clone();
    assert!(!told.iter().any(|(_, body)| body.starts_with("Finished")), "{told:?}");

    a_day_passes(&fixture.manager);
    fixture.manager.look_at_limits();
    fixture.wait_until(|| api.count() == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let asked = api.request(1)["messages"].to_string();
    assert_eq!(asked.matches("And two").count(), 1, "{asked}");
    assert!(!held(&fixture, &id));
}

#[tokio::test]
async fn claude_code_stops_once_its_call_is_answered_and_its_turn_costs_what_it_says_in_the_end() {
    let fixture = Fixture::new("total-claude");
    fixture.manager.set_options(daily(1.0));
    let hold = fixture.test.root.join("claude.log.hold-call");
    std::fs::write(&hold, "").unwrap();
    let id = start(&fixture, "please-work-hard");
    fixture.wait_until(|| has_spent(&fixture, 2.0)).await;
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Working, "not in the middle of a call");
    assert!(!given(&fixture).contains("interrupt"));

    std::fs::remove_file(&hold).unwrap();
    fixture.wait_until(|| held(&fixture, &id)).await;
    fixture.wait_until(|| has_spent(&fixture, 1.5)).await;
    assert_eq!(fixture.agent(&id).agent.cost_usd, 1.5);
    assert_eq!(given(&fixture).matches("\"interrupt\"").count(), 1);
    assert!(fixture.host.alerts.lock().unwrap().contains(&(Alert::Stopped, "Stopped at the spending limit.".into())));

    // It's not done, so nothing takes it for that, and one message has it go on.
    fixture.manager.go_on_over_limit();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    assert!(told(&fixture, &id)[1].starts_with("The user's spending limit stopped your last turn"));
    assert!(!held(&fixture, &id));
}

#[tokio::test]
async fn a_turn_the_user_stops_at_the_limit_stays_stopped() {
    let fixture = Fixture::new("total-user-stop");
    let hold = fixture.test.root.join("claude.log.hold-call");
    std::fs::write(&hold, "").unwrap();
    let id = start(&fixture, "please-work-hard");
    fixture.wait_until(|| has_spent(&fixture, 2.0)).await;
    fixture.manager.set_options(daily(1.0));
    fixture.manager.stop(&id).unwrap();
    // Its call is answered only now, as Claude Code does with one it cancels.
    std::fs::remove_file(&hold).unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 1).await;
    assert!(!held(&fixture, &id));
    fixture.manager.go_on_over_limit();
    assert_eq!(told(&fixture, &id).len(), 1);
}

#[tokio::test]
async fn new_tasks_workers_reviews_side_questions_and_schedules_are_all_held() {
    let fixture = Fixture::new("total-everyone");
    let lead = fixture.manager.create_picked(&fixture.project.id, "please-write it", Picks { lead: true, ..Picks::default() }).unwrap().agent.id;
    fixture.wait_until(|| turns(&fixture, &lead) == 1).await;
    fixture.wait_for(&lead, AgentStatus::Idle).await;
    fixture.manager.set_options(daily(5.0));
    spend(&fixture, 5.0);
    let runs = || fixture.log().lines().filter(|line| line.starts_with("-p")).count();
    let before = runs();

    let schedule: crate::schedules::Schedule = serde_json::from_value(json!({
        "id": "s", "name": "Tidy up", "project_id": fixture.project.id, "prompt": "Scheduled", "repeat": "hourly", "time": "09:00", "weekday": 1, "on": true, "created_at": Stamp::now(),
    }))
    .unwrap();
    let scheduled = fixture.manager.start_scheduled(&schedule).unwrap();
    let worker = fixture.manager.spawn(&lead, "Work", false, None).unwrap().agent.id;
    let task = start(&fixture, "A task");
    for id in [&scheduled, &worker, &task] {
        assert_eq!(fixture.agent(id).agent.status, AgentStatus::Queued);
        assert!(fixture.manager.start_now(id).unwrap_err().contains("daily limit"));
    }
    let reviewer = fixture.manager.review(&lead).unwrap().agent.id;
    assert!(held(&fixture, &reviewer));
    assert!(fixture.manager.review(&lead).is_err(), "one review at a time, waiting too");
    assert!(fixture.manager.ask_side(&lead, "What is this?").unwrap_err().contains("daily limit"));
    assert!(fixture.manager.research(&lead, "{}", &[], None, "Look").await.unwrap_err().contains("daily limit"));
    fixture.manager.look_at_limits();
    assert_eq!(runs(), before, "nothing started");

    // Raised, each goes on, the reviewer with what it was asked.
    fixture.manager.set_options(daily(50.0));
    fixture.wait_until(|| [&scheduled, &worker, &task, &reviewer].iter().all(|id| turns(&fixture, id) >= 1)).await;
    assert_eq!(told(&fixture, &reviewer).len(), 2);
    assert!(given(&fixture).contains("Review the changes on this branch."), "{}", given(&fixture));
}

#[tokio::test]
async fn a_task_the_limit_is_reached_for_while_its_set_up_starts_on_its_message_later() {
    let mut fixture = Fixture::new("total-setup");
    fixture.manager.set_options(daily(5.0));
    // Setting it up waits for its name.
    let id = start(&fixture, "name-late please-write it");
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Preparing);
    spend(&fixture, 5.0);
    fixture.wait_until(|| held(&fixture, &id)).await;
    assert!(given(&fixture).is_empty(), "it wasn't told anything");

    // Vixen opens again: it still waits, and still has its message.
    fixture.manager.save_spending();
    fixture.manager.stop_all();
    fixture.manager = Fixture::manager(&fixture.test, fixture.host.clone());
    fixture.manager.set_options(daily(5.0));
    assert!(held(&fixture, &id));
    a_day_passes(&fixture.manager);
    fixture.manager.look_at_limits();
    fixture.wait_until(|| turns(&fixture, &id) == 1).await;
    assert!(fixture.agent(&id).agent.worktree.join("made.txt").exists(), "it did what it was asked");
}

#[tokio::test]
async fn a_message_after_the_wait_was_cancelled_brings_the_first_one_along() {
    let fixture = Fixture::new("total-cancelled");
    fixture.manager.set_options(daily(5.0));
    let id = start(&fixture, "name-late please-write it");
    spend(&fixture, 5.0);
    fixture.wait_until(|| held(&fixture, &id)).await;
    fixture.manager.cancel_limit_wait(&id).unwrap();
    fixture.manager.go_on_over_limit();
    assert_eq!((held(&fixture, &id), turns(&fixture, &id)), (false, 0), "cancelled, it stays");
    fixture.manager.send_from_user(&id, "Go ahead", &[]).unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 1).await;
    assert!(fixture.agent(&id).agent.worktree.join("made.txt").exists());
}

#[tokio::test]
async fn a_report_vixen_has_for_a_held_agent_waits_and_is_told_once() {
    let fixture = Fixture::new("total-report");
    let id = idle(&fixture, "Look around").await;
    fixture.manager.set_options(daily(5.0));
    spend(&fixture, 5.0);
    fixture.manager.send_message(&id, "Your worker is done.", attachments::Along::default(), Sender::ByItself).unwrap();
    fixture.manager.send_or_hold_back(&id, "The check failed.").unwrap();
    assert!(held(&fixture, &id));
    assert_eq!(told(&fixture, &id).len(), 1);
    fixture.manager.go_on_over_limit();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.manager.look_at_limits();
    assert_eq!(told(&fixture, &id)[1..], ["Your worker is done.\n\n---\n\nThe check failed."]);
}

#[tokio::test(flavor = "multi_thread")]
async fn whatever_releases_held_work_at_once_has_each_task_go_on_once() {
    let fixture = Fixture::new("total-once");
    let mut ids = Vec::new();
    for prompt in ["One", "Two", "Three"] {
        ids.push(idle(&fixture, prompt).await);
    }
    fixture.manager.set_options(daily(5.0));
    spend(&fixture, 5.0);
    for id in &ids {
        fixture.manager.hold_back(id, "Go on with it.").unwrap();
    }
    let waiting = start(&fixture, "Queued");
    a_day_passes(&fixture.manager);
    let runtime = tokio::runtime::Handle::current();
    std::thread::scope(|scope| {
        for turn in 0..9 {
            let (manager, runtime) = (&fixture.manager, runtime.clone());
            scope.spawn(move || {
                let _inside = runtime.enter();
                match turn % 3 {
                    0 => manager.look_at_limits(),
                    1 => manager.set_options(daily(5.0 + f64::from(turn))),
                    _ => manager.go_on_over_limit(),
                }
            });
        }
    });
    fixture.wait_until(|| ids.iter().all(|id| turns(&fixture, id) == 2) && turns(&fixture, &waiting) == 1).await;
    fixture.manager.look_at_limits();
    assert!(ids.iter().all(|id| told(&fixture, id).len() == 2), "each was told once");
    assert_eq!(told(&fixture, &waiting).len(), 1);
}

#[tokio::test]
async fn held_tasks_go_on_only_as_there_is_room_and_not_while_on_hold() {
    let fixture = Fixture::new("total-room");
    let (first, second) = (idle(&fixture, "One").await, idle(&fixture, "Two").await);
    let options = |limit| AgentOptions { max_agents: Some(1), ..daily(limit) };
    fixture.manager.set_options(options(5.0));
    spend(&fixture, 5.0);
    for id in [&first, &second] {
        fixture.manager.hold_back(id, "please-ask first").unwrap();
    }
    fixture.manager.set_options(options(50.0));
    fixture.wait_for(&first, AgentStatus::NeedsYou).await;
    assert!(held(&fixture, &second));
    fixture.manager.hold(&second, None, Stamp::now()).await.unwrap();
    fixture.manager.stop(&first).unwrap();
    fixture.wait_for(&first, AgentStatus::Idle).await;
    fixture.manager.look_at_limits();
    assert!(held(&fixture, &second), "put aside by the user");
    fixture.manager.take_off_hold(&second).unwrap();
    fixture.manager.look_at_limits();
    fixture.wait_for(&second, AgentStatus::NeedsYou).await;
}

#[tokio::test]
async fn discarding_or_archiving_a_task_leaves_what_it_spent_also_in_the_middle_of_a_turn() {
    let fixture = Fixture::new("total-discard");
    let (done, working, archived) = (idle(&fixture, "please-spend-100").await, start(&fixture, "please-work-hard"), start(&fixture, "please-work-hard"));
    fixture.wait_until(|| has_spent(&fixture, 5.0)).await;
    fixture.manager.discard(&done).await.unwrap();
    fixture.manager.discard(&working).await.unwrap();
    fixture.manager.archive(&archived).await.unwrap();
    assert_eq!(spent(&fixture.manager), 5.0);
    fixture.manager.set_options(daily(5.0));
    let next = start(&fixture, "Next");
    assert_eq!(fixture.agent(&next).agent.status, AgentStatus::Queued);
}

#[tokio::test]
async fn what_a_turn_spent_before_vixen_closed_still_counts_and_only_once() {
    let mut fixture = Fixture::new("total-restart");
    let id = start(&fixture, "please-work-hard");
    fixture.wait_until(|| has_spent(&fixture, 2.0)).await;
    fixture.manager.save_spending();
    fixture.manager.stop_all();
    fixture.manager = Fixture::manager(&fixture.test, fixture.host.clone());
    assert_eq!(spent(&fixture.manager), 2.0);
    assert_eq!(fixture.agent(&id).agent.cost_usd, 2.0, "towards the task's own limit too");
    fixture.manager.set_options(daily(2.0));
    assert!(fixture.manager.continue_agent(&id).unwrap_err().contains("daily limit"));
    assert_eq!(fixture.manager.continue_all(), None, "it isn't refused, it waits");
    assert!(fixture.agent(&id).waits_to_continue);
    fixture.manager.set_options(daily(20.0));
    fixture.wait_until(|| turns(&fixture, &id) == 1).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    // This Claude Code tells no tokens, so its cent may be of the turn counted before: it isn't added.
    fixture.wait_until(|| !fixture.manager.spending.lock().unwrap().open.contains_key(&id)).await;
    assert_eq!(spent(&fixture.manager), 2.0);
    let cost = || fixture.agent(&id).agent.cost_usd;
    fixture.wait_until(|| (cost() - 2.0).abs() < 1e-9).await;
    fixture.manager.send(&id, "And again").unwrap();
    fixture.wait_until(|| has_spent(&fixture, 2.01) && (cost() - 2.01).abs() < 1e-9).await;
}

#[tokio::test]
async fn a_history_that_cant_be_saved_holds_agents_as_well_and_is_saved_later() {
    let fixture = Fixture::new("total-unsaved");
    fixture.manager.set_options(daily(1.0));
    let file = fixture.test.root.join("data").join(SPENDING_FILE);
    // A folder in its place: the save fails.
    let _ = std::fs::remove_file(&file);
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    idle(&fixture, "please-spend-100").await;
    fixture.wait_until(|| fixture.manager.total_reached().is_some()).await;
    let next = start(&fixture, "Next");
    fixture.manager.look_at_limits();
    assert_eq!(fixture.agent(&next).agent.status, AgentStatus::Queued);

    std::fs::remove_dir_all(&file).unwrap();
    fixture.manager.look_at_limits();
    let saved: Ledger = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved.week(&crate::clock::today()).total_usd, 1.0);
}

#[tokio::test]
async fn without_a_limit_nothing_is_held_however_much_is_spent() {
    let fixture = Fixture::new("total-none");
    spend(&fixture, 1_000_000.0);
    assert_eq!(fixture.manager.spending().reached, None);
    let id = idle(&fixture, "Look around").await;
    fixture.manager.send_from_user(&id, "And again", &[]).unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
}

#[tokio::test]
async fn a_held_task_that_spent_its_own_limit_waits_for_the_user_and_takes_nobodys_place() {
    let fixture = Fixture::new("total-own-limit");
    fixture.manager.set_options(AgentOptions { max_agents: Some(1), ..daily(1.0) });
    let first = idle(&fixture, "One").await;
    spend(&fixture, 2.0);
    fixture.manager.hold_back(&first, "A report").unwrap();
    fixture
        .manager
        .update(&first, |saved| {
            saved.agent.budget_usd = Some(1.0);
            saved.agent.cost_usd = 2.0;
        })
        .unwrap();
    let second = start(&fixture, "Two");
    a_day_passes(&fixture.manager);
    assert_eq!(fixture.manager.claim_within_total(), None, "it isn't even tried");
    fixture.manager.look_at_limits();
    fixture.wait_until(|| turns(&fixture, &second) == 1).await;
    assert!(held(&fixture, &first));

    fixture.manager.raise_budget(&first, 5.0).unwrap();
    fixture.wait_until(|| turns(&fixture, &first) == 2).await;
    assert!(told(&fixture, &first).iter().any(|text| text.contains("A report")));
}

#[tokio::test]
async fn a_subagent_gets_no_more_than_its_task_may_still_spend() {
    let fixture = Fixture::new("total-research");
    let id = idle(&fixture, "One").await;
    let spent = |usd: f64| {
        fixture
            .manager
            .update(&id, |saved| {
                saved.agent.budget_usd = Some(1.0);
                saved.agent.cost_usd = usd;
            })
            .unwrap();
    };
    spent(0.75);
    let answer = fixture.manager.research(&id, "{}", &[], None, "Look").await;
    let log = std::fs::read_to_string(fixture.test.root.join("claude.log.research")).unwrap_or_default();
    assert!(log.contains("--max-budget-usd 0.25"), "{answer:?} {log}");
    spent(1.0);
    assert!(fixture.manager.research(&id, "{}", &[], None, "Look").await.unwrap_err().contains("spent its limit"));
}

#[tokio::test]
async fn news_for_a_failed_task_waits_for_the_limit_and_is_told_then() {
    let fixture = Fixture::new("total-failed");
    let id = idle(&fixture, "Look around").await;
    let quiet = idle(&fixture, "Look elsewhere").await;
    for id in [&id, &quiet] {
        fixture.manager.update(id, |saved| saved.agent.status = AgentStatus::Failed).unwrap();
    }
    fixture.manager.set_options(daily(5.0));
    spend(&fixture, 5.0);
    fixture.manager.send_or_hold_back(&id, "The check failed.").unwrap();
    assert_eq!(told(&fixture, &id).len(), 1);

    fixture.manager.go_on_over_limit();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;
    fixture.manager.look_at_limits();
    assert_eq!(told(&fixture, &id)[1..], ["The check failed."]);
    assert_eq!(told(&fixture, &quiet).len(), 1, "one with nothing to hear stays failed");
}

#[tokio::test]
async fn news_that_comes_just_as_a_held_task_goes_on_is_told_too() {
    let fixture = Fixture::new("total-late-news");
    let id = idle(&fixture, "Look around").await;
    fixture.manager.set_options(daily(5.0));
    spend(&fixture, 5.0);
    fixture.manager.hold_back(&id, "The check failed.").unwrap();
    // It is about to go on with those words when more news comes.
    fixture.manager.hold_back(&id, "Ann commented.").unwrap();
    fixture.manager.options.lock().unwrap().total = Limits::default();
    fixture.manager.send_message(&id, "The check failed.", attachments::Along::default(), Sender::WithinTotal { told: 1 }).unwrap();
    fixture.wait_until(|| turns(&fixture, &id) == 2).await;

    let all = told(&fixture, &id).join("\n");
    assert_eq!((all.matches("The check failed.").count(), all.matches("Ann commented.").count()), (1, 1), "{all}");
    assert!(given(&fixture).contains("Ann commented."), "the agent gets it, not only the transcript");
}

#[tokio::test]
async fn a_turn_counts_on_the_model_it_ran_on_when_the_user_picks_another_meanwhile() {
    let fixture = Fixture::new("total-model-picked");
    let id = start(&fixture, "please-work-hard");
    fixture.wait_until(|| has_spent(&fixture, 2.0)).await;
    let other = ModelChoice { provider: crate::providers::CLAUDE_CODE.into(), model: "another".into() };
    fixture.manager.update(&id, |saved| saved.agent.choice = Some(other)).unwrap();
    fixture.manager.stop(&id).unwrap();
    fixture.wait_until(|| has_spent(&fixture, 1.5)).await;
    let ledger = fixture.manager.spending.lock().unwrap();
    assert!(ledger.days.iter().all(|spent| spent.model.is_empty()), "{:?}", ledger.days);
}

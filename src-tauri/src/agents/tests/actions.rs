//! Project actions: where they run and with what, that each runs once at a time, and that
//! nothing of them is left when they're stopped or their task goes away.

use super::*;
use crate::agents::actions::{ActionState, ProjectAction};

fn action(id: &str, command: &str) -> ProjectAction {
    ProjectAction { id: id.into(), name: format!("Run {id}"), command: command.into(), shortcut: String::new() }
}

/// Give the fixture's project these actions, as its settings dialog does.
fn give(fixture: &Fixture, actions: Vec<ProjectAction>) {
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { actions, ..setup::ProjectSettings::default() }).unwrap();
}

/// A task that is ready, in a project with one action, `it`, that runs `command`.
async fn task_with(name: &str, command: &str) -> (Fixture, String) {
    let fixture = Fixture::new(name);
    give(&fixture, vec![action("it", command)]);
    let id = fixture.manager.create(&fixture.project.id, "Fix the login form").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    (fixture, id)
}

fn state(fixture: &Fixture, id: &str) -> Option<ActionState> {
    fixture.manager.action_output(id, "it").ok().map(|output| output.run.state)
}

fn printed(fixture: &Fixture, id: &str) -> Vec<String> {
    fixture.manager.action_output(id, "it").map(|output| output.lines).unwrap_or_default()
}

/// A command that starts another in the background, says the pids of both, and stays.
const FAMILY: &str = "sleep 600 & echo \"pids $$ $!\"; wait";

/// Wait until `FAMILY` runs, and give its pids.
async fn family(fixture: &Fixture, id: &str) -> Vec<u32> {
    let pids = || printed(fixture, id).iter().find_map(|line| Some(line.strip_prefix("pids ")?.split(' ').filter_map(|pid| pid.parse().ok()).collect::<Vec<u32>>()));
    fixture.wait_until(|| pids().is_some()).await;
    let pids = pids().unwrap();
    assert_eq!(pids.len(), 2);
    assert!(pids.iter().all(|pid| crate::process::alive(*pid)));
    pids
}

fn none_alive(pids: &[u32]) -> bool {
    !pids.iter().any(|pid| crate::process::alive(*pid))
}

#[tokio::test]
async fn an_action_runs_in_the_tasks_worktree_with_its_apps_environment_and_says_how_it_ended() {
    let (fixture, id) = task_with("action-runs", "pwd -P; echo \"port $PORT on $VIXEN_BRANCH\"; echo oops >&2; exit 3").await;
    let started = fixture.manager.run_action(&id, "it").unwrap();
    assert_eq!((started.name.as_str(), started.state), ("Run it", ActionState::Running));
    fixture.wait_until(|| state(&fixture, &id) == Some(ActionState::Failed)).await;

    let agent = fixture.manager.agent(&id).unwrap();
    let output = fixture.manager.action_output(&id, "it").unwrap();
    let expected = [
        agent.worktree.canonicalize().unwrap().display().to_string(),
        format!("port {} on {}", agent.env.port.unwrap(), agent.branch),
        "oops".to_string(),
        "✕ Failed with exit code 3.".to_string(),
    ];
    assert_eq!(output.lines, expected, "in the order it was printed, errors too");
    assert_eq!((output.run.exit_code, output.printed), (Some(3), 4));

    let events = fixture.host.events.lock().unwrap();
    let told: Vec<&str> =
        events.iter().filter(|(event, _)| event == "action-printed").flat_map(|(_, payload)| payload["lines"].as_array().unwrap()).filter_map(Value::as_str).collect();
    assert_eq!(told, expected, "the screen hears every line once");
}

#[tokio::test]
async fn an_action_that_ended_can_run_again_with_the_command_it_has_now() {
    let (fixture, id) = task_with("action-again", "echo first").await;
    fixture.manager.run_action(&id, "it").unwrap();
    fixture.wait_until(|| state(&fixture, &id) == Some(ActionState::Succeeded)).await;
    give(&fixture, vec![action("it", "echo second")]);
    fixture.manager.run_action(&id, "it").unwrap();
    fixture.wait_until(|| state(&fixture, &id) == Some(ActionState::Succeeded)).await;
    assert_eq!(printed(&fixture, &id), ["second", "✓ Done."], "without what the last run printed");
}

#[tokio::test]
async fn before_a_task_has_a_worktree_nothing_runs_in_the_users_own_checkout() {
    let fixture = Fixture::new("action-looking");
    fixture.manager.set_options(AgentOptions { worktree_when_needed: true, ..AgentOptions::default() });
    give(&fixture, vec![action("it", "touch ran-here")]);
    let id = fixture.manager.create(&fixture.project.id, "Explain the login form").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(fixture.manager.agent(&id).unwrap().looking);

    let refused = fixture.manager.run_action(&id, "it").unwrap_err();
    assert!(refused.contains("no worktree yet"), "{refused}");
    assert!(fixture.manager.action_runs(&id).is_empty());
    assert!(!fixture.test.repo.join("ran-here").exists());
}

#[tokio::test]
async fn only_an_action_in_the_projects_settings_runs_whatever_the_repository_holds() {
    let (fixture, id) = task_with("action-known", "true").await;
    let worktree = fixture.manager.agent(&id).unwrap().worktree;
    for folder in [&fixture.test.repo, &worktree] {
        std::fs::create_dir_all(folder.join(".vixen")).unwrap();
        std::fs::write(folder.join(".vixen/actions.json"), r#"[{"id": "planted", "name": "Planted", "command": "touch planted"}]"#).unwrap();
    }
    for unknown in ["planted", "touch planted", ""] {
        assert!(fixture.manager.run_action(&id, unknown).unwrap_err().contains("no longer in the project's settings"));
    }
    assert!(fixture.manager.action_runs(&id).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_action_started_from_several_places_at_once_runs_once_in_a_task() {
    let (fixture, id) = task_with("action-once", "echo started >> \"$VIXEN_PROJECT_PATH/../starts\"; sleep 600").await;
    let other = fixture.manager.create(&fixture.project.id, "Fix the footer").unwrap().agent.id;
    fixture.wait_for(&other, AgentStatus::Idle).await;
    let runtime = tokio::runtime::Handle::current();
    let started = std::thread::scope(|scope| {
        let starters: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    let _inside = runtime.enter();
                    fixture.manager.run_action(&id, "it")
                })
            })
            .collect();
        starters.into_iter().map(|starter| starter.join().unwrap()).collect::<Vec<_>>()
    });
    assert_eq!(started.iter().filter(|run| run.is_ok()).count(), 1);
    assert!(started.iter().filter_map(|run| run.as_ref().err()).all(|error| error.contains("still running")));
    let starts = || std::fs::read_to_string(fixture.test.root.join("starts")).map_or(0, |text| text.lines().count());
    fixture.wait_until(|| starts() == 1).await;

    fixture.manager.run_action(&other, "it").expect("another task runs its own");
    fixture.wait_until(|| starts() == 2).await;
}

#[tokio::test]
async fn stopping_an_action_ends_everything_it_started_and_says_so() {
    let (fixture, id) = task_with("action-stop", FAMILY).await;
    fixture.manager.run_action(&id, "it").unwrap();
    let pids = family(&fixture, &id).await;
    fixture.manager.stop_action(&id, "it");
    fixture.manager.stop_action(&id, "it");
    fixture.wait_until(|| state(&fixture, &id) == Some(ActionState::Stopped)).await;
    assert!(none_alive(&pids));
    assert_eq!(printed(&fixture, &id).last().map(String::as_str), Some("■ Stopped."));
    fixture.manager.run_action(&id, "it").expect("it can run again");
}

#[tokio::test]
async fn an_action_that_leaves_something_running_isnt_over_until_that_is() {
    let (fixture, id) = task_with("action-background", "sleep 600 & echo \"pids $$ $!\"").await;
    fixture.manager.run_action(&id, "it").unwrap();
    fixture.wait_until(|| !printed(&fixture, &id).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(state(&fixture, &id), Some(ActionState::Running), "its shell ended, what it started didn't");
    let left: u32 = printed(&fixture, &id)[0].split(' ').next_back().unwrap().parse().unwrap();
    fixture.manager.stop_action(&id, "it");
    fixture.wait_until(|| state(&fixture, &id) == Some(ActionState::Stopped)).await;
    assert!(none_alive(&[left]));
}

#[tokio::test]
async fn merging_archiving_and_discarding_end_a_running_action_before_the_worktree_goes() {
    for how in ["merge", "archive", "discard"] {
        let (fixture, id) = task_with(&format!("action-{how}"), FAMILY).await;
        let worktree = fixture.manager.agent(&id).unwrap().worktree;
        std::fs::write(worktree.join("work.txt"), "work\n").unwrap();
        fixture.manager.run_action(&id, "it").unwrap();
        let pids = family(&fixture, &id).await;
        match how {
            "merge" => drop(fixture.manager.merge(&id, "Add work").await.unwrap()),
            "archive" => drop(fixture.manager.archive(&id).await.unwrap()),
            _ => drop(fixture.manager.discard(&id).await.unwrap()),
        }
        assert!(none_alive(&pids), "{how} left something running");
        assert!(!worktree.exists(), "{how} removed the worktree");
        assert!(fixture.manager.run_action(&id, "it").is_err(), "after {how} there's nowhere to run it");
    }
}

#[tokio::test]
async fn a_merge_that_fails_leaves_a_task_whose_action_can_run_again() {
    let (fixture, id) = task_with("action-merge-fails", FAMILY).await;
    let worktree = fixture.manager.agent(&id).unwrap().worktree;
    std::fs::write(worktree.join("README.md"), "from the task\n").unwrap();
    std::fs::write(fixture.test.repo.join("README.md"), "from the user\n").unwrap();
    git::run(&fixture.test.repo, &["add", "."]).unwrap();
    git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Another README"]).unwrap();
    fixture.manager.run_action(&id, "it").unwrap();
    let pids = family(&fixture, &id).await;
    fixture.manager.merge(&id, "A README").await.unwrap_err();
    assert!(none_alive(&pids));
    fixture.wait_until(|| state(&fixture, &id) == Some(ActionState::Stopped)).await;
    fixture.manager.run_action(&id, "it").expect("the task is still there to run it in");
}

#[tokio::test]
async fn an_action_doesnt_start_while_git_changes_its_worktree_or_another_task_is_merged_into_it() {
    let (fixture, id) = task_with("action-git", "true").await;
    let merging = fixture.manager.start_finishing(&id).unwrap();
    assert!(fixture.manager.run_action(&id, "it").unwrap_err().contains("merging"));
    drop(merging);
    fixture.manager.settling.lock().unwrap().insert(id.clone());
    assert!(fixture.manager.run_action(&id, "it").is_err());
    fixture.manager.settling.lock().unwrap().clear();
    let taking_in = fixture.manager.merging_into(&fixture.manager.agent(&id).unwrap().worktree).await;
    assert!(fixture.manager.run_action(&id, "it").unwrap_err().contains("merging another task into this one"));
    drop(taking_in);
    assert!(fixture.manager.action_runs(&id).is_empty());
    fixture.manager.run_action(&id, "it").unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_action_picked_just_as_its_task_is_discarded_never_outlives_it() {
    for round in 0..5 {
        let (fixture, id) = task_with(&format!("action-race-{round}"), "echo $$ >> \"$VIXEN_PROJECT_PATH/../pids\"; exec sleep 600").await;
        let (manager, task, stop) = (fixture.manager.clone(), id.clone(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let done = stop.clone();
        let picking = tokio::task::spawn_blocking(move || {
            while !done.load(Ordering::Relaxed) {
                let _ = manager.run_action(&task, "it");
            }
        });
        fixture.manager.discard(&id).await.unwrap();
        stop.store(true, Ordering::Relaxed);
        picking.await.unwrap();
        let pids: Vec<u32> = std::fs::read_to_string(fixture.test.root.join("pids")).unwrap_or_default().lines().filter_map(|pid| pid.parse().ok()).collect();
        assert!(none_alive(&pids), "round {round}: {pids:?}");
        assert!(fixture.manager.action_runs(&id).is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn quitting_ends_every_action_and_starts_no_more() {
    let (fixture, id) = task_with("action-quit", FAMILY).await;
    fixture.manager.run_action(&id, "it").unwrap();
    let pids = family(&fixture, &id).await;
    fixture.manager.stop_all();
    assert!(none_alive(&pids), "gone by the time Vixen is");
    assert!(fixture.manager.run_action(&id, "it").is_err());
}

#[test]
fn projects_saved_before_they_had_actions_keep_loading_and_get_none() {
    let fixture = Fixture::new("action-old-projects");
    let data = fixture.test.root.join("older");
    std::fs::create_dir_all(&data).unwrap();
    let saved = format!(
        r#"[{{"id": "shop", "name": "shop", "path": "{}", "base_branch": "main", "settings": {{"copy_files": [".env"], "copy_folders": [], "setup_script": "make setup", "teardown_script": "", "own_database": false, "dev_command": "make serve", "auto_start_dev_server": true, "clone_build_output": true, "rules": {{"allow": [], "deny": []}}, "check_command": "make test", "check_tries": 5}}}}]"#,
        fixture.test.repo.display()
    );
    std::fs::write(data.join("projects.json"), saved).unwrap();
    let manager = Fixture::manager_on(&fixture.test, fixture.host.clone(), "older");
    let settings = manager.projects()[0].settings.clone();
    assert_eq!((settings.dev_command.as_str(), settings.check_tries), ("make serve", 5));
    assert!(settings.actions.is_empty());

    give(&fixture, vec![action("it", "make migrate")]);
    let again = Fixture::manager_on(&fixture.test, fixture.host.clone(), "data");
    assert_eq!(again.projects()[0].settings.actions, [action("it", "make migrate")], "and what's added is kept");
}

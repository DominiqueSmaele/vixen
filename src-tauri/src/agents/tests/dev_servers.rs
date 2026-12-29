//! Agents' apps as processes: stopping one ends all of it, and starting it again waits for that.

use super::*;

/// An idle task whose project runs `command` as its app.
async fn with_app(fixture: &Fixture, command: &str) -> Agent {
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { dev_command: command.into(), ..setup::ProjectSettings::default() }).unwrap();
    std::fs::write(fixture.test.repo.join(".env"), "APP_KEY=x\n").unwrap();
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await.agent
}

/// The process group of the task's app.
fn group(fixture: &Fixture, id: &str) -> u32 {
    fixture.manager.dev.lock().unwrap().get(id).expect("a running app").pid
}

/// An app that never stops when asked, once it says so.
const STUBBORN: &str = "trap '' TERM; echo ready; while :; do sleep 0.1; done";

#[tokio::test]
async fn an_app_that_wont_stop_is_gone_before_its_worktree_is() {
    let fixture = Fixture::new("app-stubborn");
    let agent = with_app(&fixture, STUBBORN).await;
    fixture.manager.start_dev_server(&agent.id).unwrap();
    fixture.wait_until(|| fixture.manager.dev_server(&agent.id).unwrap().logs.contains(&"ready".to_string())).await;
    let app = group(&fixture, &agent.id);
    fixture.manager.archive(&agent.id).await.unwrap();
    assert!(!crate::process::group_alive(app));
}

#[tokio::test]
async fn starting_an_app_again_ends_the_one_that_is_still_stopping_first() {
    let fixture = Fixture::new("app-again");
    let agent = with_app(&fixture, STUBBORN).await;
    fixture.manager.start_dev_server(&agent.id).unwrap();
    fixture.wait_until(|| fixture.manager.dev_server(&agent.id).unwrap().logs.contains(&"ready".to_string())).await;
    let first = group(&fixture, &agent.id);
    fixture.manager.stop_dev_server(&agent.id);
    fixture.manager.start_dev_server(&agent.id).unwrap();
    assert!(!crate::process::group_alive(first), "it had the port");
    let second = group(&fixture, &agent.id);
    fixture.manager.stop_all();
    assert!(!crate::process::group_alive(second), "nor does one outlive Vixen");
}

#[tokio::test]
async fn an_app_runs_until_all_it_started_is_gone_so_that_can_still_be_stopped() {
    let fixture = Fixture::new("app-background");
    let agent = with_app(&fixture, "sleep 300 & echo gone; exit 1").await;
    fixture.manager.start_dev_server(&agent.id).unwrap();
    let app = group(&fixture, &agent.id);
    fixture.wait_until(|| fixture.manager.dev_server(&agent.id).unwrap().logs.contains(&"gone".to_string())).await;
    fixture.manager.stop_dev_server(&agent.id);
    fixture.manager.dev_server_gone(&agent.id).await;
    assert!(!crate::process::group_alive(app));
}

#[tokio::test]
async fn an_app_that_ends_as_it_starts_says_why() {
    let fixture = Fixture::new("app-fails");
    let agent = with_app(&fixture, "printf 'na\\357ve\\n'; echo 'Cannot find module express' >&2; exit 1").await;
    let error = fixture.manager.preview(&agent.id).await.unwrap_err();
    assert!(error.contains("Cannot find module express") && error.contains("na\u{fffd}ve"), "{error}");
    let view = fixture.manager.dev_server(&agent.id).unwrap();
    assert!(!view.running && view.logs.iter().any(|line| line.contains("Cannot find module")), "and it can still be read later: {:?}", view.logs);
}

#[tokio::test]
async fn another_programs_server_on_the_tasks_port_is_never_shown_as_its_app() {
    let fixture = Fixture::new("app-port-taken");
    let agent = with_app(&fixture, "sleep 300").await;
    // On every address, as Docker listens.
    let other = std::net::TcpListener::bind(("0.0.0.0", agent.env.port.unwrap())).unwrap();
    let error = fixture.manager.preview(&agent.id).await.unwrap_err();
    assert!(error.contains("Something else already answers on port"), "{error}");
    assert!(!fixture.manager.dev_server(&agent.id).unwrap().running);
    drop(other);
}

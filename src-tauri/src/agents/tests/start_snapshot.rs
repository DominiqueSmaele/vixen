//! New tasks whose database starts as a copy of a snapshot the project picked.

use super::*;
use environment::StartSnapshot;

/// Have the project's tasks start with a snapshot of shop, and run `setup_script`.
fn start_with_a_snapshot(fixture: &Fixture, setup_script: &str) -> StartSnapshot {
    with_shop_database(fixture);
    let start = StartSnapshot { service: "mysql".into(), database: "shop".into(), snapshot: "1765880000000.sql".into() };
    let settings = setup::ProjectSettings { start_snapshot: Some(start.clone()), setup_script: setup_script.into(), ..setup::ProjectSettings::default() };
    fixture.manager.save_project_settings(&fixture.project.id, settings).unwrap();
    start
}

/// The setup steps of a task: what each is called, what came of it, and whether it failed.
fn steps(fixture: &Fixture, id: &str) -> Vec<(String, String, bool)> {
    let step = |entry| match entry {
        Entry::Tool { name, summary, output, is_error, .. } if name == "Setup" => Some((summary, output.unwrap_or_default(), is_error)),
        _ => None,
    };
    fixture.manager.transcript(id).unwrap().into_iter().filter_map(step).collect()
}

#[tokio::test]
async fn a_tasks_database_is_filled_from_the_snapshot_before_its_setup_scripts_run() {
    let fixture = Fixture::new("snapshot");
    start_with_a_snapshot(&fixture, "echo migrated");

    let id = fixture.manager.create(&fixture.project.id, "Add a checkout page").unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;

    let name = database_in_use(&agent);
    assert_eq!(*fixture.host.databases.lock().unwrap(), [format!("create {name} from shop")]);
    let steps = steps(&fixture, &id);
    assert_eq!(steps[0], ("Database from the snapshot of shop".into(), "The database is a copy of the snapshot.".into(), false));
    assert!(steps.len() == 2 && steps[1].1.contains("migrated"), "{steps:?}");
    let shown = fixture
        .host
        .events
        .lock()
        .unwrap()
        .iter()
        .any(|(event, payload)| event == "agent-entry" && payload["entry"]["summary"] == "Database from the snapshot of shop · loading it once for all tasks, 45%");
    assert!(shown, "how far it is shows while it's loaded");
    assert!(fixture.log().contains("started as a copy of a snapshot of `shop`"), "the agent knows");

    fixture.manager.discard(&id).await.unwrap();
    assert!(fixture.host.server.lock().unwrap().is_empty(), "it goes with the task");
}

#[tokio::test]
async fn a_task_whose_snapshot_cant_be_copied_starts_with_an_empty_database_and_says_why() {
    let fixture = Fixture::new("snapshot-fails");
    start_with_a_snapshot(&fixture, "");
    *fixture.host.refuses_to_fill.lock().unwrap() = Some("The snapshot of “shop” isn't there anymore. Pick another one in the project's settings.".into());

    let id = fixture.manager.create(&fixture.project.id, "Add a checkout page").unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;

    let name = database_in_use(&agent);
    assert_eq!((fixture.host.databases.lock().unwrap().clone(), agent.env.filled_from), (vec![format!("create {name}")], None));
    let said = entry_texts(&fixture.manager.transcript(&id).unwrap());
    assert!(said.contains("so this task's database starts empty. The snapshot of “shop” isn't there anymore. Pick another one"), "{said}");
    assert!(steps(&fixture, &id)[0].2, "the step failed");
    assert!(!fixture.log().contains("started as a copy"), "the agent isn't told there's data");
}

#[tokio::test]
async fn a_name_thats_taken_is_passed_over_for_a_copy_too() {
    let fixture = Fixture::new("snapshot-taken");
    start_with_a_snapshot(&fixture, "");
    fixture.host.server.lock().unwrap().insert("shop_add_a_checkout_page".into());

    let id = fixture.manager.create(&fixture.project.id, "Add a checkout page").unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;

    assert_eq!(database_in_use(&agent), "shop_add_a_checkout_page_2");
    fixture.manager.discard(&id).await.unwrap();
    assert_eq!(*fixture.host.server.lock().unwrap(), std::collections::HashSet::from(["shop_add_a_checkout_page".to_string()]), "only its own went");
}

#[tokio::test]
async fn a_task_discarded_while_the_snapshot_is_copied_leaves_no_database() {
    let fixture = Fixture::new("snapshot-discarded");
    start_with_a_snapshot(&fixture, "");
    *fixture.host.create_delay.lock().unwrap() = Duration::from_millis(500);
    let id = fixture.manager.create(&fixture.project.id, "Add a checkout page").unwrap().agent.id;
    fixture.wait_until(|| !fixture.host.server.lock().unwrap().is_empty()).await;

    fixture.manager.discard(&id).await.unwrap();

    fixture.wait_until(|| fixture.host.server.lock().unwrap().is_empty()).await;
    assert_eq!(fixture.host.databases.lock().unwrap().iter().filter(|line| line.starts_with("drop")).count(), 1, "it's dropped once");
}

#[tokio::test]
async fn a_database_noted_just_as_its_task_goes_is_dropped_too() {
    let fixture = Fixture::new("snapshot-late");
    start_with_a_snapshot(&fixture, "");
    let id = fixture.manager.create(&fixture.project.id, "Add a checkout page").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(fixture.host.server.lock().unwrap().len(), 1);

    // As when the setup notes it after the discard gave back what the task had.
    fixture.manager.forget(&id);

    fixture.wait_until(|| fixture.host.server.lock().unwrap().is_empty()).await;
}

#[tokio::test]
async fn the_services_hear_which_snapshots_projects_still_start_with() {
    let fixture = Fixture::new("snapshot-told");
    let start = start_with_a_snapshot(&fixture, "");
    let told = || fixture.host.start_snapshots.lock().unwrap().last().cloned();
    assert_eq!(told(), Some(vec![start.clone()]));

    // Without a database of their own, tasks need no copy either.
    let settings = setup::ProjectSettings { start_snapshot: Some(start), own_database: false, ..setup::ProjectSettings::default() };
    fixture.manager.save_project_settings(&fixture.project.id, settings.clone()).unwrap();
    assert_eq!(told(), Some(Vec::new()));
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { own_database: true, ..settings }).unwrap();
    assert_eq!(told().unwrap().len(), 1);
    fixture.manager.remove_project(&fixture.project.id).unwrap();
    assert_eq!(told(), Some(Vec::new()));
}

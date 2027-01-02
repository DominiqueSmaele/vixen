//! Projects' own apps: run from the checkout without changing it, each on a port of its own.

use super::*;
use crate::local_https::{Address, LOCALHOST, TEST};
use project_app::{AppState, ProjectApp, key_of};

/// A server that answers on $PORT, and says first where it thinks it is.
const SERVER: &str = r#"echo "at $APP_URL in $PWD"; exec /usr/bin/perl -MIO::Socket::INET -e '$s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $ENV{PORT}, Listen => 5, ReuseAddr => 1) or die; while ($c = $s->accept) { while (<$c>) { last if /^\r?\n$/ } print $c "HTTP/1.0 200 OK\r\n\r\nhi"; close $c }'"#;

fn runs_with(fixture: &Fixture, command: &str) {
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { dev_command: command.into(), ..setup::ProjectSettings::default() }).unwrap();
}

fn app(fixture: &Fixture) -> ProjectApp {
    fixture.manager.project_apps().into_iter().find(|app| app.project_id == fixture.project.id).unwrap()
}

/// Another project, which runs `command`.
fn another(fixture: &Fixture, name: &str, command: &str) -> Project {
    let project = fixture.manager.create_project(&fixture.test.root.join(name)).unwrap();
    fixture.manager.save_project_settings(&project.id, setup::ProjectSettings { dev_command: command.into(), ..setup::ProjectSettings::default() }).unwrap()
}

#[tokio::test]
async fn a_projects_app_runs_from_its_checkout_at_its_own_address_and_changes_no_file() {
    let fixture = Fixture::new("project-app");
    let env = "APP_URL=https://shop.test\nDB_DATABASE=shop\n";
    std::fs::write(fixture.test.repo.join(".env"), env).unwrap();
    runs_with(&fixture, SERVER);
    assert_eq!((app(&fixture).state, app(&fixture).port), (AppState::Stopped, None));
    // Tests run side by side, and would find the same port free: those that listen have their own.
    fixture.manager.set_project_app_port(&fixture.project.id, 6260).unwrap();

    fixture.manager.start_project_app(&fixture.project.id).await.unwrap();
    fixture.wait_until(|| app(&fixture).state == AppState::Running).await;
    let running = app(&fixture);
    let url = running.url.clone().unwrap();
    assert_eq!(reqwest::get(&url).await.unwrap().text().await.unwrap(), "hi");
    let said = fixture.manager.project_app_logs(&fixture.project.id);
    assert!(said.iter().any(|line| line.starts_with(&format!("at {url} in ")) && line.ends_with(fixture.project.path.file_name().unwrap().to_str().unwrap())), "{said:?}");
    assert_eq!(std::fs::read_to_string(fixture.test.repo.join(".env")).unwrap(), env);
    let target = fixture.manager.webhook_targets().into_iter().find(|target| target.id == key_of(&fixture.project.id)).unwrap();
    assert_eq!(target.app_url.as_deref(), Ok(url.as_str()), "webhooks go to the app that runs");

    fixture.manager.stop_project_app(&fixture.project.id);
    assert_eq!((app(&fixture).state, app(&fixture).error), (AppState::Stopped, None));
    fixture.manager.start_project_app(&fixture.project.id).await.unwrap();
    assert_eq!(app(&fixture).port, running.port, "it keeps its port");
    fixture.wait_until(|| app(&fixture).state == AppState::Running).await;
    let group = fixture.manager.dev.lock().unwrap()[&key_of(&fixture.project.id)].pid;
    fixture.manager.stop_all();
    assert!(!crate::process::group_alive(group), "it ends with Vixen");
}

#[tokio::test]
async fn two_apps_started_at_once_get_a_port_each_and_one_started_twice_runs_once() {
    let fixture = Fixture::new("project-app-two");
    runs_with(&fixture, "echo run; sleep 300");
    let other = another(&fixture, "other", "sleep 300");
    let (first, again, second) =
        tokio::join!(fixture.manager.start_project_app(&fixture.project.id), fixture.manager.start_project_app(&fixture.project.id), fixture.manager.start_project_app(&other.id));
    first.and(again).and(second).unwrap();
    let ports: Vec<Option<u16>> = fixture.manager.project_apps().iter().map(|app| app.port).collect();
    assert!(ports.len() == 2 && ports[0].is_some() && ports[1].is_some() && ports[0] != ports[1], "{ports:?}");
    fixture.wait_until(|| fixture.manager.project_app_logs(&fixture.project.id).contains(&"run".to_string())).await;
    assert_eq!(fixture.manager.project_app_logs(&fixture.project.id).iter().filter(|line| *line == "run").count(), 1);

    let error = fixture.manager.set_project_app_port(&other.id, 4000).unwrap_err();
    assert!(error.contains("Stop the app"), "{error}");
    fixture.manager.stop_project_app(&other.id);
    assert!(fixture.manager.set_project_app_port(&other.id, ports[0].unwrap()).unwrap_err().contains("already"));
    assert!(fixture.manager.set_project_app_port(&other.id, 8100).unwrap_err().contains("tasks"));
    assert!(fixture.manager.set_project_app_port(&other.id, 80).is_err());
    fixture.manager.set_project_app_port(&other.id, 4000).unwrap();
    fixture.manager.stop_all();
}

#[tokio::test]
async fn an_app_that_stops_by_itself_or_cant_start_says_so_until_it_starts_again() {
    let fixture = Fixture::new("project-app-fails");
    let id = fixture.project.id.clone();
    fixture.manager.set_project_app_port(&id, 6270).unwrap();
    let error = fixture.manager.start_project_app(&id).await.unwrap_err();
    assert!(error.contains("Set a dev command"), "{error}");
    assert_eq!(app(&fixture).error, Some(error));

    runs_with(&fixture, "echo broken >&2; exit 3");
    fixture.manager.start_project_app(&id).await.unwrap();
    fixture.wait_until(|| app(&fixture).state == AppState::Stopped && app(&fixture).error.is_some()).await;
    assert!(app(&fixture).error.unwrap().contains("stopped by itself"));
    assert!(fixture.manager.project_app_logs(&id).contains(&"broken".to_string()));

    // Another program has the port now: it's left alone, and never shown as the app.
    let other = std::net::TcpListener::bind(("127.0.0.1", app(&fixture).port.unwrap())).unwrap();
    runs_with(&fixture, SERVER);
    assert!(fixture.manager.start_project_app(&id).await.unwrap_err().contains("Something else"));
    assert_eq!(app(&fixture).state, AppState::Stopped);
    drop(other);
    fixture.manager.start_project_app(&id).await.unwrap();
    fixture.wait_until(|| app(&fixture).state == AppState::Running).await;
    assert_eq!(app(&fixture).error, None);
    fixture.manager.stop_all();
}

#[tokio::test]
async fn removing_a_project_ends_its_app() {
    let fixture = Fixture::new("project-app-removed");
    let other = another(&fixture, "other", STAYS);
    fixture.manager.start_project_app(&other.id).await.unwrap();
    let group = fixture.manager.dev.lock().unwrap()[&key_of(&other.id)].pid;
    fixture.manager.remove_project(&other.id).unwrap();
    fixture.wait_until(|| !crate::process::group_alive(group)).await;
    assert!(fixture.manager.start_project_app(&other.id).await.is_err());
    assert!(fixture.manager.project_apps().iter().all(|app| app.project_id != other.id));
}

const STAYS: &str = "sleep 300";

fn https(port: u16) -> Address {
    Address { port, ending: TEST, certificate: "/vixen/https/authority.pem".into(), certificates: "/vixen/https/certificates".into() }
}

fn pid(manager: &AgentManager, id: &str) -> Option<u32> {
    manager.dev.lock().unwrap().get(&key_of(id)).map(|server| server.pid)
}

#[tokio::test]
async fn an_app_left_on_runs_again_at_the_next_start_on_the_same_port_and_one_switched_off_doesnt() {
    let fixture = Fixture::new("project-app-next-start");
    runs_with(&fixture, STAYS);
    let other = another(&fixture, "other", STAYS);
    fixture.manager.set_project_app_port(&fixture.project.id, 6250).unwrap();
    fixture.manager.start_project_app(&fixture.project.id).await.unwrap();
    fixture.manager.start_project_app(&other.id).await.unwrap();
    fixture.manager.stop_project_app(&other.id);
    fixture.manager.stop_all();
    assert!(fixture.manager.start_project_app(&fixture.project.id).await.unwrap_err().contains("quitting"), "nothing starts any more");

    let next = Fixture::manager(&fixture.test, fixture.host.clone());
    next.keep_project_apps_on();
    fixture.wait_until(|| next.project_apps()[0].state == AppState::Starting).await;
    next.use_https(Some(&https(443)));
    fixture.wait_until(|| next.dev.lock().unwrap().get(&key_of(&fixture.project.id)).is_some_and(|server| server.url.starts_with("https://"))).await;
    let apps = next.project_apps();
    assert_eq!((apps[0].on, apps[0].port, apps[1].on, apps[1].state), (true, Some(6250), false, AppState::Stopped));
    next.stop_all();
}

#[tokio::test]
async fn while_https_addresses_are_in_use_every_project_runs_at_one_of_its_own() {
    let fixture = Fixture::new("project-app-https");
    std::fs::write(fixture.test.repo.join(".env"), "APP_URL=http://localhost:3000\n").unwrap();
    runs_with(&fixture, "echo \"at $APP_URL $VIXEN_URL for $__VITE_ADDITIONAL_SERVER_ALLOWED_HOSTS\"; sleep 300");
    let twin = another(&fixture, "twin", STAYS);
    fixture.manager.rename_project(&twin.id, &format!("{}!", fixture.project.name)).unwrap();
    let manager = &fixture.manager;
    manager.keep_project_apps_on();
    assert!(manager.project_apps().iter().all(|app| !app.on && app.state == AppState::Stopped), "without the addresses nothing runs unasked");

    manager.use_https(Some(&https(443)));
    fixture.wait_until(|| manager.project_apps().iter().all(|app| app.state != AppState::Stopped)).await;
    let urls: Vec<String> = manager.project_apps().into_iter().map(|app| app.url.unwrap()).collect();
    let name = urls[0].strip_prefix("https://").unwrap().strip_suffix(".test").unwrap().to_string();
    assert_eq!(urls[1], format!("https://{name}-2.test"), "two that read the same in an address are told apart");
    fixture.wait_until(|| manager.project_app_logs(&fixture.project.id).contains(&format!("at {} {} for .{name}.test", urls[0], urls[0]))).await;
    let found = manager.app_named(&name).unwrap();
    assert_eq!((found.title, found.running.map(|running| running.group)), (fixture.project.name.clone(), pid(manager, &fixture.project.id)));

    // A task can't take the name, whichever came first.
    let task = manager.create(&fixture.project.id, &name).unwrap().agent.id;
    let task = fixture.wait_for(&task, AgentStatus::Idle).await.agent;
    assert!(![name.as_str(), &format!("{name}-2")].contains(&task.env.name.as_deref().unwrap()));

    let before = pid(manager, &twin.id);
    manager.use_https(Some(&https(443)));
    manager.stop_project_app(&fixture.project.id);
    manager.use_https(Some(&https(443)));
    let moved = Address { ending: LOCALHOST, ..https(8443) };
    assert_eq!(pid(manager, &twin.id), before, "the same address is no reason to start again");
    manager.use_https(Some(&moved));
    fixture.wait_until(|| pid(manager, &twin.id).is_some_and(|now| Some(now) != before)).await;
    assert_eq!(manager.project_apps()[1].url, Some(format!("https://{name}-2.localhost:8443")));
    let off = manager.app_named(&name).unwrap();
    assert!(off.running.is_none() && off.help.contains("Switch it on"), "the one switched off stays off");
    manager.stop_all();
}

#[tokio::test]
async fn an_app_that_ends_by_itself_starts_again_until_it_keeps_ending() {
    let fixture = Fixture::new("project-app-again");
    let count = fixture.test.root.join("starts");
    runs_with(&fixture, &format!("echo x >> '{}'; exit 1", count.display()));
    fixture.manager.keep_project_apps_on();
    fixture.manager.start_project_app(&fixture.project.id).await.unwrap();
    let starts = || std::fs::read_to_string(&count).unwrap_or_default().lines().count();
    let crashes = || fixture.manager.app_standings.lock().unwrap().get(&fixture.project.id).map_or(0, |standing| standing.crashes);
    fixture.wait_until(|| crashes() == 6).await;
    assert_eq!(starts(), 6, "the first time, and five more");
    let ended = app(&fixture);
    assert!(ended.on && ended.state == AppState::Stopped && ended.error.unwrap().contains("log"));

    // Switched off between two starts, it stays off.
    fixture.manager.start_project_app(&fixture.project.id).await.unwrap();
    fixture.wait_until(|| crashes() >= 1).await;
    fixture.manager.stop_project_app(&fixture.project.id);
    fixture.manager.start_again(&fixture.project.id).await;
    fixture.manager.bring_up_if_wanted(&fixture.project.id).await;
    assert_eq!((app(&fixture).on, app(&fixture).state), (false, AppState::Stopped));
    fixture.manager.stop_all();
}

#[tokio::test]
async fn an_app_switched_off_while_it_starts_ends_up_off() {
    let fixture = Fixture::new("project-app-off-at-once");
    runs_with(&fixture, STAYS);
    fixture.manager.keep_project_apps_on();
    for _ in 0..10 {
        let (manager, id) = (fixture.manager.clone(), fixture.project.id.clone());
        let starting = tokio::spawn(async move { manager.start_project_app(&id).await });
        tokio::task::yield_now().await;
        fixture.wait_until(|| app(&fixture).on).await;
        fixture.manager.stop_project_app(&fixture.project.id);
        starting.await.unwrap().unwrap();
        assert_eq!((app(&fixture).on, pid(&fixture.manager, &fixture.project.id)), (false, None));
    }
    fixture.manager.stop_all();
}

#[tokio::test]
async fn a_port_vixen_gave_changes_when_another_program_has_it_and_a_picked_one_doesnt() {
    let fixture = Fixture::new("project-app-port-taken");
    runs_with(&fixture, STAYS);
    let id = &fixture.project.id;
    fixture.manager.start_project_app(id).await.unwrap();
    let given = app(&fixture).port.unwrap();
    fixture.manager.stop_project_app(id);
    fixture.manager.dev_server_gone(&key_of(id)).await;
    let other = std::net::TcpListener::bind(("127.0.0.1", given)).unwrap();
    fixture.manager.start_project_app(id).await.unwrap();
    assert_ne!(app(&fixture).port, Some(given));
    fixture.manager.stop_project_app(id);
    fixture.manager.set_project_app_port(id, given).unwrap();
    assert!(fixture.manager.start_project_app(id).await.unwrap_err().contains("already answers"));
    assert_eq!(app(&fixture).port, Some(given));
    drop(other);
    fixture.manager.stop_all();
}

#[test]
fn projects_saved_before_they_had_an_app_still_load() {
    let saved = r#"{"id":"p1","name":"shop","path":"/code/shop","base_branch":"main"}"#;
    let project: Project = serde_json::from_str(saved).unwrap();
    assert_eq!(project.app, project_app::AppSettings::default());
}

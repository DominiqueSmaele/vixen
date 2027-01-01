//! Tasks' HTTPS addresses: one for each task, the same everywhere, and back to the plain one.

use super::*;
use crate::local_https::{Address, LOCALHOST, TEST};

const ENV: &str = "APP_KEY=x\nAPP_URL=http://shop.test\nPORT=3000\nVITE_APP_URL=http://localhost:3000\nDOCS=http://127.0.0.1:1\n";

fn address(port: u16) -> Address {
    Address { port, ending: LOCALHOST, certificate: "/vixen/https/authority.pem".into(), certificates: "/vixen/https/certificates".into() }
}

fn env_of(agent: &Agent) -> Vec<(String, String)> {
    environment::parse(&std::fs::read_to_string(agent.worktree.join(".env")).unwrap())
}

fn value(variables: &[(String, String)], key: &str) -> String {
    variables.iter().find(|(known, _)| known == key).map(|(_, value)| value.clone()).unwrap_or_default()
}

#[tokio::test]
async fn a_tasks_address_is_the_same_everywhere_and_goes_back_to_the_plain_one() {
    let fixture = Fixture::new("address-everywhere");
    let manager = &fixture.manager;
    std::fs::write(fixture.test.repo.join(".env"), ENV).unwrap();
    manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { dev_command: "sleep 300".into(), ..setup::ProjectSettings::default() }).unwrap();
    let id = manager.create(&fixture.project.id, "Fix login").unwrap().agent.id;
    let before = fixture.wait_for(&id, AgentStatus::Idle).await;
    let plain = before.app_url.clone().unwrap();
    assert!(plain.starts_with("http://127.0.0.1:") && before.agent.env.name.is_none(), "without them everything is as it was");
    let untouched = std::fs::read_to_string(before.agent.worktree.join(".env")).unwrap();
    manager.use_https(None);
    assert_eq!(serde_json::to_value(fixture.agent(&id).agent).unwrap(), serde_json::to_value(&before.agent).unwrap());
    assert!(!manager.script_env(&id).unwrap().iter().any(|(key, _)| key == "VIXEN_CA_FILE"));
    manager.start_dev_server(&id).unwrap();
    // The agent changed this one itself.
    let file = before.agent.worktree.join(".env");
    std::fs::write(&file, untouched.replace(&format!("VITE_APP_URL={plain}"), "VITE_APP_URL=http://elsewhere.test")).unwrap();

    manager.use_https(Some(&address(8443)));
    let view = fixture.agent(&id);
    let name = view.agent.env.name.clone().unwrap();
    let https = format!("https://{name}.localhost:8443");
    assert_eq!(name, branches::slug(&view.agent.branch));
    assert_eq!(view.app_url.as_deref(), Some(https.as_str()));
    assert!(view.app_needs_restart && manager.dev_server(&id).unwrap().needs_restart, "it was started with the plain address");
    let now = env_of(&view.agent);
    assert_eq!((value(&now, "APP_URL"), value(&now, "PORT")), (https.clone(), view.agent.env.port.unwrap().to_string()));
    assert_eq!((value(&now, "VITE_APP_URL").as_str(), value(&now, "DOCS").as_str()), ("http://elsewhere.test", "http://127.0.0.1:1"), "what isn't Vixen's stays");
    let variables = manager.script_env(&id).unwrap();
    assert_eq!(value(&variables, "VIXEN_URL"), https);
    assert_eq!(value(&variables, "VIXEN_VITE_URL"), format!("https://vixen-vite.{name}.localhost:8443"));
    let prompt = environment_prompt(&view.agent.env, &view.agent.worktree);
    assert!(prompt.contains(&format!("runs at {https} ")) && prompt.contains(&format!("{plain} reaches the same app")), "{prompt}");
    assert_eq!(manager.webhook_targets().into_iter().find(|target| target.id == format!("agent:{id}")).unwrap().app_url, Ok(plain.clone()), "webhooks go straight to the port");

    manager.stop_dev_server(&id);
    manager.dev_server_gone(&id).await;
    assert!(manager.app_named(&name).unwrap().running.is_none());
    assert_eq!(manager.start_dev_server(&id).unwrap(), https);
    assert!(!fixture.agent(&id).app_needs_restart);
    let running = manager.app_named(&name).unwrap().running.unwrap();
    assert_eq!(Some(running.port), view.agent.env.port);

    // Another task, set up while they're in use, is told its own.
    let other = manager.create(&fixture.project.id, "Show the cart").unwrap().agent.id;
    let other = fixture.wait_for(&other, AgentStatus::Idle).await;
    let told = entry_texts(&manager.transcript(&other.agent.id).unwrap());
    assert!(told.contains(&format!("It gets the address {} for its app", other.app_url.unwrap())) && told.contains("https://"), "{told}");

    let used = fixture.agent(&id).agent.updated_at;
    manager.use_https(Some(&address(9443)));
    assert_eq!(fixture.agent(&id).agent.updated_at, used, "the list of tasks keeps its order");
    assert_eq!(value(&env_of(&view.agent), "APP_URL"), format!("https://{name}.localhost:9443"), "another port moves it too");
    manager.use_https(Some(&Address { ending: TEST, ..address(443) }));
    let moved = fixture.agent(&id);
    assert_eq!((moved.app_url, value(&env_of(&view.agent), "APP_URL")), (Some(format!("https://{name}.test")), format!("https://{name}.test")));
    assert_eq!(value(&manager.script_env(&id).unwrap(), "VIXEN_VITE_URL"), format!("https://vixen-vite.{name}.test"));
    assert!(environment_prompt(&moved.agent.env, &moved.agent.worktree).contains(&format!("https://tenant.{name}.test")));
    manager.use_https(None);
    let after = fixture.agent(&id);
    assert_eq!((after.app_url.as_deref(), value(&env_of(&after.agent), "APP_URL")), (Some(plain.as_str()), plain.clone()));
    assert_eq!(after.agent.env.changed, before.agent.env.changed);
    assert!(after.app_needs_restart);
    assert_eq!(after.agent.env.name.as_deref(), Some(name.as_str()), "the name is kept for the task's life");

    manager.archive(&id).await.unwrap();
    assert!(manager.app_named(&name).is_none(), "and free once the task is gone");
}

#[tokio::test]
async fn tasks_set_up_while_the_addresses_are_switched_each_end_with_one_of_their_own() {
    let fixture = Fixture::new("address-at-once");
    std::fs::write(fixture.test.repo.join(".env"), ENV).unwrap();
    for on in [true, false] {
        fixture.manager.use_https((!on).then(|| address(8443)).as_ref());
        let ids: Vec<String> = (0..4).map(|n| fixture.manager.create(&fixture.project.id, &format!("Task {on} {n}")).unwrap().agent.id).collect();
        let (manager, wanted) = (fixture.manager.clone(), on.then(|| address(8443)));
        // While their worktrees are made.
        tokio::task::spawn_blocking(move || manager.use_https(wanted.as_ref())).await.unwrap();
        let mut names = std::collections::HashSet::new();
        for id in &ids {
            let view = fixture.wait_for(id, AgentStatus::Idle).await;
            let url = view.app_url.unwrap();
            assert_eq!(url.starts_with("https://"), on, "{url}");
            assert_eq!(value(&env_of(&view.agent), "APP_URL"), url, "its .env says the same");
            assert_eq!(value(&view.agent.env.changed, "APP_URL"), url);
            names.insert(url);
        }
        assert_eq!(names.len(), ids.len());
    }
}

#[tokio::test]
async fn a_task_whose_env_cant_be_changed_keeps_its_plain_address() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("address-read-only");
    std::fs::write(fixture.test.repo.join(".env"), ENV).unwrap();
    let id = fixture.manager.create(&fixture.project.id, "Fix login").unwrap().agent.id;
    let before = fixture.wait_for(&id, AgentStatus::Idle).await;
    let file = before.agent.worktree.join(".env");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    fixture.manager.use_https(Some(&address(8443)));
    let after = fixture.agent(&id);
    assert_eq!((after.app_url, value(&env_of(&before.agent), "APP_URL")), (before.app_url.clone(), before.app_url.unwrap()));

    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    fixture.manager.use_https(Some(&address(8443)));
    assert!(fixture.agent(&id).app_url.unwrap().starts_with("https://"), "and moves once it can");

    // Back again there's no choice: the HTTPS address is gone, so the user hears what to change.
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    for _ in 0..2 {
        fixture.manager.use_https(None);
    }
    assert_eq!(fixture.agent(&id).app_url, before.agent.env.plain_url());
    let told = entry_texts(&fixture.manager.transcript(&id).unwrap());
    assert_eq!(told.matches("couldn't change this app's address").count(), 1, "{told}");
}

#[tokio::test]
async fn a_tracked_env_file_stays_as_it_is_while_what_runs_gets_the_address() {
    let fixture = Fixture::new("address-in-git");
    std::fs::write(fixture.test.repo.join(".gitignore"), "").unwrap();
    std::fs::write(fixture.test.repo.join(".env"), ENV).unwrap();
    git::run(&fixture.test.repo, &["add", "."]).unwrap();
    git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Track the env"]).unwrap();
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.use_https(Some(&address(8443)));
    let view = fixture.agent(&id);
    assert_eq!(git::run(&view.agent.worktree, &["status", "--porcelain"]).unwrap(), "");
    let url = view.app_url.unwrap();
    assert!(url.starts_with("https://"));
    assert_eq!(value(&fixture.manager.script_env(&id).unwrap(), "APP_URL"), url);
}

#[tokio::test]
async fn certificates_are_added_to_what_is_set_already_and_never_replace_it() {
    let fixture = Fixture::new("address-certificates");
    std::fs::write(fixture.test.repo.join(".env"), ENV).unwrap();
    let id = fixture.manager.create(&fixture.project.id, "Fix login").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(fixture.manager.certificate_variables(&id, &[]).is_empty());
    fixture.manager.use_https(Some(&address(8443)));
    let given = fixture.manager.certificate_variables(&id, &[]);
    assert_eq!(value(&given, "NODE_EXTRA_CA_CERTS"), "/vixen/https/authority.pem");
    assert_eq!(value(&given, "SSL_CERT_DIR"), "/vixen/https/certificates");
    assert!(!given.iter().any(|(key, _)| key == "SSL_CERT_FILE"), "that would take the place of the usual ones");

    let own = [("NODE_EXTRA_CA_CERTS".to_string(), "/corp.pem".to_string()), ("SSL_CERT_DIR".into(), "/corp".into())];
    let given = fixture.manager.certificate_variables(&id, &own);
    assert!(!given.iter().any(|(key, _)| key == "NODE_EXTRA_CA_CERTS"));
    assert_eq!(value(&given, "SSL_CERT_DIR"), "/corp:/vixen/https/certificates");
    assert_eq!(value(&fixture.manager.certificate_variables(&id, &given), "SSL_CERT_DIR"), "/corp:/vixen/https/certificates", "added once");
}

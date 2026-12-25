//! Coding agents outside Vixen on Vixen's hub: the project their folder is in, never a task's
//! worktree, and only what belongs to the project's own checkout.

use super::*;

const OUTSIDE: &str = "fedcba9876543210fedcba9876543210fedcba9876543210";

/// Call one of the hub's tools as a coding agent outside Vixen working in `folder`.
async fn outside(port: u16, folder: Option<&Path>, name: &str, arguments: Value) -> (bool, String) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
    let mut request = reqwest::Client::new().post(format!("http://127.0.0.1:{port}/mcp")).bearer_auth(OUTSIDE).json(&body);
    if let Some(folder) = folder {
        request = request.header("X-Vixen-Directory", folder.display().to_string());
    }
    let answer: Value = request.send().await.unwrap().json().await.unwrap();
    (answer["result"]["isError"] == true, answer["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string())
}

#[tokio::test]
async fn an_outside_coding_agent_works_on_the_project_its_folder_is_in_and_never_in_a_tasks_worktree() {
    let fixture = Fixture::new("outside-project");
    std::fs::create_dir_all(fixture.test.repo.join("src")).unwrap();
    std::fs::write(fixture.test.repo.join("src/checkout.rs"), "/// Takes the money.\npub fn take_payment() {}\n").unwrap();
    std::fs::write(fixture.test.repo.join(".env"), "APP_URL=http://shop.test\n").unwrap();
    let (hub, port) = with_hub(&fixture, false).await;
    hub.set_external_token(Some(OUTSIDE));
    let name = fixture.project.name.clone();

    let (failed, text) = outside(port, Some(&fixture.test.repo.join("src")), "environment", json!({})).await;
    assert!(!failed, "{text}");
    assert!(text.contains(&format!("Project: {name}")) && text.contains("App URL: http://shop.test"), "{text}");
    assert!(text.contains("MySQL (mysql)"), "{text}");

    let (failed, text) = outside(port, None, "environment", json!({})).await;
    assert!(text.contains("didn't say which folder") && text.contains(&format!("“{name}”")), "{failed} {text}");
    let (_, text) = outside(port, None, "environment", json!({"project": name})).await;
    assert!(text.contains(&format!("Project: {name}")), "a project by its name: {text}");
    let (_, text) = outside(port, Some(Path::new("${workspaceFolder}")), "environment", json!({})).await;
    assert!(text.contains("didn't say which folder"), "a placeholder the coding agent didn't fill in is no folder: {text}");

    let task = fixture.manager.worktree_root().join("project").join("fix-login");
    let (failed, text) = outside(port, Some(&task), "code_map", json!({})).await;
    assert!(failed && text.contains("task's worktree"), "{text}");

    let (failed, text) = outside(port, Some(&fixture.test.repo), "code_symbols", json!({"name": "take_payment"})).await;
    assert!(!failed && text.contains("src/checkout.rs"), "the code map of the project's own checkout: {text}");
}

#[tokio::test]
async fn an_outside_coding_agent_sees_only_the_webhooks_its_projects_own_app_got() {
    let fixture = Fixture::new("outside-webhooks");
    let (hub, port) = with_hub(&fixture, false).await;
    hub.set_external_token(Some(OUTSIDE));
    let webhooks = crate::webhooks::Webhooks::new(&fixture.test.root.join("webhooks"), Arc::new(crate::hub::tests::OneApp("http://127.0.0.1:9".into())), 0, 100);
    hub.set_webhooks(webhooks.clone());
    let caught = |target: String, path: &str| crate::webhooks::store::Caught {
        target,
        target_label: "Shop".into(),
        project: "Shop".into(),
        method: "POST".into(),
        path: path.into(),
        headers: Vec::new(),
        body: b"id=tr_1".to_vec(),
        answer: Err("Nothing answers.".into()),
        duration_ms: 1,
        replay_of: None,
    };
    let own = webhooks.store.add(caught(format!("project:{}", fixture.project.id), "/webhooks/mollie")).unwrap();
    let tasks = webhooks.store.add(caught("agent:fix-checkout".into(), "/webhooks/stripe")).unwrap();
    let folder = Some(fixture.test.repo.as_path());

    let (_, listed) = outside(port, folder, "webhook_list", json!({})).await;
    assert!(listed.starts_with("1 webhook") && listed.contains("/webhooks/mollie") && !listed.contains("stripe"), "{listed}");
    let (failed, read) = outside(port, folder, "webhook_read", json!({"id": own.id})).await;
    assert!(!failed && read.contains("id=tr_1"), "{read}");
    for tool in ["webhook_read", "webhook_replay"] {
        let (failed, text) = outside(port, folder, tool, json!({"id": tasks.id})).await;
        assert!(failed && text.contains("no caught webhook"), "{tool}: {text}");
    }
    assert_eq!(webhooks.store.list().len(), 2, "nothing was replayed to the task's app");
}

#[tokio::test]
async fn the_projects_rules_hold_for_outside_coding_agents_too() {
    let fixture = Fixture::new("outside-rules");
    let (hub, port) = with_hub(&fixture, false).await;
    hub.set_external_token(Some(OUTSIDE));
    let mut settings = fixture.project.settings.clone();
    settings.rules.deny = vec!["mail_clear".into()];
    fixture.manager.save_project_settings(&fixture.project.id, settings).unwrap();
    let (failed, text) = outside(port, Some(&fixture.test.repo), "mail_clear", json!({})).await;
    assert!(failed && text.contains("rules in Vixen never allow this (mail_clear)"), "{text}");
}

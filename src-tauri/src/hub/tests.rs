//! The hub over real HTTP: an MCP client's handshake and tool calls, and its locks.

use super::*;
use crate::services::{ServiceView, Status};

/// Services with one running MySQL; agent tests use it too.
pub(crate) struct FakeServices;

impl Services for FakeServices {
    fn list(&self) -> Vec<ServiceView> {
        vec![ServiceView {
            id: "mysql".into(),
            kind: "mysql".into(),
            name: "MySQL".into(),
            description: String::new(),
            formula: "mysql".into(),
            install: "mysql".into(),
            port: 3306,
            autostart: false,
            installed: true,
            version: None,
            status: Status::Running,
            data_dir: String::new(),
            url: "mysql://root@127.0.0.1:3306".into(),
            key: Some("its-own-key".into()),
            can_create_database: true,
            addable: Vec::new(),
        }]
    }
    fn start<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { if id == "mysql" { Ok(()) } else { Err(format!("Unknown service “{id}”")) } })
    }
    fn stop(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }
    fn create_database<'a>(&'a self, _id: &'a str, name: &'a str) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move { Ok(format!("Database “{name}” is ready.")) })
    }
}

fn mail_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vixen-hub-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

async fn started(name: &str) -> (Arc<Hub>, u16, reqwest::Client) {
    let hub = Hub::new(Arc::new(MailStore::open(mail_dir(name))), Arc::new(FakeServices));
    let port = hub.start(0).await.unwrap();
    (hub, port, reqwest::Client::new())
}

async fn rpc(client: &reqwest::Client, port: u16, token: &str, body: Value) -> (u16, Value) {
    let response = client.post(format!("http://127.0.0.1:{port}/mcp")).bearer_auth(token).header("accept", "application/json, text/event-stream").json(&body).send().await.unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[test]
fn waiting_for_one_second_reads_as_one_second() {
    assert_eq!(seconds(1), "1 second");
    assert_eq!(seconds(30), "30 seconds");
}

#[tokio::test]
async fn speaks_mcp_to_an_agent_with_its_token() {
    let (hub, port, client) = started("mcp").await;
    let token = hub.token_for("agent-1");
    assert_eq!(hub.token_for("agent-1"), token, "an agent keeps its token");

    let (status, init) = rpc(&client, port, &token, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "1"}}})).await;
    assert_eq!(status, 200);
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "vixen");

    let (status, _) = rpc(&client, port, &token, json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
    assert_eq!(status, 202, "notifications get no answer");

    let (_, listed) = rpc(&client, port, &token, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
    let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"mail_list") && names.contains(&"services") && names.contains(&"dev_server"), "{names:?}");
    assert!(listed["result"]["tools"][0]["inputSchema"].is_object());

    let (_, called) = rpc(&client, port, &token, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "services", "arguments": {}}})).await;
    assert_eq!(called["result"]["isError"], false);
    assert!(called["result"]["content"][0]["text"].as_str().unwrap().contains("MySQL (mysql): running, port 3306, mysql://root@127.0.0.1:3306, API key its-own-key"));

    let (_, unknown) =
        rpc(&client, port, &token, json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "service_start", "arguments": {"service": "oracle"}}})).await;
    assert_eq!(unknown["result"]["isError"], true);

    let (_, missing) = rpc(&client, port, &token, json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"})).await;
    assert_eq!(missing["error"]["code"], -32601);
}

#[tokio::test]
async fn refuses_strangers_and_browsers() {
    let (_hub, port, client) = started("locks").await;
    let (status, _) = rpc(&client, port, "wrong", json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).await;
    assert_eq!(status, 401);

    let from_page = client.post(format!("http://127.0.0.1:{port}/mcp")).header("origin", "https://evil.example").body("{}").send().await.unwrap();
    assert_eq!(from_page.status().as_u16(), 403);
    let rebound = client.get(format!("http://127.0.0.1:{port}/")).header("host", "evil.example").send().await.unwrap();
    assert_eq!(rebound.status().as_u16(), 403);
    for origin in ["http://localhost.evil.com", "http://127.0.0.1.evil.com:8080", "http://localhost:80@evil.com"] {
        let lookalike = client.post(format!("http://127.0.0.1:{port}/api/webhooks/1-0/replay")).header("origin", origin).send().await.unwrap();
        assert_eq!(lookalike.status().as_u16(), 403, "{origin} only starts like this Mac");
    }
    let lookalike_host = client.get(format!("http://127.0.0.1:{port}/")).header("host", format!("localhost.evil.com:{port}")).send().await.unwrap();
    assert_eq!(lookalike_host.status().as_u16(), 403);
    for origin in ["http://localhost:1420", "http://127.0.0.1", "http://[::1]:1420"] {
        let ours = client.get(format!("http://127.0.0.1:{port}/")).header("origin", origin).send().await.unwrap();
        assert_eq!(ours.status().as_u16(), 200, "{origin} is this Mac");
    }
}

#[tokio::test]
async fn the_hub_says_what_this_vixen_loaded_and_whether_its_window_came_up() {
    let (hub, port, client) = started("status").await;
    let status = |client: reqwest::Client| async move { client.get(format!("http://127.0.0.1:{port}/")).send().await.unwrap().json::<Value>().await.unwrap() };
    let before = status(client.clone()).await;
    assert_eq!(before["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(before["mail"], 0);
    assert_eq!(before["ui"], false);
    assert_eq!(before["claude_code"], Value::Null, "without agents there's no Claude Code to report");

    hub.mail.add(b"From: a@example.com\r\nTo: b@example.com\r\nSubject: Hi\r\n\r\nHello".to_vec(), vec![], None).unwrap();
    hub.ui_loaded();
    let after = status(client).await;
    assert_eq!(after["mail"], 1);
    assert_eq!(after["ui"], true);
}

#[tokio::test]
async fn agents_read_and_wait_for_the_mail_their_app_sends() {
    let (hub, _port, _client) = started("mail").await;
    let raw = |subject: &str| {
        format!("From: Shop <shop@example.com>\r\nTo: ann@example.com\r\nSubject: {subject}\r\nContent-Type: text/html\r\n\r\n<p>Hi Ann</p><a href=\"http://127.0.0.1:8101/reset?token=abc&amp;email&#x3D;ann\">Reset</a>").into_bytes()
    };
    hub.mail.add(raw("Someone else's"), vec!["ann@example.com".into()], Some("agent-other".into())).unwrap();

    // Without an agent manager there is no "own" mail, so every mail counts.
    let listed = tools::call(&hub, "agent-1", "mail_list", &json!({"subject": "else"})).await;
    assert!(listed.output.contains("Someone else's"), "{}", listed.output);

    let waiting = {
        let hub = hub.clone();
        tokio::spawn(async move { tools::call(&hub, "agent-1", "mail_wait", &json!({"subject": "reset", "timeout_seconds": 5})).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let summary = hub.mail.add(raw("Reset your password"), vec!["ann@example.com".into()], Some("agent-fix".into())).unwrap();
    hub.mail_received(&summary);
    let read = waiting.await.unwrap();
    assert!(!read.is_error, "{}", read.output);
    assert!(read.output.contains("Subject: Reset your password") && read.output.contains("Hi Ann"), "{}", read.output);
    assert!(read.output.contains("- http://127.0.0.1:8101/reset?token=abc&email=ann"), "links come out decoded: {}", read.output);
    assert!(!hub.mail.list()[0].read, "an agent reading mail doesn't mark it read for the user");

    // The other mail arrived a moment ago and no wait has given it yet; after that, nothing is left.
    let earlier = tools::call(&hub, "agent-1", "mail_wait", &json!({"timeout_seconds": 1})).await;
    assert!(earlier.output.contains("Subject: Someone else's"), "{}", earlier.output);
    let timed_out = tools::call(&hub, "agent-1", "mail_wait", &json!({"timeout_seconds": 1})).await;
    assert!(timed_out.is_error, "{}", timed_out.output);

    let refused = tools::call(&hub, "agent-1", "mail_clear", &json!({})).await;
    assert!(refused.is_error && hub.mail.list().len() == 2, "nothing says which mail is its own: {}", refused.output);
    let cleared = tools::call(&hub, "agent-1", "mail_clear", &json!({"all": true})).await;
    assert_eq!(cleared.output, "Deleted 2 mails.");
}

#[tokio::test]
async fn a_wait_right_after_the_click_that_sent_the_mail_still_gets_it() {
    let (hub, port, client) = started("mail-after").await;
    let send = |subject: &str| {
        let raw = format!("From: Shop <shop@example.com>\r\nTo: dan@example.com\r\nSubject: {subject}\r\n\r\nConfirm: http://shop.test/confirm").into_bytes();
        let summary = hub.mail.add(raw, vec!["dan@example.com".into()], None).unwrap();
        hub.mail_received(&summary);
    };
    // Apps send mail while the request runs, so it's there before the wait starts.
    send("Confirm your address");
    let agent = tools::call(&hub, "agent-1", "mail_wait", &json!({"to": "dan", "timeout_seconds": 1})).await;
    assert!(agent.output.contains("Subject: Confirm your address"), "{}", agent.output);

    send("Your order");
    let suite = client.get(format!("http://127.0.0.1:{port}/api/mails/wait?to=dan&timeout=1")).send().await.unwrap();
    assert_eq!(suite.status(), 200);
    assert_eq!(suite.json::<Value>().await.unwrap()["subject"], "Your order", "the mail an earlier wait gave isn't given again");
    let none = client.get(format!("http://127.0.0.1:{port}/api/mails/wait?to=dan&timeout=1")).send().await.unwrap();
    assert_eq!(none.status(), 408);
}

#[tokio::test]
async fn a_test_suite_lists_reads_waits_for_and_deletes_mail_over_http() {
    let (hub, port, client) = started("mail-api").await;
    let raw = |to: &str, subject: &str| {
        format!("From: Shop <shop@example.com>\r\nTo: {to}\r\nSubject: {subject}\r\nContent-Type: text/html\r\n\r\n<p>Hi</p><a href=\"http://shop.test/verify?id=1&amp;hash=x\">Verify</a>")
            .into_bytes()
    };
    let api = |path: &str| format!("http://127.0.0.1:{port}/api/mails{path}");
    let get = |path: String| {
        let client = client.clone();
        async move {
            let response = client.get(path).send().await.unwrap();
            (response.status().as_u16(), response.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    hub.mail.add(raw("ann@example.com", "Welcome"), vec!["ann@example.com".into()], Some("agent-1".into())).unwrap();
    hub.mail.add(raw("bob@example.com", "Verify your address"), vec!["bob@example.com".into()], None).unwrap();

    let (status, all) = get(api("")).await;
    assert_eq!((status, all.as_array().map(Vec::len)), (200, Some(2)));
    assert_eq!(all[0]["subject"], "Verify your address", "newest first");
    let (_, filtered) = get(api("?to=ANN&user=agent-1")).await;
    assert_eq!(filtered.as_array().map(Vec::len), Some(1));
    let (_, inbox) = get(api("?inbox=agent-1")).await;
    assert_eq!(inbox.as_array().map(Vec::len), Some(1));

    let (status, latest) = get(api("/latest?subject=verify")).await;
    assert_eq!(status, 200);
    assert_eq!(latest["links"], json!(["http://shop.test/verify?id=1&hash=x"]), "links come decoded");
    assert_eq!(latest["issues"][0]["title"], "No plain-text version");
    assert!(latest["html"].as_str().unwrap().contains("Verify"));
    assert!(!hub.mail.list().iter().any(|mail| mail.read), "the API doesn't mark mail read");
    let id = latest["id"].as_str().unwrap().to_string();
    let raw_source = client.get(api(&format!("/{id}/raw"))).send().await.unwrap();
    assert_eq!(raw_source.headers()["content-type"], "message/rfc822");
    assert!(raw_source.text().await.unwrap().starts_with("From: Shop"));
    assert_eq!(get(api("/nope")).await.0, 404);
    assert_eq!(get(api("/latest?to=nobody")).await.0, 404);

    let waiting = tokio::spawn(get(api("/wait?to=cara&timeout=10")));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.mail_events.receiver_count() == 0 && std::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    let other = hub.mail.add(raw("dan@example.com", "Not this one"), vec!["dan@example.com".into()], None).unwrap();
    hub.mail_received(&other);
    let arrived = hub.mail.add(raw("cara@example.com", "Your order"), vec!["cara@example.com".into()], None).unwrap();
    hub.mail_received(&arrived);
    let (status, waited) = waiting.await.unwrap();
    assert_eq!((status, waited["subject"].as_str()), (200, Some("Your order")));
    assert_eq!(get(api("/wait?to=nobody&timeout=1")).await.0, 408);

    let deleted: Value = client.delete(api(&format!("/{id}"))).send().await.unwrap().json().await.unwrap();
    assert_eq!(deleted["deleted"], 1);
    for unusable in ["?user=", "?usr=agent-1"] {
        assert_eq!(client.delete(api(unusable)).send().await.unwrap().status(), 400, "{unusable} would delete everything");
    }
    assert_eq!(hub.mail.list().len(), 3);
    let cleared: Value = client.delete(api("?to=example.com")).send().await.unwrap().json().await.unwrap();
    assert_eq!(cleared["deleted"], 3);
    assert!(hub.mail.list().is_empty());
    let posted = client.post(api("")).send().await.unwrap();
    assert_eq!(posted.status().as_u16(), 405);
}

#[test]
fn changing_things_asks_first_only_in_ask_first_mode() {
    assert_eq!(tools::decide("default", "mail_read", &json!({})), Decision::Allow);
    assert_eq!(tools::decide("default", "service_start", &json!({})), Decision::Ask);
    assert_eq!(tools::decide("default", "dev_server", &json!({"action": "logs"})), Decision::Allow);
    assert_eq!(tools::decide("default", "dev_server", &json!({"action": "start"})), Decision::Ask);
    assert_eq!(tools::decide("auto", "service_start", &json!({})), Decision::Allow);
    for looks in ["task_list", "task_read", "conversation_search", "conversation_read"] {
        assert_eq!(tools::decide("plan", looks, &json!({})), Decision::Allow, "{looks}");
    }
    assert_eq!(tools::decide("default", "task_send", &json!({})), Decision::Ask);
}

#[tokio::test]
async fn the_browser_tools_are_offered_once_vixen_has_a_browser_and_looking_never_asks() {
    let hub = Hub::new(Arc::new(MailStore::open(mail_dir("browser-tools"))), Arc::new(FakeServices));
    let names = |hub: &Hub| tools::specs(hub, "agent-1").into_iter().map(|spec| spec.name).collect::<Vec<_>>();
    assert!(!names(&hub).iter().any(|name| name.starts_with("browser_")));
    assert!(!tools::is_ours(&hub, "agent-1", "browser_open"));

    let dir = std::env::temp_dir().join(format!("vixen-hub-browser-{}", std::process::id()));
    hub.set_browser(crate::browser::Browser::new(dir, Arc::new(|_: &crate::browser::BrowserStatus| {})));
    let offered = names(&hub);
    for tool in [
        "browser_open",
        "browser_size",
        "browser_snapshot",
        "browser_click",
        "browser_hover",
        "browser_upload",
        "browser_type",
        "browser_select",
        "browser_press",
        "browser_screenshot",
        "browser_accessibility",
        "browser_console",
        "browser_close",
    ] {
        assert!(offered.iter().any(|name| name == tool), "{tool} in {offered:?}");
        assert!(tools::is_ours(&hub, "agent-1", tool));
    }
    assert!(tools::instructions(&hub, "agent-1").contains("browser_open"));
    assert_eq!(tools::decide("default", "browser_snapshot", &json!({})), Decision::Allow);
    assert_eq!(tools::decide("default", "browser_console", &json!({})), Decision::Allow);
    assert_eq!(tools::decide("default", "browser_screenshot", &json!({})), Decision::Allow);
    assert_eq!(tools::decide("default", "browser_size", &json!({"size": "phone"})), Decision::Allow);
    assert_eq!(tools::decide("default", "browser_hover", &json!({"ref": "e1"})), Decision::Allow);
    assert_eq!(tools::decide("default", "browser_accessibility", &json!({})), Decision::Allow);
    let shot = tools::call(&hub, "agent-1", "browser_screenshot", &json!({})).await;
    assert!(shot.is_error && shot.image.is_none(), "{}", shot.output);
    assert_eq!(tools::decide("default", "browser_click", &json!({"ref": "e1"})), Decision::Ask);
    assert_eq!(tools::decide("default", "browser_upload", &json!({"ref": "e1", "files": ["a.png"]})), Decision::Ask);
    assert_eq!(tools::decide("auto", "browser_open", &json!({"url": "/"})), Decision::Allow);

    // Looking at a page that was never opened doesn't start the browser.
    let snapshot = tools::call(&hub, "agent-1", "browser_snapshot", &json!({})).await;
    assert!(snapshot.is_error && snapshot.output.contains("Open one with browser_open first"), "{}", snapshot.output);
    let size = tools::call(&hub, "agent-1", "browser_size", &json!({"size": "phone"})).await;
    assert_eq!(size.output, "The next page you open shows at phone 390×844.");
    let closed = tools::call(&hub, "agent-1", "browser_close", &json!({})).await;
    assert_eq!(closed.output, "No tab was open.");
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_through_vixens_tools_signs_up_and_reads_the_console() {
    let hub = Hub::new(Arc::new(MailStore::open(mail_dir("browser-real"))), Arc::new(FakeServices));
    hub.set_browser(crate::browser::tests::real_browser());
    let site = crate::browser::tests::site().await;
    let call = |name: &'static str, input: Value| {
        let hub = hub.clone();
        async move { tools::call(&hub, "agent-1", name, &input).await }
    };
    let page = call("browser_open", json!({"url": format!("{site}/")})).await;
    assert!(!page.is_error && page.output.contains("textbox \"Email\""), "{}", page.output);
    let email = page.output.lines().find(|line| line.contains("textbox \"Email\"")).and_then(|line| line.split("[ref=").nth(1)).and_then(|rest| rest.split(']').next()).unwrap();
    let welcome = call("browser_type", json!({"ref": email, "text": "ada@example.com", "submit": true})).await;
    assert!(welcome.output.contains("Welcome ada@example.com"), "{}", welcome.output);
    let console = call("browser_console", json!({})).await;
    assert!(console.output.contains("[error] boom"), "{}", console.output);
    let missing = call("browser_press", json!({"key": "F13"})).await;
    assert!(missing.is_error && missing.output.contains("Type text with browser_type"), "{}", missing.output);
    assert_eq!(call("browser_close", json!({})).await.output, "Closed the tab; its cookies are gone.");
    hub.browser().unwrap().stop().await;
}

use std::time::Duration;

/// The real Claude Code CLI reaching the hub as an MCP server. Costs a cent; run with `npm run test:claude`.
#[tokio::test]
#[ignore = "runs the real Claude Code CLI and costs a cent: npm run test:claude"]
async fn real_claude_calls_vixens_tools() {
    let (hub, port, _client) = started("real").await;
    let token = hub.token_for("agent-real");
    let config = json!({ "mcpServers": { "vixen": { "type": "http", "url": format!("http://127.0.0.1:{port}/mcp"), "headers": { "Authorization": format!("Bearer {token}") } } } });
    let claude = crate::agents::shell_env::find_executable("claude", &crate::agents::shell_env::login_environment(), &[]).expect("claude on the PATH");
    let output = tokio::process::Command::new(claude)
        .args(["-p", "--model", "haiku", "--output-format", "json", "--strict-mcp-config", "--mcp-config", &config.to_string()])
        .arg("--allowedTools=mcp__vixen__services")
        .arg("Call the services tool of the vixen MCP server and reply with the service ids it lists, nothing else.")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert!(answer["num_turns"].as_u64().unwrap_or(0) >= 2, "it called a tool: {text}");
    assert!(answer["result"].as_str().unwrap_or_default().contains("mysql"), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
}

/// A webhook catcher whose one app is agent-1's, answering at `app_url`.
pub(crate) struct OneApp(pub(crate) String);

impl crate::webhooks::Host for OneApp {
    fn settings(&self) -> crate::webhooks::TunnelSettings {
        crate::webhooks::TunnelSettings::default()
    }
    fn key(&self, _provider: crate::webhooks::Provider) -> Option<String> {
        None
    }
    fn find_program(&self, _name: &str) -> Option<std::path::PathBuf> {
        None
    }
    fn program_env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn targets(&self) -> Vec<crate::webhooks::Target> {
        vec![crate::webhooks::Target {
            id: "agent:agent-1".into(),
            label: "Fix checkout".into(),
            project: "Shop".into(),
            app_url: Ok(self.0.clone()),
            env_file: None,
            add_key: true,
        }]
    }
    fn changed(&self, _status: &crate::webhooks::WebhookStatus) {}
    fn received(&self, _webhook: &crate::webhooks::WebhookSummary) {}
}

#[tokio::test]
async fn agents_and_test_suites_read_wait_for_and_replay_the_webhooks_their_app_got() {
    let (hub, port, client) = started("webhooks").await;
    let app = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_url = format!("http://127.0.0.1:{}", app.local_addr().unwrap().port());
    tokio::spawn(http::serve(app, |_request: Request| async { Response::text(200, "paid") }));
    let webhooks = crate::webhooks::Webhooks::new(&mail_dir("webhooks-data"), Arc::new(OneApp(app_url)), 0, 100);
    hub.set_webhooks(webhooks.clone());
    let caught = |target: &str, path: &str| crate::webhooks::store::Caught {
        target: target.into(),
        target_label: "Fix checkout".into(),
        project: "Shop".into(),
        method: "POST".into(),
        path: path.into(),
        headers: vec![("content-type".into(), "application/x-www-form-urlencoded".into())],
        body: b"id=tr_WDqYK6vllg".to_vec(),
        answer: Err("Nothing answers at http://127.0.0.1:8101. Start the app, then replay the webhook.".into()),
        duration_ms: 3,
        replay_of: None,
    };
    let mine = webhooks.store.add(caught("agent:agent-1", "/webhooks/mollie")).unwrap();
    webhooks.store.add(caught("agent:agent-2", "/webhooks/stripe")).unwrap();

    let listed = tools::call(&hub, "agent-1", "webhook_list", &json!({})).await;
    assert!(listed.output.starts_with("1 webhook newest first:") && listed.output.contains("POST /webhooks/mollie"), "only its own app's: {}", listed.output);
    assert!(listed.output.contains("not delivered: Nothing answers"), "{}", listed.output);
    let everything = tools::call(&hub, "agent-1", "webhook_list", &json!({"all": true})).await;
    assert!(everything.output.contains("/webhooks/stripe"), "{}", everything.output);

    let read = tools::call(&hub, "agent-1", "webhook_read", &json!({"id": mine.id})).await;
    assert!(read.output.contains("content-type: application/x-www-form-urlencoded\n\nid=tr_WDqYK6vllg"), "{}", read.output);

    let replayed = tools::call(&hub, "agent-1", "webhook_replay", &json!({"id": mine.id})).await;
    assert!(!replayed.is_error, "{}", replayed.output);
    assert!(
        replayed.output.contains(&format!("A replay of: {}", mine.id)) && replayed.output.contains("The app answered 200") && replayed.output.contains("paid"),
        "{}",
        replayed.output
    );
    let waited = tools::call(&hub, "agent-1", "webhook_wait", &json!({"timeout_seconds": 1})).await;
    assert!(waited.output.contains("POST /webhooks/mollie"), "the replay arrived a moment ago: {}", waited.output);
    assert_eq!(tools::decide("default", "webhook_list", &json!({})), Decision::Allow);
    assert_eq!(tools::decide("default", "webhook_replay", &json!({})), Decision::Ask);

    let api = |path: &str| format!("http://127.0.0.1:{port}/api/webhooks{path}");
    let listed: Value = client.get(api("?path=mollie")).send().await.unwrap().json().await.unwrap();
    assert_eq!(listed.as_array().map(Vec::len), Some(2), "the webhook and its replay: {listed}");
    assert_eq!(listed[0]["status"], 200);
    let latest: Value = client.get(api("/latest?target=agent:agent-2")).send().await.unwrap().json().await.unwrap();
    assert_eq!(latest["body"], "id=tr_WDqYK6vllg");
    assert_eq!(latest["summary"]["path"], "/webhooks/stripe");
    let replay = client.post(api(&format!("/{}/replay", mine.id))).send().await.unwrap();
    assert_eq!(replay.status().as_u16(), 200);
    let deleted: Value = client.delete(api("?project=Shop")).send().await.unwrap().json().await.unwrap();
    assert_eq!(deleted["deleted"], 4);
}

#[test]
fn the_environment_tool_never_shows_a_recorded_webhook_address_as_set_by_vixen() {
    let pair = |key: &str, value: &str| (key.to_string(), value.to_string());
    let saved_earlier = [pair("APP_URL", "http://127.0.0.1:8101"), pair(crate::webhooks::ENV_KEY, "https://old.trycloudflare.com/abc")];
    assert_eq!(tools::set_by_vixen(&saved_earlier, false).as_deref(), Some("Set in .env by Vixen: APP_URL=http://127.0.0.1:8101"));
    assert_eq!(tools::set_by_vixen(&[pair(crate::webhooks::ENV_KEY, "https://old.trycloudflare.com/abc")], false), None);
}

#[tokio::test]
async fn a_test_suite_gets_a_mail_that_isnt_utf8_byte_for_byte() {
    let (hub, port, client) = started("mail-api-raw").await;
    let raw = b"From: shop@example.com\r\nSubject: \xe9t\xe9\r\nContent-Type: text/plain; charset=iso-8859-1\r\n\r\n\xe9t\xe9 \xff\r\n".to_vec();
    let id = hub.mail.add(raw.clone(), vec![], None).unwrap().id;

    let source = client.get(format!("http://127.0.0.1:{port}/api/mails/{id}/raw")).send().await.unwrap();

    assert_eq!(source.bytes().await.unwrap().to_vec(), raw);
}

#[tokio::test]
async fn cancelling_a_call_stops_that_sessions_call_not_one_with_the_same_id_from_a_research_session() {
    let (hub, port, client) = started("cancel-by-session").await;
    let main = hub.token_for("agent-1");
    let research = hub.research_token("agent-1", "Look");
    let wait = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "mail_wait", "arguments": {"timeout_seconds": 60}}});
    let waiting = tokio::spawn({
        let (client, main) = (client.clone(), main.clone());
        async move { rpc(&client, port, &main, wait).await }
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.calls.lock().unwrap().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the wait never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // The research session's own call 1 comes and goes, and it cancels its call 1.
    let (_, answered) = rpc(&client, port, &research, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "Read", "arguments": {}}})).await;
    assert!(answered["result"].is_object(), "{answered}");
    rpc(&client, port, &research, json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}})).await;
    assert_eq!(hub.calls.lock().unwrap().len(), 1, "the main session's wait still runs");
    assert!(!waiting.is_finished());

    rpc(&client, port, &main, json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}})).await;
    let (_, stopped) = tokio::time::timeout(Duration::from_secs(10), waiting).await.expect("the cancel reached the wait").unwrap();
    assert_eq!(stopped["result"]["content"][0]["text"], "Stopped before it finished.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waits_at_once_never_get_the_same_mail_and_forget_deleted_ones() {
    let (hub, _port, _client) = started("mail-wait-race").await;
    let waits: Vec<_> = (0..8)
        .map(|_| {
            let hub = hub.clone();
            tokio::spawn(async move { hub.wait_for_mail(Duration::from_secs(1), |_| true).await })
        })
        .collect();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.mail_events.receiver_count() < 8 {
        assert!(std::time::Instant::now() < deadline, "the waits never started");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mail = hub.mail.add(b"Subject: Once\r\n\r\nHi".to_vec(), vec![], None).unwrap();
    hub.mail_received(&mail);

    let mut got = Vec::new();
    for wait in waits {
        got.extend(wait.await.unwrap());
    }
    assert_eq!(got.len(), 1, "one wait gets it: {got:?}");

    hub.mail.delete(&mail.id);
    assert!(hub.wait_for_mail(Duration::from_millis(10), |_| true).await.is_none());
    assert!(hub.waited.lock().unwrap().is_empty(), "a deleted mail's id is let go");
}

#[tokio::test]
async fn a_research_token_stops_working_when_its_task_is_cancelled_midway() {
    let (hub, port, client) = started("research-cancelled").await;
    let (handed, revoked) = tokio::sync::oneshot::channel();
    let task = tokio::spawn({
        let hub = hub.clone();
        async move {
            let token = hub.research_token("agent-1", "Look");
            let _ = handed.send(token.to_string());
            // A research session that runs until the Task is cancelled.
            std::future::pending::<()>().await;
        }
    });
    let token = revoked.await.unwrap();
    assert_eq!(rpc(&client, port, &token, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).await.0, 200);

    task.abort();
    let _ = task.await;

    assert_eq!(rpc(&client, port, &token, json!({"jsonrpc": "2.0", "id": 2, "method": "ping"})).await.0, 401);
}

#[tokio::test]
async fn a_deleted_agents_tokens_stop_working() {
    let (hub, port, client) = started("agent-deleted").await;
    let main = hub.token_for("agent-1");
    let research = hub.research_token("agent-1", "Look");
    let other = hub.token_for("agent-2");

    HubTools(hub.clone()).removed("agent-1");

    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    assert_eq!(rpc(&client, port, &main, ping.clone()).await.0, 401);
    assert_eq!(rpc(&client, port, &research, ping.clone()).await.0, 401);
    assert_eq!(rpc(&client, port, &other, ping).await.0, 200, "other agents keep theirs");
    assert_ne!(hub.token_for("agent-1"), main, "a new token, if it's ever brought back");
}

#[tokio::test]
async fn web_pages_on_this_mac_cant_use_the_mail_and_webhook_apis() {
    let (hub, port, client) = started("api-pages").await;
    hub.mail.add(b"Subject: Hi\r\n\r\nHi".to_vec(), vec![], None).unwrap();
    let api = |path: &str| format!("http://127.0.0.1:{port}/api/{path}");

    let posted = client.post(api("webhooks/1-0/replay")).header("origin", "http://localhost:3000").send().await.unwrap();
    assert_eq!(posted.status().as_u16(), 403, "a local page's post");
    let image = client.get(api("mails/wait?timeout=1")).header("sec-fetch-site", "cross-site").send().await.unwrap();
    assert_eq!(image.status().as_u16(), 403, "an image on some site");
    assert!(hub.waited.lock().unwrap().is_empty(), "the mail is still there for a real wait");

    let suite = client.get(api("mails")).send().await.unwrap();
    assert_eq!(suite.status().as_u16(), 200, "a test suite");
    let typed = client.get(api("mails")).header("sec-fetch-site", "none").send().await.unwrap();
    assert_eq!(typed.status().as_u16(), 200, "an address typed into a browser");
    let status = client.get(format!("http://127.0.0.1:{port}/")).header("origin", "http://localhost:1420").send().await.unwrap();
    assert_eq!(status.status().as_u16(), 200, "the status page is as before");
}

// ---- Coding agents outside Vixen ------------------------------------------------------

const OUTSIDE: &str = "fedcba9876543210fedcba9876543210fedcba9876543210";

/// A JSON-RPC message as an outside coding agent sends it, in `session` when it has one.
async fn outside_rpc(client: &reqwest::Client, port: u16, session: Option<&str>, body: Value) -> (u16, Option<String>, Value) {
    let mut request = client.post(format!("http://127.0.0.1:{port}/mcp")).bearer_auth(OUTSIDE).json(&body);
    if let Some(session) = session {
        request = request.header("mcp-session-id", session);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let session = response.headers().get("mcp-session-id").and_then(|value| value.to_str().ok()).map(str::to_string);
    (status, session, response.json().await.unwrap_or(Value::Null))
}

async fn outside_call(client: &reqwest::Client, port: u16, name: &str, arguments: Value) -> (bool, String) {
    let (_, _, answer) = outside_rpc(client, port, None, json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": name, "arguments": arguments}})).await;
    (answer["result"]["isError"] == true, answer["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string())
}

#[tokio::test]
async fn a_coding_agent_outside_vixen_gets_in_only_while_the_switch_is_on_and_only_with_its_own_tools() {
    let (hub, port, client) = started("outside").await;
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "codex", "version": "1"}}});
    assert_eq!(outside_rpc(&client, port, None, initialize.clone()).await.0, 401, "the switch is off");

    hub.set_external_token(Some(OUTSIDE));
    let (status, session, init) = outside_rpc(&client, port, None, initialize.clone()).await;
    assert_eq!(status, 200);
    assert!(session.is_some_and(|session| !session.is_empty()), "it gets a session of its own");
    assert!(init["result"]["instructions"].as_str().unwrap().contains("Vixen task"), "{init}");

    let (_, _, listed) = outside_rpc(&client, port, None, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
    let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    for wanted in ["environment", "mail_list", "mail_wait", "webhook_list", "services", "database_create"] {
        assert!(names.contains(&wanted), "{wanted} in {names:?}");
    }
    for task_only in ["dev_server", "agent_spawn", "task_start", "task_send", "conversation_search", "Bash", "Write", "ExitPlanMode"] {
        assert!(!names.contains(&task_only), "{task_only} in {names:?}");
    }

    let (failed, text) = outside_call(&client, port, "dev_server", json!({"action": "start"})).await;
    assert!(failed && text.contains("needs a Vixen task"), "{text}");
    let (failed, text) = outside_call(&client, port, "services", json!({})).await;
    assert!(!failed && text.contains("MySQL (mysql): running"), "{text}");
    let (failed, text) = outside_call(&client, port, "webhook_list", json!({})).await;
    assert!(failed && text.contains("projects aren't available"), "no project, no webhooks: {text}");

    hub.set_external_token(None);
    assert_eq!(outside_rpc(&client, port, None, initialize).await.0, 401, "switched off, the token stops working at once");
}

#[tokio::test]
async fn the_outside_token_can_never_be_or_become_one_of_vixens_agents() {
    let (hub, port, client) = started("outside-not-agent").await;
    let agent = hub.token_for("agent-1");
    hub.set_external_token(Some(&agent));
    assert_eq!(*hub.external_token.lock().unwrap(), None, "an agent's token is refused as the outside token");
    hub.set_external_token(Some(""));
    assert_eq!(*hub.external_token.lock().unwrap(), None);
    let (status, _) = rpc(&client, port, "", json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).await;
    assert_eq!(status, 401, "an empty token is nobody's");

    hub.set_external_token(Some(OUTSIDE));
    let (_, listed) = rpc(&client, port, &agent, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    assert!(listed.to_string().contains("\"dev_server\""), "the agent stays an agent");
    let (_, listed) = rpc(&client, port, OUTSIDE, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    assert!(!listed.to_string().contains("\"dev_server\""));
    hub.forget_agent("agent-1");
    let (_, listed) = rpc(&client, port, OUTSIDE, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).await;
    assert!(listed["result"].is_object(), "forgetting an agent leaves the outside token alone");
}

#[tokio::test]
async fn outside_coding_agents_see_no_mail_a_tasks_app_sent() {
    let (hub, port, client) = started("outside-mail").await;
    hub.set_external_token(Some(OUTSIDE));
    let raw = |subject: &str| format!("From: shop@example.com\r\nTo: ann@example.com\r\nSubject: {subject}\r\n\r\nHello").into_bytes();
    let task = hub.mail.add(raw("From a task"), vec![], Some("agent-fix-login".into())).unwrap();
    let own = hub.mail.add(raw("From the checkout"), vec![], Some("shop".into())).unwrap();
    hub.mail.add(raw("Signed in as nobody"), vec![], None).unwrap();

    let (_, listed) = outside_call(&client, port, "mail_list", json!({})).await;
    assert!(listed.starts_with("2 mails") && !listed.contains("From a task"), "{listed}");
    let (failed, read) = outside_call(&client, port, "mail_read", json!({"id": task.id})).await;
    assert!(failed && !read.contains("Hello"), "{read}");
    let (failed, read) = outside_call(&client, port, "mail_read", json!({"id": own.id})).await;
    assert!(!failed && read.contains("Hello"), "{read}");
    let (_, waited) = outside_call(&client, port, "mail_wait", json!({"subject": "task", "timeout_seconds": 1})).await;
    assert!(waited.contains("No matching mail"), "a task's mail doesn't end a wait: {waited}");
    let (_, cleared) = outside_call(&client, port, "mail_clear", json!({})).await;
    assert_eq!(cleared, "Deleted 2 mails.");
    assert_eq!(hub.mail.list().len(), 1, "the task's mail stays");
}

#[tokio::test]
async fn outside_sessions_cancel_only_their_own_calls_and_switching_off_ends_them_all() {
    let (hub, port, client) = started("outside-cancel").await;
    hub.set_external_token(Some(OUTSIDE));
    let initialize = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}});
    let first = outside_rpc(&client, port, None, initialize.clone()).await.1.unwrap();
    let second = outside_rpc(&client, port, None, initialize).await.1.unwrap();
    assert_ne!(first, second);
    let wait = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "mail_wait", "arguments": {"timeout_seconds": 60}}});
    let start = |session: String| {
        let (client, wait) = (client.clone(), wait.clone());
        tokio::spawn(async move { outside_rpc(&client, port, Some(&session), wait).await })
    };
    let first_wait = start(first.clone());
    let second_wait = start(second.clone());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.calls.lock().unwrap().len() < 2 {
        assert!(std::time::Instant::now() < deadline, "the waits never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    outside_rpc(&client, port, Some(&second), json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}})).await;
    let (_, _, stopped) = tokio::time::timeout(Duration::from_secs(10), second_wait).await.expect("the cancel reached its own wait").unwrap();
    assert_eq!(stopped["result"]["content"][0]["text"], "Stopped before it finished.");
    assert!(!first_wait.is_finished(), "the other session's call 1 still runs");

    hub.set_external_token(None);
    let (_, _, ended) = tokio::time::timeout(Duration::from_secs(10), first_wait).await.expect("switching off ended it").unwrap();
    assert_eq!(ended["result"]["content"][0]["text"], "Stopped before it finished.");
}

#[tokio::test]
async fn a_wait_whose_client_left_takes_no_mail_from_the_next() {
    let (hub, port, client) = started("mail-left").await;
    let url = format!("http://127.0.0.1:{port}/api/mails/wait?to=dan&timeout=20");
    let gave_up = client.get(&url).timeout(Duration::from_millis(200)).send().await;
    assert!(gave_up.is_err());
    // The hub hears of it a moment later: until then the wait still listens.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.mail_events.receiver_count() > 0 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let summary = hub.mail.add(b"From: a@example.com\r\nTo: dan@example.com\r\nSubject: Hi\r\n\r\nHello".to_vec(), vec!["dan@example.com".into()], None).unwrap();
    hub.mail_received(&summary);
    assert_eq!(client.get(&url).send().await.unwrap().status(), 200);
}

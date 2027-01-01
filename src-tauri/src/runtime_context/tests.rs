//! Runtime context's store and the files that load the reporter.

use super::*;
use serde_json::json;
use std::os::unix::process::CommandExt;

fn body(value: &serde_json::Value) -> Vec<u8> {
    value.to_string().into_bytes()
}

/// Keep a report as task `agent`'s app sends it, with its token.
fn take(context: &RuntimeContext, agent: &str, body: &[u8]) -> Result<String, Refused> {
    context.take(&context.token_for(agent), body)
}

#[test]
fn a_task_reads_only_its_own_apps_reports() {
    let context = RuntimeContext::default();
    let mine = take(&context, "agent-1", &body(&json!({"method": "GET", "url": "/orders", "status": 200}))).unwrap();
    let theirs = take(&context, "agent-2", &body(&json!({"method": "POST", "url": "/login", "status": 302}))).unwrap();

    assert_eq!(context.list("agent-1").iter().map(|report| report.url.as_str()).collect::<Vec<_>>(), ["/orders"]);
    assert!(context.read("agent-1", &mine).is_some());
    assert!(context.read("agent-1", &theirs).is_none(), "another task's report is never found");
    assert!(context.list("agent-3").is_empty());
}

#[test]
fn the_user_sees_every_tasks_requests_newest_first_and_can_clear_them() {
    let context = RuntimeContext::default();
    let users: Vec<_> = (1..=4).map(|id| json!({"sql": format!("select * from users where id = {id}"), "duration_ms": 40 * id})).collect();
    let first = take(&context, "agent-1", &body(&json!({"method": "GET", "url": "/orders", "status": 200, "route": "orders", "queries": users}))).unwrap();
    for number in 0..10 {
        take(&context, "agent-2", &body(&json!({"method": "POST", "url": format!("/login/{number}"), "status": 500}))).unwrap();
    }

    let listed = context.summaries();
    assert_eq!(listed.len(), 11);
    assert_eq!((listed[0].url.as_str(), listed[0].agent_id.as_str(), listed[0].failed), ("/login/9", "agent-2", true), "the newest, by number and not as text");
    let orders = &listed[10];
    assert_eq!((orders.agent_id.as_str(), orders.failed, orders.queries, orders.most_repeated, orders.slow_queries), ("agent-1", false, 4, 4, 2));

    let detail = context.detail(&first).unwrap();
    assert_eq!(&detail.summary, orders);
    assert_eq!((detail.route.as_str(), detail.repeated[0].queries.len(), detail.slow.as_slice()), ("orders", 4, [2, 3].as_slice()));

    context.clear();
    assert!(context.summaries().is_empty());
    assert!(context.detail(&first).unwrap_err().contains("is gone"));
    assert!(take(&context, "agent-1", &body(&json!({"url": "/again"}))).is_ok(), "the app goes on reporting");
}

#[test]
fn a_reporter_cannot_send_findings_of_its_own() {
    let context = RuntimeContext::default();
    let id = take(&context, "agent-1", &body(&json!({"url": "/", "findings": {"repeated": [], "slow": [7]}}))).unwrap();
    assert_eq!(context.read("agent-1", &id).unwrap().findings, Findings::default());
}

#[test]
fn the_view_hears_when_reports_come_or_go_and_may_read_them_right_then() {
    let context = std::sync::Arc::new(RuntimeContext::default());
    let heard = std::sync::Arc::new(Mutex::new(Vec::new()));
    let (reading, writing) = (std::sync::Arc::downgrade(&context), heard.clone());
    context.on_change(move || {
        // Reading from in here would hang if a lock were still held.
        let count = reading.upgrade().map_or(0, |context| context.summaries().len());
        writing.lock().unwrap().push(count);
    });
    take(&context, "agent-1", &body(&json!({"url": "/"}))).unwrap();
    take(&context, "agent-2", &body(&json!({"url": "/"}))).unwrap();
    assert!(context.take("stranger", b"{}").is_err());
    context.forget("agent-1");
    context.clear();
    context.forget_all();
    assert_eq!(*heard.lock().unwrap(), [1, 2, 1, 0, 0], "a refused report changes nothing");
}

#[test]
fn each_task_keeps_its_newest_reports_and_drops_the_oldest() {
    let context = RuntimeContext::default();
    for number in 0..MAX_REPORTS + 5 {
        take(&context, "agent-1", &body(&json!({"url": format!("/page/{number}")}))).unwrap();
    }
    let kept = context.list("agent-1");
    assert_eq!(kept.len(), MAX_REPORTS);
    assert_eq!(kept[0].url, format!("/page/{}", MAX_REPORTS + 4), "newest first");
    assert_eq!(kept.last().unwrap().url, "/page/5", "the five oldest went");
}

#[test]
fn a_report_too_big_is_cut_down_and_says_how_much_was_left_out() {
    let context = RuntimeContext::default();
    let queries: Vec<_> = (0..MAX_ITEMS + 50).map(|number| json!({"sql": format!("select {number}"), "duration_ms": 0.5})).collect();
    let logs = vec![json!({"level": "error", "message": "x".repeat(MAX_TEXT * 3)})];
    let id = take(&context, "agent-1", &body(&json!({"queries": queries, "logs": logs, "left_out": 7}))).unwrap();
    let report = context.read("agent-1", &id).unwrap();

    assert_eq!(report.queries.len(), MAX_ITEMS);
    assert_eq!(report.left_out, 57);
    assert_eq!(report.logs[0].message.chars().count(), MAX_TEXT + 1, "cut, with an ellipsis");
    assert_eq!(report.kind, "request");

    let huge: Vec<_> = (0..MAX_ITEMS).map(|_| json!({"text": "y".repeat(MAX_TEXT)})).collect();
    let id = take(&context, "agent-1", &body(&json!({"dumps": huge}))).unwrap();
    let report = context.read("agent-1", &id).unwrap();
    let text: usize = report.dumps.iter().map(|dump| dump.text.len()).sum();
    assert!(text <= MAX_REPORT_TEXT + MAX_ITEMS * 3, "{text}");
    assert!(report.left_out > 0);
}

#[test]
fn a_report_that_isnt_json_is_refused_and_nothing_is_kept() {
    let context = RuntimeContext::default();
    assert!(matches!(take(&context, "agent-1", b"<html>"), Err(Refused::Unreadable(error)) if error.contains("isn't JSON")));
    assert_eq!(context.take("no-such-token", b"{}"), Err(Refused::Stranger));
    assert!(context.list("agent-1").is_empty());
}

#[test]
fn a_forgotten_task_loses_its_token_and_reports_and_others_keep_theirs() {
    let context = RuntimeContext::default();
    let token = context.token_for("agent-1");
    assert_eq!(context.token_for("agent-1"), token, "a task keeps its token");
    let other = context.token_for("agent-2");
    assert_ne!(token, other);
    take(&context, "agent-1", b"{}").unwrap();
    take(&context, "agent-2", b"{}").unwrap();

    context.forget("agent-1");

    assert_eq!(context.agent_for(&token), None);
    assert!(context.list("agent-1").is_empty());
    assert_eq!(context.agent_for(&other).as_deref(), Some("agent-2"));
    assert_eq!(context.list("agent-2").len(), 1);

    context.forget_all();
    assert_eq!(context.agent_for(&other), None);
    assert!(context.list("agent-2").is_empty());
}

#[test]
fn reporting_at_once_from_many_requests_keeps_every_report_within_the_bound() {
    let context = std::sync::Arc::new(RuntimeContext::default());
    let threads: Vec<_> = (0..8)
        .map(|thread| {
            let context = context.clone();
            std::thread::spawn(move || {
                for number in 0..40 {
                    take(&context, "agent-1", &body(&json!({"url": format!("/{thread}/{number}")}))).unwrap();
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let kept = context.list("agent-1");
    assert_eq!(kept.len(), MAX_REPORTS);
    let mut ids: Vec<&str> = kept.iter().map(|report| report.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), MAX_REPORTS, "every id is its own");
}

#[test]
fn a_report_arriving_while_the_setting_is_turned_off_is_never_kept() {
    let context = std::sync::Arc::new(RuntimeContext::default());
    let token = context.token_for("agent-1");
    let reporters: Vec<_> = (0..4)
        .map(|_| {
            let (context, token) = (context.clone(), token.clone());
            std::thread::spawn(move || {
                let mut refused = false;
                // Until the token is forgotten, and a while after.
                for _ in 0..20_000 {
                    refused |= context.take(&token, b"{}") == Err(Refused::Stranger);
                    if refused {
                        break;
                    }
                }
                refused
            })
        })
        .collect();
    while context.list("agent-1").is_empty() {
        std::thread::yield_now();
    }

    context.forget_all();

    for reporter in reporters {
        assert!(reporter.join().unwrap(), "once forgotten, the token is refused");
    }
    assert!(context.list("agent-1").is_empty(), "nothing from before or during the switch is kept");
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vixen-runtime-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn each_runtime_loads_its_reporter_after_what_the_app_already_set_herds_php_included() {
    let dir = temp_dir("env");
    let env = vec![("PATH".to_string(), "/usr/bin".to_string()), ("HERD_PHP_84_INI_SCAN_DIR".into(), "/Herd/config/php/84/".into())];
    let out = reporter_env(&dir, "http://127.0.0.1:2580/runtime", "abc123", &env).unwrap();
    let get = |key: &str| out.iter().find(|(k, _)| k == key).map(|(_, value)| value.clone());
    let folder = dir.join("php").display().to_string();

    assert_eq!(get(URL_KEY).as_deref(), Some("http://127.0.0.1:2580/runtime"));
    assert_eq!(get(TOKEN_KEY).as_deref(), Some("abc123"));
    assert_eq!(get("PHP_INI_SCAN_DIR"), Some(format!(":{folder}")), "PHP's own folder still loads first");
    assert_eq!(get("HERD_PHP_84_INI_SCAN_DIR"), Some(format!("/Herd/config/php/84/:{folder}")));
    assert!(get("PATH").is_none(), "nothing else changes");

    let node = format!("--require \"{}\"", dir.join("node/vixen-runtime.cjs").display());
    assert_eq!(get("NODE_OPTIONS"), Some(node.clone()));
    assert_eq!(get("PYTHONPATH"), Some(dir.join("python").display().to_string()));
    assert_eq!(get("RUBYLIB"), Some(dir.join("ruby").display().to_string()));
    assert_eq!(get("RUBYOPT").as_deref(), Some("-rvixen_runtime"));
    for file in ["node/vixen-runtime.cjs", "python/sitecustomize.py", "ruby/vixen_runtime.rb"] {
        assert!(dir.join(file).is_file(), "{file}");
    }

    let ini = std::fs::read_to_string(dir.join("php/vixen-runtime.ini")).unwrap();
    assert!(ini.contains(&format!("auto_prepend_file=\"{folder}/start.php\"")), "{ini}");
    let start = std::fs::read_to_string(dir.join("php/start.php")).unwrap();
    assert!(start.contains("define('VIXEN_RUNTIME_TOKEN', 'abc123');"), "{start}");
    assert!(std::fs::read_to_string(dir.join("php/reporter.php")).unwrap().contains("final class Reporter"));

    let own: Vec<(String, String)> =
        [("PHP_INI_SCAN_DIR", "/etc/php.d"), ("NODE_OPTIONS", "--max-old-space-size=4096"), ("PYTHONPATH", "/app/lib"), ("RUBYLIB", "/app/rb"), ("RUBYOPT", "-W0")]
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
    let existing = reporter_env(&dir, "http://127.0.0.1:2580/runtime", "abc123", &own).unwrap();
    let has = |key: &str, value: String| assert!(existing.contains(&(key.to_string(), value)), "{key} in {existing:?}");
    has("PHP_INI_SCAN_DIR", format!("/etc/php.d:{folder}"));
    has("NODE_OPTIONS", format!("--max-old-space-size=4096 {node}"));
    has("PYTHONPATH", format!("{}:/app/lib", dir.join("python").display()));
    has("RUBYLIB", format!("{}:/app/rb", dir.join("ruby").display()));
    has("RUBYOPT", "-W0 -rvixen_runtime".into());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_or_token_php_would_misread_is_refused() {
    assert!(reporter_env(&temp_dir("a:b"), "http://127.0.0.1:1/runtime", "abc", &[]).is_err());
    assert!(reporter_env(&temp_dir("quote"), "http://127.0.0.1:1/runtime", "abc'); evil(); //", &[]).is_err());
}

// ---- The reporters in their real runtimes -------------------------------------------------

/// What stands in for Vixen in these tests: it takes reports at `/runtime` and passes them on,
/// and answers anything else with 402, as the other server an app calls.
async fn vixen() -> (String, tokio::sync::mpsc::UnboundedReceiver<(Option<String>, Report)>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (sent, received) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(crate::hub::http::serve(listener, move |request: crate::hub::http::Request| {
        let sent = sent.clone();
        async move {
            if request.path != "/runtime" {
                return crate::hub::http::Response::text(402, "payment required");
            }
            let context = RuntimeContext::default();
            let token = context.token_for("app");
            let report = context.take(&token, &request.body).map(|id| context.read("app", &id).unwrap());
            let _ = sent.send((request.header("authorization").map(str::to_string), report.unwrap_or_default()));
            crate::hub::http::Response::empty(202)
        }
    }));
    (address, received)
}

/// A pretend app run as a task's dev server runs it: with the reporters loaded, sending to
/// `vixen`, in the environment this test runs in. Its port is in `PORT`.
struct App {
    child: std::process::Child,
    port: u16,
    dir: std::path::PathBuf,
}

impl App {
    /// `external` is the other server the app calls.
    fn start(name: &str, vixen: &str, external: &str, program: &str, args: &[&str], folder: &str) -> Self {
        let dir = temp_dir(&format!("real-{name}"));
        let env: Vec<(String, String)> = std::env::vars().collect();
        let added = reporter_env(&dir, &format!("{vixen}/runtime"), "test0token", &env).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/runtime_context/fixtures").join(folder);
        let args: Vec<String> = args.iter().map(|arg| arg.replace("{port}", &port.to_string())).collect();
        let child = std::process::Command::new(program)
            .args(&args)
            .current_dir(&fixtures)
            .envs(added)
            .env("PORT", port.to_string())
            .env("EXTERNAL_URL", external)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap_or_else(|error| panic!("{program} runs: {error}"));
        Self { child, port, dir }
    }

    /// The answer to `path`, once the app answers.
    async fn get(&self, path: &str) -> (u16, String) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Ok(response) = reqwest::get(format!("http://127.0.0.1:{}{path}", self.port)).await {
                return (response.status().as_u16(), response.text().await.unwrap_or_default());
            }
            assert!(std::time::Instant::now() < deadline, "the app never answered");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The next report, which must come.
async fn next(received: &mut tokio::sync::mpsc::UnboundedReceiver<(Option<String>, Report)>) -> Report {
    let (authorization, report) = tokio::time::timeout(std::time::Duration::from_secs(15), received.recv()).await.expect("a report arrives").unwrap();
    assert_eq!(authorization.as_deref(), Some("Bearer test0token"));
    report
}

/// Whether a report arrives within a moment.
async fn nothing_more(received: &mut tokio::sync::mpsc::UnboundedReceiver<(Option<String>, Report)>) -> bool {
    tokio::time::timeout(std::time::Duration::from_millis(700), received.recv()).await.is_err()
}

/// A pretend Laravel app makes its application and fires the events a request fires; the
/// report has all of them while the page still answers as before. Then, with nothing
/// listening, the page answers all the same.
#[tokio::test]
#[ignore = "needs php on the PATH; run with `npm run test:runtimes`"]
async fn real_php_reports_a_laravel_requests_queries_logs_jobs_dumps_and_http_calls() {
    let (address, mut received) = vixen().await;
    let app = App::start("laravel", &address, &address, "php", &["-S", "127.0.0.1:{port}", "pretend-laravel.php"], "");

    let (status, text) = app.get("/checkout?step=pay").await;
    let report = next(&mut received).await;

    assert_eq!(status, 422, "{text}");
    assert!(text.contains("app dumped {\"total\":1999}") && text.contains("the page answered"), "the app's own dumper still shows: {text}");
    assert_eq!((report.kind.as_str(), report.method.as_str(), report.url.as_str(), report.status), ("request", "POST", "/checkout?step=pay", Some(422)));
    assert_eq!(report.route, "/checkout (checkout.pay)");
    assert_eq!(report.queries, vec![Query { sql: "select * from users where id = 7".into(), duration_ms: Some(1.25), connection: "mysql".into() }]);
    assert_eq!(report.logs.len(), 1);
    assert!(report.logs[0].message.starts_with("Payment failed (RuntimeException at "), "{:?}", report.logs);
    assert_eq!(report.logs[0].context, "{\"order\":42}");
    assert_eq!((report.jobs[0].name.as_str(), report.jobs[0].queue.as_str(), report.jobs[0].status.as_str()), ("App\\Jobs\\SendReceipt", "mails", "queued"));
    assert!(report.dumps[0].text.contains("'total' => 1999"), "{:?}", report.dumps);
    assert!(report.dumps[0].source.contains("pretend-laravel.php:"), "{:?}", report.dumps);
    assert_eq!((report.http[0].method.as_str(), report.http[0].url.as_str(), report.http[0].status), ("POST", "https://api.example.com/charges", Some(402)));
    assert!(report.duration_ms.is_some());

    // Nothing listens on this port any more: the request still answers, and quickly.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let app = App::start("laravel-nobody", &format!("http://127.0.0.1:{closed}"), &address, "php", &["-S", "127.0.0.1:{port}", "pretend-laravel.php"], "");
    let started = std::time::Instant::now();
    let (status, text) = app.get("/checkout?step=pay").await;
    assert_eq!(status, 422);
    assert!(text.contains("the page answered"), "{text}");
    assert!(started.elapsed() < std::time::Duration::from_secs(15));
}

/// Any PHP site, not only Laravel, reports its requests with PHP's warnings; files the
/// server sends as they are aren't reported.
#[tokio::test]
#[ignore = "needs php on the PATH; run with `npm run test:runtimes`"]
async fn real_php_reports_any_php_sites_requests_and_warnings_but_not_its_files() {
    let (address, mut received) = vixen().await;
    let app = App::start("plain-php", &address, &address, "php", &["-S", "127.0.0.1:{port}", "-t", ".", "router.php"], "plain-php");

    assert_eq!(app.get("/style.css").await.0, 200);
    let (status, text) = app.get("/orders/7").await;
    let report = next(&mut received).await;

    assert_eq!(status, 404, "{text}");
    assert_eq!((report.method.as_str(), report.url.as_str(), report.status), ("GET", "/orders/7", Some(404)), "the stylesheet wasn't reported first");
    assert_eq!(report.logs.len(), 1, "a warning silenced with @ isn't one: {:?}", report.logs);
    assert_eq!(report.logs[0].level, "warning");
    assert!(report.logs[0].message.contains("Undefined array key \"total\"") && report.logs[0].message.contains("router.php:12"), "{:?}", report.logs);
    assert!(nothing_more(&mut received).await);
}

/// A Node server reports each request with its queries, console output and calls through
/// fetch and http; a stylesheet it sends isn't reported.
#[tokio::test]
#[ignore = "needs node on the PATH; run with `npm run test:runtimes`"]
async fn real_node_reports_a_requests_queries_console_output_and_http_calls() {
    let (address, mut received) = vixen().await;
    let app = App::start("node", &address, &address, "node", &["server.cjs"], "node");

    assert_eq!(app.get("/app.css").await.0, 200);
    let (status, text) = app.get("/orders/7?full=1").await;
    let report = next(&mut received).await;

    assert_eq!(status, 201, "{text}");
    assert_eq!(text, "checked 402\n");
    assert_eq!((report.method.as_str(), report.url.as_str(), report.status), ("GET", "/orders/7?full=1", Some(201)), "the stylesheet wasn't reported first");
    assert_eq!(report.queries.len(), 1);
    assert_eq!((report.queries[0].sql.as_str(), report.queries[0].connection.as_str()), ("select * from orders where id = 7", "pg"));
    assert!(report.queries[0].duration_ms.is_some_and(|ms| ms > 0.0));
    let logs: Vec<(&str, &str)> = report.logs.iter().map(|log| (log.level.as_str(), log.message.as_str())).collect();
    assert_eq!(logs, [("info", "looking up order 7"), ("error", "payment failed")]);
    assert_eq!(report.dumps[0].text, "{ total: 1999 }");
    let calls: Vec<(&str, &str, Option<u16>)> = report.http.iter().map(|call| (call.method.as_str(), call.url.as_str(), call.status)).collect();
    assert_eq!(calls, [("POST", format!("{address}/charges").as_str(), Some(402)), ("GET", format!("{address}/rates").as_str(), Some(402))]);
    assert!(nothing_more(&mut received).await, "Vixen's own report isn't a call the app made");
    still_answers_with_nobody_listening("node", &["server.cjs"], "node", 201).await;
}

/// With nothing listening where the reporter sends, the app answers all the same.
async fn still_answers_with_nobody_listening(program: &str, args: &[&str], folder: &str, status: u16) {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (external, _reports) = vixen().await;
    let app = App::start(&format!("{program}-nobody"), &format!("http://127.0.0.1:{closed}"), &external, program, args, folder);
    let started = std::time::Instant::now();
    assert_eq!(app.get("/orders/7").await.0, status);
    assert!(started.elapsed() < std::time::Duration::from_secs(15));
}

/// A Python web app reports each request with its queries, log records, `print()` output and
/// http.client calls.
#[tokio::test]
#[ignore = "needs python3 on the PATH; run with `npm run test:runtimes`"]
async fn real_python_reports_a_requests_queries_logs_prints_and_http_calls() {
    let (address, mut received) = vixen().await;
    let app = App::start("python", &address, &address, "python3", &["server.py"], "python");

    let (status, text) = app.get("/orders/7?full=1").await;
    let report = next(&mut received).await;

    assert_eq!((status, text.as_str()), (422, "checked\n"));
    assert_eq!((report.method.as_str(), report.url.as_str(), report.status), ("GET", "/orders/7?full=1", Some(422)));
    assert_eq!(report.route, "/orders/<int:id> (orders.show)");
    assert_eq!(report.queries.len(), 1);
    assert_eq!((report.queries[0].sql.as_str(), report.queries[0].connection.as_str()), ("select * from orders where id = %(id)s  -- {'id': 7}", "postgresql"));
    assert_eq!(report.logs.iter().map(|log| (log.level.as_str(), log.message.as_str(), log.context.as_str())).collect::<Vec<_>>(), [("error", "Payment failed", "shop")]);
    assert_eq!(report.dumps[0].text, "total 1999");
    assert!(report.dumps[0].source.ends_with("server.py:18"), "{:?}", report.dumps);
    let calls: Vec<(&str, &str, Option<u16>)> = report.http.iter().map(|call| (call.method.as_str(), call.url.as_str(), call.status)).collect();
    assert_eq!(calls, [("POST", format!("{address}/charges").as_str(), Some(402))]);
    drop(app);
    still_answers_with_nobody_listening("python3", &["server.py"], "python", 422).await;
}

/// A Rails app's notifications around one controller action make one report, with its
/// queries, jobs, log lines, dumps and `Net::HTTP` calls.
#[tokio::test]
#[ignore = "needs ruby on the PATH; run with `npm run test:runtimes`"]
async fn real_ruby_reports_a_rails_actions_queries_jobs_logs_dumps_and_http_calls() {
    let (address, mut received) = vixen().await;
    let _app = App::start("ruby", &address, &address, "ruby", &["-I", ".", "app.rb"], "ruby");

    let report = next(&mut received).await;

    assert_eq!((report.method.as_str(), report.url.as_str(), report.status), ("POST", "/checkout?step=pay", Some(422)));
    assert_eq!(report.route, "CheckoutController#pay");
    assert_eq!(report.queries.len(), 1);
    assert_eq!(report.queries[0].sql, "SELECT * FROM orders WHERE id = ?  -- [7]");
    assert_eq!((report.jobs[0].name.as_str(), report.jobs[0].queue.as_str(), report.jobs[0].status.as_str()), ("SendReceipt", "mailers", "queued"));
    assert_eq!(report.logs.iter().map(|log| (log.level.as_str(), log.message.as_str())).collect::<Vec<_>>(), [("error", "Payment failed")]);
    assert_eq!(report.dumps[0].text, "{:total=>1999}");
    assert!(report.dumps[0].source.ends_with("app.rb:15"), "{:?}", report.dumps);
    let calls: Vec<(&str, &str, Option<u16>)> = report.http.iter().map(|call| (call.method.as_str(), call.url.as_str(), call.status)).collect();
    assert_eq!(calls, [("POST", format!("{address}/charges").as_str(), Some(402))]);
}

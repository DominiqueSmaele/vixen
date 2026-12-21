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
fn the_reporter_is_added_to_the_ini_folders_php_reads_herds_included() {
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

    let ini = std::fs::read_to_string(dir.join("php/vixen-runtime.ini")).unwrap();
    assert!(ini.contains(&format!("auto_prepend_file=\"{folder}/start.php\"")), "{ini}");
    let start = std::fs::read_to_string(dir.join("php/start.php")).unwrap();
    assert!(start.contains("define('VIXEN_RUNTIME_TOKEN', 'abc123');"), "{start}");
    assert!(std::fs::read_to_string(dir.join("php/reporter.php")).unwrap().contains("final class Reporter"));

    let existing = reporter_env(&dir, "http://127.0.0.1:2580/runtime", "abc123", &[("PHP_INI_SCAN_DIR".into(), "/etc/php.d".into())]).unwrap();
    assert!(existing.contains(&("PHP_INI_SCAN_DIR".to_string(), format!("/etc/php.d:{folder}"))), "{existing:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_or_token_php_would_misread_is_refused() {
    assert!(reporter_env(&temp_dir("a:b"), "http://127.0.0.1:1/runtime", "abc", &[]).is_err());
    assert!(reporter_env(&temp_dir("quote"), "http://127.0.0.1:1/runtime", "abc'); evil(); //", &[]).is_err());
}

/// `php -S` serving the pretend Laravel app on a free port, with the reporter loaded as a dev
/// server would load it, sending to `url`.
fn pretend_app(dir: &Path, url: &str) -> (std::process::Child, u16) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/runtime_context/fixtures/pretend-laravel.php");
    let env: Vec<(String, String)> = std::env::vars().collect();
    let added = reporter_env(dir, url, "test0token", &env).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let child = std::process::Command::new("php")
        .args(["-S", &format!("127.0.0.1:{port}"), &fixture.display().to_string()])
        .envs(added)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .expect("php runs");
    (child, port)
}

/// The page, once the server answers.
async fn page(port: u16) -> (u16, String) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Ok(response) = reqwest::get(format!("http://127.0.0.1:{port}/checkout?step=pay")).await {
            return (response.status().as_u16(), response.text().await.unwrap_or_default());
        }
        assert!(std::time::Instant::now() < deadline, "php -S never answered");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// The reporter in a real PHP: a pretend Laravel app makes its application and fires the
/// events a request fires; the report arrives at a listener of ours while the page still
/// answers as before. Then, with nothing listening, the page answers all the same.
#[tokio::test]
#[ignore = "needs php on the PATH; run with `cargo nextest run --run-ignored all real_php`"]
async fn real_php_reports_a_requests_queries_logs_jobs_dumps_and_http_calls() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(crate::hub::http::serve(listener, move |request: crate::hub::http::Request| {
        let sent = sent.clone();
        async move {
            let _ = sent.send((request.path.clone(), request.header("authorization").map(str::to_string), request.body.clone()));
            crate::hub::http::Response::empty(202)
        }
    }));
    let dir = temp_dir("real-php");
    let (mut app, app_port) = pretend_app(&dir, &format!("http://127.0.0.1:{port}/runtime"));

    let (status, text) = page(app_port).await;
    let (path, authorization, report) = tokio::time::timeout(std::time::Duration::from_secs(10), received.recv()).await.expect("a report arrives").unwrap();
    let _ = app.kill();

    assert_eq!(status, 422, "{text}");
    assert!(text.contains("app dumped {\"total\":1999}") && text.contains("the page answered"), "the app's own dumper still shows: {text}");
    assert_eq!((path.as_str(), authorization.as_deref()), ("/runtime", Some("Bearer test0token")));
    let context = RuntimeContext::default();
    let id = take(&context, "agent-1", &report).unwrap();
    let report = context.read("agent-1", &id).unwrap();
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
    let (mut app, app_port) = pretend_app(&temp_dir("real-php-nobody"), &format!("http://127.0.0.1:{closed}/runtime"));
    let started = std::time::Instant::now();
    let (status, text) = page(app_port).await;
    let _ = app.kill();
    assert_eq!(status, 422);
    assert!(text.contains("the page answered"), "{text}");
    assert!(started.elapsed() < std::time::Duration::from_secs(15));
    let _ = std::fs::remove_dir_all(&dir);
}

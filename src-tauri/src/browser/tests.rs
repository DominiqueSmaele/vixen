//! The browser for real: headless Chrome against a small local site. These tests download
//! the browser once (about 100 MB) into `~/Library/Caches/Vixen/test-browser`, so they're
//! ignored by `npm run check` and run with `npm run test:browser`.

use super::*;
use crate::hub::http::{self, Request, Response};

/// The browser the tests share, downloaded once.
pub(crate) fn real_browser() -> Arc<Browser> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = home.join("Library/Caches/Vixen/test-browser");
    Browser::new(dir, Arc::new(|_: &BrowserStatus| {}))
}

fn html(body: &str) -> Response {
    Response { status: 200, content_type: "text/html; charset=utf-8", body: body.as_bytes().to_vec(), headers: Vec::new() }
}

/// A shop's sign-up flow: a form, a welcome page that logs an error and asks for a missing
/// file, and a page that shows whether this browser is signed in.
pub(crate) async fn site() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(http::serve(listener, |request: Request| async move {
        match request.path.as_str() {
            "/" => html(
                "<title>Sign up</title><h1>Create your account</h1>
                 <form action=\"/welcome\"><label>Email <input name=\"email\"></label>
                 <select name=\"plan\" aria-label=\"Plan\"><option>Free</option><option>Pro</option></select>
                 <button>Sign up</button></form>",
            ),
            "/welcome" => html(&format!(
                "<title>Welcome</title><p>Welcome {} on {}</p>
                 <script>console.error('boom'); fetch('/missing.json');</script>",
                request.query("email").unwrap_or_default(),
                request.query("plan").unwrap_or_default()
            )),
            "/sign-in" => Response {
                status: 200,
                content_type: "text/html; charset=utf-8",
                body: b"<p>Signed in now</p>".to_vec(),
                headers: vec![("Set-Cookie".into(), "who=ada; Path=/".into())],
            },
            "/account" => html(if request.header("cookie").is_some_and(|cookie| cookie.contains("who=ada")) { "<p>Signed in as Ada</p>" } else { "<p>Signed out</p>" }),
            "/alert" => html("<script>alert('Saved!')</script><p>After the alert</p>"),
            "/app" => html(
                "<title>App</title><div id=\"root\"></div>
                 <script>setTimeout(() => { document.getElementById('root').innerHTML = '<h1>Built by script</h1><p>' + 'The cart holds three items. '.repeat(20) + '</p>'; }, 50);</script>",
            ),
            "/busy" => html(
                "<title>Busy</title><p id=\"count\">Clicked 0 times</p>
                 <button onclick=\"fetch('/never')\">Ask the server</button>
                 <button onclick=\"const p = document.getElementById('count'); p.textContent = 'Clicked ' + (parseInt(p.textContent.split(' ')[1]) + 1) + ' times'\">Count</button>",
            ),
            // A server that hangs, or a long poll: it never answers while the test runs.
            "/never" => {
                tokio::time::sleep(Duration::from_secs(600)).await;
                Response::text(200, "Too late")
            }
            _ => Response::text(404, "Not found"),
        }
    }));
    base
}

/// The ref the outline gives the first line that contains `text`.
fn reference(outline: &str, text: &str) -> String {
    let line = outline.lines().find(|line| line.contains(text)).unwrap_or_else(|| panic!("no {text} in:\n{outline}"));
    line.split("[ref=").nth(1).and_then(|rest| rest.split(']').next()).unwrap_or_else(|| panic!("no ref on {line}")).to_string()
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_fills_in_a_form_submits_it_and_reports_what_the_page_logged() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab("agent-1").await.unwrap();
    let outline = tab.open(&format!("{base}/")).await.unwrap();
    assert!(outline.starts_with("Page: Sign up"), "{outline}");
    assert!(outline.contains("heading \"Create your account\""), "{outline}");

    let typed = tab.type_text(&reference(&outline, "textbox \"Email\""), "ada@example.com", false).await.unwrap();
    assert!(typed.contains("textbox \"Email\"") && typed.contains(": ada@example.com"), "{typed}");
    let picked = tab.select(&reference(&outline, "combobox \"Plan\""), "Pro").await.unwrap();
    assert!(picked.contains("combobox \"Plan\"") && picked.contains(": Pro"), "{picked}");
    let missing = tab.select(&reference(&outline, "combobox \"Plan\""), "Gold").await.unwrap_err();
    assert!(missing.contains("Free, Pro"), "{missing}");

    let welcome = tab.click(&reference(&outline, "button \"Sign up\"")).await.unwrap();
    assert!(welcome.contains("Welcome ada@example.com on Pro"), "{welcome}");
    assert!(welcome.contains("logged 2 new errors"), "{welcome}");
    let console = tab.console();
    assert!(console.contains("[error] boom"), "{console}");
    assert!(console.contains("[http 404]") && console.contains("/missing.json"), "{console}");
    assert_eq!(tab.console(), "Nothing new in the console.");

    let stale = tab.click(&reference(&outline, "button \"Sign up\"")).await.unwrap_err();
    assert!(stale.contains("Take a new snapshot") || stale.contains("isn't visible"), "{stale}");
    browser.stop().await;
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_waits_for_a_request_that_never_answers_only_once() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab("agent-1").await.unwrap();
    let outline = tab.open(&format!("{base}/busy")).await.unwrap();

    let started = std::time::Instant::now();
    tab.click(&reference(&outline, "button \"Ask the server\"")).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(8), "the click waited {:?} for a request that never answers", started.elapsed());

    let started = std::time::Instant::now();
    let counted = tab.click(&reference(&outline, "button \"Count\"")).await.unwrap();
    assert!(counted.contains("Clicked 1 times"), "{counted}");
    assert!(started.elapsed() < Duration::from_secs(2), "a later click waited {:?} for the hung request", started.elapsed());
    browser.stop().await;
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_gives_each_agent_its_own_cookies() {
    let (browser, base) = (real_browser(), site().await);
    let first = browser.tab("agent-1").await.unwrap();
    first.open(&format!("{base}/sign-in")).await.unwrap();
    assert!(first.open(&format!("{base}/account")).await.unwrap().contains("Signed in as Ada"));
    let second = browser.tab("agent-2").await.unwrap();
    assert!(second.open(&format!("{base}/account")).await.unwrap().contains("Signed out"));

    assert!(browser.close_tab("agent-1").await);
    let again = browser.tab("agent-1").await.unwrap();
    assert!(again.open(&format!("{base}/account")).await.unwrap().contains("Signed out"), "a closed tab's cookies are gone");
    browser.stop().await;
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_accepts_dialogs_and_says_when_nothing_answers() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab("agent-1").await.unwrap();
    let outline = tab.open(&format!("{base}/alert")).await.unwrap();
    assert!(outline.contains("After the alert"), "{outline}");
    assert!(tab.console().contains("[dialog] alert “Saved!”"));

    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = closed.local_addr().unwrap();
    drop(closed);
    let error = tab.open(&format!("http://{address}/")).await.unwrap_err();
    assert!(error.contains("dev_server"), "{error}");
    browser.stop().await;
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_stops_with_its_helpers_and_starts_again_when_needed() {
    let (browser, base) = (real_browser(), site().await);
    browser.tab("agent-1").await.unwrap().open(&format!("{base}/")).await.unwrap();
    let pid = browser.running.lock().await.as_ref().map(|running| running.pid).unwrap();
    assert!(crate::process::alive(pid));
    browser.stop().await;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while crate::process::alive(pid) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!crate::process::alive(pid), "the browser is gone");
    let outline = browser.tab("agent-1").await.unwrap().open(&format!("{base}/")).await.unwrap();
    assert!(outline.contains("Create your account"));
    browser.stop().await;
}

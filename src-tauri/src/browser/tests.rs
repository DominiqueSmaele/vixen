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
            "/confirm" => html("<body style=\"margin:0\"><button style=\"width:200px;height:50px\" onclick=\"location.hash = confirm('Delete it?')\">Delete</button>"),
            "/links" => html("<body style=\"margin:0\"><a target=\"_blank\" style=\"display:block;height:50px\" href=\"/account\">Account</a>"),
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

/// Look at `tab` until `wanted` holds for what it shows.
async fn look_until(tab: &Page, what: &str, wanted: impl Fn(&pane::BrowserView) -> bool) -> pane::BrowserView {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut view = tab.look(0, 0).await.unwrap();
    while !wanted(&view) {
        let image = view.image.take();
        assert!(std::time::Instant::now() < deadline, "waited in vain for {what}: {view:?}");
        view = tab.look(view.version, view.frame).await.unwrap();
        view.image = view.image.or(image);
    }
    view
}

/// The width in pixels of a JPEG in base64.
fn pixels_wide(image: &str) -> u16 {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(image).unwrap();
    let mut at = 2;
    loop {
        let (marker, length) = (bytes[at + 1], u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
        if (0xc0..=0xc2).contains(&marker) {
            return u16::from_be_bytes([bytes[at + 7], bytes[at + 8]]);
        }
        at += 2 + usize::from(length);
    }
}

fn click_at(x: f64, y: f64) -> Vec<pane::PageInput> {
    let mouse = |action, buttons| pane::PageInput::Mouse { action, x, y, button: "left".into(), buttons, clicks: 1, modifiers: 0 };
    vec![mouse(pane::MouseAction::Move, 0), mouse(pane::MouseAction::Down, 1), mouse(pane::MouseAction::Up, 0)]
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_shows_the_user_a_page_they_can_click_type_in_and_pick_from() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab(&pane::owner("agent-1")).await.unwrap();
    tab.show();
    tab.resize(500, 600).await.unwrap();
    tab.go_to(&format!("{base}/")).await.unwrap();
    let view = look_until(&tab, "a sharp picture", |view| view.image.as_deref().is_some_and(|image| pixels_wide(image) == 1000)).await;
    assert_eq!((view.width.round(), view.height.round()), (500.0, 600.0));
    assert_eq!(view.url, format!("{base}/"));

    // A page that's still sends nothing more, or the pane would never rest.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let rested = tab.look(0, 0).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(tab.look(0, 0).await.unwrap().version, rested.version);

    let find = "(() => { const box = document.querySelector('input').getBoundingClientRect(); return [box.x + 5, box.y + 5]; })()";
    let place = tab.call("Runtime.evaluate", serde_json::json!({ "expression": find, "returnByValue": true })).await.unwrap();
    let (x, y) = (place["result"]["value"][0].as_f64().unwrap(), place["result"]["value"][1].as_f64().unwrap());
    tab.play(&click_at(x, y)).await.unwrap();
    tab.play(&[pane::PageInput::Text { text: "ada@example.com".into() }]).await.unwrap();
    let command =
        |name: &str| pane::PageInput::Key { down: true, key: "a".into(), code: "KeyA".into(), key_code: 65, text: String::new(), modifiers: 4, commands: vec![name.into()] };
    tab.play(&[command("selectAll")]).await.unwrap();
    assert_eq!(tab.selected().await.unwrap(), "ada@example.com");

    let field = tab.inspect(x, y).await.unwrap().unwrap();
    assert_eq!((field.label.as_str(), field.selector.as_str()), ("input", "input[name=\"email\"]"));
    assert_eq!((field.title.as_str(), field.html.as_str()), ("Sign up", "<input name=\"email\">"), "without what was typed");
    assert_eq!(tab.inspect(-5.0, -5.0).await.unwrap(), None);

    tab.delete_selected().await.unwrap();
    tab.play(&[command("selectAll")]).await.unwrap();
    assert_eq!(tab.selected().await.unwrap(), "", "cutting took it out");

    let enter = |down| pane::PageInput::Key { down, key: "Enter".into(), code: "Enter".into(), key_code: 13, text: "\r".into(), modifiers: 0, commands: Vec::new() };
    tab.play(&[enter(true), enter(false)]).await.unwrap();
    look_until(&tab, "the welcome page", |view| view.url.contains("/welcome?")).await;
    tab.step(pane::BrowserStep::Back).await.unwrap();
    look_until(&tab, "the first page again", |view| view.url == format!("{base}/")).await;
    browser.stop().await;
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_lets_the_user_answer_a_pages_dialogs_and_opens_new_windows_in_place() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab(&pane::owner("agent-1")).await.unwrap();
    tab.show();
    tab.resize(500, 600).await.unwrap();
    tab.go_to(&format!("{base}/confirm")).await.unwrap();
    look_until(&tab, "the page", |view| view.frame > 0 && !view.loading).await;
    let clicking = tokio::spawn({
        let tab = tab.clone();
        async move { tab.play(&click_at(20.0, 20.0)).await }
    });
    let asked = look_until(&tab, "the dialog", |view| view.dialog.is_some()).await;
    assert_eq!(asked.dialog.unwrap().message, "Delete it?");
    tab.answer_dialog(false, "").await.unwrap();
    clicking.await.unwrap().unwrap();
    look_until(&tab, "the answer to reach the page", |view| view.dialog.is_none() && view.url.ends_with("#false")).await;

    tab.go_to(&format!("{base}/links")).await.unwrap();
    look_until(&tab, "the link's page", |view| view.url.ends_with("/links") && !view.loading).await;
    tab.play(&click_at(20.0, 10.0)).await.unwrap();
    look_until(&tab, "the link to open here", |view| view.url == format!("{base}/account")).await;

    // The agent's own tab is another one, and still accepts dialogs by itself.
    let agents = browser.tab("agent-1").await.unwrap();
    let outline = agents.open(&format!("{base}/links")).await.unwrap();
    let outline = agents.click(&reference(&outline, "Account")).await.unwrap();
    assert!(outline.contains("opened a new window") && outline.contains("Signed out"), "{outline}");
    assert!(agents.open(&format!("{base}/alert")).await.unwrap().contains("After the alert"));
    assert!(tab.look(0, 0).await.unwrap().url.ends_with("/account"));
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

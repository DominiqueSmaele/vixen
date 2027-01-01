//! The browser for real: headless Chrome against a small local site. These tests download
//! the browser once (about 100 MB) into `~/Library/Caches/Vixen/test-browser`, so they're
//! ignored by `npm run check` and run with `npm run test:browser`.

use super::size::{Device, Size};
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
            // What the page is shown on, as its server and its scripts see it, and what a press does.
            "/screen" | "/zoomed" => html(&format!(
                "{}<title>Screen</title><body style=\"margin:0;height:3000px\"><p>Server saw {}</p><p id=\"is\"></p><p id=\"did\">Nothing yet</p>
                 <button style=\"position:absolute;left:250px;top:300px;width:100px;height:50px\">Press</button>
                 <script>const is = (query) => matchMedia(query).matches;
                 document.getElementById('is').textContent = [innerWidth, devicePixelRatio, is('(hover: hover)') ? 'pointer' : 'finger', navigator.userAgentData?.mobile, navigator.platform].join(' ');
                 const did = []; for (const kind of ['touchstart', 'click']) document.querySelector('button').addEventListener(kind, () => {{ did.push(kind); document.getElementById('did').textContent = 'Did ' + did.join(' '); }});</script>",
                if request.path == "/screen" { "<!doctype html><meta name=\"viewport\" content=\"width=device-width\">" } else { "<!doctype html>" },
                if request.header("user-agent").is_some_and(|agent| agent.contains("Android")) { "a mobile browser" } else { "a desktop browser" },
            )),
            "/menu" => html(
                "<title>Menu</title><style>#more { display: none } nav:hover #more { display: block }</style><body style=\"height:3000px\">
                 <nav style=\"margin-top:2000px\"><button>Products</button><div id=\"more\"><a href=\"/account\">Shoes</a></div></nav>
                 <button id=\"help\">Help</button><p id=\"tip\"></p>
                 <script>document.getElementById('help').addEventListener('pointerenter', () => setTimeout(() => { document.getElementById('tip').textContent = 'Call us any time'; }, 700));</script>",
            ),
            "/upload" => html(
                "<title>Upload</title><label>Photo <input type=\"file\"></label>
                 <label for=\"many\" style=\"display:block\">Add pictures</label><input id=\"many\" type=\"file\" multiple hidden>
                 <button onclick=\"document.getElementById('cv').click()\">Attach your CV</button><input id=\"cv\" type=\"file\" style=\"display:none\">
                 <button>Save</button><input type=\"file\" aria-label=\"Later\" disabled><p id=\"held\"></p>
                 <script>document.addEventListener('change', async (event) => {
                   const held = []; for (const file of event.target.files) held.push(file.name + ' (' + await file.text() + ')');
                   document.getElementById('held').textContent = 'Holds ' + held.join(' and ');
                 });</script>",
            ),
            // Nothing may run on this page but what the browser brings itself.
            "/strict" => Response {
                headers: vec![("Content-Security-Policy".into(), "default-src 'none'; style-src 'unsafe-inline'; img-src data:; sandbox".into())],
                ..html(
                    "<!doctype html><style>.only-read { position: absolute; width: 1px; height: 1px; overflow: hidden }</style>
                     <h1>Shop</h1><h3>Cart</h3><p id=\"pale\" style=\"color: oklch(0.8 0 0)\">Pale words</p>
                     <p style=\"color: oklch(0.2 0 0)\">Dark words</p><p class=\"only-read\" style=\"color: #eee\">Only read aloud</p>
                     <div style=\"position: relative; height: 40px\"><div style=\"position: absolute; inset: 0; background: #000\"></div>
                       <p style=\"position: relative; margin: 0; color: #fff\">White on a black panel beside it</p></div>
                     <div style=\"background: linear-gradient(#000, #333)\"><p style=\"color: #777\">On a gradient</p></div>
                     <button id=\"close\"><svg width=\"10\" height=\"10\"></svg></button><input name=\"email\"><input placeholder=\"City\"><label>Name <input></label>
                     <input type=\"file\"><img src=\"data:image/gif;base64,R0lGODlhAQABAAAAACw=\" width=\"20\" height=\"20\"><img alt=\"\" src=\"data:,\">",
                )
            },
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
    tab.resize(500, 600, Device::Desktop).await.unwrap();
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
    look_until(&tab, "the welcome page", |view| view.url.contains("/welcome?") && !view.loading).await;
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
    tab.resize(500, 600, Device::Desktop).await.unwrap();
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
async fn real_browser_hovers_to_open_a_menu_or_tooltip_and_the_menu_can_then_be_used() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab("agent-1").await.unwrap();
    let outline = tab.open(&format!("{base}/menu")).await.unwrap();
    assert!(!outline.contains("Shoes"), "{outline}");
    // Far down the page, so it has to be scrolled to first.
    let menu = tab.hover(&reference(&outline, "button \"Products\"")).await.unwrap();
    assert!(menu.contains("link \"Shoes\""), "{menu}");
    let tip = tab.hover(&reference(&menu, "button \"Help\"")).await.unwrap();
    assert!(tip.contains("Call us any time") && !tip.contains("Shoes"), "the menu closed and a slow tooltip shows: {tip}");
    let hidden = tab.hover(&reference(&menu, "link \"Shoes\"")).await.unwrap_err();
    assert!(hidden.contains("can't be hovered"), "{hidden}");

    let menu = tab.hover(&reference(&tip, "button \"Products\"")).await.unwrap();
    assert!(tab.click(&reference(&menu, "link \"Shoes\"")).await.unwrap().contains("Signed out"));
    browser.stop().await;
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_puts_files_in_a_field_also_when_a_button_or_label_hides_it() {
    let (browser, base) = (real_browser(), site().await);
    let root = std::env::temp_dir().join(format!("vixen-real-upload-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for (name, holds) in [("cat.txt", "a cat"), ("dog.txt", "a dog")] {
        std::fs::write(root.join(name), holds).unwrap();
    }
    let copies = |names: &[&str]| browser.copies(&root, names.iter().map(ToString::to_string).collect());
    let tab = browser.tab("agent-1").await.unwrap();
    let outline = tab.open(&format!("{base}/upload")).await.unwrap();
    let find = |text: &str| reference(&outline, text);
    // Neither the field nor its label is in the accessibility tree.
    let hidden = outline.lines().last().unwrap();
    assert!(hidden.starts_with("Hidden file fields, for browser_upload: \"Add pictures\" [ref=e") && hidden.contains(", \"cv\" [ref=e"), "{outline}");
    let label = reference(hidden, "Add pictures");

    // On a phone the button is tapped rather than clicked.
    for size in [Size::default(), Size::of(Device::Phone)] {
        tab.set_size(size).await.unwrap();
        for (field, names, held) in [
            (find("button \"Photo"), vec!["cat.txt"], "Holds cat.txt (a cat)"),
            (label.clone(), vec!["cat.txt", "dog.txt"], "Holds cat.txt (a cat) and dog.txt (a dog)"),
            (find("button \"Attach your CV\""), vec!["dog.txt"], "Holds dog.txt (a dog)"),
        ] {
            let after = tab.upload(&field, copies(&names).await.unwrap()).await.unwrap();
            assert!(after.contains(held), "no “{held}” in:\n{after}");
        }
    }
    for (field, names, problem) in [
        (find("button \"Photo"), vec!["cat.txt", "dog.txt"], "takes one file"),
        (find("button \"Attach your CV\""), vec!["cat.txt", "dog.txt"], "takes one file"),
        (find("button \"Save\""), vec!["cat.txt"], "asked for no file"),
        (find("button \"Later\""), vec!["cat.txt"], "is disabled"),
    ] {
        let error = tab.upload(&field, copies(&names).await.unwrap()).await.unwrap_err();
        assert!(error.contains(problem), "{error}");
    }

    // Two at once: neither gets the other's.
    let (first, second) = (copies(&["cat.txt"]).await.unwrap(), copies(&["dog.txt"]).await.unwrap());
    let (cv, pictures) = (find("button \"Attach your CV\""), label.clone());
    let (first, second) = tokio::join!(tab.upload(&cv, first), tab.upload(&pictures, second));
    first.and(second).unwrap();
    let names = "['cv', 'many'].map((id) => document.getElementById(id).files[0].name).join()";
    let held = tab.call("Runtime.evaluate", serde_json::json!({ "expression": names, "returnByValue": true })).await.unwrap();
    assert_eq!(held["result"]["value"], "cat.txt,dog.txt");

    let folder = browser.dir.join(format!(".uploads-{}", std::process::id()));
    assert!(std::fs::read_dir(&folder).unwrap().count() > 0, "kept while the page may read them");
    drop(tab);
    browser.stop().await;
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "gone with the tab");
    let _ = std::fs::remove_dir_all(&folder);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_finds_a_pages_accessibility_problems_even_where_no_script_may_run() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab("agent-1").await.unwrap();
    tab.open(&format!("{base}/strict")).await.unwrap();
    let said = tab.accessibility().await.unwrap();
    for part in [
        "“(no title)”: 9 problems.",
        "It has no title",
        "It doesn't say its language",
        "Buttons and links without a name (1).",
        "button#close",
        "Fields without a label (2).",
        "input name=email",
        "input type=file",
        "once someone types (1).",
        "Images without alt text (1).",
        "h3 “Cart” comes after an h1",
        "“Pale words”: #bd",
        "on #ffffff is 1.8",
        "input placeholder=City",
        "only a screenshot shows: e",
    ] {
        assert!(said.contains(part), "no “{part}” in:\n{said}");
    }
    for fine in ["Dark words", "Only read aloud", "White on a black panel"] {
        assert!(!said.contains(fine), "“{fine}” is no problem:\n{said}");
    }
    // Its refs work with the other tools.
    let line = said.lines().find(|line| line.contains("name=email")).unwrap();
    let field = line.trim_start_matches("- ").split(' ').next().unwrap();
    assert!(tab.type_text(field, "ada@example.com", false).await.unwrap().contains(": ada@example.com"));

    tab.set_size(Size::of(Device::Phone)).await.unwrap();
    assert!(tab.accessibility().await.unwrap().ends_with("Size: phone 390×844"));
    browser.stop().await;
}

/// The width in pixels of a screenshot of `tab`, and the size it says it's of.
async fn shot(tab: &Page, full_page: bool) -> (u16, String) {
    use base64::Engine as _;
    let (jpeg, size) = tab.screenshot(full_page).await.unwrap();
    (pixels_wide(&base64::engine::general_purpose::STANDARD.encode(jpeg)), size.to_string())
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_shows_pages_as_a_phone_and_a_tablet_do_until_told_otherwise() {
    let (browser, base) = (real_browser(), site().await);
    let screen = format!("{base}/screen");
    browser.set_size("agent-1", Size::of(Device::Phone)).await.unwrap();
    let tab = browser.tab("agent-1").await.unwrap();
    let outline = tab.open(&screen).await.unwrap();
    for part in ["Size: phone 390×844", "Server saw a mobile browser", "390 3 finger true Linux armv81"] {
        assert!(outline.contains(part), "no {part} in:\n{outline}");
    }
    let pressed = tab.click(&reference(&outline, "button \"Press\"")).await.unwrap();
    assert!(pressed.contains("Did touchstart click"), "{pressed}");
    assert_eq!(shot(&tab, false).await, (780, "phone 390×844".into()));
    assert_eq!(shot(&tab, true).await, (390, "phone 390×844".into()));

    // A page that isn't made for phones is zoomed out to fit, and is still pressed where it should be.
    let outline = tab.open(&format!("{base}/zoomed")).await.unwrap();
    assert!(outline.contains("980 3 finger"), "{outline}");
    let pressed = tab.click(&reference(&outline, "button \"Press\"")).await.unwrap();
    assert!(pressed.contains("Did touchstart click"), "{pressed}");
    assert_eq!(shot(&tab, false).await.0, 780);
    assert_eq!(shot(&tab, true).await.0, 390);

    // Closed for being idle, the tab comes back as it was.
    browser.tabs.lock().unwrap().clear();
    tab.close().await;
    let tab = browser.tab("agent-1").await.unwrap();
    assert!(tab.open(&screen).await.unwrap().contains("390 3 finger"));

    browser.set_size("agent-1", Size::of(Device::Tablet)).await.unwrap();
    let outline = tab.open(&screen).await.unwrap();
    assert!(outline.contains("820 2 finger false Linux armv81") && outline.contains("a mobile browser"), "{outline}");
    assert_eq!(shot(&tab, false).await, (820, "tablet 820×1180".into()));

    browser.set_size("agent-1", Size::default()).await.unwrap();
    let outline = tab.open(&screen).await.unwrap();
    assert!(outline.contains("1280 1 pointer") && outline.contains("MacIntel") && outline.contains("a desktop browser") && !outline.contains("Size:"), "{outline}");
    let pressed = tab.click(&reference(&outline, "button \"Press\"")).await.unwrap();
    assert!(pressed.contains("Did click"), "{pressed}");
    assert_eq!(shot(&tab, false).await, (1280, "desktop 1280×800".into()));

    // Closed on purpose, it starts over.
    browser.set_size("agent-1", Size::of(Device::Phone)).await.unwrap();
    browser.close_tab("agent-1").await;
    assert_eq!(browser.tab("agent-1").await.unwrap().size(), Size::default());
    browser.stop().await;
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_lets_the_user_tap_and_drag_a_page_shown_as_on_a_phone() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab(&pane::owner("agent-1")).await.unwrap();
    tab.show();
    tab.resize(390, 700, Device::Phone).await.unwrap();
    tab.go_to(&format!("{base}/zoomed")).await.unwrap();
    let view = look_until(&tab, "the page zoomed out", |view| !view.loading && view.zoom < 0.5 && view.image.as_deref().is_some_and(|image| pixels_wide(image) == 1170)).await;
    assert_eq!(view.width.round(), 390.0);

    // Places are in the page's own points, as the picture's zoom tells them.
    let button = tab.inspect(300.0, 325.0).await.unwrap().unwrap();
    assert_eq!((button.text.as_str(), button.x), ("Press", 250.0));
    tab.play(&click_at(300.0, 325.0)).await.unwrap();
    let script = |expression: &'static str| {
        let tab = tab.clone();
        async move { tab.call("Runtime.evaluate", serde_json::json!({ "expression": expression, "returnByValue": true })).await.unwrap()["result"]["value"].clone() }
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while script("document.getElementById('did').textContent").await != "Did touchstart click" {
        assert!(std::time::Instant::now() < deadline, "the tap never reached the button");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let finger = |action, y, buttons| pane::PageInput::Mouse { action, x: 200.0, y, button: "left".into(), buttons, clicks: 1, modifiers: 0 };
    tab.play(&[finger(pane::MouseAction::Down, 1200.0, 1)]).await.unwrap();
    for step in 1..12 {
        tab.play(&[finger(pane::MouseAction::Move, 1200.0 - 40.0 * f64::from(step), 1)]).await.unwrap();
    }
    tab.play(&[finger(pane::MouseAction::Up, 760.0, 0)]).await.unwrap();
    while script("scrollY > 100").await != true {
        assert!(std::time::Instant::now() < deadline, "dragging never scrolled the page");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    tab.go_to(&format!("{base}/confirm")).await.unwrap();
    look_until(&tab, "the page", |view| view.url.ends_with("/confirm") && !view.loading).await;
    let tapping = tokio::spawn({
        let tab = tab.clone();
        async move { tab.play(&click_at(20.0, 20.0)).await }
    });
    look_until(&tab, "the dialog a tap opened", |view| view.dialog.is_some()).await;
    tab.answer_dialog(true, "").await.unwrap();
    tapping.await.unwrap().unwrap();
    look_until(&tab, "the answer to reach the page", |view| view.dialog.is_none() && view.url.ends_with("#true")).await;
    browser.stop().await;
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_puts_a_click_in_its_place_while_a_sharp_picture_is_taken() {
    let (browser, base) = (real_browser(), site().await);
    let tab = browser.tab(&pane::owner("agent-1")).await.unwrap();
    let shown = tab.show();
    for device in [Device::Desktop, Device::Phone] {
        tab.resize(390, 700, device).await.unwrap();
        tab.open(&format!("{base}/screen")).await.unwrap();
        let listen = "window.places = []; document.querySelector('button').addEventListener(matchMedia('(hover: hover)').matches ? 'mousedown' : 'touchstart', (event) => places.push(Math.round((event.touches?.[0] ?? event).clientX)))";
        tab.call("Runtime.evaluate", serde_json::json!({ "expression": listen })).await.unwrap();
        for _ in 0..10 {
            let click = click_at(300.0, 325.0);
            let (picture, clicked) = tokio::join!(shown.still(), tab.play(&click));
            clicked.unwrap();
            assert_eq!(pixels_wide(&picture.unwrap()), if device == Device::Phone { 1170 } else { 780 });
        }
        let places = tab.call("Runtime.evaluate", serde_json::json!({ "expression": "places", "returnByValue": true })).await.unwrap();
        assert_eq!(places["result"]["value"], serde_json::json!(vec![300; 10]), "{device:?}");
    }

    // An agent can ask for a picture and a click at once too.
    let agents = browser.tab("agent-1").await.unwrap();
    agents.set_size(Size { device: Device::Phone, width: 390, height: 844 }).await.unwrap();
    for _ in 0..3 {
        let outline = agents.open(&format!("{base}/screen")).await.unwrap();
        let button = reference(&outline, "button \"Press\"");
        let (picture, pressed) = tokio::join!(agents.screenshot(false), agents.click(&button));
        assert!(picture.is_ok());
        let pressed = pressed.unwrap();
        assert!(pressed.contains("Did touchstart click"), "{pressed}");
    }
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

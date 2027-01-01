//! One agent's tab in the browser, with its own cookies and storage. It opens pages, acts
//! on elements by the refs the outline shows, and keeps what the page logged (console
//! messages, uncaught errors, failed requests) until the agent reads it.

use super::audit;
use super::cdp::{Connection, Event};
use super::pane::{Pane, SHARPNESS, close_opened};
use super::size::{Device, FINGERS, Size};
use super::snapshot;
use super::uploads::Copies;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// How long a page may take to load after it was opened or a click started a navigation.
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a click or key may keep the page busy before the outline is taken anyway.
const ACTION_TIMEOUT: Duration = Duration::from_secs(10);
/// How long nothing may be loading before the page counts as settled.
const QUIET: Duration = Duration::from_millis(300);
/// How long an action waits for the requests or navigation it started to show up.
const REACTION: Duration = Duration::from_millis(150);
/// The same for a tap: where a page can be zoomed, the click only comes once no second tap did.
const TAP_REACTION: Duration = Duration::from_millis(450);
/// How long a request may stay unanswered before Vixen stops waiting for it: a long poll or
/// a hung request would otherwise hold up every later open and click for the whole timeout.
const STUCK: Duration = Duration::from_secs(5);
/// How long a page may take to ask for files once its upload button is clicked.
const CHOOSER_TIMEOUT: Duration = Duration::from_secs(3);
/// The same for hovering: a tooltip commonly waits up to 700 milliseconds before it shows.
const HOVER_REACTION: Duration = Duration::from_millis(850);
/// JPEG quality of screenshots: sharp enough to read text, small enough for a model.
const SCREENSHOT_QUALITY: u8 = 80;
/// The most log lines kept between reads.
const MAX_LOG: usize = 200;
/// What the browser paints for each of the given colours, as red, green, blue and opacity.
const READ_COLORS: &str = "function(...colors) { const context = new OffscreenCanvas(1, 1).getContext('2d', { willReadFrequently: true }); return colors.map((color) => { context.clearRect(0, 0, 1, 1); context.fillStyle = color; context.fillRect(0, 0, 1, 1); const [red, green, blue, alpha] = context.getImageData(0, 0, 1, 1).data; return [red, green, blue, alpha / 255]; }); }";
/// The file fields a page doesn't show, each with what it's called: pages commonly put a button or
/// label of their own in its place, and the accessibility tree leaves them out.
const HIDDEN_FILE_FIELDS: &str = "[...document.querySelectorAll('input[type=file]:not(:disabled)')].map((field) => [field, (field.labels?.[0]?.innerText || field.getAttribute('aria-label') || field.name || field.id || '').trim().replace(/\\s+/g, ' ').slice(0, 80)]).filter(([field]) => !field.checkVisibility({ visibilityProperty: true }) || field.closest('[aria-hidden=true]'))";
/// The most of them the outline names.
const MAX_HIDDEN_FIELDS: usize = 5;
/// The keys `press` knows: name, DOM code, Windows key code, and the text it types.
const KEYS: &[(&str, &str, i64, &str)] = &[
    ("Enter", "Enter", 13, "\r"),
    ("Tab", "Tab", 9, ""),
    ("Escape", "Escape", 27, ""),
    ("Backspace", "Backspace", 8, ""),
    ("Delete", "Delete", 46, ""),
    ("Space", "Space", 32, " "),
    ("ArrowUp", "ArrowUp", 38, ""),
    ("ArrowDown", "ArrowDown", 40, ""),
    ("ArrowLeft", "ArrowLeft", 37, ""),
    ("ArrowRight", "ArrowRight", 39, ""),
    ("Home", "Home", 36, ""),
    ("End", "End", 35, ""),
    ("PageUp", "PageUp", 33, ""),
    ("PageDown", "PageDown", 34, ""),
];

/// What the page did, as its events report it.
struct Activity {
    log: VecDeque<String>,
    /// Lines that didn't fit since the last read.
    dropped: usize,
    /// Errors among the lines not read yet.
    unread_errors: usize,
    loads: u64,
    navigations: u64,
    loading: bool,
    /// Requests still waiting for an answer, by id.
    requests: HashMap<String, Request>,
    /// When the last request finished.
    quiet_since: Instant,
    /// The address of the window the page opened last, since the last action started.
    opened: Option<String>,
    /// What the page asked files for last, since the last upload started.
    chooser: Option<Chooser>,
}

/// A page asking for files.
#[derive(Clone, Copy)]
struct Chooser {
    /// The file field they're for; None when the page asked without one.
    field: Option<i64>,
    multiple: bool,
}

/// A request the page is waiting on.
struct Request {
    url: String,
    /// The document that sent it; a request a page left behind when it navigated never finishes.
    loader: String,
    started: Instant,
}

impl Activity {
    /// Whether a request the page still waits on started recently enough to wait for.
    fn waiting(&self) -> bool {
        self.requests.values().any(|request| request.started.elapsed() < STUCK)
    }

    fn note(&mut self, line: String, error: bool) {
        if self.log.len() >= MAX_LOG {
            self.log.pop_front();
            self.dropped += 1;
        }
        self.log.push_back(line);
        if error {
            self.unread_errors += 1;
        }
    }
}

pub struct Page {
    connection: Arc<Connection>,
    session: String,
    /// The tab's id, which is also its main frame's id.
    target: String,
    /// Its own cookies and storage, gone when it closes.
    context: String,
    activity: Arc<Mutex<Activity>>,
    changed: Arc<Notify>,
    last_used: Mutex<Instant>,
    /// What the user sees of it, when it's the tab of a browser pane rather than an agent's.
    pane: Arc<OnceLock<Arc<Pane>>>,
    /// Chrome's own user agent, for a desktop size.
    user_agent: String,
    /// The size pages show at. Changes only while `sizing` is held, once Chrome has all of it.
    size: Mutex<Size>,
    /// Held while the size changes, while a picture is taken and while the mouse or a finger does
    /// something: a picture is always of the size it says, and Chrome puts clicks in the wrong
    /// place during one. False while a change is halfway: one that failed or was given up leaves
    /// it so, and whoever takes it next puts `size` back in full first (see `in_size`).
    sizing: tokio::sync::Mutex<bool>,
    /// What its file fields hold, kept for as long as the page may read it. Held while a page is
    /// asked what it wants files for, so two uploads can't answer each other's question.
    uploads: tokio::sync::Mutex<Vec<Copies>>,
}

impl Page {
    /// A new tab in a context of its own, sized like a laptop's window.
    pub async fn create(connection: Arc<Connection>, user_agent: &str) -> Result<Arc<Self>, String> {
        let context = connection.call(None, "Target.createBrowserContext", json!({})).await?["browserContextId"].as_str().unwrap_or_default().to_string();
        let page = Self::open_in(connection.clone(), context.clone(), user_agent).await;
        if page.is_err() {
            // Its cookies and tab would stay in the browser until it stopped.
            let _ = connection.call(None, "Target.disposeBrowserContext", json!({ "browserContextId": context })).await;
        }
        page
    }

    /// A new tab in `context`, sized like a laptop's window.
    async fn open_in(connection: Arc<Connection>, context: String, user_agent: &str) -> Result<Arc<Self>, String> {
        let target =
            connection.call(None, "Target.createTarget", json!({ "url": "about:blank", "browserContextId": context })).await?["targetId"].as_str().unwrap_or_default().to_string();
        let session = connection.call(None, "Target.attachToTarget", json!({ "targetId": target, "flatten": true })).await?["sessionId"].as_str().unwrap_or_default().to_string();
        let page = Arc::new(Self {
            connection: connection.clone(),
            session: session.clone(),
            target,
            context,
            activity: Arc::new(Mutex::new(Activity {
                log: VecDeque::new(),
                dropped: 0,
                unread_errors: 0,
                loads: 0,
                navigations: 0,
                loading: false,
                requests: HashMap::new(),
                quiet_since: Instant::now(),
                opened: None,
                chooser: None,
            })),
            changed: Arc::new(Notify::new()),
            last_used: Mutex::new(Instant::now()),
            pane: Arc::new(OnceLock::new()),
            user_agent: user_agent.to_string(),
            size: Mutex::new(Size::default()),
            sizing: tokio::sync::Mutex::new(false),
            uploads: tokio::sync::Mutex::new(Vec::new()),
        });
        page.watch(connection.listen(&session));
        if let Err(error) = page.set_up().await {
            connection.forget(&session);
            return Err(error);
        }
        Ok(page)
    }

    async fn set_up(&self) -> Result<(), String> {
        for domain in ["Page.enable", "Runtime.enable", "Network.enable", "Log.enable"] {
            self.call(domain, json!({})).await?;
        }
        self.in_size().await.map(|_| ())
    }

    /// The size pages show at now.
    pub fn size(&self) -> Size {
        *self.size.lock().unwrap()
    }

    /// Show pages at `size` from now on. When Chrome refuses a part of it, the size stays as it was.
    pub async fn set_size(&self, size: Size) -> Result<(), String> {
        let mut settled = self.in_size().await?;
        let before = self.size();
        *settled = false;
        let resized = self.emulate(size, size.device != before.device).await;
        if resized.is_ok() {
            *self.size.lock().unwrap() = size;
            *settled = true;
            return Ok(());
        }
        drop(settled);
        // Best effort: if this fails too, the next use of the size tries again.
        let _ = self.in_size().await;
        resized
    }

    /// Hold the tab at its size, putting back one a change left halfway.
    async fn in_size(&self) -> Result<tokio::sync::MutexGuard<'_, bool>, String> {
        let mut settled = self.sizing.lock().await;
        if !*settled {
            self.emulate(self.size(), true).await?;
            *settled = true;
        }
        Ok(settled)
    }

    /// Have Chrome show pages at `size`; `all` of it, or only the window's sides.
    async fn emulate(&self, size: Size, all: bool) -> Result<(), String> {
        let (touch, pane) = (size.device.touch(), self.pane.get().is_some());
        // The user looks at a pane on a Retina screen.
        let density = if pane { size.device.density().max(SHARPNESS) } else { size.device.density() };
        self.call("Emulation.setDeviceMetricsOverride", json!({ "width": size.width, "height": size.height, "deviceScaleFactor": density, "mobile": touch })).await?;
        if let Some(pane) = self.pane.get() {
            pane.laid_out(size.width, density);
        }
        if all {
            self.call("Emulation.setTouchEmulationEnabled", touch_screen(size.device)).await?;
            if !self.user_agent.is_empty() {
                self.call("Network.setUserAgentOverride", size.device.user_agent(&self.user_agent)).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.connection.call(Some(&self.session), method, params).await
    }

    /// Make this the tab of a browser pane: from now on the user sees it and answers its dialogs.
    pub fn show(&self) -> Arc<Pane> {
        self.pane.get_or_init(|| Pane::new(self.connection.clone(), self.session.clone(), self.target.clone())).clone()
    }

    pub(super) fn pane(&self) -> Option<Arc<Pane>> {
        self.pane.get().cloned()
    }

    pub(super) fn target(&self) -> &str {
        &self.target
    }

    pub fn is_closed(&self) -> bool {
        self.connection.is_closed()
    }

    pub fn idle_for(&self) -> Duration {
        self.last_used.lock().unwrap().elapsed()
    }

    pub(super) fn touch(&self) {
        *self.last_used.lock().unwrap() = Instant::now();
    }

    /// Close the tab and forget its cookies.
    pub async fn close(&self) {
        self.connection.forget(&self.session);
        let _ = self.connection.call(None, "Target.disposeBrowserContext", json!({ "browserContextId": self.context })).await;
    }

    /// Keep track of what the page does, and accept the dialogs it opens so it never hangs on one,
    /// unless the user is there to answer them.
    fn watch(&self, mut events: tokio::sync::mpsc::UnboundedReceiver<Event>) {
        let (activity, changed, target) = (self.activity.clone(), self.changed.clone(), self.target.clone());
        let (connection, session, shown) = (self.connection.clone(), self.session.clone(), self.pane.clone());
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if let Some(pane) = shown.get() {
                    pane.note(&event);
                } else if event.method == "Page.javascriptDialogOpening" {
                    let (connection, session) = (connection.clone(), session.clone());
                    tokio::spawn(async move {
                        let _ = connection.call(Some(&session), "Page.handleJavaScriptDialog", json!({ "accept": true })).await;
                    });
                }
                record(&mut activity.lock().unwrap(), &target, &event);
                changed.notify_waiters();
            }
            // No more events: the tab closed, or the browser stopped.
            if let Some(pane) = shown.get() {
                pane.end();
            }
        });
    }

    fn counts(&self) -> (u64, u64) {
        let activity = self.activity.lock().unwrap();
        (activity.navigations, activity.loads)
    }

    /// `counts`, as an action starts: a window the page opened before isn't of its making.
    fn start_action(&self) -> (u64, u64) {
        self.activity.lock().unwrap().opened = None;
        self.counts()
    }

    /// Wait until a navigation that started after `before` has loaded and no recent request is
    /// in flight for a moment, or `limit` has passed.
    async fn settle(&self, before: (u64, u64), limit: Duration) {
        let started = Instant::now();
        loop {
            let notified = self.changed.notified();
            let settled = {
                let activity = self.activity.lock().unwrap();
                let navigating = activity.navigations > before.0 && (activity.loading || activity.loads == before.1);
                !navigating && !activity.waiting() && activity.quiet_since.elapsed() >= QUIET
            };
            if settled || started.elapsed() >= limit {
                return;
            }
            let _ = tokio::time::timeout(Duration::from_millis(100), notified).await;
        }
    }

    /// Open `url` and wait for it to load. Returns the outline.
    pub async fn open(&self, url: &str) -> Result<String, String> {
        self.load(url).await?;
        self.snapshot().await
    }

    /// Open `url` and wait for it to load.
    pub async fn load(&self, url: &str) -> Result<(), String> {
        self.touch();
        let before = self.counts();
        let answer = self.call("Page.navigate", json!({ "url": url })).await?;
        if let Some(error) = answer["errorText"].as_str().filter(|error| !error.is_empty()) {
            return Err(navigation_error(url, error));
        }
        self.settle(before, LOAD_TIMEOUT).await;
        Ok(())
    }

    /// The page as an outline, with refs on what can be acted on.
    pub async fn snapshot(&self) -> Result<String, String> {
        self.touch();
        let tree = self.call("Accessibility.getFullAXTree", json!({})).await?;
        let mut outline = snapshot::render(tree["nodes"].as_array().map(Vec::as_slice).unwrap_or_default());
        let size = self.size();
        if size != Size::default() {
            // Under the page's address, above what's on it.
            outline = outline.replacen("\n\n", &format!("\nSize: {size}\n\n"), 1);
        }
        outline.push_str(&self.hidden_file_fields().await);
        let errors = self.activity.lock().unwrap().unread_errors;
        if errors > 0 {
            outline.push_str(&format!(
                "\n\nThe page logged {errors} new {}; read {} with browser_console.",
                if errors == 1 { "error" } else { "errors" },
                if errors == 1 { "it" } else { "them" }
            ));
        }
        Ok(outline)
    }

    /// The line of the outline with refs for the page's hidden file fields; empty when it has none.
    async fn hidden_file_fields(&self) -> String {
        let evaluate =
            async |expression: String, by_value: bool| self.call("Runtime.evaluate", json!({ "expression": expression, "returnByValue": by_value })).await.unwrap_or_default();
        let names = evaluate(format!("({HIDDEN_FILE_FIELDS}).map(([, name]) => name)"), true).await;
        let mut fields = Vec::new();
        for (index, name) in names["result"]["value"].as_array().into_iter().flatten().take(MAX_HIDDEN_FIELDS).enumerate() {
            let field = evaluate(format!("({HIDDEN_FILE_FIELDS})[{index}]?.[0]"), false).await;
            let described = self.call("DOM.describeNode", json!({ "objectId": field["result"]["objectId"] })).await.unwrap_or_default();
            if let Some(id) = described["node"]["backendNodeId"].as_u64() {
                fields.push(format!("{} [ref=e{id}]", name.as_str().filter(|name| !name.is_empty()).map_or_else(|| "(no name)".into(), |name| format!("\"{name}\""))));
            }
        }
        if fields.is_empty() { String::new() } else { format!("\n\nHidden file fields, for browser_upload: {}", fields.join(", ")) }
    }

    /// Click the middle of the element, as a person would; on a touch screen that's a tap.
    pub async fn click(&self, reference: &str) -> Result<String, String> {
        self.touch();
        let (x, y) = self.place(reference, "clicked").await?;
        let before = self.start_action();
        self.click_at(x, y).await?;
        self.after_action(before).await
    }

    /// Rest the pointer on the middle of the element, where it stays until the next action moves it.
    pub async fn hover(&self, reference: &str) -> Result<String, String> {
        self.touch();
        let size = self.size();
        if size.device.touch() {
            return Err(format!("Your tab is {size}, which has no pointer to hover with. Click it, as a tap would, or pick desktop with browser_size."));
        }
        let (x, y) = self.place(reference, "hovered").await?;
        let before = self.start_action();
        let held = self.in_size().await?;
        self.call("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y })).await?;
        drop(held);
        tokio::time::sleep(HOVER_REACTION.saturating_sub(REACTION)).await;
        self.after_action(before).await
    }

    /// The middle of an element, scrolled into view; `done` says what can't be done to one that isn't visible.
    async fn place(&self, reference: &str, done: &str) -> Result<(f64, f64), String> {
        let node = node_id(reference)?;
        let hidden = || format!("{reference} isn't visible on the page, so it can't be {done}. Take a new snapshot; it may be hidden, covered or gone.");
        let _ = self.call("DOM.scrollIntoViewIfNeeded", json!({ "backendNodeId": node })).await;
        let quads = self
            .call("DOM.getContentQuads", json!({ "backendNodeId": node }))
            .await
            .map_err(|error| if error.contains("content quads") { hidden() } else { stale_or(reference, error) })?;
        middle(&quads["quads"]).ok_or_else(hidden)
    }

    async fn click_at(&self, x: f64, y: f64) -> Result<(), String> {
        let held = self.in_size().await?;
        if self.size().device.touch() {
            self.call("Input.dispatchTouchEvent", json!({ "type": "touchStart", "touchPoints": [{ "x": x, "y": y }] })).await?;
            self.call("Input.dispatchTouchEvent", json!({ "type": "touchEnd", "touchPoints": [] })).await?;
            drop(held);
            tokio::time::sleep(TAP_REACTION.saturating_sub(REACTION)).await;
            return Ok(());
        }
        let mouse = |kind: &str| json!({ "type": kind, "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1 });
        self.call("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y })).await?;
        self.call("Input.dispatchMouseEvent", mouse("mousePressed")).await?;
        self.call("Input.dispatchMouseEvent", mouse("mouseReleased")).await?;
        Ok(())
    }

    /// Replace what's in a field with `text`, and press Enter after it when `submit` is set.
    pub async fn type_text(&self, reference: &str, text: &str, submit: bool) -> Result<String, String> {
        self.touch();
        let node = node_id(reference)?;
        self.call("DOM.focus", json!({ "backendNodeId": node })).await.map_err(|error| stale_or(reference, error))?;
        let object = self.object(node).await.map_err(|error| stale_or(reference, error))?;
        // Select what's there, so typing replaces it.
        let select_all = "function() { if (typeof this.select === 'function' && this.tagName !== 'SELECT') { this.select(); } else if (this.isContentEditable) { const range = document.createRange(); range.selectNodeContents(this); const selection = getSelection(); selection.removeAllRanges(); selection.addRange(range); } }";
        self.call("Runtime.callFunctionOn", json!({ "objectId": object, "functionDeclaration": select_all })).await?;
        let before = self.start_action();
        if text.is_empty() {
            self.key("Backspace").await?;
        } else {
            self.call("Input.insertText", json!({ "text": text })).await?;
        }
        if submit {
            self.key("Enter").await?;
        }
        self.after_action(before).await
    }

    /// Pick an option of a select box by its label or value.
    pub async fn select(&self, reference: &str, option: &str) -> Result<String, String> {
        self.touch();
        let object = self.object(node_id(reference)?).await.map_err(|error| stale_or(reference, error))?;
        let pick = "function(wanted) { if (this.tagName !== 'SELECT') return 'not a select'; const options = [...this.options]; const option = options.find((o) => o.label === wanted || o.value === wanted || o.text.trim() === wanted); if (!option) return 'no option: ' + options.map((o) => o.label).join(', '); this.value = option.value; this.dispatchEvent(new Event('input', { bubbles: true })); this.dispatchEvent(new Event('change', { bubbles: true })); return ''; }";
        let before = self.start_action();
        let answer =
            self.call("Runtime.callFunctionOn", json!({ "objectId": object, "functionDeclaration": pick, "arguments": [{ "value": option }], "returnByValue": true })).await?;
        match answer["result"]["value"].as_str().unwrap_or_default() {
            "" => self.after_action(before).await,
            "not a select" => Err(format!("{reference} isn't a select box. Click it, then click the option instead.")),
            other => Err(format!("{reference} has no option “{option}”. Its options: {}.", other.trim_start_matches("no option: "))),
        }
    }

    /// Put files in a file field, or in the one that clicking the element asks files for: most
    /// pages hide the field itself behind a button or label of their own.
    pub async fn upload(&self, reference: &str, copies: Copies) -> Result<String, String> {
        self.touch();
        let node = node_id(reference)?;
        let described = self.call("DOM.describeNode", json!({ "backendNodeId": node })).await.map_err(|error| stale_or(reference, error))?;
        let mut uploads = self.uploads.lock().await;
        let before = self.start_action();
        let chooser = match file_field(&described["node"]) {
            Some((_, true)) => return Err(format!("{reference} is disabled, so it takes no files yet.")),
            Some((multiple, false)) => Chooser { field: Some(node), multiple },
            None => self.ask_for_files(reference).await?,
        };
        if copies.files.len() > 1 && !chooser.multiple {
            return Err(format!("{reference} takes one file. Upload the one it's for."));
        }
        let field = chooser.field.ok_or_else(|| format!("{reference} asks for files in a way Vixen can't answer: without a file field."))?;
        let files = json!(copies.files);
        // Kept before Chrome hears of them: given up halfway, the page may hold them all the same.
        uploads.push(copies);
        self.call("DOM.setFileInputFiles", json!({ "files": files, "backendNodeId": field })).await.map_err(|error| stale_or(reference, error))?;
        drop(uploads);
        self.after_action(before).await
    }

    /// Click the element and wait for the page to ask for files.
    async fn ask_for_files(&self, reference: &str) -> Result<Chooser, String> {
        // Left on from here: without it, Chrome only drops the question.
        self.call("Page.setInterceptFileChooserDialog", json!({ "enabled": true })).await?;
        let (x, y) = self.place(reference, "clicked").await?;
        self.activity.lock().unwrap().chooser = None;
        self.click_at(x, y).await?;
        let started = Instant::now();
        loop {
            let notified = self.changed.notified();
            if let Some(chooser) = self.activity.lock().unwrap().chooser.take() {
                return Ok(chooser);
            }
            if started.elapsed() >= CHOOSER_TIMEOUT {
                return Err(format!("{reference} was clicked, but the page asked for no file. Take a new snapshot, and use the ref of its file field or upload button."));
            }
            let _ = tokio::time::timeout(Duration::from_millis(100), notified).await;
        }
    }

    /// Press a key on whatever has focus.
    pub async fn press(&self, key: &str) -> Result<String, String> {
        self.touch();
        let before = self.start_action();
        self.key(key).await?;
        self.after_action(before).await
    }

    async fn key(&self, name: &str) -> Result<(), String> {
        let wanted = name.trim();
        let (key, code, key_code, text) = KEYS.iter().find(|(key, ..)| key.eq_ignore_ascii_case(wanted)).copied().ok_or_else(|| {
            format!("Vixen can't press “{wanted}”. It can press {}. Type text with browser_type.", KEYS.iter().map(|(key, ..)| *key).collect::<Vec<_>>().join(", "))
        })?;
        let key = if key == "Space" { " " } else { key };
        let down = if text.is_empty() {
            json!({ "type": "rawKeyDown", "key": key, "code": code, "windowsVirtualKeyCode": key_code })
        } else {
            json!({ "type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": key_code, "text": text, "unmodifiedText": text })
        };
        self.call("Input.dispatchKeyEvent", down).await?;
        self.call("Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": key_code })).await?;
        Ok(())
    }

    /// Give what the action started a moment to show up, wait for it, then show the page.
    async fn after_action(&self, before: (u64, u64)) -> Result<String, String> {
        tokio::time::sleep(REACTION).await;
        let opened = self.activity.lock().unwrap().opened.take();
        if let Some(url) = opened {
            // The agent has one tab: a new window opens in it, or nothing would seem to happen.
            close_opened(&self.connection, &self.target).await;
            if url.starts_with("http://") || url.starts_with("https://") {
                self.load(&url).await?;
                return Ok(format!("It opened a new window, which is shown in this tab instead.\n\n{}", self.snapshot().await?));
            }
        }
        let navigated = self.counts().0 > before.0;
        self.settle(before, if navigated { LOAD_TIMEOUT } else { ACTION_TIMEOUT }).await;
        self.snapshot().await
    }

    /// The page's common accessibility problems, each with a ref and how to fix it.
    pub async fn accessibility(&self) -> Result<String, String> {
        self.touch();
        let tree = self.call("Accessibility.getFullAXTree", json!({})).await?;
        let snapshot = self.call("DOMSnapshot.captureSnapshot", json!({ "computedStyles": audit::STYLES, "includePaintOrder": true })).await?;
        let unknown = audit::unknown_colors(&snapshot);
        let mut colors = HashMap::new();
        if !unknown.is_empty() {
            // Where the page's own scripts can't be, and its security policy doesn't reach.
            let arguments: Vec<Value> = unknown.iter().map(|color| json!({ "value": color })).collect();
            let params = json!({ "functionDeclaration": READ_COLORS, "executionContextId": self.own_world().await?, "arguments": arguments, "returnByValue": true });
            let painted = self.call("Runtime.callFunctionOn", params).await?;
            let painted: Vec<audit::Color> = serde_json::from_value(painted["result"]["value"].clone()).unwrap_or_default();
            colors.extend(unknown.into_iter().zip(painted));
        }
        let report = audit::report(tree["nodes"].as_array().map(Vec::as_slice).unwrap_or_default(), &snapshot, &colors);
        let size = self.size();
        Ok(if size == Size::default() { report } else { format!("{report}\n\nSize: {size}") })
    }

    /// The page's HTML as it is now, after its scripts ran.
    pub async fn html(&self) -> Result<String, String> {
        self.touch();
        let answer = self.call("Runtime.evaluate", json!({ "expression": "document.documentElement.outerHTML", "returnByValue": true })).await?;
        Ok(answer["result"]["value"].as_str().unwrap_or_default().to_string())
    }

    /// What the window shows, as a JPEG, and the size it was taken at; with `full_page`, the
    /// whole page however tall.
    pub async fn screenshot(&self, full_page: bool) -> Result<(Vec<u8>, Size), String> {
        use base64::Engine as _;
        self.touch();
        let _held = self.in_size().await?;
        let size = self.size();
        let mut params = json!({ "format": "jpeg", "quality": SCREENSHOT_QUALITY, "captureBeyondViewport": full_page });
        if size.device.touch() {
            params["clip"] = clip(&self.call("Page.getLayoutMetrics", json!({})).await?, size.device, full_page);
        }
        let answer = self.call("Page.captureScreenshot", params).await?;
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(answer["data"].as_str().unwrap_or_default())
            .map_err(|_| "The browser sent a screenshot Vixen couldn't read. Try again.".to_string())?;
        Ok((jpeg, size))
    }

    async fn object(&self, node: i64) -> Result<String, String> {
        let answer = self.call("DOM.resolveNode", json!({ "backendNodeId": node })).await?;
        answer["object"]["objectId"].as_str().map(str::to_string).ok_or_else(|| "The browser couldn't find that element.".to_string())
    }

    /// What the page logged since the last read: console messages, uncaught errors, failed requests.
    pub fn console(&self) -> String {
        self.touch();
        let mut activity = self.activity.lock().unwrap();
        let dropped = std::mem::take(&mut activity.dropped);
        activity.unread_errors = 0;
        let lines: Vec<String> = activity.log.drain(..).collect();
        if lines.is_empty() {
            return "Nothing new in the console.".into();
        }
        let mut out = String::new();
        if dropped > 0 {
            out.push_str(&format!("({dropped} older lines didn't fit and are gone.)\n"));
        }
        out.push_str(&lines.join("\n"));
        out
    }
}

/// Update what the page did from one of its events.
fn record(activity: &mut Activity, main_frame: &str, event: &Event) {
    let params = &event.params;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    match event.method.as_str() {
        "Page.frameStartedLoading" if params["frameId"] == main_frame => {
            activity.loading = true;
            activity.navigations += 1;
        }
        "Page.frameStoppedLoading" if params["frameId"] == main_frame => activity.loading = false,
        // A new document: what the old one was still loading is never answered.
        "Page.frameNavigated" if params["frame"]["id"] == main_frame => {
            let loader = text(&params["frame"]["loaderId"]);
            activity.requests.retain(|_, request| request.loader == loader);
        }
        "Page.loadEventFired" => activity.loads += 1,
        "Page.windowOpen" => activity.opened = Some(text(&params["url"])),
        "Page.fileChooserOpened" => activity.chooser = Some(Chooser { field: params["backendNodeId"].as_i64(), multiple: params["mode"] == "selectMultiple" }),
        "Network.requestWillBeSent" => {
            // These stay open on purpose; waiting for them would never end.
            if !matches!(params["type"].as_str(), Some("EventSource" | "WebSocket" | "Ping")) {
                let request = Request { url: text(&params["request"]["url"]), loader: text(&params["loaderId"]), started: Instant::now() };
                activity.requests.insert(text(&params["requestId"]), request);
            }
        }
        "Network.loadingFinished" => finish_request(activity, &text(&params["requestId"])),
        "Network.loadingFailed" => {
            let url = activity.requests.get(&text(&params["requestId"])).map(|request| request.url.clone()).unwrap_or_default();
            finish_request(activity, &text(&params["requestId"]));
            if !params["canceled"].as_bool().unwrap_or(false) && !url.is_empty() {
                activity.note(format!("[request failed] {url}: {}", text(&params["errorText"])), true);
            }
        }
        "Network.responseReceived" => {
            // Answered is enough: a body the page never reads never finishes loading.
            finish_request(activity, &text(&params["requestId"]));
            let status = params["response"]["status"].as_u64().unwrap_or(0);
            if status >= 400 {
                activity.note(format!("[http {status}] {}", text(&params["response"]["url"])), true);
            }
        }
        "Runtime.consoleAPICalled" => {
            let kind = params["type"].as_str().unwrap_or("log");
            let words: Vec<String> = params["args"].as_array().into_iter().flatten().map(remote_value).collect();
            activity.note(format!("[{kind}] {}", words.join(" ")), matches!(kind, "error" | "assert"));
        }
        "Runtime.exceptionThrown" => {
            let details = &params["exceptionDetails"];
            let message = details["exception"]["description"].as_str().or_else(|| details["text"].as_str()).unwrap_or("Uncaught error");
            activity.note(format!("[uncaught] {message}"), true);
        }
        // Network problems already arrive above; the rest (security, CSP, deprecations) only shows here.
        "Log.entryAdded" if params["entry"]["source"] != "network" => {
            let level = params["entry"]["level"].as_str().unwrap_or("info");
            if matches!(level, "error" | "warning") {
                activity.note(format!("[{level}] {}", text(&params["entry"]["text"])), level == "error");
            }
        }
        "Page.javascriptDialogOpening" => {
            activity.note(format!("[dialog] {} “{}”: Vixen accepted it.", text(&params["type"]), text(&params["message"])), false);
        }
        _ => {}
    }
}

fn finish_request(activity: &mut Activity, id: &str) {
    if activity.requests.remove(id).is_some() {
        activity.quiet_since = Instant::now();
    }
}

/// A console argument as it would print: strings bare, objects by their description.
fn remote_value(object: &Value) -> String {
    match &object["value"] {
        Value::String(text) => text.clone(),
        Value::Null => object["description"].as_str().or_else(|| object["type"].as_str()).unwrap_or_default().to_string(),
        other => other.to_string(),
    }
}

fn node_id(reference: &str) -> Result<i64, String> {
    snapshot::parse_ref(reference).ok_or_else(|| format!("“{reference}” isn't a ref. Use one the snapshot shows, such as e12."))
}

/// Chrome's answer for an element that no longer exists, said so the agent knows what to do.
fn stale_or(reference: &str, error: String) -> String {
    if error.contains("No node") || error.contains("Could not find node") || error.contains("not found") {
        format!("{reference} is no longer on the page. Take a new snapshot and use a ref from it.")
    } else {
        error
    }
}

/// For a file field, as `DOM.describeNode` tells of it: whether it takes several files, and
/// whether it's disabled. None for any other element.
fn file_field(node: &Value) -> Option<(bool, bool)> {
    let attributes: Vec<&str> = node["attributes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let value = |name: &str| attributes.chunks(2).find(|pair| pair[0].eq_ignore_ascii_case(name)).map(|pair| pair.get(1).copied().unwrap_or_default());
    let is_field = node["nodeName"] == "INPUT" && value("type").is_some_and(|kind| kind.eq_ignore_ascii_case("file"));
    is_field.then(|| (value("multiple").is_some(), value("disabled").is_some()))
}

/// What `Emulation.setTouchEmulationEnabled` takes for `device`.
fn touch_screen(device: Device) -> Value {
    if device.touch() { json!({ "enabled": true, "maxTouchPoints": FINGERS }) } else { json!({ "enabled": false }) }
}

/// The part of the page a picture on a touch screen shows, and how much smaller than on the
/// screen itself: `Page.captureScreenshot`'s `clip`, from `Page.getLayoutMetrics`. A page made for
/// wider screens is zoomed out to fit, so its points are smaller than the screen's.
fn clip(metrics: &Value, device: Device, full_page: bool) -> Value {
    let (window, page) = (&metrics["cssVisualViewport"], &metrics["cssContentSize"]);
    let zoom = window["scale"].as_f64().filter(|zoom| *zoom > 0.0).unwrap_or(1.0);
    let scale = f64::from(device.picture_density(full_page)) * zoom / f64::from(device.density());
    if full_page {
        json!({ "x": 0, "y": 0, "width": page["width"], "height": page["height"], "scale": scale })
    } else {
        json!({ "x": window["pageX"], "y": window["pageY"], "width": window["clientWidth"], "height": window["clientHeight"], "scale": scale })
    }
}

/// The middle of the first box with an area.
fn middle(quads: &Value) -> Option<(f64, f64)> {
    quads.as_array()?.iter().filter_map(Value::as_array).find_map(|quad| {
        let points: Vec<f64> = quad.iter().filter_map(Value::as_f64).collect();
        if points.len() != 8 {
            return None;
        }
        let xs = [points[0], points[2], points[4], points[6]];
        let ys = [points[1], points[3], points[5], points[7]];
        let width = xs.iter().copied().fold(f64::MIN, f64::max) - xs.iter().copied().fold(f64::MAX, f64::min);
        let height = ys.iter().copied().fold(f64::MIN, f64::max) - ys.iter().copied().fold(f64::MAX, f64::min);
        (width > 0.5 && height > 0.5).then(|| (xs.iter().sum::<f64>() / 4.0, ys.iter().sum::<f64>() / 4.0))
    })
}

/// Chrome's network error, said so the agent knows what to do.
fn navigation_error(url: &str, error: &str) -> String {
    match error {
        "net::ERR_CONNECTION_REFUSED" => format!("Nothing answers at {url}. If it's this worktree's app, start it with dev_server first."),
        "net::ERR_NAME_NOT_RESOLVED" => format!("{url}'s host name doesn't exist. Check the address."),
        "net::ERR_INTERNET_DISCONNECTED" => "This Mac isn't connected to the internet.".into(),
        "net::ERR_ABORTED" => format!("Opening {url} stopped before it finished; it may be a download, which the browser doesn't save."),
        _ => format!("Couldn't open {url}: {error}."),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A browser that answers every command, fails the method `failing` (or a command that holds
    /// that text), and notes each one it was sent.
    pub(in crate::browser) fn fake_browser(failing: &'static str) -> (Arc<Connection>, Arc<Mutex<Vec<Value>>>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (our_reader, our_writer) = tokio::io::split(ours);
        let (their_reader, mut their_writer) = tokio::io::split(theirs);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let noted = sent.clone();
        tokio::spawn(async move {
            let mut commands = BufReader::new(their_reader);
            loop {
                let mut message = Vec::new();
                if commands.read_until(0, &mut message).await.unwrap_or(0) == 0 {
                    return;
                }
                message.pop();
                let command: Value = serde_json::from_slice(&message).unwrap();
                noted.lock().unwrap().push(command.clone());
                let fails = command["method"] == failing || (failing.contains('"') && command.to_string().contains(failing));
                let answer = if fails {
                    json!({ "id": command["id"], "error": { "message": "Not now" } })
                } else {
                    json!({ "id": command["id"], "result": { "browserContextId": "context-1", "targetId": "tab-1", "sessionId": "session-1" } })
                };
                let mut bytes = serde_json::to_vec(&answer).unwrap();
                bytes.push(0);
                their_writer.write_all(&bytes).await.unwrap();
            }
        });
        (Connection::start(our_reader, our_writer), sent)
    }

    #[tokio::test]
    async fn a_tab_that_fails_to_open_gives_back_its_cookies_and_storage() {
        for failing in ["Target.createTarget", "Network.enable"] {
            let (connection, sent) = fake_browser(failing);
            let error = Page::create(connection, "").await.err();
            assert_eq!(error.as_deref(), Some("Not now"));
            let last = sent.lock().unwrap().last().cloned().unwrap();
            assert_eq!((last["method"].as_str(), last["params"]["browserContextId"].as_str()), (Some("Target.disposeBrowserContext"), Some("context-1")), "{failing}");
        }
    }

    const PHONE: Size = Size::of(Device::Phone);

    /// The value of `key` the browser was last sent with `method`.
    fn last_sent(sent: &Mutex<Vec<Value>>, method: &str, key: &str) -> Value {
        sent.lock().unwrap().iter().rev().find(|command| command["method"] == method).map(|command| command["params"][key].clone()).unwrap_or_default()
    }

    #[tokio::test]
    async fn a_phone_gets_touch_and_a_mobile_browser_and_going_back_takes_them_away() {
        let (connection, sent) = fake_browser("");
        let page = Page::create(connection, "Mozilla/5.0 (Macintosh) Chrome/159.0.1.2 Safari/537.36").await.unwrap();
        let now = |sent: &Mutex<Vec<Value>>| {
            let metrics = |key| last_sent(sent, "Emulation.setDeviceMetricsOverride", key);
            let agent = last_sent(sent, "Network.setUserAgentOverride", "userAgent").as_str().unwrap_or_default().contains("Android");
            (metrics("width"), metrics("deviceScaleFactor"), metrics("mobile"), last_sent(sent, "Emulation.setTouchEmulationEnabled", "enabled"), agent)
        };
        let desktop = (json!(1280), json!(1), json!(false), json!(false), false);
        assert_eq!(now(&sent), desktop);
        page.set_size(PHONE).await.unwrap();
        assert_eq!(now(&sent), (json!(390), json!(3), json!(true), json!(true), true));
        page.set_size(Size::default()).await.unwrap();
        assert_eq!(now(&sent), desktop);
    }

    #[tokio::test]
    async fn hovering_is_refused_where_there_is_no_pointer() {
        let (connection, sent) = fake_browser("");
        let page = Page::create(connection, "").await.unwrap();
        page.set_size(PHONE).await.unwrap();
        let error = page.hover("e1").await.unwrap_err();
        assert!(error.contains("phone 390×844") && error.contains("browser_size"), "{error}");
        assert!(!sent.lock().unwrap().iter().any(|command| command["method"] == "Input.dispatchMouseEvent"));
    }

    #[tokio::test]
    async fn a_size_change_that_fails_or_is_given_up_halfway_leaves_the_size_it_had() {
        let (connection, sent) = fake_browser("");
        let page = Page::create(connection, "").await.unwrap();
        // Given up as soon as Chrome has the phone's sides, but not its touch screen.
        {
            let change = page.set_size(PHONE);
            tokio::pin!(change);
            while last_sent(&sent, "Emulation.setDeviceMetricsOverride", "width") != 390 {
                let pending = std::future::poll_fn(|context| std::task::Poll::Ready(change.as_mut().poll(context).is_pending())).await;
                assert!(pending, "the change finished too soon");
                tokio::task::yield_now().await;
            }
        }
        assert_eq!(page.size(), Size::default());
        let (_, shown_at) = page.screenshot(false).await.unwrap();
        assert_eq!(shown_at, Size::default());
        assert_eq!(last_sent(&sent, "Emulation.setDeviceMetricsOverride", "width"), 1280, "put back before the picture");
        assert_eq!(last_sent(&sent, "Emulation.setTouchEmulationEnabled", "enabled"), false);

        // Chrome refuses the touch screen of a phone.
        let (connection, sent) = fake_browser(r#""enabled":true"#);
        let page = Page::create(connection, "").await.unwrap();
        assert_eq!(page.set_size(PHONE).await.unwrap_err(), "Not now");
        assert_eq!(page.size(), Size::default());
        assert_eq!(last_sent(&sent, "Emulation.setDeviceMetricsOverride", "width"), 1280);
    }

    #[tokio::test]
    async fn pictures_taken_while_the_size_changes_are_each_of_the_size_they_say() {
        let (connection, sent) = fake_browser("");
        let page = Page::create(connection, "").await.unwrap();
        sent.lock().unwrap().clear();
        let (phone, first, desktop, second) = tokio::join!(page.set_size(PHONE), page.screenshot(false), page.set_size(Size::default()), page.screenshot(false));
        phone.and(desktop).unwrap();
        let said: Vec<u32> = [first, second].into_iter().map(|taken| taken.unwrap().1.width).collect();
        let mut width = 0;
        let mut taken = Vec::new();
        for command in sent.lock().unwrap().iter() {
            match command["method"].as_str() {
                Some("Emulation.setDeviceMetricsOverride") => width = command["params"]["width"].as_u64().and_then(|width| u32::try_from(width).ok()).unwrap(),
                Some("Page.captureScreenshot") => taken.push(width),
                _ => {}
            }
        }
        assert_eq!(said, taken);
    }

    #[test]
    fn a_phones_picture_is_as_wide_as_its_screen_however_far_the_page_is_zoomed_out() {
        let metrics = json!({
            "cssVisualViewport": { "pageX": 0, "pageY": 300, "clientWidth": 980, "clientHeight": 2120, "scale": 0.398 },
            "cssContentSize": { "x": 0, "y": 0, "width": 980, "height": 5000 },
        });
        // Chrome multiplies by the screen's own 3 pixels per point.
        let pixels = |clip: &Value| (clip["width"].as_f64().unwrap() * clip["scale"].as_f64().unwrap() * 3.0).round();
        let window = clip(&metrics, Device::Phone, false);
        assert_eq!((pixels(&window), &window["y"]), (780.0, &json!(300)));
        let whole = clip(&metrics, Device::Phone, true);
        assert_eq!((pixels(&whole), &whole["y"], &whole["height"]), (390.0, &json!(0), &json!(5000)));
    }

    fn activity() -> Activity {
        Activity {
            log: VecDeque::new(),
            dropped: 0,
            unread_errors: 0,
            loads: 0,
            navigations: 0,
            loading: false,
            requests: HashMap::new(),
            quiet_since: Instant::now(),
            opened: None,
            chooser: None,
        }
    }

    fn event(method: &str, params: Value) -> Event {
        Event { method: method.into(), params }
    }

    #[test]
    fn the_console_keeps_errors_failed_requests_and_dialogs_but_not_open_streams() {
        let mut seen = activity();
        let events = [
            event("Runtime.consoleAPICalled", json!({"type": "log", "args": [{"type": "string", "value": "hello"}, {"type": "number", "value": 3}]})),
            event("Runtime.consoleAPICalled", json!({"type": "error", "args": [{"type": "object", "description": "TypeError: x is undefined"}]})),
            event("Runtime.exceptionThrown", json!({"exceptionDetails": {"text": "Uncaught", "exception": {"description": "ReferenceError: foo is not defined"}}})),
            event("Network.requestWillBeSent", json!({"requestId": "1", "request": {"url": "http://localhost:8000/api/users"}, "type": "Fetch"})),
            event("Network.responseReceived", json!({"requestId": "1", "response": {"status": 500, "url": "http://localhost:8000/api/users"}})),
            event("Network.requestWillBeSent", json!({"requestId": "2", "request": {"url": "http://localhost:8000/missing.js"}, "type": "Script"})),
            event("Network.loadingFailed", json!({"requestId": "2", "errorText": "net::ERR_CONNECTION_RESET"})),
            event("Network.requestWillBeSent", json!({"requestId": "3", "request": {"url": "http://localhost:8000/events"}, "type": "EventSource"})),
            event("Log.entryAdded", json!({"entry": {"source": "network", "level": "error", "text": "Failed to load resource"}})),
            event("Log.entryAdded", json!({"entry": {"source": "security", "level": "error", "text": "Refused to load the script"}})),
            event("Page.javascriptDialogOpening", json!({"type": "confirm", "message": "Delete it?"})),
        ];
        for event in &events {
            record(&mut seen, "main", event);
        }
        assert!(seen.requests.is_empty(), "answered requests and streams that stay open aren't waited for");
        assert_eq!(seen.unread_errors, 5);
        assert_eq!(
            seen.log.iter().cloned().collect::<Vec<_>>(),
            [
                "[log] hello 3",
                "[error] TypeError: x is undefined",
                "[uncaught] ReferenceError: foo is not defined",
                "[http 500] http://localhost:8000/api/users",
                "[request failed] http://localhost:8000/missing.js: net::ERR_CONNECTION_RESET",
                "[error] Refused to load the script",
                "[dialog] confirm “Delete it?”: Vixen accepted it.",
            ]
        );
    }

    #[test]
    fn only_the_main_frame_counts_as_navigating_and_old_lines_make_room() {
        let mut seen = activity();
        record(&mut seen, "main", &event("Page.frameStartedLoading", json!({"frameId": "iframe"})));
        assert_eq!((seen.navigations, seen.loading), (0, false));
        record(&mut seen, "main", &event("Page.frameStartedLoading", json!({"frameId": "main"})));
        assert_eq!((seen.navigations, seen.loading), (1, true));
        record(&mut seen, "main", &event("Page.frameStoppedLoading", json!({"frameId": "main"})));
        assert!(!seen.loading);
        for i in 0..MAX_LOG + 5 {
            seen.note(format!("line {i}"), false);
        }
        assert_eq!((seen.log.len(), seen.dropped), (MAX_LOG, 5));
        assert_eq!(seen.log.front().map(String::as_str), Some("line 5"));
    }

    #[test]
    fn requests_a_page_left_behind_or_that_never_answer_stop_holding_up_actions() {
        let mut seen = activity();
        let sent = |id: &str, loader: &str| {
            event("Network.requestWillBeSent", json!({"requestId": id, "loaderId": loader, "request": {"url": format!("http://localhost:8000/{id}")}, "type": "Fetch"}))
        };
        record(&mut seen, "main", &sent("poll", "first"));
        assert!(seen.waiting(), "a request just sent is waited for");

        // The page reloads: the new document's own request counts, the old page's never will.
        record(&mut seen, "main", &sent("document", "second"));
        record(&mut seen, "main", &event("Page.frameNavigated", json!({"frame": {"id": "iframe", "loaderId": "third"}})));
        assert_eq!(seen.requests.len(), 2, "a frame inside the page navigating keeps the page's requests");
        record(&mut seen, "main", &event("Page.frameNavigated", json!({"frame": {"id": "main", "loaderId": "second"}})));
        assert_eq!(seen.requests.keys().collect::<Vec<_>>(), ["document"]);
        record(&mut seen, "main", &event("Network.responseReceived", json!({"requestId": "document", "response": {"status": 200, "url": "http://localhost:8000/"}})));
        assert!(!seen.waiting());

        // A request that hangs is waited for a few seconds, not on every later action.
        record(&mut seen, "main", &sent("hung", "second"));
        let long_ago = Instant::now().checked_sub(STUCK + Duration::from_secs(1)).expect("the clock has run longer than that");
        seen.requests.get_mut("hung").expect("it was sent").started = long_ago;
        assert!(!seen.waiting(), "a request unanswered for longer than STUCK isn't waited for");
    }

    #[test]
    fn a_file_field_is_told_from_other_elements() {
        let input = |attributes: Value| json!({ "nodeName": "INPUT", "attributes": attributes });
        assert_eq!(file_field(&input(json!(["type", "file", "multiple", ""]))), Some((true, false)));
        assert_eq!(file_field(&input(json!(["name", "multiple", "type", "FILE", "disabled", ""]))), Some((false, true)), "a name isn't an attribute");
        assert_eq!(file_field(&input(json!(["type", "text"]))), None);
        assert_eq!(file_field(&json!({ "nodeName": "BUTTON" })), None);
    }

    #[test]
    fn clicks_land_in_the_middle_of_the_first_visible_box() {
        assert_eq!(middle(&json!([[0, 0, 0, 0, 0, 0, 0, 0], [10, 20, 110, 20, 110, 60, 10, 60]])), Some((60.0, 40.0)));
        assert_eq!(middle(&json!([])), None);
        assert_eq!(middle(&json!([[1, 2, 3]])), None);
    }

    #[test]
    fn errors_say_what_to_do_next() {
        assert!(navigation_error("http://localhost:8001/", "net::ERR_CONNECTION_REFUSED").contains("dev_server"));
        assert!(stale_or("e12", "No node with given id found".into()).contains("Take a new snapshot"));
        assert_eq!(stale_or("e12", "Something else".into()), "Something else");
        assert!(node_id("button").unwrap_err().contains("isn't a ref"));
    }
}

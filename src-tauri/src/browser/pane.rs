//! The browser pane: a tab the user looks at and uses beside a task's conversation. The page
//! runs in the same headless Chrome agents use; the window only gets pictures of it, and sends
//! back the user's mouse and keys. Chrome streams pictures while the page moves, at half the
//! sharpness of a Retina screen, so once it's still a sharp one takes their place.
//!
//! What always holds:
//! - The user's tab is never the agent's: each has its own owner (`owner`), cookies and page, so
//!   neither clicks in the other's.
//! - Nothing of a page runs in Vixen's window: it gets pictures and plain text.
//! - Only the newest picture is kept, so a slow window never falls behind on old ones.
//! - An answer never goes back in time: each has a version, and only a newer one ends a wait.
//! - Mouse and keys reach the page in the order they were made: a batch is played one by one,
//!   and the window sends the next batch once this one is through.
//! - A dialog of the page waits for the user. Only agents' tabs accept them by themselves.
//! - A pane nobody looks at costs nothing: Chrome is told to stop sending pictures.

use super::cdp::{Connection, Event, STOPPED};
use super::page::Page;
use super::size::{Device, SIDES, Size};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// How long a look waits for something new before it answers with what there is.
const LOOK: Duration = Duration::from_secs(10);
/// How long after the last look the pane counts as out of sight.
const UNSEEN: Duration = Duration::from_secs(15);
/// How long the page must be still before the sharp picture is taken.
const STILL: Duration = Duration::from_millis(120);
/// Pixels per point of the sharp picture, as on a Retina screen.
pub(super) const SHARPNESS: u32 = 2;
/// JPEG quality of the pictures: moving ones are gone in a blink.
const MOVING_QUALITY: u8 = 70;
const STILL_QUALITY: u8 = 88;
/// What says which element is at a place on the page.
const INSPECT: &str = include_str!("inspect.js");
/// What the user selected on the page, but nothing from a password field.
const SELECTED: &str = "(() => { const field = document.activeElement; if (field && /^(INPUT|TEXTAREA)$/.test(field.tagName)) { if (field.type === 'password' || field.selectionStart == null) return ''; return field.value.slice(field.selectionStart, field.selectionEnd); } return String(getSelection()); })()";

/// Whose tab the pane of task `agent` is. No agent has this id.
pub fn owner(agent: &str) -> String {
    format!("pane:{agent}")
}

/// A dialog the page opened, which waits for the user.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct PageDialog {
    /// `alert`, `confirm`, `prompt` or `beforeunload`.
    pub kind: String,
    pub message: String,
    /// What a prompt's field holds at first.
    pub text: String,
}

/// What the pane shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BrowserView {
    /// Goes up with every change; a look that names it waits for a newer one.
    #[ts(type = "number")]
    pub version: u64,
    /// Which picture this is; 0 before the first.
    #[ts(type = "number")]
    pub frame: u64,
    /// The picture as a JPEG in base64, unless the window has it already.
    pub image: Option<String>,
    /// The size of the screen in the picture, in points.
    pub width: f64,
    pub height: f64,
    /// How much smaller the page's own points are drawn: a phone zooms out a page that isn't made for it.
    pub zoom: f64,
    pub url: String,
    pub loading: bool,
    pub dialog: Option<PageDialog>,
}

/// An element of the page, as a comment on it tells the agent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(default)]
pub struct PickedElement {
    /// Its tag with its id or classes, such as `button.primary`.
    pub label: String,
    /// A CSS selector that finds it.
    pub selector: String,
    /// Its text, shortened.
    pub text: String,
    /// Its opening tag, without what's typed in it.
    pub html: String,
    pub url: String,
    pub title: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// The request the app answered this page with, for `request_read`, while runtime context is on.
    pub request: Option<String>,
}

/// One thing the user did with the mouse or keyboard. Places are in the page's own points.
#[derive(Debug, Clone, PartialEq, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PageInput {
    Mouse {
        action: MouseAction,
        x: f64,
        y: f64,
        /// `left`, `middle`, `right`, or `none` for a move with nothing held.
        button: String,
        /// The buttons held, as DOM events count them.
        buttons: u8,
        clicks: u8,
        modifiers: u8,
    },
    Wheel {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        modifiers: u8,
    },
    Key {
        down: bool,
        key: String,
        code: String,
        key_code: u16,
        /// What the key types; empty for one that types nothing.
        text: String,
        modifiers: u8,
        /// What macOS does for the keys in a text field, such as `selectAll`.
        commands: Vec<String>,
    },
    /// Text that came without a key for each character: pasted, or composed as é is.
    Text {
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum MouseAction {
    Down,
    Move,
    Up,
}

/// Where the pane's buttons go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BrowserStep {
    Back,
    Forward,
    Reload,
    Stop,
}

impl PageInput {
    /// The command that does it in Chrome, if any. On a touch screen the mouse is a finger: it
    /// taps and drags, and moving it without pressing does nothing.
    fn command(&self, touch: bool) -> Option<(&'static str, Value)> {
        Some(match self {
            Self::Mouse { action, x, y, buttons, .. } if touch => {
                let (kind, points) = match action {
                    MouseAction::Down => ("touchStart", json!([{ "x": x, "y": y }])),
                    MouseAction::Move if *buttons == 0 => return None,
                    MouseAction::Move => ("touchMove", json!([{ "x": x, "y": y }])),
                    MouseAction::Up => ("touchEnd", json!([])),
                };
                ("Input.dispatchTouchEvent", json!({ "type": kind, "touchPoints": points }))
            }
            Self::Mouse { action, x, y, button, buttons, clicks, modifiers } => {
                let kind = match action {
                    MouseAction::Down => "mousePressed",
                    MouseAction::Move => "mouseMoved",
                    MouseAction::Up => "mouseReleased",
                };
                ("Input.dispatchMouseEvent", json!({ "type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": clicks, "modifiers": modifiers }))
            }
            Self::Wheel { x, y, dx, dy, modifiers } => {
                ("Input.dispatchMouseEvent", json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy, "modifiers": modifiers }))
            }
            Self::Key { down, key, code, key_code, text, modifiers, commands } => {
                let mut params = json!({ "key": key, "code": code, "windowsVirtualKeyCode": key_code, "modifiers": modifiers });
                params["type"] = json!(match (down, text.is_empty()) {
                    (false, _) => "keyUp",
                    (true, true) => "rawKeyDown",
                    (true, false) => "keyDown",
                });
                if *down && !text.is_empty() {
                    params["text"] = json!(text);
                    params["unmodifiedText"] = json!(text);
                }
                if *down && !commands.is_empty() {
                    params["commands"] = json!(commands);
                }
                ("Input.dispatchKeyEvent", params)
            }
            Self::Text { text } => ("Input.insertText", json!({ "text": text })),
        })
    }
}

/// What the pane knows of its page.
struct State {
    view: BrowserView,
    /// The newest picture.
    image: String,
    /// The last one Chrome streamed: a page that's still can send the same one again.
    streamed: String,
    /// The width the page was last laid out for, and the screen's pixels per point.
    screen: (f64, f64),
    /// Chrome was told to stream pictures.
    streaming: bool,
    /// When the window last looked.
    looked: Instant,
    /// The tab closed, or the browser stopped.
    ended: bool,
}

pub struct Pane {
    connection: Arc<Connection>,
    session: String,
    /// The tab's id, which is also its main frame's.
    target: String,
    state: Mutex<State>,
    /// The view's version, for looks to wait on.
    version: watch::Sender<u64>,
    /// Held while the user's input is played, and while a sharp picture is taken: Chrome puts
    /// clicks and taps in the wrong place during one.
    turn: tokio::sync::Mutex<()>,
}

/// Close the windows the page in tab `target` opened.
pub(super) async fn close_opened(connection: &Connection, target: &str) {
    if let Ok(all) = connection.call(None, "Target.getTargets", json!({})).await {
        for opened in all["targetInfos"].as_array().into_iter().flatten().filter(|opened| opened["openerId"] == target) {
            let _ = connection.call(None, "Target.closeTarget", json!({ "targetId": opened["targetId"] })).await;
        }
    }
}

impl Pane {
    pub(super) fn new(connection: Arc<Connection>, session: String, target: String) -> Arc<Self> {
        Arc::new(Self {
            connection,
            session,
            target,
            state: Mutex::new(State {
                view: BrowserView::default(),
                image: String::new(),
                streamed: String::new(),
                screen: (0.0, 1.0),
                streaming: false,
                looked: Instant::now(),
                ended: false,
            }),
            version: watch::Sender::new(0),
            turn: tokio::sync::Mutex::new(()),
        })
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.connection.call(Some(&self.session), method, params).await
    }

    /// Send a command whose answer nobody waits for.
    fn tell(self: &Arc<Self>, method: &'static str, params: Value) {
        let pane = self.clone();
        tokio::spawn(async move {
            let _ = pane.call(method, params).await;
        });
    }

    /// Change what the pane shows, and wake the looks that wait when it really changed.
    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap();
        let (before, ended) = (state.view.clone(), state.ended);
        change(&mut state);
        if state.view != before || state.ended != ended {
            state.view.version += 1;
            // Under the lock, so versions are told in order.
            self.version.send_replace(state.view.version);
        }
    }

    /// Note the size the page is laid out for now.
    pub(super) fn laid_out(&self, width: u32, density: u32) {
        self.state.lock().unwrap().screen = (f64::from(width), f64::from(density));
    }

    /// The tab is gone: whoever waits hears so.
    pub(super) fn end(&self) {
        self.change(|state| state.ended = true);
    }

    /// Follow the page from one of its events.
    pub(super) fn note(self: &Arc<Self>, event: &Event) {
        let params = &event.params;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        match event.method.as_str() {
            "Page.screencastFrame" => self.streamed(params),
            "Page.frameStartedLoading" if params["frameId"] == self.target.as_str() => self.change(|state| state.view.loading = true),
            "Page.frameStoppedLoading" if params["frameId"] == self.target.as_str() => self.change(|state| state.view.loading = false),
            "Page.frameNavigated" if params["frame"]["id"] == self.target.as_str() => {
                let frame = &params["frame"];
                // Chrome's own error page stands in for one that didn't open.
                let url = frame["unreachableUrl"]
                    .as_str()
                    .filter(|url| !url.is_empty())
                    .map_or_else(|| format!("{}{}", frame["url"].as_str().unwrap_or_default(), frame["urlFragment"].as_str().unwrap_or_default()), str::to_string);
                self.change(|state| state.view.url = url);
            }
            "Page.navigatedWithinDocument" if params["frameId"] == self.target.as_str() => self.change(|state| state.view.url = text(&params["url"])),
            "Page.javascriptDialogOpening" => {
                let dialog = PageDialog { kind: text(&params["type"]), message: text(&params["message"]), text: text(&params["defaultPrompt"]) };
                self.change(|state| state.view.dialog = Some(dialog));
            }
            "Page.javascriptDialogClosed" => self.change(|state| state.view.dialog = None),
            "Page.windowOpen" => self.follow(text(&params["url"])),
            _ => {}
        }
    }

    /// A picture Chrome streamed.
    fn streamed(self: &Arc<Self>, params: &Value) {
        let seen = {
            let mut state = self.state.lock().unwrap();
            let seen = state.looked.elapsed() < UNSEEN;
            state.streaming &= seen;
            seen
        };
        if !seen {
            // The next look starts it again.
            self.tell("Page.stopScreencast", json!({}));
            return;
        }
        self.tell("Page.screencastFrameAck", json!({ "sessionId": params["sessionId"] }));
        let data = params["data"].as_str().unwrap_or_default();
        let size = |key: &str| params["metadata"][key].as_f64().unwrap_or_default();
        let mut frame = None;
        self.change(|state| {
            // The sharp picture makes Chrome send the page once more: the same one, or it would go on forever.
            if data.is_empty() || state.streamed == data {
                return;
            }
            state.streamed = data.to_string();
            state.image = data.to_string();
            state.view.frame += 1;
            // While a sharp picture is taken, Chrome measures these in pixels instead of points.
            let (width, density) = state.screen;
            let points = if (size("deviceWidth") - width * density).abs() < 1.0 { density } else { 1.0 };
            state.view.width = size("deviceWidth") / points;
            state.view.height = size("deviceHeight") / points;
            state.view.zoom = Some(size("pageScaleFactor")).filter(|zoom| *zoom > 0.0).unwrap_or(1.0);
            frame = Some(state.view.frame);
        });
        if let Some(frame) = frame {
            self.sharpen_once_still(frame);
        }
    }

    /// Put a sharp picture in the place of `frame`, unless a newer one came.
    fn sharpen_once_still(self: &Arc<Self>, frame: u64) {
        let pane = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(STILL).await;
            let newest = || pane.state.lock().unwrap().view.frame == frame;
            if !newest() {
                return;
            }
            let Some(data) = pane.still().await else { return };
            pane.change(|state| {
                if state.view.frame == frame {
                    state.image = data;
                    state.view.frame += 1;
                }
            });
        });
    }

    /// A sharp picture of what the pane shows.
    pub(super) async fn still(&self) -> Option<String> {
        let _turn = self.turn.lock().await;
        let answer = self.call("Page.captureScreenshot", json!({ "format": "jpeg", "quality": STILL_QUALITY })).await.ok()?;
        answer["data"].as_str().filter(|data| !data.is_empty()).map(str::to_string)
    }

    /// A link that opens a new window opens here instead: the pane has one page.
    fn follow(self: &Arc<Self>, url: String) {
        let pane = self.clone();
        tokio::spawn(async move {
            close_opened(&pane.connection, &pane.target).await;
            if url.starts_with("http://") || url.starts_with("https://") {
                let _ = pane.call("Page.navigate", json!({ "url": url })).await;
            }
        });
    }

    /// Note that the window looks, and have Chrome stream pictures if it doesn't yet.
    fn looked(self: &Arc<Self>) {
        let start = {
            let mut state = self.state.lock().unwrap();
            state.looked = Instant::now();
            !std::mem::replace(&mut state.streaming, true)
        };
        if start {
            let pane = self.clone();
            tokio::spawn(async move {
                if pane.call("Page.startScreencast", json!({ "format": "jpeg", "quality": MOVING_QUALITY })).await.is_err() {
                    pane.state.lock().unwrap().streaming = false;
                }
            });
        }
    }

    /// What the pane shows once it's newer than version `seen`, or after a while as it is. The
    /// picture comes along unless the window has it: `frame` is the one it shows.
    async fn look(self: &Arc<Self>, seen: u64, frame: u64) -> Result<BrowserView, String> {
        self.looked();
        let mut version = self.version.subscribe();
        // A window that was reloaded starts at 0; a tab opened again starts over below what it saw.
        let _ = tokio::time::timeout(LOOK, version.wait_for(|version| *version != seen)).await;
        let mut state = self.state.lock().unwrap();
        state.looked = Instant::now();
        if state.ended {
            return Err(STOPPED.into());
        }
        let image = (state.view.frame != frame && !state.image.is_empty()).then(|| state.image.clone());
        Ok(BrowserView { image, ..state.view.clone() })
    }
}

/// The user's side of a tab. Each needs the tab to be a pane's: see `Page::show`.
impl Page {
    fn shown(&self) -> Result<Arc<Pane>, String> {
        self.pane().ok_or_else(|| STOPPED.to_string())
    }

    /// Lay the page out for a pane of this size, as `device` shows it.
    pub async fn resize(&self, width: u32, height: u32, device: Device) -> Result<(), String> {
        let side = |points: u32| points.clamp(SIDES.0, SIDES.1);
        self.set_size(Size { device, width: side(width), height: side(height) }).await
    }

    /// What the pane shows, once that's newer than version `seen`.
    pub async fn look(&self, seen: u64, frame: u64) -> Result<BrowserView, String> {
        self.touch();
        self.shown()?.look(seen, frame).await
    }

    /// Go to `url`, without waiting for all of it to load: the pane shows how it gets on.
    pub async fn go_to(&self, url: &str) -> Result<(), String> {
        self.touch();
        let answer = self.call("Page.navigate", json!({ "url": url })).await?;
        match answer["errorText"].as_str().unwrap_or_default() {
            // Aborted: the user went somewhere else meanwhile, or it's a download.
            "" | "net::ERR_ABORTED" => Ok(()),
            "net::ERR_CONNECTION_REFUSED" => Err(format!("Nothing answers at {url}. Start the app, then reload.")),
            "net::ERR_NAME_NOT_RESOLVED" => Err(format!("{url} doesn’t exist. Check the address.")),
            "net::ERR_INTERNET_DISCONNECTED" => Err("This Mac isn’t connected to the internet.".into()),
            error => Err(format!("Couldn’t open {url}: {error}.")),
        }
    }

    pub async fn step(&self, step: BrowserStep) -> Result<(), String> {
        self.touch();
        match step {
            BrowserStep::Reload => self.call("Page.reload", json!({})).await?,
            BrowserStep::Stop => self.call("Page.stopLoading", json!({})).await?,
            BrowserStep::Back | BrowserStep::Forward => {
                let history = self.call("Page.getNavigationHistory", json!({})).await?;
                match entry_beside(&history, step == BrowserStep::Back) {
                    Some(entry) => self.call("Page.navigateToHistoryEntry", json!({ "entryId": entry })).await?,
                    None => Value::Null,
                }
            }
        };
        Ok(())
    }

    /// Play what the user did, in order. One the page doesn't take is skipped, as a browser would.
    pub async fn play(&self, inputs: &[PageInput]) -> Result<(), String> {
        self.touch();
        let pane = self.shown()?;
        let _turn = pane.turn.lock().await;
        for input in inputs {
            let Some((method, params)) = input.command(self.size().device.touch()) else { continue };
            let played = self.call(method, params).await;
            if self.is_closed() {
                return played.map(|_| ());
            }
        }
        Ok(())
    }

    /// The text selected on the page.
    pub async fn selected(&self) -> Result<String, String> {
        self.touch();
        let answer = self.call("Runtime.evaluate", json!({ "expression": SELECTED, "contextId": self.own_world().await?, "returnByValue": true })).await?;
        Ok(answer["result"]["value"].as_str().unwrap_or_default().to_string())
    }

    /// Delete what's selected, as Backspace does: outside a field that does nothing.
    pub async fn delete_selected(&self) -> Result<(), String> {
        let key = |down| PageInput::Key { down, key: "Backspace".into(), code: "Backspace".into(), key_code: 8, text: String::new(), modifiers: 0, commands: Vec::new() };
        self.play(&[key(true), key(false)]).await
    }

    /// Answer the dialog the page waits on. One that closed meanwhile needs no answer.
    pub async fn answer_dialog(&self, accept: bool, text: &str) -> Result<(), String> {
        self.touch();
        let answered = self.call("Page.handleJavaScriptDialog", json!({ "accept": accept, "promptText": text })).await;
        if self.is_closed() { answered.map(|_| ()) } else { Ok(()) }
    }

    /// The element at a place on the page, if there is one.
    pub async fn inspect(&self, x: f64, y: f64) -> Result<Option<PickedElement>, String> {
        self.touch();
        let params = json!({ "functionDeclaration": INSPECT, "executionContextId": self.own_world().await?, "arguments": [{ "value": x }, { "value": y }], "returnByValue": true });
        let answer = self.call("Runtime.callFunctionOn", params).await?;
        Ok(serde_json::from_value(answer["result"]["value"].clone()).ok())
    }

    /// A place for Vixen's scripts to run where the page's own can't change what they see.
    pub(super) async fn own_world(&self) -> Result<Value, String> {
        Ok(self.call("Page.createIsolatedWorld", json!({ "frameId": self.target(), "worldName": "vixen" })).await?["executionContextId"].clone())
    }
}

/// The id of the page before or after the one shown.
fn entry_beside(history: &Value, back: bool) -> Option<i64> {
    let current = usize::try_from(history["currentIndex"].as_u64()?).ok()?;
    let index = if back { current.checked_sub(1)? } else { current + 1 };
    let entry = history["entries"].get(index)?;
    // The empty page the tab started with is nothing to go back to.
    if entry["url"] == "about:blank" && index == 0 { None } else { entry["id"].as_i64() }
}

#[cfg(test)]
mod tests {
    use super::super::page::tests::fake_browser;
    use super::*;

    async fn pane() -> (Arc<Page>, Arc<Pane>, Arc<Mutex<Vec<Value>>>) {
        let (connection, sent) = fake_browser("");
        let page = Page::create(connection, "").await.unwrap();
        let pane = page.show();
        (page, pane, sent)
    }

    fn event(method: &str, params: Value) -> Event {
        Event { method: method.into(), params }
    }

    fn picture(data: &str) -> Event {
        event("Page.screencastFrame", json!({ "data": data, "sessionId": 1, "metadata": { "deviceWidth": 500, "deviceHeight": 600 } }))
    }

    async fn until(sent: &Arc<Mutex<Vec<Value>>>, method: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !sent.lock().unwrap().iter().any(|command| command["method"] == method) {
            assert!(Instant::now() < deadline, "{method} was never sent");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn a_look_waits_for_something_newer_and_gets_only_the_newest_picture() {
        let (page, pane, _sent) = pane().await;
        pane.note(&picture("one"));
        pane.note(&picture("two"));
        let first = page.look(0, 0).await.unwrap();
        assert_eq!((first.image.as_deref(), first.width, first.height), (Some("two"), 500.0, 600.0));

        let waiting = tokio::spawn({
            let page = page.clone();
            async move { page.look(first.version, first.frame).await }
        });
        tokio::task::yield_now().await;
        pane.note(&event("Page.navigatedWithinDocument", json!({ "frameId": "tab-1", "url": "http://localhost/#cart" })));
        let next = waiting.await.unwrap().unwrap();
        assert!(next.version > first.version);
        assert_eq!((next.url.as_str(), next.image), ("http://localhost/#cart", None), "the picture it has isn't sent again");
    }

    #[tokio::test]
    async fn a_picture_measured_in_pixels_is_shown_at_its_size_in_points() {
        let (page, pane, _sent) = pane().await;
        page.resize(250, 300, Device::Desktop).await.unwrap();
        pane.note(&picture("in pixels"));
        let view = page.look(0, 0).await.unwrap();
        assert_eq!((view.width, view.height), (250.0, 300.0));
        page.resize(500, 600, Device::Desktop).await.unwrap();
        pane.note(&picture("in points"));
        let view = page.look(0, 0).await.unwrap();
        assert_eq!((view.width, view.height), (500.0, 600.0));
    }

    #[tokio::test]
    async fn the_same_picture_again_changes_nothing() {
        let (page, pane, _sent) = pane().await;
        pane.note(&picture("one"));
        let seen = page.look(0, 0).await.unwrap();
        pane.note(&picture("one"));
        assert_eq!(*pane.version.borrow(), seen.version);
    }

    #[tokio::test]
    async fn a_pane_nobody_looks_at_stops_the_pictures_until_the_next_look() {
        let (page, pane, sent) = pane().await;
        pane.note(&picture("one"));
        page.look(0, 0).await.unwrap();
        until(&sent, "Page.startScreencast").await;
        sent.lock().unwrap().clear();

        let long_ago = Instant::now().checked_sub(UNSEEN).unwrap();
        pane.state.lock().unwrap().looked = long_ago;
        pane.note(&picture("two"));
        until(&sent, "Page.stopScreencast").await;
        assert!(!sent.lock().unwrap().iter().any(|command| command["method"] == "Page.screencastFrameAck"));

        page.look(0, 0).await.unwrap();
        until(&sent, "Page.startScreencast").await;
    }

    #[tokio::test]
    async fn a_dialog_waits_for_the_user_in_the_pane_and_only_there() {
        let (page, pane, sent) = pane().await;
        pane.note(&event("Page.javascriptDialogOpening", json!({ "type": "confirm", "message": "Delete it?" })));
        let view = page.look(0, 0).await.unwrap();
        assert_eq!(view.dialog, Some(PageDialog { kind: "confirm".into(), message: "Delete it?".into(), text: String::new() }));
        assert!(!sent.lock().unwrap().iter().any(|command| command["method"] == "Page.handleJavaScriptDialog"));

        page.answer_dialog(false, "").await.unwrap();
        let answer = sent.lock().unwrap().iter().find(|command| command["method"] == "Page.handleJavaScriptDialog").cloned().unwrap();
        assert_eq!(answer["params"]["accept"], false);
        pane.note(&event("Page.javascriptDialogClosed", json!({})));
        assert_eq!(page.look(view.version, 0).await.unwrap().dialog, None);
    }

    #[tokio::test]
    async fn a_look_hears_at_once_that_the_tab_closed() {
        let (page, _pane, _sent) = pane().await;
        let waiting = tokio::spawn({
            let page = page.clone();
            async move { page.look(0, 0).await }
        });
        tokio::task::yield_now().await;
        page.close().await;
        let heard = tokio::time::timeout(Duration::from_secs(5), waiting).await.expect("it kept waiting").unwrap();
        assert_eq!(heard.unwrap_err(), STOPPED);
    }

    #[tokio::test]
    async fn mouse_and_keys_are_played_in_the_order_they_were_made() {
        let (page, _pane, sent) = pane().await;
        sent.lock().unwrap().clear();
        let mouse = |action| PageInput::Mouse { action, x: 1.0, y: 2.0, button: "left".into(), buttons: 1, clicks: 1, modifiers: 0 };
        let key = |down| PageInput::Key { down, key: "a".into(), code: "KeyA".into(), key_code: 65, text: "a".into(), modifiers: 0, commands: Vec::new() };
        page.play(&[mouse(MouseAction::Down), mouse(MouseAction::Up), key(true), key(false), PageInput::Text { text: "é".into() }]).await.unwrap();
        let played: Vec<String> = sent.lock().unwrap().iter().map(|command| command["params"]["type"].as_str().unwrap_or("text").to_string()).collect();
        assert_eq!(played, ["mousePressed", "mouseReleased", "keyDown", "keyUp", "text"]);
    }

    #[tokio::test]
    async fn on_a_phone_the_mouse_is_a_finger() {
        let (page, _pane, sent) = pane().await;
        page.resize(390, 700, Device::Phone).await.unwrap();
        sent.lock().unwrap().clear();
        let mouse = |action, buttons| PageInput::Mouse { action, x: 1.0, y: 2.0, button: "left".into(), buttons, clicks: 1, modifiers: 0 };
        page.play(&[mouse(MouseAction::Move, 0), mouse(MouseAction::Down, 1), mouse(MouseAction::Move, 1), mouse(MouseAction::Up, 0)]).await.unwrap();
        let played: Vec<String> = sent.lock().unwrap().iter().map(|command| command["params"]["type"].as_str().unwrap_or_default().to_string()).collect();
        assert_eq!(played, ["touchStart", "touchMove", "touchEnd"], "a finger that isn't down does nothing");
    }

    #[test]
    fn back_and_forward_stop_at_the_ends_and_at_the_empty_first_page() {
        let history =
            |current: u64| json!({ "currentIndex": current, "entries": [{ "id": 1, "url": "about:blank" }, { "id": 2, "url": "http://a/" }, { "id": 3, "url": "http://b/" }] });
        assert_eq!(entry_beside(&history(2), true), Some(2));
        assert_eq!(entry_beside(&history(1), true), None);
        assert_eq!(entry_beside(&history(1), false), Some(3));
        assert_eq!(entry_beside(&history(2), false), None);
        assert_eq!(entry_beside(&history(0), true), None);
    }
}

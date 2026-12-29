//! A small client for Chrome's remote debugging protocol, spoken over the pipe Chrome opens with
//! `--remote-debugging-pipe`: JSON messages, each ended by a NUL byte. A pipe opens no port,
//! so nothing else on the Mac can drive the agents' browser. Commands get answers by id;
//! events go to whoever listens to the page (session) they came from.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

/// How long a command may take before the browser counts as stuck.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The largest message Vixen reads; screenshots of tall pages are the big ones.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// Something the browser reported on its own, such as a page finishing loading.
#[derive(Debug, Clone)]
pub struct Event {
    pub method: String,
    pub params: Value,
}

/// What a command hears when its answer can't be read: at once, rather than after `CALL_TIMEOUT`.
const UNREADABLE: &str = "The browser gave an answer Vixen can't read. Try again.";

type Answer = Result<Value, String>;

/// Cuts what the browser sends into messages at each NUL byte. It remembers how far it looked,
/// so a big message arriving in many reads is scanned once, not again from its start on each.
#[derive(Default)]
struct Splitter {
    /// The start of a message that hasn't ended yet.
    buffer: Vec<u8>,
    /// How much of `buffer` is known to hold no NUL.
    scanned: usize,
    /// The rest of a message too big to read is being skipped, up to its NUL.
    skipping: bool,
}

/// What the splitter found in what was read.
#[derive(Debug, PartialEq)]
enum Piece {
    Message(Vec<u8>),
    /// A message over `MAX_MESSAGE`, dropped, with the id of the command it answers if it says.
    TooBig(Option<u64>),
}

impl Splitter {
    /// Add what was read; give back the messages it completed, without their NUL.
    fn push(&mut self, bytes: &[u8]) -> Vec<Piece> {
        let mut bytes = bytes;
        if self.skipping {
            let Some(end) = bytes.iter().position(|byte| *byte == 0) else { return Vec::new() };
            self.skipping = false;
            bytes = &bytes[end + 1..];
        }
        self.buffer.extend_from_slice(bytes);
        let mut messages = Vec::new();
        let mut start = 0;
        while let Some(offset) = self.buffer[self.scanned..].iter().position(|byte| *byte == 0) {
            let end = self.scanned + offset;
            let message = &self.buffer[start..end];
            messages.push(if message.len() > MAX_MESSAGE { Piece::TooBig(answer_id(message)) } else { Piece::Message(message.to_vec()) });
            start = end + 1;
            self.scanned = start;
        }
        self.buffer.drain(..start);
        self.scanned = self.buffer.len();
        // Holding on to it could take all the memory; the browser and every other tab go on.
        if self.buffer.len() > MAX_MESSAGE {
            messages.push(Piece::TooBig(answer_id(&self.buffer)));
            self.buffer = Vec::new();
            self.scanned = 0;
            self.skipping = true;
        }
        messages
    }
}

/// The id at the start of an answer, which Chrome writes first: `{"id":12,"result":…`.
fn answer_id(message: &[u8]) -> Option<u64> {
    let rest = message.strip_prefix(b"{\"id\":")?;
    let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()
}

pub struct Connection {
    outgoing: mpsc::UnboundedSender<Vec<u8>>,
    next_id: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Answer>>>,
    /// Each attached page's listener, by session id.
    listeners: Mutex<HashMap<String, mpsc::UnboundedSender<Event>>>,
    closed: AtomicBool,
}

impl Connection {
    /// Talk to a browser that reads commands from `writer`'s other end and answers on `reader`.
    pub fn start(reader: impl AsyncRead + Unpin + Send + 'static, writer: impl AsyncWrite + Unpin + Send + 'static) -> Arc<Self> {
        let (outgoing, mut queue) = mpsc::unbounded_channel::<Vec<u8>>();
        let connection =
            Arc::new(Self { outgoing, next_id: AtomicU64::new(1), waiting: Mutex::new(HashMap::new()), listeners: Mutex::new(HashMap::new()), closed: AtomicBool::new(false) });
        tokio::spawn(async move {
            let mut writer = writer;
            while let Some(message) = queue.recv().await {
                if writer.write_all(&message).await.is_err() || writer.flush().await.is_err() {
                    break;
                }
            }
        });
        let reading = Arc::downgrade(&connection);
        tokio::spawn(async move {
            let mut reader = reader;
            let mut splitter = Splitter::default();
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                let read = match reader.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => read,
                };
                for piece in splitter.push(&chunk[..read]) {
                    let Some(connection) = reading.upgrade() else { return };
                    match piece {
                        Piece::Message(message) => {
                            if let Ok(message) = crate::json::read::<Value>(&message) {
                                connection.receive(message);
                            } else if let Some(id) = answer_id(&message) {
                                connection.answer(id, Err(UNREADABLE.into()));
                            }
                        }
                        Piece::TooBig(Some(id)) => connection.answer(id, Err(TOO_BIG.into())),
                        Piece::TooBig(None) => {}
                    }
                }
            }
            if let Some(connection) = reading.upgrade() {
                connection.close();
            }
        });
        connection
    }

    fn receive(&self, message: Value) {
        if let Some(id) = message["id"].as_u64() {
            let answer = match message.get("error") {
                Some(error) => Err(error["message"].as_str().unwrap_or("The browser refused the command.").to_string()),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            self.answer(id, answer);
            return;
        }
        let Some(method) = message["method"].as_str() else { return };
        let session = message["sessionId"].as_str().unwrap_or_default();
        let listener = self.listeners.lock().unwrap().get(session).cloned();
        if let Some(listener) = listener {
            let _ = listener.send(Event { method: method.to_string(), params: message.get("params").cloned().unwrap_or(Value::Null) });
        }
    }

    fn answer(&self, id: u64, answer: Answer) {
        if let Some(waiter) = self.waiting.lock().unwrap().remove(&id) {
            let _ = waiter.send(answer);
        }
    }

    /// The browser went away: everyone waiting hears so, and listeners end.
    fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        for (_, waiter) in self.waiting.lock().unwrap().drain() {
            let _ = waiter.send(Err(STOPPED.into()));
        }
        self.listeners.lock().unwrap().clear();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Send a command, to the browser itself or to one page's `session`, and wait for its answer.
    pub async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value, String> {
        if self.is_closed() {
            return Err(STOPPED.into());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        let mut bytes = serde_json::to_vec(&message).map_err(|e| e.to_string())?;
        bytes.push(0);
        let (answer, waiting) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, answer);
        if self.outgoing.send(bytes).is_err() {
            self.waiting.lock().unwrap().remove(&id);
            return Err(STOPPED.into());
        }
        match tokio::time::timeout(CALL_TIMEOUT, waiting).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(STOPPED.into()),
            Err(_) => {
                self.waiting.lock().unwrap().remove(&id);
                Err(format!("The browser didn't answer {method} within {} seconds.", CALL_TIMEOUT.as_secs()))
            }
        }
    }

    /// The events of one page, from now on.
    pub fn listen(&self, session: &str) -> mpsc::UnboundedReceiver<Event> {
        let (sender, receiver) = mpsc::unbounded_channel();
        if !self.is_closed() {
            self.listeners.lock().unwrap().insert(session.to_string(), sender);
        }
        receiver
    }

    pub fn forget(&self, session: &str) {
        self.listeners.lock().unwrap().remove(session);
    }
}

/// What a command gets when its answer is over `MAX_MESSAGE`.
const TOO_BIG: &str = "The browser's answer was over 64 MB, too big to read. Ask for less, such as a screenshot of the window instead of the whole page.";

/// What a command gets once the browser has gone.
pub const STOPPED: &str = "The browser stopped. Open the page again to start it.";

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader};

    /// A fake browser on the other end of in-memory pipes. It answers each command with its
    /// method name, fails `Fail.me`, and after `Page.navigate` sends a load event to the session.
    fn fake_browser() -> (Arc<Connection>, tokio::task::JoinHandle<()>) {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (our_reader, our_writer) = tokio::io::split(ours);
        let (their_reader, mut their_writer) = tokio::io::split(theirs);
        let browser = tokio::spawn(async move {
            let mut commands = BufReader::new(their_reader);
            loop {
                let mut message = Vec::new();
                if commands.read_until(0, &mut message).await.unwrap_or(0) == 0 {
                    return;
                }
                message.pop();
                let command: Value = serde_json::from_slice(&message).unwrap();
                let method = command["method"].as_str().unwrap();
                let mut out = Vec::new();
                if method == "Browser.close" {
                    return;
                }
                if method == "Page.navigate" {
                    out.push(json!({"method": "Page.loadEventFired", "params": {"timestamp": 1}, "sessionId": command["sessionId"]}));
                    out.push(json!({"method": "Page.loadEventFired", "params": {"timestamp": 2}, "sessionId": "someone-else"}));
                }
                out.push(if method == "Fail.me" {
                    json!({"id": command["id"], "error": {"code": -32000, "message": "No node with given id found"}})
                } else {
                    json!({"id": command["id"], "result": {"method": method, "session": command["sessionId"]}})
                });
                for message in out {
                    let mut bytes = serde_json::to_vec(&message).unwrap();
                    bytes.push(0);
                    their_writer.write_all(&bytes).await.unwrap();
                }
            }
        });
        (Connection::start(our_reader, our_writer), browser)
    }

    #[test]
    fn messages_are_cut_at_each_nul_however_they_arrive_and_each_byte_is_looked_at_once() {
        let mut splitter = Splitter::default();
        assert!(splitter.push(b"{\"id\":1").is_empty());
        assert_eq!(splitter.scanned, 7, "what was looked at isn't looked at again");
        let message = |text: &str| Piece::Message(text.as_bytes().to_vec());
        assert_eq!(splitter.push(b"}\0{\"id\":2}\0{\"id\""), [message("{\"id\":1}"), message("{\"id\":2}")]);
        assert_eq!((splitter.buffer.len(), splitter.scanned), (5, 5));
        assert_eq!(splitter.push(b":3}\0"), [message("{\"id\":3}")]);
        assert!(splitter.buffer.is_empty());
    }

    #[tokio::test]
    async fn an_answer_too_big_to_read_fails_its_command_and_the_browser_carries_on() {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (our_reader, our_writer) = tokio::io::split(ours);
        let (their_reader, mut their_writer) = tokio::io::split(theirs);
        let connection = Connection::start(our_reader, our_writer);
        tokio::spawn(async move {
            let mut commands = BufReader::new(their_reader);
            loop {
                let mut message = Vec::new();
                if commands.read_until(0, &mut message).await.unwrap_or(0) == 0 {
                    return;
                }
                message.pop();
                let command: Value = serde_json::from_slice(&message).unwrap();
                let mut answer = format!("{{\"id\":{},\"result\":{{\"data\":\"", command["id"]).into_bytes();
                if command["method"] == "Page.captureScreenshot" {
                    answer.resize(answer.len() + MAX_MESSAGE + 200_000, b'A');
                }
                answer.extend_from_slice(b"\"}}\0");
                their_writer.write_all(&answer).await.unwrap();
            }
        });

        let screenshot = connection.call(None, "Page.captureScreenshot", json!({})).await;
        assert_eq!(screenshot.map(|_| "an answer"), Err(TOO_BIG.to_string()));
        assert_eq!(connection.call(None, "Browser.getVersion", json!({})).await.unwrap()["data"], "", "the next command is answered");
        assert!(!connection.is_closed());
    }

    #[test]
    fn a_message_too_big_is_dropped_up_to_its_end_and_names_the_command_it_answers() {
        let mut splitter = Splitter::default();
        let mut big = b"{\"id\":7,\"result\":\"".to_vec();
        big.resize(MAX_MESSAGE + 10, b'A');
        assert_eq!(splitter.push(&big), [Piece::TooBig(Some(7))]);
        assert!(splitter.buffer.is_empty(), "it isn't kept");
        assert!(splitter.push(b"AAAA").is_empty());
        assert_eq!(splitter.push(b"AA\"}\0{\"id\":8}\0"), [Piece::Message(b"{\"id\":8}".to_vec())], "the next message reads as before");
        assert_eq!(answer_id(b"{\"method\":\"Page.loadEventFired\"}"), None);
    }

    #[tokio::test]
    async fn answers_find_their_command_and_events_find_their_page() {
        let (connection, _browser) = fake_browser();
        let mut events = connection.listen("page-1");
        let (version, navigate) =
            tokio::join!(connection.call(None, "Browser.getVersion", json!({})), connection.call(Some("page-1"), "Page.navigate", json!({"url": "about:blank"})));
        assert_eq!(version.unwrap()["method"], "Browser.getVersion");
        assert_eq!(navigate.unwrap()["session"], "page-1");
        let event = events.recv().await.unwrap();
        assert_eq!((event.method.as_str(), event.params["timestamp"].as_u64()), ("Page.loadEventFired", Some(1)), "only this page's event arrives");
        assert!(events.try_recv().is_err());
        let error = connection.call(None, "Fail.me", json!({})).await.unwrap_err();
        assert_eq!(error, "No node with given id found");
    }

    #[tokio::test]
    async fn when_the_browser_goes_away_waiting_commands_hear_why() {
        let (connection, browser) = fake_browser();
        let mut events = connection.listen("page-1");
        let error = connection.call(None, "Browser.close", json!({})).await.unwrap_err();
        assert_eq!(error, STOPPED);
        browser.await.unwrap();
        assert!(connection.is_closed());
        assert!(events.recv().await.is_none(), "listeners end");
        assert_eq!(connection.call(None, "Browser.getVersion", json!({})).await.unwrap_err(), STOPPED);
    }

    #[tokio::test]
    async fn an_answer_with_half_an_emoji_is_read_and_one_that_cant_be_fails_at_once() {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (our_reader, our_writer) = tokio::io::split(ours);
        let (_their_reader, mut their_writer) = tokio::io::split(theirs);
        let connection = Connection::start(our_reader, our_writer);
        let asking = |method: &'static str| {
            let connection = connection.clone();
            tokio::spawn(async move { connection.call(None, method, json!({})).await })
        };
        let first = asking("First");
        while connection.waiting.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        their_writer.write_all(b"{\"id\":1,\"result\":{\"name\":\"cut \\ud83d\"}}\0").await.unwrap();
        assert_eq!(first.await.unwrap().unwrap()["name"], "cut \u{fffd}");
        let second = asking("Second");
        while connection.waiting.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        their_writer.write_all(b"{\"id\":2,\"result\":nonsense}\0").await.unwrap();
        assert_eq!(second.await.unwrap().unwrap_err(), UNREADABLE);
    }
}

//! The caught webhooks, kept on disk so they survive a restart. Each has three files:
//! `<id>.json`, the small summary the list shows and the only one read at start;
//! `<id>.detail`, the headers and the start of the app's answer; and `<id>.body`, the
//! request's body byte for byte, so a replay sends exactly what the provider sent. The body
//! is kept only there, however large it is.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// How much of the app's answer is kept: enough to read an error page's message.
const MAX_ANSWER: usize = 64 * 1024;

/// What the list shows of one caught webhook.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct WebhookSummary {
    pub id: String,
    pub received_at: String,
    /// Whose app it was for: `agent:<id>` or `project:<id>`.
    pub target: String,
    /// The task's title or the project's name, as they were when it arrived.
    pub target_label: String,
    /// The project it belongs to, so the list can be narrowed like mail's inboxes.
    pub project: String,
    pub method: String,
    /// The path and query the app got: what came after the target's token.
    pub path: String,
    pub content_type: String,
    pub size: usize,
    /// The status the app answered with; None when it couldn't be reached.
    pub status: Option<u16>,
    /// Why the app couldn't be reached.
    pub error: Option<String>,
    /// How long the app took to answer.
    pub duration_ms: u64,
    /// The webhook this one sent again, when it's a replay.
    #[serde(default)]
    pub replay_of: Option<String>,
    /// Tells whether two webhooks carry the same body, as when the service sends one again. Empty
    /// for those kept by a Vixen that didn't note it.
    #[serde(default)]
    #[ts(skip)]
    pub body_hash: String,
}

impl WebhookSummary {
    /// Whether the app broke on it, or didn't answer.
    pub fn app_failed(&self) -> bool {
        self.status.is_none_or(|status| status >= 500)
    }
}

/// A caught webhook in full: the request and the app's answer.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct WebhookDetail {
    pub summary: WebhookSummary,
    /// Names in lower case, in the order they came.
    pub headers: Vec<(String, String)>,
    /// The body as text; bytes that aren't UTF-8 show as replacement characters.
    pub body: String,
    pub response_headers: Vec<(String, String)>,
    /// The start of the app's answer.
    pub response_body: String,
}

/// What `<id>.detail` holds: a [`WebhookDetail`] without the summary and the body, which
/// have their own files.
#[derive(Serialize, Deserialize)]
struct Exchange {
    headers: Vec<(String, String)>,
    response_headers: Vec<(String, String)>,
    response_body: String,
}

/// When a webhook came, for ordering: the instant, as its text also tells the time zone it was
/// written in, then its place among those of the same millisecond (the number that ends its id).
fn arrival(webhook: &WebhookSummary) -> (Option<jiff::Timestamp>, u64) {
    let counter = webhook.id.rsplit_once('-').and_then(|(_, counter)| counter.parse().ok()).unwrap_or(0);
    (webhook.received_at.parse().ok(), counter)
}

/// The files each webhook has.
const FILES: [&str; 3] = ["json", "detail", "body"];

/// A request to record, with what came of sending it on.
pub struct Caught {
    pub target: String,
    pub target_label: String,
    pub project: String,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub answer: Result<Answer, String>,
    pub duration_ms: u64,
    pub replay_of: Option<String>,
}

/// What the app answered.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub struct WebhookStore {
    dir: PathBuf,
    /// Newest first.
    webhooks: Mutex<Vec<WebhookSummary>>,
    counter: AtomicU64,
    /// How many are kept, as picked in Settings; adding one more deletes the oldest.
    limit: AtomicUsize,
    /// How many bytes of bodies are kept, all together; past it the oldest go too. The newest
    /// is always kept.
    max_bytes: usize,
}

impl WebhookStore {
    pub fn open(dir: PathBuf, limit: usize, max_bytes: usize) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let mut kept = std::collections::HashSet::new();
        let mut webhooks: Vec<WebhookSummary> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .filter_map(|path| {
                let webhook = serde_json::from_str::<WebhookSummary>(&std::fs::read_to_string(&path).ok()?).ok()?;
                kept.insert(path.file_stem()?.to_string_lossy().into_owned());
                Some(webhook)
            })
            .collect();
        // What a crash left of a webhook being kept: without a summary that reads, nothing shows it.
        for path in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|entry| entry.path()) {
            // A webhook's files are `<id>.<extension>`; an unfinished save starts with a dot.
            let id = path.file_name().and_then(|name| name.to_str()).and_then(|name| name.split('.').next()).unwrap_or_default();
            if path.is_file() && !kept.contains(id) {
                let _ = std::fs::remove_file(&path);
            }
        }
        webhooks.sort_by_cached_key(|webhook| std::cmp::Reverse(arrival(webhook)));
        let store = Self { dir, webhooks: Mutex::new(webhooks), counter: AtomicU64::new(0), limit: AtomicUsize::new(limit), max_bytes };
        // Webhooks kept under a higher limit.
        store.prune();
        store
    }

    /// Keep `limit` webhooks from now on, deleting the oldest past it at once.
    pub fn set_limit(&self, limit: usize) {
        self.limit.store(limit, Ordering::Relaxed);
        self.prune();
    }

    /// How many webhooks `set_limit` would delete now.
    pub fn past_limit(&self, limit: usize) -> usize {
        let webhooks = self.webhooks.lock().unwrap();
        webhooks.len() - self.keeps(&webhooks, limit)
    }

    /// How many of `webhooks`, newest first, stay with at most `limit` of them.
    fn keeps(&self, webhooks: &[WebhookSummary], limit: usize) -> usize {
        crate::kept::newest(webhooks.iter().map(|webhook| webhook.size), limit, self.max_bytes)
    }

    /// Delete the oldest webhooks past the limits.
    fn prune(&self) {
        let doomed: Vec<String> = {
            let mut webhooks = self.webhooks.lock().unwrap();
            let keep = self.keeps(&webhooks, self.limit.load(Ordering::Relaxed));
            webhooks.split_off(keep).into_iter().map(|webhook| webhook.id).collect()
        };
        for id in &doomed {
            self.remove_files(id);
        }
    }

    pub fn list(&self) -> Vec<WebhookSummary> {
        self.webhooks.lock().unwrap().clone()
    }

    /// Keep a webhook and return its summary.
    pub fn add(&self, caught: Caught) -> Result<WebhookSummary, String> {
        let now = crate::clock::Stamp::now();
        let id = format!("{}-{}", now.millis(), self.counter.fetch_add(1, Ordering::Relaxed));
        let header = |name: &str| caught.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone());
        let (status, error, response_headers, response_body) = match caught.answer {
            Ok(answer) => {
                let kept = &answer.body[..answer.body.len().min(MAX_ANSWER)];
                (Some(answer.status), None, answer.headers, String::from_utf8_lossy(kept).into_owned())
            }
            Err(error) => (None, Some(error), Vec::new(), String::new()),
        };
        let summary = WebhookSummary {
            id: id.clone(),
            received_at: now.to_string(),
            target: caught.target,
            target_label: caught.target_label,
            project: caught.project,
            method: caught.method,
            path: caught.path,
            content_type: header("content-type").unwrap_or_default(),
            size: caught.body.len(),
            status,
            error,
            duration_ms: caught.duration_ms,
            replay_of: caught.replay_of,
            body_hash: sha1_smol::Sha1::from(&caught.body).digest().to_string(),
        };
        let exchange = Exchange { headers: caught.headers, response_headers, response_body };
        let written = (|| {
            let keep = |extension: &str, bytes: &[u8]| std::fs::write(self.path(&id, extension), bytes).map_err(|e| format!("Couldn't keep the webhook: {e}"));
            keep("body", &caught.body)?;
            keep("detail", &serde_json::to_vec(&exchange).map_err(|e| e.to_string())?)?;
            // The summary last, and whole or not at all: it's what makes the webhook show up after a restart.
            crate::agents::write_atomically(&self.path(&id, "json"), &serde_json::to_string(&summary).map_err(|e| e.to_string())?)
        })();
        if let Err(error) = written {
            // Half a webhook on a full disk is only in the way.
            self.remove_files(&id);
            return Err(error);
        }
        self.webhooks.lock().unwrap().insert(0, summary.clone());
        self.prune();
        Ok(summary)
    }

    pub fn detail(&self, id: &str) -> Result<WebhookDetail, String> {
        let Some(summary) = self.webhooks.lock().unwrap().iter().find(|webhook| webhook.id == id).cloned() else {
            return Err(NOT_FOUND.into());
        };
        let json = std::fs::read(self.path(id, "detail")).map_err(|_| NOT_FOUND.to_string())?;
        let exchange: Exchange = serde_json::from_slice(&json).map_err(|_| "This webhook could not be read.".to_string())?;
        let body = self.body(id)?;
        Ok(WebhookDetail {
            summary,
            headers: exchange.headers,
            body: String::from_utf8_lossy(&body).into_owned(),
            response_headers: exchange.response_headers,
            response_body: exchange.response_body,
        })
    }

    /// The request's body exactly as it came, for a replay.
    pub fn body(&self, id: &str) -> Result<Vec<u8>, String> {
        std::fs::read(self.path(id, "body")).map_err(|_| NOT_FOUND.to_string())
    }

    pub fn delete(&self, id: &str) {
        self.remove_files(id);
        self.webhooks.lock().unwrap().retain(|webhook| webhook.id != id);
    }

    fn remove_files(&self, id: &str) {
        for extension in FILES {
            let _ = std::fs::remove_file(self.path(id, extension));
        }
    }

    /// Delete those `doomed` picks; returns how many went.
    pub fn delete_where(&self, doomed: impl Fn(&WebhookSummary) -> bool) -> usize {
        let ids: Vec<String> = self.list().into_iter().filter(|webhook| doomed(webhook)).map(|webhook| webhook.id).collect();
        for id in &ids {
            self.delete(id);
        }
        ids.len()
    }

    fn path(&self, id: &str, extension: &str) -> PathBuf {
        let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        self.dir.join(format!("{safe}.{extension}"))
    }
}

const NOT_FOUND: &str = "There's no caught webhook with that id.";

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-webhooks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn caught(path: &str, answer: Result<Answer, String>) -> Caught {
        Caught {
            target: "project:shop".into(),
            target_label: "Shop".into(),
            project: "Shop".into(),
            method: "POST".into(),
            path: path.into(),
            headers: vec![("content-type".into(), "application/x-www-form-urlencoded".into())],
            body: b"id=tr_WDqYK6vllg".to_vec(),
            answer,
            duration_ms: 12,
            replay_of: None,
        }
    }

    #[test]
    fn keeps_the_request_and_the_apps_answer_across_a_restart() {
        let dir = folder("restart");
        let store = WebhookStore::open(dir.clone(), 100, usize::MAX);
        let ok = store.add(caught("/webhooks/mollie", Ok(Answer { status: 200, headers: vec![], body: b"OK".to_vec() }))).unwrap();
        let failed = store.add(caught("/webhooks/mollie", Err("Nothing answers at http://127.0.0.1:8101.".into()))).unwrap();

        let reopened = WebhookStore::open(dir, 100, usize::MAX);
        let ids: Vec<String> = reopened.list().into_iter().map(|webhook| webhook.id).collect();
        assert_eq!(ids, [failed.id.clone(), ok.id.clone()], "newest first");
        let detail = reopened.detail(&ok.id).unwrap();
        assert_eq!(detail.summary.status, Some(200));
        assert_eq!(detail.summary.content_type, "application/x-www-form-urlencoded");
        assert_eq!(detail.body, "id=tr_WDqYK6vllg");
        assert_eq!(detail.response_body, "OK");
        assert_eq!(reopened.body(&ok.id).unwrap(), b"id=tr_WDqYK6vllg");
        assert_eq!(reopened.detail(&failed.id).unwrap().summary.error.as_deref(), Some("Nothing answers at http://127.0.0.1:8101."));
    }

    #[test]
    fn the_same_body_shows_and_webhooks_from_before_that_was_noted_still_load() {
        let dir = folder("same-body");
        let store = WebhookStore::open(dir.clone(), 100, usize::MAX);
        let (one, two) = (store.add(caught("/a", Err("Off.".into()))).unwrap(), store.add(caught("/b", Err("Off.".into()))).unwrap());
        assert!(!one.body_hash.is_empty() && one.body_hash == two.body_hash);
        let old = r#"{"id": "1-0", "received_at": "2026-12-25T10:00:00+01:00", "target": "project:shop", "target_label": "Shop", "project": "Shop",
            "method": "POST", "path": "/a", "content_type": "", "size": 3, "status": 500, "error": null, "duration_ms": 5}"#;
        std::fs::write(dir.join("1-0.json"), old).unwrap();
        let oldest = WebhookStore::open(dir, 100, usize::MAX).list().pop().unwrap();
        assert_eq!((oldest.id.as_str(), oldest.body_hash.as_str(), oldest.app_failed()), ("1-0", "", true));
    }

    #[test]
    fn what_a_crash_left_of_a_webhook_being_kept_is_cleared_when_the_store_opens() {
        let dir = folder("crash");
        let store = WebhookStore::open(dir.clone(), 100, usize::MAX);
        let ok = store.add(caught("/webhooks/mollie", Ok(Answer { status: 200, headers: vec![], body: b"OK".to_vec() }))).unwrap();
        // One cut off before its summary, one with its summary cut short, and an unfinished save.
        std::fs::write(dir.join("1-7.body"), "id=tr_1").unwrap();
        std::fs::write(dir.join("1-8.body"), "id=tr_2").unwrap();
        std::fs::write(dir.join("1-8.json"), r#"{"id": "1-8", "recei"#).unwrap();
        std::fs::write(dir.join(".1-9.json.1-1.tmp"), "{").unwrap();

        let reopened = WebhookStore::open(dir.clone(), 100, usize::MAX);

        assert_eq!(reopened.list().into_iter().map(|webhook| webhook.id).collect::<Vec<_>>(), std::slice::from_ref(&ok.id));
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [format!("{}.body", ok.id), format!("{}.detail", ok.id), format!("{}.json", ok.id)], "only the webhook that shows is kept");
    }

    #[test]
    fn the_file_read_at_start_holds_only_the_summary_and_the_body_is_kept_once() {
        let dir = folder("small");
        let store = WebhookStore::open(dir.clone(), 100, usize::MAX);
        let mut big = caught("/webhooks/mollie", Ok(Answer { status: 200, headers: vec![], body: b"OK".to_vec() }));
        big.body = vec![b'x'; 1024 * 1024];
        let kept = store.add(big).unwrap();

        let size = |extension: &str| std::fs::metadata(dir.join(format!("{}.{extension}", kept.id))).unwrap().len();
        assert!(size("json") < 1024, "the summary is small: {} bytes", size("json"));
        assert!(size("detail") < 1024, "the detail leaves the body out: {} bytes", size("detail"));
        assert_eq!(size("body"), 1024 * 1024);
        let reopened = WebhookStore::open(dir, 100, usize::MAX);
        assert_eq!(reopened.list()[0].size, 1024 * 1024);
        assert_eq!(reopened.detail(&kept.id).unwrap().body.len(), 1024 * 1024, "the detail reads the body from its own file");
    }

    #[test]
    fn only_the_newest_are_kept_and_the_older_ones_files_go() {
        let dir = folder("limit");
        let store = WebhookStore::open(dir.clone(), 2, usize::MAX);
        let oldest = store.add(caught("/1", Err("down".into()))).unwrap();
        let middle = store.add(caught("/2", Err("down".into()))).unwrap();
        let newest = store.add(caught("/3", Err("down".into()))).unwrap();

        let paths: Vec<String> = store.list().into_iter().map(|webhook| webhook.path).collect();
        assert_eq!(paths, ["/3", "/2"]);
        for extension in FILES {
            assert!(!dir.join(format!("{}.{extension}", oldest.id)).exists(), "the oldest one's .{extension} is deleted");
        }
        assert!(dir.join(format!("{}.body", middle.id)).exists());
        let reopened: Vec<String> = WebhookStore::open(dir, 2, usize::MAX).list().into_iter().map(|webhook| webhook.id).collect();
        assert_eq!(reopened, [newest.id, middle.id]);
    }

    #[test]
    fn a_lower_limit_deletes_as_many_of_the_oldest_as_it_said_and_a_higher_one_none() {
        let dir = folder("limit-change");
        let store = WebhookStore::open(dir.clone(), 4, usize::MAX);
        for path in ["/1", "/2", "/3", "/4"] {
            store.add(caught(path, Err("down".into()))).unwrap();
        }
        let paths = |store: &WebhookStore| store.list().into_iter().map(|webhook| webhook.path).collect::<Vec<_>>();
        assert_eq!((store.past_limit(10), store.past_limit(3)), (0, 1));
        store.set_limit(10);
        assert_eq!(paths(&store).len(), 4);
        store.set_limit(3);
        assert_eq!(paths(&store), ["/4", "/3", "/2"]);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3 * FILES.len(), "their files are gone too");
        assert_eq!(paths(&WebhookStore::open(dir, 1, usize::MAX)), ["/4"], "and one lowered just before Vixen closed holds when it opens");
    }

    #[test]
    fn past_the_byte_budget_the_oldest_go_but_the_newest_is_always_kept() {
        let dir = folder("bytes");
        let store = WebhookStore::open(dir.clone(), 100, 40);
        let sized = |path: &str, size: usize| Caught { body: vec![b'x'; size], ..caught(path, Err("down".into())) };
        store.add(sized("/1", 20)).unwrap();
        store.add(sized("/2", 20)).unwrap();
        let paths = |store: &WebhookStore| store.list().into_iter().map(|webhook| webhook.path).collect::<Vec<_>>();
        assert_eq!(paths(&store), ["/2", "/1"], "40 bytes fit");
        store.add(sized("/3", 20)).unwrap();
        assert_eq!(paths(&store), ["/3", "/2"]);
        store.add(sized("/big", 100)).unwrap();
        assert_eq!(paths(&store), ["/big"], "one bigger than the budget is still kept, alone");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3, "the others' files are gone");
    }

    #[test]
    fn a_webhook_that_cant_be_written_is_not_listed() {
        let dir = folder("unwritable");
        let store = WebhookStore::open(dir.clone(), 100, usize::MAX);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let added = store.add(caught("/a", Err("down".into())));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(added.unwrap_err().starts_with("Couldn't keep the webhook"));
        assert!(store.list().is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no half-written files");
    }

    #[test]
    fn deleting_some_leaves_the_others() {
        let store = WebhookStore::open(folder("delete"), 100, usize::MAX);
        let first = store.add(caught("/a", Err("down".into()))).unwrap();
        store.add(caught("/b", Err("down".into()))).unwrap();
        assert_eq!(store.delete_where(|webhook| webhook.path == "/b"), 1);
        assert_eq!(store.list().len(), 1);
        store.delete(&first.id);
        assert!(store.list().is_empty());
        assert!(store.detail(&first.id).is_err());
    }

    #[test]
    fn webhooks_from_another_time_zone_keep_their_order_when_opened_again() {
        let dir = std::env::temp_dir().join(format!("vixen-webhooks-zones-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (id, at) in [("1-0", "2026-12-26T14:30:00+01:00"), ("2-0", "2026-12-26T09:00:00-05:00")] {
            let webhook = WebhookSummary {
                id: id.into(),
                received_at: at.into(),
                target: "project:p".into(),
                target_label: "Shop".into(),
                project: "Shop".into(),
                method: "POST".into(),
                path: "/".into(),
                content_type: String::new(),
                size: 0,
                status: None,
                error: None,
                duration_ms: 0,
                replay_of: None,
                body_hash: String::new(),
            };
            std::fs::write(dir.join(format!("{id}.json")), serde_json::to_string(&webhook).unwrap()).unwrap();
        }
        let ids: Vec<String> = WebhookStore::open(dir.clone(), 1, usize::MAX).list().into_iter().map(|webhook| webhook.id).collect();
        assert_eq!(ids, ["2-0"], "the one that came last is kept");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

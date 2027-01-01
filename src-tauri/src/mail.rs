use base64::Engine;
use mail_parser::{AddressList, Message, MessageParser};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// What the inbox list shows. Stored next to the raw `.eml` as `<id>.json`.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct MailSummary {
    pub id: String,
    pub from: String,
    pub to: Vec<String>,
    pub envelope_to: Vec<String>,
    pub subject: String,
    pub preview: String,
    pub received_at: String,
    pub size: usize,
    pub has_attachments: bool,
    pub read: bool,
    /// The SMTP username the sending app signed in with; each agent's app gets its own.
    #[serde(default)]
    pub smtp_user: Option<String>,
    /// The project it came from, named when it arrived; None for apps that didn't sign in.
    #[serde(default)]
    pub inbox: Option<String>,
}

#[derive(Debug, Serialize, ts_rs::TS)]
pub struct Attachment {
    pub index: usize,
    pub name: String,
    pub content_type: String,
    pub size: usize,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct MailDetail {
    pub summary: MailSummary,
    pub cc: Vec<String>,
    pub html: Option<String>,
    pub text: Option<String>,
    pub headers: Vec<(String, String)>,
    pub attachments: Vec<Attachment>,
    pub source: String,
    /// The addresses the HTML links to, once each, in order.
    pub links: Vec<String>,
    /// What common mail apps will get wrong.
    pub issues: Vec<crate::mail_check::Issue>,
}

/// How many bytes of caught mail are kept in all; past it the oldest mails go. One mail may be
/// up to 50 MB.
const MAX_KEPT_BYTES: usize = 500 * 1024 * 1024;

/// How many characters of a mail's body a search looks through; only a mail that carries a
/// file as its text comes near.
const MAX_SEARCHED: usize = 1_000_000;

/// Kinds of file that run a program, install something or point at one when opened, so an
/// attachment of these kinds is only ever saved, never opened for the user.
const RISKY_TO_OPEN: &[&str] = &[
    "app",
    "command",
    "tool",
    "terminal",
    "pkg",
    "mpkg",
    "jar",
    "fileloc",
    "webloc",
    "inetloc",
    "url",
    "workflow",
    "action",
    "prefpane",
    "mobileconfig",
    "scpt",
    "scptd",
    "applescript",
    "sh",
    "zsh",
    "bash",
    "csh",
    "ksh",
    "py",
    "rb",
    "pl",
];

/// Names the inbox for an SMTP username, or None to use the username itself.
pub type InboxNamer = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The caught mails, kept on disk so they survive a restart.
pub struct MailStore {
    dir: PathBuf,
    mails: Mutex<Vec<MailSummary>>,
    counter: AtomicU64,
    /// What a search looks through in each mail's body, by id, once a search read it. Taken
    /// after `mails` or on its own, never before it.
    bodies: Mutex<HashMap<String, Arc<str>>>,
    namer: OnceLock<InboxNamer>,
    /// How many mails are kept, as picked in Settings; older ones are deleted as new ones arrive.
    limit: AtomicUsize,
    /// How many bytes of mail are kept; the newest mail stays whatever its size.
    max_bytes: usize,
}

/// Remove the files in `dir` whose mail has no summary that reads, named in `kept`: what a
/// crash left of a mail being caught, or of a summary being saved. Nothing would ever show them.
fn remove_files_without_summary(dir: &Path, kept: &std::collections::HashSet<std::ffi::OsString>) {
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()) {
        // A mail's files are `<id>.eml` and `<id>.json`; an unfinished save starts with a dot.
        let id = path.file_name().and_then(|name| name.to_str()).and_then(|name| name.split('.').next()).unwrap_or_default();
        if path.is_file() && !kept.contains(std::ffi::OsStr::new(id)) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Whether `mail` is in `inbox`: None means every inbox, and "" the mail of apps that didn't sign in.
pub fn in_inbox(mail: &MailSummary, inbox: Option<&str>) -> bool {
    inbox.is_none_or(|inbox| mail.inbox.as_deref().unwrap_or_default() == inbox)
}

impl MailStore {
    #[cfg(test)]
    pub fn open(dir: PathBuf) -> Self {
        Self::open_keeping(dir, crate::config::DEFAULT_KEPT)
    }

    /// The mails in `dir`, of which at most `limit` are kept.
    pub fn open_keeping(dir: PathBuf, limit: usize) -> Self {
        Self::open_limited(dir, limit, MAX_KEPT_BYTES)
    }

    /// `open_keeping`, with at most `max_bytes` bytes of them.
    fn open_limited(dir: PathBuf, limit: usize, max_bytes: usize) -> Self {
        let _ = std::fs::create_dir_all(&dir);

        let mut kept = std::collections::HashSet::new();
        let mut mails: Vec<MailSummary> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .filter_map(|path| {
                let mail = serde_json::from_str::<MailSummary>(&std::fs::read_to_string(&path).ok()?).ok()?;
                kept.insert(path.file_stem()?.to_os_string());
                Some(mail)
            })
            // Mail caught before inboxes goes in the inbox of the name its app signed in with.
            .map(|mail| MailSummary { inbox: mail.inbox.clone().or_else(|| mail.smtp_user.clone()), ..mail })
            .collect();
        remove_files_without_summary(&dir, &kept);
        // Newest first, by the moment it came: the text's offset changes with the clocks.
        mails.sort_by_key(|mail| std::cmp::Reverse(arrival(mail)));

        let store = Self {
            dir,
            mails: Mutex::new(mails),
            counter: AtomicU64::new(0),
            bodies: Mutex::new(HashMap::new()),
            namer: OnceLock::new(),
            limit: AtomicUsize::new(limit),
            max_bytes,
        };
        // Mail caught before there was a limit, or under a higher one.
        store.prune();
        store
    }

    /// Keep `limit` mails from now on, deleting the oldest past it at once.
    pub fn set_limit(&self, limit: usize) {
        self.limit.store(limit, Ordering::Relaxed);
        self.prune();
    }

    /// How many mails `set_limit` would delete now.
    pub fn past_limit(&self, limit: usize) -> usize {
        let mails = self.mails.lock().unwrap();
        mails.len() - self.keeps(&mails, limit)
    }

    /// How many of `mails`, newest first, stay with at most `limit` of them.
    fn keeps(&self, mails: &[MailSummary], limit: usize) -> usize {
        crate::kept::newest(mails.iter().map(|mail| mail.size), limit, self.max_bytes)
    }

    /// Delete the oldest mails past the limits.
    fn prune(&self) {
        let doomed: Vec<String> = {
            let mut mails = self.mails.lock().unwrap();
            let keep = self.keeps(&mails, self.limit.load(Ordering::Relaxed));
            mails.split_off(keep).into_iter().map(|mail| mail.id).collect()
        };
        for id in &doomed {
            self.remove_files(id);
        }
    }

    /// Set how SMTP usernames become inbox names; the first call wins.
    pub fn name_inboxes_with(&self, namer: InboxNamer) {
        let _ = self.namer.set(namer);
    }

    pub fn list(&self) -> Vec<MailSummary> {
        self.mails.lock().unwrap().clone()
    }

    /// The ids of the mails whose body says `query`, newest first, whatever the capitals and
    /// line breaks. An empty query finds nothing.
    pub fn search_bodies(&self, query: &str) -> Vec<String> {
        let query = collapse_whitespace(query).to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let ids: Vec<String> = self.mails.lock().unwrap().iter().map(|mail| mail.id.clone()).collect();
        let found: Vec<String> = ids.into_iter().filter(|id| self.searched_body(id).is_some_and(|body| body.contains(&query))).collect();
        // A mail deleted while it was read would keep its text here for good.
        let mails = self.mails.lock().unwrap();
        let there: std::collections::HashSet<&str> = mails.iter().map(|mail| mail.id.as_str()).collect();
        self.bodies.lock().unwrap().retain(|id, _| there.contains(id.as_str()));
        found.into_iter().filter(|id| there.contains(id.as_str())).collect()
    }

    /// A mail's body as a search reads it. Kept, so only the first search reads every mail from disk.
    fn searched_body(&self, id: &str) -> Option<Arc<str>> {
        if let Some(body) = self.bodies.lock().unwrap().get(id) {
            return Some(body.clone());
        }
        let body: Arc<str> = searchable(&MessageParser::new().parse(&self.raw(id).ok()?)?).into();
        self.bodies.lock().unwrap().insert(id.to_string(), body.clone());
        Some(body)
    }

    pub fn unread_count(&self) -> usize {
        self.mails.lock().unwrap().iter().filter(|mail| !mail.read).count()
    }

    /// Store one message received over SMTP and return its summary.
    pub fn add(&self, raw: Vec<u8>, envelope_to: Vec<String>, smtp_user: Option<String>) -> std::io::Result<MailSummary> {
        let now = crate::clock::Stamp::now();
        let id = format!("{}-{}", now.millis(), self.counter.fetch_add(1, Ordering::Relaxed));

        let parsed = MessageParser::new().parse(&raw);
        let inbox = smtp_user.as_deref().map(|user| self.namer.get().and_then(|namer| namer(user)).unwrap_or_else(|| user.to_string()));
        let summary = MailSummary {
            id: id.clone(),
            from: parsed.as_ref().and_then(mail_parser::Message::from).map(|list| first_address(&list)).unwrap_or_default(),
            to: parsed.as_ref().and_then(mail_parser::Message::to).map(|list| addresses(&list)).filter(|list| !list.is_empty()).unwrap_or_else(|| envelope_to.clone()),
            envelope_to,
            subject: parsed.as_ref().and_then(|message| message.subject()).unwrap_or("(no subject)").to_string(),
            preview: parsed.as_ref().and_then(|message| message.body_preview(160)).map(|preview| collapse_whitespace(&preview)).unwrap_or_default(),
            received_at: now.to_string(),
            size: raw.len(),
            has_attachments: parsed.as_ref().is_some_and(|message| message.attachments().len() > 0),
            read: false,
            smtp_user,
            inbox,
        };

        std::fs::write(self.eml_path(&id), &raw)?;
        if let Err(error) = self.write_summary(&summary) {
            // A mail without its summary never shows up: only in the way.
            let _ = std::fs::remove_file(self.eml_path(&id));
            return Err(error);
        }
        self.mails.lock().unwrap().insert(0, summary.clone());
        self.prune();

        Ok(summary)
    }

    pub fn detail(&self, id: &str) -> Result<MailDetail, String> {
        let summary = self.mark_read(id)?;
        self.parse(summary)
    }

    /// The mail without marking it read: for agents and the HTTP API, which aren't the user looking.
    pub fn peek(&self, id: &str) -> Result<MailDetail, String> {
        let summary = self.mails.lock().unwrap().iter().find(|mail| mail.id == id).cloned().ok_or("Mail not found")?;
        self.parse(summary)
    }

    /// The mail exactly as it came, byte for byte: `MailDetail::source` is text for showing.
    pub fn source(&self, id: &str) -> Result<Vec<u8>, String> {
        if !self.mails.lock().unwrap().iter().any(|mail| mail.id == id) {
            return Err("Mail not found".into());
        }
        self.raw(id)
    }

    fn parse(&self, summary: MailSummary) -> Result<MailDetail, String> {
        let id = summary.id.clone();
        let raw = self.raw(&id)?;
        let message = MessageParser::new().parse(&raw).ok_or("This mail could not be parsed")?;

        let sent_html = message.body_html(0);
        // mail-parser offers the HTML as text when there's no plain-text part, so look at the part's kind.
        let has_text = message.text_body().any(|part| matches!(part.kind(), mail_parser::PartKind::Text));
        let issues = crate::mail_check::compatibility(sent_html.as_deref(), has_text);
        let html = sent_html.map(|html| inline_cid_images(&message, &html));
        let text = message.body_text(0).map(std::borrow::Cow::into_owned);
        Ok(MailDetail {
            issues,
            // A plain-text mail has no links to click, but the addresses in it work the same.
            // mail-parser makes HTML of plain text too, so look at the parts' kinds.
            links: if message.html_body().any(|part| matches!(part.kind(), mail_parser::PartKind::Html)) {
                html.as_deref().map(links).unwrap_or_default()
            } else {
                text.as_deref().map(text_links).unwrap_or_default()
            },
            cc: message.cc().map(|list| addresses(&list)).unwrap_or_default(),
            html,
            text,
            headers: message.headers().iter().map(|header| (header.raw_name().to_string(), collapse_whitespace(&String::from_utf8_lossy(header.raw_value())))).collect(),
            attachments: message
                .attachments()
                .enumerate()
                .map(|(index, part)| Attachment {
                    index,
                    name: part.attachment_name().map(str::to_string).unwrap_or_else(|| format!("attachment-{}", index + 1)),
                    content_type: part
                        .content_type()
                        .map(|ct| format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("octet-stream")))
                        .unwrap_or_else(|| "application/octet-stream".into()),
                    size: part.decoded_len(),
                })
                .collect(),
            source: String::from_utf8_lossy(&raw).into_owned(),
            summary,
        })
    }

    /// Write an attachment to `target_dir` and return the file's path.
    pub fn export_attachment(&self, id: &str, index: usize, target_dir: &Path) -> Result<PathBuf, String> {
        let raw = self.raw(id)?;
        let message = MessageParser::new().parse(&raw).ok_or("This mail could not be parsed")?;
        let part = message.attachments().nth(index).ok_or("Attachment not found")?;

        let name = part.attachment_name().map(sanitize_file_name).unwrap_or_else(|| format!("attachment-{}", index + 1));
        let path = unique_path(target_dir, &name);

        std::fs::create_dir_all(target_dir).map_err(|e| e.to_string())?;
        std::fs::write(&path, part.decoded()).map_err(|e| e.to_string())?;

        Ok(path)
    }

    /// `export_attachment` for opening it: refuses kinds of file that would run something.
    pub fn attachment_to_open(&self, id: &str, index: usize, target_dir: &Path) -> Result<PathBuf, String> {
        let raw = self.raw(id)?;
        let message = MessageParser::new().parse(&raw).ok_or("This mail could not be parsed")?;
        let part = message.attachments().nth(index).ok_or("Attachment not found")?;
        let name = part.attachment_name().map(sanitize_file_name).unwrap_or_default();
        if is_risky_to_open(&name) {
            return Err(format!("“{name}” could run a program, so Vixen won't open it. Save it and look at it in Finder instead."));
        }
        self.export_attachment(id, index, target_dir)
    }

    pub fn delete(&self, id: &str) {
        // Off the list first: marking it read meanwhile would write its summary back, and the next start would show it again.
        self.mails.lock().unwrap().retain(|mail| mail.id != id);
        self.remove_files(id);
    }

    /// Remove a mail's files, its summary first: a crash in between leaves only the `.eml`,
    /// which the next `open` clears, never a summary that shows a mail that's gone.
    fn remove_files(&self, id: &str) {
        let _ = std::fs::remove_file(self.summary_path(id));
        let _ = std::fs::remove_file(self.eml_path(id));
        self.bodies.lock().unwrap().remove(id);
    }

    /// Delete the mail in `inbox`, or all mail with None.
    pub fn clear(&self, inbox: Option<&str>) {
        let ids: Vec<String> = self.list().into_iter().filter(|mail| in_inbox(mail, inbox)).map(|mail| mail.id).collect();
        for id in ids {
            self.delete(&id);
        }
    }

    /// Mark the mail in `inbox` read, or all mail with None. Returns what changed, for
    /// `save_read`, which takes a while for a lot of mail.
    #[must_use]
    pub fn mark_all_read(&self, inbox: Option<&str>) -> Vec<String> {
        let mut mails = self.mails.lock().unwrap();
        let unread = mails.iter_mut().filter(|mail| !mail.read && in_inbox(mail, inbox));
        unread
            .map(|mail| {
                mail.read = true;
                mail.id.clone()
            })
            .collect()
    }

    /// Save that the mails `ids` were read.
    pub fn save_read(&self, ids: &[String]) {
        for id in ids {
            // Taken for each, so mail that arrives meanwhile hardly waits. Held while writing: a
            // mail deleted meanwhile is off the list, and doesn't get its file back.
            let mails = self.mails.lock().unwrap();
            if let Some(mail) = mails.iter().find(|mail| mail.id == *id) {
                let _ = self.write_summary(mail);
            }
        }
    }

    fn mark_read(&self, id: &str) -> Result<MailSummary, String> {
        let mut mails = self.mails.lock().unwrap();
        let mail = mails.iter_mut().find(|mail| mail.id == id).ok_or("Mail not found")?;

        if !mail.read {
            mail.read = true;
            let _ = self.write_summary(mail);
        }

        Ok(mail.clone())
    }

    fn raw(&self, id: &str) -> Result<Vec<u8>, String> {
        std::fs::read(self.eml_path(id)).map_err(|_| "Mail not found".to_string())
    }

    fn write_summary(&self, summary: &MailSummary) -> std::io::Result<()> {
        let json = serde_json::to_string(summary)?;
        // The summary is what makes the mail show up: never half of one.
        crate::agents::write_atomically(&self.summary_path(&summary.id), &json).map_err(std::io::Error::other)
    }

    fn eml_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{}.eml", sanitize_file_name(id)))
    }

    fn summary_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{}.json", sanitize_file_name(id)))
    }
}

/// When a mail came, for ordering: the instant, then its place among mails of the same
/// millisecond (the number after the dash in its id).
fn arrival(mail: &MailSummary) -> (Option<jiff::Timestamp>, u64) {
    let counter = mail.id.rsplit_once('-').and_then(|(_, counter)| counter.parse().ok()).unwrap_or(0);
    (mail.received_at.parse().ok(), counter)
}

/// The addresses an HTML body links to, once each, in order. Same-page anchors are left out.
pub fn links(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut rest = 0;
    while let Some(at) = lower[rest..].find("href=") {
        let start = rest + at + 5;
        let quote = html[start..].chars().next();
        let value: String = match quote {
            Some(q @ ('"' | '\'')) => html[start + 1..].split(q).next().unwrap_or_default().to_string(),
            _ => html[start..].split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or_default().to_string(),
        };
        let value = crate::engine::tools::decode_entities(&value);
        if !value.is_empty() && !value.starts_with('#') && !found.contains(&value) {
            found.push(value);
        }
        rest = start;
    }
    found
}

/// The web addresses written in a plain-text body, once each, in order, without the
/// punctuation that ends the sentence around them.
pub fn text_links(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"')) {
        let Some(at) = ["http://", "https://"].into_iter().filter_map(|scheme| word.find(scheme)).min() else { continue };
        let link = word[at..].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'']);
        if link.len() > "https://".len() && !found.iter().any(|seen| seen == link) {
            found.push(link.to_string());
        }
    }
    found
}

fn format_mailbox(name: Option<&str>, address: Option<&str>) -> String {
    match (name, address) {
        (Some(name), Some(address)) if !name.is_empty() => format!("{name} <{address}>"),
        (_, Some(address)) => address.to_string(),
        (Some(name), None) => name.to_string(),
        (None, None) => String::new(),
    }
}

fn first_address(list: &AddressList) -> String {
    list.first().map(|mailbox| format_mailbox(mailbox.name(), mailbox.address())).unwrap_or_default()
}

fn addresses(list: &AddressList) -> Vec<String> {
    list.mailboxes().map(|mailbox| format_mailbox(mailbox.name(), mailbox.address())).collect()
}

/// Inline images reference their part as `cid:…`; swap those for data URIs so
/// the preview shows them without a server.
fn inline_cid_images(message: &Message, html: &str) -> String {
    let mut html = html.to_string();

    for part in message.attachments().chain(message.other_parts()) {
        let Some(content_id) = part.content_id() else {
            continue;
        };
        let content_type = part.content_type().map(|ct| format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("octet-stream"))).unwrap_or_else(|| "application/octet-stream".into());
        let data = base64::engine::general_purpose::STANDARD.encode(part.decoded());

        html = replace_cid(&html, content_id, &format!("data:{content_type};base64,{data}"));
    }

    html
}

/// `html` with each whole `cid:{content_id}` reference swapped for `with`: the id must end where
/// the value does, so `cid:logo` leaves `cid:logo2` alone, and an empty id matches nothing.
fn replace_cid(html: &str, content_id: &str, with: &str) -> String {
    if content_id.is_empty() {
        return html.to_string();
    }
    let reference = format!("cid:{content_id}");
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(&reference) {
        let after = &rest[at + reference.len()..];
        let whole = after.chars().next().is_none_or(|next| matches!(next, '"' | '\'' | '>' | ')') || next.is_whitespace());
        out.push_str(&rest[..at]);
        out.push_str(if whole { with } else { &reference });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Whether opening a file of this name could run something.
fn is_risky_to_open(name: &str) -> bool {
    Path::new(name.trim_end_matches(['.', ' ']))
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| RISKY_TO_OPEN.contains(&extension.to_ascii_lowercase().as_str()))
}

/// The words of a mail's plain text and of what its HTML shows, in lower case on one line: the
/// two versions may say different things.
fn searchable(message: &Message) -> String {
    let mut words = String::new();
    for part in message.text_body().chain(message.html_body()) {
        let text = match part.kind() {
            mail_parser::PartKind::Text => part.text().map(std::borrow::Cow::into_owned),
            mail_parser::PartKind::Html => part.text().map(|html| mail_parser::html_to_text(&html)),
            _ => None,
        };
        // A mail with only one version offers it as both.
        let text = collapse_whitespace(&text.unwrap_or_default()).to_lowercase();
        if !words.contains(&text) {
            words.push_str(&text);
            words.push('\n');
        }
    }
    words.chars().take(MAX_SEARCHED).collect()
}

fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c }).collect();
    let trimmed = cleaned.trim_start_matches('.').trim();

    if trimmed.is_empty() { "attachment".into() } else { trimmed.to_string() }
}

/// `report.pdf`, then `report (1).pdf`, … so a save never overwrites a file.
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }

    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let extension = path.extension().and_then(|s| s.to_str());

    (1..=u32::MAX)
        .map(|n| match extension {
            Some(ext) => dir.join(format!("{stem} ({n}).{ext}")),
            None => dir.join(format!("{stem} ({n})")),
        })
        .find(|path| !path.exists())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(subject: &str) -> Vec<u8> {
        format!("From: shop@example.com\r\nTo: ann@example.com\r\nSubject: {subject}\r\n\r\nHello").into_bytes()
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-mail-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_plain_text_mail_lists_the_addresses_written_in_it() {
        let store = MailStore::open(folder("text-links"));
        let body = "Welcome!\r\nConfirm your address: http://127.0.0.1:8101/confirm?token=t-77.\r\nOr see https://shop.test/help (any time), http://127.0.0.1:8101/confirm?token=t-77 again.";
        let raw = format!("From: shop@example.com\r\nTo: ann@example.com\r\nSubject: Confirm\r\n\r\n{body}").into_bytes();
        let summary = store.add(raw, vec![], None).unwrap();
        assert_eq!(store.peek(&summary.id).unwrap().links, ["http://127.0.0.1:8101/confirm?token=t-77", "https://shop.test/help"]);
    }

    #[test]
    fn mail_goes_to_the_inbox_of_the_name_its_app_signed_in_as() {
        let store = MailStore::open(folder("inboxes"));
        store.name_inboxes_with(Box::new(|user| (user == "agent-fix-login").then(|| "Shop".to_string())));

        let agent = store.add(raw("From an agent"), vec![], Some("agent-fix-login".into())).unwrap();
        let named = store.add(raw("From the blog"), vec![], Some("blog".into())).unwrap();
        let anonymous = store.add(raw("From anywhere"), vec![], None).unwrap();

        assert_eq!(agent.inbox.as_deref(), Some("Shop"));
        assert_eq!(named.inbox.as_deref(), Some("blog"));
        assert_eq!(anonymous.inbox, None);
    }

    #[test]
    fn clearing_or_reading_an_inbox_leaves_the_others_alone() {
        let store = MailStore::open(folder("scoped"));
        store.add(raw("Shop 1"), vec![], Some("shop".into())).unwrap();
        store.add(raw("Shop 2"), vec![], Some("shop".into())).unwrap();
        store.add(raw("Blog"), vec![], Some("blog".into())).unwrap();
        store.add(raw("Nobody"), vec![], None).unwrap();

        store.save_read(&store.mark_all_read(Some("shop")));
        assert_eq!(store.unread_count(), 2);
        store.clear(Some(""));
        let left: Vec<String> = store.list().into_iter().map(|mail| mail.subject).collect();
        assert_eq!(left, ["Blog", "Shop 2", "Shop 1"]);
        store.clear(None);
        assert!(store.list().is_empty());
    }

    #[test]
    fn mail_caught_before_inboxes_still_loads_into_the_inbox_it_signed_in_as() {
        let dir = folder("old");
        std::fs::create_dir_all(&dir).unwrap();
        let old = r#"{"id":"1-0","from":"shop@example.com","to":["ann@example.com"],"envelope_to":["ann@example.com"],"subject":"Old","preview":"Hi","received_at":"2026-12-01T10:00:00Z","size":10,"has_attachments":false,"read":true,"smtp_user":"agent-fix-login"}"#;
        std::fs::write(dir.join("1-0.json"), old).unwrap();
        std::fs::write(dir.join("1-0.eml"), raw("Old")).unwrap();

        let mails = MailStore::open(dir).list();

        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].inbox.as_deref(), Some("agent-fix-login"));
    }

    #[test]
    fn an_inline_image_replaces_only_its_own_cid_reference() {
        let html = r#"<img src="cid:logo"><img src='cid:logo2'><td style="background:url(cid:logo)"><img src="cid:other">"#;
        assert_eq!(replace_cid(html, "logo", "data:x"), r#"<img src="data:x"><img src='cid:logo2'><td style="background:url(data:x)"><img src="cid:other">"#);
        assert_eq!(replace_cid(html, "", "data:x"), html, "an empty id matches nothing");
    }

    #[test]
    fn an_inline_image_is_shown_where_the_html_refers_to_it() {
        let store = MailStore::open(folder("cid"));
        let raw = b"Subject: Logo\r\nContent-Type: multipart/related; boundary=x\r\n\r\n--x\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:logo\"><img src=\"cid:logo2\">\r\n--x\r\nContent-Type: image/png\r\nContent-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\naGk=\r\n--x--\r\n";
        let summary = store.add(raw.to_vec(), vec![], None).unwrap();
        let html = store.peek(&summary.id).unwrap().html.unwrap();
        assert!(html.contains("src=\"data:image/png;base64,aGk=\"") && html.contains("src=\"cid:logo2\""), "{html}");
    }

    #[test]
    fn a_search_finds_words_deep_in_the_body_whatever_their_capitals_line_breaks_and_encoding() {
        let store = MailStore::open(folder("search"));
        let long = format!("Subject: Order\r\n\r\n{}\r\nYour voucher is\r\nPLUM-77.", "Thank you. ".repeat(100));
        let order = store.add(long.into_bytes(), vec![], None).unwrap();
        assert!(!order.preview.contains("voucher"), "past what the list shows");
        // "Zoë" as quoted-printable, in HTML with a tag inside the sentence.
        let html = "Subject: Lunch\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<style>.voucher{}</style><p>Meet with <b>Zo=C3=AB</b> at noon</p>";
        let lunch = store.add(html.as_bytes().to_vec(), vec![], None).unwrap();

        assert_eq!(store.search_bodies("voucher is plum-77"), std::slice::from_ref(&order.id), "not the style sheet's word");
        assert_eq!(store.search_bodies("  ZOË at  NOON "), [lunch.id]);
        assert!(store.search_bodies("nowhere").is_empty() && store.search_bodies("  ").is_empty());
    }

    #[test]
    fn a_search_reads_both_versions_of_a_mail_but_not_its_attachments() {
        let store = MailStore::open(folder("search-parts"));
        let raw = "Subject: Both\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: multipart/alternative; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nOnly in plain\r\n--x\r\nContent-Type: text/html\r\n\r\n<p>Only in rich</p>\r\n--x--\r\n--m\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=\"a.txt\"\r\n\r\nOnly in the file\r\n--m--\r\n";
        let id = store.add(raw.as_bytes().to_vec(), vec![], None).unwrap().id;
        assert_eq!(store.search_bodies("only in plain"), std::slice::from_ref(&id));
        assert_eq!(store.search_bodies("only in rich"), [id]);
        assert!(store.search_bodies("only in the file").is_empty());
    }

    #[test]
    fn a_deleted_mail_is_no_longer_found_nor_kept_for_searching() {
        let store = MailStore::open(folder("search-deleted"));
        let gone = store.add(raw("Gone"), vec![], None).unwrap();
        let stays = store.add(raw("Stays"), vec![], None).unwrap();
        assert_eq!(store.search_bodies("hello"), [stays.id.clone(), gone.id.clone()], "newest first");
        store.delete(&gone.id);
        assert_eq!(store.search_bodies("hello"), std::slice::from_ref(&stays.id));
        assert_eq!(store.bodies.lock().unwrap().keys().collect::<Vec<_>>(), [&stays.id]);
    }

    #[test]
    fn a_mail_deleted_while_it_is_marked_read_stays_deleted_after_a_restart() {
        let dir = folder("deleted-while-read");
        let store = MailStore::open(dir.clone());
        for _ in 0..200 {
            let id = store.add(raw("Hello"), vec![], None).unwrap().id;
            let together = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    together.wait();
                    store.save_read(&store.mark_all_read(None));
                });
                together.wait();
                store.delete(&id);
            });
        }
        assert!(MailStore::open(dir).list().is_empty());
    }

    #[test]
    fn the_oldest_mail_goes_once_there_is_too_much() {
        let dir = folder("limits");
        let store = MailStore::open_limited(dir.clone(), 3, 1024);
        let first = store.add(raw("1"), vec![], None).unwrap();
        for subject in ["2", "3", "4"] {
            store.add(raw(subject), vec![], None).unwrap();
        }
        let subjects = |store: &MailStore| store.list().into_iter().map(|mail| mail.subject).collect::<Vec<_>>();
        assert_eq!(subjects(&store), ["4", "3", "2"], "three at most");
        assert!(!dir.join(format!("{}.eml", first.id)).exists() && !dir.join(format!("{}.json", first.id)).exists(), "its files are gone too");

        let big = format!("Subject: Big\r\n\r\n{}", "x".repeat(1000)).into_bytes();
        store.add(big, vec![], None).unwrap();
        assert_eq!(subjects(&store), ["Big"], "past the bytes, only the newest stays");

        let reopened = MailStore::open_limited(dir, 3, 1024);
        assert_eq!(subjects(&reopened), ["Big"]);
    }

    #[test]
    fn a_lower_limit_deletes_as_many_of_the_oldest_as_it_said_and_a_higher_one_none() {
        let dir = folder("limits-change");
        let store = MailStore::open_limited(dir.clone(), 4, 1024);
        for subject in ["1", "2", "3", "4"] {
            store.add(raw(subject), vec![], None).unwrap();
        }
        let subjects = |store: &MailStore| store.list().into_iter().map(|mail| mail.subject).collect::<Vec<_>>();
        assert_eq!((store.past_limit(4), store.past_limit(10), store.past_limit(1)), (0, 0, 3));
        assert_eq!(subjects(&store).len(), 4, "asking deletes nothing");

        let goes = store.past_limit(2);
        store.set_limit(2);
        assert_eq!((goes, subjects(&store)), (2, vec!["4".to_string(), "3".to_string()]));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4, "two files for each mail that stays");

        store.set_limit(3);
        for subject in ["5", "6"] {
            store.add(raw(subject), vec![], None).unwrap();
        }
        assert_eq!(subjects(&store), ["6", "5", "4"], "the new limit holds for what comes");
        let big = format!("Subject: Big\r\n\r\n{}", "x".repeat(1000)).into_bytes();
        store.add(big, vec![], None).unwrap();
        assert_eq!(subjects(&store), ["Big"], "and the bytes still count");
    }

    #[test]
    fn a_store_opened_with_a_higher_limit_keeps_what_fits_it() {
        let dir = folder("limits-open");
        let store = MailStore::open_keeping(dir.clone(), 3);
        for subject in ["1", "2", "3"] {
            store.add(raw(subject), vec![], None).unwrap();
        }
        assert_eq!(MailStore::open_keeping(dir.clone(), 3).list().len(), 3);
        assert_eq!(MailStore::open_keeping(dir, 1).list().len(), 1);
    }

    #[test]
    fn mail_kept_from_before_a_limit_is_cut_down_when_it_loads() {
        let dir = folder("limits-reload");
        let store = MailStore::open(dir.clone());
        for subject in ["1", "2", "3"] {
            store.add(raw(subject), vec![], None).unwrap();
        }
        let reopened = MailStore::open_limited(dir, 2, 1024 * 1024);
        assert_eq!(reopened.list().into_iter().map(|mail| mail.subject).collect::<Vec<_>>(), ["3", "2"]);
    }

    #[test]
    fn an_attachment_that_would_run_something_is_never_opened_only_saved() {
        let dir = folder("risky");
        let store = MailStore::open(dir.join("mail"));
        let attachment = |name: &str| {
            format!(
                "Subject: Files\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nHi\r\n--x\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\r\necho hi\r\n--x--\r\n"
            )
            .into_bytes()
        };
        for name in ["run.command", "Setup.PKG", "open.terminal", "x.fileloc", "tool.sh."] {
            let id = store.add(attachment(name), vec![], None).unwrap().id;
            let error = store.attachment_to_open(&id, 0, &dir.join("open")).unwrap_err();
            assert!(error.contains("won't open it") && error.contains("Save it"), "{name}: {error}");
            assert!(store.export_attachment(&id, 0, &dir.join("saved")).is_ok(), "{name} can still be saved");
        }
        assert!(!dir.join("open").exists(), "nothing was written to open");

        let id = store.add(attachment("invoice.pdf"), vec![], None).unwrap().id;
        assert!(store.attachment_to_open(&id, 0, &dir.join("open")).unwrap().ends_with("invoice.pdf"));
    }

    #[test]
    fn mail_loads_newest_first_across_a_change_of_the_clocks() {
        let dir = folder("clocks");
        std::fs::create_dir_all(&dir).unwrap();
        // 02:50 summer time is 00:50 UTC; 02:20 winter time, half an hour later, is 01:20 UTC.
        for (id, at, subject) in [("1-0", "2026-10-25T02:50:00+02:00", "Before"), ("2-0", "2026-10-25T02:20:00+01:00", "After")] {
            let summary = format!(
                r#"{{"id":"{id}","from":"","to":[],"envelope_to":[],"subject":"{subject}","preview":"","received_at":"{at}","size":1,"has_attachments":false,"read":false}}"#
            );
            std::fs::write(dir.join(format!("{id}.json")), summary).unwrap();
        }

        let subjects: Vec<String> = MailStore::open(dir).list().into_iter().map(|mail| mail.subject).collect();

        assert_eq!(subjects, ["After", "Before"]);
    }

    #[test]
    fn what_a_crash_left_of_a_mail_being_caught_is_cleared_when_the_inbox_opens() {
        let dir = folder("crash");
        let store = MailStore::open(dir.clone());
        let kept = store.add(raw("Kept"), vec![], None).unwrap();
        store.peek(&kept.id).unwrap();
        // One cut off before its summary, one with its summary cut short, and an unfinished save.
        std::fs::write(dir.join("1-7.eml"), raw("Lost")).unwrap();
        std::fs::write(dir.join("1-8.eml"), raw("Cut")).unwrap();
        std::fs::write(dir.join("1-8.json"), r#"{"id":"1-8","fr"#).unwrap();
        std::fs::write(dir.join(".1-9.json.1-1.tmp"), "{").unwrap();

        let reopened = MailStore::open(dir.clone());

        assert_eq!(reopened.list().into_iter().map(|mail| mail.subject).collect::<Vec<_>>(), ["Kept"]);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [format!("{}.eml", kept.id), format!("{}.json", kept.id)], "only the mail that shows is kept");
    }

    #[test]
    fn a_mail_with_only_html_is_told_it_has_no_plain_text_version() {
        let store = MailStore::open(folder("text-part"));
        let html_only = store.add(b"Subject: A\r\nContent-Type: text/html\r\n\r\n<p>Hi</p>".to_vec(), vec![], None).unwrap();
        let both = b"Subject: B\r\nContent-Type: multipart/alternative; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nHi\r\n--x\r\nContent-Type: text/html\r\n\r\n<p>Hi</p>\r\n--x--\r\n";
        let both = store.add(both.to_vec(), vec![], None).unwrap();

        let titles = |id: &str| store.peek(id).unwrap().issues.into_iter().map(|issue| issue.title).collect::<Vec<_>>();
        assert_eq!(titles(&html_only.id), ["No plain-text version"]);
        assert!(titles(&both.id).is_empty());
    }

    #[test]
    fn a_link_that_holds_another_in_its_query_is_kept_whole() {
        assert_eq!(text_links("Confirm: https://shop.test/go?to=http://blog.test/a."), ["https://shop.test/go?to=http://blog.test/a"]);
        assert_eq!(text_links("(http://shop.test/go?to=https://blog.test)"), ["http://shop.test/go?to=https://blog.test"]);
    }
}

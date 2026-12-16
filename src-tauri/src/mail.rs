use base64::Engine;
use mail_parser::{AddressList, Message, MessageParser};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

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
}

/// The caught mails, kept on disk so they survive a restart.
pub struct MailStore {
    dir: PathBuf,
    mails: Mutex<Vec<MailSummary>>,
    counter: AtomicU64,
}

impl MailStore {
    pub fn open(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);

        let mut mails: Vec<MailSummary> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .filter_map(|json| serde_json::from_str(&json).ok())
            .collect();
        mails.sort_by(|a, b| b.received_at.cmp(&a.received_at));

        Self { dir, mails: Mutex::new(mails), counter: AtomicU64::new(0) }
    }

    pub fn list(&self) -> Vec<MailSummary> {
        self.mails.lock().unwrap().clone()
    }

    pub fn unread_count(&self) -> usize {
        self.mails.lock().unwrap().iter().filter(|mail| !mail.read).count()
    }

    /// Store one message received over SMTP and return its summary.
    pub fn add(&self, raw: Vec<u8>, envelope_to: Vec<String>, smtp_user: Option<String>) -> std::io::Result<MailSummary> {
        let now = crate::clock::Stamp::now();
        let id = format!("{}-{}", now.millis(), self.counter.fetch_add(1, Ordering::Relaxed));

        let parsed = MessageParser::new().parse(&raw);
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
        };

        std::fs::write(self.eml_path(&id), &raw)?;
        self.write_summary(&summary)?;
        self.mails.lock().unwrap().insert(0, summary.clone());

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

    fn parse(&self, summary: MailSummary) -> Result<MailDetail, String> {
        let id = summary.id.clone();
        let raw = self.raw(&id)?;
        let message = MessageParser::new().parse(&raw).ok_or("This mail could not be parsed")?;

        let html = message.body_html(0).map(|html| inline_cid_images(&message, &html));
        Ok(MailDetail {
            links: html.as_deref().map(links).unwrap_or_default(),
            cc: message.cc().map(|list| addresses(&list)).unwrap_or_default(),
            html,
            text: message.body_text(0).map(std::borrow::Cow::into_owned),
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

    pub fn delete(&self, id: &str) {
        let _ = std::fs::remove_file(self.eml_path(id));
        let _ = std::fs::remove_file(self.summary_path(id));
        self.mails.lock().unwrap().retain(|mail| mail.id != id);
    }

    pub fn clear(&self) {
        let ids: Vec<String> = self.list().into_iter().map(|mail| mail.id).collect();
        for id in ids {
            self.delete(&id);
        }
    }

    pub fn mark_all_read(&self) {
        let mut mails = self.mails.lock().unwrap();
        for mail in mails.iter_mut().filter(|mail| !mail.read) {
            mail.read = true;
            let _ = self.write_summary(mail);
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
        std::fs::write(self.summary_path(&summary.id), json)
    }

    fn eml_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{}.eml", sanitize_file_name(id)))
    }

    fn summary_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{}.json", sanitize_file_name(id)))
    }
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
        let value = value.replace("&amp;", "&");
        if !value.is_empty() && !value.starts_with('#') && !found.contains(&value) {
            found.push(value);
        }
        rest = start;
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

        html = html.replace(&format!("cid:{content_id}"), &format!("data:{content_type};base64,{data}"));
    }

    html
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

//! The mail HTTP API, for an app's own test suite: list the mail Vixen caught, read one with
//! its links, wait for the next, and delete them. It lives on the hub's port, answers only
//! programs on this Mac, and never marks mail read, since no person is looking.
//!
//! - `GET /api/mails?to=&subject=&user=&inbox=&limit=` lists summaries, newest first.
//! - `GET /api/mails/latest?…` reads the newest match.
//! - `GET /api/mails/wait?…&timeout=` waits for the next match to arrive.
//! - `GET /api/mails/{id}` reads one; `GET /api/mails/{id}/raw` gives its source.
//! - `DELETE /api/mails/{id}` deletes one; `DELETE /api/mails?…` deletes the matches.

use super::Hub;
use super::http::{Request, Response};
use crate::mail::{MailDetail, MailSummary};
use serde_json::{Value, json};
use std::time::Duration;

/// How long `wait` waits unless told otherwise, and at most.
const DEFAULT_WAIT: u64 = 30;
const MAX_WAIT: u64 = 300;
const DEFAULT_LIMIT: usize = 50;

/// What the query asks for: parts of the recipient and subject, the SMTP username and the inbox.
struct Filter {
    to: Option<String>,
    subject: Option<String>,
    user: Option<String>,
    inbox: Option<String>,
}

impl Filter {
    fn from(request: &Request) -> Self {
        let lower = |key: &str| request.query(key).map(str::to_lowercase);
        Self { to: lower("to"), subject: lower("subject"), user: request.query("user").map(str::to_string), inbox: request.query("inbox").map(str::to_string) }
    }

    fn matches(&self, mail: &MailSummary) -> bool {
        let to_ok = self.to.as_deref().is_none_or(|to| mail.to.iter().chain(&mail.envelope_to).any(|address| address.to_lowercase().contains(to)));
        let subject_ok = self.subject.as_deref().is_none_or(|subject| mail.subject.to_lowercase().contains(subject));
        let user_ok = self.user.as_deref().is_none_or(|user| mail.smtp_user.as_deref() == Some(user));
        to_ok && subject_ok && user_ok && crate::mail::in_inbox(mail, self.inbox.as_deref())
    }
}

/// None for paths that aren't the mail API.
pub async fn answer(hub: &Hub, request: &Request) -> Option<Response> {
    let rest = request.path.strip_prefix("/api/mails")?;
    let rest = rest.trim_matches('/');
    let filter = Filter::from(request);
    Some(match (request.method.as_str(), rest) {
        ("GET", "") => {
            let limit = request.query("limit").and_then(|limit| limit.parse().ok()).unwrap_or(DEFAULT_LIMIT);
            let found: Vec<MailSummary> = hub.mail.list().into_iter().filter(|mail| filter.matches(mail)).take(limit).collect();
            Response::json(200, &json!(found))
        }
        ("DELETE", "") => {
            let doomed: Vec<String> = hub.mail.list().into_iter().filter(|mail| filter.matches(mail)).map(|mail| mail.id).collect();
            for id in &doomed {
                hub.mail.delete(id);
            }
            Response::json(200, &json!({ "deleted": doomed.len() }))
        }
        ("GET", "latest") => match hub.mail.list().into_iter().find(|mail| filter.matches(mail)) {
            Some(mail) => read(hub, &mail.id),
            None => not_found("No caught mail matches."),
        },
        ("GET", "wait") => wait(hub, &filter, request).await,
        ("GET", id) if id.ends_with("/raw") => {
            let id = id.trim_end_matches("/raw");
            match hub.mail.peek(id) {
                Ok(detail) => Response { status: 200, content_type: "message/rfc822", body: detail.source.into_bytes(), headers: Vec::new() },
                Err(_) => not_found("There's no caught mail with that id."),
            }
        }
        ("GET", id) => read(hub, id),
        ("DELETE", id) => {
            if hub.mail.peek(id).is_err() {
                return Some(not_found("There's no caught mail with that id."));
            }
            hub.mail.delete(id);
            Response::json(200, &json!({ "deleted": 1 }))
        }
        _ => Response::json(405, &json!({ "error": "The mail API takes GET and DELETE." })),
    })
}

fn not_found(message: &str) -> Response {
    Response::json(404, &json!({ "error": message }))
}

fn read(hub: &Hub, id: &str) -> Response {
    match hub.mail.peek(id) {
        Ok(detail) => Response::json(200, &detail_json(&detail)),
        Err(_) => not_found("There's no caught mail with that id."),
    }
}

/// A mail as the API gives it: the summary's fields, the bodies, headers, attachments and links.
fn detail_json(detail: &MailDetail) -> Value {
    let mut value = json!(detail.summary);
    value["cc"] = json!(detail.cc);
    value["text"] = json!(detail.text);
    value["html"] = json!(detail.html);
    value["headers"] = json!(detail.headers.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect::<Vec<_>>());
    value["attachments"] = json!(detail.attachments);
    value["links"] = json!(detail.links);
    value["issues"] = json!(detail.issues);
    value
}

async fn wait(hub: &Hub, filter: &Filter, request: &Request) -> Response {
    let seconds = request.query("timeout").and_then(|timeout| timeout.parse().ok()).unwrap_or(DEFAULT_WAIT).clamp(1, MAX_WAIT);
    let mut arrivals = hub.subscribe_mail();
    let next = async {
        loop {
            match arrivals.recv().await {
                Ok(mail) if filter.matches(&mail) => return Some(mail),
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return None,
            }
        }
    };
    match tokio::time::timeout(Duration::from_secs(seconds), next).await {
        Ok(Some(mail)) => read(hub, &mail.id),
        _ => Response::json(408, &json!({ "error": format!("No matching mail arrived within {}.", super::seconds(seconds)) })),
    }
}

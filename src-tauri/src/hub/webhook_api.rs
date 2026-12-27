//! The webhook HTTP API, for an app's own test suite: list the webhooks Vixen caught, read
//! one with the app's answer, wait for the next, send one again, and delete them. It lives on
//! the hub's port and answers only programs on this Mac.
//!
//! - `GET /api/webhooks?project=&target=&path=&limit=` lists summaries, newest first.
//! - `GET /api/webhooks/latest?…` reads the newest match.
//! - `GET /api/webhooks/wait?…&timeout=` gives the first match that arrived in the last minute
//!   and no wait gave yet, or else waits for the next to arrive.
//! - `GET /api/webhooks/{id}` reads one; `POST /api/webhooks/{id}/replay` sends it again.
//! - `DELETE /api/webhooks/{id}` deletes one; `DELETE /api/webhooks?…` deletes the matches.

use super::Hub;
use super::http::{Request, Response};
use crate::webhooks::{WebhookSummary, Webhooks};
use serde_json::json;
use std::time::Duration;

/// How long `wait` waits unless told otherwise, and at most.
const DEFAULT_WAIT: u64 = 30;
const MAX_WAIT: u64 = 300;
const DEFAULT_LIMIT: usize = 50;

/// What the query asks for: the project, the target (`agent:<id>` or `project:<id>`) and part of the path.
struct Filter {
    project: Option<String>,
    target: Option<String>,
    path: Option<String>,
}

impl Filter {
    fn from(request: &Request) -> Self {
        let get = |key: &str| request.query(key).map(str::to_string);
        Self { project: get("project"), target: get("target"), path: get("path") }
    }

    fn matches(&self, webhook: &WebhookSummary) -> bool {
        self.project.as_ref().is_none_or(|project| &webhook.project == project)
            && self.target.as_ref().is_none_or(|target| &webhook.target == target)
            && self.path.as_ref().is_none_or(|path| webhook.path.contains(path.as_str()))
    }
}

/// None for paths that aren't the webhook API.
pub async fn answer(hub: &Hub, request: &Request) -> Option<Response> {
    let rest = request.path.strip_prefix("/api/webhooks")?;
    let rest = rest.trim_matches('/');
    let Some(webhooks) = hub.webhooks() else {
        return Some(Response::json(503, &json!({ "error": "Vixen's webhook catcher isn't running." })));
    };
    let filter = Filter::from(request);
    Some(match (request.method.as_str(), rest) {
        ("GET", "") => {
            let limit = request.query("limit").and_then(|limit| limit.parse().ok()).unwrap_or(DEFAULT_LIMIT);
            let found: Vec<WebhookSummary> = webhooks.store.list().into_iter().filter(|webhook| filter.matches(webhook)).take(limit).collect();
            Response::json(200, &json!(found))
        }
        ("DELETE", "") => match request.check_filters(&["project", "target", "path"]) {
            Ok(()) => Response::json(200, &json!({ "deleted": webhooks.store.delete_where(|webhook| filter.matches(webhook)) })),
            Err(refused) => refused,
        },
        ("GET", "latest") => match webhooks.store.list().into_iter().find(|webhook| filter.matches(webhook)) {
            Some(webhook) => read(webhooks, &webhook.id),
            None => not_found("No caught webhook matches."),
        },
        ("GET", "wait") => {
            let seconds = request.query("timeout").and_then(|timeout| timeout.parse().ok()).unwrap_or(DEFAULT_WAIT).clamp(1, MAX_WAIT);
            match webhooks.wait(Duration::from_secs(seconds), |webhook| filter.matches(webhook)).await {
                Some(webhook) => read(webhooks, &webhook.id),
                None => Response::json(408, &json!({ "error": format!("No matching webhook arrived within {}.", super::seconds(seconds)) })),
            }
        }
        ("POST", id) if id.ends_with("/replay") => match webhooks.replay(id.trim_end_matches("/replay")).await {
            Ok(webhook) => read(webhooks, &webhook.id),
            Err(error) => Response::json(404, &json!({ "error": error })),
        },
        ("GET", id) => read(webhooks, id),
        ("DELETE", id) => {
            if webhooks.store.detail(id).is_err() {
                return Some(not_found("There's no caught webhook with that id."));
            }
            webhooks.store.delete(id);
            Response::json(200, &json!({ "deleted": 1 }))
        }
        _ => Response::json(405, &json!({ "error": "The webhook API takes GET and DELETE, and POST to replay." })),
    })
}

fn not_found(message: &str) -> Response {
    Response::json(404, &json!({ "error": message }))
}

fn read(webhooks: &Webhooks, id: &str) -> Response {
    match webhooks.store.detail(id) {
        Ok(detail) => Response::json(200, &json!(detail)),
        Err(error) => not_found(&error),
    }
}

//! What the catcher does with a request: find the app its token belongs to, send it on there
//! as it came, keep both the request and the app's answer, and give the answer back to the
//! service that sent it. Replays send a kept request again the same way.

use super::store::{Answer, Caught};
use super::{Target, WebhookSummary, Webhooks};
use crate::hub::http::{Request, Response};
use std::time::{Duration, Instant};

/// How long an app may take to answer a webhook. Mollie and Stripe give up sooner.
const APP_TIMEOUT: Duration = Duration::from_secs(30);

/// Headers about the connection to Vixen, not about the request, which aren't sent on.
const NOT_SENT_ON: &[&str] = &["host", "content-length", "connection", "keep-alive", "transfer-encoding", "te", "trailer", "upgrade", "proxy-connection", "accept-encoding"];

/// Apps only ever run on this Mac, often behind a local certificate (Herd, Valet), and
/// redirects are part of the answer to show, not to follow.
pub(super) fn client() -> reqwest::Client {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).tls_danger_accept_invalid_certs(true).no_proxy().timeout(APP_TIMEOUT).build().unwrap_or_default()
}

/// What an app's answer says about its own connection to Vixen, or that Vixen's answer says itself.
/// Everything else goes back to the provider: some check a header the app answers with.
const OWN_HEADERS: &[&str] =
    &["connection", "keep-alive", "proxy-connection", "proxy-authenticate", "transfer-encoding", "te", "trailer", "upgrade", "content-length", "cache-control"];

impl Webhooks {
    /// Answer one request that came to the catcher.
    pub(super) async fn answer(&self, request: Request) -> Response {
        let target_path = request.target.trim_start_matches('/');
        let (token, rest) = target_path.split_once(['/', '?']).map_or((target_path, ""), |(token, _)| (token, &target_path[token.len()..]));
        let Some(target_id) = self.target_of(token) else {
            return Response::text(404, "Not found");
        };
        // A method no HTTP client sends is no webhook, and would only get in the way of a replay.
        if reqwest::Method::from_bytes(request.method.as_bytes()).is_err() {
            return Response::text(405, "Not an HTTP method.");
        }
        let path = if rest.starts_with('/') { rest.to_string() } else { format!("/{rest}") };
        // An archived agent's address is no longer shown anywhere to renew, so what comes to it
        // is turned away unkept: whoever still has it can't fill the list.
        let Some(target) = self.host.targets().into_iter().find(|target| target.id == target_id) else {
            return Response::text(410, "This app is gone.");
        };
        // The app's answer goes back even when Vixen couldn't keep the webhook: a provider told
        // of a failure the app didn't have would send it again, and a payment could count twice.
        let (answer, _) = self.deliver(&target, &request.method, &path, request.headers, request.body, None).await;
        match answer {
            Ok(answer) => {
                let mut response = Response { status: answer.status, content_type: "", body: answer.body, headers: Vec::new() };
                for (name, value) in answer.headers {
                    if !OWN_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
                        response.headers.push((name, value));
                    }
                }
                response
            }
            Err(_) => Response::text(502, "The app didn't answer."),
        }
    }

    /// Send a kept webhook to its app again; returns the new one.
    pub async fn replay(&self, id: &str) -> Result<WebhookSummary, String> {
        let detail = self.store.detail(id)?;
        let body = self.store.body(id)?;
        let original = &detail.summary;
        let Some(target) = self.host.targets().into_iter().find(|target| target.id == original.target) else {
            return Err(format!("“{}” is gone, so there's nowhere to send this webhook again.", original.target_label));
        };
        let replay_of = original.replay_of.clone().unwrap_or_else(|| original.id.clone());
        let (_, summary) = self.deliver(&target, &original.method, &original.path, detail.headers, body, Some(replay_of)).await;
        summary
    }

    /// Send a request to the app, keep it with the answer, and tell whoever listens. Returns
    /// the app's answer, and the kept webhook or why it couldn't be kept.
    async fn deliver(
        &self,
        target: &Target,
        method: &str,
        path: &str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        replay_of: Option<String>,
    ) -> (Result<Answer, String>, Result<WebhookSummary, String>) {
        let started = Instant::now();
        let answer = match &target.app_url {
            Ok(app_url) => self.send(app_url, method, path, &headers, body.clone()).await,
            Err(why) => Err(why.clone()),
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let caught = Caught {
            target: target.id.clone(),
            target_label: target.label.clone(),
            project: target.project.clone(),
            method: method.to_string(),
            path: path.to_string(),
            headers,
            body,
            answer: answer.clone(),
            duration_ms,
            replay_of,
        };
        let summary = self.store.add(caught);
        if let Ok(summary) = &summary {
            self.arrived(summary);
        }
        (answer, summary)
    }

    async fn send(&self, app_url: &str, method: &str, path: &str, headers: &[(String, String)], body: Vec<u8>) -> Result<Answer, String> {
        let url = format!("{}{path}", app_url.trim_end_matches('/'));
        let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| format!("{method} isn't an HTTP method Vixen can send on."))?;
        let mut request = self.client.request(method, &url).body(body);
        for (name, value) in headers.iter().filter(|(name, _)| !NOT_SENT_ON.contains(&name.as_str())) {
            // One header that isn't valid HTTP would fail the whole request, and every replay of it.
            let (Ok(name), Ok(value)) = (reqwest::header::HeaderName::from_bytes(name.as_bytes()), reqwest::header::HeaderValue::from_bytes(value.as_bytes())) else {
                continue;
            };
            request = request.header(name, value);
        }
        let response = request.send().await.map_err(|error| {
            if error.is_timeout() {
                format!("The app at {app_url} didn't answer within {}.", crate::hub::seconds(APP_TIMEOUT.as_secs()))
            } else if error.is_connect() {
                format!("Nothing answers at {app_url}. Start the app, then replay the webhook.")
            } else {
                format!("Couldn't send the webhook on to {app_url}: {error}")
            }
        })?;
        let status = response.status().as_u16();
        let headers = response.headers().iter().map(|(name, value)| (name.as_str().to_string(), String::from_utf8_lossy(value.as_bytes()).into_owned())).collect();
        // Taken for a whole answer, the sender would think the webhook was handled and not send it again.
        let body = response
            .bytes()
            .await
            .map_err(|_| format!("The app at {app_url} answered {status}, but its answer broke off. Check the app's log, then replay the webhook."))?
            .to_vec();
        Ok(Answer { status, headers, body })
    }
}

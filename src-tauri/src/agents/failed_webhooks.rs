//! Webhooks a project's own app failed on, for triggers (`triggers.rs`): which of the caught ones
//! count as a new failure, and what an agent reads about one.
//!
//! An app fails on a webhook when it answers 5xx, or nothing at all. A 4xx is its own decision,
//! such as turning away a wrong signature, so that's neither a failure nor a pass. Only webhooks
//! to the project's own app count: what reaches a task's app is that task's business. A replay
//! never counts as a failure, whoever sends it; one that passes shows that the app works again.
//!
//! Signatures, tokens and passwords are left out of what the agent reads, as far as their names or
//! the webhook's own headers give them away.

use std::collections::HashMap;

use super::tickets::clip;
use crate::clock::Stamp;
use crate::triggers::{Found, Item};
use crate::webhooks::{WebhookDetail, WebhookSummary};

/// The most characters of a webhook's body, and of the app's answer, an agent reads.
const MAX_TEXT: usize = 4_000;
/// Stands in for what was left out.
const HIDDEN: &str = "[hidden]";
/// A part of a secret header this long is hidden wherever else it shows, as on an error page.
const MIN_SECRET: usize = 16;
/// What the names of secrets contain, without dashes and underscores.
const SECRET_NAMES: [&str; 11] = ["secret", "password", "passwd", "signature", "authorization", "apikey", "accesskey", "privatekey", "credential", "cookie", "hmac"];
/// The secrets among them whose value can hold spaces and commas.
const WHOLE_LINE: [&str; 3] = ["signature", "authorization", "cookie"];

/// A webhook that fails: since when, at which address, and the last time it was sent.
struct Failing {
    number: u64,
    place: String,
    /// When its address last passed before that.
    passed: u64,
    newest: String,
}

/// One and the same webhook, however often the service sent it.
#[derive(Default)]
struct Delivery {
    /// When it last passed.
    passed: u64,
    failing: Option<Failing>,
}

/// A webhook's place in the order they came, from its id: milliseconds, then a counter.
fn number(id: &str) -> Option<u64> {
    let (millis, counter) = id.split_once('-')?;
    millis.parse::<u64>().ok()?.checked_mul(1_000)?.checked_add(counter.parse::<u64>().ok()? % 1_000)
}

/// A short name for `parts` that reads back as text without colons.
fn short(parts: &[&str]) -> String {
    sha1_smol::Sha1::from(parts.join("\n")).digest().to_string().chars().take(16).collect()
}

/// The webhooks the app of project `project_id` fails on, oldest first, of those in `caught`
/// (newest first) whose path contains `path`. Ones that failed before `since` too are left out,
/// and so is one that passed when the service sent it again.
pub(super) fn failing(caught: &[WebhookSummary], project_id: &str, path: &str, since: Stamp) -> Found {
    let target = format!("project:{project_id}");
    let mut places: HashMap<String, u64> = HashMap::new();
    let mut deliveries: HashMap<String, Delivery> = HashMap::new();
    for webhook in caught.iter().rev().filter(|webhook| webhook.target == target && webhook.path.contains(path)) {
        let Some(number) = number(&webhook.id) else { continue };
        let address = webhook.path.split('?').next().unwrap_or_default();
        let place = short(&[&webhook.method, address]);
        // Kept by a Vixen that didn't note what was in it: no other is known to be the same.
        let content = if webhook.body_hash.is_empty() { &webhook.id } else { &webhook.body_hash };
        let delivery = deliveries.entry(short(&[&webhook.method, &webhook.path, content])).or_default();
        if webhook.app_failed() {
            if webhook.replay_of.is_none() {
                // An app that's off and one that breaks are two things to fix.
                let how = if webhook.status.is_some() { "broke" } else { "silent" };
                let failing = delivery.failing.get_or_insert_with(|| Failing {
                    number,
                    passed: places.get(&place).copied().unwrap_or(0),
                    place: format!("{place}-{how}"),
                    newest: String::new(),
                });
                failing.newest.clone_from(&webhook.id);
            }
        } else if webhook.status.is_some_and(|status| (200..300).contains(&status)) {
            places.insert(place, number);
            *delivery = Delivery { passed: number, failing: None };
        }
    }
    let since = u64::try_from(since.millis()).unwrap_or(0).saturating_mul(1_000);
    let mut items: Vec<(u64, Item)> = deliveries
        .into_iter()
        .filter_map(|(content, delivery)| {
            let failing = delivery.failing.filter(|failing| failing.number >= since)?;
            let id = format!("{}:{}:{content}", failing.place, failing.number);
            Some((failing.number, Item { id, url: failing.newest, passed: failing.passed, passed_itself: delivery.passed }))
        })
        .collect();
    items.sort_by_key(|(number, _)| *number);
    Found { items: items.into_iter().map(|(_, item)| item).collect(), left_alone: 0 }
}

/// A caught webhook as an agent reads it: the request and the app's answer, without secrets.
pub(super) fn describe(webhook: &WebhookDetail) -> String {
    let summary = &webhook.summary;
    let secrets = secret_parts(&webhook.headers);
    let hide = |text: &str| hide_secrets(text, &secrets);
    let answer = match (summary.status, &summary.error) {
        (Some(status), _) => format!("The app answered {status} in {} ms.", summary.duration_ms),
        (None, Some(error)) => format!("The app didn't answer: {}", hide(error)),
        (None, None) => "The app didn't answer.".to_string(),
    };
    let or_none = |text: String| if text.trim().is_empty() { "(empty)".to_string() } else { clip(text.trim(), MAX_TEXT) };
    let mut text = format!(
        "{} {}\nReceived: {}\nContent type: {}\n{answer}\n\nIts body:\n{}",
        summary.method,
        clip(&hide(&summary.path), 1_000),
        summary.received_at,
        clip(&hide(&summary.content_type), 200),
        or_none(hide(&webhook.body))
    );
    if summary.status.is_some() {
        let is_page = webhook.response_headers.iter().any(|(name, value)| name.eq_ignore_ascii_case("content-type") && value.contains("html"));
        let said = if is_page { crate::engine::tools::html_to_text(&webhook.response_body) } else { webhook.response_body.clone() };
        text.push_str(&format!("\n\nThe app's answer:\n{}", or_none(hide(&said))));
    }
    text
}

fn is_secret(name: &str) -> bool {
    let name = plain(name);
    SECRET_NAMES.iter().any(|secret| name.contains(secret)) || name.ends_with("token") || matches!(name.as_str(), "sig" | "auth" | "jwt")
}

/// `name` in lower case, without what only keeps its words apart.
fn plain(name: &str) -> String {
    name.chars().filter(|c| !matches!(c, '-' | '_')).map(|c| c.to_ascii_lowercase()).collect()
}

/// The values of secret `headers`, and their long parts, longest first.
fn secret_parts(headers: &[(String, String)]) -> Vec<&str> {
    let values = headers.iter().filter(|(name, _)| is_secret(name)).map(|(_, value)| value.as_str());
    let mut parts: Vec<&str> = values.flat_map(|value| value.split([' ', ',', ';', '=']).chain([value])).filter(|part| part.len() >= MIN_SECRET).collect();
    parts.sort_by_key(|part| std::cmp::Reverse(part.len()));
    parts
}

/// `text` without `secrets`, without keys that look like one, and without what a secret's name says it holds.
fn hide_secrets(text: &str, secrets: &[&str]) -> String {
    let text = secrets.iter().fold(text.to_string(), |text, secret| text.replace(secret, HIDDEN));
    hide_named(&crate::reports::hide_keys(&text))
}

/// `text` with the values of secrets hidden, going by their names: in JSON, a form, a query, headers
/// or a dump of variables.
fn hide_named(text: &str) -> String {
    let in_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let (mut shown, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(start) = rest.find(in_name) {
        let end = rest[start..].find(|c| !in_name(c)).map_or(rest.len(), |length| start + length);
        let name = &rest[start..end];
        shown.push_str(&rest[..end]);
        rest = &rest[end..];
        if is_secret(name)
            && let Some((gap, length)) = value_after(rest, WHOLE_LINE.iter().any(|secret| plain(name).contains(secret)))
        {
            shown.push_str(&rest[..gap]);
            shown.push_str(HIDDEN);
            rest = &rest[gap + length..];
        }
    }
    shown.push_str(rest);
    shown
}

/// Where the value of a name starts in the text `after` it, and how long it is. None when no
/// value follows, or an object, whose own names tell.
fn value_after(after: &str, whole_line: bool) -> Option<(usize, usize)> {
    // A closing bracket, as a form writes it in `data[secret]=`.
    let bracket = if after.starts_with("%5D") || after.starts_with("%5d") { 3 } else { 0 };
    let gap = bracket + after[bracket..].find(|c| !matches!(c, '"' | '\'' | '\\' | ']' | ' ' | '\t' | ':' | '=' | '>'))?;
    let assigned = after[..gap].rfind([':', '=', '>']).filter(|_| after[..gap].contains([':', '=']))?;
    let value = &after[gap..];
    let length = match after[assigned + 1..gap].trim() {
        "" if value.starts_with('{') || ["null", "true", "false"].iter().any(|plain| value.starts_with(plain)) => return None,
        "" if value.starts_with('[') => value.find(']').map(|end| end + 1),
        "" => value.find(|c: char| matches!(c, '"' | '\'' | '&' | '<' | '\\' | '}' | '\n' | '\r') || (!whole_line && (c.is_whitespace() || matches!(c, ',' | ';')))),
        // JSON within a JSON text.
        quote if quote.starts_with('\\') && quote.len() == 2 => value.find('\\'),
        quote if quote.len() == 1 => {
            let mut escaped = false;
            value.find(|c: char| {
                let ends = !escaped && quote.starts_with(c);
                escaped = !escaped && c == '\\';
                ends
            })
        }
        // An empty text.
        _ => return None,
    };
    Some((gap, length.unwrap_or(value.len()))).filter(|(_, length)| *length > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A caught webhook; `at` is when it came, in milliseconds.
    fn caught(at: u64, path: &str, body: &str, status: Option<u16>) -> WebhookSummary {
        serde_json::from_value(serde_json::json!({
            "id": format!("{at}-0"), "received_at": "2026-12-25T10:00:00Z", "target": "project:shop", "target_label": "Shop", "project": "Shop",
            "method": "POST", "path": path, "content_type": "", "size": 1, "status": status, "error": null, "duration_ms": 5, "body_hash": body,
        }))
        .unwrap()
    }

    fn since(millis: i64) -> Stamp {
        Stamp::from_millis(millis).unwrap()
    }

    /// The newest id of each failure found in `webhooks`, which came in that order.
    fn found(mut webhooks: Vec<WebhookSummary>, path: &str) -> Vec<String> {
        webhooks.reverse();
        failing(&webhooks, "shop", path, since(100)).items.into_iter().map(|item| item.url).collect()
    }

    #[test]
    fn only_what_the_projects_own_app_fails_on_counts_and_never_a_replay_or_a_refusal() {
        let to_task = WebhookSummary { target: "agent:a".into(), ..caught(103, "/a", "3", Some(500)) };
        let replay = WebhookSummary { replay_of: Some("90-0".into()), ..caught(104, "/a", "4", Some(500)) };
        let list = vec![
            caught(101, "/a", "1", Some(503)),
            caught(102, "/b?x=1", "2", None),
            to_task,
            replay,
            caught(105, "/a", "5", Some(422)),
            caught(106, "/a", "6", Some(302)),
            caught(107, "/a", "7", Some(200)),
        ];
        assert_eq!(found(list.clone(), ""), ["101-0", "102-0"]);
        assert_eq!(found(list, "/b"), ["102-0"]);
    }

    #[test]
    fn a_webhook_sent_again_is_one_failure_gone_once_it_passes_and_old_ones_stay_old() {
        let (fails, passes) = (Some(500), Some(204));
        assert_eq!(found(vec![caught(101, "/a", "1", fails), caught(105, "/a", "1", None)], ""), ["105-0"]);
        assert!(found(vec![caught(101, "/a", "1", fails), caught(105, "/a", "1", passes)], "").is_empty());
        let replayed = WebhookSummary { replay_of: Some("101-0".into()), ..caught(105, "/a", "1", passes) };
        assert!(found(vec![caught(101, "/a", "1", fails), replayed], "").is_empty());
        assert!(found(vec![caught(99, "/a", "1", fails), caught(105, "/a", "1", fails)], "").is_empty(), "it failed before the trigger was there");
        assert_eq!(found(vec![caught(101, "/a", "", fails), caught(105, "/a", "", fails)], "").len(), 2, "without knowing what was in them");
    }

    #[test]
    fn secrets_are_hidden_by_name_in_every_way_an_app_writes_them() {
        for (text, shown) in [
            (r#"{"id":"evt_1","client_secret":"a\"b c","amount":5}"#, r#"{"id":"evt_1","client_secret":"[hidden]","amount":5}"#),
            (r#"{"token": "", "password": null, "api_key": 12, "ok": true}"#, r#"{"token": "", "password": null, "api_key": [hidden], "ok": true}"#),
            (r#"{"secrets":["a","b"],"n":1,"token":{"id":3}}"#, r#"{"secrets":[hidden],"n":1,"token":{"id":3}}"#),
            (r#"{"raw":"{\"token\":\"abc\",\"n\":1}"}"#, r#"{"raw":"{\"token\":\"[hidden]\",\"n\":1}"}"#),
            ("id=tr_1&signature=ab,c&user[password]=x&data%5Bsecret%5D=y&n=1", "id=tr_1&signature=[hidden]&user[password]=[hidden]&data%5Bsecret%5D=[hidden]&n=1"),
            ("/hooks?api-key=abc&n=1", "/hooks?api-key=[hidden]&n=1"),
            ("Authorization: Basic YW5u OjE=\nHost: shop.test", "Authorization: [hidden]\nHost: shop.test"),
            ("Stripe-Signature: t=1,v1=abc; x\nDate: today", "Stripe-Signature: [hidden]\nDate: today"),
            ("'db_password' => 'pa&ss', 'n' => 1", "'db_password' => '[hidden]', 'n' => 1"),
            ("CSRF token mismatch. Password required", "CSRF token mismatch. Password required"),
            ("the secret:", "the secret:"),
        ] {
            assert_eq!(hide_named(text), shown);
        }
    }

    #[test]
    fn an_agent_reads_the_webhook_and_the_answer_without_what_the_headers_keep_secret() {
        let signature = "5257a869e7ecebeda32affa62cdca3fa";
        let webhook = WebhookDetail {
            summary: caught(101, "/stripe?token=abc", "1", Some(500)),
            headers: vec![("stripe-signature".into(), format!("t=1492774577,v1={signature}")), ("user-agent".into(), "Stripe/1.0".into())],
            body: format!(r#"{{"id":"evt_1","key":"sk_live_{signature}"}}"#),
            response_headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
            response_body: format!("<h1>Undefined array key</h1><td>v1 {signature}</td><script>x()</script>"),
        };
        let text = describe(&webhook);
        for told in ["POST /stripe?token=[hidden]", "answered 500", "evt_1", "Undefined array key"] {
            assert!(text.contains(told), "{told}: {text}");
        }
        for hidden in [signature, "abc", "<h1>", "x()"] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
        let silent = WebhookDetail { summary: WebhookSummary { status: None, error: Some("Nothing answers.".into()), ..webhook.summary.clone() }, body: String::new(), ..webhook };
        let text = describe(&silent);
        assert!(text.contains("didn't answer: Nothing answers.") && text.ends_with("Its body:\n(empty)"), "{text}");
    }
}

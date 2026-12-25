//! Notifications on the user's phone, through the ntfy or Pushover app, as well as the Mac's
//! banners: by default only while they're away from the Mac. Where to send them is kept in
//! the Keychain, as a topic is as good as a password to anyone who knows it.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

/// The services Settings offers; empty sends nothing to the phone.
pub const SERVICES: &[&str] = &["", "ntfy", "pushover"];
/// When to send: empty is only while the user is away from the Mac.
pub const WHEN: &[&str] = &["", "always"];
/// After how many minutes without use of the Mac the user can count as away.
pub const AWAY_AFTER: &[&str] = &["1", "2", "5", "10", "15", "30"];
/// The minutes when a setting can't be read, as Settings offers by default.
const AWAY_AFTER_DEFAULT: u64 = 5;
/// Where ntfy's topics are when only a topic's name is given.
const NTFY: &str = "https://ntfy.sh";
const PUSHOVER: &str = "https://api.pushover.net/1/messages.json";

/// Keychain accounts: ntfy's topic address, and Pushover's user key and app token.
pub const NTFY_TOPIC: &str = "phone_ntfy";
pub const PUSHOVER_USER: &str = "phone_pushover_user";
pub const PUSHOVER_TOKEN: &str = "phone_pushover_token";

/// Why the last notification on each service didn't reach the phone, until one does or the
/// service's address changes.
static LAST_ERROR: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// What a notification is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    /// A task: it finished, failed, or needs the user.
    Task,
    /// Mail the user's app sent. It often holds reset links, codes or customers' addresses, so
    /// it stays on the Mac.
    Mail,
    /// Tidying up Vixen did by itself: nothing to hurry back for, so it stays on the Mac.
    Upkeep,
}

/// Whether a notification goes to the phone as well, with `service` picked in Settings.
pub fn wanted(service: &str, about: About) -> bool {
    !service.is_empty() && about == About::Task
}

/// One notification on its way: JSON, posted to the service.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub service: &'static str,
    pub url: String,
    pub body: Value,
}

/// A topic's address as `server/topic`: a whole address, or only a topic's name on ntfy.sh.
pub fn ntfy_address(address: &str) -> Result<(String, String), String> {
    let address = address.trim().trim_end_matches('/');
    let (server, topic) = match address.rsplit_once('/') {
        Some((server, topic)) if server.starts_with("https://") || server.starts_with("http://") => (server.to_string(), topic),
        None => (NTFY.to_string(), address),
        Some(_) => return Err("Give the topic's whole address, such as https://ntfy.sh/your-topic, or only its name.".into()),
    };
    let host = server.split_once("://").map_or("", |(_, host)| host);
    if host.is_empty() || host.contains('/') {
        return Err("Give the topic's whole address, such as https://ntfy.sh/your-topic, or only its name.".into());
    }
    // Unencrypted, anyone on the way reads the topic: only a server on this Mac may go without.
    if server.starts_with("http://") && !is_loopback(host_name(host)) {
        return Err("Use an https:// address: over http:// anyone on the network can read the topic.".into());
    }
    if topic.is_empty() || topic.len() > 64 || !topic.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("A topic's name is letters, digits, - and _, up to 64 of them.".into());
    }
    Ok((server, topic.to_string()))
}

/// The host of `user:password@host:port`, without the sign-in or the port.
fn host_name(host: &str) -> &str {
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    if host.starts_with('[') { host.split_once(']').map_or(host, |(name, _)| name).trim_start_matches('[') } else { host.split_once(':').map_or(host, |(name, _)| name) }
}

fn is_loopback(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// `text` cut to `most` characters, as a service refuses longer ones.
fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_string();
    }
    let kept: String = text.chars().take(most - 1).collect();
    format!("{kept}…")
}

/// Pushover refuses titles and messages longer than these.
const PUSHOVER_TITLE: usize = 250;
const PUSHOVER_MESSAGE: usize = 1024;

/// Pushover's user keys and app tokens are 30 letters and digits.
pub fn pushover_key(key: &str, what: &str) -> Result<String, String> {
    let key = key.trim();
    if key.len() == 30 && key.chars().all(|c| c.is_ascii_alphanumeric()) {
        Ok(key.to_string())
    } else {
        Err(format!("That doesn't look like a Pushover {what}: it's 30 letters and digits."))
    }
}

/// The notification to send on `service`, with what the Keychain holds for it.
pub fn request(service: &str, secret: impl Fn(&str) -> Option<String>, title: &str, body: &str) -> Result<Request, String> {
    match service {
        "ntfy" => {
            let address = secret(NTFY_TOPIC).ok_or("Save the ntfy topic to send to in Settings.")?;
            let (server, topic) = ntfy_address(&address)?;
            Ok(Request { service: "ntfy", url: server, body: json!({ "topic": topic, "title": title, "message": body }) })
        }
        "pushover" => {
            let (Some(user), Some(token)) = (secret(PUSHOVER_USER), secret(PUSHOVER_TOKEN)) else {
                return Err("Save your Pushover user key and app token in Settings.".into());
            };
            let (title, body) = (cut(title, PUSHOVER_TITLE), cut(body, PUSHOVER_MESSAGE));
            Ok(Request { service: "Pushover", url: PUSHOVER.into(), body: json!({ "token": token, "user": user, "title": title, "message": body }) })
        }
        _ => Err("Choose ntfy or Pushover in Settings to get notifications on your phone.".into()),
    }
}

/// What Settings shows of where notifications go, without giving the secret away.
pub fn hint(service: &str, secret: impl Fn(&str) -> Option<String>) -> String {
    let tail = |text: &str| -> String {
        let chars: Vec<char> = text.chars().collect();
        chars[chars.len().saturating_sub(3)..].iter().collect()
    };
    match service {
        "ntfy" => secret(NTFY_TOPIC)
            .and_then(|address| ntfy_address(&address).ok())
            // Never a password in the address: only the host shows.
            .map(|(server, topic)| {
                let host = server.split_once("://").map_or(server.as_str(), |(_, host)| host);
                format!("{}/…{}", host.rsplit_once('@').map_or(host, |(_, host)| host), tail(&topic))
            })
            .unwrap_or_default(),
        "pushover" => match (secret(PUSHOVER_USER), secret(PUSHOVER_TOKEN)) {
            (Some(user), Some(_)) => format!("user key …{}", tail(&user)),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Send one notification.
pub async fn send(request: Request) -> Result<(), String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(15)).user_agent(concat!("Vixen/", env!("CARGO_PKG_VERSION"))).build().map_err(|e| e.to_string())?;
    let service = request.service;
    let response = client
        .post(&request.url)
        .json(&request.body)
        .send()
        .await
        .map_err(|e| format!("Couldn't reach {service}: {}. Check this Mac's connection.", crate::engine::plain_error(&e)))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let said = reason(&response.text().await.unwrap_or_default());
    Err(if said.is_empty() { format!("{service} refused the notification ({status}).") } else { format!("{service} refused the notification ({status}): {said}") })
}

/// Why a service refused a notification, from its answer: Pushover's `errors`, ntfy's `error`,
/// or a short plain answer. Empty when there's nothing readable.
fn reason(answer: &str) -> String {
    let said = match serde_json::from_str::<Value>(answer) {
        Ok(json) => match (json["errors"].as_array(), json["error"].as_str()) {
            (Some(errors), _) => errors.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
            (None, Some(error)) => error.to_string(),
            (None, None) => String::new(),
        },
        // A web page, as a proxy's error, says nothing a person can use here.
        Err(_) if answer.trim_start().starts_with('<') => String::new(),
        Err(_) => answer.split_whitespace().collect::<Vec<_>>().join(" "),
    };
    let said = cut(said.trim(), 160);
    if said.is_empty() || said.ends_with(['.', '!', '?', '…']) { said } else { format!("{said}.") }
}

/// Send one notification, remembering whether it got there for Settings to show.
pub async fn send_noted(request: Request) -> Result<(), String> {
    let service = request.service.to_lowercase();
    let sent = send(request).await;
    note_error(&service, sent.as_ref().err().cloned().unwrap_or_default());
    sent
}

/// Remember why a notification on `service` (`ntfy` or `pushover`) didn't arrive; empty forgets it.
pub fn note_error(service: &str, error: String) {
    let mut errors = LAST_ERROR.lock().unwrap();
    if error.is_empty() {
        errors.remove(service);
    } else {
        errors.insert(service.to_string(), error);
    }
}

/// Why the last notification on `service` didn't reach the phone; empty once one does.
pub fn last_error(service: &str) -> String {
    LAST_ERROR.lock().unwrap().get(service).cloned().unwrap_or_default()
}

/// How long the Mac's keyboard and mouse have gone unused, from `ioreg`'s `HIDIdleTime` in nanoseconds.
fn idle_seconds(ioreg: &str) -> Option<u64> {
    let line = ioreg.lines().find(|line| line.contains("\"HIDIdleTime\""))?;
    let nanos: u64 = line.split('=').nth(1)?.trim().parse().ok()?;
    Some(nanos / 1_000_000_000)
}

/// How long the Mac goes unused before the user counts as away, from the setting's minutes.
pub fn away_after(minutes: &str) -> Duration {
    Duration::from_mins(minutes.parse().unwrap_or(AWAY_AFTER_DEFAULT))
}

/// Whether the user is away from the Mac: it has gone unused for `after`.
pub fn is_away(after: Duration) -> bool {
    let output = Command::new("/usr/sbin/ioreg").args(["-c", "IOHIDSystem", "-d", "4"]).output();
    counts_as_away(output.ok().and_then(|output| idle_seconds(&String::from_utf8_lossy(&output.stdout))), after)
}

/// Whether a Mac unused for `idle` seconds says the user is away. One that can't tell does, so
/// a notification isn't lost.
fn counts_as_away(idle: Option<u64>, after: Duration) -> bool {
    idle.is_none_or(|idle| idle >= after.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn secrets(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(account, secret)| ((*account).to_string(), (*secret).to_string())).collect();
        move |account| pairs.iter().find(|(name, _)| name == account).map(|(_, secret)| secret.clone())
    }

    #[test]
    fn an_ntfy_topic_is_a_whole_address_or_a_name_on_ntfy_sh() {
        assert_eq!(ntfy_address("vixen-x7Q").unwrap(), ("https://ntfy.sh".into(), "vixen-x7Q".into()));
        assert_eq!(ntfy_address(" https://push.example.com/alerts/ ").unwrap(), ("https://push.example.com".into(), "alerts".into()));
        assert_eq!(ntfy_address("http://127.0.0.1:8080/t").unwrap(), ("http://127.0.0.1:8080".into(), "t".into()));
        assert!(ntfy_address("https://ntfy.sh/a/b").is_err(), "one topic, not a path");
        assert!(ntfy_address("ntfy.sh/topic").is_err(), "an address needs its scheme");
        assert!(ntfy_address("my topic").is_err());
        assert!(ntfy_address("").is_err());
    }

    #[test]
    fn an_ntfy_address_without_https_is_only_for_a_server_on_this_mac() {
        assert!(ntfy_address("http://localhost/t").is_ok());
        assert!(ntfy_address("http://[::1]:80/t").is_ok());
        assert!(ntfy_address("http://me:secret@127.0.0.1:8080/t").is_ok());
        assert!(ntfy_address("http://push.example.com/t").unwrap_err().contains("https://"));
        assert!(ntfy_address("http://localhost@push.example.com/t").is_err(), "the host, not the sign-in, counts");
        assert!(ntfy_address("http://127.example.com/t").is_err(), "a name that starts like a loopback address isn't one");
    }

    #[test]
    fn pushover_gets_a_title_and_message_short_enough_to_take() {
        let (user, token) = ("u".repeat(30), "a".repeat(30));
        let sent = request("pushover", secrets(&[(PUSHOVER_USER, &user), (PUSHOVER_TOKEN, &token)]), &"t".repeat(300), &"é".repeat(2000)).unwrap();
        let (title, message) = (sent.body["title"].as_str().unwrap(), sent.body["message"].as_str().unwrap());
        assert_eq!((title.chars().count(), message.chars().count()), (PUSHOVER_TITLE, PUSHOVER_MESSAGE));
        assert!(title.ends_with('…') && message.ends_with('…'));
    }

    #[test]
    fn a_notification_goes_to_ntfys_server_with_its_topic_and_to_pushover_with_its_keys() {
        let ntfy = request("ntfy", secrets(&[(NTFY_TOPIC, "https://ntfy.sh/vixen-x7Q")]), "Fix the cart", "Needs you").unwrap();
        assert_eq!(ntfy, Request { service: "ntfy", url: "https://ntfy.sh".into(), body: json!({ "topic": "vixen-x7Q", "title": "Fix the cart", "message": "Needs you" }) });

        let user = "u".repeat(30);
        let token = "a".repeat(30);
        let pushover = request("pushover", secrets(&[(PUSHOVER_USER, &user), (PUSHOVER_TOKEN, &token)]), "Fix the cart", "Done").unwrap();
        assert_eq!(pushover, Request { service: "Pushover", url: PUSHOVER.into(), body: json!({ "token": token, "user": user, "title": "Fix the cart", "message": "Done" }) });
        assert!(request("pushover", secrets(&[(PUSHOVER_USER, "u")]), "t", "b").unwrap_err().contains("app token"));
        assert!(request("ntfy", secrets(&[]), "t", "b").unwrap_err().contains("topic"));
    }

    #[test]
    fn settings_show_where_notifications_go_without_the_secret() {
        assert_eq!(hint("ntfy", secrets(&[(NTFY_TOPIC, "vixen-x7Q")])), "ntfy.sh/…x7Q");
        assert_eq!(hint("ntfy", secrets(&[(NTFY_TOPIC, "https://me:hunter2@push.example.com/alerts")])), "push.example.com/…rts", "no password");
        assert_eq!(hint("pushover", secrets(&[(PUSHOVER_USER, "abcdefghijklmnopqrstuvwxyz1234"), (PUSHOVER_TOKEN, "x")])), "user key …234");
        assert_eq!(hint("pushover", secrets(&[(PUSHOVER_USER, "abc")])), "", "half set up shows nothing");
        assert_eq!(hint("", secrets(&[(NTFY_TOPIC, "t")])), "");
    }

    #[test]
    fn only_tasks_reach_the_phone_never_caught_mail() {
        assert!(wanted("ntfy", About::Task));
        assert!(!wanted("ntfy", About::Mail), "mail can hold reset links and codes");
        assert!(!wanted("pushover", About::Mail));
        assert!(!wanted("ntfy", About::Upkeep), "old tasks deleted by themselves can wait");
        assert!(!wanted("", About::Task), "no service picked");
    }

    #[test]
    fn a_half_set_up_service_says_why_and_keeps_its_error_apart_from_the_others() {
        let missing = request("pushover", secrets(&[(PUSHOVER_USER, "abcdefghijklmnopqrstuvwxyz1234")]), "t", "b").err().unwrap_or_default();
        assert!(!missing.is_empty(), "a missing app token is refused");
        note_error("pushover", missing.clone());
        assert_eq!(last_error("pushover"), missing);
        assert_eq!(last_error("ntfy"), "", "ntfy doesn't show Pushover's error");
        note_error("pushover", String::new());
        assert_eq!(last_error("pushover"), "", "saving the keys again forgets it");
    }

    #[test]
    fn pushover_keys_are_thirty_letters_and_digits() {
        assert_eq!(pushover_key(&format!(" {} ", "a1".repeat(15)), "user key").unwrap(), "a1".repeat(15));
        assert!(pushover_key("short", "user key").unwrap_err().contains("Pushover user key"));
        assert!(pushover_key(&"a-".repeat(15), "app token").is_err());
    }

    #[test]
    fn the_macs_idle_time_is_read_from_ioreg() {
        let ioreg = "+-o IOHIDSystem  <class IOHIDSystem>\n    |   \"HIDIdleTime\" = 312000000000\n    |   \"HIDOther\" = 1\n";
        assert_eq!(idle_seconds(ioreg), Some(312));
        assert_eq!(idle_seconds("nothing here"), None);
    }

    #[test]
    fn the_user_is_away_once_the_mac_went_unused_for_the_minutes_they_picked() {
        for minutes in AWAY_AFTER {
            let after = away_after(minutes);
            let seconds = minutes.parse::<u64>().unwrap() * 60;
            assert!(!counts_as_away(Some(seconds - 1), after), "{minutes}");
            assert!(counts_as_away(Some(seconds), after), "{minutes}");
            assert!(counts_as_away(None, after), "a Mac that can't tell");
        }
        assert_eq!(away_after("soon"), Duration::from_mins(5));
    }

    /// A one-request HTTP server that answers `status` and hands back what it was sent.
    async fn server(status: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut received = Vec::new();
            let mut buffer = [0u8; 4096];
            // Read the headers, then as much body as they announce.
            loop {
                let read = socket.read(&mut buffer).await.unwrap();
                received.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&received).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length =
                        head.lines().find_map(|line| line.to_lowercase().strip_prefix("content-length:").map(|value| value.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
                if read == 0 {
                    break;
                }
            }
            let answer = if status.starts_with("200") { "{}" } else { "topic is reserved" };
            socket.write_all(format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}", answer.len()).as_bytes()).await.unwrap();
            String::from_utf8_lossy(&received).to_string()
        });
        (address, handle)
    }

    #[tokio::test]
    async fn an_ntfy_notification_is_posted_to_the_topics_server_with_its_title() {
        let (address, received) = server("200 OK").await;
        let sending = request("ntfy", secrets(&[(NTFY_TOPIC, &format!("{address}/vixen-x7Q"))]), "Fix the cart — done", "It's ready to merge.").unwrap();
        send_noted(sending).await.unwrap();
        let received = received.await.unwrap();
        assert!(received.starts_with("POST / HTTP/1.1"), "{received}");
        let body: Value = serde_json::from_str(received.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({ "topic": "vixen-x7Q", "title": "Fix the cart — done", "message": "It's ready to merge." }));
        assert_eq!(last_error("ntfy"), "");
    }

    #[tokio::test]
    async fn a_refused_notification_says_what_the_service_answered() {
        let (address, received) = server("403 Forbidden").await;
        let error = send(request("ntfy", secrets(&[(NTFY_TOPIC, &format!("{address}/taken"))]), "t", "b").unwrap()).await.unwrap_err();
        received.await.unwrap();
        assert_eq!(error, "ntfy refused the notification (403 Forbidden): topic is reserved.");
    }

    #[test]
    fn a_refusal_says_what_the_service_meant_not_its_json() {
        let pushover = r#"{"user":"invalid","errors":["user identifier is not a valid user, group, or subscribed user key"],"status":0,"request":"5042853c"}"#;
        assert_eq!(reason(pushover), "user identifier is not a valid user, group, or subscribed user key.");
        assert_eq!(reason(r#"{"code":40301,"http":403,"error":"forbidden","link":"https://ntfy.sh/docs"}"#), "forbidden.");
        assert_eq!(reason(r#"{"status":0}"#), "", "nothing readable says nothing");
        assert_eq!(reason("<html>\n<body>Bad gateway</body></html>"), "", "nor does a web page");
    }

    #[tokio::test]
    async fn a_service_that_cant_be_reached_says_so_plainly() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let error = send(request("ntfy", secrets(&[(NTFY_TOPIC, &format!("{address}/vixen-x7Q"))]), "t", "b").unwrap()).await.unwrap_err();
        assert_eq!(error, "Couldn't reach ntfy: the connection failed. Check this Mac's connection.");
    }
}

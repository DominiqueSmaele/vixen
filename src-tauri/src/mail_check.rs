//! Checks on a caught mail before real people get it: whether its links open.
//! Links that look like they work only once (password resets, verifications) are left alone
//! unless the user asks, since opening one can use it up.

use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;

/// How long one link may take to answer.
const LINK_TIMEOUT: Duration = Duration::from_secs(10);
/// How many links are opened at once.
const PARALLEL_LINKS: usize = 8;
/// Words in an address that mark a link meant to be opened once.
const ONE_TIME_WORDS: &[&str] = &["token", "signature", "verify", "verification", "reset", "confirm", "unsubscribe", "magic", "invite", "activate", "otp"];

/// How one link fared.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    Works,
    Broken,
    /// Not opened: a one-time link, or not a web address.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct LinkCheck {
    pub url: String,
    pub state: LinkState,
    /// The HTTP status, when the link answered.
    pub status: Option<u16>,
    /// What went wrong or why it was skipped, in a sentence.
    pub note: String,
}

/// Whether opening `url` could use it up, judging by its words.
pub fn is_one_time(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let after_host = lower.split_once("://").map_or(lower.as_str(), |(_, rest)| rest.split_once('/').map_or("", |(_, path)| path));
    ONE_TIME_WORDS.iter().any(|word| after_host.contains(word))
}

/// Open each link, several at once, and say how each fared, in the order given.
pub async fn check_links(client: &reqwest::Client, links: &[String], include_one_time: bool) -> Vec<LinkCheck> {
    let limit = Arc::new(tokio::sync::Semaphore::new(PARALLEL_LINKS));
    let mut tasks = tokio::task::JoinSet::new();
    for (index, url) in links.iter().enumerate() {
        let (client, url, limit) = (client.clone(), url.clone(), limit.clone());
        tasks.spawn(async move {
            let _turn = limit.acquire_owned().await;
            (index, check_link(&client, &url, include_one_time).await)
        });
    }
    let mut checks: Vec<(usize, LinkCheck)> = tasks.join_all().await;
    checks.sort_by_key(|(index, _)| *index);
    checks.into_iter().map(|(_, check)| check).collect()
}

async fn check_link(client: &reqwest::Client, url: &str, include_one_time: bool) -> LinkCheck {
    let result = |state: LinkState, status: Option<u16>, note: &str| LinkCheck { url: url.to_string(), state, status, note: note.to_string() };
    let lower = url.to_ascii_lowercase();
    if ["mailto:", "tel:", "sms:"].iter().any(|scheme| lower.starts_with(scheme)) {
        return result(LinkState::Skipped, None, "Not a web address.");
    }
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return result(LinkState::Broken, None, "A relative link: mail apps have no site to open it on. Use the full address.");
    }
    if is_one_time(url) && !include_one_time {
        return result(LinkState::Skipped, None, "Looks like a one-time link; opening it could use it up.");
    }
    match client.get(url).timeout(LINK_TIMEOUT).send().await {
        Ok(response) if response.status().is_success() || response.status().is_redirection() => result(LinkState::Works, Some(response.status().as_u16()), ""),
        Ok(response) => {
            let status = response.status();
            result(LinkState::Broken, Some(status.as_u16()), &format!("It answered {status}."))
        }
        Err(error) if error.is_timeout() => result(LinkState::Broken, None, "It didn't answer within 10 seconds."),
        Err(error) if error.is_connect() => result(LinkState::Broken, None, "Nothing answers there. Is the app running?"),
        Err(error) => result(LinkState::Broken, None, &format!("It couldn't be opened: {error}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A site where `/ok` works, `/gone` is 404, and every request is counted.
    async fn site() -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let read = socket.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                    let path = request.split_whitespace().nth(1).unwrap_or_default().to_string();
                    log.lock().unwrap().push(path.clone());
                    let status = if path.starts_with("/gone") { "404 Not Found" } else { "200 OK" };
                    let _ = socket.write_all(format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok").as_bytes()).await;
                });
            }
        });
        (base, seen)
    }

    #[test]
    fn one_time_links_are_told_by_their_path_not_their_host() {
        assert!(is_one_time("https://shop.test/password/reset/abc?email=a"));
        assert!(is_one_time("https://shop.test/email/verify/1/hash?signature=x"));
        assert!(!is_one_time("https://shop.test/orders/12"));
        assert!(!is_one_time("https://reset-shop.example.com/"), "the host doesn't count");
    }

    #[tokio::test]
    async fn links_that_work_break_or_could_be_used_up_are_told_apart() {
        let (base, seen) = site().await;
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let links = vec![
            format!("{base}/ok"),
            format!("{base}/gone"),
            format!("{base}/password/reset/abc"),
            format!("http://{closed}/"),
            "/orders/12".to_string(),
            "mailto:help@shop.test".to_string(),
        ];
        let checks = check_links(&reqwest::Client::new(), &links, false).await;
        let states: Vec<(LinkState, Option<u16>)> = checks.iter().map(|check| (check.state.clone(), check.status)).collect();
        assert_eq!(
            states,
            [
                (LinkState::Works, Some(200)),
                (LinkState::Broken, Some(404)),
                (LinkState::Skipped, None),
                (LinkState::Broken, None),
                (LinkState::Broken, None),
                (LinkState::Skipped, None),
            ]
        );
        assert!(checks[3].note.contains("Is the app running?"));
        assert!(checks[4].note.contains("relative link"));
        assert!(!seen.lock().unwrap().iter().any(|path| path.contains("reset")), "the one-time link wasn't opened");

        let anyway = check_links(&reqwest::Client::new(), &[format!("{base}/password/reset/abc")], true).await;
        assert_eq!(anyway[0].state, LinkState::Works);
    }
}

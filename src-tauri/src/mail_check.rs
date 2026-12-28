//! Checks on a caught mail before real people get it: whether its links open, and what common
//! mail apps will get wrong. Links that look like they work only once (password resets,
//! verifications) are left alone unless the user asks, since opening one can use it up.

use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;

/// How long one link may take to answer.
const LINK_TIMEOUT: Duration = Duration::from_secs(10);
/// How many links are opened at once.
const PARALLEL_LINKS: usize = 8;
/// How many redirects one link may take before it counts as broken.
const MAX_REDIRECTS: usize = 10;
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
    // The host ends at the first `/`, `?` or `#`: `https://shop.test?token=abc` has no path but a query.
    let after_host = lower.split_once("://").map_or(lower.as_str(), |(_, rest)| rest.find(['/', '?', '#']).map_or("", |at| &rest[at..]));
    ONE_TIME_WORDS.iter().any(|word| after_host.contains(word))
}

/// The client links are checked with. It follows no redirects by itself: each address a link
/// leads on to is looked at first, as a click-tracking link may lead on to a one-time one.
pub fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("Vixen/", env!("CARGO_PKG_VERSION"), " (link check)"))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())
}

/// Open each link, several at once, and say how each fared, in the order given. `client` is
/// one from `client()`.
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
    let is_web = lower.starts_with("http://") || lower.starts_with("https://");
    if !is_web && has_scheme(&lower) {
        return result(LinkState::Skipped, None, "Not a web address.");
    }
    if !is_web {
        return result(LinkState::Broken, None, "A relative link: mail apps have no site to open it on. Use the full address.");
    }
    if is_one_time(url) && !include_one_time {
        return result(LinkState::Skipped, None, "Looks like a one-time link; opening it could use it up.");
    }
    let Ok(mut at) = reqwest::Url::parse(url) else {
        return result(LinkState::Broken, None, "It isn't a valid web address.");
    };
    for _ in 0..=MAX_REDIRECTS {
        let response = match client.get(at.clone()).timeout(LINK_TIMEOUT).send().await {
            Ok(response) => response,
            Err(error) if error.is_timeout() => return result(LinkState::Broken, None, "It didn't answer within 10 seconds."),
            Err(error) if error.is_connect() => return result(LinkState::Broken, None, "Nothing answers there. Is the app running?"),
            Err(error) => return result(LinkState::Broken, None, &format!("It couldn't be opened: {error}.")),
        };
        let status = response.status();
        if !status.is_redirection() {
            return if status.is_success() {
                result(LinkState::Works, Some(status.as_u16()), "")
            } else {
                result(LinkState::Broken, Some(status.as_u16()), &format!("It answered {status}."))
            };
        }
        // Where it leads on to, looked at before it's opened.
        let next = response.headers().get(reqwest::header::LOCATION).and_then(|location| location.to_str().ok()).and_then(|location| at.join(location).ok());
        let Some(next) = next else { return result(LinkState::Works, Some(status.as_u16()), "") };
        if is_one_time(next.as_str()) && !include_one_time {
            return result(LinkState::Skipped, Some(status.as_u16()), "It leads on to what looks like a one-time link; opening that could use it up.");
        }
        at = next;
    }
    result(LinkState::Broken, None, &format!("It redirects more than {MAX_REDIRECTS} times."))
}

/// Whether `url` starts with a scheme, like `mailto:` or `javascript:`, rather than being relative.
fn has_scheme(url: &str) -> bool {
    url.split_once(':')
        .is_some_and(|(scheme, _)| scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
}

/// Something in a mail that some mail apps show differently, or not at all.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Issue {
    pub title: String,
    /// What happens and what to do instead.
    pub detail: String,
}

/// Gmail cuts off HTML larger than this and shows a "View entire message" link.
const GMAIL_CLIP: usize = 102 * 1024;

/// Well-known gaps in mail apps: what to look for in the squeezed HTML (lower case, no
/// whitespace), the title, and what happens. Only gaps that are long and widely documented.
const RULES: &[(&[&str], &str, &str)] = &[
    (&["<script"], "Scripts", "Every mail app removes scripts, so nothing they do happens."),
    (&["@font-face", "fonts.googleapis.com"], "Web fonts", "Gmail and Outlook for Windows show a fallback font instead. Name one in font-family."),
    (&["<svg", ".svg\"", ".svg'"], "SVG images", "Gmail and Outlook for Windows don't show SVG. Use PNG or JPEG."),
    (&["var(--"], "CSS variables", "Gmail and Outlook for Windows ignore var(), so those styles are lost. Write the values out."),
    (&["position:absolute", "position:fixed"], "Positioning", "Gmail and Outlook for Windows ignore position, so the layout falls apart."),
    (
        &["display:flex", "display:inline-flex", "display:grid", "display:inline-grid"],
        "Flexbox or grid",
        "Outlook for Windows ignores them and stacks everything. Lay out with tables.",
    ),
    (&["background-image:", "background:url("], "Background images", "Outlook for Windows doesn't show CSS background images. Keep text readable without them."),
    (&["border-radius"], "Rounded corners", "Outlook for Windows draws square corners."),
    (&["<video"], "Video", "Only Apple Mail plays video in a mail. Elsewhere it's missing, so link to it from an image."),
];

/// What common mail apps will get wrong in this mail. `html` is the HTML as sent, before
/// Vixen inlines its images; `has_text` says whether there's a plain-text version.
pub fn compatibility(html: Option<&str>, has_text: bool) -> Vec<Issue> {
    let issue = |title: &str, detail: String| Issue { title: title.to_string(), detail };
    let mut issues = Vec::new();
    let Some(html) = html else { return issues };
    let squeezed: String = html.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    for (patterns, title, detail) in RULES {
        if patterns.iter().any(|pattern| squeezed.contains(pattern)) {
            issues.push(issue(title, (*detail).to_string()));
        }
    }
    if html.len() > GMAIL_CLIP {
        issues.push(issue("Gmail cuts it off", format!("The HTML is {} KB. Gmail hides everything past 102 KB behind a link.", html.len() / 1024)));
    }
    let images = images(html);
    let local = images.iter().filter(|image| is_local(&image.src)).count();
    if local > 0 {
        let detail = if local == 1 {
            "1 image points at this Mac or uses a relative address. Sent anywhere else, it's missing.".to_string()
        } else {
            format!("{local} images point at this Mac or use a relative address. Sent anywhere else, they're missing.")
        };
        issues.push(issue("Images only this Mac can load", detail));
    }
    if images.iter().any(|image| image.src.starts_with("data:")) {
        issues.push(issue("Images written into the HTML", "Gmail doesn't show data: images. Host them, or attach them and refer to them with cid:.".to_string()));
    }
    let unlabelled = images.iter().filter(|image| !image.has_alt).count();
    if unlabelled > 0 {
        issues.push(issue(
            "Images without alt text",
            format!(
                "{} {} no alt text. People who block images or use a screen reader get nothing in their place.",
                count(unlabelled, "image"),
                if unlabelled == 1 { "has" } else { "have" }
            ),
        ));
    }
    if !has_text {
        issues.push(issue("No plain-text version", "Some mail apps and spam filters expect one next to the HTML.".to_string()));
    }
    issues
}

fn count(n: usize, noun: &str) -> String {
    if n == 1 { format!("1 {noun}") } else { format!("{n} {noun}s") }
}

struct Image {
    src: String,
    has_alt: bool,
}

/// Each `<img>`'s address and whether it has an alt attribute.
fn images(html: &str) -> Vec<Image> {
    let lower = html.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut rest = 0;
    while let Some(at) = lower[rest..].find("<img") {
        let start = rest + at;
        let end = lower[start..].find('>').map_or(lower.len(), |end| start + end);
        let tag = &html[start..end];
        let tag_lower = &lower[start..end];
        let src = tag_lower.find("src=").map(|at| attribute_value(&tag[at + 4..])).unwrap_or_default();
        found.push(Image { src, has_alt: tag_lower.contains("alt=") });
        rest = end;
    }
    found
}

/// The value at the start of `text`, quoted or not.
fn attribute_value(text: &str) -> String {
    match text.chars().next() {
        Some(quote @ ('"' | '\'')) => text[1..].split(quote).next().unwrap_or_default().trim().to_string(),
        // The slash that closes the tag isn't part of it: `<img src=logo.png/>`.
        _ => text
            .split(|c: char| c.is_whitespace() || c == '>')
            .next()
            .map(|value| value.strip_suffix('/').filter(|_| value.len() == text.len()).unwrap_or(value))
            .unwrap_or_default()
            .to_string(),
    }
}

/// Whether an image address only works on this Mac: localhost, a local domain, or relative.
fn is_local(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    if lower.starts_with("cid:") || lower.starts_with("data:") || lower.is_empty() {
        return false;
    }
    let Some(rest) = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://")).or_else(|| lower.strip_prefix("//")) else {
        return true;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit_once(':').filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit())).map_or(host, |(host, _)| host);
    let last_label = host.rsplit_once('.').map(|(_, label)| label);
    matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]") || matches!(last_label, Some("test" | "local" | "localhost"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn titles(issues: &[Issue]) -> Vec<&str> {
        issues.iter().map(|issue| issue.title.as_str()).collect()
    }

    #[test]
    fn a_table_layout_with_hosted_images_and_a_text_part_has_no_known_problems() {
        let html = r#"<table><tr><td style="font-family: Arial"><img src="https://cdn.shop.example/logo.png" alt="Shop"><img src="cid:banner" alt=""></td></tr></table>"#;
        assert!(compatibility(Some(html), true).is_empty());
        assert!(compatibility(None, true).is_empty(), "a text-only mail has nothing to check");
    }

    #[test]
    fn modern_css_and_local_images_are_named_with_what_happens() {
        let html = r#"<style>@font-face{font-family:Inter} .row { display : flex; color: var(--ink) } .card{border-radius:8px}</style>
            <div style="position: absolute"><img src="http://127.0.0.1:8101/logo.png"><img src='/img/hero.jpg' alt="Hero"><img src="https://shop.test/a.png" alt="A"><img src="data:image/png;base64,xx" alt="B"></div><script>track()</script>"#;
        let issues = compatibility(Some(html), false);
        assert_eq!(
            titles(&issues),
            [
                "Scripts",
                "Web fonts",
                "CSS variables",
                "Positioning",
                "Flexbox or grid",
                "Rounded corners",
                "Images only this Mac can load",
                "Images written into the HTML",
                "Images without alt text",
                "No plain-text version"
            ]
        );
        assert!(issues[6].detail.starts_with("3 images point at this Mac"), "{}", issues[6].detail);
        assert!(issues[8].detail.starts_with("1 image has no alt text"), "{}", issues[8].detail);
    }

    #[test]
    fn one_local_image_is_named_in_the_singular() {
        let issues = compatibility(Some(r#"<img src="https://shop.test/logo.png" alt="Logo">"#), true);
        let local = issues.iter().find(|issue| issue.title == "Images only this Mac can load").expect("a local image is named");
        assert!(local.detail.starts_with("1 image points at this Mac or uses a relative address. Sent anywhere else, it's missing."), "{}", local.detail);
    }

    #[test]
    fn gmail_clipping_counts_the_html_as_sent() {
        let big = format!("<p>{}</p>", "x".repeat(GMAIL_CLIP));
        assert_eq!(titles(&compatibility(Some(&big), true)), ["Gmail cuts it off"]);
    }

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
                    // Click-tracking links lead on: /l/1 to a one-time link, /l/2 to /ok, /l/3 to itself.
                    let leads_to = match path.as_str() {
                        "/l/1" => Some("/password/reset/xyz"),
                        "/l/2" => Some("../ok"),
                        "/l/3" => Some("/l/3"),
                        _ => None,
                    };
                    let reply = if let Some(location) = leads_to {
                        format!("HTTP/1.1 302 Found\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    } else {
                        let status = if path.starts_with("/gone") { "404 Not Found" } else { "200 OK" };
                        format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok")
                    };
                    let _ = socket.write_all(reply.as_bytes()).await;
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
        assert!(!is_one_time("https://reset-shop.example.com"), "nor does a host on its own");
    }

    #[test]
    fn a_one_time_link_with_a_query_but_no_path_is_still_told_apart() {
        assert!(is_one_time("https://shop.test?token=abc"));
        assert!(is_one_time("https://shop.test:8000?signature=x"));
        assert!(is_one_time("https://shop.test#/verify/abc"));
        assert!(!is_one_time("https://shop.test?page=2"));
    }

    #[tokio::test]
    async fn links_that_arent_web_addresses_are_skipped_not_called_relative() {
        use LinkState::{Broken, Skipped};
        let links: Vec<String> =
            ["javascript:void(0)", "cid:logo", "data:text/html,hi", "ftp://files.shop.test/a", "tel:+3212", "orders/12", "/orders/12:edit"].map(String::from).to_vec();
        let checks = check_links(&client().unwrap(), &links, false).await;
        let states: Vec<LinkState> = checks.into_iter().map(|check| check.state).collect();
        assert_eq!(states, [Skipped, Skipped, Skipped, Skipped, Skipped, Broken, Broken]);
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
        let checks = check_links(&client().unwrap(), &links, false).await;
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

        let anyway = check_links(&client().unwrap(), &[format!("{base}/password/reset/abc")], true).await;
        assert_eq!(anyway[0].state, LinkState::Works);
    }

    #[tokio::test]
    async fn a_link_that_leads_on_to_a_one_time_link_isnt_followed_there() {
        let (base, seen) = site().await;
        let links = [format!("{base}/l/1"), format!("{base}/l/2"), format!("{base}/l/3")];
        let checks = check_links(&client().unwrap(), &links, false).await;
        let states: Vec<(LinkState, Option<u16>)> = checks.iter().map(|check| (check.state.clone(), check.status)).collect();
        assert_eq!(states, [(LinkState::Skipped, Some(302)), (LinkState::Works, Some(200)), (LinkState::Broken, None)]);
        assert!(checks[0].note.contains("leads on to what looks like a one-time link"), "{}", checks[0].note);
        assert!(checks[2].note.contains("redirects more than"), "{}", checks[2].note);
        let opened = seen.lock().unwrap().clone();
        assert!(opened.contains(&"/l/2".to_string()) && opened.contains(&"/ok".to_string()), "a relative address is followed: {opened:?}");
        assert!(!opened.iter().any(|path| path.contains("reset/xyz")), "the one-time link it leads to wasn't opened: {opened:?}");

        let anyway = check_links(&client().unwrap(), &[format!("{base}/l/1")], true).await;
        assert_eq!((anyway[0].state.clone(), anyway[0].status), (LinkState::Works, Some(200)), "followed when the user asks");
    }

    #[test]
    fn an_image_address_without_quotes_is_read_whole() {
        let hosted = compatibility(Some("<img src=https://cdn.shop.example/logo.png alt=Shop><img src=https://cdn.shop.example/b.png alt=B />"), true);
        assert!(hosted.is_empty(), "{:?}", titles(&hosted));
        let closed = attribute_value("https://cdn.shop.example/logo.png/");
        assert_eq!(closed, "https://cdn.shop.example/logo.png");
        assert_eq!(titles(&compatibility(Some("<img src=/img/hero.jpg alt=Hero>"), true)), ["Images only this Mac can load"]);
    }
}

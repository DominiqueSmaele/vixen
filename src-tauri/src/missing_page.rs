//! What the window shows when a development build can't load its page. Such a build has no UI
//! inside: it loads it from the Vite dev server that `cargo tauri dev` starts. Run on its own,
//! as `target/debug/vixen`, it would open as an empty window that says nothing.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use std::time::Duration;
use tauri::{AppHandle, Manager, Url};

/// How long the dev server gets to accept a connection. It runs on this Mac, so it's quick.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// The page itself. The window is see-through, so it brings its own background.
const PAGE: &str = r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<title>Vixen</title>
<style>
    :root { color-scheme: light dark; }
    body { margin: 0; height: 100vh; display: grid; place-content: center; text-align: center; font: 14px/1.6 -apple-system, sans-serif; background: Canvas; color: CanvasText; }
    h1 { margin: 0 0 8px; font-size: 18px; }
    p { margin: 0; }
    code { font-family: ui-monospace, monospace; }
</style>
<h1>The dev server isn’t running</h1>
<p>Quit this Vixen and start it with <code>cargo tauri dev</code>.</p>
</html>
"#;

/// Say what's missing in the window, and in the terminal, when this build needs the dev server
/// and it doesn't answer. Builds with the UI inside never look.
pub fn explain_if_missing(app: &AppHandle) {
    if !tauri::is_dev() {
        return;
    }
    let Some(server) = app.config().build.dev_url.clone() else { return };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if answers(&server).await {
            return;
        }
        eprintln!(
            "The dev server at {server} isn't running, so Vixen's window has no page. Start Vixen with `cargo tauri dev`, or put the UI inside with `cargo tauri build --debug --no-bundle`."
        );
        // Going to a page rather than running a script: scripts wait for a first page to load.
        let shown = page_url().and_then(|page| match app.get_webview_window("main") {
            Some(window) => window.navigate(page).map_err(|e| e.to_string()),
            None => Ok(()),
        });
        if let Err(error) = shown {
            eprintln!("Vixen couldn't show that in its window: {error}");
        }
    });
}

/// Whether something accepts connections at this address.
async fn answers(server: &Url) -> bool {
    let (Some(host), Some(port)) = (server.host_str(), server.port_or_known_default()) else { return false };
    matches!(tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect((host, port))).await, Ok(Ok(_)))
}

/// The page as an address the window can go to without a server.
fn page_url() -> Result<Url, String> {
    Url::parse(&format!("data:text/html;charset=utf-8;base64,{}", BASE64.encode(PAGE))).map_err(|e| format!("Couldn't make the page's address: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_dev_server_answers_while_it_runs_and_not_after_it_stops() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Url::parse(&format!("http://localhost:{}", listener.local_addr().unwrap().port())).unwrap();
        assert!(answers(&server).await);

        drop(listener);
        assert!(!answers(&server).await);
    }

    #[test]
    fn the_page_says_how_to_start_vixen_and_needs_no_server() {
        let url = page_url().unwrap();
        assert_eq!(url.scheme(), "data");
        let (_, encoded) = url.as_str().split_once("base64,").unwrap();
        let page = String::from_utf8(BASE64.decode(encoded).unwrap()).unwrap();
        assert!(page.contains("cargo tauri dev"), "{page}");
        assert!(!page.contains("http"), "it loads nothing else");
    }
}

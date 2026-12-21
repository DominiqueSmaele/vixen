//! Vixen updates itself. A release build looks for a newer version soon after it opens and
//! then every few hours, while Settings › General allows it, and the user can look at once
//! with Check Now. A newer version downloads in the background and is checked against the
//! updater key in `tauri.conf.json`; the window then offers to restart into it.
//!
//! What the latest version is comes from `updates/latest.json` on the repository's main
//! branch (the endpoint in `tauri.conf.json`), which `scripts/release.sh` writes for each
//! release. Debug builds, such as `cargo tauri dev` and the tests, never look.

use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tauri::{AppHandle, Emitter, Runtime};
use tauri_plugin_updater::{Error, Update, Updater, UpdaterBuilder, UpdaterExt};

/// Whether this build updates itself. Debug builds never do, so working on Vixen can't
/// replace the app being worked on.
pub const SUPPORTED: bool = !cfg!(debug_assertions);

/// How long after Vixen opens the first check waits, so it doesn't slow the start.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);

/// How often Vixen looks for a newer version in the background.
const CHECK_EVERY: Duration = Duration::from_hours(4);

/// How often the background loop wakes to see whether a check is due. Timers pause while
/// the Mac sleeps, so the wall clock decides, and a check that failed is tried again soon.
const WAKE_EVERY: Duration = Duration::from_mins(10);

/// How long asking for the list of updates, or downloading one, may take.
const REQUEST_TIMEOUT: Duration = Duration::from_mins(10);

/// Where people can download Vixen themselves when updating fails.
const RELEASES_URL: &str = "https://github.com/DominiqueSmaele/vixen/releases";

/// The event the window hears when an update has downloaded and waits for a restart.
pub const READY_EVENT: &str = "update-ready";

/// The event the window hears when an update the user asked for couldn't download.
pub const FAILED_EVENT: &str = "update-failed";

/// The event the window hears, with the new `UpdateStatus`, when a download starts or ends.
pub const STATUS_EVENT: &str = "update-status";

/// A newer Vixen, downloaded and verified, that the next restart installs.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ReadyUpdate {
    pub version: String,
    /// What changed, from the release's notes; empty when it has none.
    pub notes: String,
}

/// What the window needs to show about updates.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct UpdateStatus {
    /// False in debug builds, which never update themselves.
    pub supported: bool,
    /// The version running now.
    pub current: String,
    pub ready: Option<ReadyUpdate>,
    /// The version downloading now, if any.
    pub downloading: Option<String>,
}

/// The update Vixen found and downloaded, and when it last looked.
#[derive(Default)]
pub struct Updates {
    /// The downloaded update and its verified bytes, installed on restart.
    ready: Mutex<Option<(Update, Vec<u8>)>>,
    /// The version being downloaded, so two checks don't fetch it twice.
    downloading: Mutex<Option<String>>,
    /// When Vixen last heard back from the update server.
    last_checked: Mutex<Option<SystemTime>>,
}

impl Updates {
    pub fn status<R: Runtime>(&self, app: &AppHandle<R>) -> UpdateStatus {
        UpdateStatus { supported: SUPPORTED, current: app.package_info().version.to_string(), ready: self.ready(), downloading: self.downloading() }
    }

    pub fn downloading(&self) -> Option<String> {
        self.downloading.lock().unwrap().clone()
    }

    pub fn ready(&self) -> Option<ReadyUpdate> {
        self.ready.lock().unwrap().as_ref().map(|(update, _)| ready_update(update))
    }

    /// Ask the update server whether there's a newer Vixen. None when this one is the latest.
    pub async fn check(&self, updater: &Updater) -> Result<Option<Update>, String> {
        let found = updater.check().await.map_err(|error| check_error(&error))?;
        *self.last_checked.lock().unwrap() = Some(SystemTime::now());
        Ok(found)
    }

    /// Mark `version` as downloading, unless it (or a newer one) is already downloaded or on
    /// its way. True when the caller should now `fetch` it.
    pub fn claim(&self, version: &str) -> bool {
        let ready = self.ready.lock().unwrap().as_ref().map(|(ready, _)| ready.version.clone());
        let mut downloading = self.downloading.lock().unwrap();
        if !should_download(version, ready.as_deref(), downloading.as_deref()) {
            return false;
        }
        *downloading = Some(version.to_string());
        true
    }

    /// Download an update `claim` returned true for, and check its signature. None when a
    /// newer one became ready meanwhile; then nothing new is ready.
    pub async fn fetch(&self, update: Update) -> Result<Option<ReadyUpdate>, String> {
        let downloaded = update.download(|_, _| {}, || {}).await;
        {
            // A newer version may have started downloading meanwhile: that one is still on its way.
            let mut downloading = self.downloading.lock().unwrap();
            if downloading.as_deref() == Some(update.version.as_str()) {
                *downloading = None;
            }
        }
        let bytes = downloaded.map_err(|error| download_error(&update.version, &error))?;
        let mut ready = self.ready.lock().unwrap();
        // Downloads overlap: one of an older version that finishes last mustn't replace a newer one.
        if !is_newer_than(&update.version, ready.as_ref().map(|(ready, _)| ready.version.as_str())) {
            return Ok(None);
        }
        let view = ready_update(&update);
        *ready = Some((update, bytes));
        Ok(Some(view))
    }

    /// Put the downloaded update in place of the running app. Vixen keeps running the old
    /// version until it restarts. If it fails, the update stays ready to try again.
    pub fn install(&self) -> Result<ReadyUpdate, String> {
        let (update, bytes) = self.ready.lock().unwrap().take().ok_or("There's no update to install. Check for updates in Settings › General.")?;
        match update.install(&bytes) {
            Ok(()) => Ok(ready_update(&update)),
            Err(error) => {
                let message = install_error(&update.version, &error);
                *self.ready.lock().unwrap() = Some((update, bytes));
                Err(message)
            }
        }
    }

    fn last_checked(&self) -> Option<SystemTime> {
        *self.last_checked.lock().unwrap()
    }
}

/// The updater Vixen checks with: the endpoint and key in `tauri.conf.json`, moving forward only.
pub fn updater_builder<R: Runtime>(app: &AppHandle<R>) -> UpdaterBuilder {
    app.updater_builder().version_comparator(|current, release| is_newer(&current, &release.version)).timeout(REQUEST_TIMEOUT)
}

fn updater<R: Runtime>(app: &AppHandle<R>) -> Result<Updater, String> {
    updater_builder(app).build().map_err(|error| format!("Vixen can't update itself from where it runs ({error}). Download the latest version from {RELEASES_URL}."))
}

/// Check Now: look at once, and download a newer version in the background, announcing it
/// with `READY_EVENT`, or `FAILED_EVENT` when the download fails. Returns the newer version.
pub async fn check_now<R: Runtime>(app: &AppHandle<R>, updates: &Arc<Updates>) -> Result<Option<String>, String> {
    if !SUPPORTED {
        return Err("This is a development build of Vixen, which doesn't update itself. Install a release to get updates.".into());
    }
    let Some(update) = updates.check(&updater(app)?).await? else {
        return Ok(None);
    };
    let version = update.version.clone();
    // Claimed before answering, so the window shows the download as soon as Check Now returns.
    if claim_announced(app, updates, &version) {
        let (app, updates) = (app.clone(), updates.clone());
        tauri::async_runtime::spawn(async move {
            if let Err(error) = fetch_announced(&app, &updates, update).await {
                let _ = app.emit(FAILED_EVENT, error);
            }
        });
    }
    Ok(Some(version))
}

/// `Updates::claim`, telling the window when the download starts.
fn claim_announced<R: Runtime>(app: &AppHandle<R>, updates: &Updates, version: &str) -> bool {
    let claimed = updates.claim(version);
    if claimed {
        let _ = app.emit(STATUS_EVENT, updates.status(app));
    }
    claimed
}

/// `Updates::fetch`, telling the window when the download ends, however it ends.
async fn fetch_announced<R: Runtime>(app: &AppHandle<R>, updates: &Updates, update: Update) -> Result<Option<ReadyUpdate>, String> {
    let result = updates.fetch(update).await;
    if let Ok(Some(ready)) = &result {
        let _ = app.emit(READY_EVENT, ready);
    }
    let _ = app.emit(STATUS_EVENT, updates.status(app));
    result
}

/// Look for updates in the background while `enabled` says so. Failures are only logged:
/// nobody asked, so a toast would only be in the way.
pub fn watch<R: Runtime>(app: AppHandle<R>, updates: Arc<Updates>, enabled: impl Fn() -> bool + Send + 'static) {
    if !SUPPORTED {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK_AFTER).await;
        loop {
            if enabled()
                && is_due(updates.last_checked(), SystemTime::now())
                && let Err(error) = look_quietly(&app, &updates).await
            {
                eprintln!("{error}");
            }
            tokio::time::sleep(WAKE_EVERY).await;
        }
    });
}

async fn look_quietly<R: Runtime>(app: &AppHandle<R>, updates: &Updates) -> Result<Option<ReadyUpdate>, String> {
    match updates.check(&updater(app)?).await? {
        Some(update) if claim_announced(app, updates, &update.version) => fetch_announced(app, updates, update).await,
        _ => Ok(None),
    }
}

/// Whether `found` is a newer Vixen than `current`. Vixen only moves forward: a list that
/// announces the same or an older version, as a stale cache might, isn't an update.
pub fn is_newer(current: &semver::Version, found: &semver::Version) -> bool {
    found > current
}

/// Whether to download `found`: only when it's newer than the version downloaded and the one
/// on its way.
fn should_download(found: &str, ready: Option<&str>, downloading: Option<&str>) -> bool {
    is_newer_than(found, ready) && is_newer_than(found, downloading)
}

/// Whether version `found` is newer than `other`; anything is newer than nothing. Versions
/// that aren't semver only count as newer when they differ.
fn is_newer_than(found: &str, other: Option<&str>) -> bool {
    let Some(other) = other else { return true };
    match (semver::Version::parse(found), semver::Version::parse(other)) {
        (Ok(found), Ok(other)) => found > other,
        _ => found != other,
    }
}

/// Whether a background check is due, `CHECK_EVERY` after the last one that got an answer.
fn is_due(last_checked: Option<SystemTime>, now: SystemTime) -> bool {
    match last_checked {
        None => true,
        // A clock set back counts as due.
        Some(last) => now.duration_since(last).map_or(true, |since| since >= CHECK_EVERY),
    }
}

fn ready_update(update: &Update) -> ReadyUpdate {
    ReadyUpdate { version: update.version.clone(), notes: update.body.as_deref().unwrap_or_default().trim().to_string() }
}

fn is_signature_error(error: &Error) -> bool {
    matches!(error, Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) | Error::MissingSignedVersion | Error::SignedVersionMismatch { .. })
}

fn check_error(error: &Error) -> String {
    match error {
        Error::Reqwest(_) | Error::Network(_) => "Vixen couldn't reach its update server. Check your internet connection and try again.".into(),
        Error::ReleaseNotFound | Error::Serialization(_) | Error::TargetNotFound(_) | Error::TargetsNotFound(_) => {
            format!("Vixen couldn't read the list of updates. Try again later, or download the latest version from {RELEASES_URL}.")
        }
        _ => format!("Vixen couldn't check for updates ({error}). Try again later."),
    }
}

fn download_error(version: &str, error: &Error) -> String {
    if is_signature_error(error) {
        format!("The download of Vixen {version} isn't signed by Vixen's makers, so it wasn't installed. Download it from {RELEASES_URL} instead.")
    } else {
        format!("Vixen {version} couldn't download ({error}). Check your internet connection and try again.")
    }
}

fn install_error(version: &str, error: &Error) -> String {
    format!("Vixen {version} couldn't be installed ({error}). Try again, or download it from {RELEASES_URL}.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use tauri::test::MockRuntime;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn version(text: &str) -> semver::Version {
        text.parse().unwrap()
    }

    #[test]
    fn only_a_higher_version_is_an_update() {
        assert!(is_newer(&version("0.0.2"), &version("0.0.3")));
        assert!(is_newer(&version("0.0.9"), &version("0.1.0")));
        assert!(is_newer(&version("0.1.0-beta.1"), &version("0.1.0")), "a release follows its pre-releases");
        assert!(!is_newer(&version("0.0.3"), &version("0.0.3")), "the same version isn't an update");
        assert!(!is_newer(&version("0.0.3"), &version("0.0.2")), "a stale list never moves Vixen back");
        assert!(!is_newer(&version("0.1.0"), &version("0.1.0-beta.1")));
    }

    #[test]
    fn a_version_already_downloaded_or_on_its_way_isnt_fetched_again() {
        assert!(should_download("0.0.3", None, None));
        assert!(!should_download("0.0.3", Some("0.0.3"), None));
        assert!(!should_download("0.0.3", None, Some("0.0.3")));
        assert!(should_download("0.0.4", Some("0.0.3"), None), "a newer release replaces the one waiting");
    }

    #[test]
    fn an_older_version_is_never_fetched_over_a_newer_one_downloaded_or_on_its_way() {
        assert!(!should_download("0.0.3", Some("0.0.4"), None), "a stale list doesn't replace the newer update waiting");
        assert!(!should_download("0.0.3", None, Some("0.0.4")));
        assert!(should_download("0.0.10", None, Some("0.0.9")), "versions compare as numbers");
        assert!(!is_newer_than("0.0.9", Some("0.0.10")), "so an older one finishing last doesn't become the ready one");
        assert!(is_newer_than("0.0.9", None));
    }

    #[test]
    fn checks_in_the_background_every_few_hours_by_the_wall_clock() {
        let now = SystemTime::now();
        assert!(is_due(None, now), "the first check");
        assert!(!is_due(Some(now - Duration::from_secs(60)), now));
        assert!(!is_due(Some(now - CHECK_EVERY + Duration::from_secs(1)), now));
        assert!(is_due(Some(now - CHECK_EVERY), now));
        assert!(is_due(Some(now + Duration::from_secs(60)), now), "a clock set back");
    }

    #[test]
    fn errors_say_what_to_do_next() {
        let offline = check_error(&Error::Network("connection refused".into()));
        assert_eq!(offline, "Vixen couldn't reach its update server. Check your internet connection and try again.");
        assert!(check_error(&Error::ReleaseNotFound).contains(RELEASES_URL));
        assert!(download_error("0.0.3", &Error::MissingSignedVersion).starts_with("The download of Vixen 0.0.3 isn't signed by Vixen's makers"));
        assert!(download_error("0.0.3", &Error::Network("timed out".into())).starts_with("Vixen 0.0.3 couldn't download"));
    }

    #[tokio::test]
    async fn debug_builds_never_update_themselves() {
        let installed = installed_vixen("debug");
        let (app, _) = pretend_vixen("https://example.invalid/latest.json", &installed);
        let updates = Arc::new(Updates::default());
        let error = check_now(app.handle(), &updates).await.unwrap_err();
        assert_eq!(error, "This is a development build of Vixen, which doesn't update itself. Install a release to get updates.");
        assert!(!updates.status(app.handle()).supported, "the window says so too");
        assert_eq!(updates.last_checked(), None, "nothing was asked");
    }

    #[test]
    fn release_builds_look_at_the_list_on_main_with_vixens_own_key() {
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = &config["plugins"]["updater"];
        assert_eq!(updater["endpoints"], serde_json::json!(["https://raw.githubusercontent.com/DominiqueSmaele/vixen/main/updates/latest.json"]));
        assert_eq!(updater["requireSignedVersion"], true, "a list can't pair a new version with an old download");
        assert_ne!(updater["pubkey"].as_str().unwrap(), TEST_KEY.trim(), "not the tests' throwaway key");
        assert!(updater.get("dangerousInsecureTransportProtocol").is_none());
    }

    /// The public half of a throwaway key; its private half was deleted once it had signed
    /// `fixtures/Vixen.app.tar.gz` (a pretend Vixen.app) as version 99.0.0.
    const TEST_KEY: &str = include_str!("updates/fixtures/test-key.pub");
    const PACKAGE: &[u8] = include_bytes!("updates/fixtures/Vixen.app.tar.gz");
    const SIGNATURE: &str = include_str!("updates/fixtures/Vixen.app.tar.gz.sig");

    /// Serves one update list and one download on 127.0.0.1, as GitHub would.
    async fn serve(list: impl Fn(&str) -> String + Send + 'static, package: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let list = list(&base);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).to_string();
                let (kind, body) =
                    if request.starts_with("GET /latest.json") { ("application/json", list.as_bytes().to_vec()) } else { ("application/octet-stream", package.clone()) };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
        });
        format!("{base}/latest.json")
    }

    fn list(version: &str, signature: &str) -> impl Fn(&str) -> String {
        let (version, signature) = (version.to_string(), signature.to_string());
        move |base| {
            serde_json::json!({
                "version": version,
                "notes": "Faster agents.",
                "pub_date": "2026-12-17T12:00:00Z",
                "platforms": { "darwin-aarch64": { "signature": signature, "url": format!("{base}/Vixen.app.tar.gz") } },
            })
            .to_string()
        }
    }

    /// A pretend Vixen 0.1.0 that looks for updates at `endpoint`, installed at `installed`.
    fn pretend_vixen(endpoint: &str, installed: &Path) -> (tauri::App<MockRuntime>, Updater) {
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".into(),
            serde_json::json!({ "pubkey": TEST_KEY.trim(), "endpoints": [endpoint], "requireSignedVersion": true, "dangerousInsecureTransportProtocol": true }),
        );
        let app = tauri::test::mock_builder().plugin(tauri_plugin_updater::Builder::new().build()).build(context).unwrap();
        let updater = updater_builder(app.handle()).executable_path(installed.join("Contents/MacOS/vixen")).target("darwin-aarch64").build().unwrap();
        (app, updater)
    }

    fn installed_vixen(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-updates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = dir.join("Vixen.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/MacOS/vixen"), "#!/bin/sh\necho \"Vixen 0.1.0\"\n").unwrap();
        app
    }

    #[tokio::test]
    async fn finds_downloads_verifies_and_installs_a_signed_update() {
        let installed = installed_vixen("good");
        let endpoint = serve(list("99.0.0", SIGNATURE.trim()), PACKAGE.to_vec()).await;
        let (_app, updater) = pretend_vixen(&endpoint, &installed);
        let updates = Updates::default();

        let update = updates.check(&updater).await.unwrap().expect("99.0.0 is newer than 0.1.0");
        assert!(updates.last_checked().is_some());
        assert!(updates.claim(&update.version));
        assert_eq!(updates.downloading().as_deref(), Some("99.0.0"), "the window can say it's downloading");
        assert!(!updates.claim(&update.version), "it isn't downloaded twice at once");
        let ready = updates.fetch(update.clone()).await.unwrap();
        assert_eq!(ready, Some(ReadyUpdate { version: "99.0.0".into(), notes: "Faster agents.".into() }));
        assert_eq!(updates.downloading(), None, "done downloading");
        assert!(!updates.claim(&update.version), "it isn't downloaded again once ready");
        assert_eq!(updates.ready().map(|ready| ready.version).as_deref(), Some("99.0.0"));

        assert_eq!(updates.install().unwrap().version, "99.0.0");
        let replaced = std::fs::read_to_string(installed.join("Contents/MacOS/vixen")).unwrap();
        assert!(replaced.contains("Vixen 99.0.0"), "the new app is in the old one's place: {replaced}");
        assert_eq!(updates.ready(), None);
    }

    #[tokio::test]
    async fn a_download_that_doesnt_match_its_signature_is_never_ready() {
        let installed = installed_vixen("tampered");
        let mut tampered = PACKAGE.to_vec();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        let endpoint = serve(list("99.0.0", SIGNATURE.trim()), tampered).await;
        let (_app, updater) = pretend_vixen(&endpoint, &installed);
        let updates = Updates::default();

        let update = updates.check(&updater).await.unwrap().unwrap();
        assert!(updates.claim(&update.version));
        let error = updates.fetch(update).await.unwrap_err();
        assert_eq!(updates.downloading(), None, "a failed download isn't shown as downloading");
        assert!(error.starts_with("The download of Vixen 99.0.0 isn't signed by Vixen's makers"), "{error}");
        assert_eq!(updates.ready(), None);
        assert!(std::fs::read_to_string(installed.join("Contents/MacOS/vixen")).unwrap().contains("0.1.0"));
    }

    #[tokio::test]
    async fn a_list_that_pairs_a_new_version_with_an_older_download_is_refused() {
        let installed = installed_vixen("mismatch");
        // The package is signed as 99.0.0; the list claims more.
        let endpoint = serve(list("100.0.0", SIGNATURE.trim()), PACKAGE.to_vec()).await;
        let (_app, updater) = pretend_vixen(&endpoint, &installed);
        let updates = Updates::default();

        let update = updates.check(&updater).await.unwrap().unwrap();
        assert!(updates.claim(&update.version));
        assert!(updates.fetch(update).await.is_err());
        assert_eq!(updates.ready(), None);
    }

    #[tokio::test]
    async fn the_latest_version_is_no_update() {
        let installed = installed_vixen("latest");
        let endpoint = serve(list("0.1.0", SIGNATURE.trim()), PACKAGE.to_vec()).await;
        let (_app, updater) = pretend_vixen(&endpoint, &installed);
        assert!(Updates::default().check(&updater).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_unreachable_update_server_says_to_check_the_connection() {
        let installed = installed_vixen("offline");
        // A port nothing listens on: bound, then let go.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (_app, updater) = pretend_vixen(&format!("http://127.0.0.1:{port}/latest.json"), &installed);
        let Err(error) = Updates::default().check(&updater).await else { panic!("nothing answered, so it can't be up to date") };
        assert!(error.contains("Check your internet connection"), "{error}");
    }
}

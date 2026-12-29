//! Getting the browser agents use: Google's Chrome for Testing build of the headless shell,
//! downloaded into Vixen's own folder the first time it's needed, so it works on a Mac
//! without Chrome and never touches the user's own browser. A download that stops halfway
//! leaves nothing behind: the new version only takes its place once it has started once.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Google's list of current Chrome for Testing builds and where to download them.
pub const INDEX_URL: &str = "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";
/// The program inside the download.
const PROGRAM: &str = "chrome-headless-shell";
/// How long Google's list of versions may take: a small file, but a connection can go silent.
const INDEX_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the whole download may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(30);
/// How long the new browser gets to report its version.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// How old a half-finished download must be before it counts as abandoned.
const ABANDONED: Duration = Duration::from_hours(1);

/// Numbers this process's downloads, so two at once never share a file.
static DOWNLOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The download's name for this Mac's kind of processor.
pub fn platform() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Some("mac-arm64"),
        "x86_64" => Some("mac-x64"),
        _ => None,
    }
}

/// The stable version and its download address for `platform`, from Google's list.
pub fn pick_download(index: &Value, platform: &str) -> Option<(String, String)> {
    let stable = &index["channels"]["Stable"];
    let version = stable["version"].as_str()?.to_string();
    let url = stable["downloads"][PROGRAM].as_array()?.iter().find(|download| download["platform"] == platform)?["url"].as_str()?.to_string();
    Some((version, url))
}

/// A version's parts as numbers, so 10.0 sorts after 9.0.
fn version_key(version: &str) -> Vec<u64> {
    version.split('.').map(|part| part.parse().unwrap_or(0)).collect()
}

/// The program inside an unpacked version folder: the download keeps it in a folder named
/// after the platform.
fn program_in(version_dir: &Path) -> Option<PathBuf> {
    let direct = version_dir.join(PROGRAM);
    if direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(version_dir).ok()?.flatten().map(|entry| entry.path().join(PROGRAM)).find(|program| program.is_file())
}

/// The newest installed version in `dir` and its program.
pub fn installed(dir: &Path) -> Option<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Half-finished downloads and unpacks start with a dot.
            if name.starts_with('.') {
                return None;
            }
            Some((name, program_in(&entry.path())?))
        })
        .collect();
    found.sort_by_key(|(version, _)| version_key(version));
    found.pop()
}

/// Download the current stable version into `dir`, unless it's already there, and remove
/// older ones but `in_use`, the one a running browser was started from. `progress` hears the
/// bytes so far and the total, when the server says it.
pub async fn install(client: &reqwest::Client, dir: &Path, index_url: &str, in_use: Option<&str>, progress: impl Fn(u64, Option<u64>)) -> Result<(String, PathBuf), String> {
    let platform = platform().ok_or("The browser is only available for Macs with Apple or Intel processors.")?;
    let index: Value = client
        .get(index_url)
        .timeout(INDEX_TIMEOUT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| format!("Couldn't reach Google's list of browser versions: {e}. Check the internet connection and try again."))?
        .json()
        .await
        .map_err(|_| "Google's list of browser versions couldn't be read. Try again later.".to_string())?;
    let (version, url) = pick_download(&index, platform).ok_or("Google's list of browser versions has no download for this Mac. Try again later.")?;
    if let Some((current, program)) = installed(dir)
        && current == version
    {
        return Ok((current, program));
    }

    std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    // Another Vixen (a second copy, or tests) may download at the same moment.
    let attempt = format!("{version}-{}-{}", std::process::id(), DOWNLOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let zip = dir.join(format!(".download-{attempt}.zip"));
    let unpacked = dir.join(format!(".unpack-{attempt}"));
    let _leftovers = Leftovers { zip: &zip, unpacked: &unpacked };
    let result = async {
        download(client, &url, &zip, &progress).await?;
        unpack(&zip, &unpacked).await?;
        let program = program_in(&unpacked).ok_or("The download didn't contain the browser. Try again later.")?;
        check(&program).await?;
        Ok::<(), String>(())
    }
    .await;
    result?;

    let target = dir.join(&version);
    if program_in(&target).is_some() {
        // Someone else finished first; theirs is just as good.
        let _ = std::fs::remove_dir_all(&unpacked);
    } else {
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&unpacked, &target).map_err(|e| format!("Couldn't put the browser in place: {e}"))?;
    }
    remove_others(dir, &version, in_use);
    let program = program_in(&target).ok_or("The browser went missing right after it was unpacked. Try again.")?;
    Ok((version, program))
}

/// What a download leaves beside the browser: gone once this is dropped, also when it's stopped part-way.
struct Leftovers<'a> {
    zip: &'a Path,
    unpacked: &'a Path,
}

impl Drop for Leftovers<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.zip);
        let _ = std::fs::remove_dir_all(self.unpacked);
    }
}

async fn download(client: &reqwest::Client, url: &str, to: &Path, progress: &impl Fn(u64, Option<u64>)) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("The browser download stopped: {e}. Check the internet connection and try again.");
    let mut response = client.get(url).timeout(DOWNLOAD_TIMEOUT).send().await.and_then(reqwest::Response::error_for_status).map_err(|e| failed(&e))?;
    let total = response.content_length();
    let mut file = tokio::fs::File::create(to).await.map_err(|e| format!("Couldn't save the browser download: {e}"))?;
    let mut so_far = 0u64;
    progress(0, total);
    while let Some(chunk) = response.chunk().await.map_err(|e| failed(&e))? {
        file.write_all(&chunk).await.map_err(|e| format!("Couldn't save the browser download: {e}"))?;
        so_far += u64::try_from(chunk.len()).unwrap_or(0);
        progress(so_far, total);
    }
    file.flush().await.map_err(|e| format!("Couldn't save the browser download: {e}"))?;
    if total.is_some_and(|total| total != so_far) {
        return Err("The browser download ended early. Try again.".into());
    }
    Ok(())
}

/// Unpack with macOS's own `ditto`, which keeps the program's permissions and links.
async fn unpack(zip: &Path, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(to);
    let output = tokio::process::Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(zip).arg(to).output().await.map_err(|e| format!("Couldn't unpack the browser: {e}"))?;
    if output.status.success() { Ok(()) } else { Err(format!("Couldn't unpack the browser: {}", String::from_utf8_lossy(&output.stderr).trim())) }
}

/// Start the new browser once, so a download that can't run on this Mac never replaces one that can.
async fn check(program: &Path) -> Result<(), String> {
    let run = tokio::process::Command::new(program).arg("--version").kill_on_drop(true).output();
    match tokio::time::timeout(CHECK_TIMEOUT, run).await {
        Ok(Ok(output)) if output.status.success() => Ok(()),
        Ok(Ok(output)) => Err(format!("The downloaded browser doesn't start on this Mac: {}", String::from_utf8_lossy(&output.stderr).trim())),
        Ok(Err(e)) => Err(format!("The downloaded browser doesn't start on this Mac: {e}")),
        Err(_) => Err("The downloaded browser didn't start in time. Try again.".into()),
    }
}

/// Remove every version but `keep` and `in_use`, and leftovers of downloads that stopped long
/// ago. A running browser starts helpers from its version's folder, so that one stays.
fn remove_others(dir: &Path, keep: &str, in_use: Option<&str>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let abandoned = || entry.metadata().and_then(|meta| meta.modified()).ok().and_then(|modified| modified.elapsed().ok()).is_some_and(|age| age >= ABANDONED);
        if name != keep && Some(name.as_str()) != in_use && (!name.starts_with('.') || abandoned()) {
            let path = entry.path();
            let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-browser-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn index(version: &str, url: &str) -> Value {
        json!({"timestamp": "2026-12-14T00:00:00Z", "channels": {
            "Beta": {"version": "999.0.0.0", "downloads": {PROGRAM: [{"platform": "mac-arm64", "url": "https://example.invalid/beta.zip"}]}},
            "Stable": {"channel": "Stable", "version": version, "revision": "1", "downloads": {
                "chrome": [{"platform": "mac-arm64", "url": "https://example.invalid/chrome.zip"}],
                PROGRAM: [
                    {"platform": "linux64", "url": "https://example.invalid/linux.zip"},
                    {"platform": "mac-arm64", "url": url},
                    {"platform": "mac-x64", "url": format!("{url}?x64")}
                ]
            }}
        }})
    }

    /// A zip like Google's: a platform folder holding the program, here a script that
    /// prints a version (or fails, when `works` is false).
    fn fake_download(dir: &Path, works: bool) -> Vec<u8> {
        let folder = dir.join("zip-source").join("chrome-headless-shell-mac-arm64");
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join(PROGRAM);
        std::fs::write(&program, if works { "#!/bin/sh\necho 'Google Chrome for Testing 1.2.3.4'\n" } else { "#!/bin/sh\necho 'nope' >&2\nexit 1\n" }).unwrap();
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let zip = dir.join("fake.zip");
        assert!(std::process::Command::new("/usr/bin/ditto").args(["-c", "-k", "--keepParent"]).arg(&folder).arg(&zip).status().unwrap().success());
        std::fs::read(zip).unwrap()
    }

    /// Serve the version list at `/index.json` and the zip at `/shell.zip`, for as many requests as come.
    async fn serve(version: &'static str, zip: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let list = index(version, &format!("{base}/shell.zip")).to_string();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let (list, zip) = (list.clone(), zip.clone());
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let read = socket.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let (kind, body) = if request.starts_with("GET /index.json") { ("application/json", list.into_bytes()) } else { ("application/zip", zip) };
                    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        base
    }

    #[test]
    fn a_new_download_leaves_the_version_a_running_browser_uses() {
        let dir = std::env::temp_dir().join(format!("vixen-browser-versions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for version in ["120.0.1", "121.0.2", "122.0.3"] {
            std::fs::create_dir_all(dir.join(version)).unwrap();
        }

        remove_others(&dir, "122.0.3", Some("121.0.2"));

        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["121.0.2", "122.0.3"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn picks_the_stable_headless_shell_for_this_kind_of_mac() {
        let list = index("159.0.8154.107", "https://example.invalid/arm.zip");
        assert_eq!(pick_download(&list, "mac-arm64"), Some(("159.0.8154.107".into(), "https://example.invalid/arm.zip".into())));
        assert_eq!(pick_download(&list, "mac-x64").map(|(_, url)| url), Some("https://example.invalid/arm.zip?x64".into()));
        assert_eq!(pick_download(&list, "win64"), None);
        assert_eq!(pick_download(&json!({}), "mac-arm64"), None);
    }

    #[test]
    fn the_newest_installed_version_wins_and_half_finished_ones_are_ignored() {
        let dir = temp("installed");
        assert_eq!(installed(&dir), None);
        for version in ["9.0.1.0", "10.0.0.0", ".unpack-11.0.0.0-1-0"] {
            let folder = dir.join(version).join("chrome-headless-shell-mac-arm64");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(PROGRAM), "").unwrap();
        }
        std::fs::create_dir_all(dir.join("12.0.0.0")).unwrap();
        let (version, program) = installed(&dir).unwrap();
        assert_eq!(version, "10.0.0.0");
        assert!(program.ends_with("10.0.0.0/chrome-headless-shell-mac-arm64/chrome-headless-shell"), "{}", program.display());
    }

    #[tokio::test]
    async fn downloads_unpacks_and_checks_the_browser_then_removes_older_versions() {
        let dir = temp("download");
        let old = dir.join("1.0.0.0").join("chrome-headless-shell-mac-arm64");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(PROGRAM), "").unwrap();
        let base = serve("2.0.0.0", fake_download(&temp("download-source"), true)).await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let heard = seen.clone();
        let (version, program) =
            install(&reqwest::Client::new(), &dir, &format!("{base}/index.json"), None, move |so_far, total| heard.lock().unwrap().push((so_far, total))).await.unwrap();
        assert_eq!(version, "2.0.0.0");
        assert!(program.is_file());
        assert_eq!(installed(&dir).map(|(version, _)| version), Some("2.0.0.0".into()));
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["2.0.0.0"], "the old version and the zip are gone");
        let (last, total) = *seen.lock().unwrap().last().unwrap();
        assert_eq!(Some(last), total, "progress ends at the full size");

        // Asking again with the same version downloads nothing.
        let again = install(&reqwest::Client::new(), &dir, &format!("{base}/index.json"), None, |_, _| panic!("downloaded again")).await.unwrap();
        assert_eq!(again.0, "2.0.0.0");
    }

    #[tokio::test]
    async fn two_vixens_downloading_at_once_both_get_the_browser_and_leave_others_downloads_alone() {
        let dir = temp("together");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".download-2.0.0.0-99999-0.zip"), "another Vixen's download, still going").unwrap();
        let base = serve("2.0.0.0", fake_download(&temp("together-source"), true)).await;
        let (client, list) = (reqwest::Client::new(), format!("{base}/index.json"));
        let (first, second) = tokio::join!(install(&client, &dir, &list, None, |_, _| {}), install(&client, &dir, &list, None, |_, _| {}));
        assert_eq!(first.unwrap().0, "2.0.0.0");
        assert_eq!(second.unwrap().0, "2.0.0.0");
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, [".download-2.0.0.0-99999-0.zip", "2.0.0.0"]);
    }

    #[tokio::test]
    async fn a_browser_that_doesnt_start_never_replaces_the_one_that_works() {
        let dir = temp("broken");
        let old = dir.join("1.0.0.0").join("chrome-headless-shell-mac-arm64");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(PROGRAM), "").unwrap();
        let base = serve("2.0.0.0", fake_download(&temp("broken-source"), false)).await;
        let error = install(&reqwest::Client::new(), &dir, &format!("{base}/index.json"), None, |_, _| {}).await.unwrap_err();
        assert!(error.contains("doesn't start"), "{error}");
        assert_eq!(installed(&dir).map(|(version, _)| version), Some("1.0.0.0".into()));
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["1.0.0.0"], "nothing half-finished is left behind");
    }

    #[tokio::test]
    async fn says_what_to_do_when_the_list_cant_be_reached() {
        let dir = temp("offline");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let error = install(&reqwest::Client::new(), &dir, &format!("http://{address}/index.json"), None, |_, _| {}).await.unwrap_err();
        assert!(error.contains("Check the internet connection"), "{error}");
    }
}

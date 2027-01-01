//! The browser agents use to try their app end to end: a headless Chrome that Vixen
//! downloads into its own folder the first time it's needed (`install`), starts when an
//! agent first opens a page, and talks to over a pipe (`cdp`). Each agent gets a tab with
//! its own cookies (`page`); tabs nobody used for a while close, and the browser stops
//! once none are left.

mod audit;
mod cdp;
pub mod install;
pub mod page;
pub mod pane;
pub mod size;
mod snapshot;
pub mod uploads;

use page::Page;
use serde::Serialize;
use size::Size;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// How long a tab stays open without being used.
const IDLE: Duration = Duration::from_mins(10);
/// How often idle tabs are looked for.
const IDLE_CHECK: Duration = Duration::from_mins(1);
/// Chrome's switches: a fresh profile that never syncs, updates, prompts or asks the Keychain.
const SWITCHES: &[&str] = &[
    "--remote-debugging-pipe",
    "--no-first-run",
    "--no-default-browser-check",
    "--use-mock-keychain",
    "--password-store=basic",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-default-apps",
    "--disable-sync",
    "--mute-audio",
    "--hide-scrollbars",
];

/// What Settings shows about the browser.
#[derive(Debug, Clone, Default, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BrowserStatus {
    /// The installed version, if there is one.
    pub version: Option<String>,
    /// How far a download is, from 0 to 100, while one runs.
    pub downloading: Option<u8>,
    /// Why the last download failed.
    pub error: Option<String>,
}

/// Tells the window the status changed.
pub type Announce = Arc<dyn Fn(&BrowserStatus) + Send + Sync>;

pub struct Browser {
    /// Where versions are unpacked, one folder each.
    dir: PathBuf,
    /// Google's list of versions; tests point it at a local server.
    index_url: String,
    web: reqwest::Client,
    status: Mutex<BrowserStatus>,
    announce: Announce,
    /// One download at a time: agents that need the browser together wait for the same one.
    /// Never taken while `running` is held.
    installing: tokio::sync::Mutex<()>,
    /// The browser while it runs. Taken after `installing` and before `tabs` when both are wanted.
    running: tokio::sync::Mutex<Option<Running>>,
    /// Each agent's tab, by agent id.
    tabs: Mutex<HashMap<String, Arc<Page>>>,
    /// The size each agent picked, by agent id: it outlives a tab that closed for being idle,
    /// so the next page opens at the same one.
    sizes: Mutex<HashMap<String, Size>>,
    /// The browser launched last, which `stop_now` reaches even while an opening tab holds
    /// `running`, and whose version a download leaves in place.
    launched: Mutex<Option<Launched>>,
    /// The key of the certificates Vixen makes for tasks' apps, as Chrome names keys. Certificates
    /// with it are accepted, and all others checked as always.
    app_key: Mutex<Option<String>>,
}

/// What Vixen must know about a browser it launched, without waiting for `running`.
struct Launched {
    /// Its process group.
    pid: u32,
    profile: PathBuf,
    /// The folder of the version it runs from, in Vixen's browser folder.
    version: Option<String>,
}

/// A running browser.
struct Running {
    /// The `app_key` it was started with.
    app_key: Option<String>,
    /// Which launch it is: an idle watcher only stops the browser it was started for.
    generation: u64,
    connection: Arc<cdp::Connection>,
    /// Its process group, which its helper processes share.
    pid: u32,
    profile: PathBuf,
    /// Chrome's own, without the "Headless" that makes some sites serve a different page.
    user_agent: String,
    _child: tokio::process::Child,
}

impl Running {
    fn stop(&self) {
        crate::process::signal_group(self.pid, libc::SIGKILL);
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

/// A download under way: over once this is dropped, however it ends.
struct Downloading<'a>(&'a Browser);

impl Drop for Downloading<'_> {
    fn drop(&mut self) {
        self.0.set_status(|status| status.downloading = None);
    }
}

/// Numbers each launch and its profile folder, so two never share one.
static PROFILES: AtomicU64 = AtomicU64::new(0);
/// The folder in `dir` of the version `program` belongs to.
fn version_folder(dir: &std::path::Path, program: &std::path::Path) -> Option<String> {
    program.strip_prefix(dir).ok()?.components().next().map(|folder| folder.as_os_str().to_string_lossy().into_owned())
}

/// Whether a tab can go: its browser stopped, or nobody used it for a while.
fn is_idle(tab: &Page) -> bool {
    tab.is_closed() || tab.idle_for() >= IDLE
}

/// Numbers the tabs pages are rendered in for WebFetch.
static RENDERS: AtomicU64 = AtomicU64::new(0);

impl Browser {
    pub fn new(dir: PathBuf, announce: Announce) -> Arc<Self> {
        Self::with_index(dir, install::INDEX_URL.to_string(), announce)
    }

    pub fn with_index(dir: PathBuf, index_url: String, announce: Announce) -> Arc<Self> {
        let status = BrowserStatus { version: install::installed(&dir).map(|(version, _)| version), ..BrowserStatus::default() };
        let web = reqwest::Client::builder().user_agent(concat!("Vixen/", env!("CARGO_PKG_VERSION"))).build().unwrap_or_default();
        Arc::new(Self {
            dir,
            index_url,
            web,
            status: Mutex::new(status),
            announce,
            installing: tokio::sync::Mutex::new(()),
            running: tokio::sync::Mutex::new(None),
            tabs: Mutex::new(HashMap::new()),
            sizes: Mutex::new(HashMap::new()),
            launched: Mutex::new(None),
            app_key: Mutex::new(None),
        })
    }

    pub fn status(&self) -> BrowserStatus {
        self.status.lock().unwrap().clone()
    }

    fn set_status(&self, change: impl FnOnce(&mut BrowserStatus)) {
        let status = {
            let mut status = self.status.lock().unwrap();
            let before = status.clone();
            change(&mut status);
            (*status != before).then(|| status.clone())
        };
        if let Some(status) = status {
            (self.announce)(&status);
        }
    }

    /// Download the current version, unless it's already installed.
    pub async fn install(&self) -> Result<PathBuf, String> {
        let _one_at_a_time = self.installing.lock().await;
        self.set_status(|status| {
            status.downloading = Some(0);
            status.error = None;
        });
        // Dropped part-way when the agent that asked for it is stopped.
        let _downloading = Downloading(self);
        let in_use = self.launched.lock().unwrap().as_ref().and_then(|launched| launched.version.clone());
        let result = install::install(&self.web, &self.dir, &self.index_url, in_use.as_deref(), |so_far, total| {
            let percent = total.filter(|total| *total > 0).map(|total| so_far.saturating_mul(100) / total).unwrap_or(0);
            let percent = u8::try_from(percent.min(100)).unwrap_or(100);
            self.set_status(|status| status.downloading = Some(percent));
        })
        .await;
        match result {
            Ok((version, program)) => {
                self.set_status(|status| {
                    *status = BrowserStatus { version: Some(version), downloading: None, error: None };
                });
                Ok(program)
            }
            Err(error) => {
                self.set_status(|status| {
                    status.downloading = None;
                    status.error = Some(error.clone());
                });
                Err(error)
            }
        }
    }

    /// Delete the downloaded browser. Agents download it again when they next need it.
    pub async fn remove(&self) -> Result<(), String> {
        let _not_while_installing = self.installing.lock().await;
        self.stop().await;
        if self.dir.exists() {
            std::fs::remove_dir_all(&self.dir).map_err(|e| format!("Couldn't remove the browser: {e}"))?;
        }
        self.set_status(|status| *status = BrowserStatus::default());
        Ok(())
    }

    /// The browser's program, downloading it first if it isn't there yet.
    async fn program(&self) -> Result<PathBuf, String> {
        if let Some((_, program)) = install::installed(&self.dir) {
            return Ok(program);
        }
        self.install().await
    }

    /// Whether the browser is downloaded, so using it costs no download.
    pub fn is_installed(&self) -> bool {
        install::installed(&self.dir).is_some()
    }

    /// The HTML of `url` once its scripts ran, from a tab of its own that closes afterwards.
    pub async fn render(self: &Arc<Self>, url: &str) -> Result<String, String> {
        let owner = format!("render-{}", RENDERS.fetch_add(1, Ordering::Relaxed));
        let tab = self.tab(&owner).await?;
        let html = match tab.load(url).await {
            Ok(()) => tab.html().await,
            Err(error) => Err(error),
        };
        self.close_tab(&owner).await;
        html
    }

    /// `owner`'s tab, opening the browser and the tab first if needed.
    pub async fn tab(self: &Arc<Self>, owner: &str) -> Result<Arc<Page>, String> {
        // An agent with a tab gets it without waiting for another agent's download or launch.
        if let Some(tab) = self.open_tab(owner) {
            return Ok(tab);
        }
        // Downloaded before `running` is taken, so a download holds up nobody who already has a
        // browser, and `installing` is never wanted while `running` is held.
        let program = self.program().await?;
        let mut running = self.running.lock().await;
        if let Some(tab) = self.open_tab(owner) {
            return Ok(tab);
        }
        if running.as_ref().is_none_or(|browser| browser.connection.is_closed()) {
            if let Some(stopped) = running.take() {
                self.end(&stopped);
            }
            let launched = self.launch(&program).await?;
            self.watch_idle(launched.generation);
            *running = Some(launched);
        }
        let Some(browser) = running.as_ref() else { return Err(cdp::STOPPED.into()) };
        let tab = Page::create(browser.connection.clone(), &browser.user_agent).await?;
        let picked = self.sizes.lock().unwrap().get(owner).copied();
        if let Some(size) = picked
            && let Err(error) = tab.set_size(size).await
        {
            tab.close().await;
            return Err(error);
        }
        self.tabs.lock().unwrap().insert(owner.to_string(), tab.clone());
        Ok(tab)
    }

    /// `owner`'s tab if it has one open.
    pub fn open_tab(&self, owner: &str) -> Option<Arc<Page>> {
        self.tabs.lock().unwrap().get(owner).filter(|tab| !tab.is_closed()).cloned()
    }

    /// Show `owner`'s pages at `size` from now on, in the tab it has and the ones it opens later.
    pub async fn set_size(&self, owner: &str, size: Size) -> Result<Option<Arc<Page>>, String> {
        // Tabs open under it too, so one opening meanwhile can't miss the new size.
        let _no_tab_opens = self.running.lock().await;
        let tab = self.open_tab(owner);
        if let Some(tab) = &tab {
            tab.set_size(size).await?;
        }
        self.sizes.lock().unwrap().insert(owner.to_string(), size);
        Ok(tab)
    }

    /// Copies of the files at `paths` inside `root`, for a page's file field.
    pub async fn copies(&self, root: &std::path::Path, paths: Vec<String>) -> Result<uploads::Copies, String> {
        let (dir, root) = (self.dir.clone(), root.to_path_buf());
        // Not on the runtime: a video takes a while.
        tokio::task::spawn_blocking(move || uploads::copy(&dir, &root, &paths)).await.map_err(|e| format!("Vixen couldn't copy the files for the browser: {e}"))?
    }

    /// Forget the size `owner` picked: it's gone for good.
    pub fn forget_size(&self, owner: &str) {
        self.sizes.lock().unwrap().remove(owner);
    }

    /// Close `owner`'s tab, forgetting its cookies and size.
    pub async fn close_tab(&self, owner: &str) -> bool {
        self.forget_size(owner);
        let tab = self.tabs.lock().unwrap().remove(owner);
        match tab {
            Some(tab) => {
                tab.close().await;
                true
            }
            None => false,
        }
    }

    async fn launch(&self, program: &std::path::Path) -> Result<Running, String> {
        let generation = PROFILES.fetch_add(1, Ordering::Relaxed);
        uploads::clear_leftovers(&self.dir);
        let profile = std::env::temp_dir().join(format!("vixen-browser-{}-{generation}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        let pipe_error = |e: std::io::Error| format!("Couldn't start the browser: {e}");
        let (child_reads, we_write) = std::io::pipe().map_err(pipe_error)?;
        let (we_read, child_writes) = std::io::pipe().map_err(pipe_error)?;
        let app_key = self.app_key.lock().unwrap().clone();
        let mut command = tokio::process::Command::new(program);
        command.args(SWITCHES);
        if let Some(key) = &app_key {
            command.arg(format!("--ignore-certificate-errors-spki-list={key}"));
        }
        // In an agent's sandbox (its tests start this browser) Chrome can't start a sandbox of its own.
        if std::env::var_os(crate::engine::sandbox::SANDBOXED_VARIABLE).is_some() {
            command.arg("--no-sandbox");
        }
        command
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        crate::process::pass_pipes(&mut command, child_reads.into(), child_writes.into());
        let child = command.spawn().map_err(|e| format!("Couldn't start the browser: {e}. Remove it in Settings and download it again."))?;
        // The child's ends close here, so Vixen sees the pipe end when the browser does.
        drop(command);
        let pid = child.id().unwrap_or(0);
        let version = version_folder(&self.dir, program);
        *self.launched.lock().unwrap() = Some(Launched { pid, profile: profile.clone(), version });
        let reader = tokio::net::unix::pipe::Receiver::from_owned_fd(we_read.into()).map_err(pipe_error)?;
        let writer = tokio::net::unix::pipe::Sender::from_owned_fd(we_write.into()).map_err(pipe_error)?;
        let connection = cdp::Connection::start(reader, writer);
        let running = Running { app_key, generation, connection: connection.clone(), pid, profile, user_agent: String::new(), _child: child };
        let version = match connection.call(None, "Browser.getVersion", serde_json::json!({})).await {
            Ok(version) => version,
            Err(error) => {
                self.end(&running);
                return Err(format!("The browser didn't start: {error} Remove it in Settings and download it again."));
            }
        };
        // Downloads would land in the profile and vanish; refuse them so the agent hears why.
        let _ = connection.call(None, "Browser.setDownloadBehavior", serde_json::json!({ "behavior": "deny" })).await;
        let user_agent = version["userAgent"].as_str().unwrap_or_default().replace("HeadlessChrome", "Chrome");
        Ok(Running { user_agent, ..running })
    }

    /// Close tabs nobody used for a while, and the browser launched as `generation` once none are left.
    fn watch_idle(self: &Arc<Self>, generation: u64) {
        let browser: Weak<Self> = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(IDLE_CHECK).await;
                let Some(browser) = browser.upgrade() else { return };
                if browser.tidy(generation).await {
                    return;
                }
            }
        });
    }

    /// Close the tabs nobody used for a while, and stop the browser launched as `generation` if
    /// no tab is left. Whether that browser is gone, so there's nothing more to watch.
    async fn tidy(&self, generation: u64) -> bool {
        let idle: Vec<String> = self.tabs.lock().unwrap().iter().filter(|(_, tab)| is_idle(tab)).map(|(owner, _)| owner.clone()).collect();
        for owner in idle {
            // Checked again: the agent may have used it since.
            let tab = {
                let mut tabs = self.tabs.lock().unwrap();
                if tabs.get(&owner).is_some_and(|tab| is_idle(tab)) { tabs.remove(&owner) } else { None }
            };
            if let Some(tab) = tab {
                tab.close().await;
            }
        }
        // Under `running`, which a new tab is opened under: one opened just now keeps the browser.
        let mut running = self.running.lock().await;
        if running.as_ref().is_none_or(|browser| browser.generation != generation) {
            return true;
        }
        if !self.tabs.lock().unwrap().is_empty() {
            return false;
        }
        if let Some(browser) = running.take() {
            self.end(&browser);
        }
        true
    }

    /// Accept certificates with the key `pin`. Chrome only hears of it when it starts, so one
    /// that runs without it stops: tabs open again when they're next used.
    pub async fn accept_key(&self, pin: Option<String>) {
        self.app_key.lock().unwrap().clone_from(&pin);
        let mut running = self.running.lock().await;
        if pin.is_none() || running.as_ref().is_none_or(|browser| browser.app_key == pin) {
            return;
        }
        self.tabs.lock().unwrap().clear();
        if let Some(browser) = running.take() {
            self.end(&browser);
        }
    }

    /// Stop the browser, closing every tab.
    pub async fn stop(&self) {
        let mut running = self.running.lock().await;
        self.tabs.lock().unwrap().clear();
        if let Some(browser) = running.take() {
            self.end(&browser);
        }
    }

    /// Stop the browser right away, for when Vixen quits.
    pub fn stop_now(&self) {
        // Not through `running`, which a tab being opened may hold.
        if let Some(launched) = self.launched.lock().unwrap().take() {
            crate::process::signal_group(launched.pid, libc::SIGKILL);
            let _ = std::fs::remove_dir_all(launched.profile);
        }
        if let Ok(mut running) = self.running.try_lock() {
            running.take();
        }
    }

    /// Stop `browser`, which no longer is the one running.
    fn end(&self, browser: &Running) {
        browser.stop();
        let mut launched = self.launched.lock().unwrap();
        if launched.as_ref().is_some_and(|launched| launched.pid == browser.pid) {
            *launched = None;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod status_tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_download_is_reported_and_removing_clears_the_status() {
        let dir = std::env::temp_dir().join(format!("vixen-browser-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let seen = heard.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let browser = Browser::with_index(dir.clone(), format!("http://{address}/index.json"), Arc::new(move |status: &BrowserStatus| seen.lock().unwrap().push(status.clone())));
        assert_eq!(browser.status(), BrowserStatus::default());

        let error = browser.install().await.unwrap_err();
        let heard_now = heard.lock().unwrap().clone();
        assert_eq!(heard_now.first().and_then(|status| status.downloading), Some(0), "the window hears the download start");
        assert_eq!(browser.status().error.as_deref(), Some(error.as_str()));
        assert_eq!(browser.status().downloading, None);

        browser.remove().await.unwrap();
        assert_eq!(browser.status(), BrowserStatus::default());
    }

    #[tokio::test]
    async fn a_download_whose_agent_is_stopped_can_be_started_again() {
        let dir = std::env::temp_dir().join(format!("vixen-browser-dropped-{}", std::process::id()));
        // Takes the connection, and never answers.
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let browser = Browser::with_index(dir, format!("http://{}/index.json", silent.local_addr().unwrap()), Arc::new(|_: &BrowserStatus| {}));
        let asking = browser.clone();
        let download = tokio::spawn(async move { asking.install().await });
        let _connection = silent.accept().await.unwrap();
        assert_eq!(browser.status().downloading, Some(0));
        download.abort();
        assert!(download.await.unwrap_err().is_cancelled());
        assert_eq!(browser.status().downloading, None);
    }

    /// A browser that isn't downloaded, with a tab for `owner` open on a fake one.
    async fn with_a_tab(name: &str, owner: &str) -> (Arc<Browser>, Arc<Page>) {
        let dir = std::env::temp_dir().join(format!("vixen-browser-{name}-{}", std::process::id()));
        let browser = Browser::with_index(dir, "http://127.0.0.1:9/index.json".into(), Arc::new(|_: &BrowserStatus| {}));
        let (connection, _) = page::tests::fake_browser("");
        let tab = Page::create(connection, "").await.unwrap();
        browser.tabs.lock().unwrap().insert(owner.to_string(), tab.clone());
        (browser, tab)
    }

    /// A browser that runs as `generation`: a process in its own group, talking over a fake pipe.
    fn fake_running(generation: u64) -> Running {
        let child = tokio::process::Command::new("/bin/sleep").arg("60").process_group(0).kill_on_drop(true).spawn().unwrap();
        let (connection, _) = page::tests::fake_browser("");
        let profile = std::env::temp_dir().join(format!("vixen-browser-fake-{}-{generation}", std::process::id()));
        std::fs::create_dir_all(&profile).unwrap();
        Running { app_key: None, generation, connection, pid: child.id().unwrap(), profile, user_agent: String::new(), _child: child }
    }

    #[tokio::test]
    async fn the_idle_check_leaves_the_browser_running_for_a_tab_opened_meanwhile_and_for_a_later_launch() {
        let (browser, _tab) = with_a_tab("idle", "agent-1").await;
        *browser.running.lock().await = Some(fake_running(5));
        let pid = browser.running.lock().await.as_ref().unwrap().pid;

        assert!(!browser.tidy(5).await, "a tab in use keeps its browser");
        assert!(browser.tidy(4).await, "a watcher of an earlier launch stops watching");
        browser.tabs.lock().unwrap().clear();
        assert!(browser.tidy(4).await);
        assert!(browser.running.lock().await.is_some() && crate::process::alive(pid), "and leaves the later launch alone");

        assert!(browser.tidy(5).await);
        assert!(browser.running.lock().await.is_none(), "with no tab left, its own browser stops");
    }

    #[tokio::test]
    async fn quitting_stops_the_browser_and_removes_its_profile_while_a_tab_is_being_opened() {
        let (browser, _tab) = with_a_tab("quit", "agent-1").await;
        let running = fake_running(9);
        let (pid, profile) = (running.pid, running.profile.clone());
        *browser.launched.lock().unwrap() = Some(Launched { pid, profile: profile.clone(), version: None });
        let _a_tab_being_opened = browser.running.lock().await;

        browser.stop_now();

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let Running { _child: mut child, .. } = running;
        while child.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline, "the browser is still running");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!profile.exists(), "its profile is gone");
    }

    #[test]
    fn a_browser_is_known_by_the_folder_of_the_version_it_runs_from() {
        let dir = PathBuf::from("/data/browser");
        assert_eq!(version_folder(&dir, &dir.join("131.0.6778.85/chrome-headless-shell-mac-arm64/chrome-headless-shell")).as_deref(), Some("131.0.6778.85"));
        assert_eq!(version_folder(&dir, std::path::Path::new("/elsewhere/chrome")), None);
    }

    #[tokio::test]
    async fn an_agent_with_a_tab_gets_it_while_another_agent_waits_for_the_browser() {
        let (browser, tab) = with_a_tab("busy", "agent-1").await;
        let _another_agents_launch = browser.running.lock().await;

        let got = tokio::time::timeout(Duration::from_secs(5), browser.tab("agent-1")).await.expect("it waited for the other agent").unwrap();

        assert!(Arc::ptr_eq(&got, &tab));
    }
}

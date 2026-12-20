//! Vixen's webhook catcher: a tunnel gives Vixen a public address, so services such as Mollie
//! or Stripe can reach apps on this Mac. Each app (an agent's, or a project's own checkout)
//! gets its own path on that address, with a secret token in it; Vixen keeps every request,
//! sends it on to that app, and keeps the app's answer too. Anything without a known token is
//! turned away. A token is only as secret as the places it was pasted into: whoever has it
//! reaches every path of that app while the tunnel is on, so `renew` gives an app a new one.
//!
//! The catcher listens on 127.0.0.1 only; the tunnel's program (`cloudflared`, `ngrok` or
//! `expose`) carries the internet's requests to it. It only runs while the user has it on.

mod forward;
pub mod store;
pub mod tunnel;

pub use store::{WebhookDetail, WebhookStore, WebhookSummary};
pub use tunnel::{Provider, TunnelSettings};

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::broadcast;

/// Where the catcher listens on this Mac unless that port is taken.
pub const DEFAULT_PORT: u16 = 2590;
/// The key Vixen keeps up to date in apps' `.env` with their webhook address.
pub const ENV_KEY: &str = "VIXEN_WEBHOOK_URL";
/// How long a tunnel may take to say its public address.
const START_TIMEOUT: Duration = Duration::from_secs(45);
/// How many caught webhooks are kept; older ones are deleted as new ones arrive. The view's
/// list stops at the same number: `MAX_KEPT` in ui/webhooks-logic.ts.
const MAX_KEPT: usize = 1000;
/// The biggest request the catcher takes: webhooks are a few kilobytes, and whoever has an
/// app's address could otherwise fill the disk.
const MAX_BODY: usize = 1024 * 1024;
/// How many bytes of caught bodies are kept in all; past it the oldest webhooks go.
const MAX_KEPT_BYTES: usize = 100 * 1024 * 1024;
/// How many of the tunnel's last lines are kept to explain why it stopped.
const KEPT_LINES: usize = 20;
/// How long before a wait starts a webhook may have arrived and still be the one it waits for.
const RECENT: jiff::SignedDuration = jiff::SignedDuration::from_secs(60);

/// Lowers a flag when dropped, however the work it guards ends.
struct Lowered<'a>(&'a AtomicBool);

impl Drop for Lowered<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// An app webhooks can be sent to.
#[derive(Debug, Clone)]
pub struct Target {
    /// `agent:<id>` or `project:<id>`.
    pub id: String,
    /// The task's title, or the project's name for its own checkout.
    pub label: String,
    pub project: String,
    /// Where the app answers on this Mac, or why there's nowhere to send webhooks.
    pub app_url: Result<String, String>,
    /// The `.env` to keep `VIXEN_WEBHOOK_URL` up to date in.
    pub env_file: Option<PathBuf>,
    /// Add the key when the `.env` lacks it: agents' worktrees are Vixen's to change; a
    /// project's own checkout only gets it once the user added the key.
    pub add_key: bool,
}

/// What the catcher needs from the rest of Vixen.
pub trait Host: Send + Sync {
    fn settings(&self) -> TunnelSettings;
    /// The key saved for `provider`, from the Keychain.
    fn key(&self, provider: Provider) -> Option<String>;
    /// Where a tunnel's program is, through the login shell's PATH.
    fn find_program(&self, name: &str) -> Option<PathBuf>;
    /// The environment tunnels run in: the login shell's, since Vixen opened from Finder has
    /// next to none, and Expose (a PHP script) needs `php` on the PATH and a `HOME`.
    fn program_env(&self) -> Vec<(String, String)>;
    /// The apps webhooks can go to now: projects' own checkouts and agents' worktrees.
    fn targets(&self) -> Vec<Target>;
    /// The tunnel was switched on or off, or failed.
    fn changed(&self, status: &WebhookStatus);
    fn received(&self, webhook: &WebhookSummary);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum TunnelState {
    Off,
    Starting,
    On,
    Failed,
}

/// The Webhooks view's header and Settings > Webhooks.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct WebhookStatus {
    pub state: TunnelState,
    pub provider: Provider,
    /// The tunnel's public address while it's on.
    pub url: Option<String>,
    /// Why the tunnel isn't on, when it failed.
    pub error: Option<String>,
    /// Where the catcher listens on this Mac; 0 until it was first switched on.
    pub port: u16,
    pub targets: Vec<TargetView>,
    pub providers: Vec<TunnelView>,
    pub settings: TunnelSettings,
}

/// An app and the address its webhooks go to.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct TargetView {
    pub id: String,
    pub label: String,
    pub project: String,
    pub is_agent: bool,
    /// Its public webhook address, while the tunnel is on.
    pub url: Option<String>,
    /// The same through the catcher on this Mac, for trying it without the tunnel.
    pub local_url: Option<String>,
    /// Where webhooks are sent on to, or why they can't be.
    pub app_url: Option<String>,
    pub problem: Option<String>,
}

/// A tunnel service as Settings shows it.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct TunnelView {
    pub id: Provider,
    pub name: &'static str,
    /// Where its program is; None when it isn't installed.
    pub path: Option<String>,
    pub install_help: &'static str,
    /// Vixen can install it with Homebrew.
    pub installable: bool,
    /// A key is saved for it.
    pub has_key: bool,
    pub needs_key: bool,
}

/// The tunnel as it runs now.
#[derive(Default)]
struct Run {
    state: Option<TunnelState>,
    provider: Provider,
    url: Option<String>,
    error: Option<String>,
    pid: Option<u32>,
    /// Counts runs, so a run that was replaced can't change the state of the next.
    number: u64,
}

pub struct Webhooks {
    pub store: Arc<WebhookStore>,
    host: Arc<dyn Host>,
    /// Each target's token, saved so its address survives a restart.
    routes: Mutex<HashMap<String, String>>,
    routes_file: PathBuf,
    run: Mutex<Run>,
    runs: AtomicU64,
    /// Held for the whole of a switch-on, so two at once can't leave a tunnel running untracked.
    switching: tokio::sync::Mutex<()>,
    /// Homebrew is installing a tunnel's program.
    installing: AtomicBool,
    /// `START_TIMEOUT`, shorter in tests.
    start_timeout: Duration,
    port: AtomicU16,
    preferred_port: u16,
    arrivals: broadcast::Sender<WebhookSummary>,
    /// Webhooks a wait returned already, so the next wait gets the next one. Only ids still
    /// in the store are kept.
    waited: Mutex<HashSet<String>>,
    client: reqwest::Client,
    me: Weak<Self>,
}

impl Webhooks {
    pub fn new(dir: &std::path::Path, host: Arc<dyn Host>, preferred_port: u16) -> Arc<Self> {
        Self::open(dir, host, preferred_port, START_TIMEOUT)
    }

    /// `new`, with how long a tunnel may take to give its address.
    fn open(dir: &std::path::Path, host: Arc<dyn Host>, preferred_port: u16, start_timeout: Duration) -> Arc<Self> {
        let routes_file = dir.join("routes.json");
        // Set aside when it doesn't read: saving over it would change every app's address for good.
        let routes = crate::config::read_or_set_aside(&routes_file).unwrap_or_default();
        let (arrivals, _) = broadcast::channel(64);
        Arc::new_cyclic(|me| Self {
            store: Arc::new(WebhookStore::open(dir.join("caught"), MAX_KEPT, MAX_KEPT_BYTES)),
            host,
            routes: Mutex::new(routes),
            routes_file,
            run: Mutex::new(Run::default()),
            runs: AtomicU64::new(0),
            switching: tokio::sync::Mutex::new(()),
            installing: AtomicBool::new(false),
            start_timeout,
            port: AtomicU16::new(0),
            preferred_port,
            arrivals,
            waited: Mutex::new(HashSet::new()),
            client: forward::client(),
            me: me.clone(),
        })
    }

    pub fn status(&self) -> WebhookStatus {
        let (state, provider, url, error) = {
            let run = self.run.lock().unwrap();
            (run.state.unwrap_or(TunnelState::Off), run.provider, run.url.clone(), run.error.clone())
        };
        let settings = self.host.settings();
        let port = self.port.load(Ordering::Relaxed);
        let targets = self
            .host
            .targets()
            .into_iter()
            .map(|target| {
                let token = self.token_for(&target.id);
                TargetView {
                    is_agent: target.id.starts_with("agent:"),
                    url: url.as_ref().map(|url| format!("{url}/{token}")),
                    local_url: (port != 0).then(|| format!("http://127.0.0.1:{port}/{token}")),
                    app_url: target.app_url.clone().ok(),
                    problem: target.app_url.err(),
                    id: target.id,
                    label: target.label,
                    project: target.project,
                }
            })
            .collect();
        let providers = Provider::ALL
            .into_iter()
            .map(|provider| TunnelView {
                id: provider,
                name: provider.name(),
                path: self.host.find_program(provider.program()).map(|path| path.display().to_string()),
                install_help: provider.install_help(),
                installable: provider.brew_install().is_some(),
                has_key: provider.key_account().is_some() && self.host.key(provider).is_some(),
                needs_key: provider.key_account().is_some(),
            })
            .collect();
        WebhookStatus { state, provider: if state == TunnelState::Off { settings.provider } else { provider }, url, error, port, targets, providers, settings }
    }

    /// The public webhook address of `target_id`, while the tunnel is on.
    pub fn url_for(&self, target_id: &str) -> Option<String> {
        let url = self.run.lock().unwrap().url.clone()?;
        Some(format!("{url}/{}", self.token_for(target_id)))
    }

    /// `target_id`'s public address while the tunnel is on, and its address through the
    /// catcher on this Mac once that listens. Cheaper than `status`, which looks at every app.
    pub fn target_urls(&self, target_id: &str) -> (Option<String>, Option<String>) {
        let port = self.port.load(Ordering::Relaxed);
        (self.url_for(target_id), (port != 0).then(|| format!("http://127.0.0.1:{port}/{}", self.token_for(target_id))))
    }

    /// The token in `target_id`'s address, made the first time it's asked for.
    fn token_for(&self, target_id: &str) -> String {
        let mut routes = self.routes.lock().unwrap();
        if let Some(token) = routes.get(target_id) {
            return token.clone();
        }
        let token = crate::hub::random_token().chars().take(32).collect::<String>();
        routes.insert(target_id.to_string(), token.clone());
        if let Ok(json) = serde_json::to_string_pretty(&*routes) {
            crate::agents::write_atomically_or_log(&self.routes_file, &json);
        }
        token
    }

    /// Give `target_id` a new token, so its old address stops working: for when it got out.
    /// Its `.env` gets the new address, and the view hears of it.
    pub fn renew(&self, target_id: &str) {
        self.routes.lock().unwrap().remove(target_id);
        // Made and saved at once, so the old token is gone from `routes.json` too.
        self.token_for(target_id);
        self.write_env_files();
        self.announce();
    }

    /// The target a token belongs to.
    fn target_of(&self, token: &str) -> Option<String> {
        if token.is_empty() {
            return None;
        }
        self.routes.lock().unwrap().iter().find(|(_, known)| known.as_str() == token).map(|(target, _)| target.clone())
    }

    /// Start the catcher on this Mac, once; returns its port.
    async fn listen(&self) -> Result<u16, String> {
        let port = self.port.load(Ordering::Relaxed);
        if port != 0 {
            return Ok(port);
        }
        let mut listener = None;
        for port in (self.preferred_port..self.preferred_port.saturating_add(20)).chain([0]) {
            if let Ok(bound) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                listener = Some(bound);
                break;
            }
        }
        let listener = listener.ok_or("Vixen couldn't find a free port for its webhook catcher.")?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        if self.port.compare_exchange(0, port, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            // Switched on twice at once: the other one listens already.
            return Ok(self.port.load(Ordering::Relaxed));
        }
        let me = self.me.clone();
        tokio::spawn(crate::hub::http::serve_limited(listener, MAX_BODY, move |request| {
            let me = me.clone();
            async move {
                match me.upgrade() {
                    Some(webhooks) => webhooks.answer(request).await,
                    None => crate::hub::http::Response::text(503, "Vixen is closing."),
                }
            }
        }));
        Ok(port)
    }

    /// Switch the tunnel on with the provider chosen in Settings, and wait for its address.
    pub async fn switch_on(&self) -> Result<WebhookStatus, String> {
        let _switching = self.switching.lock().await;
        let port = self.listen().await?;
        let settings = self.host.settings();
        let provider = settings.provider;
        let program = self.host.find_program(provider.program()).ok_or_else(|| format!("{} isn't installed. {}", provider.program(), provider.install_help()))?;
        let key = self.host.key(provider);
        self.switch_off();

        let (args, env) = provider.command(&format!("http://127.0.0.1:{port}"), &settings, key.as_deref());
        let mut command = tokio::process::Command::new(&program);
        command
            .args(&args)
            .env_clear()
            .envs(self.host.program_env())
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|e| format!("Couldn't start {}: {e}", program.display()))?;

        let number = self.runs.fetch_add(1, Ordering::Relaxed) + 1;
        *self.run.lock().unwrap() = Run { state: Some(TunnelState::Starting), provider, url: None, error: None, pid: child.id(), number };
        self.announce();

        let (lines_in, mut lines) = tokio::sync::mpsc::unbounded_channel::<String>();
        for pipe in
            [child.stdout.take().map(|out| Box::new(out) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|err| Box::new(err) as _)].into_iter().flatten()
        {
            let lines_in = lines_in.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(pipe).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    if lines_in.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        drop(lines_in);

        let (ready_in, ready) = tokio::sync::oneshot::channel::<Result<(), String>>();
        let me = self.me.clone();
        tokio::spawn(async move {
            let mut ready_in = Some(ready_in);
            let mut kept: Vec<String> = Vec::new();
            let mut problem: Option<String> = None;
            while let Some(line) = lines.recv().await {
                let Some(webhooks) = me.upgrade() else { return };
                if let Some(url) = provider.public_url(&line) {
                    if webhooks.set_url(number, &url)
                        && let Some(ready_in) = ready_in.take()
                    {
                        let _ = ready_in.send(Ok(()));
                    }
                } else if ready_in.is_none()
                    && let Some(why) = provider.lost(&line)
                {
                    // Up before, and now retrying without end: nothing reaches Vixen.
                    webhooks.lost(number, &format!("{} lost its connection: {}. Switch it on again.", provider.name(), why.trim().trim_end_matches('.')));
                } else if let Some(found) = provider.problem(&line) {
                    problem = Some(found);
                }
                kept.push(line);
                if kept.len() > KEPT_LINES {
                    kept.remove(0);
                }
            }
            // Both pipes closed: the tunnel's program has ended.
            let _ = child.wait().await;
            let last = kept.iter().rev().find(|line| !line.trim().is_empty()).cloned();
            let error = format!(
                "{} stopped{}",
                provider.name(),
                match problem.or(last) {
                    Some(why) => format!(": {}", why.trim().trim_end_matches('.')),
                    None => String::new(),
                }
            ) + ". Check Settings > Webhooks, then switch it on again.";
            if let Some(webhooks) = me.upgrade() {
                webhooks.failed(number, &error);
            }
            if let Some(ready_in) = ready_in.take() {
                let _ = ready_in.send(Err(error));
            }
        });

        let outcome = tokio::time::timeout(self.start_timeout, ready).await;
        // Switched off while it started: that's what the user asked for, not a failure.
        if self.superseded(number) {
            return Ok(self.status());
        }
        match outcome {
            Ok(Ok(Ok(()))) => Ok(self.status()),
            Ok(Ok(Err(error))) => Err(error),
            Ok(Err(_)) => Err(format!("{} stopped before it gave an address.", provider.name())),
            Err(_) => {
                let error = format!(
                    "{} didn't give an address within {}. Check your connection and Settings > Webhooks.",
                    provider.name(),
                    crate::hub::seconds(self.start_timeout.as_secs())
                );
                // Stopped without switching off, so the view says it failed and why.
                let pid = {
                    let mut run = self.run.lock().unwrap();
                    if run.number != number || run.state == Some(TunnelState::Off) {
                        return Ok(self.status_after(run));
                    }
                    run.pid.take()
                };
                if let Some(pid) = pid {
                    crate::process::signal_group(pid, libc::SIGTERM);
                }
                self.failed(number, &error);
                Err(error)
            }
        }
    }

    /// Run `number` was switched off, or another took its place.
    fn superseded(&self, number: u64) -> bool {
        let run = self.run.lock().unwrap();
        run.number != number || run.state == Some(TunnelState::Off)
    }

    /// The status, once `run`'s lock is let go.
    fn status_after(&self, run: std::sync::MutexGuard<'_, Run>) -> WebhookStatus {
        drop(run);
        self.status()
    }

    /// Install `provider`'s program with Homebrew at `brew`. One install at a time.
    pub async fn install(&self, brew: &Path, provider: Provider) -> Result<WebhookStatus, String> {
        let args = provider.brew_install().ok_or_else(|| format!("Vixen can't install {} itself. {}", provider.name(), provider.install_help()))?;
        if self.installing.swap(true, Ordering::SeqCst) {
            return Err("Homebrew is installing a tunnel already. Wait for it to finish.".into());
        }
        let _done = Lowered(&self.installing);
        let output = tokio::process::Command::new(brew)
            .args(args)
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .stdin(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("Couldn't run Homebrew: {e}"))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            let last = said.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
            return Err(format!("Homebrew couldn't install {}: {last}", provider.program()));
        }
        Ok(self.status())
    }

    /// The tunnel of run `number` is up at `url`. False when that run was replaced.
    fn set_url(&self, number: u64, url: &str) -> bool {
        {
            let mut run = self.run.lock().unwrap();
            if run.number != number || run.state == Some(TunnelState::Off) {
                return false;
            }
            run.state = Some(TunnelState::On);
            run.url = Some(url.trim_end_matches('/').to_string());
        }
        self.write_env_files();
        self.announce();
        true
    }

    /// The tunnel of run `number` lost its connection and keeps retrying: stop it, and say why.
    fn lost(&self, number: u64, error: &str) {
        let pid = {
            let mut run = self.run.lock().unwrap();
            if run.number != number || run.state != Some(TunnelState::On) {
                return;
            }
            run.pid.take()
        };
        if let Some(pid) = pid {
            crate::process::signal_group(pid, libc::SIGTERM);
        }
        self.failed(number, error);
    }

    fn failed(&self, number: u64, error: &str) {
        {
            let mut run = self.run.lock().unwrap();
            // A run that failed already keeps its first reason; its program ending is no news.
            if run.number != number || matches!(run.state, Some(TunnelState::Off | TunnelState::Failed)) {
                return;
            }
            *run = Run { state: Some(TunnelState::Failed), provider: run.provider, error: Some(error.to_string()), number, ..Run::default() };
        }
        self.blank_env_files();
        self.announce();
    }

    /// Stop the tunnel. The catcher on this Mac keeps listening, so nothing from outside reaches it.
    pub fn switch_off(&self) {
        let pid = {
            let mut run = self.run.lock().unwrap();
            let pid = run.pid.take();
            let was_off = run.state.is_none_or(|state| state == TunnelState::Off);
            *run = Run { state: Some(TunnelState::Off), provider: run.provider, number: run.number, ..Run::default() };
            if was_off && pid.is_none() {
                return;
            }
            pid
        };
        if let Some(pid) = pid {
            crate::process::signal_group(pid, libc::SIGTERM);
        }
        self.blank_env_files();
        self.announce();
    }

    pub fn is_on(&self) -> bool {
        self.run.lock().unwrap().state == Some(TunnelState::On)
    }

    fn announce(&self) {
        self.host.changed(&self.status());
    }

    /// Put each app's webhook address in its `.env`: always in agents' worktrees, and in a
    /// project's own checkout only when the key is already there.
    pub fn write_env_files(&self) {
        for target in self.host.targets() {
            let (Some(file), Some(url)) = (&target.env_file, self.url_for(&target.id)) else { continue };
            let Ok(text) = std::fs::read_to_string(file) else { continue };
            let vars = crate::agents::environment::parse(&text);
            let current = vars.iter().find(|(key, _)| key == ENV_KEY).map(|(_, value)| value.as_str());
            if current == Some(url.as_str()) || (current.is_none() && !target.add_key) {
                continue;
            }
            let _ = std::fs::write(file, crate::agents::environment::apply(&text, &[(ENV_KEY.to_string(), url)]));
        }
    }

    /// Empty `VIXEN_WEBHOOK_URL` in the `.env` files Vixen manages (agents' worktrees) once
    /// the tunnel is down, so no app registers an address nobody answers. A project's own
    /// checkout keeps its value: that file is the user's.
    fn blank_env_files(&self) {
        for target in self.host.targets().into_iter().filter(|target| target.add_key) {
            let Some(file) = &target.env_file else { continue };
            let Ok(text) = std::fs::read_to_string(file) else { continue };
            let vars = crate::agents::environment::parse(&text);
            if vars.iter().any(|(key, value)| key == ENV_KEY && !value.is_empty()) {
                let _ = std::fs::write(file, crate::agents::environment::apply(&text, &[(ENV_KEY.to_string(), String::new())]));
            }
        }
    }

    /// The first webhook `wanted` accepts that no wait returned yet: one that arrived in the
    /// last minute, or else the next to arrive within `timeout`.
    pub async fn wait(&self, timeout: Duration, wanted: impl Fn(&WebhookSummary) -> bool) -> Option<WebhookSummary> {
        let mut arrivals = self.arrivals.subscribe();
        {
            // Forget webhooks the store let go of. The list is read under `waited`'s lock, so
            // a webhook claimed meanwhile is in it.
            let mut waited = self.waited.lock().unwrap();
            let kept: HashSet<String> = self.store.list().into_iter().map(|webhook| webhook.id).collect();
            waited.retain(|id| kept.contains(id));
        }
        // Claiming is one insert under the lock, so two waits at once never get the same one.
        let fresh = |webhook: &WebhookSummary| wanted(webhook) && self.waited.lock().unwrap().insert(webhook.id.clone());
        let since = jiff::Timestamp::now() - RECENT;
        let recent = self.store.list().into_iter().rev().find(|webhook| webhook.received_at.parse::<jiff::Timestamp>().is_ok_and(|at| at >= since) && fresh(webhook));
        match recent {
            Some(webhook) => Some(webhook),
            None => tokio::time::timeout(timeout, async {
                loop {
                    match arrivals.recv().await {
                        Ok(webhook) if fresh(&webhook) => return Some(webhook),
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            })
            .await
            .ok()
            .flatten(),
        }
    }

    fn arrived(&self, webhook: &WebhookSummary) {
        let _ = self.arrivals.send(webhook.clone());
        self.host.received(webhook);
    }
}

#[cfg(test)]
mod tests;

//! HTTPS addresses for the apps of tasks and projects on this Mac, such as <https://fix-login.localhost:8443>, each
//! next to the app's plain <http://127.0.0.1:8100>. Off until the user switches them on.
//!
//! What must always hold:
//! - Only Vixen's own folder, one key in the Keychain and the one trust the user approved change.
//! - Addresses such as <https://fix-login.test> are a choice of their own (`names`). They also take
//!   port 443 and one file in `/etc`, written and removed with the user's password. Never while
//!   Herd, Valet or anything else uses those names: tasks go back to `.localhost` then.
//! - Tasks move to these addresses only once the port, the certificate, macOS's trust in it and the
//!   names all work, and back before any of that is taken away: the plain address always works.
//! - A request only reaches the running app its name belongs to (`proxy`), from this Mac only.
//! - One change at a time: switching, trusting and looking again wait for each other.

pub mod authority;
pub mod names;
pub mod proxy;
#[cfg(test)]
mod tests;

use crate::engine::tools::BoxFuture;
use authority::{Authority, System};
use names::NameServer;
use proxy::{Certificates, Place, Proxy};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What apps' names end in: macOS and browsers keep these names on this Mac.
pub const LOCALHOST: &str = ".localhost";
/// What they end in with Vixen's own names, which also need no port.
pub const TEST: &str = ".test";
/// Where the proxy listens unless the user picks another port.
pub const DEFAULT_PORT: u16 = 8443;
/// The lowest port a program may take without root.
const FIRST_PORT: u16 = 1024;
/// How long macOS may take to look up a name that only needs this Mac.
const LOOKUP: Duration = Duration::from_secs(3);
/// How long macOS may take to notice where `.test` names go now.
const NOTICED: Duration = Duration::from_secs(10);

/// The choice in Settings. Settings from before there was one have it off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalHttpsSettings {
    pub on: bool,
    /// For names under `.localhost`; the others need none in the address.
    pub port: u16,
    /// Names end in `.test`.
    pub test_names: bool,
}

impl Default for LocalHttpsSettings {
    fn default() -> Self {
        Self { on: false, port: DEFAULT_PORT, test_names: false }
    }
}

/// How the addresses are now, as Settings shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[expect(clippy::struct_excessive_bools, reason = "separate facts Settings shows, each in its own row")]
pub struct LocalHttpsStatus {
    pub on: bool,
    pub port: u16,
    pub state: LocalHttpsState,
    /// Why apps keep their plain addresses, when something is in the way.
    pub problem: Option<String>,
    /// macOS was asked to trust Vixen's certificate, which can be taken away again.
    pub trusted: bool,
    /// Names end in `.test`, without a port.
    pub test_names: bool,
    /// Why they can't, when another program needs those names or that port.
    pub test_problem: Option<String>,
    /// They can once a file another program left behind is replaced, which the user has to agree to.
    pub replaces_names: bool,
    /// macOS still sends `.test` names to Vixen, which doesn't use them any more.
    pub names_left: bool,
}

/// What `.test` names are like on this Mac.
#[derive(Debug, Clone, Default)]
struct TestNames {
    problem: Option<String>,
    replaces: bool,
    left: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum LocalHttpsState {
    Off,
    Starting,
    /// It works, but macOS doesn't trust the certificate yet: apps keep their plain addresses.
    NeedsTrust,
    /// Tasks' apps have these addresses.
    InUse,
    Failed,
}

/// What tasks need to have HTTPS addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub port: u16,
    pub ending: &'static str,
    /// The authority's certificate, for programs that don't ask macOS which ones to trust.
    pub certificate: PathBuf,
    /// A folder with the same, as OpenSSL looks it up.
    pub certificates: PathBuf,
}

impl Address {
    /// The address of the app called `name`.
    pub fn url(&self, name: &str) -> String {
        let port = if self.ending == TEST { String::new() } else { format!(":{}", self.port) };
        format!("https://{name}{}{port}", self.ending)
    }
}

/// The app of a task or project, as the proxy finds it.
pub struct App {
    /// The task's title or the project's name, for the page shown while the app doesn't run.
    pub title: String,
    /// What to do on that page, in a sentence or two.
    pub help: &'static str,
    /// Where it runs; None unless Vixen runs it now.
    pub running: Option<Running>,
}

/// An app Vixen runs.
pub struct Running {
    pub port: u16,
    /// Where a dev server beside the app listens, if the app starts one.
    pub second_port: u16,
    /// The process group it runs in.
    pub group: u32,
}

/// What the addresses need from the rest of Vixen.
pub trait Host: Send + Sync + 'static {
    /// The app of the open task or the project called `name`.
    fn app(&self, name: &str) -> Option<App>;
    /// Whether a task's or project's app has `port`.
    fn is_an_apps(&self, port: u16) -> bool;
    /// Give tasks' apps HTTPS addresses, or their plain ones back. Returns once all have them.
    fn use_addresses(&self, address: Option<&Address>);
    /// Have the agents' browser accept certificates with this key, and no others macOS refuses.
    fn accept_key(&self, pin: Option<String>) -> BoxFuture<'static, ()>;
    fn save(&self, settings: &LocalHttpsSettings) -> Result<(), String>;
    fn changed(&self, status: &LocalHttpsStatus);
}

/// What runs while the addresses are on.
struct Serving {
    proxy: Proxy,
    certificates: Arc<Certificates>,
    /// Answers names under `.test`, when those are used.
    names: Option<NameServer>,
}

pub struct LocalHttps {
    /// Vixen's folder for the certificate; nothing else is in it.
    dir: PathBuf,
    system: Arc<dyn System>,
    host: Arc<dyn Host>,
    settings: Mutex<LocalHttpsSettings>,
    state: Mutex<(LocalHttpsState, Option<String>)>,
    test: Mutex<TestNames>,
    /// Held for the whole of a change, so two at once can't leave half of each.
    serving: tokio::sync::Mutex<Option<Serving>>,
}

impl LocalHttps {
    pub fn new(dir: PathBuf, system: Arc<dyn System>, host: Arc<dyn Host>, settings: LocalHttpsSettings) -> Arc<Self> {
        let state = if settings.on { LocalHttpsState::Starting } else { LocalHttpsState::Off };
        Arc::new(Self { dir, system, host, settings: Mutex::new(settings), state: Mutex::new((state, None)), test: Mutex::default(), serving: tokio::sync::Mutex::default() })
    }

    pub fn status(&self) -> LocalHttpsStatus {
        let LocalHttpsSettings { on, port, test_names } = self.settings.lock().unwrap().clone();
        let (state, problem) = self.state.lock().unwrap().clone();
        let test = self.test.lock().unwrap().clone();
        LocalHttpsStatus {
            on,
            port,
            state,
            problem,
            trusted: authority::was_trusted(&self.dir),
            test_names,
            test_problem: test.problem,
            replaces_names: test.replaces,
            names_left: test.left,
        }
    }

    /// Pick up where the last run left off. Tasks go back to their plain addresses when the port or
    /// the trust went away in the meantime.
    pub async fn start(self: &Arc<Self>) {
        let mut serving = self.serving.lock().await;
        if self.settings.lock().unwrap().on {
            self.bring_up(&mut serving).await;
        } else {
            self.give(None).await;
        }
        self.look_at_names(serving.as_ref()).await;
        // Herd or Valet came since, and can't use their names while macOS sends them to Vixen.
        let (left, in_the_way) = (self.test.lock().unwrap().left, self.system.other_program().is_some());
        if left && in_the_way {
            let _ = self.take_names_away(serving.as_ref()).await;
        }
    }

    /// Switch the addresses on or off, and choose what they're like. Off takes away the trust and
    /// the `.test` names as well. `replace` has those replace a file another program left behind.
    pub async fn switch(self: &Arc<Self>, wanted: LocalHttpsSettings, replace: bool) -> Result<LocalHttpsStatus, String> {
        let LocalHttpsSettings { on, port, test_names } = wanted;
        if port < FIRST_PORT {
            return Err(format!("Choose a port of {FIRST_PORT} or higher."));
        }
        let mut serving = self.serving.lock().await;
        let settings = LocalHttpsSettings { on, port, test_names: on && test_names };
        if settings.test_names {
            // Before anything changes: when the user says no, all stays as it was.
            self.set_up_names(serving.as_ref(), replace).await?;
        }
        if let Err(error) = self.host.save(&settings) {
            self.look_at_names(serving.as_ref()).await;
            return Err(error);
        }
        *self.settings.lock().unwrap() = settings;
        self.take_down(&mut serving).await;
        let removed = if on {
            self.bring_up(&mut serving).await;
            Ok(())
        } else {
            let removed = self.remove_authority().await;
            self.set_state(LocalHttpsState::Off, removed.clone().err());
            removed
        };
        // Last, as tasks don't have those names any more.
        self.look_at_names(serving.as_ref()).await;
        let left = self.test.lock().unwrap().left;
        let names = if left { self.take_names_away(serving.as_ref()).await } else { Ok(()) };
        removed.and(names).map(|()| self.status())
    }

    /// Have macOS trust the certificate, which asks the user, and give tasks their addresses.
    pub async fn trust(self: &Arc<Self>) -> Result<LocalHttpsStatus, String> {
        let mut serving = self.serving.lock().await;
        let certificates = serving.as_ref().map(|serving| serving.certificates.clone()).ok_or("Turn HTTPS addresses on first.")?;
        let system = self.system.clone();
        blocking(move || certificates.authority().trust(system.as_ref())).await?;
        self.look(&mut serving).await;
        let status = self.status();
        // macOS said yes, yet doesn't accept what the certificate signs: not without a word.
        if status.state == LocalHttpsState::NeedsTrust {
            return Err("macOS saved your choice but still doesn't accept Vixen's certificate, so apps keep their plain addresses. Turn HTTPS addresses off and on again, then trust the new certificate.".into());
        }
        Ok(status)
    }

    /// Take the trust away again. While the addresses are on, a new certificate waits to be trusted.
    pub async fn remove_trust(self: &Arc<Self>) -> Result<LocalHttpsStatus, String> {
        let mut serving = self.serving.lock().await;
        let on = self.settings.lock().unwrap().on;
        self.take_down(&mut serving).await;
        let removed = self.remove_authority().await;
        if on {
            self.bring_up(&mut serving).await;
        } else {
            self.set_state(LocalHttpsState::Off, removed.clone().err());
        }
        removed.map(|()| self.status())
    }

    /// Have macOS stop sending `.test` names here, when that was refused before.
    pub async fn remove_names(self: &Arc<Self>) -> Result<LocalHttpsStatus, String> {
        let serving = self.serving.lock().await;
        self.look_at_names(serving.as_ref()).await;
        let left = self.test.lock().unwrap().left;
        if left {
            self.take_names_away(serving.as_ref()).await?;
        }
        Ok(self.status())
    }

    /// Look again whether it all works: the trust may be changed in Keychain Access, and another
    /// program may have given up the port.
    pub async fn look_again(self: &Arc<Self>) -> LocalHttpsStatus {
        let mut serving = self.serving.lock().await;
        let lost_names = serving.as_ref().is_some_and(|serving| serving.names.is_some()) && self.names_port().await.is_none();
        if lost_names {
            self.take_down(&mut serving).await;
            self.bring_up(&mut serving).await;
        } else if serving.is_some() {
            self.look(&mut serving).await;
        } else if self.settings.lock().unwrap().on {
            self.bring_up(&mut serving).await;
        }
        self.look_at_names(serving.as_ref()).await;
        self.status()
    }

    /// Stop the proxy when Vixen quits. Tasks keep their addresses for the next start.
    pub fn stop_now(&self) {
        if let Ok(mut serving) = self.serving.try_lock() {
            serving.take();
        }
    }

    /// Make the certificate and start the proxy. What fails is said in the status, and tasks get
    /// their plain addresses.
    async fn bring_up(self: &Arc<Self>, serving: &mut Option<Serving>) {
        self.set_state(LocalHttpsState::Starting, None);
        match self.serve().await {
            Ok(started) => {
                *serving = Some(started);
                self.look(serving).await;
            }
            Err(error) => {
                self.give(None).await;
                self.set_state(LocalHttpsState::Failed, Some(error));
            }
        }
    }

    async fn serve(&self) -> Result<Serving, String> {
        let names = match self.names_port().await {
            Some(port) => Some(
                NameServer::start(port)
                    .await
                    .map_err(|_| "Another program uses the port Vixen answers .test names on, so apps keep their plain addresses. Stop it, or turn .test addresses off.")?,
            ),
            None => None,
        };
        if names.is_none() {
            self.use_localhost();
        }
        let chosen = self.settings.lock().unwrap().port;
        let place = if names.is_some() { Place { port: self.system.usual_port(), ending: TEST, low: true } } else { Place { port: chosen, ending: LOCALHOST, low: false } };
        let port = place.port;
        // Also while that app is stopped: it couldn't start any more.
        if self.host.is_an_apps(port) {
            return Err(format!("One of your apps has port {port}, so apps keep their plain addresses. Choose another port."));
        }
        let (dir, system) = (self.dir.clone(), self.system.clone());
        let certificates = blocking(move || Certificates::new(Authority::open(&dir, system.as_ref())?)).await?;
        let proxy = Proxy::start(place, certificates.clone(), self.host.clone()).await?;
        Ok(Serving { proxy, certificates, names })
    }

    /// Give tasks their HTTPS addresses if macOS trusts the certificate and finds the names, and
    /// their plain ones if not.
    async fn look(&self, serving: &mut Option<Serving>) {
        let Some(Serving { proxy, certificates, names }) = serving else { return };
        let (checked, system) = (certificates.clone(), self.system.clone());
        let trusted = blocking(move || Ok(checked.authority().is_trusted(system.as_ref()))).await.unwrap_or(false);
        if !trusted {
            self.give(None).await;
            self.set_state(LocalHttpsState::NeedsTrust, None);
            return;
        }
        let (ending, patience, problem) = if names.is_some() {
            (TEST, NOTICED, "Your Mac doesn't find .test addresses yet, so apps keep their plain ones. A VPN may be in the way.")
        } else {
            (LOCALHOST, Duration::ZERO, "This macOS only finds these addresses in Chrome and Firefox, so apps keep their plain ones.")
        };
        if !self.finds(&authority::checked_name(ending), patience).await {
            self.give(None).await;
            self.set_state(LocalHttpsState::Failed, Some(problem.into()));
            return;
        }
        let pinned = certificates.clone();
        let pin = match blocking(move || pinned.pin()).await {
            Ok(pin) => pin,
            Err(error) => {
                self.give(None).await;
                self.set_state(LocalHttpsState::Failed, Some(error));
                return;
            }
        };
        let authority = certificates.authority();
        let address = Address { port: proxy.port, ending, certificate: authority.file(), certificates: authority.lookup_folder() };
        // The browser first: an agent told of the address may open it at once.
        self.host.accept_key(Some(pin)).await;
        self.give(Some(address)).await;
        self.set_state(LocalHttpsState::InUse, None);
    }

    /// Tasks get their plain addresses back before the proxy stops, so none has one that's gone.
    async fn take_down(&self, serving: &mut Option<Serving>) {
        self.give(None).await;
        self.host.accept_key(None).await;
        if let Some(Serving { proxy, names, .. }) = serving.take() {
            proxy.stop().await;
            if let Some(names) = names {
                names.stop().await;
            }
        }
    }

    /// Where macOS finds `name`, if it says so in time.
    async fn look_up(&self, name: &str) -> Vec<IpAddr> {
        let (system, name) = (self.system.clone(), name.to_string());
        tokio::time::timeout(LOOKUP, blocking(move || Ok(system.look_up(&name)))).await.ok().and_then(Result::ok).unwrap_or_default()
    }

    /// Whether macOS finds `name` on this Mac, and nowhere else, before `patience` runs out.
    async fn finds(&self, name: &str, patience: Duration) -> bool {
        let start = std::time::Instant::now();
        loop {
            let found = self.look_up(name).await;
            if !found.is_empty() && found.iter().all(IpAddr::is_loopback) {
                return true;
            }
            if start.elapsed() >= patience {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The port macOS asks for `.test` names, when those are chosen and still Vixen's to use.
    async fn names_port(&self) -> Option<u16> {
        if !self.settings.lock().unwrap().test_names {
            return None;
        }
        let (dir, system) = (self.dir.clone(), self.system.clone());
        let file = blocking(move || Ok(system.names_file().filter(|file| names::is_ours(&dir, file) && system.other_program().is_none()))).await;
        names::port_in(&file.ok()??)
    }

    /// Go on with names under `.localhost`, as the others went to another program or are gone.
    fn use_localhost(&self) {
        let changed = {
            let mut settings = self.settings.lock().unwrap();
            std::mem::take(&mut settings.test_names).then(|| settings.clone())
        };
        if let Some(Err(error)) = changed.map(|settings| self.host.save(&settings)) {
            // The next start finds out again.
            eprintln!("Vixen couldn't save that addresses end in .localhost again: {error}");
        }
    }

    /// See whether names can end in `.test`, and whether macOS still sends them here for nothing.
    async fn look_at_names(&self, serving: Option<&Serving>) {
        let in_use = serving.is_some_and(|serving| serving.names.is_some());
        let (dir, system) = (self.dir.clone(), self.system.clone());
        let looked = blocking(move || {
            let file = system.names_file();
            let ours = file.as_ref().is_some_and(|file| names::is_ours(&dir, file));
            Ok((system.other_program(), file.is_some(), ours))
        });
        let Ok((program, there, ours)) = looked.await else { return };
        let others = there && !ours;
        let problem = if let Some(program) = program {
            Some(format!("{program} is installed and needs .test addresses itself. Uninstall it to use them here."))
        } else if others && !self.look_up(&authority::checked_name(TEST)).await.is_empty() {
            Some("Another program on this Mac answers .test addresses already.".into())
        } else if !in_use && proxy::answers(self.system.usual_port()).await {
            Some(format!("Another program uses port {}, which .test addresses need.", self.system.usual_port()))
        } else {
            None
        };
        let chosen = self.settings.lock().unwrap().test_names;
        let found = TestNames { replaces: others && problem.is_none(), problem, left: ours && !chosen };
        *self.test.lock().unwrap() = found;
        self.host.changed(&self.status());
    }

    /// Have macOS send `.test` names here, which asks for the password unless it does already.
    async fn set_up_names(&self, serving: Option<&Serving>, replace: bool) -> Result<(), String> {
        self.look_at_names(serving).await;
        let TestNames { problem, replaces, .. } = self.test.lock().unwrap().clone();
        if let Some(problem) = problem {
            return Err(problem);
        }
        if replaces && !replace {
            return Err("Another program left a setting for .test addresses. Turn them on again to replace it.".into());
        }
        let (dir, system) = (self.dir.clone(), self.system.clone());
        let before = blocking(move || Ok(system.names_file())).await?;
        if before.as_ref().is_some_and(|file| names::is_ours(&self.dir, file)) {
            return Ok(());
        }
        // Held until macOS knows the port, so nothing else takes it meanwhile.
        let server = NameServer::start_anywhere().await?;
        let (content, system) = (names::content(server.port), self.system.clone());
        let installed = blocking(move || {
            names::remember(&dir, &content)?;
            system.install_names(&content, before.as_deref()).inspect_err(|_| names::forget(&dir))
        })
        .await;
        server.stop().await;
        installed
    }

    /// Have macOS stop sending `.test` names here. Asks for the password; refused, it can be tried again.
    async fn take_names_away(&self, serving: Option<&Serving>) -> Result<(), String> {
        let (dir, system) = (self.dir.clone(), self.system.clone());
        let removed = blocking(move || {
            // Another program's by now: nothing of Vixen's is left.
            if let Some(file) = system.names_file().filter(|file| names::is_ours(&dir, file)) {
                system.remove_names(&file)?;
            }
            names::forget(&dir);
            Ok(())
        })
        .await;
        self.look_at_names(serving).await;
        removed
    }

    async fn remove_authority(&self) -> Result<(), String> {
        let (dir, system) = (self.dir.clone(), self.system.clone());
        blocking(move || authority::remove(&dir, system.as_ref())).await
    }

    async fn give(&self, address: Option<Address>) {
        let host = self.host.clone();
        let _ = blocking(move || {
            host.use_addresses(address.as_ref());
            Ok(())
        })
        .await;
    }

    fn set_state(&self, state: LocalHttpsState, problem: Option<String>) {
        *self.state.lock().unwrap() = (state, problem);
        self.host.changed(&self.status());
    }
}

/// Run what waits for a program or the disk without holding up everything else.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|e| format!("Vixen stopped halfway: {e}"))?
}

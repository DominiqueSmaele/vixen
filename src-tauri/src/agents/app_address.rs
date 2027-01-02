//! Where the apps of tasks and projects answer: on their own port, and at an HTTPS address of their own while those
//! are switched on (`crate::local_https`). `AgentEnv::url` is the one in use, and everything that
//! names it asks there. Moving a task from one to the other changes its `.env` and what's saved
//! about it together; an app that runs meanwhile keeps the address it was started with.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::environment::AgentEnv;
use super::stream::Entry;
use super::{AgentManager, Role, branches, environment};
use crate::local_https::{Address, App, Running, proxy::SECOND};

/// The longest name, before a number that tells it from another task's. DNS allows 63.
const LONGEST_NAME: usize = 40;
/// Names Vite's dev server answers to besides its own, for tools that start it.
const VITE_HOSTS: &str = "__VITE_ADDITIONAL_SERVER_ALLOWED_HOSTS";
/// How far an app's second port is from its first.
pub(super) const SECOND_PORT: u16 = 1000;

/// The name an address starts with: `slug` as a part of a host name, and not one of `taken`.
pub(super) fn free_name(slug: &str, taken: &HashSet<String>) -> String {
    let mut name = String::new();
    for c in slug.to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            // Never two in a row, which browsers read as an encoded name in some places.
            name.push('-');
        }
        if name.len() == LONGEST_NAME {
            break;
        }
    }
    let name = match name.trim_end_matches('-') {
        "" => "task",
        name => name,
    };
    (1..=u32::MAX).map(|n| if n == 1 { name.to_string() } else { format!("{name}-{n}") }).find(|name| !taken.contains(name)).expect("an unused name")
}

/// What the app has to be told before it makes https links behind a proxy, for the kinds of apps
/// that don't by themselves. None for the others, and for one that's told already.
fn trusted_proxy_setting(worktree: &Path) -> Option<&'static str> {
    let read = |path: &str| std::fs::read_to_string(worktree.join(path)).unwrap_or_default();
    if worktree.join("artisan").exists() {
        return (!read("bootstrap/app.php").contains("trustProxies"))
            .then_some("`$middleware->trustProxies(at: '127.0.0.1')` in bootstrap/app.php, or $proxies in its TrustProxies middleware");
    }
    if worktree.join("bin/console").exists() {
        return Some("`framework.trusted_proxies: '127.0.0.1'` with `trusted_headers` for x-forwarded-for, -host, -proto and -port");
    }
    if worktree.join("manage.py").exists() {
        return Some("`SECURE_PROXY_SSL_HEADER = (\"HTTP_X_FORWARDED_PROTO\", \"https\")` in its development settings");
    }
    if read("mix.exs").contains(":phoenix") {
        return Some("`plug Plug.RewriteOn, [:x_forwarded_host, :x_forwarded_port, :x_forwarded_proto]` in its endpoint");
    }
    if read("package.json").contains("\"express\"") {
        return Some("`app.set('trust proxy', 'loopback')`");
    }
    if [read("requirements.txt"), read("pyproject.toml")].iter().any(|text| text.to_ascii_lowercase().contains("flask")) {
        return Some("`ProxyFix(app.wsgi_app, x_for=1, x_proto=1, x_host=1, x_port=1)` from werkzeug");
    }
    None
}

/// What an agent should know about its app's HTTPS address. Empty while it has none.
pub(super) fn prompt(env: &AgentEnv, worktree: &Path) -> String {
    let (Some(url), Some(plain)) = (&env.https_url, env.plain_url()) else { return String::new() };
    let setting = trusted_proxy_setting(worktree).map(|setting| format!(" For this app that's likely {setting}.")).unwrap_or_default();
    format!(
        "\n- Vixen's own proxy on this Mac serves that https address, and every name under it, such as {}, and passes requests on to the port with X-Forwarded-Proto, -Host and -Port. \
         It only answers while the app runs through dev_server. If links or redirects come out as http, the app has to trust the proxy at 127.0.0.1, in development only.{setting}\
         \n- {plain} reaches the same app without the proxy. Use it from programs that refuse the certificate: PHP, and macOS's own Python and Ruby, can't be given it from outside. VIXEN_CA_FILE names the certificate to trust.\
         \n- Sign-in providers usually need each redirect address registered, and some refuse local names: ask the user before counting on one.",
        url.replacen("https://", "https://tenant.", 1)
    )
}

impl AgentManager {
    /// Give every task and project its HTTPS address, or its plain one back with None.
    pub fn use_https(self: &Arc<Self>, address: Option<&Address>) {
        *self.https.lock().unwrap() = address.cloned();
        // Before the tasks: a project comes first when both want a name.
        self.name_project_apps();
        let ids: Vec<String> = self.agents.lock().unwrap().values().filter(|saved| saved.agent.env.port.is_some()).map(|saved| saved.agent.id.clone()).collect();
        for id in ids {
            self.settle_address(&id);
        }
        self.tell_project_apps();
        self.run_wanted_project_apps();
    }

    /// Bring the task `id`'s `.env` and what's saved about it in line with whether HTTPS addresses
    /// are in use now. Does nothing when they are already, so it's safe to call again: a task that
    /// was being set up while they were switched is settled at the end of that.
    pub(super) fn settle_address(&self, id: &str) {
        let _one_at_a_time = self.settling_addresses.lock().unwrap();
        // Taken after that lock, so the last one to settle a task uses what's true last.
        let address = self.https.lock().unwrap().clone();
        let Some((worktree, mut env, before)) = self.named(id, address.is_some()) else { return };
        let Some(plain) = env.plain_url() else { return };
        // It never had another address: nothing of it is even looked at.
        if address.is_none() && env.name.is_none() {
            return;
        }
        let wanted = address.and_then(|address| env.name.as_ref().map(|name| address.url(name)));
        let new = wanted.clone().unwrap_or(plain);

        let moved: Vec<(String, String)> =
            env.changed.iter().filter(|(_, value)| env.path_on(value).is_some_and(str::is_empty)).map(|(key, _)| (key.clone(), new.clone())).collect();
        if !env.env_in_git {
            // Only where Vixen's own address still is: what the agent or the user changed stays.
            let written = environment::change_file(&worktree.join(".env"), |text| {
                let now = environment::parse(text);
                let changes: Vec<_> =
                    moved.iter().filter(|(key, to)| now.iter().any(|(k, value)| k == key && value != to && env.path_on(value).is_some_and(str::is_empty))).cloned().collect();
                (!changes.is_empty()).then(|| environment::apply(text, &changes))
            });
            if let Err(error) = written {
                eprintln!("Vixen couldn't change the app's address in {}: {error}", worktree.join(".env").display());
                // It keeps the plain address it has. The other way there's no choice: the HTTPS one goes.
                if wanted.is_some() && env.https_url.is_none() {
                    return;
                }
                let keys: Vec<&str> = moved.iter().map(|(key, _)| key.as_str()).collect();
                let text = format!("Vixen couldn't change this app's address in its .env ({error}). Set {} to {new} there, then restart the app.", keys.join(", "));
                if env.https_url != wanted
                    && let Ok(index) = self.update(id, |saved| saved.transcript.push(Entry::Notice { text, is_error: true }))
                {
                    self.emit_entry(id, index);
                }
            }
        }
        for (key, value) in &mut env.changed {
            if let Some((_, to)) = moved.iter().find(|(moved, _)| moved == key) {
                value.clone_from(to);
            }
        }
        env.https_url = wanted;
        if env == before {
            return;
        }
        {
            let mut agents = self.agents.lock().unwrap();
            let Some(saved) = agents.get_mut(id) else { return };
            // Set up again or archived meanwhile: that settles its address itself.
            if saved.agent.env != before {
                return;
            }
            saved.agent.env = env;
            // Not `update`, which would put every task on top of the list as just used.
            self.persist(saved);
        }
        if let Some(process) = self.running.lock().unwrap().get_mut(id) {
            // Its next message starts it again, told about the address.
            process.stale = true;
        }
        self.emit_agent(id);
    }

    /// The task's worktree and environment, with a name if it's to have one, and the environment as
    /// it was saved. None for one without an app. Chosen and held under one lock, so two tasks set
    /// up at once never get the same name.
    fn named(&self, id: &str, needs_name: bool) -> Option<(PathBuf, AgentEnv, AgentEnv)> {
        // No project gets another name meanwhile: that needs the lock the caller holds too.
        let projects: Vec<String> = self.projects.lock().unwrap().iter().filter_map(|project| project.app.name.clone()).collect();
        let mut agents = self.agents.lock().unwrap();
        let agent = &agents.get(id)?.agent;
        // One being set up is settled once its worktree is there.
        if agent.archived.is_some() || agent.env.port.is_none() || agent.base_commit.is_empty() {
            return None;
        }
        if needs_name && agent.env.name.is_none() {
            let taken: HashSet<String> = agents.values().filter_map(|saved| saved.agent.env.name.clone()).chain(projects).collect();
            let name = free_name(branches::slug(&agent.branch), &taken);
            agents.get_mut(id)?.agent.env.name = Some(name);
        }
        let agent = &agents.get(id)?.agent;
        Some((agent.worktree.clone(), agent.env.clone(), agent.env.clone()))
    }

    /// The app of the open task or the project whose address starts with `name`.
    pub fn app_named(&self, name: &str) -> Option<App> {
        self.task_app_named(name).or_else(|| self.project_app_named(name))
    }

    fn task_app_named(&self, name: &str) -> Option<App> {
        let (id, title, port) = {
            let agents = self.agents.lock().unwrap();
            let agent = &agents.values().find(|saved| saved.agent.archived.is_none() && saved.agent.env.name.as_deref() == Some(name))?.agent;
            (agent.id.clone(), agent.title.clone(), agent.env.port?)
        };
        let running = self.dev.lock().unwrap().get(&id).map(|server| Running { port, second_port: port + SECOND_PORT, group: server.pid });
        Some(App { title, running, help: "Open the task in Vixen, click App and choose Preview in Your Browser." })
    }

    /// Whether a task's or project's app has `port`, as its own or its second one.
    pub fn is_an_apps_port(&self, port: u16) -> bool {
        let mut ports: Vec<u16> = self.agents.lock().unwrap().values().filter_map(|saved| saved.agent.env.port).collect();
        ports.extend(self.projects.lock().unwrap().iter().filter_map(|project| project.app.port));
        ports.into_iter().any(|own| port == own || port == own.saturating_add(SECOND_PORT))
    }

    /// What programs of task `id` need to accept its HTTPS address, beside the variables they have
    /// already in `known`, whose certificates are added to and never replaced. A reviewer has its author's.
    pub(super) fn certificate_variables(&self, id: &str, known: &[(String, String)]) -> Vec<(String, String)> {
        let Ok(agent) = self.agent(id) else { return Vec::new() };
        let owner = agent.parent_id.as_deref().filter(|_| agent.role == Role::Reviewer).and_then(|author| self.agent(author).ok()).unwrap_or(agent);
        let Some(address) = self.https.lock().unwrap().clone().filter(|_| owner.env.https_url.is_some()) else { return Vec::new() };
        address_variables(&address, owner.env.name.as_deref(), known)
    }
}

/// What programs need to work with the app called `name` at its HTTPS address, beside the
/// variables in `known`, whose certificates are added to and never replaced.
pub(super) fn address_variables(address: &Address, name: Option<&str>, known: &[(String, String)]) -> Vec<(String, String)> {
    let set = |key: &str| known.iter().find(|(known, value)| known == key && !value.is_empty()).map(|(_, value)| value.as_str());
    let (certificate, folder) = (address.certificate.display().to_string(), address.certificates.display().to_string());
    let mut variables = vec![("VIXEN_CA_FILE".to_string(), certificate.clone())];
    if let Some(name) = name {
        variables.push(("VIXEN_VITE_URL".into(), address.url(&format!("{SECOND}.{name}"))));
        // Vite refuses names it doesn't know. The dot takes in every name under it too.
        if set(VITE_HOSTS).is_none() {
            variables.push((VITE_HOSTS.into(), format!(".{name}{}", address.ending)));
        }
    }
    if set("NODE_EXTRA_CA_CERTS").is_none() {
        variables.push(("NODE_EXTRA_CA_CERTS".into(), certificate));
    }
    // OpenSSL looks in these folders beside its usual file: curl, Python and Ruby from Homebrew.
    let folders = match set("SSL_CERT_DIR") {
        Some(folders) if folders.split(':').any(|known| known == folder) => folders.to_string(),
        Some(folders) => format!("{folders}:{folder}"),
        None => folder,
    };
    variables.push(("SSL_CERT_DIR".into(), folders));
    variables
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_a_short_part_of_a_host_name_that_no_other_task_has() {
        let none = HashSet::new();
        for (slug, name) in [
            ("fix-login", "fix-login"),
            ("Fix_Login", "fix-login"),
            ("v1.2--beta", "v1-2-beta"),
            ("-x-", "x"),
            ("été", "t"),
            ("…", "task"),
            ("", "task"),
            ("xn--a", "xn-a"),
            ("a-task-whose-name-fills-well-over-forty-characters", "a-task-whose-name-fills-well-over-forty"),
        ] {
            assert_eq!(free_name(slug, &none), name, "{slug}");
        }
        let taken: HashSet<String> = ["fix-login", "fix-login-2"].map(String::from).into();
        assert_eq!(free_name("fix-login", &taken), "fix-login-3");
    }

    #[test]
    fn only_apps_that_dont_make_https_links_by_themselves_are_told_a_setting() {
        let dir = std::env::temp_dir().join(format!("vixen-trusted-proxy-{}", std::process::id()));
        let app = |files: &[(&str, &str)]| {
            let _ = std::fs::remove_dir_all(&dir);
            for (path, text) in files {
                let path = dir.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            trusted_proxy_setting(&dir)
        };
        assert!(app(&[("artisan", "")]).unwrap().contains("trustProxies"));
        assert_eq!(app(&[("artisan", ""), ("bootstrap/app.php", "$middleware->trustProxies(at: '*');")]), None, "it's told already");
        assert!(app(&[("manage.py", "")]).unwrap().contains("SECURE_PROXY_SSL_HEADER"));
        assert!(app(&[("package.json", r#"{"dependencies": {"express": "5"}}"#)]).unwrap().contains("trust proxy"));
        assert!(app(&[("requirements.txt", "Flask==3.1\n")]).unwrap().contains("ProxyFix"));
        assert_eq!(app(&[("bin/rails", "")]), None);
        assert_eq!(app(&[("package.json", r#"{"dependencies": {"next": "16"}}"#)]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

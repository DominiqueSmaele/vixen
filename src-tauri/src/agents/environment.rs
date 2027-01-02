//! Gives each agent's app its own corner: a port for its dev server, its own database,
//! cache and session names, and an SMTP username so caught mail can be traced back to it.
//! Everything goes into the worktree's own `.env`; the main checkout's is never touched. Where git
//! tracks the `.env`, it goes into the environment of what runs in the worktree instead.

use serde::{Deserialize, Serialize};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;

/// Where agents' dev servers listen: one port each, from here up.
/// What a task's app signs in to Vixen's mail catcher as, before the task's name: mail from
/// these apps belongs to their task.
pub const MAIL_USER_PREFIX: &str = "agent-";
pub const FIRST_PORT: u16 = 8100;
const LAST_PORT: u16 = 8999;

/// What Vixen set up for one agent's app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct AgentEnv {
    /// The port its dev server listens on; the app's URL points there.
    pub port: Option<u16>,
    /// The database Vixen made for it, dropped again when the agent is merged or discarded.
    pub database: Option<Database>,
    /// The Redis database number its `REDIS_URL` points at, when the app uses one.
    pub redis_db: Option<u8>,
    /// The SMTP username its app signs in with, so its mail can be told apart.
    pub mail_user: Option<String>,
    /// The keys Vixen changed in the worktree's `.env`, as they are now.
    pub changed: Vec<(String, String)>,
    /// Git tracks the `.env`, so Vixen leaves the file alone, or its values would be committed with
    /// the task's work: what runs in the worktree gets `changed` as environment variables instead.
    #[ts(skip)]
    pub env_in_git: bool,
    /// The database Vixen made for its tests, named in the worktree's `.env.testing`; dropped with the other.
    #[ts(skip)]
    pub test_database: Option<Database>,
    /// The database its tests share with the main checkout and other agents, when Vixen couldn't
    /// give them their own: the agent is told so.
    #[ts(skip)]
    pub shared_test_database: Option<String>,
    /// What its HTTPS address starts with, picked once and kept for the task's life. None until
    /// HTTPS addresses are switched on, as for tasks from before there were any.
    #[ts(skip)]
    pub name: Option<String>,
    /// Its HTTPS address while those are in use, such as <https://fix-login.localhost:8443>.
    #[ts(skip)]
    pub https_url: Option<String>,
    /// The database whose snapshot `database` started as a copy of; None when it started empty,
    /// as in agents saved before there were such copies.
    #[ts(skip)]
    pub filled_from: Option<String>,
}

impl AgentEnv {
    /// The databases Vixen made for the agent, no longer noted here, so each is dropped once.
    pub fn take_databases(&mut self) -> Vec<Database> {
        self.database.take().into_iter().chain(self.test_database.take()).collect()
    }

    /// Where its app is reached: the one address everything in Vixen gives.
    pub fn url(&self) -> Option<String> {
        self.https_url.clone().or_else(|| self.plain_url())
    }

    /// The app on its port, which works also while it has an HTTPS address.
    pub fn plain_url(&self) -> Option<String> {
        self.port.map(|port| format!("http://127.0.0.1:{port}"))
    }

    /// What follows the app's address in `url`, when that's a page of this app: at its plain
    /// address, or at its HTTPS name or one under it. Not one that only starts alike, as port 80010 does.
    pub fn path_on<'u>(&self, url: &'u str) -> Option<&'u str> {
        let (scheme, rest) = url.split_once("://")?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (host, path) = rest.split_at(end);
        let is_plain = || scheme == "http" && self.port.is_some_and(|port| host == format!("127.0.0.1:{port}"));
        let is_named = || {
            let Some(name) = &self.name else { return false };
            let own = match host.rsplit_once(':') {
                Some((_, port)) if port.parse::<u16>().is_ok() => format!("{name}{}:{port}", crate::local_https::LOCALHOST),
                Some(_) => return false,
                // Only while that's its address: otherwise it may be a site of Herd's.
                None => match self.https_url.as_deref().and_then(|url| url.strip_prefix("https://")) {
                    Some(own) => own.to_string(),
                    None => return false,
                },
            };
            scheme == "https" && (host == own || host.strip_suffix(&own).is_some_and(|before| before.ends_with('.')))
        };
        (is_plain() || is_named()).then_some(path)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
pub struct Database {
    /// `mysql` or `pgsql`.
    pub connection: String,
    pub port: u16,
    pub name: String,
}

/// The snapshot a project's new tasks' databases start as a copy of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct StartSnapshot {
    /// The service it was taken on, such as `postgres` or `mysql@8.4`.
    pub service: String,
    /// The database it was taken of.
    pub database: String,
    /// The snapshot's id: its file's name.
    pub snapshot: String,
}

/// Told how far the filling of a database is, a few words at a time.
pub type Progress = Arc<dyn Fn(&str) + Send + Sync>;

/// What came of making a database for an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Created {
    /// It's new, so it's the agent's, and goes with it.
    Made,
    /// There's one of that name already, which stays as it is.
    Taken,
}

/// What to change in an agent's `.env`.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub changes: Vec<(String, String)>,
    /// A database to create before the app can use it.
    pub database: Option<Database>,
    /// The database the `.env` names, which `database` takes the place of.
    pub original: Option<String>,
    pub redis_db: Option<u8>,
    pub mail_user: Option<String>,
}

/// The settings that shape an agent's environment.
pub struct Inputs<'a> {
    /// The worktree's `.env`, as copied from the project.
    pub env: &'a str,
    /// Short and unique for the agent: its branch name without Vixen's prefix.
    pub slug: &'a str,
    pub port: u16,
    /// Vixen's mail catcher.
    pub smtp_port: Option<u16>,
    pub own_database: bool,
    /// Which name to try for its database, from 1: the later ones end in this number.
    pub database_try: u32,
    /// A Redis database number no other agent uses, for apps configured with `REDIS_URL`.
    pub redis_db: Option<u8>,
}

/// Keys apps of many kinds use for the address they're reached at.
const URL_KEYS: &[&str] =
    &["APP_URL", "BASE_URL", "SITE_URL", "PUBLIC_URL", "ROOT_URL", "HOST_URL", "NEXTAUTH_URL", "AUTH_URL", "NEXT_PUBLIC_APP_URL", "NEXT_PUBLIC_SITE_URL", "VITE_APP_URL"];
/// Keys for the port the app's own server listens on (Node, Rails, Go, Flask, …).
const PORT_KEYS: &[&str] = &["PORT", "APP_PORT", "SERVER_PORT", "HTTP_PORT"];
/// A database name given on its own, by framework: Laravel, Django and most Python, Docker images, libpq.
const DB_NAME_KEYS: &[&str] = &["DB_DATABASE", "DB_NAME", "DATABASE_NAME", "POSTGRES_DB", "MYSQL_DATABASE", "PGDATABASE"];
const DB_HOST_KEYS: &[&str] = &["DB_HOST", "DATABASE_HOST", "POSTGRES_HOST", "MYSQL_HOST", "PGHOST"];
const DB_PORT_KEYS: &[&str] = &["DB_PORT", "DATABASE_PORT", "POSTGRES_PORT", "MYSQL_PORT", "PGPORT"];
const DB_KIND_KEYS: &[&str] = &["DB_CONNECTION", "DB_ENGINE", "DATABASE_ENGINE", "DB_DRIVER", "DB_TYPE", "DATABASE_TYPE", "DB_DIALECT"];
/// Mail settings given as host, port, username and password: Laravel, Django, Node and Rails, Spring.
/// The keys one framework names its mail settings by.
struct MailKeys {
    port: &'static str,
    hosts: &'static [&'static str],
    users: &'static [&'static str],
    passwords: &'static [&'static str],
}

const MAIL_KEYS: &[MailKeys] = &[
    MailKeys { port: "MAIL_PORT", hosts: &["MAIL_HOST"], users: &["MAIL_USERNAME"], passwords: &["MAIL_PASSWORD"] },
    MailKeys { port: "EMAIL_PORT", hosts: &["EMAIL_HOST"], users: &["EMAIL_HOST_USER", "EMAIL_USER", "EMAIL_USERNAME"], passwords: &["EMAIL_HOST_PASSWORD", "EMAIL_PASSWORD"] },
    MailKeys { port: "SMTP_PORT", hosts: &["SMTP_HOST", "SMTP_SERVER", "SMTP_ADDRESS"], users: &["SMTP_USERNAME", "SMTP_USER"], passwords: &["SMTP_PASSWORD", "SMTP_PASS"] },
    MailKeys { port: "SPRING_MAIL_PORT", hosts: &["SPRING_MAIL_HOST"], users: &["SPRING_MAIL_USERNAME"], passwords: &["SPRING_MAIL_PASSWORD"] },
];
/// Mail settings given as one URL: Symfony's `MAILER_DSN`, Laravel's `MAIL_URL`, and the generic ones.
const MAIL_URL_KEYS: &[&str] = &["MAILER_DSN", "MAIL_URL", "MAIL_DSN", "SMTP_URL", "EMAIL_URL"];
const MAIL_PASSWORD: &str = "vixen";

#[expect(clippy::case_sensitive_file_extension_comparisons, reason = "a host name, lowercased first")]
fn is_local(host: &str) -> bool {
    // Host names are case-insensitive: `.env` files may write them either way.
    let host = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    host.is_empty() || matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "0.0.0.0") || host.ends_with(".test") || host.ends_with(".localhost")
}

/// `mysql`/`pgsql` from a URL scheme or a framework's driver name.
fn flavor(text: &str) -> Option<&'static str> {
    let text = text.to_lowercase();
    if text.contains("postgres") || text.contains("pgsql") {
        Some("pgsql")
    } else if text.contains("mysql") || text.contains("maria") {
        Some("mysql")
    } else {
        None
    }
}

/// A connection URL, with JDBC's `jdbc:` prefix set aside.
fn parse_url(value: &str) -> Option<(bool, reqwest::Url)> {
    let (jdbc, rest) = match value.strip_prefix("jdbc:") {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    let url = reqwest::Url::parse(rest).ok()?;
    url.host_str()?;
    Some((jdbc, url))
}

fn unparse_url(jdbc: bool, url: &reqwest::Url) -> String {
    // A `${NAME}` that couldn't be filled in stays one: written as part of a URL, its braces are escaped.
    let mut out = if jdbc { "jdbc:".to_string() } else { String::new() };
    let mut parts = url.as_str().split("$%7B");
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        match part.split_once("%7D") {
            Some((name, rest)) => out.push_str(&format!("${{{name}}}{rest}")),
            None => out.push_str(&format!("$%7B{part}")),
        }
    }
    out
}

/// `vars` with each `${NAME}` in a value filled in from the lines above it, as apps read them.
fn filled_in(vars: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut filled: Vec<(String, String)> = Vec::with_capacity(vars.len());
    for (key, value) in vars {
        let mut out = String::with_capacity(value.len());
        let mut rest = value.as_str();
        while let Some(start) = rest.find("${") {
            let Some(length) = rest[start..].find('}') else { break };
            let name = &rest[start + 2..start + length];
            out.push_str(&rest[..start]);
            match filled.iter().rev().find(|(known, _)| known == name) {
                Some((_, known)) => out.push_str(known),
                None => out.push_str(&rest[start..=start + length]),
            }
            rest = &rest[start + length + 1..];
        }
        out.push_str(rest);
        filled.push((key, out));
    }
    filled
}

/// The first of `keys` the `.env` sets, with its value.
fn first<'v>(vars: &'v [(String, String)], keys: &[&'static str]) -> Option<(&'static str, &'v str)> {
    keys.iter().find_map(|key| vars.iter().find(|(k, _)| k == key).map(|(_, value)| (*key, value.as_str())))
}

/// Where the app is reached and the port its server listens on, for the keys the app already uses.
fn address_of(vars: &[(String, String)], url: &str, port: u16) -> Vec<(String, String)> {
    let urls = URL_KEYS.iter().filter(|key| {
        let Some((_, value)) = vars.iter().find(|(known, _)| known == *key) else { return false };
        **key == "APP_URL" || parse_url(value).map_or(value.is_empty(), |(_, url)| is_local(url.host_str().unwrap_or_default()))
    });
    let ports = PORT_KEYS.iter().filter(|key| vars.iter().any(|(known, _)| known == *key));
    urls.map(|key| ((*key).to_string(), url.to_string())).chain(ports.map(|key| ((*key).to_string(), port.to_string()))).collect()
}

/// The address and port settings of a `.env` for an app that's reached at `url` and listens on `port` instead.
pub fn address_changes(env: &str, url: &str, port: u16) -> Vec<(String, String)> {
    address_of(&filled_in(parse(env)), url, port)
}

/// Work out what to change. Only keys the app already uses are changed, plus a few that
/// Laravel reads to keep agents apart (its session cookie, `artisan serve`'s port).
pub fn plan(inputs: &Inputs) -> Plan {
    let vars = filled_in(parse(inputs.env));
    let get = |key: &str| vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let has = |key: &str| get(key).is_some();
    let first = |keys: &[&'static str]| first(&vars, keys);
    let laravel = has("APP_KEY") || (has("APP_ENV") && !has("NODE_ENV"));
    let token = identifier(inputs.slug);
    let address = format!("http://127.0.0.1:{}", inputs.port);
    let mut plan = Plan::default();
    let set = |plan: &mut Plan, key: &str, value: String| {
        if !plan.changes.iter().any(|(k, _)| k == key) {
            plan.changes.push((key.to_string(), value));
        }
    };

    for (key, value) in address_of(&vars, &address, inputs.port) {
        set(&mut plan, &key, value);
    }
    if laravel {
        set(&mut plan, "APP_URL", address.clone());
        // `php artisan serve` listens on SERVER_PORT.
        set(&mut plan, "SERVER_PORT", inputs.port.to_string());
        // Cookies don't keep ports apart: without its own name, two agents' apps would share a session.
        set(&mut plan, "SESSION_COOKIE", format!("vixen_{token}_session"));
    }

    // Its own database: named on its own, or inside a connection URL.
    if inputs.own_database {
        let separate = first(DB_NAME_KEYS).filter(|(_, name)| !name.is_empty()).and_then(|(key, name)| {
            let kind = first(DB_KIND_KEYS).and_then(|(_, kind)| flavor(kind)).or_else(|| flavor(key)).or_else(|| (key == "PGDATABASE").then_some("pgsql"))?;
            let host = first(DB_HOST_KEYS).map(|(_, host)| host).unwrap_or("127.0.0.1");
            let port = first(DB_PORT_KEYS).and_then(|(_, port)| port.parse().ok()).unwrap_or(if kind == "pgsql" { 5432 } else { 3306 });
            is_local(host).then(|| (kind, port, name.to_string()))
        });
        let in_url = vars.iter().find_map(|(_, value)| {
            let (_, url) = parse_url(value)?;
            let kind = flavor(url.scheme())?;
            let name = url.path().trim_start_matches('/').to_string();
            let port = url.port().unwrap_or(if kind == "pgsql" { 5432 } else { 3306 });
            (is_local(url.host_str()?) && !name.is_empty()).then_some((kind, port, name))
        });
        if let Some((kind, port, original)) = separate.or(in_url) {
            let numbered = if inputs.database_try > 1 { format!("{token}_{}", inputs.database_try) } else { token.clone() };
            let name = database_name(&identifier(&original), &numbered);
            for key in DB_NAME_KEYS {
                if get(key) == Some(original.as_str()) {
                    set(&mut plan, key, name.clone());
                }
            }
            for (key, value) in &vars {
                let Some((jdbc, mut url)) = parse_url(value) else { continue };
                if flavor(url.scheme()).is_some() && url.path().trim_start_matches('/') == original && is_local(url.host_str().unwrap_or_default()) {
                    url.set_path(&format!("/{name}"));
                    set(&mut plan, key, unparse_url(jdbc, &url));
                }
            }
            plan.database = Some(Database { connection: kind.into(), port, name });
            plan.original = Some(original);
        }
    }

    // Its own corner of Redis: key prefixes where the framework has them, else a database number.
    if (has("REDIS_HOST") || get("CACHE_STORE") == Some("redis") || get("CACHE_DRIVER") == Some("redis")) && laravel {
        set(&mut plan, "REDIS_PREFIX", format!("vixen_{token}_"));
        set(&mut plan, "CACHE_PREFIX", format!("vixen_{token}_"));
    }
    if let Some(number) = inputs.redis_db {
        for (key, value) in &vars {
            let Some((jdbc, mut url)) = parse_url(value) else { continue };
            if matches!(url.scheme(), "redis" | "rediss") && is_local(url.host_str().unwrap_or_default()) {
                url.set_path(&format!("/{number}"));
                set(&mut plan, key, unparse_url(jdbc, &url));
                plan.redis_db = Some(number);
            }
        }
    }

    // An SMTP username for mail sent to Vixen's catcher, so it can be traced to this agent.
    let user = format!("{MAIL_USER_PREFIX}{}", inputs.slug);
    if let Some(smtp) = inputs.smtp_port {
        for MailKeys { port: port_key, hosts: host_keys, users: user_keys, passwords: password_keys } in MAIL_KEYS {
            let to_catcher = get(port_key).and_then(|port| port.parse::<u16>().ok()) == Some(smtp);
            let local = host_keys.iter().find_map(|key| get(key)).is_none_or(is_local);
            if !(to_catcher && local) {
                continue;
            }
            let user_key = user_keys.iter().find(|key| has(key)).unwrap_or(&user_keys[0]);
            set(&mut plan, user_key, user.clone());
            let password_key = password_keys.iter().find(|key| has(key)).unwrap_or(&password_keys[0]);
            if matches!(get(password_key).unwrap_or_default(), "" | "null") {
                set(&mut plan, password_key, MAIL_PASSWORD.into());
            }
            plan.mail_user = Some(user.clone());
        }
        for key in MAIL_URL_KEYS {
            let Some((jdbc, mut url)) = get(key).and_then(parse_url) else { continue };
            if url.scheme().starts_with("smtp") && url.port() == Some(smtp) && is_local(url.host_str().unwrap_or_default()) {
                let _ = url.set_username(&user);
                let _ = url.set_password(Some(MAIL_PASSWORD));
                set(&mut plan, key, unparse_url(jdbc, &url));
                plan.mail_user = Some(user.clone());
            }
        }
    }
    plan
}

/// The database on this Mac a project's own `.env` names, if any.
pub fn named_database(env: &str) -> Option<Database> {
    let plan = plan(&Inputs { env, slug: "", port: FIRST_PORT, smtp_port: None, own_database: true, database_try: 1, redis_db: None });
    Some(Database { name: plan.original?, ..plan.database? })
}

/// Where the app of a `.env` answers on this Mac: its first address key, such as `APP_URL`.
/// An error says why there's none, or that it isn't on this Mac.
pub fn local_app_url(text: &str) -> Result<String, String> {
    let vars = filled_in(parse(text));
    let (key, value) = first(&vars, URL_KEYS).filter(|(_, value)| !value.is_empty()).ok_or("Its .env has no APP_URL, so Vixen doesn't know where its app answers.")?;
    let (_, url) = parse_url(value).ok_or_else(|| format!("Its {key} isn't an address Vixen can read."))?;
    if !is_local(url.host_str().unwrap_or_default()) {
        return Err(format!("Its {key} ({value}) isn't on this Mac, so Vixen doesn't send webhooks there."));
    }
    Ok(value.trim_end_matches('/').to_string())
}

/// `KEY=value` pairs of a `.env`, quotes taken off.
pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (key, value) = line.split_once('=')?;
            Some((key.trim().to_string(), read_value(value).to_string()))
        })
        .collect()
}

/// A value of a `.env` as apps read it: without its quotes, or the comment after it.
fn read_value(written: &str) -> &str {
    let value = written.trim();
    for quote in ['"', '\''] {
        let Some(rest) = value.strip_prefix(quote) else { continue };
        let mut escaped = false;
        let end = rest.find(|c| {
            let ends = c == quote && !escaped;
            escaped = c == '\\' && quote == '"' && !escaped;
            ends
        });
        // One that goes on over more lines is left as it is.
        return end.filter(|end| matches!(rest[end + 1..].trim_start().chars().next(), None | Some('#'))).map_or(value, |end| &rest[..end]);
    }
    // Unquoted, a `#` starts a comment only after a space: `pass#word` is a value.
    let comment = written.char_indices().find(|(at, c)| *c == '#' && written[..*at].ends_with(char::is_whitespace)).map(|(at, _)| at);
    written[..comment.unwrap_or(written.len())].trim()
}

/// Change a `.env` to what `change` makes of it, or leave it with None. A file that isn't there
/// has nothing to change. One at a time, so a change made meanwhile isn't lost.
pub fn change_file(path: &Path, change: impl FnOnce(&str) -> Option<String>) -> std::io::Result<()> {
    static CHANGING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = CHANGING.lock().unwrap();
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    change(&text).map_or(Ok(()), |text| std::fs::write(path, text))
}

/// The `.env` with `changes` made: lines already there change in place, others go at the end.
pub fn apply(text: &str, changes: &[(String, String)]) -> String {
    let mut done = vec![false; changes.len()];
    let mut out: Vec<String> = text
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            // Kept: a script that runs `source .env` passes only exported values on.
            let export = if trimmed.starts_with("export ") { "export " } else { "" };
            let (key, value) = trimmed.strip_prefix("export ").unwrap_or(trimmed).split_once('=').map(|(key, value)| (key.trim(), value)).unzip();
            match key.and_then(|key| changes.iter().position(|(k, _)| k == key)) {
                Some(index) if !trimmed.starts_with('#') => {
                    done[index] = true;
                    let (key, new) = &changes[index];
                    // Single quotes keep apps from reading a `$` in it as another value.
                    let literal = value.is_some_and(|value| value.trim_start().starts_with('\'')) && new.contains('$') && !new.contains('\'');
                    if literal { format!("{export}{key}='{new}'") } else { format!("{export}{key}={}", quote(new)) }
                }
                _ => line.to_string(),
            }
        })
        .collect();
    let missing: Vec<String> = changes.iter().zip(&done).filter(|(_, done)| !**done).map(|((key, value), _)| format!("{key}={}", quote(value))).collect();
    if !missing.is_empty() {
        if out.last().is_some_and(|line| !line.trim().is_empty()) {
            out.push(String::new());
        }
        out.push("# Set by Vixen for this agent's worktree".into());
        out.extend(missing);
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

fn quote(value: &str) -> String {
    if value.is_empty() || value.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@".contains(c)) {
        value.to_string()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// Letters, digits and underscores only: safe in database names and cookie names.
pub fn identifier(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() { "app".into() } else { out }
}

/// `<base>_<agent>`, kept within the 63 characters both MySQL and PostgreSQL allow.
fn database_name(base: &str, token: &str) -> String {
    const MAX: usize = 63;
    const TOKEN: usize = 40;
    // A long token keeps its start and a hash of all of it: cut short, two agents whose names
    // differ only at the end (a fork, a `-2` branch) would share a database.
    let token: String = if token.chars().count() <= TOKEN {
        token.to_string()
    } else {
        let hash = sha1_smol::Sha1::from(token).digest().to_string();
        format!("{}_{}", token.chars().take(TOKEN - 9).collect::<String>().trim_end_matches('_'), &hash[..8])
    };
    let room = MAX.saturating_sub(token.len() + 1).max(1);
    let base: String = base.chars().take(room).collect();
    format!("{}_{token}", base.trim_end_matches('_'))
}

/// Whether something on this Mac answers on `port`. A server on every address, such as Docker's,
/// leaves 127.0.0.1 free to listen on, so trying to listen there doesn't tell.
pub fn answers_on(port: u16) -> bool {
    let addresses = [std::net::SocketAddr::from(([127, 0, 0, 1], port)), std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port))];
    addresses.iter().any(|address| std::net::TcpStream::connect_timeout(address, std::time::Duration::from_millis(200)).is_ok())
}

/// A port no other agent has and nothing listens on.
pub fn free_port(taken: &[u16]) -> Option<u16> {
    (FIRST_PORT..=LAST_PORT).find(|port| !taken.contains(port) && TcpListener::bind(("127.0.0.1", *port)).is_ok() && !answers_on(*port))
}

/// The command that runs the app for a preview: the project's own, else a guess from its files.
pub fn dev_command(own: &str, worktree: &Path) -> Option<String> {
    if !own.trim().is_empty() {
        return Some(own.trim().to_string());
    }
    let has = |path: &str| worktree.join(path).exists();
    if has("artisan") {
        return Some("php artisan serve --host=127.0.0.1 --port=$PORT".into());
    }
    if has("bin/console") && has("public/index.php") {
        return Some("php -S 127.0.0.1:$PORT -t public".into());
    }
    if has("bin/rails") {
        return Some("bin/rails server -b 127.0.0.1 -p $PORT".into());
    }
    if has("manage.py") {
        return Some("if [ -x .venv/bin/python ]; then PY=.venv/bin/python; else PY=python3; fi; $PY manage.py runserver 127.0.0.1:$PORT".into());
    }
    if has("mix.exs") && std::fs::read_to_string(worktree.join("mix.exs")).is_ok_and(|mix| mix.contains(":phoenix")) {
        return Some("PORT=$PORT mix phx.server".into());
    }
    if let Some(scripts) = std::fs::read_to_string(worktree.join("package.json"))
        .ok()
        .and_then(|package| serde_json::from_str::<serde_json::Value>(&package).ok())
        .map(|package| package["scripts"].clone())
    {
        if let Some(script) = scripts["dev"].as_str() {
            return Some(format!("PORT=$PORT npm run dev{}", address_options(script)));
        }
        if scripts["start"].is_string() {
            return Some("PORT=$PORT npm start".into());
        }
    }
    if has("main.go") || has("go.mod") && has("cmd") {
        return Some("PORT=$PORT go run .".into());
    }
    if has("config.ru") {
        return Some("bundle exec rackup --host 127.0.0.1 --port $PORT".into());
    }
    // Plain sites. PHP's own server answers one request at a time unless it's told otherwise.
    if has("public/index.php") {
        return Some("PHP_CLI_SERVER_WORKERS=4 php -S 127.0.0.1:$PORT -t public".into());
    }
    if has("index.php") {
        return Some("PHP_CLI_SERVER_WORKERS=4 php -S 127.0.0.1:$PORT".into());
    }
    if has("index.html") {
        return Some("python3 -m http.server $PORT --bind 127.0.0.1".into());
    }
    None
}

/// What to add to `npm run dev` so the tool its `script` ends with, which gets it, listens on the
/// agent's address. Nothing for a tool Vixen doesn't know, as many refuse an option they don't
/// have: that one only gets `PORT`.
fn address_options(script: &str) -> &'static str {
    let last = script.rsplit(['&', '|', ';']).next().unwrap_or_default();
    let tool = last.split_whitespace().find(|word| !word.contains('=') && !matches!(*word, "cross-env" | "npx" | "bunx" | "dotenv" | "--"));
    match tool.map(|tool| tool.rsplit('/').next().unwrap_or(tool)) {
        Some("next") => " -- --hostname 127.0.0.1 --port $PORT",
        // Elsewhere than on its own port, Vite would answer where nobody looks.
        Some("vite") => " -- --host 127.0.0.1 --port $PORT --strictPort",
        Some("vp" | "astro" | "nuxt" | "nuxi" | "ng" | "webpack" | "webpack-dev-server" | "vue-cli-service" | "react-router") => " -- --host 127.0.0.1 --port $PORT",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARAVEL: &str = "APP_NAME=Shop\nAPP_ENV=local\nAPP_KEY=base64:abc\nAPP_URL=http://shop.test\n\nDB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=3306\nDB_DATABASE=shop\n\nREDIS_HOST=127.0.0.1\nCACHE_STORE=redis\n\nMAIL_MAILER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT=2525\nMAIL_USERNAME=null\nMAIL_PASSWORD=null\n";

    fn inputs(env: &str) -> Inputs<'_> {
        Inputs { env, slug: "fix-login", port: 8101, smtp_port: Some(2525), own_database: true, database_try: 1, redis_db: Some(3) }
    }

    #[test]
    fn gives_a_laravel_app_its_own_url_database_cache_session_and_mail_user() {
        let plan = plan(&inputs(LARAVEL));
        let value = |key: &str| plan.changes.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        assert_eq!(value("APP_URL"), Some("http://127.0.0.1:8101"));
        assert_eq!(value("SERVER_PORT"), Some("8101"));
        assert_eq!(value("SESSION_COOKIE"), Some("vixen_fix_login_session"));
        assert_eq!(value("DB_DATABASE"), Some("shop_fix_login"));
        assert_eq!(value("REDIS_PREFIX"), Some("vixen_fix_login_"));
        assert_eq!(value("MAIL_USERNAME"), Some("agent-fix-login"));
        assert_eq!(plan.database, Some(Database { connection: "mysql".into(), port: 3306, name: "shop_fix_login".into() }));
        assert_eq!(plan.mail_user.as_deref(), Some("agent-fix-login"));
    }

    #[test]
    fn leaves_remote_databases_other_mailers_and_non_laravel_apps_alone() {
        let remote = LARAVEL.replace("DB_HOST=127.0.0.1", "DB_HOST=db.example.com").replace("MAIL_PORT=2525", "MAIL_PORT=587");
        let plan = plan(&inputs(&remote));
        assert!(plan.database.is_none() && plan.mail_user.is_none());
        assert!(!plan.changes.iter().any(|(k, _)| k == "DB_DATABASE" || k == "MAIL_USERNAME"));

        let off = super::plan(&Inputs { own_database: false, ..inputs(LARAVEL) });
        assert!(off.database.is_none());

        let node = super::plan(&inputs("NODE_ENV=development\nDATABASE_URL=postgres://db.example.com/shop\n"));
        assert!(node.changes.is_empty(), "{:?}", node.changes);
    }

    fn changes(env: &str) -> Plan {
        plan(&inputs(env))
    }

    fn value<'a>(plan: &'a Plan, key: &str) -> Option<&'a str> {
        plan.changes.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    #[test]
    fn handles_node_and_prisma_style_urls() {
        let plan = changes(
            "NODE_ENV=development\nPORT=3000\nDATABASE_URL=postgresql://dev:pw@localhost:5432/shop?schema=public\nREDIS_URL=redis://127.0.0.1:6379\nSMTP_HOST=127.0.0.1\nSMTP_PORT=2525\nNEXTAUTH_URL=http://localhost:3000\n",
        );
        assert_eq!(value(&plan, "PORT"), Some("8101"));
        assert_eq!(value(&plan, "NEXTAUTH_URL"), Some("http://127.0.0.1:8101"));
        assert_eq!(value(&plan, "DATABASE_URL"), Some("postgresql://dev:pw@localhost:5432/shop_fix_login?schema=public"));
        assert_eq!(value(&plan, "REDIS_URL"), Some("redis://127.0.0.1:6379/3"));
        assert_eq!(value(&plan, "SMTP_USERNAME"), Some("agent-fix-login"));
        assert_eq!(plan.database, Some(Database { connection: "pgsql".into(), port: 5432, name: "shop_fix_login".into() }));
        assert_eq!(plan.redis_db, Some(3));
        assert!(value(&plan, "SESSION_COOKIE").is_none(), "Laravel's keys stay out of other apps");
    }

    #[test]
    fn handles_django_rails_symfony_and_spring() {
        let django = changes("DB_ENGINE=django.db.backends.mysql\nDB_NAME=blog\nDB_HOST=127.0.0.1\nEMAIL_HOST=localhost\nEMAIL_PORT=2525\nEMAIL_HOST_USER=\n");
        assert_eq!(value(&django, "DB_NAME"), Some("blog_fix_login"));
        assert_eq!(django.database.as_ref().unwrap().connection, "mysql");
        assert_eq!(value(&django, "EMAIL_HOST_USER"), Some("agent-fix-login"));
        assert_eq!(value(&django, "EMAIL_HOST_PASSWORD"), Some("vixen"));

        let rails = changes("DATABASE_URL=mysql2://root@127.0.0.1:3306/shop_development\nPORT=3000\n");
        assert_eq!(value(&rails, "DATABASE_URL"), Some("mysql2://root@127.0.0.1:3306/shop_development_fix_login"));

        let symfony = changes("APP_ENV=dev\nNODE_ENV=x\nDATABASE_URL=\"postgresql://app:!ChangeMe!@127.0.0.1:5432/app?serverVersion=16\"\nMAILER_DSN=smtp://127.0.0.1:2525\n");
        assert_eq!(value(&symfony, "MAILER_DSN"), Some("smtp://agent-fix-login:vixen@127.0.0.1:2525"));
        assert!(value(&symfony, "DATABASE_URL").unwrap().contains("/app_fix_login?serverVersion=16"));

        let spring = changes("SPRING_DATASOURCE_URL=jdbc:mysql://localhost:3306/orders\nSPRING_MAIL_HOST=127.0.0.1\nSPRING_MAIL_PORT=2525\n");
        assert_eq!(value(&spring, "SPRING_DATASOURCE_URL"), Some("jdbc:mysql://localhost:3306/orders_fix_login"));
        assert_eq!(value(&spring, "SPRING_MAIL_USERNAME"), Some("agent-fix-login"));
    }

    #[test]
    fn keeps_database_names_within_the_limit() {
        let long = LARAVEL.replace("DB_DATABASE=shop", &format!("DB_DATABASE={}", "x".repeat(60)));
        let plan = plan(&Inputs { slug: &"very-long-task-name-".repeat(4), ..inputs(&long) });
        assert!(plan.database.unwrap().name.len() <= 63);
    }

    #[test]
    fn a_projects_own_database_is_read_from_its_env() {
        let named = |env: &str| super::named_database(env).map(|database| (database.connection, database.port, database.name));
        assert_eq!(named("DB_CONNECTION=pgsql\nDB_PORT=5433\nDB_DATABASE=shop\n"), Some(("pgsql".into(), 5433, "shop".into())));
        assert_eq!(named("DATABASE_URL=mysql://root@localhost/blog\n"), Some(("mysql".into(), 3306, "blog".into())));
        assert_eq!(named("DATABASE_URL=postgres://db.example.com/shop\n"), None, "not on this Mac");
        assert_eq!(named("PORT=3000\n"), None);
    }

    #[test]
    fn gives_long_named_agents_that_differ_only_at_the_end_their_own_databases() {
        let base = "a-task-whose-name-fills-all-forty-chars";
        let first = plan(&Inputs { slug: base, ..inputs(LARAVEL) }).database.unwrap().name;
        let second = plan(&Inputs { slug: &format!("{base}-2"), ..inputs(LARAVEL) }).database.unwrap().name;
        assert_ne!(first, second);
        assert!(first.len() <= 63 && second.len() <= 63);
        assert_eq!(database_name("shop", "fix_login"), "shop_fix_login");
    }

    #[test]
    fn a_comment_after_a_value_isnt_part_of_it() {
        let env = "A=127.0.0.1 # local\nB=\"a # b\" # c\nC='x' #y\nD=pass#word\nE= # nothing\nF=\"say \\\"hi\\\"\"\nG=\"open\nH='it' is\n";
        let values: Vec<_> = parse(env).into_iter().map(|(_, value)| value).collect();
        assert_eq!(values, ["127.0.0.1", "a # b", "x", "pass#word", "", "say \\\"hi\\\"", "\"open", "'it' is"]);

        let env = LARAVEL.replace("DB_HOST=127.0.0.1", "DB_HOST=127.0.0.1 # this Mac");
        assert_ne!(env, LARAVEL);
        assert_eq!(plan(&inputs(&env)).database.unwrap().name, "shop_fix_login", "it still gets its own database");
    }

    #[test]
    fn a_value_in_single_quotes_keeps_them_when_it_has_a_dollar_sign() {
        let changes = [("URL".to_string(), "postgres://me:pa$word@localhost/new".to_string())];
        assert_eq!(apply("URL='postgres://me:pa$word@localhost/old'\n", &changes), "URL='postgres://me:pa$word@localhost/new'\n");
        assert_eq!(apply("URL=postgres://me:pa$word@localhost/old\n", &changes), "URL=\"postgres://me:pa$word@localhost/new\"\n", "where apps fill it in, they still do");
    }

    #[test]
    fn a_later_try_changes_only_the_databases_name_and_everywhere_it_is_used() {
        let env = format!("{LARAVEL}DATABASE_URL=mysql://root@127.0.0.1:3306/shop\n");
        let (first, second) = (plan(&inputs(&env)), plan(&Inputs { database_try: 2, ..inputs(&env) }));
        assert_eq!(second.database.unwrap().name, "shop_fix_login_2");
        let renamed: Vec<_> = first.changes.iter().zip(&second.changes).filter(|(before, after)| before != after).map(|(_, after)| after.clone()).collect();
        let expected = [("DB_DATABASE", "shop_fix_login_2"), ("DATABASE_URL", "mysql://root@127.0.0.1:3306/shop_fix_login_2")];
        assert_eq!(renamed, expected.map(|(key, value)| (key.to_string(), value.to_string())));

        let long = "a-task-whose-name-fills-well-over-forty-characters";
        let names: Vec<String> = [1, 2, 3].map(|database_try| plan(&Inputs { slug: long, database_try, ..inputs(LARAVEL) }).database.unwrap().name).into();
        assert!(names[0] != names[1] && names[1] != names[2] && names.iter().all(|name| name.len() <= 63), "{names:?}");
    }

    #[test]
    fn finds_where_a_projects_own_app_answers_on_this_mac() {
        assert_eq!(local_app_url("APP_URL=https://gloed.test/\n"), Ok("https://gloed.test".into()));
        assert_eq!(local_app_url("NEXTAUTH_URL=http://localhost:3000\n"), Ok("http://localhost:3000".into()));
        assert!(local_app_url("APP_URL=https://shop.example.com\n").unwrap_err().contains("isn't on this Mac"));
        assert!(local_app_url("DB_DATABASE=shop\n").unwrap_err().contains("no APP_URL"));
    }

    #[test]
    fn edits_the_env_in_place_and_adds_what_is_missing() {
        let text = "# comment\nAPP_URL=http://shop.test\nexport DB_DATABASE=shop\nKEEP=me\n";
        let changes = vec![("APP_URL".to_string(), "http://127.0.0.1:8101".to_string()), ("DB_DATABASE".into(), "shop_x".into()), ("SESSION_COOKIE".into(), "a b".into())];
        let out = apply(text, &changes);
        assert_eq!(out, "# comment\nAPP_URL=http://127.0.0.1:8101\nexport DB_DATABASE=shop_x\nKEEP=me\n\n# Set by Vixen for this agent's worktree\nSESSION_COOKIE=\"a b\"\n");
        assert_eq!(parse(&out).iter().find(|(k, _)| k == "SESSION_COOKIE").unwrap().1, "a b");
    }

    #[test]
    fn guesses_how_to_run_the_app() {
        let dir = std::env::temp_dir().join(format!("vixen-dev-command-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(dev_command("", &dir), None);
        std::fs::write(dir.join("index.html"), "").unwrap();
        assert!(dev_command("", &dir).unwrap().contains("http.server $PORT"), "a static site");
        std::fs::write(dir.join("index.php"), "").unwrap();
        assert!(dev_command("", &dir).unwrap().ends_with("php -S 127.0.0.1:$PORT"));
        std::fs::create_dir_all(dir.join("public")).unwrap();
        std::fs::write(dir.join("public/index.php"), "").unwrap();
        assert!(dev_command("", &dir).unwrap().ends_with("-t public"));
        std::fs::write(dir.join("config.ru"), "").unwrap();
        assert!(dev_command("", &dir).unwrap().contains("rackup"));
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
        assert!(dev_command("", &dir).unwrap().contains("npm run dev"));
        std::fs::write(dir.join("manage.py"), "").unwrap();
        assert!(dev_command("", &dir).unwrap().contains("manage.py runserver 127.0.0.1:$PORT"));
        std::fs::write(dir.join("artisan"), "").unwrap();
        assert!(dev_command("", &dir).unwrap().starts_with("php artisan serve"));
        assert_eq!(dev_command(" composer run dev ", &dir).as_deref(), Some("composer run dev"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_of_the_app_is_known_at_each_of_its_addresses_and_no_other() {
        let env = AgentEnv { port: Some(8001), name: Some("cart".into()), ..AgentEnv::default() };
        for (url, path) in [
            ("http://127.0.0.1:8001", ""),
            ("http://127.0.0.1:8001/cart", "/cart"),
            ("http://127.0.0.1:8001?a=1", "?a=1"),
            ("https://cart.localhost:8443/x#y", "/x#y"),
            ("https://tenant.cart.localhost:8443", ""),
        ] {
            assert_eq!(env.path_on(url), Some(path), "{url}");
        }
        for url in [
            "http://127.0.0.1:80010/",
            "https://example.com/",
            "https://gocart.localhost:8443/",
            "https://cart.localhost.evil.example:8443/",
            "http://cart.localhost:8443/",
            "https://evil.example/https://cart.localhost:8443",
            "https://cart.localhost:8443@evil.example/",
            "8001",
            "",
        ] {
            assert_eq!(env.path_on(url), None, "{url}");
        }
    }

    #[test]
    fn a_name_without_a_port_is_the_apps_only_while_that_is_its_address() {
        let env = AgentEnv { port: Some(8001), name: Some("cart".into()), https_url: Some("https://cart.test".into()), ..AgentEnv::default() };
        assert_eq!((env.path_on("https://cart.test/x"), env.path_on("https://tenant.cart.test")), (Some("/x"), Some("")));
        for url in ["https://gocart.test/", "http://cart.test/", "https://cart.test.evil.example/", "https://cart.localhost/"] {
            assert_eq!(env.path_on(url), None, "{url}");
        }
        for https_url in [None, Some("https://cart.localhost:8443".to_string())] {
            assert_eq!(AgentEnv { https_url, ..env.clone() }.path_on("https://cart.test/"), None, "it may be another program's site");
        }
    }

    #[test]
    fn a_task_saved_before_https_addresses_keeps_its_plain_one() {
        let saved: AgentEnv = serde_json::from_str(
            r#"{"port": 8101, "database": null, "redis_db": 2, "mail_user": "agent-x", "changed": [["APP_URL", "http://127.0.0.1:8101"]], "env_in_git": false}"#,
        )
        .unwrap();
        assert_eq!((saved.name.as_deref(), saved.url().as_deref()), (None, Some("http://127.0.0.1:8101")));
    }

    #[test]
    fn an_app_on_another_port_gets_its_address_and_keeps_the_rest() {
        let env = "APP_URL=http://localhost:3000\nNEXTAUTH_URL=https://shop.example.com\nVITE_APP_URL=${APP_URL}\nPORT=3000\nDB_DATABASE=shop\n";
        let mut changed = address_changes(env, "https://shop.test", 6100);
        changed.sort();
        let here = "https://shop.test".to_string();
        assert_eq!(changed, [("APP_URL".into(), here.clone()), ("PORT".into(), "6100".into()), ("VITE_APP_URL".into(), here)]);
        assert!(address_changes("", "https://shop.test", 6100).is_empty());
    }

    #[test]
    fn finds_a_free_port_others_have_not_taken() {
        let port = free_port(&[FIRST_PORT]).unwrap();
        assert!(port > FIRST_PORT);
    }

    #[test]
    fn names_of_other_variables_in_a_url_are_filled_in_or_left_as_they_are() {
        let filled = changes("DB_USER=dev\nDB_NAME=shop\nDATABASE_URL=postgresql://${DB_USER}:pw@localhost:5432/${DB_NAME}?schema=public\n");
        assert_eq!(value(&filled, "DATABASE_URL"), Some("postgresql://dev:pw@localhost:5432/shop_fix_login?schema=public"));
        assert_eq!(filled.database.as_ref().unwrap().name, "shop_fix_login");

        let unknown = changes("DATABASE_URL=postgresql://dev:${DB_PASSWORD}@localhost:5432/shop\n");
        assert_eq!(value(&unknown, "DATABASE_URL"), Some("postgresql://dev:${DB_PASSWORD}@localhost:5432/shop_fix_login"));
        assert_eq!(local_app_url("PORT=8001\nAPP_URL=http://localhost:${PORT}\n").unwrap().trim_end_matches('/'), "http://localhost:8001");
    }

    #[test]
    fn the_guessed_dev_command_gives_each_tool_only_options_it_knows() {
        let cases = [
            ("next dev", " -- --hostname 127.0.0.1 --port $PORT"),
            ("NODE_ENV=development next dev --turbo", " -- --hostname 127.0.0.1 --port $PORT"),
            ("vite", " -- --host 127.0.0.1 --port $PORT --strictPort"),
            ("npm run css && cross-env X=1 vite --open", " -- --host 127.0.0.1 --port $PORT --strictPort"),
            ("astro dev", " -- --host 127.0.0.1 --port $PORT"),
            ("node server.js", ""),
            ("concurrently \"vite\" \"node api.js\"", ""),
        ];
        for (script, options) in cases {
            assert_eq!(address_options(script), options, "{script}");
        }
    }

    #[test]
    fn a_port_a_server_on_every_address_has_isnt_free() {
        let server = TcpListener::bind(("0.0.0.0", 0)).unwrap();
        assert!(answers_on(server.local_addr().unwrap().port()));
        let port = free_port(&[]).unwrap();
        let busy = TcpListener::bind(("0.0.0.0", port));
        if let Ok(_busy) = busy {
            assert_ne!(free_port(&[]), Some(port));
        }
    }
}

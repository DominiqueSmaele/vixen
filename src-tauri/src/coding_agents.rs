//! Vixen's tools in coding agents outside Vixen: the Settings switch that adds Vixen's hub as an
//! MCP server to Claude Code (`~/.claude.json`), Codex (`~/.codex/config.toml`) and Cursor
//! (`~/.cursor/mcp.json`), and takes it out again.
//!
//! Those files belong to the user and to the coding agents themselves, so Vixen changes only its
//! own entry, as text: everything around it stays byte for byte as it was. Each change is checked
//! by parsing the file before and after, and a file Vixen can't read is left alone. Turning the
//! switch off removes exactly what Vixen added, using the `Record` it keeps of what it made.
//! The token in the entries lives in the Keychain, and the hub accepts it as a caller of its own
//! kind (see `hub::external`), never as one of Vixen's agents.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The name Vixen's entry has in each coding agent's settings. A debug build has its own, so
/// trying a build never takes over the installed Vixen's entry.
pub const SERVER_KEY: &str = if cfg!(debug_assertions) { "vixen-dev" } else { "vixen" };
/// The header a coding agent's entry fills with the folder it works in, so the hub knows the project.
pub const DIRECTORY_HEADER: &str = "X-Vixen-Directory";
/// The Keychain account the token is kept under.
const KEYCHAIN_ACCOUNT: &str = if cfg!(debug_assertions) { "coding-agents-mcp-dev" } else { "coding-agents-mcp" };
/// How often a file that changed while Vixen wrote it is read again before Vixen gives up.
const WRITE_ATTEMPTS: usize = 3;
/// Permissions of a settings file Vixen makes: it holds a token, so only the user reads it.
const NEW_FILE_MODE: u32 = 0o600;

/// One switch flip or refresh at a time, so a refresh at start-up can't undo a change halfway.
static SWITCHING: Mutex<()> = Mutex::new(());

/// A coding agent Vixen can add itself to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Client {
    ClaudeCode,
    Codex,
    Cursor,
}

impl Client {
    pub const ALL: [Client; 3] = [Client::ClaudeCode, Client::Codex, Client::Cursor];

    /// Its key in `Record`.
    fn id(self) -> &'static str {
        match self {
            Client::ClaudeCode => "claude_code",
            Client::Codex => "codex",
            Client::Cursor => "cursor",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Client::ClaudeCode => "Claude Code",
            Client::Codex => "Codex",
            Client::Cursor => "Cursor",
        }
    }

    /// Its settings file, relative to the home folder.
    fn relative(self) -> &'static str {
        match self {
            Client::ClaudeCode => ".claude.json",
            Client::Codex => ".codex/config.toml",
            Client::Cursor => ".cursor/mcp.json",
        }
    }

    fn file(self, home: &Path) -> PathBuf {
        home.join(self.relative())
    }

    /// Whether it's on this Mac, by the folder it keeps its settings in.
    fn installed(self, home: &Path) -> bool {
        match self {
            Client::ClaudeCode => home.join(".claude.json").exists() || home.join(".claude").is_dir(),
            Client::Codex => home.join(".codex").is_dir(),
            Client::Cursor => home.join(".cursor").is_dir(),
        }
    }

    fn is_toml(self) -> bool {
        self == Client::Codex
    }

    /// Its entry for the hub, in JSON; Codex's is written as TOML by `toml_entry`.
    fn json_entry(self, url: &str, token: &str) -> JsonEntry {
        let headers = |directory: &str| BTreeMap::from([("Authorization".to_string(), format!("Bearer {token}")), (DIRECTORY_HEADER.to_string(), directory.to_string())]);
        match self {
            // Claude Code fills `${PWD}` from the folder it was started in; empty when unset.
            Client::ClaudeCode => JsonEntry { kind: Some("http"), url: url.into(), headers: headers("${PWD:-}") },
            Client::Cursor | Client::Codex => JsonEntry { kind: None, url: url.into(), headers: headers("${workspaceFolder}") },
        }
    }
}

/// Vixen's entry in a JSON settings file, its fields in the order people write them.
#[derive(Serialize)]
struct JsonEntry {
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
    url: String,
    headers: BTreeMap<String, String>,
}

/// The hub's MCP address on `port`.
pub fn url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/mcp")
}

/// What Vixen made itself while adding its entries, so turning off takes away exactly that.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// By client (`claude_code`, `codex`, `cursor`).
    #[serde(default)]
    pub added: BTreeMap<String, Added>,
}

/// What Vixen made in one client's file besides its entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Added {
    /// What the file was when it held nothing: put back once Vixen's entry is the only thing
    /// that was in it. None when it held settings already.
    #[serde(default)]
    pub blank_file: Option<BlankFile>,
    /// Vixen added the `mcpServers` object too, and takes it away again once it's empty.
    #[serde(default)]
    pub made_list: bool,
}

/// A settings file before Vixen wrote it, when it held nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlankFile {
    Missing,
    /// It held only this whitespace.
    Text(String),
}

/// How Vixen's entry stands in one coding agent, for the Settings page.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ClientStatus {
    pub client: String,
    /// The settings file, starting with `~`.
    pub file: String,
    pub state: ClientState,
    /// Why Vixen left the file alone, for `refused`.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ClientState {
    Added,
    NotAdded,
    NotInstalled,
    /// Vixen couldn't read or safely change the file, and left it as it was.
    Refused,
}

/// Where the token is kept: the Keychain in the app, memory in tests.
pub trait TokenStore {
    fn get(&self) -> Option<String>;
    fn set(&self, token: &str) -> Result<(), String>;
    fn delete(&self);
}

/// The login Keychain.
pub struct Keychain;

impl TokenStore for Keychain {
    fn get(&self) -> Option<String> {
        crate::secrets::get(KEYCHAIN_ACCOUNT)
    }
    fn set(&self, token: &str) -> Result<(), String> {
        crate::secrets::set(KEYCHAIN_ACCOUNT, token)
    }
    fn delete(&self) {
        crate::secrets::delete(KEYCHAIN_ACCOUNT);
    }
}

/// Where the switch and the `Record` are saved: Vixen's settings in the app.
pub trait Settings {
    fn switched_on(&self) -> bool;
    fn record(&self) -> Record;
    fn save(&self, on: bool, record: &Record) -> Result<(), String>;
}

/// Whether `token` could be one Vixen made: anything else in the Keychain is replaced.
fn is_token(token: &str) -> bool {
    token.len() >= 32 && token.chars().all(|c| c.is_ascii_hexdigit())
}

/// Turn the switch on or off. On, the hub on `port` accepts the token (through `accept`) before
/// any coding agent is told about it; off, it stops accepting it before the entries go. The
/// switch is saved before the lock is let go, so a start-up refresh can't undo the change.
pub fn switch(home: &Path, on: bool, port: u16, tokens: &dyn TokenStore, settings: &dyn Settings, accept: &dyn Fn(Option<&str>)) -> Result<Vec<ClientStatus>, String> {
    let _one = SWITCHING.lock().unwrap();
    let mut record = settings.record();
    if !on {
        accept(None);
        let clients = Client::ALL.iter().map(|&client| remove(home, client, &mut record)).collect();
        tokens.delete();
        settings.save(false, &record).map_err(|error| format!("Vixen took its entries out, but couldn't save the switch. {error}"))?;
        return Ok(clients);
    }
    if port == 0 {
        return Err("Vixen's tools aren't ready yet. Try again in a moment.".into());
    }
    let clients = add_all(home, port, tokens, &mut record, accept)?;
    if let Err(error) = settings.save(true, &record) {
        // Back to off, so the files and the switch agree.
        accept(None);
        for client in Client::ALL {
            remove(home, client, &mut record);
        }
        tokens.delete();
        return Err(error);
    }
    Ok(clients)
}

/// At start-up: while the switch is on, point the entries at the hub's port, which may have
/// changed, and have the hub accept the token again.
pub fn refresh(home: &Path, port: u16, tokens: &dyn TokenStore, settings: &dyn Settings, accept: &dyn Fn(Option<&str>)) -> Result<Vec<ClientStatus>, String> {
    let _one = SWITCHING.lock().unwrap();
    if !settings.switched_on() || port == 0 {
        return Ok(Vec::new());
    }
    let mut record = settings.record();
    let clients = add_all(home, port, tokens, &mut record, accept)?;
    settings.save(true, &record)?;
    Ok(clients)
}

fn add_all(home: &Path, port: u16, tokens: &dyn TokenStore, record: &mut Record, accept: &dyn Fn(Option<&str>)) -> Result<Vec<ClientStatus>, String> {
    let token = if let Some(token) = tokens.get().filter(|token| is_token(token)) {
        token
    } else {
        let token = crate::hub::random_token();
        tokens.set(&token)?;
        token
    };
    accept(Some(&token));
    let url = url(port);
    Ok(Client::ALL.iter().map(|&client| add(home, client, &url, &token, record)).collect())
}

/// How Vixen's entry stands in each coding agent now, read from their files.
pub fn statuses(home: &Path) -> Vec<ClientStatus> {
    Client::ALL
        .iter()
        .map(|&client| {
            if !client.installed(home) {
                return status(client, ClientState::NotInstalled, None);
            }
            match read(&client.file(home)) {
                Ok(None) => status(client, ClientState::NotAdded, None),
                Ok(Some(text)) => match has_entry(client, &text) {
                    Ok(true) => status(client, ClientState::Added, None),
                    Ok(false) => status(client, ClientState::NotAdded, None),
                    Err(problem) => status(client, ClientState::Refused, Some(problem)),
                },
                Err(problem) => status(client, ClientState::Refused, Some(problem)),
            }
        })
        .collect()
}

fn status(client: Client, state: ClientState, problem: Option<String>) -> ClientStatus {
    ClientStatus { client: client.name().into(), file: format!("~/{}", client.relative()), state, problem }
}

fn has_entry(client: Client, text: &str) -> Result<bool, String> {
    let file = format!("~/{}", client.relative());
    if text.trim().is_empty() {
        return Ok(false);
    }
    if client.is_toml() {
        let table = parse_toml(text, &file)?;
        Ok(table.get("mcp_servers").and_then(|servers| servers.get(SERVER_KEY)).is_some())
    } else {
        let value = parse_json(text, &file)?;
        Ok(value.get("mcpServers").and_then(|servers| servers.get(SERVER_KEY)).is_some())
    }
}

/// Add or update Vixen's entry in one client's file.
fn add(home: &Path, client: Client, url: &str, token: &str, record: &mut Record) -> ClientStatus {
    if !client.installed(home) {
        return status(client, ClientState::NotInstalled, None);
    }
    let file = format!("~/{}", client.relative());
    let known = record.added.get(client.id()).cloned();
    let changed = change_file(&client.file(home), |before| {
        let (text, blank) = match before {
            None => (String::new(), Some(BlankFile::Missing)),
            Some(text) if text.trim().is_empty() => (text.to_string(), Some(BlankFile::Text(text.to_string()))),
            Some(text) => (text.to_string(), None),
        };
        let there = has_entry(client, &text)?;
        if client.is_toml() {
            let after = toml_with(&text, &toml_entry(url, token), &file)?;
            Ok((Some(after), (there, Added { blank_file: blank, made_list: false })))
        } else {
            let base = if blank.is_some() { "{}\n".to_string() } else { text };
            let (after, made_list) = json_with(&base, &client.json_entry(url, token), &file)?;
            Ok((Some(after), (there, Added { blank_file: blank, made_list })))
        }
    });
    match changed {
        Ok((there, made)) => {
            // What Vixen made when it added its entry still holds when it only rewrites it.
            let made = if there { known.unwrap_or_default() } else { made };
            record.added.insert(client.id().into(), made);
            status(client, ClientState::Added, None)
        }
        Err(problem) => status(client, ClientState::Refused, Some(problem)),
    }
}

/// Take Vixen's entry out of one client's file, and whatever Vixen made for it.
fn remove(home: &Path, client: Client, record: &mut Record) -> ClientStatus {
    let file = format!("~/{}", client.relative());
    let made = record.added.get(client.id()).cloned().unwrap_or_default();
    let path = client.file(home);
    if !path.exists() {
        record.added.remove(client.id());
        return status(client, if client.installed(home) { ClientState::NotAdded } else { ClientState::NotInstalled }, None);
    }
    let changed = change_file(&path, |before| {
        let Some(text) = before else { return Ok((None, ())) };
        let after = if client.is_toml() {
            toml_without(text, &file)?
        } else {
            match json_without(text, made.made_list, &file)? {
                // Back to the blank file Vixen started from, once nothing else came into it.
                Some(after) if made.blank_file.is_some() && serde_json::from_str::<Value>(&after).ok() == Some(json!({})) => Some(String::new()),
                other => other,
            }
        };
        let after = match (after, &made.blank_file) {
            (Some(after), Some(BlankFile::Missing)) if after.trim().is_empty() => Some(String::new()),
            (Some(after), Some(BlankFile::Text(blank))) if after.trim().is_empty() => Some(blank.clone()),
            (after, _) => after,
        };
        Ok((after, ()))
    });
    match changed {
        Ok(()) => {
            record.added.remove(client.id());
            // A file Vixen made, left empty: it goes, as it came.
            if made.blank_file == Some(BlankFile::Missing) && std::fs::read_to_string(&path).is_ok_and(|text| text.is_empty()) {
                let _ = std::fs::remove_file(&path);
            }
            status(client, if client.installed(home) { ClientState::NotAdded } else { ClientState::NotInstalled }, None)
        }
        Err(problem) => status(client, ClientState::Refused, Some(problem)),
    }
}

/// The file's text; None when there's no file.
fn read(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| format!("Vixen left {} alone because it isn't text it can read.", display(path))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Vixen couldn't read {}: {error}.", display(path))),
    }
}

/// Read the file, work out its new text with `change` (None leaves it as it is), and write it
/// in one step. A file another program changed in the meantime is read again, so its change
/// isn't lost; a symbolic link keeps pointing where it did, and the file keeps its permissions.
fn change_file<T>(path: &Path, change: impl Fn(Option<&str>) -> Result<(Option<String>, T), String>) -> Result<T, String> {
    // Through a symbolic link, as dotfile managers set them up: the file it points at changes.
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    for _ in 0..WRITE_ATTEMPTS {
        let before = read(&real)?;
        let (after, made) = change(before.as_deref())?;
        let Some(after) = after else { return Ok(made) };
        if before.as_deref() == Some(after.as_str()) || (before.is_none() && after.is_empty()) {
            return Ok(made);
        }
        let mode = std::fs::metadata(&real).map(|metadata| metadata.permissions().mode() & 0o7777).unwrap_or(NEW_FILE_MODE);
        let temporary = temporary_beside(&real)?;
        let written = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&temporary).and_then(|mut file| {
            use std::io::Write as _;
            // The mode given above is cut by the umask; the file gets exactly the old one.
            file.set_permissions(std::fs::Permissions::from_mode(mode))?;
            file.write_all(after.as_bytes())?;
            file.sync_all()
        });
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("Vixen couldn't write {}: {error}.", display(path)));
        }
        // Checked as late as can be: what another program wrote meanwhile isn't overwritten.
        if read(&real)? != before {
            let _ = std::fs::remove_file(&temporary);
            continue;
        }
        if let Err(error) = std::fs::rename(&temporary, &real) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("Vixen couldn't write {}: {error}.", display(path)));
        }
        if let Some(folder) = real.parent().and_then(|folder| std::fs::File::open(folder).ok()) {
            let _ = folder.sync_all();
        }
        return Ok(made);
    }
    Err(format!("{} kept changing while Vixen wrote it, so Vixen left it alone. Switch this off and on again.", display(path)))
}

fn temporary_beside(path: &Path) -> Result<PathBuf, String> {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).ok_or_else(|| format!("{} isn't a file.", display(path)))?;
    Ok(path.with_file_name(format!(".{name}.vixen-{}-{}.tmp", std::process::id(), crate::hub::random_token())))
}

/// A path as the user knows it: under the home folder it starts with `~`.
fn display(path: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from).and_then(|home| path.strip_prefix(&home).ok().map(Path::to_path_buf)) {
        Some(relative) => format!("~/{}", relative.display()),
        None => path.display().to_string(),
    }
}

// ---- JSON (Claude Code, Cursor) -------------------------------------------------------

fn parse_json(text: &str, file: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(text).map_err(|_| format!("Vixen left {file} alone because it isn't valid JSON. Fix it, then switch this off and on again."))?;
    if !value.is_object() {
        return Err(format!("Vixen left {file} alone because it doesn't hold a JSON object."));
    }
    Ok(value)
}

/// The text with Vixen's entry added to `mcpServers`, or put in place of the one there; and
/// whether `mcpServers` had to be made.
fn json_with(text: &str, entry: &JsonEntry, file: &str) -> Result<(String, bool), String> {
    let before = parse_json(text, file)?;
    let top = json_text::top(text).map_err(|()| unreadable(file))?;
    let servers = json_text::only(&top, "mcpServers").map_err(|()| unreadable(file))?;
    let (after, made_list) = match servers {
        None => (json_text::insert(text, &top, "mcpServers", &BTreeMap::from([(SERVER_KEY, entry)])), true),
        Some(servers) => {
            if !before["mcpServers"].is_object() {
                return Err(format!("Vixen left {file} alone because its mcpServers isn't an object."));
            }
            let list = json_text::object_at(text, servers.value.start).map_err(|()| unreadable(file))?;
            match json_text::only(&list, SERVER_KEY).map_err(|()| unreadable(file))? {
                Some(ours) => (json_text::replace(text, ours, entry), false),
                None => (json_text::insert(text, &list, SERVER_KEY, entry), false),
            }
        }
    };
    let mut expected = before;
    let list = expected.as_object_mut().map(|top| top.entry("mcpServers").or_insert_with(|| json!({})));
    if let Some(Value::Object(list)) = list {
        list.insert(SERVER_KEY.into(), serde_json::to_value(entry).unwrap_or_default());
    }
    same_apart_from_ours(&after, &expected, file)?;
    Ok((after, made_list))
}

/// The text without Vixen's entry, and without `mcpServers` when Vixen made it and it's empty
/// now; None when there's no entry.
fn json_without(text: &str, made_list: bool, file: &str) -> Result<Option<String>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let before = parse_json(text, file)?;
    if before.get("mcpServers").and_then(|servers| servers.get(SERVER_KEY)).is_none() {
        return Ok(None);
    }
    let top = json_text::top(text).map_err(|()| unreadable(file))?;
    let servers = json_text::only(&top, "mcpServers").map_err(|()| unreadable(file))?.ok_or_else(|| unreadable(file))?;
    let list = json_text::object_at(text, servers.value.start).map_err(|()| unreadable(file))?;
    let ours = list.members.iter().position(|member| member.key == SERVER_KEY).ok_or_else(|| unreadable(file))?;
    let mut expected = before;
    let drop_list = made_list && list.members.len() == 1;
    let after = if drop_list {
        let index = top.members.iter().position(|member| member.key == "mcpServers").ok_or_else(|| unreadable(file))?;
        if let Some(top) = expected.as_object_mut() {
            top.remove("mcpServers");
        }
        json_text::remove(text, &top, index)
    } else {
        if let Some(Value::Object(list)) = expected.get_mut("mcpServers") {
            list.remove(SERVER_KEY);
        }
        json_text::remove(text, &list, ours)
    };
    same_apart_from_ours(&after, &expected, file)?;
    Ok(Some(after))
}

fn unreadable(file: &str) -> String {
    format!("Vixen left {file} alone because it couldn't find its way around the file safely. Edit the {SERVER_KEY} entry by hand.")
}

/// Check that the new text holds what was expected: the user's settings as they were.
fn same_apart_from_ours(after: &str, expected: &Value, file: &str) -> Result<(), String> {
    match serde_json::from_str::<Value>(after) {
        Ok(value) if value == *expected => Ok(()),
        _ => Err(format!("Vixen couldn't change {file} without touching your other settings, so it left the file alone.")),
    }
}

/// Finding the members of a JSON object in its text, to change one without rewriting the rest.
/// Only used on text `serde_json` has already read, so it needn't explain bad JSON.
mod json_text {
    use serde::Serialize;
    use std::ops::Range;

    /// A member of an object: its key, where its key starts, and its value.
    pub struct Member {
        pub key: String,
        pub start: usize,
        pub value: Range<usize>,
    }

    /// An object: its braces and members.
    pub struct Object {
        pub open: usize,
        pub close: usize,
        pub members: Vec<Member>,
    }

    fn skip_space(bytes: &[u8], mut at: usize) -> usize {
        while at < bytes.len() && matches!(bytes[at], b' ' | b'\t' | b'\n' | b'\r') {
            at += 1;
        }
        at
    }

    /// Just past the string that starts at `at`.
    fn string_end(bytes: &[u8], at: usize) -> Result<usize, ()> {
        let mut index = at + 1;
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => index += 2,
                b'"' => return Ok(index + 1),
                _ => index += 1,
            }
        }
        Err(())
    }

    /// Just past the value that starts at `at`.
    fn value_end(bytes: &[u8], at: usize) -> Result<usize, ()> {
        match bytes.get(at) {
            Some(b'"') => string_end(bytes, at),
            Some(b'{' | b'[') => {
                let mut depth = 0usize;
                let mut index = at;
                while index < bytes.len() {
                    match bytes[index] {
                        b'"' => {
                            index = string_end(bytes, index)?;
                            continue;
                        }
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth -= 1;
                            if depth == 0 {
                                return Ok(index + 1);
                            }
                        }
                        _ => {}
                    }
                    index += 1;
                }
                Err(())
            }
            Some(_) => {
                let mut index = at;
                while index < bytes.len() && !matches!(bytes[index], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r') {
                    index += 1;
                }
                Ok(index)
            }
            None => Err(()),
        }
    }

    /// The object whose `{` is at `open`.
    pub fn object_at(text: &str, open: usize) -> Result<Object, ()> {
        let bytes = text.as_bytes();
        if bytes.get(open) != Some(&b'{') {
            return Err(());
        }
        let mut members = Vec::new();
        let mut at = skip_space(bytes, open + 1);
        if bytes.get(at) == Some(&b'}') {
            return Ok(Object { open, close: at, members });
        }
        loop {
            if bytes.get(at) != Some(&b'"') {
                return Err(());
            }
            let key_end = string_end(bytes, at)?;
            let key: String = serde_json::from_str(&text[at..key_end]).map_err(|_| ())?;
            let colon = skip_space(bytes, key_end);
            if bytes.get(colon) != Some(&b':') {
                return Err(());
            }
            let value_start = skip_space(bytes, colon + 1);
            let end = value_end(bytes, value_start)?;
            members.push(Member { key, start: at, value: value_start..end });
            let next = skip_space(bytes, end);
            match bytes.get(next) {
                Some(b',') => at = skip_space(bytes, next + 1),
                Some(b'}') => return Ok(Object { open, close: next, members }),
                _ => return Err(()),
            }
        }
    }

    /// The object the whole text is.
    pub fn top(text: &str) -> Result<Object, ()> {
        let start = text.strip_prefix('\u{feff}').map_or(0, |_| '\u{feff}'.len_utf8());
        object_at(text, skip_space(text.as_bytes(), start))
    }

    /// The one member called `key`; an error when there are several, as the file is then unclear.
    pub fn only<'a>(object: &'a Object, key: &str) -> Result<Option<&'a Member>, ()> {
        let mut found = object.members.iter().filter(|member| member.key == key);
        let first = found.next();
        if found.next().is_some() { Err(()) } else { Ok(first) }
    }

    /// The spaces and tabs the line holding `at` starts with.
    fn indent_of(text: &str, at: usize) -> &str {
        let line = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
        let rest = &text[line..];
        &rest[..rest.len() - rest.trim_start_matches([' ', '\t']).len()]
    }

    /// Whether the member starts its own line, as in a file laid out over many lines.
    fn on_own_line(text: &str, at: usize) -> bool {
        let line = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
        text[line..at].trim().is_empty()
    }

    /// `value` laid out over lines, each after the first indented by `indent`.
    fn pretty(value: &impl Serialize, indent: &str) -> String {
        serde_json::to_string_pretty(value).unwrap_or_default().replace('\n', &format!("\n{indent}"))
    }

    fn compact(value: &impl Serialize) -> String {
        serde_json::to_string(value).unwrap_or_default()
    }

    fn quoted(key: &str) -> String {
        serde_json::to_string(key).unwrap_or_default()
    }

    /// The text with a member added after the object's last, laid out like its neighbours.
    pub fn insert(text: &str, object: &Object, key: &str, value: &impl Serialize) -> String {
        match object.members.last() {
            Some(last) if on_own_line(text, last.start) => {
                let indent = indent_of(text, last.start);
                format!("{},\n{indent}{}: {}{}", &text[..last.value.end], quoted(key), pretty(value, indent), &text[last.value.end..])
            }
            Some(last) => format!("{}, {}: {}{}", &text[..last.value.end], quoted(key), compact(value), &text[last.value.end..]),
            None => {
                let outer = indent_of(text, object.open);
                let inner = format!("{outer}  ");
                format!("{}\n{inner}{}: {}\n{outer}{}", &text[..=object.open], quoted(key), pretty(value, &inner), &text[object.close..])
            }
        }
    }

    /// The text with the member's value replaced, laid out like the member.
    pub fn replace(text: &str, member: &Member, value: &impl Serialize) -> String {
        let rendered = if on_own_line(text, member.start) { pretty(value, indent_of(text, member.start)) } else { compact(value) };
        format!("{}{rendered}{}", &text[..member.value.start], &text[member.value.end..])
    }

    /// The text without the object's member at `index`: the opposite of `insert`.
    pub fn remove(text: &str, object: &Object, index: usize) -> String {
        let member = &object.members[index];
        if object.members.len() == 1 {
            return format!("{}{}", &text[..=object.open], &text[object.close..]);
        }
        if index > 0 {
            let previous = &object.members[index - 1];
            return format!("{}{}", &text[..previous.value.end], &text[member.value.end..]);
        }
        let next = &object.members[1];
        format!("{}{}", &text[..member.start], &text[next.start..])
    }
}

// ---- TOML (Codex) ------------------------------------------------------------------

fn parse_toml(text: &str, file: &str) -> Result<toml::Table, String> {
    toml::from_str(text).map_err(|_| format!("Vixen left {file} alone because it isn't valid TOML. Fix it, then switch this off and on again."))
}

/// Codex's entry: a table of its own, so it can be found and taken out again whole.
fn toml_entry(url: &str, token: &str) -> String {
    let quote = |text: &str| toml::Value::String(text.to_string()).to_string();
    format!(
        "[mcp_servers.{SERVER_KEY}]\nurl = {}\nhttp_headers = {{ Authorization = {} }}\n# Codex fills the header from PWD, the folder it was started in.\nenv_http_headers = {{ {} = \"PWD\" }}\n",
        quote(url),
        quote(&format!("Bearer {token}")),
        quote(DIRECTORY_HEADER)
    )
}

/// The table names in a `[header]` or `[[header]]` line, unquoted; None for other lines.
fn header_path(line: &str) -> Option<Vec<String>> {
    let inside = line.trim_start().strip_prefix('[')?;
    let inside = inside.strip_prefix('[').unwrap_or(inside);
    let mut names = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for c in inside.chars() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '.') => names.push(std::mem::take(&mut current).trim().to_string()),
            (None, ']') => {
                names.push(current.trim().to_string());
                return Some(names);
            }
            (_, c) => current.push(c),
        }
    }
    None
}

/// Where Vixen's table is: its header to its last setting, sub-tables included; trailing blank
/// lines and comments belong to whatever follows. An error when it's in more than one place.
fn toml_block(text: &str) -> Result<Option<std::ops::Range<usize>>, ()> {
    let mut start = None;
    let mut end = None;
    let mut inside = false;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if let Some(path) = header_path(line) {
            let ours = path.len() >= 2 && path[0] == "mcp_servers" && path[1] == SERVER_KEY;
            if ours && !inside {
                if start.is_some() {
                    return Err(());
                }
                start = Some(offset);
                inside = true;
            } else if !ours && inside {
                inside = false;
            }
        }
        if inside {
            let trimmed = line.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                end = Some(offset + line.len());
            }
        }
        offset += line.len();
    }
    Ok(start.zip(end).map(|(start, end)| start..end))
}

/// The text with Vixen's table put in place of the one there, or added at the end.
fn toml_with(text: &str, entry: &str, file: &str) -> Result<String, String> {
    let before = parse_toml(text, file)?;
    let after = match toml_block(text).map_err(|()| toml_unclear(file))? {
        Some(block) => {
            // Without its last newline when the file ended without one, as Vixen wrote it then.
            let entry = if text[block.clone()].ends_with('\n') { entry } else { entry.trim_end_matches('\n') };
            format!("{}{entry}{}", &text[..block.start], &text[block.end..])
        }
        None if text.is_empty() => entry.to_string(),
        None if text.ends_with('\n') => format!("{text}\n{entry}"),
        None => format!("{text}\n\n{}", entry.trim_end_matches('\n')),
    };
    let mut expected = before;
    let entry_table = parse_toml(entry, file)?;
    if let Some(ours) = entry_table.get("mcp_servers").and_then(|servers| servers.get(SERVER_KEY)) {
        let servers = expected.entry("mcp_servers").or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let toml::Value::Table(servers) = servers {
            servers.insert(SERVER_KEY.into(), ours.clone());
        }
    }
    toml_same(&after, &expected, file)?;
    Ok(after)
}

/// The text without Vixen's table, and without the blank line Vixen put before it: the
/// opposite of `toml_with`. None when there's no table.
fn toml_without(text: &str, file: &str) -> Result<Option<String>, String> {
    let before = parse_toml(text, file)?;
    if before.get("mcp_servers").and_then(|servers| servers.get(SERVER_KEY)).is_none() {
        return Ok(None);
    }
    let block = toml_block(text).map_err(|()| toml_unclear(file))?.ok_or_else(|| toml_unclear(file))?;
    let mut prefix = text[..block.start].to_string();
    let suffix = &text[block.end..];
    let ended_with_newline = text[block.clone()].ends_with('\n');
    if suffix.is_empty() && !ended_with_newline && prefix.ends_with("\n\n") {
        prefix.truncate(prefix.len() - 2);
    } else if prefix.ends_with("\n\n") && (suffix.is_empty() || suffix.starts_with('\n')) {
        prefix.pop();
    }
    let after = format!("{prefix}{suffix}");
    let mut expected = before;
    let mut emptied = false;
    if let Some(toml::Value::Table(servers)) = expected.get_mut("mcp_servers") {
        servers.remove(SERVER_KEY);
        emptied = servers.is_empty();
    }
    // `[mcp_servers.vixen]` alone made `mcp_servers`; it goes with it.
    if emptied && !toml::from_str::<toml::Table>(&after).is_ok_and(|table| table.contains_key("mcp_servers")) {
        expected.remove("mcp_servers");
    }
    toml_same(&after, &expected, file)?;
    Ok(Some(after))
}

fn toml_unclear(file: &str) -> String {
    format!("Vixen left {file} alone because its mcp_servers.{SERVER_KEY} is written in a way Vixen can't change safely. Edit it by hand.")
}

fn toml_same(after: &str, expected: &toml::Table, file: &str) -> Result<(), String> {
    match toml::from_str::<toml::Table>(after) {
        Ok(table) if table == *expected => Ok(()),
        _ => Err(format!("Vixen couldn't change {file} without touching your other settings, so it left the file alone.")),
    }
}

#[cfg(test)]
mod tests;

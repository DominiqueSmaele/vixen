//! The skills an agent finds and reads itself, for agents on Vixen's tools or in Vixen's engine,
//! which have no skill tool of their own (`hub/skills.rs` offers them). They are the skills the
//! user runs by name, found in the same folders (see `commands.rs`).
//!
//! What must always hold:
//! - A skill that says the model may not run it is never listed, found or read, not even as a
//!   skill of the user's that the project has under the same name.
//! - What the model names only picks a skill from those found: it never becomes a path by itself.
//! - Nothing outside a skill's own folder is read, through `..`, an absolute path or a link.
//! - A file the project's rules never let the agent read isn't read as part of a skill either.
//! - Every answer, and the list in the agent's instructions, has a largest size.

use super::AgentManager;
use super::Runtime;
use super::commands::{Skill, description, front_matter, project_folders, skills_in, user_folders};
use crate::code_map::{Content, read_inside};
use crate::engine::rules::{Rules, Ruling};
use crate::engine::tools::resolve;
use serde_json::json;
use std::path::{Path, PathBuf};

/// The most bytes of a skill's text, or of a file beside it, in one answer.
const MAX_TEXT: usize = 24_000;
/// The most bytes a search lists.
const MAX_FOUND: usize = 20_000;
/// The most bytes of the list in an agent's instructions, which it pays for with every request.
const MAX_IN_PROMPT: usize = 5_000;
/// The most bytes of a skill's list of other files.
const MAX_FILE_LIST: usize = 4_000;
/// The most characters of a description in a search, and in an agent's instructions.
const MAX_DESCRIPTION: usize = 600;
const MAX_DESCRIPTION_IN_PROMPT: usize = 200;
/// The most entries looked at for a skill's other files, in case its folder is a whole project.
const MAX_LOOKED_AT: usize = 2_000;
/// Words of a query shorter than this, such as “to”, say nothing about a skill.
const SHORTEST_WORD: usize = 3;

/// A skill the model may use.
#[derive(Debug)]
struct Usable {
    name: String,
    description: String,
    /// The project's own, not the user's.
    of_project: bool,
    file: PathBuf,
    /// The folder that is its own; None for a custom command, a single file among others.
    folder: Option<PathBuf>,
    /// What it tells to do, without its settings.
    instructions: String,
}

/// The skills for one agent: where it works, and what it may never read there.
struct Shelf {
    workplace: PathBuf,
    user_folders: Vec<PathBuf>,
    rules: Rules,
}

impl Shelf {
    /// The skills the model may use, the project's first, each by name.
    fn usable(&self) -> Vec<Usable> {
        let own = project_folders(&self.workplace);
        let folders: Vec<PathBuf> = own.iter().chain(&self.user_folders).cloned().collect();
        let mut usable: Vec<Usable> = skills_in(&folders)
            .into_iter()
            .filter_map(|(name, skill)| {
                let of_project = own.iter().any(|folder| skill.file.starts_with(folder));
                self.for_model(name, skill, of_project)
            })
            .collect();
        // Stable, so each part keeps its order by name.
        usable.sort_by_key(|skill| !skill.of_project);
        usable
    }

    /// The skill as the model may use it; None when it may not.
    fn for_model(&self, name: String, skill: Skill, of_project: bool) -> Option<Usable> {
        // Read again, as what was found may be a link to any file on the Mac.
        let text = self.read_in(skill.file.parent()?, skill.file.file_name()?.to_str()?).ok()?;
        let (head, body) = front_matter(&text);
        if head.get("disable-model-invocation").is_some_and(|value| is_true(value)) {
            return None;
        }
        Some(Usable { description: description(&head, body), name, of_project, file: skill.file, folder: skill.folder, instructions: body.trim().to_string() })
    }

    /// Whether the project's rules never let the agent read `file`.
    fn never_read(&self, file: &Path) -> bool {
        matches!(self.rules.decide("Read", &json!({ "file_path": file }), &self.workplace), Some(Ruling::Deny(_)))
    }

    /// The text of file `path` of `folder`, which really is in it.
    fn read_in(&self, folder: &Path, path: &str) -> Result<String, String> {
        let missing = || format!("The skill's folder has no file {path} that can be read. Name one that skills_read lists, relative to that folder.");
        let root = std::fs::canonicalize(folder).map_err(|_| missing())?;
        let real = resolve(&root, path).map_err(|_| missing())?;
        let inside = real.strip_prefix(&root).ok().and_then(Path::to_str).ok_or_else(missing)?;
        // By either name: the folder may be a link, and the rules may name where it leads.
        if self.never_read(&folder.join(inside)) || self.never_read(&real) {
            return Err(format!("This project's rules in Vixen never let you read {path}."));
        }
        // Opened without following links, in case one was put there since.
        match read_inside(&root, &root, inside) {
            Content::Text(bytes) if bytes.contains(&0) => Err(format!("{path} is a binary file, so it can't be shown. It's at {}.", real.display())),
            Content::Text(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Content::TooBig => Err(format!("{path} is too big to show. It's at {}.", real.display())),
            Content::Unreadable => Err(missing()),
        }
    }

    /// The files in a skill's folder besides its instructions, by their path in it. Leaves out
    /// links and hidden files.
    fn other_files(&self, folder: &Path) -> Vec<String> {
        let (mut files, mut folders, mut looked_at) = (Vec::new(), vec![folder.to_path_buf()], 0);
        while let Some(inside) = folders.pop() {
            for entry in std::fs::read_dir(&inside).into_iter().flatten().flatten() {
                looked_at += 1;
                if looked_at > MAX_LOOKED_AT {
                    break;
                }
                let (path, name) = (entry.path(), entry.file_name());
                let Ok(kind) = entry.file_type() else { continue };
                if name.to_string_lossy().starts_with('.') || name == "node_modules" {
                    continue;
                }
                if kind.is_dir() {
                    folders.push(path);
                } else if kind.is_file() && !self.never_read(&path) {
                    files.extend(path.strip_prefix(folder).ok().and_then(Path::to_str).filter(|file| *file != "SKILL.md").map(str::to_string));
                }
            }
        }
        files.sort();
        files
    }

    fn search(&self, query: &str) -> String {
        let all = self.usable();
        if all.is_empty() {
            return "There are no skills for this project. Go on without one.".into();
        }
        let count = all.len();
        let found = matching(all, query);
        if found.is_empty() {
            return format!("No skill matches “{}”. Call skills_search without a query to see all {count}.", start_of(query, MAX_DESCRIPTION));
        }
        let (list, left_out) = joined(found.iter().map(|skill| skill.line(MAX_DESCRIPTION)), MAX_FOUND);
        let more = if left_out > 0 { format!("… and {left_out} more. Search with a query to narrow them down.\n") } else { String::new() };
        format!("Read one in full with skills_read, by its name:\n{list}{more}")
    }

    fn read(&self, name: &str, file: Option<&str>, offset: usize) -> Result<String, String> {
        // A model may write the name as the user types it.
        let bare = name.strip_prefix('/').unwrap_or(name);
        let skill = self
            .usable()
            .into_iter()
            .find(|skill| skill.name == bare)
            .ok_or_else(|| format!("There is no skill “{}” you can use. Find the right name with skills_search.", start_of(name, MAX_DESCRIPTION)))?;
        if let Some(file) = file {
            let folder = skill.folder.as_ref().ok_or_else(|| format!("“{bare}” is a single file, with no others beside it. Read it without file."))?;
            return page(&self.read_in(folder, file)?, offset);
        }
        let text = page(&skill.instructions, offset)?;
        if offset > 1 {
            return Ok(text);
        }
        let mut out = format!("The skill “{bare}”, {}, kept in {}.\n", skill.whose(), skill.folder.as_ref().unwrap_or(&skill.file).display());
        let files = skill.folder.as_ref().map(|folder| self.other_files(folder)).unwrap_or_default();
        if !files.is_empty() {
            let (list, left_out) = joined(files.iter().map(|file| format!("- {file}\n")), MAX_FILE_LIST);
            let more = if left_out > 0 { format!("… and {left_out} more.\n") } else { String::new() };
            out.push_str(&format!("Its other files, which skills_read shows when you pass one as file:\n{list}{more}"));
        }
        if skill.instructions.contains("$ARGUMENTS") {
            out.push_str("$ARGUMENTS in it stands for what the user asked for.\n");
        }
        Ok(format!("{out}\n<skill>\n{}\n</skill>", text.trim_end()))
    }

    /// The list for an agent's instructions; None without skills.
    fn prompt(&self) -> Option<String> {
        let all = self.usable();
        let (list, left_out) = joined(all.iter().map(|skill| format!("  {}", skill.line(MAX_DESCRIPTION_IN_PROMPT))), MAX_IN_PROMPT);
        let more = if left_out > 0 { format!("  … and {left_out} more, which skills_search finds.\n") } else { String::new() };
        (!all.is_empty()).then(|| format!("{list}{more}").trim_end().to_string())
    }
}

impl Usable {
    fn whose(&self) -> &'static str {
        if self.of_project { "the project's" } else { "the user's" }
    }

    /// The skill on a line of a list.
    fn line(&self, most: usize) -> String {
        let description = start_of(&self.description, most);
        format!("- {} ({}){}{description}\n", self.name, self.whose(), if description.is_empty() { "" } else { ": " })
    }
}

/// Whether a setting in a skill's file is on, as YAML writes it: in any case, and perhaps with
/// a comment after it.
fn is_true(value: &str) -> bool {
    value.split(" #").next().unwrap_or(value).trim().eq_ignore_ascii_case("true")
}

/// The start of `text`, with an ellipsis when that isn't all of it.
fn start_of(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_string(),
    }
}

/// As many whole `lines` as fit in `most` bytes, and how many were left out.
fn joined(lines: impl Iterator<Item = String>, most: usize) -> (String, usize) {
    let (mut text, mut left_out) = (String::new(), 0);
    for line in lines {
        if left_out > 0 || text.len() + line.len() > most {
            left_out += 1;
        } else {
            text.push_str(&line);
        }
    }
    (text, left_out)
}

/// The skills with a word of `query` in their name or description, those with the most words
/// first; all of them without a query.
fn matching(skills: Vec<Usable>, query: &str) -> Vec<Usable> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let telling: Vec<&str> = words.iter().copied().filter(|word| word.chars().count() >= SHORTEST_WORD).collect();
    let words = if telling.is_empty() { words } else { telling };
    if words.is_empty() {
        return skills;
    }
    let mut found: Vec<(usize, Usable)> = skills
        .into_iter()
        .map(|skill| {
            let text = format!("{} {}", skill.name, skill.description).to_lowercase();
            (words.iter().filter(|word| text.contains(**word)).count(), skill)
        })
        .filter(|(matches, _)| *matches > 0)
        .collect();
    found.sort_by_key(|(matches, _)| std::cmp::Reverse(*matches));
    found.into_iter().map(|(_, skill)| skill).collect()
}

/// The lines of `text` from line `offset`, counted from 1, as far as one answer goes.
fn page(text: &str, offset: usize) -> Result<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok("(empty)".into());
    }
    let start = offset.max(1) - 1;
    if start >= lines.len() {
        return Err(format!("It has {} lines, so there is nothing from line {offset}.", lines.len()));
    }
    let (mut out, mut next) = (String::new(), start);
    for line in &lines[start..] {
        // A single line longer than an answer is cut, or reading on would never get past it.
        let line = if line.len() > MAX_TEXT { start_of(line, MAX_TEXT / 4) } else { (*line).to_string() };
        if !out.is_empty() && out.len() + line.len() > MAX_TEXT {
            break;
        }
        out.push_str(&line);
        out.push('\n');
        next += 1;
    }
    if next < lines.len() {
        out.push_str(&format!("… {} more lines. Read on with offset {}.\n", lines.len() - next, next + 1));
    }
    Ok(out)
}

impl AgentManager {
    /// Whether agent `id` gets Vixen's skill tools: in Vixen's engine, and in Claude Code on
    /// Vixen's tools. Claude Code on its own tools, Codex and Gemini find skills themselves.
    pub fn has_skill_tools(&self, id: &str) -> bool {
        // What it runs on now, if it runs: the settings may have changed since it started.
        let running = self.running.lock().unwrap().get(id).map(|process| process.vixen.is_some() || process.pid == 0);
        running.unwrap_or_else(|| match self.runs_in(id) {
            Ok(Runtime::Engine) => true,
            Ok(Runtime::ClaudeCode) => self.options_of(id).vixen_tools,
            _ => false,
        })
    }

    fn shelf(&self, id: &str) -> Result<Shelf, String> {
        let (rules, workplace) = self.rules_for(id).ok_or("That agent no longer exists.")?;
        let user_folders = self.launch.get().map(|launch| user_folders(&launch.env)).unwrap_or_default();
        Ok(Shelf { workplace, user_folders, rules })
    }

    /// The skills agent `id` may use, as its instructions list them; None when there are none.
    pub fn skills_prompt(&self, id: &str) -> Option<String> {
        self.shelf(id).ok()?.prompt()
    }

    /// The skills agent `id` may use that fit `query`; all of them when it's empty.
    pub async fn search_skills(&self, id: &str, query: String) -> Result<String, String> {
        let shelf = self.shelf(id)?;
        tokio::task::spawn_blocking(move || shelf.search(&query)).await.map_err(|e| format!("Couldn't look for skills: {e}"))
    }

    /// Skill `name` in full for agent `id`, or `file` of its folder, from line `offset`.
    pub async fn read_skill(&self, id: &str, name: String, file: Option<String>, offset: usize) -> Result<String, String> {
        let shelf = self.shelf(id)?;
        tokio::task::spawn_blocking(move || shelf.read(&name, file.as_deref(), offset)).await.map_err(|e| format!("Couldn't read the skill: {e}"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project and a home folder with skills, removed when the test ends.
    struct Folders(PathBuf);

    impl Folders {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("vixen-shelf-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("project/.claude/skills")).unwrap();
            Self(root)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn link(&self, path: &str, target: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(self.0.join(target), path).unwrap();
        }

        fn shelf(&self, deny: &[&str]) -> Shelf {
            Shelf {
                workplace: self.0.join("project"),
                user_folders: user_folders(&[("HOME".into(), self.0.join("home").display().to_string())]),
                rules: Rules { allow: Vec::new(), deny: deny.iter().map(ToString::to_string).collect() },
            }
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(shelf: &Shelf) -> Vec<String> {
        shelf.usable().into_iter().map(|skill| skill.name).collect()
    }

    #[test]
    fn the_projects_skill_wins_and_comes_first() {
        let folders = Folders::new("wins");
        folders.write("project/.claude/skills/fix/SKILL.md", "---\ndescription: The project's way\n---\nRun the tests.");
        folders.write("home/.claude/skills/fix/SKILL.md", "---\ndescription: The user's way\n---\nGuess.");
        folders.write("home/.agents/skills/commit/SKILL.md", "---\ndescription: Write a commit\n---\nx");
        let shelf = folders.shelf(&[]);
        assert_eq!(shelf.search(""), "Read one in full with skills_read, by its name:\n- fix (the project's): The project's way\n- commit (the user's): Write a commit\n");
        assert_eq!(shelf.prompt().unwrap(), "  - fix (the project's): The project's way\n  - commit (the user's): Write a commit");
        let read = shelf.read("/fix", None, 1).unwrap();
        assert!(read.contains("<skill>\nRun the tests.\n</skill>") && !read.contains("description:") && !read.contains("Guess"), "{read}");
    }

    #[test]
    fn a_skill_for_the_user_alone_is_never_found_and_one_hidden_from_the_menu_is() {
        let folders = Folders::new("disabled");
        folders.write("project/.claude/skills/deploy/SKILL.md", "---\ndescription: Deploy it\ndisable-model-invocation: true\n---\nSecret steps.");
        folders.write("home/.claude/skills/deploy/SKILL.md", "---\ndescription: The user's deploy\n---\nx");
        folders.write("project/.claude/commands/release.md", "---\ndisable-model-invocation: True # only me\n---\nx");
        folders.write("project/.claude/skills/style/SKILL.md", "---\ndescription: House style\nuser-invocable: false\n---\nUse tabs.");
        let shelf = folders.shelf(&[]);
        assert_eq!(names(&shelf), ["style"], "nor does the user's skill stand in for the project's");
        assert!(shelf.read("style", None, 1).unwrap().contains("Use tabs."));
        for name in ["deploy", "release"] {
            assert!(shelf.read(name, None, 1).unwrap_err().contains("There is no skill"), "{name}");
            assert!(shelf.read(name, Some("SKILL.md"), 1).is_err(), "{name}");
        }
        assert!(shelf.search("deploy").starts_with("No skill matches “deploy”"));
    }

    #[test]
    fn names_that_are_no_skill_say_where_to_look() {
        let folders = Folders::new("unknown");
        assert!(folders.shelf(&[]).search("").starts_with("There are no skills"));
        assert_eq!(folders.shelf(&[]).prompt(), None);
        folders.write("project/.claude/skills/fix/SKILL.md", "x");
        folders.write("project/secret/SKILL.md", "hunter2");
        for name in ["nope", "", "../../secret", "fix/../../../secret", ".", "fix/SKILL.md", &folders.0.join("project/secret").display().to_string()] {
            let refused = folders.shelf(&[]).read(name, None, 1).unwrap_err();
            assert!(refused.contains("skills_search"), "{name}: {refused}");
        }
    }

    #[test]
    fn a_skills_other_files_are_listed_and_read_but_nothing_outside_its_folder() {
        let folders = Folders::new("files");
        folders.write("home/.claude/skills/fix/SKILL.md", "Fix $ARGUMENTS.");
        folders.write("home/.claude/skills/fix/scripts/run.sh", "echo hi\n");
        folders.write("home/.claude/skills/fix/.hidden", "x");
        folders.write("home/.claude/skills/fix/logo.png", "\u{0}png");
        folders.write("home/.claude/skills/fixed/notes.md", "hunter2");
        folders.write("home/secret.txt", "hunter2");
        folders.write("home/private/key.txt", "hunter2");
        folders.link("home/.claude/skills/fix/link.txt", "home/secret.txt");
        folders.link("home/.claude/skills/fix/linked", "home/private");
        folders.link("home/.claude/skills/fix/same.sh", "home/.claude/skills/fix/scripts/run.sh");
        let shelf = folders.shelf(&[]);

        let read = shelf.read("fix", None, 1).unwrap();
        assert!(read.contains("- logo.png\n- scripts/run.sh\n") && read.contains("$ARGUMENTS in it stands for"), "{read}");
        assert!(!read.contains("link") && !read.contains(".hidden") && !read.contains("- SKILL.md"), "{read}");
        let own = folders.0.join("home/.claude/skills/fix/scripts/run.sh").display().to_string();
        for file in ["scripts/run.sh", "./scripts/../scripts/run.sh", "same.sh", &own] {
            assert_eq!(shelf.read("fix", Some(file), 1).unwrap(), "echo hi\n", "{file}");
        }
        let absolute = folders.0.join("home/secret.txt").display().to_string();
        for file in ["../../../secret.txt", "scripts/../../fixed/notes.md", "../fixed/notes.md", &absolute, "link.txt", "linked/key.txt", "scripts", ".", "..", "nope.md"] {
            let refused = shelf.read("fix", Some(file), 1).unwrap_err();
            assert!(refused.contains("no file") && !refused.contains("hunter2"), "{file}: {refused}");
        }
        assert!(shelf.read("fix", Some("logo.png"), 1).unwrap_err().contains("binary"));
    }

    #[test]
    fn a_skill_that_is_a_link_to_another_file_is_left_out_and_a_linked_folder_works() {
        let folders = Folders::new("links");
        folders.write("home/secret.txt", "hunter2");
        folders.write("shared/tidy/SKILL.md", "---\ndescription: Tidy\n---\nTidy up.");
        folders.link("project/.claude/skills/leak/SKILL.md", "home/secret.txt");
        folders.link("project/.claude/commands/spill.md", "home/secret.txt");
        folders.link("project/.claude/skills/tidy", "shared/tidy");
        folders.write("project/.claude/skills/pipe/notes.md", "x");
        assert!(std::process::Command::new("mkfifo").arg(folders.0.join("project/.claude/skills/pipe/SKILL.md")).status().unwrap().success());
        let shelf = folders.shelf(&[]);
        assert_eq!(names(&shelf), ["tidy"], "and a pipe keeps nobody waiting");
        assert!(shelf.read("tidy", None, 1).unwrap().contains("Tidy up."));
        assert!(!shelf.search("").contains("hunter2"));
    }

    #[test]
    fn a_custom_command_has_no_other_files() {
        let folders = Folders::new("command");
        folders.write("project/.claude/commands/ship.md", "# Ship it\nPush.");
        folders.write("project/.claude/commands/mine.md", "---\ndisable-model-invocation: true\n---\nhunter2");
        let shelf = folders.shelf(&[]);
        let read = shelf.read("ship", None, 1).unwrap();
        assert!(read.contains("Push.") && !read.contains("mine.md"), "{read}");
        assert!(shelf.read("ship", Some("mine.md"), 1).unwrap_err().contains("single file"));
    }

    #[test]
    fn what_the_projects_rules_never_let_it_read_stays_unread() {
        let folders = Folders::new("rules");
        folders.write("project/.claude/skills/fix/SKILL.md", "Fix it.");
        folders.write("project/.claude/skills/fix/keys.txt", "hunter2");
        folders.write("project/.claude/skills/other/SKILL.md", "x");
        let shelf = folders.shelf(&["Read(.claude/skills/fix/keys.txt)", "Read(.claude/skills/other/**)"]);
        assert_eq!(names(&shelf), ["fix"]);
        assert!(!shelf.read("fix", None, 1).unwrap().contains("keys.txt"));
        assert!(shelf.read("fix", Some("keys.txt"), 1).unwrap_err().contains("rules"));
    }

    #[test]
    fn a_query_finds_the_skills_with_the_most_of_its_words() {
        let folders = Folders::new("query");
        folders.write("project/.claude/skills/saved-data/SKILL.md", "---\ndescription: Change data that is saved\n---\nx");
        folders.write("project/.claude/skills/commands/SKILL.md", "---\ndescription: Add a command, also one for data\n---\nx");
        folders.write("project/.claude/skills/style/SKILL.md", "---\ndescription: To be tidy\n---\nx");
        let found = |query: &str| matching(folders.shelf(&[]).usable(), query).into_iter().map(|skill| skill.name).collect::<Vec<_>>();
        assert_eq!(found("How to change SAVED data?"), ["saved-data", "commands"]);
        assert_eq!(found("?!").len(), 3, "no words is no query");
        assert!(found("kubernetes").is_empty());
    }

    #[test]
    fn long_skills_are_read_in_parts_and_long_lists_are_cut() {
        let folders = Folders::new("long");
        let text: String = (1..=3_000).map(|line| format!("Step {line}: do this\n")).collect();
        folders.write("project/.claude/skills/a-long/SKILL.md", &text);
        folders.write("project/.claude/skills/a-wide/SKILL.md", &format!("{}\nThe end.", "é".repeat(MAX_TEXT)));
        for number in 0..200 {
            folders.write(&format!("project/.claude/skills/skill-{number}/SKILL.md"), &format!("---\ndescription: {}\n---\nx", "word ".repeat(300)));
            folders.write(&format!("project/.claude/skills/a-long/{}-{number}.md", "name".repeat(20)), "x");
        }
        let shelf = folders.shelf(&[]);

        let (mut offset, mut read) = (1, String::new());
        loop {
            let part = shelf.read("a-long", None, offset).unwrap();
            assert!(part.len() < MAX_TEXT + MAX_FILE_LIST + 1_000, "{}", part.len());
            read.push_str(&part);
            let Some((_, next)) = part.split_once("Read on with offset ") else { break };
            offset = next.split('.').next().unwrap().parse().unwrap();
        }
        assert!((1..=3_000).all(|line| read.matches(&format!("Step {line}: ")).count() == 1), "every line once");
        assert!(shelf.read("a-long", None, 3_001).unwrap_err().contains("3000 lines"));
        let wide = shelf.read("a-wide", None, 1).unwrap();
        assert!(wide.len() < MAX_TEXT + 1_000 && wide.contains("The end."), "{}", wide.len());

        let prompt = shelf.prompt().unwrap();
        assert!(prompt.len() < MAX_IN_PROMPT + 100 && prompt.contains("more, which skills_search finds."), "{prompt}");
        let found = shelf.search("");
        assert!(found.len() < MAX_FOUND + 200 && found.contains("more. Search with a query"), "{}", found.len());
    }
}

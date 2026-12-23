//! What the code map saved: the files agents didn't read because a lookup told them enough.
//! An outline stands in for reading its file, a search for definitions for reading the files
//! they're in. Reading such a file after all takes the credit back, with Read or a shell
//! command that names it, and reading part of it takes back that part. Each credit is priced
//! as input to the agent's model when it's given, and taken back at that same price, so it
//! shows in dollars where Vixen knows what that model charges. It's saved with the agent, so
//! what a restart forgot can't be credited twice.
//!
//! A long file read whole may come back as its outline (see `crate::hub`), so such a read is
//! counted by its result: an outline saved what Read would have shown, and text was read.

use super::{AgentManager, Value};
use crate::code_map::lookup::OUTLINE_INSTEAD;
use crate::code_map::{Content, read_inside};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// About how many characters of code make a token: a cautious guess, as code runs denser.
const CHARS_PER_TOKEN: u64 = 4;

/// A file a lookup stood in for: the tokens credited for it, how long its lines are, and what
/// a token cost when it was credited.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Credit {
    tokens: u64,
    bytes_per_line: u64,
    #[serde(default)]
    per_token: f64,
}

/// One agent's savings.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Savings {
    #[serde(default)]
    credited: HashMap<String, Credit>,
    /// Files the agent read in full: they're in its context already, so a lookup saves nothing.
    #[serde(default)]
    read: HashSet<String>,
    /// Tokens saved since the last turn ended; negative when credited files were read after all.
    #[serde(default)]
    pending: i64,
    /// What those tokens cost, each at the price it was credited at.
    #[serde(default)]
    pending_usd: f64,
    /// Files being read whole, by the id of the call, until its result says what came back.
    #[serde(skip)]
    reading: HashMap<String, String>,
    /// Files Read answered with an outline this turn, and what that saves once the answer is in
    /// the agent's conversation. A subagent's never gets there, so it's never credited.
    #[serde(skip)]
    outlined: HashMap<String, Credit>,
}

fn signed(tokens: u64) -> i64 {
    i64::try_from(tokens).unwrap_or(i64::MAX)
}

#[expect(clippy::cast_precision_loss, reason = "token counts stay far below 2^52")]
fn priced(tokens: u64, per_token: f64) -> f64 {
    tokens as f64 * per_token
}

impl Savings {
    /// A lookup answered in `answer_chars` characters in place of reading `files`: each its path,
    /// size in bytes and number of lines, priced at `per_token` dollars a token where the model's
    /// input price is known. Files read or credited before save nothing.
    pub fn lookup(&mut self, files: &[(String, u64, u64)], answer_chars: usize, per_token: Option<f64>) {
        let per_token = per_token.filter(|price| price.is_finite()).unwrap_or(0.0);
        let new: Vec<&(String, u64, u64)> = files.iter().filter(|(path, ..)| !self.read.contains(path) && !self.credited.contains_key(path)).collect();
        let whole: u64 = new.iter().map(|(_, bytes, _)| bytes / CHARS_PER_TOKEN).sum();
        let answer = u64::try_from(answer_chars).unwrap_or(u64::MAX) / CHARS_PER_TOKEN;
        let gain = whole.saturating_sub(answer);
        if gain == 0 {
            return;
        }
        for (path, bytes, lines) in new {
            // The answer's own tokens come off each file's share.
            let tokens = (bytes / CHARS_PER_TOKEN).saturating_mul(gain) / whole;
            self.credited.insert(path.clone(), Credit { tokens, bytes_per_line: bytes / (*lines).max(1), per_token });
        }
        self.pending += signed(gain);
        self.pending_usd += priced(gain, per_token);
    }

    /// The agent read `path`: all of it, or `limit` lines. What it read of a credited file
    /// wasn't saved after all.
    pub fn read(&mut self, path: &str, limit: Option<u64>) {
        match limit {
            None => {
                if let Some(credit) = self.credited.remove(path) {
                    self.take_back(credit.tokens, credit.per_token);
                }
                self.read.insert(path.to_string());
            }
            Some(lines) => {
                if let Some(credit) = self.credited.get_mut(path) {
                    let taken = credit.tokens.min(lines.saturating_mul(credit.bytes_per_line) / CHARS_PER_TOKEN);
                    credit.tokens -= taken;
                    let per_token = credit.per_token;
                    self.take_back(taken, per_token);
                }
            }
        }
    }

    /// The agent started to read all of `path`, with the call `call`.
    pub fn starts_reading(&mut self, call: &str, path: &str) {
        self.reading.insert(call.to_string(), path.to_string());
    }

    /// Read answered with an outline of `answer_chars` characters in place of `shown_chars` of
    /// the file: its path, size in bytes and number of lines.
    pub fn outlined(&mut self, file: (String, u64, u64), shown_chars: usize, answer_chars: usize, per_token: Option<f64>) {
        let (path, bytes, lines) = file;
        let tokens = u64::try_from(shown_chars.saturating_sub(answer_chars)).unwrap_or(u64::MAX) / CHARS_PER_TOKEN;
        let per_token = per_token.filter(|price| price.is_finite()).unwrap_or(0.0);
        self.outlined.insert(path, Credit { tokens, bytes_per_line: bytes / lines.max(1), per_token });
    }

    /// The call `call` answered `output`: if it read a file whole, an outline is credited, and
    /// text counts as read. A read that failed showed nothing.
    pub fn answered(&mut self, call: &str, output: &str, is_error: bool) {
        let Some(path) = self.reading.remove(call) else { return };
        if is_error {
            return;
        }
        if !output.starts_with(OUTLINE_INSTEAD) {
            self.read(&path, None);
            return;
        }
        if let Some(credit) = self.outlined.remove(&path)
            && !self.read.contains(&path)
            && !self.credited.contains_key(&path)
        {
            self.pending += signed(credit.tokens);
            self.pending_usd += priced(credit.tokens, credit.per_token);
            self.credited.insert(path, credit);
        }
    }

    /// The agent ran a shell `command`. One that names a credited file may well have printed
    /// it, with cat or sed say, so to be safe that file counts as read.
    pub fn ran(&mut self, command: &str) {
        let named: Vec<String> = self.credited.keys().filter(|path| command.contains(path.as_str())).cloned().collect();
        for path in named {
            self.read(&path, None);
        }
    }

    fn take_back(&mut self, tokens: u64, per_token: f64) {
        self.pending -= signed(tokens);
        self.pending_usd -= priced(tokens, per_token);
    }

    /// What a fork that carries this agent's conversation starts with: the files read, and
    /// those a lookup stood in for, are in that conversation already, so a lookup of them saves
    /// the fork nothing. Their credit stays this agent's.
    pub fn carried(&self) -> Savings {
        Savings { read: self.read.iter().chain(self.credited.keys()).cloned().collect(), ..Savings::default() }
    }

    /// The tokens saved since the last time, and what they cost as input: not the turn's
    /// average price, which includes output and costs far more. A file whose read never said
    /// what came back counts as read, to be safe.
    pub fn settle(&mut self) -> (i64, f64) {
        for (_, path) in std::mem::take(&mut self.reading) {
            self.read(&path, None);
        }
        self.outlined.clear();
        (std::mem::take(&mut self.pending), std::mem::take(&mut self.pending_usd))
    }
}

/// A file's size and number of lines, if it's there. Read the way the code map reads it (`root`
/// is the folder's real path): never through a link, and nothing bigger than a lookup stands in for.
fn measure(folder: &Path, root: &Path, path: &str) -> Option<(String, u64, u64)> {
    let Content::Text(bytes) = read_inside(folder, root, path) else { return None };
    let lines = u64::try_from(String::from_utf8_lossy(&bytes).lines().count()).unwrap_or(u64::MAX).max(1);
    Some((path.to_string(), u64::try_from(bytes.len()).unwrap_or(u64::MAX), lines))
}

/// The path a tool was given, relative to the `folder` the agent works in.
fn relative_to(folder: &Path, path: &str) -> String {
    Path::new(path).strip_prefix(folder).map_or_else(|_| path.trim_start_matches("./").to_string(), |inside| inside.to_string_lossy().into_owned())
}

impl AgentManager {
    /// A code map lookup by agent `id` answered in `answer_chars` characters in place of reading `files`.
    pub fn credit_lookup(&self, id: &str, files: &[String], answer_chars: usize) {
        let Ok(folder) = self.workplace(id) else { return };
        let Ok(root) = folder.canonicalize() else { return };
        let measured: Vec<(String, u64, u64)> = files.iter().filter_map(|path| measure(&folder, &root, path)).collect();
        let _ = self.change(id, false, |saved| {
            let per_token = crate::engine::prices::input_per_token(&super::model_of(&saved.agent));
            saved.savings.lookup(&measured, answer_chars, per_token);
        });
    }

    /// Read answered agent `id`, or its subagent, with an outline of `answer_chars` characters
    /// in place of `shown_chars` of the file at `path`.
    pub fn note_outlined(&self, id: &str, path: &str, shown_chars: usize, answer_chars: usize) {
        let Ok(folder) = self.workplace(id) else { return };
        let Ok(root) = folder.canonicalize() else { return };
        let Some(file) = measure(&folder, &root, &relative_to(&folder, path)) else { return };
        let _ = self.change(id, false, |saved| {
            let per_token = crate::engine::prices::input_per_token(&super::model_of(&saved.agent));
            saved.savings.outlined(file, shown_chars, answer_chars, per_token);
        });
    }

    /// Agent `id`'s call `call` answered: a file read whole counts by what came back.
    pub(super) fn note_answer(&self, id: &str, call: &str, output: &str, is_error: bool) {
        let _ = self.change(id, false, |saved| saved.savings.answered(call, output, is_error));
    }

    /// Agent `id` used Read, or Bash, with the call `call`: what it read of a file a lookup
    /// stood in for wasn't saved.
    pub(super) fn note_read(&self, id: &str, call: &str, tool: &str, input: &Value) {
        if tool == "Bash" {
            let Some(command) = input["command"].as_str() else { return };
            let _ = self.change(id, false, |saved| saved.savings.ran(command));
            return;
        }
        let Some(path) = input["file_path"].as_str() else { return };
        let Ok(folder) = self.workplace(id) else { return };
        let relative = relative_to(&folder, path);
        let _ = self.change(id, false, |saved| match input["limit"].as_u64() {
            Some(lines) => saved.savings.read(&relative, Some(lines)),
            None => saved.savings.starts_reading(call, &relative),
        });
    }

    /// At a turn's end: what the code map saved agent `id` since the last, added to its own
    /// total for its chat. It's saved with the agent before it's counted, so a crash in between
    /// counts it less, never twice.
    pub(super) fn settle_savings(&self, id: &str, project_id: &str) {
        let Ok((saved, cost)) = self.change(id, false, |saved| {
            let settled = saved.savings.settle();
            if settled.0 != 0 {
                let total = &mut saved.agent.code_map_saved;
                total.tokens += settled.0;
                total.cost_usd += settled.1;
                self.persist(saved);
            }
            settled
        }) else {
            return;
        };
        if saved != 0 {
            self.record_saving(project_id, saved, cost);
            self.emit_agent(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, bytes: u64, lines: u64) -> (String, u64, u64) {
        (path.into(), bytes, lines)
    }

    #[test]
    fn a_lookup_saves_the_files_it_stands_in_for_less_its_own_answer() {
        let mut savings = Savings::default();
        savings.lookup(&[file("src/cart.rs", 40_000, 1000), file("src/money.rs", 8_000, 200)], 2_000, None);
        assert_eq!(savings.settle().0, 11_500, "12,000 tokens of files, 500 of answer");
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 400, None);
        assert_eq!(savings.settle().0, 0, "a file is only saved once");
        savings.lookup(&[file("tiny.rs", 100, 5)], 2_000, None);
        assert_eq!(savings.settle().0, 0, "an answer longer than the file saves nothing");
    }

    #[test]
    fn reading_a_file_after_all_takes_back_what_its_lookup_saved() {
        let mut savings = Savings::default();
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 0, None);
        savings.read("src/cart.rs", Some(50));
        assert_eq!(savings.settle().0, 10_000 - 500, "fifty lines of forty bytes read");
        savings.read("src/cart.rs", None);
        assert_eq!(savings.settle().0, -9_500, "the rest read too: nothing was saved");
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 0, None);
        assert_eq!(savings.settle().0, 0, "an outline of a file it has read saves nothing");
    }

    #[test]
    fn a_whole_read_answered_with_an_outline_saves_what_it_would_have_shown_until_the_text_is_read() {
        let mut savings = Savings::default();
        let outline = format!("{OUTLINE_INSTEAD} 1 fn a()");
        savings.starts_reading("r1", "src/cart.rs");
        savings.outlined(file("src/cart.rs", 400_000, 10_000), 30_000, 2_000, None);
        assert_eq!(savings.pending, 0, "nothing until the answer is in the conversation");
        savings.answered("r1", &outline, false);
        assert_eq!(savings.settle().0, 7_000, "what Read shows of a huge file, less the outline");
        savings.starts_reading("r2", "src/cart.rs");
        savings.outlined(file("src/cart.rs", 400_000, 10_000), 30_000, 2_000, None);
        savings.answered("r2", &outline, false);
        assert_eq!(savings.settle().0, 0, "a file is only saved once");
        savings.read("src/cart.rs", Some(100));
        assert_eq!(savings.settle().0, -1_000, "a hundred lines of forty bytes read");
        savings.starts_reading("r3", "src/cart.rs");
        savings.answered("r3", "     1\tfn a() {}", false);
        assert_eq!(savings.settle().0, -6_000, "its text came back after all");
    }

    #[test]
    fn a_read_that_failed_takes_nothing_back_and_one_that_never_answered_does() {
        let mut savings = Savings::default();
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 0, None);
        savings.settle();
        savings.starts_reading("r1", "src/cart.rs");
        savings.answered("r1", "The worktree is being set up.", true);
        assert_eq!(savings.settle().0, 0);
        savings.starts_reading("r2", "src/cart.rs");
        assert_eq!(savings.settle().0, -10_000);
    }

    #[test]
    fn a_fork_with_the_conversation_isnt_credited_again_for_files_already_in_it() {
        let mut source = Savings::default();
        source.lookup(&[file("src/cart.rs", 40_000, 1000)], 0, None);
        source.read("src/money.rs", None);
        source.settle();
        let mut fork = source.carried();
        fork.lookup(&[file("src/cart.rs", 40_000, 1000), file("src/money.rs", 8_000, 200)], 0, None);
        assert_eq!(fork.settle().0, 0, "both are in the conversation it carries");
        fork.read("src/cart.rs", None);
        assert_eq!(fork.settle().0, 0, "the source's credit isn't the fork's to take back");
        fork.lookup(&[file("src/new.rs", 4_000, 100)], 0, None);
        assert_eq!(fork.settle().0, 1_000, "a file new to it still counts");
    }

    #[test]
    fn what_was_saved_is_priced_as_input_to_the_model() {
        let mut savings = Savings::default();
        savings.lookup(&[file("a.rs", 40_000, 100)], 0, crate::engine::prices::input_per_token("claude-opus-5-5"));
        let (tokens, cost) = savings.settle();
        assert_eq!(tokens, 10_000);
        assert!((cost - 0.04).abs() < 1e-12, "ten thousand tokens at $4 a million: {cost}");
        assert_eq!(savings.settle(), (0, 0.0), "and only once");
        savings.lookup(&[file("b.rs", 400, 10)], 0, crate::engine::prices::input_per_token("some-other-model"));
        assert_eq!(savings.settle(), (100, 0.0), "a model whose price isn't known shows tokens only");
    }

    #[test]
    fn a_file_read_after_a_model_change_is_taken_back_at_the_price_it_was_credited_at() {
        let mut savings = Savings::default();
        savings.lookup(&[file("a.rs", 40_000, 100)], 0, Some(0.000_004));
        let (_, credited) = savings.settle();
        // The model changed to a cheaper one before the file was read after all.
        savings.read("a.rs", None);
        let (tokens, taken) = savings.settle();
        assert_eq!(tokens, -10_000);
        assert!((credited + taken).abs() < 1e-12, "credited {credited}, taken back {taken}: nothing saved in all");
    }

    #[test]
    fn a_shell_command_that_names_a_credited_file_takes_its_credit_back() {
        let mut savings = Savings::default();
        savings.lookup(&[file("src/cart.rs", 40_000, 1000), file("src/money.rs", 8_000, 200)], 0, None);
        savings.settle();
        savings.ran("sed -n '1,400p' /Users/me/shop/src/cart.rs");
        assert_eq!(savings.settle().0, -10_000, "cart.rs counts as read");
        savings.ran("cargo test");
        assert_eq!(savings.settle().0, 0, "a command naming no credited file takes nothing back");
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 0, None);
        assert_eq!(savings.settle().0, 0, "nor is it credited again");
    }

    #[test]
    fn only_the_folders_own_files_are_measured_never_a_link_a_pipe_or_a_huge_file() {
        let folder = std::env::temp_dir().join(format!("vixen-savings-measure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("project")).unwrap();
        let project = folder.join("project");
        std::fs::write(project.join("cart.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        std::fs::write(folder.join("secret.rs"), "x".repeat(1000)).unwrap();
        std::os::unix::fs::symlink(folder.join("secret.rs"), project.join("link.rs")).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(project.join("pipe.rs")).status().unwrap().success());
        std::fs::write(project.join("huge.rs"), "x".repeat(10 * 1024 * 1024)).unwrap();
        let root = project.canonicalize().unwrap();

        assert_eq!(measure(&project, &root, "cart.rs"), Some(file("cart.rs", 20, 2)));
        assert_eq!(measure(&project, &root, "link.rs"), None, "a link could point anywhere on the Mac");
        assert_eq!(measure(&project, &root, "pipe.rs"), None, "a pipe nobody writes to doesn't hang");
        assert_eq!(measure(&project, &root, "huge.rs"), None, "no lookup stands in for a file this big");
        assert_eq!(measure(&project, &root, "gone.rs"), None);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn savings_saved_with_an_agent_come_back_after_a_restart() {
        let mut savings = Savings::default();
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 0, Some(0.000_004));
        savings.read("src/money.rs", None);
        savings.settle();
        let mut back: Savings = serde_json::from_str(&serde_json::to_string(&savings).unwrap()).unwrap();
        back.lookup(&[file("src/money.rs", 8_000, 200), file("src/cart.rs", 40_000, 1000)], 0, None);
        assert_eq!(back.settle().0, 0, "neither a file read nor one credited before saves again");
        back.read("src/cart.rs", None);
        let (tokens, cost) = back.settle();
        assert_eq!(tokens, -10_000, "the credit from before the restart is still taken back");
        assert!((cost + 0.04).abs() < 1e-12, "at its price: {cost}");
    }
}

//! What the code map saved: code left out of an agent's conversation because a lookup told it
//! enough. An outline stands in for reading its file, a search for definitions for reading the
//! file the best one is in.
//!
//! It's counted as the agent's own tokens are: the whole conversation goes along with every
//! request, so code left out of it is saved once per request, the first at the price of new
//! input and the rest at that of cached input. The total only ever grows. Reading the file
//! after all, or printing it with a shell command, ends its saving, or that of the part read;
//! so does summarizing the conversation, which would have dropped the file's text too. As the
//! text is then paid for as new input after all, what its first request counted beyond the
//! cached price comes off the dollars saved next.
//!
//! A long file read whole may come back as its outline (see `crate::hub`), so such a read is
//! counted by its result: an outline saved what Read would have shown, and text was read. What
//! is being saved is kept with the agent, so a restart neither forgets nor repeats it.

use super::{AgentManager, Value};
use crate::code_map::lookup::OUTLINE_INSTEAD;
use crate::code_map::{Content, read_inside};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// About how many characters of code make a token: a cautious guess, as code runs denser.
const CHARS_PER_TOKEN: u64 = 4;
/// The most tokens one file counts for: what Read shows of a long one.
const MOST_PER_FILE: u64 = 30_000 / CHARS_PER_TOKEN;

/// A file a lookup stood in for: the tokens it leaves out of each request, how long its lines
/// are, and what a token of new input cost when it was credited.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Credit {
    tokens: u64,
    bytes_per_line: u64,
    #[serde(default)]
    per_token: f64,
    /// A request was counted for it already. One saved before requests were counted had its first.
    #[serde(default = "yes")]
    counted: bool,
    /// What each token's first request counted beyond the cached price.
    #[serde(default)]
    beyond_cached: f64,
}

fn yes() -> bool {
    true
}

/// One agent's savings.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Savings {
    #[serde(default)]
    credited: HashMap<String, Credit>,
    /// Files the agent read in full: they're in its context already, so a lookup saves nothing.
    #[serde(default)]
    read: HashSet<String>,
    /// Tokens saved since the last turn ended. Below zero only in what an older Vixen saved.
    #[serde(default)]
    pending: i64,
    /// What those tokens would have cost.
    #[serde(default)]
    pending_usd: f64,
    /// Dollars counted for text that was read later after all: they come off what's saved next.
    #[serde(default)]
    owed_usd: f64,
    /// Whether a request was counted since the last turn ended.
    #[serde(skip)]
    requested: bool,
    /// Files being read whole, by the id of the call, until its result says what came back.
    #[serde(skip)]
    reading: HashMap<String, String>,
    /// Credited files a running shell command names, by the id of the call, until its result
    /// says how much it can have printed of them.
    #[serde(skip)]
    printing: HashMap<String, Vec<String>>,
    /// Files Read answered with an outline this turn, and what that saves once the answer is in
    /// the agent's conversation. A subagent's never gets there, so it's never credited.
    #[serde(skip)]
    outlined: HashMap<String, Credit>,
}

fn signed(tokens: u64) -> i64 {
    i64::try_from(tokens).unwrap_or(i64::MAX)
}

fn characters(text: &str) -> u64 {
    u64::try_from(text.chars().count()).unwrap_or(u64::MAX)
}

/// What `tokens` cost at `per_token` dollars each.
#[expect(clippy::cast_precision_loss, reason = "token counts stay far below 2^52")]
fn priced(tokens: u64, per_token: f64) -> f64 {
    tokens as f64 * per_token
}

impl Credit {
    fn new(tokens: u64, bytes_per_line: u64, per_token: Option<f64>) -> Self {
        Self { tokens: tokens.min(MOST_PER_FILE), bytes_per_line, per_token: per_token.filter(|price| price.is_finite()).unwrap_or(0.0), counted: false, beyond_cached: 0.0 }
    }
}

impl Savings {
    /// A lookup answered in `answer_chars` characters in place of reading `files`: each its path,
    /// size in bytes and number of lines, priced at `per_token` dollars a token where the model's
    /// input price is known. Files read or credited before save nothing more.
    pub fn lookup(&mut self, files: &[(String, u64, u64)], answer_chars: usize, per_token: Option<f64>) {
        let shown = |bytes: u64| (bytes / CHARS_PER_TOKEN).min(MOST_PER_FILE);
        let new: Vec<&(String, u64, u64)> = files.iter().filter(|(path, ..)| !self.read.contains(path) && !self.credited.contains_key(path)).collect();
        let whole: u64 = new.iter().map(|(_, bytes, _)| shown(*bytes)).sum();
        let answer = u64::try_from(answer_chars).unwrap_or(u64::MAX) / CHARS_PER_TOKEN;
        let gain = whole.saturating_sub(answer);
        if gain == 0 {
            return;
        }
        for (path, bytes, lines) in new {
            // The answer's own tokens come off each file's share.
            let tokens = shown(*bytes).saturating_mul(gain) / whole;
            self.credited.insert(path.clone(), Credit::new(tokens, bytes / (*lines).max(1), per_token));
        }
    }

    /// A request went out with the whole conversation, and without the text of each credited
    /// file. `cached` is what a token of cached input costs the agent's model, where known.
    pub fn requested(&mut self, cached: Option<f64>) {
        self.requested = true;
        let cached = cached.filter(|price| price.is_finite()).unwrap_or(0.0);
        for credit in self.credited.values_mut() {
            let price = if credit.counted { cached } else { credit.per_token };
            if !credit.counted {
                credit.counted = true;
                credit.beyond_cached = (credit.per_token - cached).max(0.0);
            }
            self.pending = self.pending.max(0).saturating_add(signed(credit.tokens));
            self.pending_usd = self.pending_usd.max(0.0) + priced(credit.tokens, price);
        }
    }

    /// The agent read `path`: all of it, or `limit` lines. From now on what it read is in its
    /// conversation.
    pub fn read(&mut self, path: &str, limit: Option<u64>) {
        match limit {
            None => {
                self.shown(path, u64::MAX);
                self.read.insert(path.to_string());
            }
            Some(lines) => {
                let per_line = self.credited.get(path).map_or(0, |credit| credit.bytes_per_line);
                self.shown(path, lines.saturating_mul(per_line) / CHARS_PER_TOKEN);
            }
        }
    }

    /// `tokens` of `path` are in the conversation after all, so they're saved no longer.
    fn shown(&mut self, path: &str, tokens: u64) {
        let Some(credit) = self.credited.get_mut(path) else { return };
        let shown = credit.tokens.min(tokens);
        credit.tokens -= shown;
        self.owed_usd += priced(shown, credit.beyond_cached);
        if credit.tokens == 0 {
            // All of it was shown: a later lookup saves nothing.
            self.credited.remove(path);
            self.read.insert(path.to_string());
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
        self.outlined.insert(path, Credit::new(tokens, bytes / lines.max(1), per_token));
    }

    /// The agent runs a shell `command`, with the call `call`. One that names a credited file
    /// may print it, with cat or sed say.
    pub fn runs(&mut self, call: &str, command: &str) {
        let named: Vec<String> = self.credited.keys().filter(|path| command.contains(path.as_str())).cloned().collect();
        if !named.is_empty() {
            self.printing.insert(call.to_string(), named);
        }
    }

    /// The call `call` answered `output`, `cut` short or not. A file read whole is credited if an
    /// outline came back, and counts as read if text did; a read that failed showed nothing. A
    /// command printed no more of the files it names than its output holds.
    pub fn answered(&mut self, call: &str, output: &str, cut: bool, is_error: bool) {
        for path in self.printing.remove(call).unwrap_or_default() {
            // What was cut off could be the rest of the file.
            self.shown(&path, if cut { u64::MAX } else { characters(output) / CHARS_PER_TOKEN });
        }
        let Some(path) = self.reading.remove(call) else { return };
        if is_error {
            return;
        }
        if !output.starts_with(OUTLINE_INSTEAD) {
            self.read(&path, None);
            return;
        }
        if let Some(credit) = self.outlined.remove(&path)
            && credit.tokens > 0
            && !self.read.contains(&path)
        {
            self.credited.entry(path).or_insert(credit);
        }
    }

    /// The conversation started over, from a summary or empty: the text of files would be gone
    /// from it too, so nothing is being saved, and none of them is in it.
    pub fn start_over(&mut self) {
        self.credited.clear();
        self.read.clear();
    }

    /// What a fork that carries this agent's conversation starts with: the files read, and
    /// those a lookup stood in for, are in that conversation already, so a lookup of them saves
    /// the fork nothing. Their credit stays this agent's.
    pub fn carried(&self) -> Savings {
        Savings { read: self.read.iter().chain(self.credited.keys()).cloned().collect(), ..Savings::default() }
    }

    /// The tokens saved since the last time, and what they'd have cost: never less than nothing.
    /// A file whose read, or command, never said what came back counts as read, to be safe.
    /// `cached` prices the one request counted for a turn of an agent that doesn't say when it
    /// makes one; `made_any` tells it made any.
    pub fn settle(&mut self, made_any: bool, cached: Option<f64>) -> (i64, f64) {
        let unanswered: Vec<String> = std::mem::take(&mut self.reading).into_values().chain(std::mem::take(&mut self.printing).into_values().flatten()).collect();
        for path in unanswered {
            self.read(&path, None);
        }
        self.outlined.clear();
        if !std::mem::take(&mut self.requested) && made_any {
            self.requested(cached);
            self.requested = false;
        }
        let (tokens, dollars) = (std::mem::take(&mut self.pending).max(0), std::mem::take(&mut self.pending_usd).max(0.0));
        let paid_back = self.owed_usd.min(dollars);
        self.owed_usd -= paid_back;
        (tokens, dollars - paid_back)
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

    /// Agent `id`'s call `call` answered: what came back tells what it read.
    pub(super) fn note_answer(&self, id: &str, call: &str, output: &str, is_error: bool) {
        let cut = output.chars().count() > super::stream::MAX_OUTPUT_CHARS;
        let _ = self.change(id, false, |saved| saved.savings.answered(call, output, cut, is_error));
    }

    /// Agent `id` sent a request with its whole conversation.
    pub(super) fn note_request(&self, id: &str) {
        let _ = self.change(id, false, |saved| {
            let cached = crate::engine::prices::cached_per_token(&super::model_of(&saved.agent));
            saved.savings.requested(cached);
        });
    }

    /// Agent `id` used Read, or Bash, with the call `call`: what it shows of a file a lookup
    /// stood in for is saved no longer.
    pub(super) fn note_read(&self, id: &str, call: &str, tool: &str, input: &Value) {
        if tool == "Bash" {
            let Some(command) = input["command"].as_str() else { return };
            let _ = self.change(id, false, |saved| saved.savings.runs(call, command));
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

    /// Count what `Saved::settle_savings` settled for agent `id` toward its project's.
    pub(super) fn count_savings(&self, id: &str, project_id: &str, (tokens, cost_usd): (i64, f64)) {
        if tokens != 0 {
            self.record_saving(project_id, tokens, cost_usd);
            self.emit_agent(id);
        }
    }
}

impl super::Saved {
    /// At a turn's end: add what the code map saved since the last to the agent's own total for
    /// its chat. In the same step that ends the turn, so a lookup right after isn't counted for
    /// it, and saved before the project's total, so a crash in between counts it less, never
    /// twice. `requested`: the turn made at least one request, as far as Vixen can tell.
    pub(super) fn settle_savings(&mut self, requested: bool) -> (i64, f64) {
        let cached = crate::engine::prices::cached_per_token(&super::model_of(&self.agent));
        let (tokens, cost_usd) = self.savings.settle(requested, cached);
        let total = &mut self.agent.code_map_saved;
        total.tokens = total.tokens.max(0).saturating_add(tokens);
        total.cost_usd = total.cost_usd.max(0.0) + cost_usd;
        (tokens, cost_usd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, bytes: u64, lines: u64) -> (String, u64, u64) {
        (path.into(), bytes, lines)
    }

    const NEW: Option<f64> = Some(0.000_004);
    const CACHED: Option<f64> = Some(0.000_000_4);

    /// What a turn of `requests` requests saved, in tokens.
    fn turn(savings: &mut Savings, requests: usize) -> i64 {
        for _ in 0..requests {
            savings.requested(CACHED);
        }
        savings.settle(true, CACHED).0
    }

    fn saving(path: &str) -> Savings {
        let mut savings = Savings::default();
        savings.lookup(&[file(path, 20_000, 500)], 0, NEW);
        savings
    }

    #[test]
    fn a_lookup_saves_the_files_it_stands_in_for_less_its_own_answer() {
        let mut savings = Savings::default();
        savings.lookup(&[file("src/cart.rs", 20_000, 1000), file("src/money.rs", 8_000, 200)], 2_000, None);
        assert_eq!(turn(&mut savings, 1), 6_499, "7,000 tokens of files, 500 of answer, shared out in whole tokens");
        savings.lookup(&[file("src/cart.rs", 20_000, 1000)], 400, None);
        assert_eq!(turn(&mut savings, 1), 6_499, "a second lookup of a file adds nothing");
        let mut savings = Savings::default();
        savings.lookup(&[file("tiny.rs", 100, 5)], 2_000, None);
        assert_eq!(turn(&mut savings, 1), 0, "an answer longer than the file saves nothing");
        savings.lookup(&[file("huge.rs", 4_000_000, 90_000)], 0, None);
        assert_eq!(turn(&mut savings, 1), 7_500, "a huge file counts for what Read would have shown");
        assert_eq!(MOST_PER_FILE * CHARS_PER_TOKEN, u64::try_from(crate::engine::tools::MAX_OUTPUT).unwrap());
    }

    #[test]
    fn what_is_left_out_counts_with_every_request_over_all_turns() {
        let mut savings = saving("src/cart.rs");
        assert_eq!(turn(&mut savings, 3), 15_000);
        assert_eq!(turn(&mut savings, 2), 10_000, "a later turn's requests leave it out too");
        assert_eq!(savings.settle(false, CACHED), (0, 0.0), "a turn without a request saves nothing");
        assert_eq!(turn(&mut savings, 0), 5_000, "an agent that doesn't say when it makes requests made at least one");
    }

    #[test]
    fn reading_a_file_after_all_ends_its_saving_and_takes_nothing_back() {
        let mut savings = saving("src/cart.rs");
        assert_eq!(turn(&mut savings, 1), 5_000);
        savings.read("src/cart.rs", Some(50));
        assert_eq!(turn(&mut savings, 1), 4_500, "fifty lines of forty bytes are sent along now");
        savings.requested(CACHED);
        savings.read("src/cart.rs", None);
        assert_eq!(turn(&mut savings, 5), 4_500, "only the request before it was read");
        savings.lookup(&[file("src/cart.rs", 20_000, 500)], 0, NEW);
        assert_eq!(turn(&mut savings, 1), 0, "an outline of a file it has read saves nothing");
    }

    #[test]
    fn a_whole_read_answered_with_an_outline_saves_what_it_would_have_shown_until_the_text_is_read() {
        let mut savings = Savings::default();
        let outline = format!("{OUTLINE_INSTEAD} 1 fn a()");
        savings.starts_reading("r1", "src/cart.rs");
        savings.outlined(file("src/cart.rs", 400_000, 10_000), 30_000, 2_000, None);
        savings.requested(CACHED);
        assert_eq!(savings.pending, 0, "nothing until the answer is in the conversation");
        savings.answered("r1", &outline, false, false);
        assert_eq!(turn(&mut savings, 1), 7_000, "what Read shows of a huge file, less the outline");
        savings.starts_reading("r2", "src/cart.rs");
        savings.outlined(file("src/cart.rs", 400_000, 10_000), 30_000, 2_000, None);
        savings.answered("r2", &outline, false, false);
        assert_eq!(turn(&mut savings, 1), 7_000, "a second outline adds nothing");
        savings.starts_reading("r3", "src/cart.rs");
        savings.answered("r3", "     1\tfn a() {}", false, false);
        assert_eq!(turn(&mut savings, 1), 0, "its text came back after all");
    }

    #[test]
    fn a_read_that_failed_ends_nothing_and_one_that_never_answered_does() {
        let mut savings = saving("src/cart.rs");
        savings.starts_reading("r1", "src/cart.rs");
        savings.answered("r1", "The worktree is being set up.", false, true);
        assert_eq!(turn(&mut savings, 1), 5_000);
        savings.starts_reading("r2", "src/cart.rs");
        assert_eq!(turn(&mut savings, 0), 0);
    }

    #[test]
    fn a_shell_command_ends_the_saving_of_no_more_than_it_printed() {
        let mut savings = saving("src/cart.rs");
        savings.runs("b1", "sed -i '' s/a/b/ src/cart.rs");
        savings.answered("b1", "", false, false);
        assert_eq!(turn(&mut savings, 1), 5_000, "an edit prints nothing");
        savings.runs("b2", "wc -l src/cart.rs");
        savings.answered("b2", "     500 src/cart.rs", false, false);
        assert_eq!(turn(&mut savings, 1), 4_995);
        savings.runs("b3", "cargo test");
        savings.answered("b3", &"x".repeat(9_000), false, false);
        assert_eq!(turn(&mut savings, 1), 4_995, "a command that doesn't name the file didn't print it");
        savings.runs("b4", "sed -n '1,100p' /Users/me/shop/src/cart.rs");
        savings.answered("b4", &"x".repeat(4_000), false, false);
        assert_eq!(turn(&mut savings, 1), 3_995);
        savings.runs("b5", "cat src/cart.rs");
        savings.answered("b5", "the start of it", true, false);
        assert_eq!(turn(&mut savings, 1), 0, "output that was cut may have held all of it");
        let mut savings = saving("src/cart.rs");
        savings.runs("b6", "cat src/cart.rs");
        assert_eq!(turn(&mut savings, 0), 0, "nor is it known what one that never answered printed");
    }

    #[test]
    fn a_conversation_that_starts_over_saves_nothing_until_the_next_lookup() {
        let mut savings = saving("src/cart.rs");
        savings.read("src/money.rs", None);
        savings.requested(CACHED);
        savings.start_over();
        assert_eq!(turn(&mut savings, 2), 5_000, "what it saved before stays");
        savings.lookup(&[file("src/money.rs", 8_000, 200)], 0, NEW);
        assert_eq!(turn(&mut savings, 1), 2_000, "a file read before the summary is no longer in it");
    }

    #[test]
    fn a_fork_with_the_conversation_isnt_credited_again_for_files_already_in_it() {
        let mut source = saving("src/cart.rs");
        source.read("src/money.rs", None);
        turn(&mut source, 1);
        let mut fork = source.carried();
        fork.lookup(&[file("src/cart.rs", 20_000, 500), file("src/money.rs", 8_000, 200)], 0, None);
        assert_eq!(turn(&mut fork, 1), 0, "both are in the conversation it carries");
        fork.lookup(&[file("src/new.rs", 4_000, 100)], 0, None);
        assert_eq!(turn(&mut fork, 1), 1_000, "a file new to it still counts");
    }

    #[test]
    fn the_first_request_is_priced_as_new_input_and_the_rest_as_cached() {
        let mut savings = saving("a.rs");
        savings.requested(CACHED);
        savings.requested(CACHED);
        let (tokens, cost) = savings.settle(true, CACHED);
        assert_eq!(tokens, 10_000);
        assert!((cost - 0.022).abs() < 1e-12, "$0.02 and $0.002: {cost}");
        savings.lookup(&[file("b.rs", 400, 10)], 0, None);
        savings.read("a.rs", None);
        savings.requested(None);
        assert_eq!(savings.settle(true, None), (100, 0.0), "a model whose price isn't known shows tokens only");
    }

    #[test]
    fn dollars_counted_for_a_file_read_later_come_off_the_next_ones_never_the_total() {
        let mut savings = saving("a.rs");
        turn(&mut savings, 1);
        // The file is new input now after all: $0.018 was counted beyond the cached price.
        savings.read("a.rs", None);
        savings.lookup(&[file("b.rs", 12_000, 300)], 0, NEW);
        savings.requested(CACHED);
        let (tokens, cost) = savings.settle(true, CACHED);
        assert_eq!((tokens, cost), (3_000, 0.0), "$0.012 saved, all of it owed");
        savings.lookup(&[file("c.rs", 12_000, 300)], 0, NEW);
        savings.requested(CACHED);
        let (_, cost) = savings.settle(true, CACHED);
        assert!((cost - (0.012 + 0.0012 - 0.006)).abs() < 1e-12, "the last $0.006 owed: {cost}");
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
    fn savings_saved_with_an_agent_go_on_after_a_restart() {
        let mut savings = saving("src/cart.rs");
        savings.read("src/money.rs", None);
        turn(&mut savings, 1);
        let mut back: Savings = serde_json::from_str(&serde_json::to_string(&savings).unwrap()).unwrap();
        back.lookup(&[file("src/money.rs", 8_000, 200), file("src/cart.rs", 20_000, 500)], 0, None);
        back.requested(CACHED);
        let (tokens, cost) = back.settle(true, CACHED);
        assert_eq!(tokens, 5_000, "neither a file read nor one credited before is credited again");
        assert!((cost - 0.002).abs() < 1e-12, "its first request was before the restart: {cost}");
    }

    #[test]
    fn savings_an_older_vixen_saved_go_on_and_never_lower_the_total() {
        let old = r#"{"credited":{"a.rs":{"tokens":1000,"bytes_per_line":40,"per_token":0.000004}},"read":["b.rs"],"pending":-4895,"pending_usd":-0.02}"#;
        let mut savings: Savings = serde_json::from_str(old).unwrap();
        assert_eq!(savings.settle(false, CACHED), (0, 0.0));
        savings.requested(CACHED);
        let (tokens, cost) = savings.settle(true, CACHED);
        assert_eq!(tokens, 1_000);
        assert!((cost - 0.000_4).abs() < 1e-12, "its new input was counted by the older Vixen: {cost}");
    }
}

//! What the code map saved: the files agents didn't read because a lookup told them enough.
//! An outline stands in for reading its file, a search for definitions for reading the files
//! they're in. Reading such a file in full after all takes the credit back, and reading part
//! of it takes back that part. At each turn's end what was saved is priced as input to the
//! agent's model, so it shows in dollars where Vixen knows what that model charges.

use super::{AgentManager, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// About how many characters of code make a token: a cautious guess, as code runs denser.
const CHARS_PER_TOKEN: u64 = 4;

/// A file a lookup stood in for: the tokens credited for it, and how long its lines are.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Credit {
    tokens: u64,
    bytes_per_line: u64,
}

/// One agent's savings while Vixen runs.
#[derive(Debug, Default)]
pub struct Savings {
    credited: HashMap<String, Credit>,
    /// Files the agent read in full: they're in its context already, so a lookup saves nothing.
    read: HashSet<String>,
    /// Tokens saved since the last turn ended; negative when credited files were read after all.
    pending: i64,
}

fn signed(tokens: u64) -> i64 {
    i64::try_from(tokens).unwrap_or(i64::MAX)
}

impl Savings {
    /// A lookup answered in `answer_chars` characters in place of reading `files`: each its path,
    /// size in bytes and number of lines. Files read or credited before save nothing.
    pub fn lookup(&mut self, files: &[(String, u64, u64)], answer_chars: usize) {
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
            self.credited.insert(path.clone(), Credit { tokens, bytes_per_line: bytes / (*lines).max(1) });
        }
        self.pending += signed(gain);
    }

    /// The agent read `path`: all of it, or `limit` lines. What it read of a credited file
    /// wasn't saved after all.
    pub fn read(&mut self, path: &str, limit: Option<u64>) {
        match limit {
            None => {
                if let Some(credit) = self.credited.remove(path) {
                    self.pending -= signed(credit.tokens);
                }
                self.read.insert(path.to_string());
            }
            Some(lines) => {
                if let Some(credit) = self.credited.get_mut(path) {
                    let taken = credit.tokens.min(lines.saturating_mul(credit.bytes_per_line) / CHARS_PER_TOKEN);
                    credit.tokens -= taken;
                    self.pending -= signed(taken);
                }
            }
        }
    }

    /// The tokens saved since the last time, priced at `per_token` dollars each where the model's
    /// input price is known. Not the turn's average: that includes output, which costs far more.
    pub fn settle(&mut self, per_token: Option<f64>) -> (i64, f64) {
        let saved = std::mem::take(&mut self.pending);
        #[expect(clippy::cast_precision_loss, reason = "token counts stay far below 2^52")]
        let cost = per_token.filter(|price| price.is_finite()).map_or(0.0, |price| saved as f64 * price);
        (saved, cost)
    }
}

/// A file's size and number of lines, if it's there.
fn measure(folder: &Path, path: &str) -> Option<(String, u64, u64)> {
    let bytes = std::fs::read(folder.join(path)).ok()?;
    let lines = u64::try_from(String::from_utf8_lossy(&bytes).lines().count()).unwrap_or(u64::MAX).max(1);
    Some((path.to_string(), u64::try_from(bytes.len()).unwrap_or(u64::MAX), lines))
}

impl AgentManager {
    /// A code map lookup by agent `id` answered in `answer_chars` characters in place of reading `files`.
    pub fn credit_lookup(&self, id: &str, files: &[String], answer_chars: usize) {
        let Ok(folder) = self.workplace(id) else { return };
        let measured: Vec<(String, u64, u64)> = files.iter().filter_map(|path| measure(&folder, path)).collect();
        self.code_savings.lock().unwrap().entry(id.to_string()).or_default().lookup(&measured, answer_chars);
    }

    /// Agent `id` used Read: what it read of a file a lookup stood in for wasn't saved.
    pub(super) fn note_read(&self, id: &str, input: &Value) {
        let Some(path) = input["file_path"].as_str() else { return };
        let Ok(folder) = self.workplace(id) else { return };
        let relative = Path::new(path).strip_prefix(&folder).map_or_else(|_| path.trim_start_matches("./").to_string(), |inside| inside.to_string_lossy().into_owned());
        let limit = input["limit"].as_u64();
        self.code_savings.lock().unwrap().entry(id.to_string()).or_default().read(&relative, limit);
    }

    /// At a turn's end: what the code map saved agent `id` since the last, priced as input to
    /// `model`.
    pub(super) fn settle_savings(&self, id: &str, project_id: &str, model: &str) {
        let per_token = crate::engine::prices::input_per_token(model);
        let (saved, cost) = match self.code_savings.lock().unwrap().get_mut(id) {
            Some(savings) => savings.settle(per_token),
            None => return,
        };
        if saved != 0 {
            self.record_saving(project_id, saved, cost);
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
        savings.lookup(&[file("src/cart.rs", 40_000, 1000), file("src/money.rs", 8_000, 200)], 2_000);
        assert_eq!(savings.settle(None).0, 11_500, "12,000 tokens of files, 500 of answer");
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 400);
        assert_eq!(savings.settle(None).0, 0, "a file is only saved once");
        savings.lookup(&[file("tiny.rs", 100, 5)], 2_000);
        assert_eq!(savings.settle(None).0, 0, "an answer longer than the file saves nothing");
    }

    #[test]
    fn reading_a_file_after_all_takes_back_what_its_lookup_saved() {
        let mut savings = Savings::default();
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 0);
        savings.read("src/cart.rs", Some(50));
        assert_eq!(savings.settle(None).0, 10_000 - 500, "fifty lines of forty bytes read");
        savings.read("src/cart.rs", None);
        assert_eq!(savings.settle(None).0, -9_500, "the rest read too: nothing was saved");
        savings.lookup(&[file("src/cart.rs", 40_000, 1000)], 0);
        assert_eq!(savings.settle(None).0, 0, "an outline of a file it has read saves nothing");
    }

    #[test]
    fn what_was_saved_is_priced_as_input_to_the_model() {
        let mut savings = Savings::default();
        savings.lookup(&[file("a.rs", 40_000, 100)], 0);
        let (tokens, cost) = savings.settle(crate::engine::prices::input_per_token("claude-opus-5-5"));
        assert_eq!(tokens, 10_000);
        assert!((cost - 0.04).abs() < 1e-12, "ten thousand tokens at $4 a million: {cost}");
        assert_eq!(savings.settle(Some(0.000_004)), (0, 0.0), "and only once");
        savings.lookup(&[file("b.rs", 400, 10)], 0);
        assert_eq!(savings.settle(crate::engine::prices::input_per_token("some-other-model")), (100, 0.0), "a model whose price isn't known shows tokens only");
    }
}

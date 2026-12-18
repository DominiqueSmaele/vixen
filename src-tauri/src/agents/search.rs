//! Search inside conversations: the places in every task's conversation, open or archived,
//! where what was said, or a tool the agent used, mentions every word of a query.

use super::{AgentManager, Entry};
use serde::Serialize;

/// Places found at most, so typing stays quick.
const MOST: usize = 30;
/// Places found at most in one task, so one long conversation doesn't fill the list.
const MOST_PER_TASK: usize = 3;
/// Characters shown either side of the word found.
const RADIUS: usize = 40;
/// A query shorter than this finds too much to be useful.
const SHORTEST: usize = 2;

/// A place in a conversation that mentions the query.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ConversationHit {
    /// The task.
    pub id: String,
    /// The entry in its transcript.
    pub entry: usize,
    /// "user", "assistant", or the name of the tool the agent used.
    pub who: String,
    /// A short piece of it around the first word found, on one line.
    pub snippet: String,
}

impl AgentManager {
    /// The places in conversations that mention every word of `query`, newest task first.
    pub fn search_conversations(&self, query: &str) -> Vec<ConversationHit> {
        let words = words_of(query);
        if words.iter().map(|word| word.chars().count()).sum::<usize>() < SHORTEST {
            return Vec::new();
        }
        let agents = self.agents.lock().unwrap();
        let mut tasks: Vec<_> = agents
            .values()
            // An archived worker or reviewer comes back with its task; it can't be opened alone.
            .filter(|saved| !(saved.agent.archived.is_some() && saved.agent.parent_id.is_some()))
            .collect();
        tasks.sort_by_key(|saved| std::cmp::Reverse(saved.agent.created_at));
        let mut hits = Vec::new();
        for saved in tasks {
            let mut found = 0;
            for (index, entry) in saved.transcript.entries.iter().enumerate() {
                let Some((who, text)) = searchable(entry) else { continue };
                let Some(snippet) = snippet(text, &words) else { continue };
                hits.push(ConversationHit { id: saved.agent.id.clone(), entry: index, who, snippet });
                found += 1;
                if hits.len() >= MOST {
                    return hits;
                }
                if found >= MOST_PER_TASK {
                    break;
                }
            }
        }
        hits
    }
}

/// The query's words, lowercase.
fn words_of(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// Who said it and what to search: the user's messages, the agent's replies, and what each
/// tool was used on, such as the file it edited or the command it ran.
fn searchable(entry: &Entry) -> Option<(String, &str)> {
    match entry {
        Entry::User { text, .. } => Some(("user".into(), text)),
        Entry::Assistant { text, .. } => Some(("assistant".into(), text)),
        Entry::Tool { name, summary, .. } => Some((name.strip_prefix("mcp__vixen__").unwrap_or(name).to_string(), summary)),
        _ => None,
    }
}

/// A piece of `text` around the first of `words` in it, on one line, when it has all of them.
fn snippet(text: &str, words: &[String]) -> Option<String> {
    let lower = text.to_lowercase();
    if !words.iter().all(|word| lower.contains(word.as_str())) {
        return None;
    }
    // One line, each character lowercased on its own so the two line up character for character.
    let flat: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let folded: Vec<char> = flat.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let at = words
        .iter()
        .filter_map(|word| {
            let word: Vec<char> = word.chars().collect();
            folded.windows(word.len()).position(|window| window == word.as_slice()).map(|at| (at, word.len()))
        })
        .min();
    let (at, len) = at.unwrap_or((0, 0));
    let start = at.saturating_sub(RADIUS);
    let end = (at + len + RADIUS).min(flat.len());
    let piece: String = flat[start..end].iter().collect();
    Some(format!("{}{}{}", if start > 0 { "…" } else { "" }, piece.trim(), if end < flat.len() { "…" } else { "" }))
}

#[cfg(test)]
mod unit {
    use super::*;

    fn words(query: &str) -> Vec<String> {
        words_of(query)
    }

    #[test]
    fn a_snippet_needs_every_word_and_shows_the_first_on_one_line() {
        assert_eq!(snippet("I changed the Billing\nmigration", &words("billing migration")), Some("I changed the Billing migration".into()));
        assert_eq!(snippet("I changed the billing code", &words("billing migration")), None);
    }

    #[test]
    fn a_snippet_of_a_long_text_is_cut_around_the_word_found() {
        let text = format!("{} needle {}", "a".repeat(100), "b".repeat(100));
        let found = snippet(&text, &words("needle")).unwrap();
        assert!(found.starts_with('…') && found.ends_with('…'), "{found}");
        assert!(found.contains("needle"));
        assert!(found.chars().count() < 100, "{found}");
    }

    #[test]
    fn a_snippet_keeps_characters_that_change_length_when_lowercased_in_line() {
        // "İ" lowercases to two characters; the snippet must still be cut at the right place.
        let found = snippet("İİİ migration done", &words("migration")).unwrap();
        assert_eq!(found, "İİİ migration done");
    }
}

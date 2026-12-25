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
        // The newest task first. Each conversation's texts are copied out under a short lock
        // and searched after it, so agents writing meanwhile aren't held up by the search.
        let mut tasks: Vec<_> = {
            let agents = self.agents.lock().unwrap();
            // A worker or reviewer archived with its task comes back with it; it can't be opened alone.
            agents
                .values()
                // Nor can a side conversation, which opens over its task.
                .filter(|saved| saved.agent.side_of.is_none() && !super::archive::is_with_its_task(&agents, &saved.agent))
                .map(|saved| (saved.agent.created_at, saved.agent.id.clone()))
                .collect()
        };
        tasks.sort_by_key(|(created_at, _)| std::cmp::Reverse(*created_at));
        let mut hits = Vec::new();
        for (_, id) in tasks {
            let room = (MOST - hits.len()).min(MOST_PER_TASK);
            let texts = self.with_agent(&id, |saved| {
                saved.transcript.entries.iter().enumerate().filter_map(|(index, entry)| searchable(entry).map(|(who, text)| (index, who, text.to_string()))).collect::<Vec<_>>()
            });
            let found = texts
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(index, who, text)| Some(ConversationHit { id: id.clone(), entry: index, who, snippet: snippet(&text, &words)? }))
                .take(room);
            hits.extend(found);
            if hits.len() >= MOST {
                break;
            }
        }
        hits
    }
}

/// The query's words, lowercase.
fn words_of(query: &str) -> Vec<String> {
    query.split_whitespace().map(|word| word.chars().map(fold).collect()).collect()
}

/// A character lowercased on its own, so text and query line up character for character: "İ"
/// lowercases to two characters, which would shift where a word is found.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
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
    // One line, folded the same way as the query, so finding a word and showing it agree.
    let flat: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let folded: Vec<char> = flat.iter().copied().map(fold).collect();
    let lower: String = folded.iter().collect();
    if !words.iter().all(|word| lower.contains(word.as_str())) {
        return None;
    }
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
    fn a_query_with_characters_that_change_length_when_lowercased_shows_where_it_was_found() {
        let text = format!("{} then İstanbul shipping", "earlier words ".repeat(10));
        let found = snippet(&text, &words("İstanbul")).unwrap();
        assert!(found.contains("İstanbul"), "{found}");
        assert!(found.starts_with('…'), "cut around the word, not from the start: {found}");
    }

    #[test]
    fn a_snippet_keeps_characters_that_change_length_when_lowercased_in_line() {
        // "İ" lowercases to two characters; the snippet must still be cut at the right place.
        let found = snippet("İİİ migration done", &words("migration")).unwrap();
        assert_eq!(found, "İİİ migration done");
    }
}

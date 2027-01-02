//! Search inside conversations: the places in every task's conversation, open or archived,
//! where what was said, or a tool the agent used, mentions every word of a query. The user
//! searches all of them; an agent only the other tasks of its own project, and it can read on
//! around a place it found there.

use std::collections::HashMap;

use super::tickets::clip;
use super::{Agent, AgentManager, Entry, Saved};
use serde::Serialize;

/// Places found at most, so typing stays quick.
const MOST: usize = 30;
/// The same for an agent, which pays for each.
const MOST_FOR_AGENT: usize = 15;
/// Places found at most in one task, so one long conversation doesn't fill the list.
const MOST_PER_TASK: usize = 3;
/// Characters shown either side of the word found.
const RADIUS: usize = 40;
/// The same for an agent, which can't see the conversation beside it.
const AGENT_RADIUS: usize = 120;
/// How many entries an agent reads before the one it asks for, and how many after.
const AROUND: usize = 3;
/// How much of each of those it gets.
const AROUND_CHARS: usize = 1_000;
/// How much of the entry it asks for it gets at a time.
const ENTRY_CHARS: usize = 6_000;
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
        self.places(query, MOST, RADIUS, |_| true, |_| true)
    }

    /// What `search_conversations` finds for agent `id`, each with its task's title: only in other
    /// tasks of its own project. Searches agents did aren't found again.
    pub fn search_project(&self, id: &str, query: &str) -> Result<Vec<(String, ConversationHit)>, String> {
        let project = self.agent(id)?.project_id;
        let hits = self.places(query, MOST_FOR_AGENT, AGENT_RADIUS, |agent| agent.project_id == project && agent.id != id, |who| !who.starts_with("conversation_"));
        Ok(hits.into_iter().filter_map(|hit| Some((self.agent(&hit.id).ok()?.title, hit))).collect())
    }

    /// What was said around `entry` in the conversation of `task`, for agent `id` of the same
    /// project: a few entries either side, cut short, and that one from its character `start`.
    pub fn read_around(&self, id: &str, task: &str, entry: usize, start: usize) -> Result<Excerpt, String> {
        let project = self.agent(id)?.project_id;
        let agents = self.agents.lock().unwrap();
        // The same for a task of another project as for none: its id says nothing here.
        let saved = agents.get(task).filter(|saved| saved.agent.project_id == project && is_searched(&agents, &saved.agent));
        let saved = saved.ok_or_else(|| format!("There's no conversation {task} in this project. conversation_search gives the ids."))?;
        let said: Vec<(usize, String, &str)> =
            saved.transcript.entries.iter().enumerate().filter_map(|(index, entry)| searchable(entry).map(|(who, text)| (index, who, text))).collect();
        let at = said
            .iter()
            .position(|(index, ..)| *index == entry)
            .ok_or_else(|| format!("Nothing was said at entry {entry} of that conversation. conversation_search gives the entries."))?;
        let lines = said[at.saturating_sub(AROUND)..(at + AROUND + 1).min(said.len())]
            .iter()
            .map(|(index, who, text)| (*index, who.clone(), if *index == entry { page(text, start) } else { clip(text.trim(), AROUND_CHARS) }))
            .collect();
        Ok(Excerpt { title: saved.agent.title.clone(), lines })
    }

    /// The places that mention every word of `query` in the tasks `among` picks, `most` of them,
    /// with `radius` characters either side. `by` picks who said it.
    fn places(&self, query: &str, most: usize, radius: usize, among: impl Fn(&Agent) -> bool, by: impl Fn(&str) -> bool) -> Vec<ConversationHit> {
        let words = words_of(query);
        if words.iter().map(|word| word.chars().count()).sum::<usize>() < SHORTEST {
            return Vec::new();
        }
        // The newest task first. Each conversation's texts are copied out under a short lock
        // and searched after it, so agents writing meanwhile aren't held up by the search.
        let mut tasks: Vec<_> = {
            let agents = self.agents.lock().unwrap();
            agents.values().filter(|saved| is_searched(&agents, &saved.agent) && among(&saved.agent)).map(|saved| (saved.agent.created_at, saved.agent.id.clone())).collect()
        };
        tasks.sort_by_key(|(created_at, _)| std::cmp::Reverse(*created_at));
        let mut hits = Vec::new();
        for (_, id) in tasks {
            let room = (most - hits.len()).min(MOST_PER_TASK);
            let texts = self.with_agent(&id, |saved| {
                saved.transcript.entries.iter().enumerate().filter_map(|(index, entry)| searchable(entry).map(|(who, text)| (index, who, text.to_string()))).collect::<Vec<_>>()
            });
            let found = texts
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, who, _)| by(who))
                .filter_map(|(index, who, text)| Some(ConversationHit { id: id.clone(), entry: index, who, snippet: snippet(&text, &words, radius)? }))
                .take(room);
            hits.extend(found);
            if hits.len() >= most {
                break;
            }
        }
        hits
    }
}

/// Part of a conversation: the task's title, and the entries with who said each.
#[derive(Debug, Clone, PartialEq)]
pub struct Excerpt {
    pub title: String,
    pub lines: Vec<(usize, String, String)>,
}

/// Whether a conversation can be found. A worker or reviewer archived with its task comes back with
/// it, and can't be opened alone. Nor can a side conversation, which opens over its task.
fn is_searched(agents: &HashMap<String, Saved>, agent: &Agent) -> bool {
    agent.side_of.is_none() && !super::archive::is_with_its_task(agents, agent)
}

/// `ENTRY_CHARS` of `text` from character `start`, saying where it goes on.
fn page(text: &str, start: usize) -> String {
    let total = text.chars().count();
    let shown: String = text.chars().skip(start).take(ENTRY_CHARS).collect();
    let end = start.saturating_add(ENTRY_CHARS);
    if start >= total && total > 0 {
        format!("(It has only {total} characters.)")
    } else if end < total {
        format!("{shown}…\n({} more characters: read on with start {end}.)", total - end)
    } else {
        shown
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
fn snippet(text: &str, words: &[String], radius: usize) -> Option<String> {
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
    let start = at.saturating_sub(radius);
    let end = (at + len + radius).min(flat.len());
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
        assert_eq!(snippet("I changed the Billing\nmigration", &words("billing migration"), RADIUS), Some("I changed the Billing migration".into()));
        assert_eq!(snippet("I changed the billing code", &words("billing migration"), RADIUS), None);
    }

    #[test]
    fn a_snippet_of_a_long_text_is_cut_around_the_word_found() {
        let text = format!("{} needle {}", "a".repeat(100), "b".repeat(100));
        let found = snippet(&text, &words("needle"), RADIUS).unwrap();
        assert!(found.starts_with('…') && found.ends_with('…'), "{found}");
        assert!(found.contains("needle"));
        assert!(found.chars().count() < 100, "{found}");
    }

    #[test]
    fn a_query_with_characters_that_change_length_when_lowercased_shows_where_it_was_found() {
        let text = format!("{} then İstanbul shipping", "earlier words ".repeat(10));
        let found = snippet(&text, &words("İstanbul"), RADIUS).unwrap();
        assert!(found.contains("İstanbul"), "{found}");
        assert!(found.starts_with('…'), "cut around the word, not from the start: {found}");
    }

    #[test]
    fn a_snippet_keeps_characters_that_change_length_when_lowercased_in_line() {
        // "İ" lowercases to two characters; the snippet must still be cut at the right place.
        let found = snippet("İİİ migration done", &words("migration"), RADIUS).unwrap();
        assert_eq!(found, "İİİ migration done");
    }

    #[test]
    fn a_long_entry_is_read_a_page_at_a_time_and_says_where_it_goes_on() {
        let text = "é".repeat(ENTRY_CHARS + 5);
        assert!(page(&text, 0).ends_with("(5 more characters: read on with start 6000.)"));
        assert_eq!(page(&text, ENTRY_CHARS), "ééééé");
        assert!(page(&text, usize::MAX).contains("only 6005 characters"));
    }
}

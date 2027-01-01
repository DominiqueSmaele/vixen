//! Finds the code a question in plain words is about, without a model: every definition is
//! scored by how often the question's words are in its name, its comments, its code and its
//! file's path, rare words counting most (BM25). The best come back as code, the next as a list.

use super::languages::{Kind, Symbol};
use super::links::{Callables, in_tests, is_test_file};
use super::lookup::{self, Shown};
use super::{Content, IndexedFile, Snapshot, read_inside};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The most characters of code an answer shows, for all its definitions: about 3,000 tokens.
const MAX_CODE: usize = 12_000;
/// The most characters shown of one definition.
const MAX_DEFINITION: usize = 3_500;
/// The most definitions shown as code.
const MAX_SHOWN: usize = 6;
/// The most definitions listed after those.
const MAX_LISTED: usize = 14;
/// The most definitions of one file shown as code, so one long file doesn't fill the answer.
const MAX_PER_FILE: usize = 3;
/// The most calls listed for each.
const MAX_CALLS: usize = 6;
/// The longest a search reads files.
const TIME: Duration = Duration::from_secs(5);

/// How much a word in a definition's name counts, against once in its code.
const IN_NAME: f64 = 6.0;
/// How much a word in the file's path or in what it says it's for counts.
const IN_FILE: f64 = 1.5;
/// How much less a test counts: it's rarely what a question is about.
const TEST: f64 = 0.4;
/// BM25's own two: how soon more of the same word stops counting, and how much length does.
/// `search_quality` measures what a change here does; less for length favoured long functions.
const K1: f64 = 1.4;
const B: f64 = 0.75;

/// Words that say nothing about which code is meant.
const STOP: &[&str] = &[
    "a",
    "about",
    "after",
    "all",
    "an",
    "and",
    "any",
    "are",
    "as",
    "at",
    "be",
    "been",
    "before",
    "but",
    "by",
    "can",
    "code",
    "could",
    "did",
    "do",
    "does",
    "each",
    "every",
    "find",
    "for",
    "from",
    "get",
    "gets",
    "had",
    "has",
    "have",
    "how",
    "i",
    "if",
    "implemented",
    "in",
    "into",
    "is",
    "it",
    "its",
    "make",
    "makes",
    "me",
    "my",
    "no",
    "not",
    "of",
    "on",
    "once",
    "one",
    "only",
    "or",
    "our",
    "over",
    "should",
    "show",
    "so",
    "some",
    "such",
    "than",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "they",
    "this",
    "to",
    "up",
    "use",
    "used",
    "uses",
    "was",
    "we",
    "what",
    "when",
    "where",
    "which",
    "while",
    "who",
    "why",
    "will",
    "with",
    "without",
    "work",
    "works",
    "would",
    "you",
    "your",
];

/// A definition as a search weighs it.
struct Candidate<'a> {
    file: &'a IndexedFile,
    symbol: &'a Symbol,
    /// How often each of the question's words is in it, a name counting more.
    counts: Vec<f64>,
    words: f64,
}

/// The code `question` is about, in the folder or file `within` or anywhere. Reads the files,
/// so call it off the async runtime.
pub fn search(snapshot: &Snapshot, question: &str, within: &str) -> Result<String, String> {
    let terms = terms(question);
    if terms.is_empty() {
        return Err("Ask about the code in a few words, such as: how is a refund paid out?".into());
    }
    let within = lookup::clean(snapshot, within);
    let root = snapshot.folder.canonicalize().map_err(|e| format!("Couldn't read {}: {e}", snapshot.folder.display()))?;
    let deadline = Instant::now() + TIME;
    let (mut candidates, mut cut_short) = (Vec::new(), false);
    let wanted = |file: &&IndexedFile| !file.symbols.too_big && (within.is_empty() || file.path == within || file.path.starts_with(&format!("{within}/")));
    for file in snapshot.files.iter().filter(wanted) {
        if Instant::now() >= deadline {
            cut_short = true;
            break;
        }
        let Content::Text(bytes) = read_inside(&snapshot.folder, &root, &file.path) else { continue };
        weigh(file, &String::from_utf8_lossy(&bytes), &terms, &mut candidates);
    }
    let best = ranked(candidates, &terms);
    if best.is_empty() {
        return Ok("No definition in the mapped files has those words. Try other words for it, or Grep for text outside code.\n".into());
    }

    let callables = Callables::of(snapshot);
    let mut shown = Shown::with_room(MAX_CODE, MAX_DEFINITION);
    let (mut out, mut listed) = (String::new(), Vec::new());
    let (mut count, mut per_file): (usize, HashMap<&str, usize>) = (0, HashMap::new());
    for found in &best {
        let (path, symbol) = (found.file.path.as_str(), found.symbol);
        if shown.has(path, symbol) {
            continue;
        }
        let of_file = per_file.entry(path).or_default();
        if count == MAX_SHOWN || *of_file == MAX_PER_FILE || shown.is_full() {
            listed.push(found);
            if listed.len() == MAX_LISTED {
                break;
            }
            continue;
        }
        let Content::Text(bytes) = read_inside(&snapshot.folder, &root, path) else { continue };
        let source = String::from_utf8_lossy(&bytes);
        out.push_str(&lookup::code_of(path, &found.file.symbols, symbol, &source, &mut shown));
        out.push_str(&callables.describe(path, &found.file.symbols, symbol, &source, MAX_CALLS));
        out.push('\n');
        count += 1;
        *of_file += 1;
    }
    if !listed.is_empty() {
        out.push_str("Also likely; code_symbols gives their code, several at once:\n");
        for found in listed {
            out.push_str(&lookup::found_line(&found.file.path, &found.file.symbols, found.symbol));
        }
    }
    if cut_short {
        out.push_str("Not every file was searched in time. Give a path to search only a folder.\n");
    }
    Ok(out)
}

/// The words of a question that say what code it means, each once, as `stem` leaves them.
fn terms(question: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    each_word(question, |word| {
        // Not the `s` of `cart's` either.
        if !STOP.contains(&word) && (word.len() > 1 || !word.is_ascii()) {
            let term = stem(word).to_string();
            if !terms.contains(&term) {
                terms.push(term);
            }
        }
    });
    terms
}

/// Each word of `text` in lowercase, with names taken apart: `sendMail` and `send_mail` are
/// both `send` and `mail`.
fn each_word(text: &str, mut each: impl FnMut(&str)) {
    let mut word = String::new();
    let mut characters = text.chars().peekable();
    let mut upper_before = false;
    while let Some(character) = characters.next() {
        if !character.is_alphanumeric() {
            if !word.is_empty() {
                each(&word);
                word.clear();
            }
            upper_before = false;
            continue;
        }
        let upper = character.is_uppercase();
        // `sendMail` splits before M, and `HTTPServer` before S.
        if upper && !word.is_empty() && (!upper_before || characters.peek().is_some_and(|next| next.is_lowercase())) {
            each(&word);
            word.clear();
        }
        word.extend(character.to_lowercase());
        upper_before = upper;
    }
    if !word.is_empty() {
        each(&word);
    }
}

/// A word without the ending that sets `archives`, `archived` and `archiving` apart. It
/// doesn't need to be a word: both sides go through it.
fn stem(word: &str) -> &str {
    let without =
        ["ing", "ed", "es", "s", "e"].iter().find_map(|ending| word.strip_suffix(ending).filter(|rest| rest.chars().count() >= 3 && !(rest.ends_with('s') && *ending == "s")));
    let stem = without.unwrap_or(word);
    // `stopped` and `stop`.
    let mut last = stem.chars().rev();
    match (last.next(), last.next()) {
        (Some(one), Some(other)) if without.is_some() && one == other && stem.chars().count() > 3 && !matches!(one, 's' | 'l' | 'e') => &stem[..stem.len() - one.len_utf8()],
        _ => stem,
    }
}

/// Weigh each definition in a file. A line counts for the innermost definition it's in, and
/// the comments above one for that one.
fn weigh<'a>(file: &'a IndexedFile, source: &str, terms: &[String], candidates: &mut Vec<Candidate<'a>>) {
    let symbols = &file.symbols.symbols;
    let count = |text: &str, counts: &mut [f64], weight: f64| {
        let mut words = 0.0;
        each_word(text, |word| {
            words += 1.0;
            let word = stem(word);
            if let Some(at) = terms.iter().position(|term| term == word) {
                counts[at] += weight;
            }
        });
        words
    };
    let lines: Vec<&str> = source.lines().collect();
    let index = |line: u32| usize::try_from(line).unwrap_or(usize::MAX).saturating_sub(1).min(lines.len());
    // In the order they appear, outer ones first, so inner ones take their lines over.
    let mut owner: Vec<Option<usize>> = vec![None; lines.len()];
    for (at, symbol) in symbols.iter().enumerate().filter(|(_, symbol)| !matches!(symbol.kind, Kind::Impl | Kind::Module)) {
        let first = index(symbol.start);
        let above = lines[..first].iter().rev().take_while(|line| lookup::is_about_the_next(line)).count();
        for line in owner.iter_mut().take(index(symbol.end).saturating_add(1)).skip(first - above) {
            *line = Some(at);
        }
    }
    let mut found: HashMap<usize, (Vec<f64>, f64)> = HashMap::new();
    for (line, at) in lines.iter().zip(&owner) {
        let Some(at) = at else { continue };
        let (counts, words) = found.entry(*at).or_insert_with(|| (vec![0.0; terms.len()], 0.0));
        *words += count(line, counts, 1.0);
    }
    let mut of_file = vec![0.0; terms.len()];
    count(&file.path, &mut of_file, IN_FILE);
    count(file.symbols.about.as_deref().unwrap_or_default(), &mut of_file, IN_FILE);
    for (at, (mut counts, words)) in found {
        let symbol = &symbols[at];
        count(&symbol.name, &mut counts, IN_NAME);
        if let Some(around) = lookup::outer(&file.symbols, symbol).next() {
            count(&around.name, &mut counts, IN_FILE);
        }
        // A file about the question says little about a definition in it that isn't.
        if counts.iter().any(|count| *count > 0.0) {
            counts.iter_mut().zip(&of_file).for_each(|(count, more)| *count += more.min(IN_FILE));
        }
        candidates.push(Candidate { file, symbol, counts, words });
    }
}

/// The definitions the question can be about, best first.
fn ranked<'a>(candidates: Vec<Candidate<'a>>, terms: &[String]) -> Vec<Candidate<'a>> {
    #[expect(clippy::cast_precision_loss, reason = "a project has far fewer than 2^52 definitions")]
    let float = |count: usize| count as f64;
    let all = float(candidates.len()).max(1.0);
    let average = (candidates.iter().map(|one| one.words).sum::<f64>() / all).max(1.0);
    let rarity: Vec<f64> = (0..terms.len())
        .map(|at| {
            let with = float(candidates.iter().filter(|one| one.counts[at] > 0.0).count());
            (1.0 + (all - with + 0.5) / (with + 0.5)).ln()
        })
        .collect();
    let whole: f64 = rarity.iter().sum();
    let about_tests = terms.iter().any(|term| matches!(term.as_str(), "test" | "spec"));
    let mut scored: Vec<(f64, Candidate)> = candidates
        .into_iter()
        .filter_map(|one| {
            let (mut score, mut covered) = (0.0, 0.0);
            for (count, rare) in one.counts.iter().zip(&rarity).filter(|(count, _)| **count > 0.0) {
                score += rare * count * (K1 + 1.0) / (count + K1 * (1.0 - B + B * one.words / average));
                covered += rare;
            }
            // Many of the question's words beat a lot of one.
            score *= 0.3 + 0.7 * covered / whole.max(f64::MIN_POSITIVE);
            let test = is_test_file(&one.file.path) || in_tests(&one.file.symbols, one.symbol);
            (score > 0.0).then_some((if test && !about_tests { score * TEST } else { score }, one))
        })
        .collect();
    scored.sort_by(|(a, one), (b, other)| b.total_cmp(a).then_with(|| (&one.file.path, one.symbol.start).cmp(&(&other.file.path, other.symbol.start))));
    scored.into_iter().map(|(_, one)| one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        let mut words = Vec::new();
        each_word(text, |word| words.push(word.to_string()));
        words
    }

    #[test]
    fn names_are_taken_apart_into_words() {
        assert_eq!(words("sendMail(send_mail, HTTPServer) MAX_ITEMS v2"), ["send", "mail", "send", "mail", "http", "server", "max", "items", "v2"]);
        assert_eq!(words("één Straße"), ["één", "straße"]);
    }

    #[test]
    fn forms_of_a_word_are_the_same_term() {
        for forms in [["archive", "archives", "archived", "archiving"], ["stop", "stops", "stopped", "stopping"], ["request", "requests", "requested", "requesting"]] {
            assert!(forms.iter().all(|form| stem(form) == stem(forms[0])), "{forms:?}");
        }
        assert_eq!(stem("class"), "class");
        assert_eq!(stem("été"), "été");
    }

    #[test]
    fn a_question_leaves_out_the_words_that_say_nothing() {
        assert_eq!(terms("How does the cart get its total, and the cart's totals?"), ["cart", "total"]);
        assert!(terms("how does it do that?").is_empty());
    }
}

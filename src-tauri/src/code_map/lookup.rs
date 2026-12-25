//! The answers to agents' lookups in the code map, written for a model to read: short, with
//! paths and line numbers to go on with, and a hint at what to ask next when an answer is cut.

use super::imports::Files;
use super::languages::{self, FileSymbols, Kind, LANGS, Symbol};
use super::links::{self, Callables, Uses};
use super::{Content, IndexedFile, Snapshot};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

/// The most folders a map lists before it asks to narrow down.
const MAP_FOLDERS: usize = 80;
/// The most files a map lists.
const MAP_FILES: usize = 80;
/// How deep a map shows the folders under the one asked about.
const MAP_DEPTH: usize = 2;
/// The most names a map shows for one file.
const NAMES_PER_FILE: usize = 10;
/// The most definitions an outline shows.
const MAX_OUTLINE: usize = 300;
/// The most definitions a search shows.
const MAX_FOUND: usize = 40;
/// The most names one search looks for.
const MAX_NAMES: usize = 10;
/// The most characters of code one search answers with, for all its names: about 4,000 tokens.
const MAX_CODE: usize = 16_000;
/// The most characters of code shown of one definition.
const MAX_DEFINITION: usize = 8_000;
/// More definitions of one name than this are listed instead of shown: `new` says too little.
const MAX_SHOWN: usize = 3;
/// The most definitions listed that are only named alike, next to one that is shown.
const MAX_ALIKE: usize = 5;
/// The same for each of several names: they were asked for by name, so those are what counts.
const FEW_ALIKE: usize = 2;
/// The most places an answer says use, test or are called by one definition.
const MAX_PLACES: usize = 8;
/// The same when it shows more than a few definitions.
const FEW_PLACES: usize = 3;
/// The longest an answer looks for what uses its definitions.
const USES_TIME: Duration = Duration::from_secs(2);
/// The most files too big for the map that an answer names.
const MAX_TOO_BIG: usize = 3;
/// The most lines of comments and attributes shown above a definition.
const MAX_ABOVE: usize = 30;
/// The longest line of code shown whole.
const MAX_LINE: usize = 500;
/// The most uses `references` shows.
const MAX_REFERENCES: usize = 80;
/// The longest line of code `references` quotes.
const MAX_QUOTE: usize = 140;
/// The most files `related` lists as importing a file.
const MAX_IMPORTERS: usize = 60;
/// How an answer to Read starts when it is the file's outline instead of its text. Read's text
/// starts with a line number, so no file can pass for one.
pub const OUTLINE_INSTEAD: &str = "This file is long, so here is its outline from the code map instead of its text.";
/// The files that say what their folder is for.
const FOLDER_ENTRIES: &[&str] = &["mod.rs", "lib.rs", "main.rs", "index.ts", "index.tsx", "index.js", "__init__.py", "doc.go"];

/// The map of a folder: its folders and files, with what each is for and what it defines.
/// For a file, its outline.
pub fn map(snapshot: &Snapshot, path: &str) -> Result<String, String> {
    let path = clean(snapshot, path);
    if find(snapshot, &path).is_some() {
        return outline(snapshot, &path);
    }
    let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
    let inside: Vec<&IndexedFile> = snapshot.files.iter().filter(|file| file.path.starts_with(&prefix)).collect();
    if inside.is_empty() {
        return Err(nothing_at(snapshot, &path));
    }
    let title = if path.is_empty() { "The project".to_string() } else { prefix.clone() };
    let mut out = format!("{title}: {} ({})\n", files(inside.len()), languages(&inside));
    if path.is_empty() && snapshot.left_out > 0 {
        out.push_str(&format!("The project has more files than the code map holds, so it leaves out the last {} in path order.\n", files(snapshot.left_out)));
    }
    if path.is_empty() && snapshot.fresh > 0 {
        out.push_str(&format!("Vixen read {} just now; later lookups only read what changes.\n", files(snapshot.fresh)));
    }

    // Folders below this one, a few levels deep, each with its file count and what it's for.
    let mut folders: BTreeMap<Vec<&str>, usize> = BTreeMap::new();
    for file in &inside {
        let parts: Vec<&str> = file.path[prefix.len()..].split('/').collect();
        for depth in 1..=MAP_DEPTH.min(parts.len() - 1) {
            *folders.entry(parts[..depth].to_vec()).or_default() += 1;
        }
    }
    if !folders.is_empty() {
        out.push_str("\nFolders:\n");
        for (parts, count) in folders.iter().take(MAP_FOLDERS) {
            let folder = format!("{prefix}{}", parts.join("/"));
            let about = FOLDER_ENTRIES.iter().find_map(|entry| find(snapshot, &format!("{folder}/{entry}")).and_then(|file| file.symbols.about.clone()));
            let indent = "  ".repeat(parts.len() - 1);
            out.push_str(&format!("{indent}{}/ ({}){}\n", parts.last().copied().unwrap_or_default(), files(*count), about.map(|about| format!(": {about}")).unwrap_or_default()));
        }
        if folders.len() > MAP_FOLDERS {
            out.push_str(&format!("… and {} more folders. Call code_map with one of them.\n", folders.len() - MAP_FOLDERS));
        }
    }

    let here: Vec<&&IndexedFile> = inside.iter().filter(|file| !file.path[prefix.len()..].contains('/')).collect();
    if !here.is_empty() {
        out.push_str("\nFiles:\n");
        for file in here.iter().take(MAP_FILES) {
            let name = &file.path[prefix.len()..];
            let own = own_definitions(&file.symbols);
            // A file of one class, as PHP and Java have them, is that class: one line says it all.
            if let ([only], None) = (own.as_slice(), &file.symbols.about)
                && !file.symbols.symbols.iter().any(|symbol| symbol.kind == Kind::Test)
            {
                out.push_str(&format!("{name}: {} {}{}\n", only.kind.name(), only.name, doc(only)));
                continue;
            }
            let about = file.symbols.about.as_ref().map(|about| format!(": {about}")).unwrap_or_default();
            let names = names(&own, file.symbols.symbols.iter().filter(|symbol| symbol.kind == Kind::Test).count());
            out.push_str(&format!("{name}{about}{}\n", if names.is_empty() { String::new() } else { format!("\n  {names}") }));
        }
        if here.len() > MAP_FILES {
            out.push_str(&format!("… and {} more files.\n", here.len() - MAP_FILES));
        }
    }
    out.push_str("\nUse code_outline on a file to see each definition with its lines.");
    Ok(out)
}

/// A file's definitions, nested, each with its lines, how it's declared and its doc's first line.
pub fn outline(snapshot: &Snapshot, path: &str) -> Result<String, String> {
    let path = clean(snapshot, path);
    let Some(file) = find(snapshot, &path) else {
        if snapshot.files.iter().any(|file| file.path.starts_with(&format!("{path}/"))) {
            return map(snapshot, &path);
        }
        return Err(nothing_at(snapshot, &path));
    };
    let symbols = &file.symbols;
    let mut out = format!("{path} ({}, {} lines)", symbols.lang.name(), symbols.lines);
    if let Some(about) = &symbols.about {
        out.push_str(&format!(": {about}"));
    }
    out.push('\n');
    if symbols.symbols.is_empty() {
        out.push_str(if symbols.too_big {
            "The code map leaves out files this big. Read the part you need.\n"
        } else if symbols.lines == 0 {
            "It's empty.\n"
        } else {
            "It defines nothing the code map recognizes. Read it instead.\n"
        });
        return Ok(out);
    }
    let shown: Vec<&Symbol> = symbols.symbols.iter().filter(|symbol| !outer(symbols, symbol).any(is_tests)).collect();
    for symbol in shown.iter().take(MAX_OUTLINE) {
        let indent = "  ".repeat(outer(symbols, symbol).count());
        let left_out = if is_tests(symbol) { symbols.symbols.iter().filter(|inner| outer(symbols, inner).any(|around| std::ptr::eq(around, *symbol))).count() } else { 0 };
        let left_out = if left_out > 0 { format!(" ({left_out} definitions, not listed)") } else { String::new() };
        out.push_str(&format!("{indent}{} {}{left_out}{}\n", lines(symbol), symbol.signature, doc(symbol)));
    }
    if shown.len() > MAX_OUTLINE {
        out.push_str(&format!("… and {} more. Find one with code_symbols.\n", shown.len() - MAX_OUTLINE));
    }
    Ok(out)
}

/// The outline of the code file at `path`; None where the map knows no definitions in it.
pub fn outline_of_code(snapshot: &Snapshot, path: &str) -> Option<String> {
    let path = clean(snapshot, path);
    find(snapshot, &path).filter(|file| !file.symbols.symbols.is_empty())?;
    outline(snapshot, &path).ok()
}

/// Where definitions named like `query` are, best matches first. `Type::method` (or
/// `Type.method`) looks for `method` inside `Type`.
pub fn symbols(snapshot: &Snapshot, query: &str, kind: Option<Kind>) -> Result<String, String> {
    let query = query.trim();
    let found = matches(snapshot, query, kind)?;
    if found.is_empty() {
        return Ok(format!("Nothing named like “{query}” is defined in the mapped files. Grep finds it in other files and in text.{}", too_big(snapshot)));
    }
    let mut out = String::new();
    for (_, path, symbols, symbol) in found.iter().take(MAX_FOUND) {
        out.push_str(&found_line(path, symbols, symbol));
    }
    if found.len() > MAX_FOUND {
        out.push_str(&format!("… and {} more. Give more of the name, or a kind.\n", found.len() - MAX_FOUND));
    }
    Ok(out)
}

/// Which files the map leaves out for their size, for an answer that found nothing: what was asked
/// for may be in one of them. Nothing when there are none.
fn too_big(snapshot: &Snapshot) -> String {
    let left_out: Vec<&str> = snapshot.files.iter().filter(|file| file.symbols.too_big).map(|file| file.path.as_str()).collect();
    if left_out.is_empty() {
        return String::new();
    }
    let more = if left_out.len() > MAX_TOO_BIG { format!(" and {} more", left_out.len() - MAX_TOO_BIG) } else { String::new() };
    format!(" It may be in a file too big for the code map: {}{more}.", left_out[..left_out.len().min(MAX_TOO_BIG)].join(", "))
}

/// A definition in a list: where it is, how it's declared and what it's for.
pub(super) fn found_line(path: &str, symbols: &FileSymbols, symbol: &Symbol) -> String {
    format!("{path}:{} {}{}{}\n", lines(symbol), symbol.signature, inside(symbols, symbol), doc(symbol))
}

/// The definition one is right inside of, as ` (in impl Cart)`; nothing for one at a file's top.
fn inside(symbols: &FileSymbols, symbol: &Symbol) -> String {
    outer(symbols, symbol).next().map(|parent| format!(" (in {} {})", parent.kind.name(), parent.name)).unwrap_or_default()
}

/// The names a search asks for: one, or several between commas. A test's title may have commas
/// of its own.
fn names_asked<'q>(snapshot: &Snapshot, query: &'q str) -> Vec<&'q str> {
    let whole = query.trim().to_lowercase();
    let is_title = |symbol: &Symbol| symbol.kind == Kind::Test && symbol.name.to_lowercase().contains(&whole);
    if whole.contains(',') && snapshot.files.iter().flat_map(|file| &file.symbols.symbols).any(is_title) {
        return vec![query.trim()];
    }
    query.split(',').map(str::trim).filter(|name| !name.is_empty()).collect()
}

/// The code of the definitions called what `query` asks for, one name or several between
/// commas, each line numbered as Read does, with what uses, tests and is called by each. Where
/// a name says too little, or its definitions are too long, they're listed as `symbols` does.
/// Reads the files, so call it off the async runtime.
pub fn definitions(snapshot: &Snapshot, query: &str, kind: Option<Kind>) -> Result<String, String> {
    let asked = names_asked(snapshot, query);
    let picked = match asked.as_slice() {
        [] | [_] => vec![Ok(Picked::of(snapshot, asked.first().copied().unwrap_or_default(), kind)?)],
        // One name that can't be looked up doesn't cost the answer to the others.
        several => several.iter().take(MAX_NAMES).map(|name| Picked::of(snapshot, name, kind).map_err(|error| format!("{name}: {error}\n"))).collect(),
    };
    let root = snapshot.folder.canonicalize().map_err(|e| format!("Couldn't read {}: {e}", snapshot.folder.display()))?;
    let shown: Vec<&Match> = picked.iter().flatten().flat_map(|one| &one.shown).collect();
    // Nothing uses a test.
    let names: HashSet<&str> = shown.iter().filter(|(.., symbol)| symbol.kind != Kind::Test).map(|(.., symbol)| symbol.name.as_str()).collect();
    let texts = texts(snapshot, &root, &shown);
    // Each gets as much room as the others, and what a short one leaves over goes to the long.
    let per_definition = fair_share(sizes(&shown, &texts), MAX_CODE).min(MAX_DEFINITION);
    let mut answer = Answer {
        snapshot,
        uses: Uses::of(snapshot, &root, &names, Instant::now() + USES_TIME),
        texts,
        callables: Callables::of(snapshot),
        places: if shown.len() > MAX_SHOWN { FEW_PLACES } else { MAX_PLACES },
        alike: if asked.len() > 1 { FEW_ALIKE } else { MAX_ALIKE },
        described: HashSet::new(),
        answered: HashSet::new(),
        shown: Shown::with_room(MAX_CODE, per_definition),
    };
    let answers: Vec<String> = picked
        .into_iter()
        .map(|one| match one {
            Ok(one) => answer.to(&one),
            Err(error) => error,
        })
        .collect();
    let mut out = answers.iter().map(|answer| answer.trim_end()).collect::<Vec<&str>>().join("\n\n");
    out.push('\n');
    if asked.len() > MAX_NAMES {
        out.push_str(&format!("Only the first {MAX_NAMES} names were looked up. Ask for the rest separately.\n"));
    }
    Ok(out)
}

/// The text of each file the definitions `shown` are in; empty for one that can't be read.
fn texts<'a>(snapshot: &Snapshot, root: &Path, shown: &[&Match<'a>]) -> HashMap<&'a str, String> {
    let mut texts = HashMap::new();
    for (_, path, ..) in shown {
        texts.entry(*path).or_insert_with(|| match super::read_inside(&snapshot.folder, root, path) {
            Content::Text(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Content::TooBig | Content::Unreadable => String::new(),
        });
    }
    texts
}

/// How many characters each definition takes to show, up to the most one may: each once,
/// however often it was asked for.
fn sizes(shown: &[&Match], texts: &HashMap<&str, String>) -> Vec<usize> {
    let mut seen = HashSet::new();
    let new = shown.iter().filter(|(_, path, _, symbol)| seen.insert((*path, symbol.start, symbol.end)));
    new.map(|(_, path, _, symbol)| {
        let source: Vec<&str> = texts.get(path).map(|text| text.lines().collect()).unwrap_or_default();
        numbered(&source, with_whats_above(&source, symbol)).map(|line| line.chars().count()).sum::<usize>().min(MAX_DEFINITION)
    })
    .collect()
}

/// The most room each of `sizes` can get for all of them to fit in `room`: those that need less
/// leave the rest to the others.
fn fair_share(mut sizes: Vec<usize>, room: usize) -> usize {
    sizes.sort_unstable();
    let (mut left, count) = (room, sizes.len());
    for (at, size) in sizes.into_iter().enumerate() {
        let each = left / (count - at);
        if size > each {
            return each;
        }
        left -= size;
    }
    room
}

/// The code an answer shows so far, and how much it may.
pub struct Shown {
    room: usize,
    per_definition: usize,
    /// Each definition shown to its end: its file, first and last line.
    whole: Vec<(String, u32, u32)>,
}

impl Shown {
    /// `room` characters of code in all, and `per_definition` for one.
    pub fn with_room(room: usize, per_definition: usize) -> Self {
        Self { room, per_definition, whole: Vec::new() }
    }

    /// Whether a definition is in the code shown.
    pub fn has(&self, path: &str, symbol: &Symbol) -> bool {
        self.whole.iter().any(|(file, start, end)| file == path && *start <= symbol.start && symbol.end <= *end)
    }

    /// Whether there's too little room left for another definition to be worth it.
    pub fn is_full(&self) -> bool {
        self.room < 400
    }
}

/// A definition found by name: how well it fits, its file, that file's definitions, and itself.
type Match<'a> = (u8, &'a str, &'a FileSymbols, &'a Symbol);

/// What one name asked for finds.
struct Picked<'a> {
    query: &'a str,
    kind: Option<Kind>,
    /// Those whose code to show; none when the name says too little.
    shown: Vec<Match<'a>>,
    others: Vec<Match<'a>>,
}

impl<'a> Picked<'a> {
    fn of(snapshot: &'a Snapshot, query: &'a str, kind: Option<Kind>) -> Result<Self, String> {
        let found = matches(snapshot, query, kind)?;
        // An `impl` or a module is mostly other definitions: listed, unless it was asked for by kind.
        let has_code = |symbol: &Symbol| kind.is_some() || !matches!(symbol.kind, Kind::Impl | Kind::Module);
        let best = found.iter().filter(|(.., symbol)| has_code(symbol)).map(|(rank, ..)| *rank).min();
        // Part of a name is enough when only one definition has it.
        let precise = best.is_some_and(|rank| rank <= 1) || found.len() == 1;
        let (shown, others): (Vec<Match>, Vec<Match>) = found.into_iter().partition(|(rank, .., symbol)| precise && Some(*rank) == best && has_code(symbol));
        if shown.len() > MAX_SHOWN {
            return Ok(Self { query, kind, others: shown.into_iter().chain(others).collect(), shown: Vec::new() });
        }
        Ok(Self { query, kind, shown, others })
    }
}

/// An answer in the making, for all the names asked for.
struct Answer<'a> {
    snapshot: &'a Snapshot,
    /// The text of each file it shows code of.
    texts: HashMap<&'a str, String>,
    uses: Uses<'a>,
    callables: Callables<'a>,
    /// The most places each of its lines of uses and calls names.
    places: usize,
    /// The most definitions it lists that are only named like one it shows.
    alike: usize,
    /// The lines of uses it gave so far. Definitions that share a name share those too.
    described: HashSet<String>,
    /// The definitions it showed so far, whole or in part: their file, first and last line.
    answered: HashSet<(&'a str, u32, u32)>,
    shown: Shown,
}

impl<'a> Answer<'a> {
    /// The code of the definitions one name finds, or a list of those named like it.
    fn to(&mut self, picked: &Picked<'a>) -> String {
        if picked.shown.is_empty() {
            let mut list = symbols(self.snapshot, picked.query, picked.kind).unwrap_or_else(|error| error);
            if !picked.others.is_empty() {
                list.push_str("Give a whole name, or Type::name, to get its code.\n");
            }
            return list;
        }
        let mut out = String::new();
        for (_, path, symbols, symbol) in &picked.shown {
            if !self.answered.insert((*path, symbol.start, symbol.end)) || self.shown.has(path, symbol) {
                out.push_str(&format!("{path}:{} is in the code above.\n", lines(symbol)));
                continue;
            }
            let text = self.texts.get(path).map(String::as_str).unwrap_or_default();
            out.push_str(&code_of(path, symbols, symbol, text, &mut self.shown));
            if is_where_it_was(symbol, text) && symbol.kind != Kind::Test {
                let uses = self.uses.describe(self.snapshot, path, symbols, symbol, self.places);
                if !uses.contains("(or another of the") || self.described.insert(uses.clone()) {
                    out.push_str(&uses);
                }
                out.push_str(&self.callables.describe(path, symbols, symbol, text, self.places));
            }
        }
        if !picked.others.is_empty() {
            out.push_str("Named alike:\n");
        }
        for (_, path, symbols, symbol) in picked.others.iter().take(self.alike) {
            out.push_str(&found_line(path, symbols, symbol));
        }
        if picked.others.len() > self.alike {
            out.push_str(&format!("… and {} more.\n", picked.others.len() - self.alike));
        }
        out
    }
}

/// Whether a definition's name is still on its line of its file's `text`. Written to since the
/// map read it, its lines may be another definition's by now.
fn is_where_it_was(symbol: &Symbol, text: &str) -> bool {
    let index = |line: u32| usize::try_from(line).unwrap_or(usize::MAX).saturating_sub(1);
    text.lines().nth(index(symbol.name_line)).is_some_and(|line| line.split_whitespace().collect::<Vec<_>>().join(" ").contains(&symbol.name))
        && text.lines().count() > index(symbol.end)
}

/// Where a definition's code starts and ends in its file's lines, counting from 0, with the
/// comments and attributes above it.
fn with_whats_above(source: &[&str], symbol: &Symbol) -> std::ops::Range<usize> {
    let index = |line: u32| usize::try_from(line).unwrap_or(usize::MAX).saturating_sub(1);
    let first = index(symbol.start).min(source.len());
    let above = source[..first].iter().rev().take(MAX_ABOVE).take_while(|line| is_about_the_next(line)).count();
    first - above..index(symbol.end).saturating_add(1).clamp(first, source.len())
}

/// Lines of a file as an answer shows them, numbered as Read does.
fn numbered<'s>(source: &'s [&str], lines: std::ops::Range<usize>) -> impl Iterator<Item = String> + 's {
    let first = lines.start;
    source[lines].iter().enumerate().map(move |(at, line)| format!("{:>6}\t{}\n", first + at + 1, languages::shorten(line, MAX_LINE)))
}

/// One definition's code from its file's `text`, with the comments and attributes above it, as
/// far as there's room for it.
pub(super) fn code_of(path: &str, symbols: &FileSymbols, symbol: &Symbol, text: &str, shown: &mut Shown) -> String {
    let source: Vec<&str> = text.lines().collect();
    if !is_where_it_was(symbol, text) {
        return format!("{}It changed just now. Look it up again for its code.\n", found_line(path, symbols, symbol));
    }
    let first = usize::try_from(symbol.start).unwrap_or(usize::MAX).saturating_sub(1);
    let std::ops::Range { start, end } = with_whats_above(&source, symbol);
    let room = shown.per_definition.min(shown.room);
    let (mut code, mut used, mut next) = (String::new(), 0, start);
    for line in numbered(&source, start..end) {
        let chars = line.chars().count();
        if used + chars > room {
            break;
        }
        code.push_str(&line);
        used += chars;
        next += 1;
    }
    let members: Vec<&Symbol> = symbols.symbols.iter().filter(|inner| outer(symbols, inner).next().is_some_and(|around| std::ptr::eq(around, symbol))).collect();
    if next < end && !members.is_empty() {
        // A long type's start says less than what it consists of.
        let mut out = format!("{}It's too long to show here. It has:\n", found_line(path, symbols, symbol));
        let mut listed = 0;
        for member in members.iter().take(MAX_FOUND) {
            let line = format!("  {} {}{}\n", lines(member), member.signature, doc(member));
            if out.chars().count() + line.chars().count() > room {
                break;
            }
            out.push_str(&line);
            listed += 1;
        }
        if members.len() > listed {
            out.push_str(&format!("  … and {} more. code_outline lists them.\n", members.len() - listed));
        }
        shown.room = shown.room.saturating_sub(out.chars().count());
        return out;
    }
    shown.room -= used;
    // Only from the definition itself on: comments alone aren't its code.
    if next <= first {
        return format!("{}There was no room left for its code. Ask for it by itself, or Read it from offset {}.\n", found_line(path, symbols, symbol), start + 1);
    }
    let mut out = format!("{path}:{}{}\n{code}", lines(symbol), inside(symbols, symbol));
    if next < end {
        out.push_str(&format!("… {} more lines. Read on with offset {}.\n", end - next, next + 1));
    } else {
        shown.whole.push((path.to_string(), symbol.start, symbol.end));
    }
    out
}

/// Whether a line is a comment, attribute or decorator, which belongs to the definition under it.
pub(super) fn is_about_the_next(line: &str) -> bool {
    let line = line.trim_start();
    // A file's own comment isn't about its first definition.
    !line.starts_with("//!") && !line.starts_with("#!") && ["//", "/*", "*", "#", "@"].iter().any(|start| line.starts_with(start))
}

/// The definitions named like `query`, best matches first: how well, in which file, and where.
fn matches<'a>(snapshot: &'a Snapshot, query: &str, kind: Option<Kind>) -> Result<Vec<(u8, &'a str, &'a FileSymbols, &'a Symbol)>, String> {
    let (container, name) = match query.rfind(['.', ':', '\\', '>']) {
        Some(at) => (Some(query[..at].trim_end_matches([':', '-', '.', '\\']).rsplit([':', '.', '\\', '>']).next().unwrap_or_default().to_lowercase()), &query[at + 1..]),
        None => (None, query),
    };
    if name.is_empty() {
        return Err("Give a name to look for, such as AgentManager or Hub::new.".into());
    }
    let (lower, whole) = (name.to_lowercase(), query.trim().to_lowercase());
    let mut found: Vec<(u8, &str, &FileSymbols, &Symbol)> = Vec::new();
    for file in &snapshot.files {
        for symbol in &file.symbols.symbols {
            if kind.is_some_and(|kind| kind != symbol.kind) {
                continue;
            }
            // A title is prose, which may have dots and colons itself.
            if symbol.kind == Kind::Test {
                let title = symbol.name.to_lowercase();
                if title.contains(&whole) {
                    found.push((if title == whole { 0 } else { 3 }, &file.path, &file.symbols, symbol));
                }
                continue;
            }
            if let Some(container) = container.as_deref().filter(|container| !container.is_empty()) {
                let parent = symbol.parent.and_then(|index| file.symbols.symbols.get(usize::try_from(index).ok()?));
                if !parent.is_some_and(|parent| parent.name.to_lowercase().contains(container)) {
                    continue;
                }
            }
            let candidate = symbol.name.to_lowercase();
            let rank = if symbol.name == name {
                0
            } else if candidate == lower {
                1
            } else if candidate.starts_with(&lower) {
                2
            } else if candidate.contains(&lower) {
                3
            } else {
                continue;
            };
            found.push((rank, &file.path, &file.symbols, symbol));
        }
    }
    // Many titles have a common word in them: a part of one only counts when nothing is named so.
    if kind.is_none() && found.iter().any(|(.., symbol)| symbol.kind != Kind::Test) {
        found.retain(|(rank, .., symbol)| symbol.kind != Kind::Test || *rank == 0);
    }
    found.sort_by(|a, b| (a.0, a.1, a.3.start).cmp(&(b.0, b.1, b.3.start)));
    Ok(found)
}

/// The files an agent would have read without a lookup: the file an outline or its imports
/// describe, and the file the best definition found is in. Nothing for the map of a folder or
/// the uses of a name: listing folders and grepping cost about as much.
pub fn stands_in_for(snapshot: &Snapshot, tool: &str, path: &str, name: &str, kind: Option<Kind>) -> Vec<String> {
    match tool {
        "code_outline" | "code_related" => {
            let path = clean(snapshot, path);
            find(snapshot, &path).filter(|file| !file.symbols.too_big).map(|file| vec![file.path.clone()]).unwrap_or_default()
        }
        "code_symbols" => {
            // Only the first name's: a file for each would count reads it may never have needed.
            let found = names_asked(snapshot, name).first().and_then(|name| matches(snapshot, name, kind).ok()).unwrap_or_default();
            found.iter().find(|(_, _, symbols, _)| !symbols.too_big).map(|(_, path, ..)| vec![(*path).to_string()]).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Where `name` is used in code: each line with the definition it's in. Mentions in comments
/// and strings are left out, and so are its definitions. Reads the files, so call it off the
/// async runtime.
pub fn references(snapshot: &Snapshot, name: &str, within: &str) -> Result<String, String> {
    let name = name.trim().rsplit([':', '.', '\\', '>']).next().unwrap_or_default().trim_start_matches('$');
    if name.is_empty() || !name.chars().all(links::is_name_char) {
        return Err("Give one name, such as a function, type or method: letters, digits and underscores.".into());
    }
    let within = clean(snapshot, within);
    let root = snapshot.folder.canonicalize().map_err(|e| format!("Couldn't read {}: {e}", snapshot.folder.display()))?;
    let mut uses: Vec<(&str, u32, String, String)> = Vec::new();
    let (mut files_with_uses, mut total) = (0usize, 0usize);
    let wanted = |file: &&IndexedFile| !file.symbols.too_big && (within.is_empty() || file.path == within || file.path.starts_with(&format!("{within}/")));
    for file in snapshot.files.iter().filter(wanted) {
        // The same rules as the map's own reading: no links, nothing bigger than it reads.
        let Content::Text(bytes) = super::read_inside(&snapshot.folder, &root, &file.path) else { continue };
        let source = String::from_utf8_lossy(&bytes);
        // Parsing is what takes time: only for a file that has the name.
        let Some(tree) = source.contains(name).then(|| file.symbols.lang.parse(&source)).flatten() else { continue };
        let found = links::uses_in(&source, &tree, &file.symbols, name);
        if !found.is_empty() {
            files_with_uses += 1;
            total += found.len();
        }
        for found in found.into_iter().take(MAX_REFERENCES - uses.len()) {
            let around = found.inside.and_then(|index| file.symbols.symbols.get(index));
            let inside = around
                .map(|symbol| format!(" (in {} {})", symbol.kind.name(), if symbol.kind == Kind::Test { links::label(&file.symbols, symbol) } else { symbol.name.clone() }))
                .unwrap_or_default();
            uses.push((&file.path, found.line, inside, languages::shorten(source[found.text].trim(), MAX_QUOTE)));
        }
    }
    if total == 0 {
        let place = if within.is_empty() { String::new() } else { format!(" in {within}") };
        return Ok(format!("“{name}” isn't used in code{place}, outside its definitions. Grep also finds it in comments, strings and files the code map doesn't read."));
    }
    let mut out = format!("“{name}” is used {} in {} (comments, strings and its definitions left out):\n", times(total), files(files_with_uses));
    let mut current = "";
    for (path, line, inside, text) in &uses {
        if *path != current {
            out.push_str(&format!("{path}\n"));
            current = path;
        }
        out.push_str(&format!("  {line}{inside}: {text}\n"));
    }
    if total > uses.len() {
        out.push_str(&format!("… and {} more. Narrow it down with path.\n", total - uses.len()));
    }
    Ok(out)
}

/// What a file imports, resolved to the project's files, and which files import it.
pub fn related(snapshot: &Snapshot, path: &str) -> Result<String, String> {
    let path = clean(snapshot, path);
    let Some(file) = find(snapshot, &path) else {
        return Err(nothing_at(snapshot, &path));
    };
    let files_index = Files::new(snapshot);
    let mut inside: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut outside: BTreeMap<&str, usize> = BTreeMap::new();
    for import in &file.symbols.imports {
        let targets = files_index.resolve(&path, file.symbols.lang, import);
        if targets.is_empty() {
            *outside.entry(root_of(import)).or_default() += 1;
        }
        for target in targets {
            let names = inside.entry(target).or_default();
            let name = last_part(import);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let mut out = format!("{path} imports ");
    if inside.is_empty() && outside.is_empty() {
        out.push_str("nothing.\n");
    } else {
        out.push_str(&format!("from {} in the project:\n", files(inside.len())));
        for (target, names) in &inside {
            out.push_str(&format!("  {target} ({})\n", names.join(", ")));
        }
        if !outside.is_empty() {
            let packages: Vec<String> = outside.iter().map(|(root, count)| if *count > 1 { format!("{root} ({count})") } else { (*root).to_string() }).collect();
            out.push_str(&format!("  From outside the project: {}\n", packages.join(", ")));
        }
    }

    let importers: Vec<&str> = snapshot
        .files
        .iter()
        .filter(|other| other.path != path && other.symbols.imports.iter().any(|import| files_index.resolve(&other.path, other.symbols.lang, import).contains(&path.as_str())))
        .map(|other| other.path.as_str())
        .collect();
    if importers.is_empty() {
        out.push_str("No file in the project imports it.");
    } else {
        out.push_str(&format!("Imported by {}:\n", files(importers.len())));
        for importer in importers.iter().take(MAX_IMPORTERS) {
            out.push_str(&format!("  {importer}\n"));
        }
        if importers.len() > MAX_IMPORTERS {
            let _ = write!(out, "  … and {} more.", importers.len() - MAX_IMPORTERS);
        }
    }
    Ok(out.trim_end().to_string())
}

/// A path as the map writes it: relative to the folder, without `./` or a trailing `/`. The
/// folder's own path, absolute, works too.
pub(super) fn clean(snapshot: &Snapshot, path: &str) -> String {
    let path = path.trim();
    let relative = std::path::Path::new(path).strip_prefix(&snapshot.folder).map(|inner| inner.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string());
    let relative = relative.trim_start_matches("./").trim_matches('/');
    if relative == "." { String::new() } else { relative.to_string() }
}

pub(super) fn find<'a>(snapshot: &'a Snapshot, path: &str) -> Option<&'a IndexedFile> {
    snapshot.files.binary_search_by(|file| file.path.as_str().cmp(path)).ok().map(|index| &snapshot.files[index])
}

fn nothing_at(snapshot: &Snapshot, path: &str) -> String {
    let readable: Vec<&str> = LANGS.iter().map(|lang| lang.name()).collect();
    if snapshot.files.is_empty() {
        return format!("Vixen's code map found no code it reads in this project: it reads {} files. Use Glob and Grep instead.", readable.join(", "));
    }
    format!("The code map has nothing at {path}. It reads {} files that git tracks or doesn't ignore; call code_map without a path to see what's there.", readable.join(", "))
}

/// The definitions around one, from the closest out.
pub(super) fn outer<'a>(symbols: &'a FileSymbols, symbol: &Symbol) -> impl Iterator<Item = &'a Symbol> {
    let parent = |symbol: &Symbol| symbol.parent.and_then(|index| symbols.symbols.get(usize::try_from(index).ok()?));
    std::iter::successors(parent(symbol), move |around| parent(around))
}

/// Whether a definition is a file's module of tests, which an outline shows as one line: its
/// tests are often half the file's definitions, and rarely what the outline was asked for.
pub(super) fn is_tests(symbol: &Symbol) -> bool {
    symbol.kind == Kind::Module && symbol.name == "tests"
}

/// A definition's lines, as `12` or `12-40`.
pub(super) fn lines(symbol: &Symbol) -> String {
    if symbol.start == symbol.end { symbol.start.to_string() } else { format!("{}-{}", symbol.start, symbol.end) }
}

fn doc(symbol: &Symbol) -> String {
    symbol.doc.as_ref().map(|doc| format!(" // {doc}")).unwrap_or_default()
}

/// What a file defines at its top, without its modules, `impl`s and tests with a title: types
/// first, then functions and the rest.
fn own_definitions(symbols: &FileSymbols) -> Vec<&Symbol> {
    let mut own: Vec<&Symbol> = symbols.symbols.iter().filter(|symbol| symbol.parent.is_none() && !matches!(symbol.kind, Kind::Module | Kind::Impl | Kind::Test)).collect();
    own.sort_by_key(|symbol| !symbol.kind.is_type());
    own
}

/// A file's own definitions for a map, by kind and name, and how many `tests` with a title it has.
fn names(own: &[&Symbol], tests: usize) -> String {
    let mut seen: Vec<&str> = Vec::new();
    let shown: Vec<String> = own
        .iter()
        .filter(|symbol| {
            let new = !seen.contains(&symbol.name.as_str());
            seen.push(&symbol.name);
            new
        })
        .take(NAMES_PER_FILE)
        .map(|symbol| format!("{} {}", symbol.kind.name(), symbol.name))
        .collect();
    let more = seen.len().saturating_sub(NAMES_PER_FILE);
    let mut names = shown.join(", ");
    if more > 0 {
        names.push_str(&format!(" (+{more})"));
    }
    if tests > 0 {
        names.push_str(&format!("{}{tests} {}", if names.is_empty() { "" } else { ", " }, if tests == 1 { "test" } else { "tests" }));
    }
    names
}

fn languages(inside: &[&IndexedFile]) -> String {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for file in inside {
        *counts.entry(file.symbols.lang.name()).or_default() += 1;
    }
    let mut counts: Vec<(&str, usize)> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    counts.iter().map(|(lang, count)| format!("{lang} {count}")).collect::<Vec<_>>().join(", ")
}

fn files(count: usize) -> String {
    if count == 1 { "1 file".into() } else { format!("{count} files") }
}

fn times(count: usize) -> String {
    if count == 1 { "once".into() } else { format!("{count} times") }
}

/// The package an import outside the project comes from: `serde_json` for `serde_json::json`,
/// `Illuminate` for `Illuminate\Support\Str`, `react` for `react-dom/client`'s first part.
fn root_of(import: &str) -> &str {
    let import = import.trim_start_matches(['\\', '.']);
    if import.starts_with('@') {
        // A scoped package is its scope and its name.
        let mut parts = import.splitn(3, '/');
        return match (parts.next(), parts.next()) {
            (Some(scope), Some(name)) => &import[..scope.len() + 1 + name.len()],
            _ => import,
        };
    }
    import.split(['/', '\\', ':', '.']).next().unwrap_or(import)
}

/// What an import brings in: its last part.
fn last_part(import: &str) -> &str {
    import.rsplit(['/', '\\', ':', '.']).find(|part| !part.is_empty()).unwrap_or(import)
}

//! The answers to agents' lookups in the code map, written for a model to read: short, with
//! paths and line numbers to go on with, and a hint at what to ask next when an answer is cut.

use super::imports::Files;
use super::languages::{self, FileSymbols, Kind, LANGS, Symbol};
use super::{Content, IndexedFile, Snapshot};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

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
/// The files one search for definitions stands in for reading: the best match's only, the one
/// the agent would have opened. Crediting every match's file would count reads it never needed.
const STANDS_IN_FOR_FILES: usize = 1;
/// The most uses `references` shows.
const MAX_REFERENCES: usize = 80;
/// The longest line of code `references` quotes.
const MAX_QUOTE: usize = 140;
/// The most files `related` lists as importing a file.
const MAX_IMPORTERS: usize = 60;
/// How an answer to Read starts when it is the file's outline instead of its text. Read's text
/// starts with a line number, so no file can pass for one.
pub const OUTLINE_INSTEAD: &str = "This file is long, so here is its outline from the code map instead of its text.";
/// Programs that print the files they're given.
const FILE_PRINTERS: &[&str] = &["cat", "sed", "head", "tail", "awk", "nl", "bat"];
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
            if let ([only], None) = (own.as_slice(), &file.symbols.about) {
                out.push_str(&format!("{name}: {} {}{}\n", only.kind.name(), only.name, doc(only)));
                continue;
            }
            let about = file.symbols.about.as_ref().map(|about| format!(": {about}")).unwrap_or_default();
            let names = names(&own);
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

/// Whether a shell command runs a program that prints files.
pub fn prints_files(command: &str) -> bool {
    words(command).any(|word| FILE_PRINTERS.contains(&word))
}

/// The mapped files a shell command names, in its order. One named from inside a folder, as
/// after `cd src`, is found by the end of its path, if only one file ends so.
pub fn files_named<'a>(snapshot: &'a Snapshot, command: &str) -> Vec<&'a str> {
    let mut named: Vec<&str> = Vec::new();
    for word in words(command).filter(|word| word.contains('.')) {
        let path = clean(snapshot, word);
        let path = path.trim_start_matches("../");
        if path.is_empty() {
            continue;
        }
        let file = find(snapshot, path).or_else(|| {
            let ending = format!("/{path}");
            let mut ending_so = snapshot.files.iter().filter(|file| file.path.ends_with(&ending));
            ending_so.next().filter(|_| ending_so.next().is_none())
        });
        if let Some(file) = file.filter(|file| !file.symbols.symbols.is_empty() && !named.contains(&file.path.as_str())) {
            named.push(&file.path);
        }
    }
    named
}

/// A shell command's words, near enough to spot programs and paths in it.
fn words(command: &str) -> impl Iterator<Item = &str> {
    command.split(|character: char| character.is_whitespace() || "'\"`;|&()<>".contains(character)).filter(|word| !word.is_empty())
}

/// Where definitions named like `query` are, best matches first. `Type::method` (or
/// `Type.method`) looks for `method` inside `Type`.
pub fn symbols(snapshot: &Snapshot, query: &str, kind: Option<Kind>) -> Result<String, String> {
    let query = query.trim();
    let found = matches(snapshot, query, kind)?;
    if found.is_empty() {
        return Ok(format!("Nothing named like “{query}” is defined in the mapped files. Grep finds it in other files and in text."));
    }
    let mut out = String::new();
    for (_, path, symbols, symbol) in found.iter().take(MAX_FOUND) {
        let inside = symbol
            .parent
            .and_then(|index| symbols.symbols.get(usize::try_from(index).ok()?))
            .map(|parent| format!(" (in {} {})", parent.kind.name(), parent.name))
            .unwrap_or_default();
        out.push_str(&format!("{path}:{} {}{inside}{}\n", lines(symbol), symbol.signature, doc(symbol)));
    }
    if found.len() > MAX_FOUND {
        out.push_str(&format!("… and {} more. Give more of the name, or a kind.\n", found.len() - MAX_FOUND));
    }
    Ok(out)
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
    let lower = name.to_lowercase();
    let mut found: Vec<(u8, &str, &FileSymbols, &Symbol)> = Vec::new();
    for file in &snapshot.files {
        for symbol in &file.symbols.symbols {
            if kind.is_some_and(|kind| kind != symbol.kind) {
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
    found.sort_by(|a, b| (a.0, a.1, a.3.start).cmp(&(b.0, b.1, b.3.start)));
    Ok(found)
}

/// The files an agent would have read without a lookup: the file an outline or its imports
/// describe, and the files the best definitions found are in, up to three. Nothing for the map
/// of a folder or the uses of a name: listing folders and grepping cost about as much.
pub fn stands_in_for(snapshot: &Snapshot, tool: &str, path: &str, name: &str, kind: Option<Kind>) -> Vec<String> {
    match tool {
        "code_outline" | "code_related" => {
            let path = clean(snapshot, path);
            find(snapshot, &path).filter(|file| !file.symbols.too_big).map(|file| vec![file.path.clone()]).unwrap_or_default()
        }
        "code_symbols" => {
            let mut files: Vec<String> = Vec::new();
            for (_, path, symbols, _) in matches(snapshot, name.trim(), kind).unwrap_or_default() {
                if !symbols.too_big && !files.iter().any(|file| file == path) {
                    files.push(path.to_string());
                }
                if files.len() == STANDS_IN_FOR_FILES {
                    break;
                }
            }
            files
        }
        _ => Vec::new(),
    }
}

/// Where `name` is used in code: each line with the definition it's in. Mentions in comments
/// and strings are left out, and so are its definitions. Reads the files, so call it off the
/// async runtime.
pub fn references(snapshot: &Snapshot, name: &str, within: &str) -> Result<String, String> {
    let name = name.trim().rsplit([':', '.', '\\', '>']).next().unwrap_or_default().trim_start_matches('$');
    if name.is_empty() || !name.chars().all(is_name_char) {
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
        let found = uses_in(&String::from_utf8_lossy(&bytes), file, name);
        if !found.is_empty() {
            files_with_uses += 1;
            total += found.len();
        }
        for (line, inside, text) in found {
            if uses.len() < MAX_REFERENCES {
                uses.push((&file.path, line, inside, text));
            }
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

/// The uses of `name` in one file: line, the definition it's in, and the line's text.
fn uses_in(source: &str, file: &IndexedFile, name: &str) -> Vec<(u32, String, String)> {
    let starts: Vec<usize> = source
        .match_indices(name)
        .map(|(at, _)| at)
        .filter(|&at| {
            let before = source[..at].chars().next_back();
            let after = source[at + name.len()..].chars().next();
            !before.is_some_and(is_name_char) && !after.is_some_and(is_name_char)
        })
        .collect();
    if starts.is_empty() {
        return Vec::new();
    }
    let Some(tree) = file.symbols.lang.parse(source) else { return Vec::new() };
    let symbols = &file.symbols.symbols;
    // Where each line starts, found once: a common name may be used many times in a long file.
    let line_starts: Vec<usize> = std::iter::once(0).chain(source.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let mut found: Vec<(u32, String, String)> = Vec::new();
    for at in starts {
        if !languages::is_name_at(&tree, at, at + name.len()) {
            continue;
        }
        let index = line_starts.partition_point(|&start| start <= at) - 1;
        let line = u32::try_from(index + 1).unwrap_or(u32::MAX);
        // An `impl` of a type is a use of it, not its definition.
        if symbols.iter().any(|symbol| symbol.name == name && symbol.name_line == line && symbol.kind != Kind::Impl) || found.last().is_some_and(|(last, _, _)| *last == line) {
            continue;
        }
        let inside = symbols
            .iter()
            .filter(|symbol| symbol.start <= line && line <= symbol.end && symbol.kind != Kind::Module)
            .max_by_key(|symbol| symbol.start)
            .map(|symbol| format!(" (in {} {})", symbol.kind.name(), symbol.name))
            .unwrap_or_default();
        let end = line_starts.get(index + 1).map_or(source.len(), |next| next - 1);
        let text = source[line_starts[index]..end].trim();
        found.push((line, inside, languages::shorten(text, MAX_QUOTE)));
    }
    found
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
fn clean(snapshot: &Snapshot, path: &str) -> String {
    let path = path.trim();
    let relative = std::path::Path::new(path).strip_prefix(&snapshot.folder).map(|inner| inner.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string());
    let relative = relative.trim_start_matches("./").trim_matches('/');
    if relative == "." { String::new() } else { relative.to_string() }
}

fn find<'a>(snapshot: &'a Snapshot, path: &str) -> Option<&'a IndexedFile> {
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
fn outer<'a>(symbols: &'a FileSymbols, symbol: &Symbol) -> impl Iterator<Item = &'a Symbol> {
    let parent = |symbol: &Symbol| symbol.parent.and_then(|index| symbols.symbols.get(usize::try_from(index).ok()?));
    std::iter::successors(parent(symbol), move |around| parent(around))
}

/// Whether a definition is a file's module of tests, which an outline shows as one line: its
/// tests are often half the file's definitions, and rarely what the outline was asked for.
fn is_tests(symbol: &Symbol) -> bool {
    symbol.kind == Kind::Module && symbol.name == "tests"
}

/// A definition's lines, as `12` or `12-40`.
fn lines(symbol: &Symbol) -> String {
    if symbol.start == symbol.end { symbol.start.to_string() } else { format!("{}-{}", symbol.start, symbol.end) }
}

fn doc(symbol: &Symbol) -> String {
    symbol.doc.as_ref().map(|doc| format!(" // {doc}")).unwrap_or_default()
}

/// What a file defines at its top, without its modules and `impl`s: types first, then
/// functions and the rest.
fn own_definitions(symbols: &FileSymbols) -> Vec<&Symbol> {
    let mut own: Vec<&Symbol> = symbols.symbols.iter().filter(|symbol| symbol.parent.is_none() && !matches!(symbol.kind, Kind::Module | Kind::Impl)).collect();
    own.sort_by_key(|symbol| !symbol.kind.is_type());
    own
}

/// A file's own definitions for a map, by kind and name.
fn names(own: &[&Symbol]) -> String {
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

fn is_name_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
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

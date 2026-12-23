//! What a definition is tied to: the code that uses it, the tests that do, and what it calls.
//! An answer that shows its code says so in a line each, so an agent needs no second lookup.
//!
//! All of it goes by name, as the map resolves no types. A call is only listed when its name,
//! and the type written before it, leave one definition it can mean.

use super::languages::{self, FileSymbols, Kind, Symbol};
use super::{Content, IndexedFile, Snapshot, read_inside};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;
use tree_sitter::Tree;

/// Methods many types of a language's own library have: `list.push()` is rarely the project's.
const COMMON: &[&str] = &[
    "add", "all", "any", "append", "clear", "clone", "close", "collect", "concat", "contains", "copy", "count", "create", "delete", "drain", "emit", "entry", "equals", "exec",
    "extend", "filter", "find", "first", "flush", "format", "get", "has", "includes", "index", "insert", "is_empty", "items", "iter", "join", "keys", "last", "len", "length",
    "lines", "load", "lock", "log", "map", "match", "max", "min", "name", "new", "next", "open", "parse", "path", "pop", "push", "query", "read", "reduce", "remove", "replace",
    "resolve", "run", "save", "send", "set", "show", "size", "slice", "sort", "spawn", "split", "start", "status", "stop", "sum", "take", "test", "text", "then", "trim", "update",
    "value", "values", "wait", "with", "write",
];

/// One use of a name: where, and the definition it's in, as an index into its file's symbols.
pub struct Use {
    /// Counting from 1.
    pub line: u32,
    /// Where its line starts and ends in the source.
    pub text: std::ops::Range<usize>,
    pub inside: Option<usize>,
    pub import: bool,
    /// It's a field, not a function, of that name.
    field: bool,
    /// It names another type's member, as `Files::of` does for `Uses::of`: the type before it.
    of_type: Option<String>,
}

/// The uses of `name` in one file's `source`, without its definitions.
pub fn uses_in(source: &str, tree: &Tree, file: &FileSymbols, name: &str) -> Vec<Use> {
    let symbols = &file.symbols;
    // Where each line starts, found once: a common name may be used many times in a long file.
    let line_starts: Vec<usize> = std::iter::once(0).chain(source.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let mut found: Vec<Use> = Vec::new();
    for at in named_at(source, name) {
        if !languages::is_name_at(tree, at, at + name.len()) {
            continue;
        }
        let index = line_starts.partition_point(|&start| start <= at) - 1;
        let line = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let field = languages::is_field_at(tree, source, at, at + name.len());
        // A line counts once: as a call when it has both, as `Order { total: cart.total() }` does.
        if let Some(last) = found.last_mut().filter(|last| last.line == line) {
            last.field &= field;
            continue;
        }
        // An `impl` of a type is a use of it, not its definition.
        if symbols.iter().any(|symbol| symbol.name == name && symbol.name_line == line && symbol.kind != Kind::Impl) {
            continue;
        }
        let around = symbols.iter().enumerate().filter(|(_, symbol)| symbol.start <= line && line <= symbol.end && symbol.kind != Kind::Module);
        found.push(Use {
            line,
            text: line_starts[index]..line_starts.get(index + 1).map_or(source.len(), |next| next - 1),
            inside: around.max_by_key(|(_, symbol)| symbol.start).map(|(index, _)| index),
            import: languages::is_import_at(tree, at, at + name.len()),
            field,
            of_type: languages::called_on(&source[..at]).filter(|owner| *owner != "Self" && owner.starts_with(char::is_uppercase)).map(str::to_string),
        });
    }
    found
}

/// Where `name` stands by itself in `source`, not as a part of a longer name.
fn named_at<'a>(source: &'a str, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    source.match_indices(name).map(|(at, _)| at).filter(move |&at| {
        let before = source[..at].chars().next_back();
        let after = source[at + name.len()..].chars().next();
        !before.is_some_and(is_name_char) && !after.is_some_and(is_name_char)
    })
}

pub fn is_name_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// A place in the code an answer points at.
struct Place<'a> {
    path: &'a str,
    /// The definition it is or is in, as `Type::name`; empty at a file's top.
    label: String,
    line: u32,
    test: bool,
}

/// The uses of several names in the whole project, found by reading each file once.
pub struct Uses<'a> {
    places: HashMap<String, Vec<(&'a IndexedFile, Use)>>,
    /// The time was up before every file was read.
    cut_short: bool,
}

impl<'a> Uses<'a> {
    pub fn of(snapshot: &'a Snapshot, root: &Path, names: &HashSet<&str>, deadline: Instant) -> Self {
        let mut uses = Self { places: HashMap::new(), cut_short: false };
        if names.is_empty() {
            return uses;
        }
        for file in snapshot.files.iter().filter(|file| !file.symbols.too_big) {
            if Instant::now() >= deadline {
                uses.cut_short = true;
                break;
            }
            let Content::Text(bytes) = read_inside(&snapshot.folder, root, &file.path) else { continue };
            let source = String::from_utf8_lossy(&bytes);
            let here: Vec<&str> = names.iter().copied().filter(|name| named_at(&source, name).next().is_some()).collect();
            // Parsing is what takes time: only for a file that has one of them.
            let Some(tree) = (!here.is_empty()).then(|| file.symbols.lang.parse(&source)).flatten() else { continue };
            for name in here {
                let found = uses_in(&source, &tree, &file.symbols, name);
                uses.places.entry(name.to_string()).or_default().extend(found.into_iter().map(|found| (file, found)));
            }
        }
        uses
    }

    /// The lines saying what uses `symbol` of the file at `path`, and which tests do, `most`
    /// places at most.
    pub fn describe(&self, snapshot: &Snapshot, path: &str, defined_in: &FileSymbols, symbol: &Symbol, most: usize) -> String {
        let lang = defined_in.lang;
        let owner = holder(defined_in, symbol).map(|holder| bare(&holder.name));
        let mut seen = HashSet::new();
        let places: Vec<Place> = self
            .places
            .get(&symbol.name)
            .into_iter()
            .flatten()
            .filter(|(_, used)| used.of_type.is_none() || owner.is_none() || used.of_type.as_deref() == owner)
            .filter(|(_, used)| !used.field || !is_called(symbol.kind))
            // Not where it's imported, nor where it uses itself.
            .filter(|(file, used)| file.symbols.lang.shares_names_with(lang) && !used.import && (file.path != path || used.line < symbol.start || symbol.end < used.line))
            .map(|(file, used)| {
                let around = used.inside.and_then(|index| file.symbols.symbols.get(index));
                Place {
                    path: &file.path,
                    label: around.map(|around| label(&file.symbols, around)).unwrap_or_default(),
                    line: used.line,
                    test: is_test_file(&file.path) || around.is_some_and(|around| in_tests(&file.symbols, around)),
                }
            })
            // Once for each definition it's used in.
            .filter(|place| place.label.is_empty() || seen.insert((place.path, place.label.clone())))
            .collect();
        let (tests, code): (Vec<Place>, Vec<Place>) = places.into_iter().partition(|place| place.test);
        let same = |file: &&IndexedFile| file.symbols.lang.shares_names_with(lang);
        let alike = snapshot
            .files
            .iter()
            .filter(same)
            .flat_map(|file| &file.symbols.symbols)
            .filter(|other| other.name == symbol.name && !matches!(other.kind, Kind::Impl | Kind::Module))
            .count();
        let shared = if alike > 1 { format!(" (or another of the {alike} named {})", symbol.name) } else { String::new() };
        let mut out = String::new();
        if !code.is_empty() {
            out.push_str(&format!("Used by{shared}: {}\n", listed(&code, most)));
        } else if !self.cut_short {
            out.push_str(if tests.is_empty() { "Used by: nothing found by its name.\n" } else { "Used by: only tests.\n" });
        }
        if !tests.is_empty() {
            out.push_str(&format!("Tested by{shared}: {}\n", listed(&tests, most.div_ceil(2))));
        }
        if self.cut_short {
            out.push_str("Not every file was searched for its uses in time; code_references searches them all.\n");
        }
        out
    }
}

/// Every definition a call can mean, by name.
pub struct Callables<'a>(HashMap<&'a str, Vec<(&'a IndexedFile, &'a Symbol)>>);

impl<'a> Callables<'a> {
    pub fn of(snapshot: &'a Snapshot) -> Self {
        let mut named: HashMap<&str, Vec<_>> = HashMap::new();
        for file in &snapshot.files {
            for symbol in file.symbols.symbols.iter().filter(|symbol| is_called(symbol.kind) || matches!(symbol.kind, Kind::Class | Kind::Struct)) {
                named.entry(&symbol.name).or_default().push((file, symbol));
            }
        }
        Self(named)
    }

    /// The line saying what `symbol` of the file at `path` calls, `most` of them at most;
    /// empty if it's nothing that calls, or nothing of the project's.
    pub fn describe(&self, path: &str, file: &FileSymbols, symbol: &Symbol, source: &str, most: usize) -> String {
        if !is_called(symbol.kind) {
            return String::new();
        }
        let Some(tree) = file.lang.parse(source) else { return String::new() };
        let mut seen = HashSet::new();
        let places: Vec<Place> = languages::calls(&tree, source, symbol.start, symbol.end)
            .into_iter()
            .filter_map(|(before, name)| self.meant(path, file, symbol, before, name))
            .filter(|(called_in, called)| !(called_in.path == path && symbol.start <= called.start && called.end <= symbol.end))
            .map(|(called_in, called)| Place { path: &called_in.path, label: label(&called_in.symbols, called), line: called.start, test: false })
            .filter(|place| seen.insert((place.path, place.label.clone())))
            .collect();
        if places.is_empty() { String::new() } else { format!("Calls: {}\n", listed(&places, most)) }
    }

    /// The one definition a call of `name` can mean, with `before` in front of it: the type or
    /// value it's called on, or nothing.
    fn meant(&self, path: &str, file: &FileSymbols, caller: &Symbol, before: Option<&str>, name: &str) -> Option<(&'a IndexedFile, &'a Symbol)> {
        let candidates: Vec<_> = self.0.get(name)?.iter().filter(|(other, _)| other.symbols.lang.shares_names_with(file.lang)).collect();
        let only = |fits: &dyn Fn(&IndexedFile, &Symbol) -> bool| {
            let mut fitting = candidates.iter().filter(|(file, symbol)| fits(file, symbol));
            fitting.next().filter(|_| fitting.next().is_none()).map(|found| **found)
        };
        let member_of = |owner: &str| only(&|file, symbol| holder(&file.symbols, symbol).is_some_and(|holder| bare(&holder.name) == owner));
        let Some(before) = before else {
            // A plain call: this file's own, or the only one there is.
            let free = |file: &IndexedFile, symbol: &Symbol| holder(&file.symbols, symbol).is_none();
            return only(&|file, symbol| file.path == path && free(file, symbol)).or_else(|| only(&free));
        };
        if matches!(before, "self" | "Self" | "this" | "static" | "cls") {
            return holder(file, caller).and_then(|own| member_of(bare(&own.name)));
        }
        member_of(before).or_else(|| if COMMON.contains(&name) { None } else { only(&|_, _| true) })
    }
}

fn is_called(kind: Kind) -> bool {
    matches!(kind, Kind::Function | Kind::Method | Kind::Macro)
}

/// The type, or `impl` of one, a definition is a member of.
fn holder<'a>(file: &'a FileSymbols, symbol: &Symbol) -> Option<&'a Symbol> {
    super::lookup::outer(file, symbol).next().filter(|around| around.kind.is_type())
}

/// A definition's name as a lookup takes it: `Type::name` for a member of a type.
fn label(file: &FileSymbols, symbol: &Symbol) -> String {
    holder(file, symbol).map_or_else(|| symbol.name.clone(), |holder| format!("{}::{}", bare(&holder.name), symbol.name))
}

/// A type's name by itself: `Uses` for the `impl` of `super::Uses<'a>`.
fn bare(name: &str) -> &str {
    name.split('<').next().unwrap_or(name).rsplit("::").next().unwrap_or(name).trim()
}

fn in_tests(file: &FileSymbols, symbol: &Symbol) -> bool {
    super::lookup::outer(file, symbol).any(super::lookup::is_tests)
}

/// Whether a file holds tests, by how each language names them.
pub fn is_test_file(path: &str) -> bool {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = name.split('.').next().unwrap_or_default();
    folders.split('/').any(|folder| matches!(folder, "tests" | "test" | "__tests__" | "spec" | "e2e"))
        || matches!(stem, "tests" | "test" | "conftest")
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || (stem.ends_with("Test") && stem.len() > 4)
        || [".test.", ".spec.", ".e2e."].iter().any(|part| name.contains(part))
}

/// Places in one line, by file: `src/cart.rs: Cart::total 9, checkout 23; src/main.rs: 4`.
fn listed(places: &[Place], most: usize) -> String {
    // Those of one file together, files in the order they first come up.
    let mut shown: Vec<&Place> = places.iter().take(most).collect();
    let order: HashMap<&str, usize> = shown.iter().enumerate().rev().map(|(at, place)| (place.path, at)).collect();
    shown.sort_by_key(|place| order.get(place.path));
    let mut out = String::new();
    let mut current = "";
    for place in shown {
        if place.path == current {
            out.push_str(", ");
        } else {
            out.push_str(&format!("{}{}: ", if current.is_empty() { "" } else { "; " }, place.path));
            current = place.path;
        }
        out.push_str(&if place.label.is_empty() { place.line.to_string() } else { format!("{} {}", place.label, place.line) });
    }
    if places.len() > most {
        out.push_str(&format!("; and {} more", places.len() - most));
    }
    out
}

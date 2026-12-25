//! The languages the code map reads, and what it takes from one file: its definitions
//! (functions, types, methods, constants and tests with a title, with their lines, how they're
//! declared and the first line of their doc comment), what it imports, and what the file says it
//! is for. Each language is a tree-sitter grammar and two queries on it, one for definitions and
//! one for imports.

use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, QueryCursorOptions, QueryCursorState, QueryMatch, StreamingIterator, Tree};

/// The longest declaration kept for a definition; longer ones are cut with an ellipsis.
const MAX_SIGNATURE: usize = 200;
/// The longest doc line kept for a definition or a file.
const MAX_DOC: usize = 160;
/// The longest the map spends finding one file's definitions and imports. Real code takes
/// well under a second; some broken files take hours, as 500 KB of `(` did.
pub const MAX_QUERY_TIME: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Php,
    Python,
    Go,
}

/// Every language the code map reads, in the order the map lists them.
pub const LANGS: [Lang; 7] = [Lang::Rust, Lang::TypeScript, Lang::Tsx, Lang::JavaScript, Lang::Php, Lang::Python, Lang::Go];

impl Lang {
    /// Whether code in one can use what the other defines by its name.
    pub fn shares_names_with(self, other: Self) -> bool {
        let script = |lang: Self| matches!(lang, Self::TypeScript | Self::Tsx | Self::JavaScript);
        self == other || (script(self) && script(other))
    }

    /// The language of a file, by its name; None for one the code map doesn't read.
    pub fn of(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next().unwrap_or(path);
        // Blade templates are HTML with directives: the PHP grammar finds nothing in them.
        if name.ends_with(".blade.php") {
            return None;
        }
        match name.rsplit_once('.')?.1 {
            "rs" => Some(Self::Rust),
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "php" => Some(Self::Php),
            "py" | "pyi" => Some(Self::Python),
            "go" => Some(Self::Go),
            _ => None,
        }
    }

    /// Its name, as people write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::TypeScript => "TypeScript",
            Self::Tsx => "TSX",
            Self::JavaScript => "JavaScript",
            Self::Php => "PHP",
            Self::Python => "Python",
            Self::Go => "Go",
        }
    }

    fn grammar(self) -> Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Php => tree_sitter_php::LANGUAGE_PHP.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }

    fn sources(self) -> (&'static str, &'static str) {
        match self {
            Self::Rust => (RUST_DEFINITIONS, RUST_IMPORTS),
            Self::TypeScript | Self::Tsx => (TYPESCRIPT_DEFINITIONS, SCRIPT_IMPORTS),
            Self::JavaScript => (JAVASCRIPT_DEFINITIONS, SCRIPT_IMPORTS),
            Self::Php => (PHP_DEFINITIONS, PHP_IMPORTS),
            Self::Python => (PYTHON_DEFINITIONS, PYTHON_IMPORTS),
            Self::Go => (GO_DEFINITIONS, GO_IMPORTS),
        }
    }

    /// The part of its definitions query that finds tests with a title. Elsewhere a test is a
    /// function like any other.
    fn tests(self) -> &'static str {
        match self {
            Self::TypeScript | Self::Tsx | Self::JavaScript => SCRIPT_TESTS,
            Self::Php => PHP_TESTS,
            Self::Rust | Self::Python | Self::Go => "",
        }
    }

    /// The language's two queries, compiled the first time they're needed.
    fn queries(self) -> &'static Queries {
        static COMPILED: [OnceLock<Queries>; 7] = [const { OnceLock::new() }; 7];
        let slot = LANGS.iter().position(|lang| *lang == self).unwrap_or_default();
        COMPILED[slot].get_or_init(|| {
            let grammar = self.grammar();
            let (definitions, imports) = self.sources();
            let definitions = &format!("{definitions}{}", self.tests());
            // The queries are fixed text, checked by the tests for every language.
            Queries {
                definitions: Query::new(&grammar, definitions).expect("the definitions query fits its grammar"),
                imports: Query::new(&grammar, imports).expect("the imports query fits its grammar"),
            }
        })
    }

    /// Parse `source`; None only if tree-sitter gave up, which it does for no input it's given.
    pub fn parse(self, source: &str) -> Option<Tree> {
        let mut parser = Parser::new();
        parser.set_language(&self.grammar()).ok()?;
        parser.parse(source, None)
    }
}

struct Queries {
    definitions: Query,
    imports: Query,
}

/// What a definition is. A function inside a type, an `impl` or a trait is a method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Function,
    Method,
    Class,
    Struct,
    Enum,
    Interface,
    Trait,
    Type,
    Module,
    Constant,
    Macro,
    Impl,
    /// A test that has a title instead of a name, as in `test('pays back', () => …)`. What
    /// groups them, `describe('refunds', …)`, is a module.
    Test,
}

/// Every kind, for the tools' schemas.
pub const KINDS: [&str; 13] = ["function", "method", "class", "struct", "enum", "interface", "trait", "type", "module", "constant", "macro", "impl", "test"];

impl Kind {
    /// The kind a query capture or a tool's input names.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "function" => Self::Function,
            "method" => Self::Method,
            "class" => Self::Class,
            "struct" => Self::Struct,
            "enum" => Self::Enum,
            "interface" => Self::Interface,
            "trait" => Self::Trait,
            "type" => Self::Type,
            "module" => Self::Module,
            "constant" => Self::Constant,
            "macro" => Self::Macro,
            "impl" => Self::Impl,
            "test" => Self::Test,
            _ => return None,
        })
    }

    /// Its name in the tools' input and output.
    pub fn name(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Class => "class",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Interface => "interface",
            Self::Trait => "trait",
            Self::Type => "type",
            Self::Module => "module",
            Self::Constant => "constant",
            Self::Macro => "macro",
            Self::Impl => "impl",
            Self::Test => "test",
        }
    }

    /// Types and their kin: what a file is mostly about.
    pub fn is_type(self) -> bool {
        matches!(self, Self::Class | Self::Struct | Self::Enum | Self::Interface | Self::Trait | Self::Type | Self::Impl)
    }

    /// Whatever is defined in it is one of its members, not a definition of the file's own.
    fn holds_members(self) -> bool {
        matches!(self, Self::Class | Self::Struct | Self::Enum | Self::Interface | Self::Trait | Self::Impl)
    }

    /// Whatever is defined in it is its own business.
    fn hides_whats_inside(self) -> bool {
        matches!(self, Self::Function | Self::Method | Self::Test)
    }
}

/// One definition in a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    /// Its first and last line, counting from 1.
    pub start: u32,
    pub end: u32,
    /// The line its name is on, which comes after any attributes or decorators.
    #[serde(default)]
    pub name_line: u32,
    /// How it's declared: its text up to its body, on one line, shortened.
    pub signature: String,
    /// The first line of its doc comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    /// The definition it's inside, as an index into the file's symbols.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
}

/// What the code map knows about one file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileSymbols {
    pub lang: Lang,
    pub lines: u32,
    /// Bigger than the map reads: nothing in it is known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub too_big: bool,
    /// What the file says it is for: the first line of its opening comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// In the order they appear, outer definitions before what's inside them.
    #[serde(default)]
    pub symbols: Vec<Symbol>,
    /// What it imports, as written (a Rust `mod x;` is `self::x`), without duplicates.
    #[serde(default)]
    pub imports: Vec<String>,
}

/// Read one file's definitions, imports and opening comment, as the map does.
#[cfg(test)]
pub fn read(lang: Lang, source: &str) -> FileSymbols {
    read_within(lang, source, MAX_QUERY_TIME).0
}

/// `read`, taking at most about `limit` to find definitions and imports: none, and they
/// aren't looked for. False with it if that wasn't enough: then neither is known.
pub fn read_within(lang: Lang, source: &str, limit: Duration) -> (FileSymbols, bool) {
    let lines = u32::try_from(source.lines().count()).unwrap_or(u32::MAX);
    let Some(tree) = lang.parse(source) else {
        return (FileSymbols { lang, lines, too_big: false, about: None, symbols: Vec::new(), imports: Vec::new() }, true);
    };
    let root = tree.root_node();
    let about = about(lang, root, source);
    let deadline = Instant::now() + limit;
    // Out of time: neither is known, rather than some. With no time at all, neither is looked for.
    let found = (!limit.is_zero()).then(|| (definitions(lang, root, source, deadline), imports(lang, root, source, deadline)));
    let Some((Some(symbols), Some(imports))) = found else {
        return (FileSymbols { lang, lines, too_big: false, about, symbols: Vec::new(), imports: Vec::new() }, false);
    };
    (FileSymbols { lang, lines, too_big: false, about, symbols, imports }, true)
}

/// Call `each` with every match of `query` in `root`. False if `deadline` passed first: then
/// it stopped, and `each` didn't see them all.
fn each_match<'tree>(query: &Query, root: Node<'tree>, source: &str, deadline: Instant, mut each: impl FnMut(&QueryMatch<'_, 'tree>)) -> bool {
    let late = Cell::new(false);
    // Tree-sitter asks after each bit of work, about a thousand steps through the tree.
    let mut progress = |_: &QueryCursorState| {
        late.set(Instant::now() >= deadline);
        if late.get() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    };
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches_with_options(query, root, source.as_bytes(), QueryCursorOptions::new().progress_callback(&mut progress));
    while let Some(found) = matches.next() {
        each(found);
    }
    !late.get()
}

/// Whether the text from `start` to `end` is a name in code: not inside a comment or a
/// string, and not a PHP `$variable`, which only shares the name.
pub fn is_name_at(tree: &Tree, start: usize, end: usize) -> bool {
    tree.root_node().descendant_for_byte_range(start, end).is_some_and(|node| {
        node.start_byte() == start
            && node.end_byte() == end
            && (node.kind() == "name" || node.kind().ends_with("identifier"))
            && node.parent().is_none_or(|parent| parent.kind() != "variable_name")
    })
}

/// Whether the name from `start` to `end` is a field rather than a function of that name: it's
/// declared, set or read as one, and not called. `this.pay` may well hand the function on.
pub fn is_field_at(tree: &Tree, source: &str, start: usize, end: usize) -> bool {
    if is_called_at(source, end) {
        return false;
    }
    let kind = tree.root_node().descendant_for_byte_range(start, end).map(|node| node.kind()).unwrap_or_default();
    matches!(kind, "field_identifier" | "shorthand_field_identifier")
        || called_on(tree, source, start).is_some_and(|owner| !matches!(owner, "this" | "self" | "cls") && !owner.starts_with(char::is_uppercase))
}

/// Whether what ends at `end` is called: its arguments follow.
fn is_called_at(source: &str, end: usize) -> bool {
    let after = source[end..].trim_start();
    ["(", "::<", "!(", "!["].iter().any(|call| after.starts_with(call))
}

/// Whether the name from `start` to `end` is part of an import.
pub fn is_import_at(tree: &Tree, start: usize, end: usize) -> bool {
    let node = tree.root_node().descendant_for_byte_range(start, end);
    std::iter::successors(node, Node::parent).any(is_import)
}

fn is_import(node: Node) -> bool {
    matches!(node.kind(), "use_declaration" | "import_statement" | "import_from_statement" | "import_declaration" | "namespace_use_declaration")
}

/// The calls on lines `first` to `last` (counting from 1), in order: the name called, and the
/// type or value right before it, as `Cart` in `Cart::new()` or `cart` in `cart.total()`.
/// None there for a plain call; an empty name for what isn't one, as in `carts[0].total()`.
pub fn calls<'a>(tree: &Tree, source: &'a str, first: u32, last: u32) -> Vec<(Option<&'a str>, &'a str)> {
    let row = |line: u32| usize::try_from(line).unwrap_or(usize::MAX).saturating_sub(1);
    let (first, last) = (row(first), row(last));
    let mut found = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let outside = node.end_position().row < first || node.start_position().row > last;
        let (start, end) = (node.start_byte(), node.end_byte());
        if !outside && node.child_count() == 0 && start < end && is_name_at(tree, start, end) && start_position_in(&node, first, last) && is_called_at(source, end) {
            found.push((called_on(tree, source, start), &source[start..end]));
        }
        if !outside && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
}

fn start_position_in(node: &Node, first: usize, last: usize) -> bool {
    (first..=last).contains(&node.start_position().row)
}

/// The names a file's imports bring in.
pub struct Imported<'a> {
    names: HashSet<&'a str>,
    /// One brings in all there is, as Rust's `use super::*` does.
    all: bool,
}

impl<'a> Imported<'a> {
    pub fn of(tree: &Tree, source: &'a str) -> Self {
        let mut imported = Self { names: HashSet::new(), all: false };
        let mut cursor = tree.walk();
        // How deep the import around the current node is; 0 outside one.
        let mut inside = 0usize;
        loop {
            let node = cursor.node();
            let import = inside > 0 || is_import(node);
            if import && node.child_count() == 0 {
                let text = &source[node.byte_range()];
                // `import * as api` brings in one name.
                imported.all |= text == "*" && node.parent().is_none_or(|parent| parent.kind() != "namespace_import");
                imported.names.insert(text);
            }
            if cursor.goto_first_child() {
                inside += usize::from(import);
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return imported;
                }
                inside = inside.saturating_sub(1);
            }
        }
    }

    /// Whether `name` can be one of them. A script without any import gets its names some other
    /// way: with `require`, or from the scripts loaded before it.
    pub fn has(&self, lang: Lang, name: &str) -> bool {
        self.all || self.names.contains(name) || (lang == Lang::JavaScript && self.names.is_empty())
    }
}

/// What the name at `at` is called on; see `calls`.
pub fn called_on<'a>(tree: &Tree, source: &'a str, at: usize) -> Option<&'a str> {
    let before = source[..at].trim_end();
    // The full stop of a comment above it is no dot in front of it.
    let last = before.len().checked_sub(1)?;
    if tree.root_node().descendant_for_byte_range(last, before.len()).is_some_and(|node| node.kind().contains("comment")) {
        return None;
    }
    let owner = ["::", "?->", "->", "?.", "."].iter().find_map(|dot| before.strip_suffix(dot))?;
    let start = owner.char_indices().rev().take_while(|(_, character)| character.is_alphanumeric() || *character == '_').last().map_or(owner.len(), |(at, _)| at);
    Some(&owner[start..])
}

/// A definition found by the query, before it knows what it's inside.
struct Found<'tree> {
    node: Node<'tree>,
    name: String,
    /// The line its name is on, counting from 0.
    name_row: usize,
    kind: Kind,
    /// The query pattern that found it: where two find the same node, the first one wins.
    pattern: usize,
}

/// The file's definitions; None if `deadline` passed first.
fn definitions(lang: Lang, root: Node, source: &str, deadline: Instant) -> Option<Vec<Symbol>> {
    let query = &lang.queries().definitions;
    let names = query.capture_names();
    let mut found: Vec<Found> = Vec::new();
    let finished = each_match(query, root, source, deadline, |found_match| {
        let (mut node, mut name, mut kind, mut name_row) = (None, None, None, 0);
        for capture in found_match.captures() {
            let capture_name = names.get(usize::try_from(capture.index).unwrap_or(usize::MAX)).copied().unwrap_or_default();
            if capture_name == "name" {
                name = capture.node.utf8_text(source.as_bytes()).ok().map(str::to_string);
                name_row = capture.node.start_position().row;
            } else if let Some(captured) = Kind::from_name(capture_name) {
                (node, kind) = (Some(capture.node), Some(captured));
            }
        }
        if let (Some(node), Some(name), Some(kind)) = (node, name, kind) {
            // A title is a string: without its quotes, and only the first line of a long one.
            let name = if is_call(node) { unquoted(&name).lines().next().unwrap_or_default() } else { &name };
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            if name.is_empty() {
                return;
            }
            found.push(Found { node, name, name_row, kind, pattern: found_match.pattern_index });
        }
    });
    if !finished {
        return None;
    }
    // Outer definitions first, so each one's container comes before it.
    found.sort_by_key(|item| (item.node.start_byte(), std::cmp::Reverse(item.node.end_byte()), item.pattern));
    // One node may define several names, as PHP's `const A = 1, B = 2;` does: each is kept.
    let mut seen = HashSet::new();
    found.retain(|item| seen.insert((item.node.id(), item.name.clone())));

    let mut symbols: Vec<Symbol> = Vec::new();
    // The definitions the current one may be inside, outermost first: indexes into `symbols`,
    // with their nodes' ids and ends.
    let mut open: Vec<(usize, usize, usize)> = Vec::new();
    for item in found {
        let (start, end) = (item.node.start_byte(), item.node.end_byte());
        // Names the same node defines are side by side, not one inside the other.
        while open.last().is_some_and(|&(_, open_node, open_end)| start >= open_end || open_node == item.node.id()) {
            open.pop();
        }
        let parent = open.last().map(|&(index, ..)| index);
        // What's defined inside a function or a test isn't part of the file's outline.
        if parent.is_some_and(|index| symbols[index].kind.hides_whats_inside()) {
            continue;
        }
        let kind = match (item.kind, parent) {
            (Kind::Function, Some(index)) if symbols[index].kind.holds_members() => Kind::Method,
            (kind, _) => kind,
        };
        open.push((symbols.len(), item.node.id(), end));
        symbols.push(Symbol {
            signature: if is_call(item.node) { titled(item.node, &item.name, source) } else { signature(item.node, source) },
            name: item.name,
            kind,
            start: line_number(item.node.start_position().row),
            name_line: line_number(item.name_row),
            end: line_number(item.node.end_position().row),
            doc: doc(lang, item.node, source),
            parent: parent.and_then(|index| u32::try_from(index).ok()),
        });
    }
    Some(symbols)
}

/// What the file imports; None if `deadline` passed first.
fn imports(lang: Lang, root: Node, source: &str, deadline: Instant) -> Option<Vec<String>> {
    let query = &lang.queries().imports;
    let mut imports: Vec<String> = Vec::new();
    let finished = each_match(query, root, source, deadline, |found_match| {
        for capture in found_match.captures().iter().filter(|capture| query.capture_names().get(usize::try_from(capture.index).unwrap_or(usize::MAX)) == Some(&"import")) {
            let Ok(text) = capture.node.utf8_text(source.as_bytes()) else { continue };
            let text = text.trim().trim_matches(['"', '\'', '`']);
            let written = if capture.node.kind() == "identifier" && lang == Lang::Rust {
                vec![format!("self::{text}")]
            } else if lang == Lang::Python && !text.is_empty() && text.chars().all(|character| character == '.') {
                python_from_package(capture.node, text, source)
            } else {
                expand(lang, text)
            };
            for import in written {
                if !import.is_empty() && !imports.contains(&import) {
                    imports.push(import);
                }
            }
        }
    });
    finished.then_some(imports)
}

/// What Python's `from . import a, b as c` imports: `.a` and `.b`, each a module of the package
/// `dots` names or else something its `__init__.py` defines. `from . import *` is the package.
fn python_from_package(module: Node, dots: &str, source: &str) -> Vec<String> {
    let Some(statement) = module.parent() else { return vec![dots.to_string()] };
    let mut cursor = statement.walk();
    let names: Vec<String> = statement
        .children_by_field_name("name", &mut cursor)
        .filter_map(|name| if name.kind() == "aliased_import" { name.child_by_field_name("name") } else { Some(name) })
        .filter_map(|name| name.utf8_text(source.as_bytes()).ok())
        .map(|name| format!("{dots}{name}"))
        .collect();
    if names.is_empty() { vec![dots.to_string()] } else { names }
}

/// One import as the separate paths it names: Rust's `a::{b, c::d}` is `a::b` and `a::c::d`,
/// and PHP's `use A\{B, C as D};` is `A\B` and `A\C`.
fn expand(lang: Lang, text: &str) -> Vec<String> {
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match lang {
        Lang::Rust => {}
        Lang::Php => {
            let statement = text.trim_end_matches(';').trim();
            let statement = statement.strip_prefix("use ").unwrap_or(statement).trim();
            let statement = statement.strip_prefix("function ").or_else(|| statement.strip_prefix("const ")).unwrap_or(statement);
            text = statement.trim_start_matches('\\').to_string();
        }
        _ => return vec![text],
    }
    // A brace group adds each of its parts to what comes before it; outside one, commas
    // separate whole imports, as in PHP's `use A, B;`.
    let (prefix, inner) = match text.find('{') {
        Some(open) => (&text[..open], text[open + 1..].trim_end().strip_suffix('}').unwrap_or(&text[open + 1..])),
        None if text.contains(',') => ("", text.as_str()),
        // `a::b as c` names `a::b`.
        None => return vec![text.split(" as ").next().unwrap_or_default().replace(' ', "")],
    };
    let mut parts = Vec::new();
    let (mut depth, mut from) = (0usize, 0usize);
    for (at, character) in inner.char_indices() {
        match character {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&inner[from..at]);
                from = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[from..]);
    let prefix = prefix.trim();
    parts
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .flat_map(|part| if lang == Lang::Php { expand_php_part(prefix, part) } else { expand(lang, &format!("{prefix}{part}")) })
        .map(|path| path.strip_suffix("::self").map(str::to_string).unwrap_or(path))
        .collect()
}

fn expand_php_part(prefix: &str, part: &str) -> Vec<String> {
    let name = part.split(" as ").next().unwrap_or_default().trim().trim_start_matches('\\');
    vec![format!("{prefix}{name}")]
}

fn line_number(row: usize) -> u32 {
    u32::try_from(row + 1).unwrap_or(u32::MAX)
}

/// Whether a definition is a call, as tests with a title and their groups are.
fn is_call(node: Node) -> bool {
    node.kind().ends_with("call_expression")
}

/// The text of a string in code, without its quotes.
fn unquoted(text: &str) -> &str {
    ['\'', '"', '`'].iter().find_map(|quote| text.strip_prefix(*quote)?.strip_suffix(*quote)).unwrap_or(text)
}

/// How a test or a group of them is declared: `test.skip('pays back')`, without the table of
/// an `each`, which can be long.
fn titled(call: Node, title: &str, source: &str) -> String {
    let called = call.child_by_field_name("function").map(|function| &source[function.byte_range()]).unwrap_or_default();
    let called = called.split(|character: char| character.is_whitespace() || "(`".contains(character)).next().unwrap_or_default();
    shorten(&format!("{called}('{title}')"), MAX_SIGNATURE)
}

/// How a definition is declared: its text up to its body, else its first line, on one line.
fn signature(node: Node, source: &str) -> String {
    // PHP attributes and TypeScript decorators are part of a class's node; the declaration follows them.
    let mut cursor = node.walk();
    let declared = node
        .children(&mut cursor)
        .find(|child| !matches!(child.kind(), "attribute_list" | "decorator" | "attribute_item" | "comment"))
        .map_or(node.start_byte(), |child| child.start_byte());
    let text = if let Some(body) = node.child_by_field_name("body").filter(|body| body.start_byte() > declared) {
        &source[declared..body.start_byte()]
    } else {
        // From the declaration around it, so `export const x = …` keeps its `export const`.
        let mut start = node;
        while let Some(parent) = start.parent().filter(|parent| WRAPPERS.contains(&parent.kind()) && parent.start_position().row == node.start_position().row) {
            start = parent;
        }
        let line_end = source[node.start_byte()..].find('\n').map_or(source.len(), |at| node.start_byte() + at);
        &source[start.start_byte()..line_end.min(node.end_byte().max(start.end_byte()))]
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    shorten(text.trim_end_matches(['{', ' ', ';']).trim(), MAX_SIGNATURE)
}

/// Nodes that wrap a definition without being one: its doc comment is above them.
const WRAPPERS: &[&str] =
    &["expression_statement", "export_statement", "lexical_declaration", "variable_declaration", "type_declaration", "const_declaration", "decorated_definition"];

/// The first line of the comment just above a definition (past its attributes and
/// decorators), or of a Python docstring.
fn doc(lang: Lang, node: Node, source: &str) -> Option<String> {
    if lang == Lang::Python {
        return node.child_by_field_name("body").and_then(|body| docstring(body, source));
    }
    let mut above = node.prev_named_sibling();
    let mut next_row = node.start_position().row;
    // Rust attributes and decorators sit between a definition and its comment.
    while let Some(sibling) = above.filter(|sibling| matches!(sibling.kind(), "attribute_item" | "decorator" | "attribute_list")) {
        next_row = sibling.start_position().row;
        above = sibling.prev_named_sibling();
    }
    if above.is_none()
        && let Some(parent) = node.parent().filter(|parent| WRAPPERS.contains(&parent.kind()))
    {
        return doc(lang, parent, source);
    }
    // The comment lines right above it, with no blank line between: a comment further up is
    // about something else. `//!` and `/*!` are about the file.
    let mut comments = Vec::new();
    while let Some(comment) = above.filter(|sibling| sibling.kind().contains("comment") && last_row(*sibling) + 1 == next_row) {
        let text = comment.utf8_text(source.as_bytes()).unwrap_or_default().trim_end();
        if text.starts_with("//!") || text.starts_with("/*!") {
            break;
        }
        comments.push(text);
        // A block comment is a doc on its own; line comments run together.
        if text.starts_with("/*") {
            break;
        }
        next_row = comment.start_position().row;
        above = comment.prev_named_sibling();
    }
    comments.reverse();
    summary(&comments.join("\n"))
}

/// The last line a node is on: a Rust line comment ends at the start of the next line.
fn last_row(node: Node) -> usize {
    let end = node.end_position();
    if end.column == 0 && end.row > node.start_position().row { end.row - 1 } else { end.row }
}

/// The first line of the docstring that opens `body`, a Python class's or function's.
fn docstring(body: Node, source: &str) -> Option<String> {
    string_summary(body.named_child(0)?, source)
}

/// The first line of `statement`, if it is a string on its own: a docstring where it opens a body.
fn string_summary(statement: Node, source: &str) -> Option<String> {
    let string = if statement.kind() == "expression_statement" { statement.named_child(0)? } else { statement };
    (string.kind() == "string").then(|| summary(string.utf8_text(source.as_bytes()).ok()?)).flatten()
}

/// What a file says it's for: its opening comment (Rust's `//!`), or a Python module's docstring.
fn about(lang: Lang, root: Node, source: &str) -> Option<String> {
    let mut cursor = root.walk();
    let mut comments = String::new();
    for child in root.named_children(&mut cursor) {
        match child.kind() {
            // PHP's opening tag comes before the comment, and so does a script's `#!` line.
            "php_tag" | "text" | "hash_bang_line" => {}
            "comment" if child.utf8_text(source.as_bytes()).unwrap_or_default().starts_with("#!") => {}
            kind if kind.contains("comment") => {
                let text = child.utf8_text(source.as_bytes()).unwrap_or_default().trim_end();
                // In Rust only `//!` is about the file; `///` is about what follows it.
                let about_file = lang != Lang::Rust || text.starts_with("//!") || text.starts_with("/*!");
                // A licence or a note to a tool comes first in some files; the summary may follow.
                if about_file && summary(text).is_some() {
                    comments.push_str(text);
                    comments.push('\n');
                } else if !comments.is_empty() {
                    break;
                }
            }
            // Past any licence comment above it, so not necessarily the file's first statement.
            "expression_statement" if lang == Lang::Python && comments.is_empty() => return string_summary(child, source),
            _ => break,
        }
    }
    summary(&comments)
}

/// The first sentence of a comment or docstring, without its markers: its first paragraph up
/// to the first full stop. None for a licence or a note to a tool.
fn summary(comment: &str) -> Option<String> {
    let mut paragraph = Vec::new();
    for line in comment.lines().map(strip_marker) {
        if line.is_empty() || line.starts_with('@') {
            if paragraph.is_empty() {
                continue;
            }
            break;
        }
        paragraph.push(line);
    }
    let text = paragraph.join(" ");
    let sentence = match text.find(". ") {
        Some(at) => &text[..=at],
        None => text.as_str(),
    };
    (sentence.chars().any(char::is_alphanumeric) && !is_noise(sentence)).then(|| shorten(sentence, MAX_DOC))
}

fn strip_marker(line: &str) -> &str {
    let mut line = line.trim();
    for marker in ["//!", "///", "//", "/**", "/*!", "/*", "*/", "#", "\"\"\"", "'''", "*"] {
        if let Some(rest) = line.strip_prefix(marker) {
            line = rest.trim();
        }
    }
    for marker in ["*/", "\"\"\"", "'''"] {
        if let Some(rest) = line.strip_suffix(marker) {
            line = rest.trim();
        }
    }
    line
}

/// A licence notice or a note to a tool, not a summary of what's below it.
fn is_noise(line: &str) -> bool {
    let lower = line.to_lowercase();
    ["copyright", "license", "licence", "eslint", "prettier", "@ts-", "@flow", "@generated", "spdx", "-*-", "noqa", "type: ignore"].iter().any(|word| lower.contains(word))
}

/// At most `max` characters, with an ellipsis where it was cut.
pub fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_string(),
    }
}

// The queries. Each definition pattern captures the definition's node with its kind's name
// (@function, @struct, …) and its name with @name; each import pattern captures @import.

const RUST_DEFINITIONS: &str = r"
(function_item name: (identifier) @name) @function
(function_signature_item name: (identifier) @name) @function
(struct_item name: (type_identifier) @name) @struct
(union_item name: (type_identifier) @name) @struct
(enum_item name: (type_identifier) @name) @enum
(trait_item name: (type_identifier) @name) @trait
(type_item name: (type_identifier) @name) @type
(mod_item name: (identifier) @name) @module
(const_item name: (identifier) @name) @constant
(static_item name: (identifier) @name) @constant
(macro_definition name: (identifier) @name) @macro
(impl_item type: (_) @name) @impl
";

const RUST_IMPORTS: &str = r"
(use_declaration argument: (_) @import)
(mod_item name: (identifier) @import !body)
";

const JAVASCRIPT_DEFINITIONS: &str = r"
(function_declaration name: (identifier) @name) @function
(generator_function_declaration name: (identifier) @name) @function
(class_declaration name: (identifier) @name) @class
(method_definition name: (_) @name) @method
(variable_declarator name: (identifier) @name value: [(arrow_function) (function_expression)]) @function
(program (lexical_declaration (variable_declarator name: (identifier) @name) @constant))
(program (export_statement declaration: (lexical_declaration (variable_declarator name: (identifier) @name) @constant)))
";

const TYPESCRIPT_DEFINITIONS: &str = r"
(function_declaration name: (identifier) @name) @function
(generator_function_declaration name: (identifier) @name) @function
(function_signature name: (identifier) @name) @function
(class_declaration name: (type_identifier) @name) @class
(abstract_class_declaration name: (type_identifier) @name) @class
(method_definition name: (_) @name) @method
(method_signature name: (_) @name) @method
(abstract_method_signature name: (_) @name) @method
(interface_declaration name: (type_identifier) @name) @interface
(type_alias_declaration name: (type_identifier) @name) @type
(enum_declaration name: (identifier) @name) @enum
(internal_module name: (_) @name) @module
(variable_declarator name: (identifier) @name value: [(arrow_function) (function_expression)]) @function
(program (lexical_declaration (variable_declarator name: (identifier) @name) @constant))
(program (export_statement declaration: (lexical_declaration (variable_declarator name: (identifier) @name) @constant)))
";

/// `test('…', () => …)` and its kin: `it.skip`, `test.each(rows)('…', …)`, `describe`.
const SCRIPT_TESTS: &str = r#"
(call_expression
  function: [
    (identifier) @call
    (member_expression object: (identifier) @call property: (property_identifier) @variant)
    (call_expression function: (member_expression object: (identifier) @call))
  ]
  arguments: (arguments . [(string) (template_string)] @name [(arrow_function) (function_expression)])
  (#any-of? @call "test" "it") (#not-eq? @variant "describe")) @test
(call_expression
  function: [
    (identifier) @call
    (member_expression object: (identifier) @call)
    (call_expression function: (member_expression object: (identifier) @call))
    (member_expression object: (identifier) property: (property_identifier) @call)
  ]
  arguments: (arguments . [(string) (template_string)] @name [(arrow_function) (function_expression)])
  (#any-of? @call "describe" "suite")) @module
"#;

const SCRIPT_IMPORTS: &str = r#"
(import_statement source: (string (string_fragment) @import))
(export_statement source: (string (string_fragment) @import))
(call_expression function: (identifier) @function arguments: (arguments . (string (string_fragment) @import)) (#eq? @function "require"))
(call_expression function: (import) arguments: (arguments . (string (string_fragment) @import)))
"#;

const PHP_DEFINITIONS: &str = r"
(namespace_definition name: (namespace_name) @name) @module
(class_declaration name: (name) @name) @class
(interface_declaration name: (name) @name) @interface
(trait_declaration name: (name) @name) @trait
(enum_declaration name: (name) @name) @enum
(function_definition name: (name) @name) @function
(method_declaration name: (name) @name) @method
(const_declaration (const_element (name) @name)) @constant
";

/// Pest's `it('…', function () { … })`, `test` and `describe`.
const PHP_TESTS: &str = r#"
(function_call_expression function: (name) @call
  arguments: (arguments . (argument [(string) (encapsed_string)] @name) (argument [(anonymous_function) (arrow_function)]))
  (#any-of? @call "test" "it")) @test
(function_call_expression function: (name) @call
  arguments: (arguments . (argument [(string) (encapsed_string)] @name) (argument [(anonymous_function) (arrow_function)]))
  (#eq? @call "describe")) @module
"#;

const PHP_IMPORTS: &str = r"
(namespace_use_declaration) @import
";

const PYTHON_DEFINITIONS: &str = r"
(class_definition name: (identifier) @name) @class
(function_definition name: (identifier) @name) @function
(module (expression_statement (assignment left: (identifier) @name) @constant))
";

const PYTHON_IMPORTS: &str = r"
(import_statement name: (dotted_name) @import)
(import_statement name: (aliased_import name: (dotted_name) @import))
(import_from_statement module_name: (_) @import)
";

const GO_DEFINITIONS: &str = r"
(function_declaration name: (identifier) @name) @function
(method_declaration name: (field_identifier) @name) @method
(type_spec name: (type_identifier) @name type: (struct_type)) @struct
(type_spec name: (type_identifier) @name type: (interface_type)) @interface
(type_spec name: (type_identifier) @name) @type
(type_alias name: (type_identifier) @name) @type
(source_file (const_declaration (const_spec (identifier) @name) @constant))
";

const GO_IMPORTS: &str = r"
(import_spec path: (_) @import)
";

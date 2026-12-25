//! What a shell command prints of the project's code: which lines of which mapped files. From
//! it comes the advice after a command that printed far more than a lookup would have shown.
//!
//! It reads the command as text and leaves out whatever it isn't sure of: no advice is better
//! than advice about something the agent didn't do.

use super::links;
use super::lookup::{clean, find};
use super::{
    IndexedFile, Snapshot,
    languages::{Kind, Symbol},
};

/// More lines of one file than this at once are more than an agent usually needs. Fewer cost
/// about as much as looking them up.
const MANY_LINES: u32 = 200;
/// The most definitions the advice names.
const MAX_NAMED: usize = 6;
/// How many lines `head` and `tail` print when they aren't told.
const HEAD_LINES: u32 = 10;

/// Lines of a mapped file that a command prints.
#[derive(Debug, PartialEq)]
struct Printed<'a> {
    path: &'a str,
    first: u32,
    last: u32,
}

impl Printed<'_> {
    fn count(&self) -> u32 {
        (self.last + 1).saturating_sub(self.first)
    }
}

/// Whether a command prints files at all: told without the map, which can take a while to read.
pub fn prints_files(command: &str) -> bool {
    printing(command).iter().filter_map(|words| words.split_first()).any(|(program, words)| asked(program, words).is_some_and(|(_, files)| !files.is_empty()))
}

/// What would have cost less than `command`, if it printed many lines of a mapped file: the
/// definitions in them, by the names `code_symbols` takes.
pub fn advice(snapshot: &Snapshot, command: &str) -> Option<String> {
    let most = printed(snapshot, command).into_iter().max_by_key(Printed::count).filter(|most| most.count() > MANY_LINES)?;
    let symbols = &find(snapshot, most.path)?.symbols;
    let in_them = |symbol: &&Symbol| symbol.start <= most.last && most.first <= symbol.end && !matches!(symbol.kind, Kind::Module | Kind::Impl | Kind::Test);
    // Constants last: they often open a file, and are rarely what it was read for.
    let (constants, others): (Vec<&Symbol>, Vec<&Symbol>) = symbols.symbols.iter().filter(in_them).partition(|symbol| symbol.kind == Kind::Constant);
    let mut names: Vec<String> = Vec::new();
    for symbol in others.into_iter().chain(constants) {
        let name = links::label(symbols, symbol);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let more = if names.len() > MAX_NAMED { format!(" and {} more", names.len() - MAX_NAMED) } else { String::new() };
    names.truncate(MAX_NAMED);
    let instead = if names.is_empty() {
        format!("code_outline on {} lists what it has, with the lines of each", most.path)
    } else {
        format!("code_symbols gives the code of only the definitions you name. Those lines have {}{more}", names.join(", "))
    };
    Some(format!("this printed {} lines of {}, which stay in your context for every later turn. Next time, get only what you need: {instead}.", most.count(), most.path))
}

/// The lines of mapped files that `command` prints, in its order.
fn printed<'a>(snapshot: &'a Snapshot, command: &str) -> Vec<Printed<'a>> {
    let mut all = Vec::new();
    for words in printing(command) {
        let Some((program, words)) = words.split_first() else { continue };
        let Some((ranges, files)) = asked(program, words) else { continue };
        for file in files.iter().filter_map(|word| named(snapshot, word)) {
            let lines = file.symbols.lines;
            all.extend(ranges.iter().map(|range| range.within(lines)).filter(|(first, last)| first <= last).map(|(first, last)| Printed { path: &file.path, first, last }));
        }
    }
    all
}

/// Lines a program is asked for, before it's known how many the file has.
#[derive(Clone, Copy)]
enum Range {
    Between(u32, u32),
    Last(u32),
}

impl Range {
    /// Its first and last line in a file of `lines`.
    fn within(self, lines: u32) -> (u32, u32) {
        match self {
            Self::Between(first, last) => (first.max(1), last.min(lines)),
            Self::Last(count) => (lines.saturating_sub(count) + 1, lines),
        }
    }
}

/// What `program` prints with `words` after it: which lines, and of which files. None for a
/// program that prints no files, or in a way not known here.
fn asked<'w>(program: &str, words: &'w [String]) -> Option<(Vec<Range>, Vec<&'w str>)> {
    let whole = Range::Between(1, u32::MAX);
    let plain = |words: &'w [String]| words.iter().map(String::as_str).filter(|word| !word.starts_with('-')).collect::<Vec<&str>>();
    match program.rsplit('/').next().unwrap_or(program) {
        "cat" | "bat" | "nl" => Some((vec![whole], plain(words))),
        "head" | "tail" => {
            let (mut count, mut from, mut files) = (HEAD_LINES, None, Vec::new());
            let mut words = words.iter().map(String::as_str);
            while let Some(word) = words.next() {
                let number = match word {
                    "-n" => words.next()?,
                    _ if word.starts_with("-c") => return None,
                    _ if word.starts_with('-') => word.trim_start_matches(['-', 'n']),
                    _ => {
                        files.push(word);
                        continue;
                    }
                };
                match number.strip_prefix('+') {
                    Some(first) => from = Some(first.parse().ok()?),
                    None => count = number.parse().ok()?,
                }
            }
            let range = match (program, from) {
                ("tail", Some(first)) => Range::Between(first, u32::MAX),
                ("tail", None) => Range::Last(count),
                _ => Range::Between(1, count),
            };
            Some((vec![range], files))
        }
        "sed" => {
            // `-i` changes the files instead of printing them; -n prints only what the script says.
            if words.iter().any(|word| word.starts_with("-i")) {
                return None;
            }
            let quiet = words.iter().any(|word| word.starts_with('-') && !word.starts_with("--") && word.ends_with('n'));
            let mut plain = plain(words);
            if plain.is_empty() {
                return None;
            }
            let script = plain.remove(0);
            let ranges = if quiet { script.split([';', '\n']).filter_map(|part| sed_range(part.trim())).collect() } else { vec![whole] };
            Some((ranges, plain))
        }
        _ => None,
    }
}

/// The lines `10,20p` prints in sed; None for anything it does by a pattern.
fn sed_range(part: &str) -> Option<Range> {
    let lines = part.strip_suffix('p')?.trim();
    let (first, last) = lines.split_once(',').unwrap_or((lines, lines));
    let first: u32 = first.trim().parse().ok()?;
    let last = match last.trim() {
        "$" => u32::MAX,
        last => match last.strip_prefix('+') {
            Some(more) => first.saturating_add(more.parse().ok()?),
            None => last.parse().ok()?,
        },
    };
    Some(Range::Between(first, last))
}

/// The mapped file a word of a command names. One named from inside a folder, as after `cd src`,
/// is found by the end of its path, if only one file ends so.
fn named<'a>(snapshot: &'a Snapshot, word: &str) -> Option<&'a IndexedFile> {
    let path = clean(snapshot, word);
    let path = path.trim_start_matches("../");
    if path.is_empty() {
        return None;
    }
    let file = find(snapshot, path).or_else(|| {
        let ending = format!("/{path}");
        let mut ending_so = snapshot.files.iter().filter(|file| file.path.ends_with(&ending));
        ending_so.next().filter(|_| ending_so.next().is_none())
    });
    file.filter(|file| !file.symbols.symbols.is_empty())
}

/// The programs in a shell command whose output the agent sees, each with its words: not those
/// that write to a file or hand on to another program. It stops at a here-document, whose text
/// is no command.
fn printing(command: &str) -> Vec<Vec<String>> {
    let (mut all, mut words, mut word) = (Vec::new(), Vec::new(), String::new());
    let (mut quote, mut elsewhere, mut target) = (None, false, false);
    let mut characters = command.chars().peekable();
    let end_word = |word: &mut String, words: &mut Vec<String>, target: &mut bool| {
        let done = std::mem::take(word);
        // The file a `>` writes to isn't one the program reads.
        if !done.is_empty() && !std::mem::take(target) {
            words.push(done);
        }
    };
    while let Some(character) = characters.next() {
        match (quote, character) {
            (Some(open), _) if character == open => quote = None,
            (_, '\\') if quote != Some('\'') => word.extend(characters.next()),
            (None, '\'' | '"') => quote = Some(character),
            (None, '<') if characters.peek() == Some(&'<') => break,
            (None, '>') => {
                let errors = word == "2";
                if errors {
                    word.clear();
                }
                end_word(&mut word, &mut words, &mut target);
                while characters.next_if(|next| matches!(next, '>' | '&')).is_some() {}
                (elsewhere, target) = (elsewhere || !errors, true);
            }
            (None, ';' | '\n' | '|' | '&' | '(' | ')' | '`') => {
                end_word(&mut word, &mut words, &mut target);
                let piped = character == '|' && characters.next_if_eq(&'|').is_none();
                let done = std::mem::take(&mut words);
                if !elsewhere && !piped {
                    all.push(done);
                }
                (elsewhere, target) = (false, false);
            }
            (None, _) if character.is_whitespace() || character == '<' => end_word(&mut word, &mut words, &mut target),
            _ => word.push(character),
        }
    }
    end_word(&mut word, &mut words, &mut target);
    if !elsewhere {
        all.push(words);
    }
    all.retain(|words| !words.is_empty());
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_map::languages::{self, Lang};
    use std::sync::Arc;

    fn snapshot() -> Snapshot {
        let steps: String = (0..100).map(|at| format!("fn step_{at}() {{\n    go();\n    on();\n}}\n")).collect();
        let long = format!("const FIRST: u8 = 1; {steps}");
        let tests: String = (0..100).map(|at| format!("test('step {at}', () => {{\n    go();\n    on();\n}});\n")).collect();
        let file = |path: &str, lang, source: &str| IndexedFile { path: path.into(), symbols: Arc::new(languages::read(lang, source)) };
        let files = vec![
            file("other/cart.rs", Lang::Rust, "pub struct Other;\n"),
            file("src/cart.rs", Lang::Rust, "pub struct Cart;\n"),
            file("src/long.rs", Lang::Rust, &long),
            file("src/long.test.ts", Lang::TypeScript, &tests),
        ];
        Snapshot { folder: "/shop".into(), files, left_out: 0, fresh: 0 }
    }

    fn lines(command: &str) -> Vec<(String, u32, u32)> {
        printed(&snapshot(), command).into_iter().map(|one| (one.path.to_string(), one.first, one.last)).collect()
    }

    #[test]
    fn a_command_says_which_lines_of_which_files_it_prints() {
        let long = |first, last| vec![("src/long.rs".to_string(), first, last)];
        assert_eq!(lines("cat src/long.rs"), long(1, 400));
        assert_eq!(lines("cd src && cat -n 'long.rs' 2>/dev/null"), long(1, 400), "from any folder");
        assert_eq!(lines("cat \"/shop/src/long.rs\" 2>&1"), long(1, 400));
        assert_eq!(lines("sed -n 5,40p src/long.rs"), long(5, 40));
        assert_eq!(lines("sed -En '390,$p' src/long.rs; echo done"), long(390, 400));
        assert_eq!(lines("sed -n '5,+10p' src/long.rs"), long(5, 15));
        assert_eq!(lines("sed 's/a/b/' src/long.rs"), long(1, 400), "without -n it prints all of it");
        assert_eq!(lines("head -20 src/long.rs"), long(1, 20));
        assert_eq!(lines("head src/long.rs"), long(1, 10));
        assert_eq!(lines("tail -n 20 src/long.rs"), long(381, 400));
        assert_eq!(lines("tail -n +300 src/long.rs"), long(300, 400));
        assert_eq!(lines("sed -n '1,5p;9,12p' src/long.rs || cat src/cart.rs").len(), 3);
    }

    #[test]
    fn what_an_agent_never_sees_or_isnt_code_doesnt_count_as_printed() {
        for command in [
            "cat src/long.rs | head -20",
            "cat src/long.rs > /tmp/copy.rs",
            "cat > src/long.rs <<'E'\ncat src/long.rs\nE",
            "sed -i '' 's/a/b/' src/long.rs",
            "sed -n '/fn main/,/^}/p' src/long.rs",
            "grep -n 'cat' src/long.rs",
            "echo 'cat src/long.rs'",
            "cat cart.rs README.md . ..",
            "head -c 100 src/long.rs",
            "sed -n 900,950p src/long.rs",
        ] {
            assert!(lines(command).is_empty(), "{command}: {:?}", lines(command));
        }
    }

    #[test]
    fn only_many_lines_at_once_get_advice_and_it_names_what_they_hold() {
        let snapshot = snapshot();
        let whole = advice(&snapshot, "cat src/long.rs").unwrap();
        assert!(
            whole.starts_with("this printed 400 lines of src/long.rs,") && whole.ends_with("Those lines have step_0, step_1, step_2, step_3, step_4, step_5 and 95 more."),
            "{whole}"
        );
        let part = advice(&snapshot, "sed -n 1,20p src/long.rs; sed -n 100,310p src/long.rs").unwrap();
        assert!(part.contains("211 lines") && part.contains("have step_24, step_25"), "the most lines at once: {part}");
        assert!(advice(&snapshot, "cat src/long.test.ts").unwrap().contains("code_outline on src/long.test.ts"), "titles of tests are no names to ask for");
        for few in ["sed -n 1,200p src/long.rs", "sed -n 1,150p src/long.rs; sed -n 200,350p src/long.rs; cat src/cart.rs", "cargo test"] {
            assert_eq!(advice(&snapshot, few), None, "{few}");
        }
    }
}

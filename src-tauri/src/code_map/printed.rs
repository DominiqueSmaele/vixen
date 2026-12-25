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
use std::path::{Component, Path, PathBuf};

/// More lines of one file than this in one command, together, are more than an agent usually
/// needs. Fewer cost about as much as looking them up.
const MANY_LINES: u32 = 200;
/// The most definitions the advice names.
const MAX_NAMED: usize = 6;
/// How many lines `head` and `tail` print when they aren't told.
const HEAD_LINES: u32 = 10;

/// The lines of one mapped file that a command prints.
struct Printed<'a> {
    file: &'a IndexedFile,
    /// Each first and last line, in the file's order and without overlap.
    ranges: Vec<(u32, u32)>,
}

impl Printed<'_> {
    fn count(&self) -> u32 {
        self.ranges.iter().map(|(first, last)| last + 1 - first).sum()
    }

    /// Add lines `first` to `last`; those it has already count once.
    fn add(&mut self, first: u32, last: u32) {
        self.ranges.push((first, last));
        self.ranges.sort_unstable();
        let mut joined: Vec<(u32, u32)> = Vec::new();
        for &(first, last) in &self.ranges {
            match joined.last_mut() {
                Some(before) if first <= before.1 => before.1 = before.1.max(last),
                _ => joined.push((first, last)),
            }
        }
        self.ranges = joined;
    }

    fn holds(&self, symbol: &Symbol) -> bool {
        self.ranges.iter().any(|&(first, last)| symbol.start <= last && first <= symbol.end)
    }
}

/// A program a command runs.
struct Run {
    /// The folder it runs in; None when the command doesn't say, as after `cd "$FOLDER"`.
    folder: Option<PathBuf>,
    /// Its name and what it's given.
    words: Vec<String>,
}

/// Whether a command prints files at all: told without the map, which can take a while to read.
pub fn prints_files(command: &str) -> bool {
    printing(command, Path::new("/")).iter().filter_map(|run| run.words.split_first()).any(|(program, words)| asked(program, words).is_some_and(|(_, files)| !files.is_empty()))
}

/// What would have cost less than `command`, if it printed many lines of a mapped file: the
/// definitions in them, by the names `code_symbols` takes.
pub fn advice(snapshot: &Snapshot, command: &str) -> Option<String> {
    let most = printed(snapshot, command).into_iter().max_by_key(Printed::count).filter(|most| most.count() > MANY_LINES)?;
    let IndexedFile { path, symbols } = most.file;
    let in_them = |symbol: &&Symbol| most.holds(symbol) && !matches!(symbol.kind, Kind::Module | Kind::Impl | Kind::Test);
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
        format!("code_outline on {path} lists what it has, with the lines of each")
    } else {
        format!("code_symbols gives the code of only the definitions you name. Those lines have {}{more}", names.join(", "))
    };
    Some(format!("this printed {} lines of {path}, which stay in your context for every later turn. Next time, get only what you need: {instead}.", most.count()))
}

/// The lines of mapped files that `command` prints, by file, in its order.
fn printed<'a>(snapshot: &'a Snapshot, command: &str) -> Vec<Printed<'a>> {
    let mut all: Vec<Printed> = Vec::new();
    for Run { folder, words } in printing(command, &snapshot.folder) {
        let Some((program, words)) = words.split_first() else { continue };
        let Some((ranges, files)) = asked(program, words) else { continue };
        for file in files.iter().filter_map(|word| named(snapshot, folder.as_deref(), word)) {
            for (first, last) in ranges.iter().map(|range| range.within(file.symbols.lines)).filter(|(first, last)| first <= last) {
                if let Some(printed) = all.iter_mut().find(|printed| printed.file.path == file.path) {
                    printed.add(first, last);
                } else {
                    all.push(Printed { file, ranges: vec![(first, last)] });
                }
            }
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

/// The mapped file a word of a command names in `folder`. In a folder that isn't known, it's found
/// by the end of its path, if only one file ends so.
fn named<'a>(snapshot: &'a Snapshot, folder: Option<&Path>, word: &str) -> Option<&'a IndexedFile> {
    let file = if folder.is_some() || Path::new(word).is_absolute() {
        let full = plain(&folder.unwrap_or(&snapshot.folder).join(word));
        find(snapshot, &clean(snapshot, full.strip_prefix(&snapshot.folder).ok()?.to_str()?))
    } else {
        let path = clean(snapshot, word);
        let path = path.trim_start_matches("../");
        let ending = format!("/{path}");
        let mut ending_so = snapshot.files.iter().filter(|file| !path.is_empty() && (file.path == path || file.path.ends_with(&ending)));
        ending_so.next().filter(|_| ending_so.next().is_none())
    };
    file.filter(|file| !file.symbols.symbols.is_empty())
}

/// `path` without its `.` and `..`, told from the path alone.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}

/// Where `cd` with `words` goes from `folder`; None where only the shell knows.
fn moved(folder: Option<&Path>, words: &[String]) -> Option<PathBuf> {
    let target = words.iter().find(|word| !word.starts_with('-'))?;
    if target.starts_with('~') || target.contains(['$', '*', '?']) {
        return None;
    }
    if Path::new(target).is_absolute() { Some(plain(Path::new(target))) } else { Some(plain(&folder?.join(target))) }
}

/// The programs in a shell command, started in `folder`, whose output the agent sees: not those
/// that write to a file or hand on to another program. It stops at a here-document, whose text
/// is no command.
fn printing(command: &str, folder: &Path) -> Vec<Run> {
    let (mut all, mut words, mut word) = (Vec::new(), Vec::new(), String::new());
    // Where each shell is, the innermost last: a `cd` between brackets ends with them.
    let mut folders = vec![Some(folder.to_path_buf())];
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
                let here = folders.last().cloned().flatten();
                if !piped && done.first().is_some_and(|program| program == "cd") {
                    if let Some(last) = folders.last_mut() {
                        *last = moved(here.as_deref(), &done[1..]);
                    }
                } else if !elsewhere && !piped {
                    all.push(Run { folder: here.clone(), words: done });
                }
                match character {
                    '(' => folders.push(folders.last().cloned().flatten()),
                    ')' if folders.len() > 1 => drop(folders.pop()),
                    _ => {}
                }
                (elsewhere, target) = (false, false);
            }
            (None, _) if character.is_whitespace() || character == '<' => end_word(&mut word, &mut words, &mut target),
            _ => word.push(character),
        }
    }
    end_word(&mut word, &mut words, &mut target);
    if !elsewhere {
        all.push(Run { folder: folders.pop().flatten(), words });
    }
    all.retain(|run| !run.words.is_empty());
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
            file("src/long/mod.rs", Lang::Rust, &long),
            file("src/mod.rs", Lang::Rust, "pub mod long;\n"),
        ];
        Snapshot { folder: "/shop".into(), files, left_out: 0, fresh: 0 }
    }

    fn lines(command: &str) -> Vec<(String, u32, u32)> {
        printed(&snapshot(), command).into_iter().flat_map(|one| one.ranges.into_iter().map(|(first, last)| (one.file.path.clone(), first, last))).collect()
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
    fn a_file_is_the_one_in_the_folder_the_command_is_in_by_then() {
        let nested = vec![("src/long/mod.rs".to_string(), 1, 5)];
        for command in [
            "cd src/long && head -5 mod.rs",
            "cd src; cd long; head -5 mod.rs",
            "cd /shop/src/long/ 2>/dev/null && head -5 ./mod.rs",
            "cd other && head -5 ../src/long/mod.rs",
            "cd /tmp && head -5 /shop/src/long/mod.rs",
            "cd src && (cd ../other; ls) && head -5 long/mod.rs",
            "(cd src/long && head -5 mod.rs)",
            "cd \"$FOLDER\" && head -5 long/mod.rs",
        ] {
            assert_eq!(lines(command), nested, "{command}");
        }
        for command in ["cd /tmp && head -5 src/long.rs", "cd other && head -5 long.rs", "cd \"$FOLDER\" && head -5 mod.rs", "cd .. && head -5 src/long.rs"] {
            assert!(lines(command).is_empty(), "{command}: another file, or it can't be told which: {:?}", lines(command));
        }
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
    fn only_many_lines_of_one_file_get_advice_and_it_names_what_they_hold() {
        let snapshot = snapshot();
        let whole = advice(&snapshot, "cat src/long.rs").unwrap();
        assert!(
            whole.starts_with("this printed 400 lines of src/long.rs,") && whole.ends_with("Those lines have step_0, step_1, step_2, step_3, step_4, step_5 and 95 more."),
            "{whole}"
        );
        let parts = advice(&snapshot, "sed -n 9,12p src/long.rs; cat src/cart.rs; sed -n '101,300p;200,304p' src/long.rs").unwrap();
        assert!(parts.contains("208 lines of src/long.rs") && parts.contains("have step_2, step_25, step_26"), "together, those printed twice once: {parts}");
        assert!(advice(&snapshot, "cat src/long.test.ts").unwrap().contains("code_outline on src/long.test.ts"), "titles of tests are no names to ask for");
        for few in [
            "sed -n 1,200p src/long.rs",
            "sed -n 1,100p src/long.rs; sed -n 200,299p src/long.rs; cat src/cart.rs",
            "sed -n 1,150p src/long.rs; sed -n 1,150p src/long/mod.rs",
            "cargo test",
        ] {
            assert_eq!(advice(&snapshot, few), None, "{few}");
        }
    }
}

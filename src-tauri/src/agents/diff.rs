//! Parses `git diff` output into files, hunks and numbered lines for the diff view.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;
use sha1_smol::Sha1;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct Line {
    pub kind: LineKind,
    pub text: String,
    pub old_number: Option<u32>,
    pub new_number: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct FileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub binary: bool,
    pub additions: u32,
    pub deletions: u32,
    pub hunks: Vec<Hunk>,
    /// Stands for all git says of this file's changes, contents included: it's another one as
    /// soon as they change. A file marked as viewed is marked with it.
    pub fingerprint: String,
}

/// What the diff view shows: the agent's changes, and which files they are of.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct AgentDiff {
    pub files: Vec<FileDiff>,
    /// The files shown (`git::fingerprint`), which merging gets back: it merges only these.
    /// Empty when there's no worktree yet.
    pub fingerprint: String,
    /// The files marked as viewed: by path, the fingerprint of the changes the user saw.
    pub viewed: BTreeMap<String, String>,
}

pub fn parse(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old_number, mut new_number) = (0u32, 0u32);

    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = header_path(rest);
            files.push(FileDiff { path, old_path: None, status: FileStatus::Modified, binary: false, additions: 0, deletions: 0, hunks: Vec::new(), fingerprint: String::new() });
            continue;
        }
        let Some(file) = files.last_mut() else { continue };

        if file.hunks.is_empty() {
            if line.starts_with("new file mode") {
                file.status = FileStatus::Added;
            } else if line.starts_with("deleted file mode") {
                file.status = FileStatus::Deleted;
            } else if let Some(from) = line.strip_prefix("rename from ") {
                file.status = FileStatus::Renamed;
                file.old_path = Some(unquote(from));
            } else if let Some(to) = line.strip_prefix("rename to ") {
                file.path = unquote(to);
            } else if let Some(path) = line.strip_prefix("+++ ").filter(|path| *path != "/dev/null") {
                // Says the path on its own, so it's never misread. Git ends it with a tab when it
                // has a space; a name that really ends in one comes in quotes.
                let path = unquote(path.strip_suffix('\t').unwrap_or(path));
                file.path = path.strip_prefix("b/").map_or_else(|| path.clone(), str::to_string);
            } else if line.starts_with("Binary files ") {
                file.binary = true;
            }
        }

        if line.starts_with("@@") {
            (old_number, new_number) = hunk_starts(line);
            file.hunks.push(Hunk { header: line.to_string(), lines: Vec::new() });
            continue;
        }
        let Some(hunk) = file.hunks.last_mut() else { continue };

        let (kind, text) = match line.chars().next() {
            Some('+') => (LineKind::Added, &line[1..]),
            Some('-') => (LineKind::Removed, &line[1..]),
            Some(' ') => (LineKind::Context, &line[1..]),
            Some('\\') => continue, // "\ No newline at end of file"
            _ => (LineKind::Context, line),
        };
        let (old, new) = match kind {
            LineKind::Added => {
                file.additions += 1;
                new_number += 1;
                (None, Some(new_number - 1))
            }
            LineKind::Removed => {
                file.deletions += 1;
                old_number += 1;
                (Some(old_number - 1), None)
            }
            LineKind::Context => {
                old_number += 1;
                new_number += 1;
                (Some(old_number - 1), Some(new_number - 1))
            }
        };
        hunk.lines.push(Line { kind, text: text.to_string(), old_number: old, new_number: new });
    }

    fingerprint_files(&mut files, diff);
    files
}

/// Give each file its fingerprint: the hash of its part of `diff`. A path with two parts, as when
/// a file became a link, has one of both.
fn fingerprint_files(files: &mut [FileDiff], diff: &str) {
    let first = diff.starts_with("diff --git ").then_some(0);
    // Inside a file's part every line starts with something else, whatever the file holds.
    let starts: Vec<usize> = first.into_iter().chain(diff.match_indices("\ndiff --git ").map(|(at, _)| at + 1)).collect();
    let mut hashes: HashMap<String, Sha1> = HashMap::new();
    for (index, (file, start)) in files.iter().zip(&starts).enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(diff.len());
        hashes.entry(file.path.clone()).or_default().update(&diff.as_bytes()[*start..end]);
    }
    for file in files {
        file.fingerprint = hashes.get(&file.path).map(|hash| hash.digest().to_string()).unwrap_or_default();
    }
}

/// The path in a `diff --git a/<path> b/<path>` line. Both halves are the same path, except for
/// a rename, whose own lines name both; so a path holding " b/" is still read whole.
fn header_path(rest: &str) -> String {
    if rest.starts_with('"') {
        // Quoted, for a name with a quote, backslash or control character in it.
        let (first, _) = quoted(rest);
        return first.strip_prefix("a/").unwrap_or(&first).to_string();
    }
    let half = rest.len().saturating_sub(5) / 2;
    if let (Some(old), Some(middle), Some(new)) = (rest.get(2..2 + half), rest.get(2 + half..5 + half), rest.get(5 + half..))
        && rest.starts_with("a/")
        && middle == " b/"
        && old == new
    {
        return new.to_string();
    }
    rest.rsplit_once(" b/").map_or(rest, |(_, path)| path).trim_matches('"').to_string()
}

/// A path as git writes it: as it is, or in quotes with C escapes.
fn unquote(path: &str) -> String {
    if path.starts_with('"') { quoted(path).0 } else { path.to_string() }
}

/// The C-quoted string `text` starts with, unescaped, and what comes after it.
fn quoted(text: &str) -> (String, &str) {
    let mut bytes = Vec::new();
    let mut chars = text.char_indices().skip(1);
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return (String::from_utf8_lossy(&bytes).into_owned(), &text[at + 1..]),
            '\\' => match chars.next().map(|(_, escaped)| escaped) {
                Some('t') => bytes.push(b'\t'),
                Some('n') => bytes.push(b'\n'),
                Some('r') => bytes.push(b'\r'),
                Some(digit @ '0'..='7') => {
                    // Three octal digits: one byte of a UTF-8 name.
                    let mut value = digit.to_digit(8).unwrap_or(0);
                    for _ in 0..2 {
                        if let Some((_, next)) = chars.next() {
                            value = value * 8 + next.to_digit(8).unwrap_or(0);
                        }
                    }
                    bytes.push(u8::try_from(value).unwrap_or(b'?'));
                }
                Some(other) => bytes.extend(other.to_string().as_bytes()),
                None => {}
            },
            other => bytes.extend(other.to_string().as_bytes()),
        }
    }
    (String::from_utf8_lossy(&bytes).into_owned(), "")
}

/// "@@ -12,7 +12,9 @@ fn x" → (12, 12)
fn hunk_starts(header: &str) -> (u32, u32) {
    let mut parts = header.split_whitespace().skip(1);
    let start = |part: Option<&str>| part.and_then(|part| part[1..].split(',').next()?.parse().ok()).unwrap_or(1);
    let old = start(parts.next());
    let new = start(parts.next());
    (old, new)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "\
diff --git a/app/Mail.php b/app/Mail.php
index 1111111..2222222 100644
--- a/app/Mail.php
+++ b/app/Mail.php
@@ -10,4 +10,5 @@ class Mail
 keep one
-old line
+new line
+another line
 keep two
\\ No newline at end of file
diff --git a/notes.txt b/notes.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/notes.txt
@@ -0,0 +1 @@
+hello
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/old name.php b/new name.php
similarity index 95%
rename from old name.php
rename to new name.php
diff --git a/logo.png b/logo.png
new file mode 100644
Binary files /dev/null and b/logo.png differ
";

    #[test]
    fn parses_files_with_their_status() {
        let files = parse(DIFF);
        let summary: Vec<_> = files.iter().map(|file| (file.path.as_str(), file.status)).collect();
        assert_eq!(
            summary,
            vec![
                ("app/Mail.php", FileStatus::Modified),
                ("notes.txt", FileStatus::Added),
                ("gone.txt", FileStatus::Deleted),
                ("new name.php", FileStatus::Renamed),
                ("logo.png", FileStatus::Added),
            ]
        );
        assert_eq!(files[3].old_path.as_deref(), Some("old name.php"));
        assert!(files[4].binary);
    }

    #[test]
    fn counts_additions_and_deletions() {
        let files = parse(DIFF);
        assert_eq!((files[0].additions, files[0].deletions), (2, 1));
        assert_eq!((files[1].additions, files[1].deletions), (1, 0));
        assert_eq!((files[2].additions, files[2].deletions), (0, 1));
    }

    #[test]
    fn numbers_lines_on_both_sides() {
        let lines = &parse(DIFF)[0].hunks[0].lines;
        let numbered: Vec<_> = lines.iter().map(|line| (line.kind, line.old_number, line.new_number, line.text.as_str())).collect();
        assert_eq!(
            numbered,
            vec![
                (LineKind::Context, Some(10), Some(10), "keep one"),
                (LineKind::Removed, Some(11), None, "old line"),
                (LineKind::Added, None, Some(11), "new line"),
                (LineKind::Added, None, Some(12), "another line"),
                (LineKind::Context, Some(12), Some(13), "keep two"),
            ]
        );
    }

    #[test]
    fn reads_paths_with_spaces_b_slashes_quotes_and_letters_outside_ascii() {
        let diff = "\
diff --git a/docs/a b/c.md b/docs/a b/c.md
index 1111111..2222222 100644
--- a/docs/a b/c.md\t
+++ b/docs/a b/c.md\t
@@ -1 +1 @@
-old
+new
diff --git a/café/naïve.txt b/café/naïve.txt
new file mode 100644
--- /dev/null
+++ b/café/naïve.txt
@@ -0,0 +1 @@
+bonjour
diff --git \"a/say \\\"hi\\\"\\t.txt\" \"b/say \\\"hi\\\"\\t.txt\"
new file mode 100644
--- /dev/null
+++ \"b/say \\\"hi\\\"\\t.txt\"
@@ -0,0 +1 @@
+hi
diff --git \"a/\\303\\251t\\303\\251.txt\" \"b/\\303\\251t\\303\\251.txt\"
deleted file mode 100644
--- \"a/\\303\\251t\\303\\251.txt\"
+++ /dev/null
@@ -1 +0,0 @@
-summer
";
        let paths: Vec<String> = parse(diff).into_iter().map(|file| file.path).collect();
        assert_eq!(paths, ["docs/a b/c.md", "café/naïve.txt", "say \"hi\"\t.txt", "été.txt"]);
    }

    /// The fingerprints of `diff`'s files, in order.
    fn fingerprints(diff: &str) -> Vec<String> {
        parse(diff).into_iter().map(|file| file.fingerprint).collect()
    }

    #[test]
    fn only_the_file_whose_changes_differ_gets_another_fingerprint() {
        let before = fingerprints(DIFF);
        assert_eq!(before.iter().collect::<std::collections::HashSet<_>>().len(), 5, "each file has its own");
        assert_eq!(before, fingerprints(DIFF), "the same changes, the same fingerprints");

        let after = fingerprints(&DIFF.replace("+hello", "+hello there"));
        let changed: Vec<usize> = (0..5).filter(|&at| before[at] != after[at]).collect();
        assert_eq!(changed, [1]);

        let without_first = &DIFF[DIFF.find("diff --git a/notes.txt").unwrap()..];
        assert_eq!(fingerprints(without_first), before[1..], "other files coming or going don't matter");
    }

    #[test]
    fn changes_that_show_no_line_change_the_fingerprint_too() {
        let image = |blob: &str| format!("diff --git a/logo.png b/logo.png\nindex 1111111..{blob} 100644\nBinary files a/logo.png and b/logo.png differ\n");
        assert_ne!(fingerprints(&image("2222222")), fingerprints(&image("3333333")));
        let ending = DIFF.replace("\\ No newline at end of file\n", "");
        assert_ne!(fingerprints(DIFF)[0], fingerprints(&ending)[0]);
    }

    #[test]
    fn a_file_that_became_a_link_has_one_fingerprint_for_both_its_parts() {
        let diff = |target: &str| {
            format!(
                "diff --git a/a b/a\ndeleted file mode 100644\n--- a/a\n+++ /dev/null\n@@ -1 +0,0 @@\n-text\ndiff --git a/a b/a\nnew file mode 120000\n--- /dev/null\n+++ b/a\n@@ -0,0 +1 @@\n+{target}\n"
            )
        };
        let [removed, added] = &fingerprints(&diff("b"))[..] else { panic!("two parts") };
        assert_eq!(removed, added);
        assert_ne!(*removed, fingerprints(&diff("c"))[0]);
    }

    #[test]
    fn parses_an_empty_diff() {
        assert!(parse("").is_empty());
    }
}

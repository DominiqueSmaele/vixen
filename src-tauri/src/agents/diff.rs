//! Parses `git diff` output into files, hunks and numbered lines for the diff view.

use serde::Serialize;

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
}

/// What the diff view shows: the agent's changes, and which files they are of.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct AgentDiff {
    pub files: Vec<FileDiff>,
    /// The files shown (`git::fingerprint`), which merging gets back: it merges only these.
    /// Empty when there's no worktree yet.
    pub fingerprint: String,
}

pub fn parse(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old_number, mut new_number) = (0u32, 0u32);

    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest.rsplit_once(" b/").map(|(_, path)| path).unwrap_or(rest).to_string();
            files.push(FileDiff { path, old_path: None, status: FileStatus::Modified, binary: false, additions: 0, deletions: 0, hunks: Vec::new() });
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
                file.old_path = Some(from.to_string());
            } else if let Some(to) = line.strip_prefix("rename to ") {
                file.path = to.to_string();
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

    files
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
    fn parses_an_empty_diff() {
        assert!(parse("").is_empty());
    }
}

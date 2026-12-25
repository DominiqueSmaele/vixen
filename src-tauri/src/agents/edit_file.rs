//! The user's own edits to a task's files, from the editor in Vixen's window.
//!
//! What always holds:
//! - A save never overwrites what the user didn't see. It carries the text the editor opened with,
//!   and is refused when the file holds anything else, or is gone: the editor then hears what's
//!   there now. That's checked again on the file the new one took the place of, so an agent
//!   writing in between isn't lost: its file goes back.
//! - A file that's gone isn't made again.
//! - The file is the old text or the new, never half of each, and a save that fails leaves the old
//!   one. The new text is written next to the worktree, not in it, so no commit or snapshot finds
//!   an unfinished file.
//! - The file keeps its permissions and line endings, and ends in a newline or not as the user
//!   left it.
//! - Only text files inside the task's own worktree, small enough to be shown whole, and never
//!   git's own: not through a link, and not the project's checkout a task reads until it has a
//!   worktree.
//! - One save at a time, and none while Vixen changes the worktree with git: a save marks the task
//!   in `finishing` as those steps do, and holds its checkout, which others are merged into.
//! - Work the user edited isn't merged on its own as if it was checked. The project's check runs on
//!   it first (`CheckState::edited`), and a task no turn moves on waits for the user, who may be
//!   halfway through.

use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path};

use serde::Serialize;

use super::files::{self, AgentFile};
use super::{Agent, AgentManager, AgentStatus, Entry, Role};
use crate::code_map::MAX_FILE_BYTES;
use crate::replace_file::Replacement;

/// One save at a time, in any task: of two at once, the second finds the file changed. Taken
/// before any of the manager's locks.
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How the note to the agent about the user's edits starts; the files follow.
const EDITED: &str = "[Vixen] The user edited these files themselves: ";
/// How it ends.
const LOOK_AGAIN: &str = ". Read them again before you change them, and keep the user's edits unless they ask otherwise.";

/// The most pairs of lines compared to find which line kept its ending, in a file with several kinds.
const MAX_COMPARED: usize = 4_000_000;

/// How a save went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct FileSave {
    /// False when the file is no longer what the editor opened with: nothing was written.
    pub saved: bool,
    /// The file as it was saved, or as it is now when it wasn't.
    pub file: AgentFile,
}

impl AgentManager {
    /// Save the user's `text` as the task's file at `path`, if it still holds `expected`. `text`
    /// has plain newlines, as a text area gives them; the file's own line endings are put back.
    pub async fn save_file(&self, id: &str, path: String, text: String, expected: String) -> Result<FileSave, String> {
        let _one = SAVING.lock().await;
        self.agent(id)?;
        let save = self.save_marked(id, path, text, expected).await;
        // A step to a merge that came while the task was marked gave up: it's taken now, however
        // the save went.
        if self.with_agent(id, |saved| saved.agent.merge_when_ready.on).unwrap_or(false) {
            self.advance_soon(id);
        }
        save
    }

    /// `save_file`, once no other save runs.
    async fn save_marked(&self, id: &str, path: String, text: String, expected: String) -> Result<FileSave, String> {
        // Marked before it's looked at, so no git step starts in between.
        let marked = self.start_git_work_now(id, super::EDITING)?;
        let agent = self.agent(id)?;
        may_edit(&agent)?;
        // A worker's branch, or that of a task on top of this one, is merged in this worktree.
        let checkout = self.checkouts.lock().unwrap().entry(agent.worktree.clone()).or_default().clone();
        let checkout = checkout.try_lock_owned().map_err(|_| "Vixen is merging another task into this one. Try again in a moment.")?;
        let (name, before) = (path.clone(), expected.clone());
        let save = tokio::task::spawn_blocking(move || write(&agent.worktree, path, &text, &expected, || ())).await.map_err(|e| e.to_string())??;
        let changed = save.saved && save.file.text.as_ref() != Some(&before);
        if changed {
            self.edited(id, &name);
        }
        drop(checkout);
        drop(marked);
        if changed {
            self.refresh_standing(id);
        }
        Ok(save)
    }

    /// The user changed the file at `path`: the agent hears so with the next message, and what was
    /// checked no longer counts.
    fn edited(&self, id: &str, path: &str) {
        let paused = self.update(id, |saved| {
            let agent = &mut saved.agent;
            agent.note = Some(with_edit(agent.note.take(), path));
            agent.check.edited = true;
            // A turn that ends has its check run and moves merging on, now with this edit in it.
            if matches!(agent.status, AgentStatus::Working | AgentStatus::NeedsYou) || agent.limit_wait.is_some() {
                return None;
            }
            agent.check.failures = 0;
            if !std::mem::take(&mut agent.merge_when_ready.on) {
                return None;
            }
            let text = format!("You edited “{path}”, so Vixen won't merge this task on its own. Turn on Merge When Ready again once you're done.");
            Some(saved.transcript.push(Entry::Notice { text, is_error: false }))
        });
        if let Ok(Some(index)) = paused {
            self.emit_entry(id, index);
        }
        self.emit_agent(id);
    }
}

/// Whether the user may edit the task's files now; else why not.
fn may_edit(agent: &Agent) -> Result<(), String> {
    if agent.role == Role::Reviewer {
        return Err("A reviewer works in the worktree of the task it reviews. Edit the file from that task.".into());
    }
    if agent.archived.is_some() {
        return Err(super::ARCHIVED.into());
    }
    if agent.status == AgentStatus::Preparing {
        return Err("This task is still being set up. Try again in a moment.".into());
    }
    if agent.looking || agent.side_of.is_some() || agent.base_commit.is_empty() {
        return Err("This task has no worktree yet, so there's nothing to edit. It gets one once its agent changes something.".into());
    }
    Ok(())
}

/// The note that waits for the agent, with `path` among the files the user edited.
fn with_edit(note: Option<String>, path: &str) -> String {
    let name = format!("`{path}`");
    let mut parts: Vec<String> = note.iter().flat_map(|note| note.split("\n\n")).map(String::from).collect();
    match parts.iter_mut().find(|part| part.starts_with(EDITED)) {
        Some(part) if part.contains(&name) => {}
        Some(part) => *part = part.replacen(EDITED, &format!("{EDITED}{name}, "), 1),
        None => parts.push(format!("{EDITED}{name}{LOOK_AGAIN}")),
    }
    parts.join("\n\n")
}

/// A fork's `note`, with what the note of its `source` says about the user's edits.
pub(super) fn with_edits_of(note: Option<String>, source: Option<&str>) -> Option<String> {
    let edits = source.and_then(|note| note.split("\n\n").find(|part| part.starts_with(EDITED)));
    match (note, edits) {
        (Some(note), Some(edits)) => Some(format!("{note}\n\n{edits}")),
        (note, edits) => note.or_else(|| edits.map(String::from)),
    }
}

/// `AgentManager::save_file`, once nothing else of Vixen's changes `folder`. `meanwhile` runs
/// between the look at the file and the new one taking its place, for tests to change it then.
fn write(folder: &Path, path: String, text: &str, expected: &str, meanwhile: impl FnOnce()) -> Result<FileSave, String> {
    let changed = |path: String| FileSave { saved: false, file: files::read(folder, path) };
    let in_git = |path: &Path| path.components().any(|part| matches!(part, Component::Normal(name) if name.eq_ignore_ascii_case(".git")));
    if in_git(Path::new(&path)) {
        return Err("This file is git's own, so Vixen doesn't edit it.".into());
    }
    let now = files::read(folder, path.clone());
    if now.text.as_deref() != Some(expected) {
        return Ok(FileSave { saved: false, file: now });
    }
    let text = with_endings_of(expected, text);
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
        return Err("The file would be too large for Vixen to show. Keep it under 512 KB.".into());
    }
    if text.contains('\0') {
        return Err("The text holds a character that text files can't have, so it wasn't saved.".into());
    }
    let saved = FileSave { saved: true, file: AgentFile { path: path.clone(), text: Some(text.clone()), problem: None } };
    if text == expected {
        return Ok(saved);
    }

    let couldnt = |error: std::io::Error| format!("Couldn't save “{path}”: {error}");
    let root = folder.canonicalize().map_err(couldnt)?;
    // Its folders without links: `read` found it inside, and not a link itself.
    let target = match root.join(&path).canonicalize() {
        Ok(target) if target.starts_with(&root) && !in_git(target.strip_prefix(&root).unwrap_or(&target)) => target,
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(couldnt(error)),
        _ => return Ok(changed(path)),
    };
    let mode = match std::fs::metadata(&target) {
        Ok(metadata) => metadata.permissions().mode() & 0o7777,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(changed(path)),
        Err(error) => return Err(couldnt(error)),
    };
    if mode & 0o200 == 0 {
        return Err(format!("“{path}” is read-only. Make it writable to edit it."));
    }
    let beside = root.parent().unwrap_or(&root);
    let new = Replacement::write(beside, ".edit", mode, |file| file.write_all(text.as_bytes())).map_err(couldnt)?;
    meanwhile();
    if put(new, &target, text.as_bytes(), expected.as_bytes(), Replacement::exchange).map_err(couldnt)? { Ok(saved) } else { Ok(changed(path)) }
}

/// Put `new`, which holds `text`, in the place of `target` if that still holds `expected`; false
/// when it doesn't, and then the file there stays. `exchange` is `Replacement::exchange`.
fn put(new: Replacement, target: &Path, text: &[u8], expected: &[u8], exchange: impl Fn(&Replacement, &Path) -> std::io::Result<()>) -> std::io::Result<bool> {
    let holds = |path: &Path, text: &[u8]| path.symlink_metadata().is_ok_and(|meta| meta.is_file()) && std::fs::read(path).is_ok_and(|bytes| bytes == text);
    match exchange(&new, target) {
        Ok(()) if holds(new.path(), expected) => Ok(true),
        // Written since the look at it: that version goes back, and the new one goes away.
        Ok(()) => match exchange(&new, target) {
            // Written once more, over the user's text while it was there: that's the newest.
            Ok(()) if !holds(new.path(), text) => exchange(&new, target).map(|()| false),
            Err(error) if error.kind() != ErrorKind::NotFound => {
                // It can't be exchanged back: it takes its place the plain way.
                new.replace(target).map(|()| false)
            }
            _ => Ok(false),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        // A disk that can't exchange files: looked at once more, then replaced. Only a write in
        // the instant between the two would go unseen.
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) => {
            if !holds(target, expected) {
                return Ok(false);
            }
            new.replace(target).map(|()| true)
        }
        Err(error) => Err(error),
    }
}

/// The lines of `text`, each with how it ends: `\r\n`, `\n`, `\r`, or nothing for a last one without.
fn lines(text: &str) -> Vec<(&str, &str)> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
        let ending = if rest[end..].starts_with("\r\n") { 2 } else { usize::from(end < rest.len()) };
        lines.push((&rest[..end], &rest[end..end + ending]));
        rest = &rest[end + ending..];
    }
    lines
}

/// `text`, whose lines end in `\n`, with the line endings `original` has. In a file with several
/// kinds, a line that was there keeps its own, and a new one gets the most common.
fn with_endings_of(original: &str, text: &str) -> String {
    let old = lines(original);
    let count = |ending: &str| old.iter().filter(|(_, other)| *other == ending).count();
    let kinds = ["\n", "\r\n", "\r"];
    let common = kinds.into_iter().rev().max_by_key(|ending| count(ending)).unwrap_or("\n");
    let new = lines(text);
    let kept = if kinds.iter().filter(|ending| count(ending) > 0).count() > 1 { same_lines(&old, &new) } else { vec![None; new.len()] };
    new.iter()
        .zip(kept)
        .flat_map(|((line, ending), kept)| {
            let own = kept.map(|index| old[index].1).filter(|ending| !ending.is_empty()).unwrap_or(common);
            [*line, if ending.is_empty() { "" } else { own }]
        })
        .collect()
}

/// For each line of `new`, the line of `old` it is, by the longest run of lines both have in order.
fn same_lines(old: &[(&str, &str)], new: &[(&str, &str)]) -> Vec<Option<usize>> {
    let same = |a: usize, b: usize| old[a].0 == new[b].0;
    let most = old.len().min(new.len());
    let start = (0..most).take_while(|&at| same(at, at)).count();
    let end = (0..most - start).take_while(|&at| same(old.len() - 1 - at, new.len() - 1 - at)).count();
    let (rows, columns) = (old.len() - start - end, new.len() - start - end);
    let mut kept: Vec<Option<usize>> = (0..new.len())
        .map(|at| match at {
            at if at < start => Some(at),
            at if at >= new.len() - end => Some(at + old.len() - new.len()),
            _ => None,
        })
        .collect();
    if rows.saturating_mul(columns) > MAX_COMPARED {
        return kept;
    }
    // The longest from each pair on, a row and a column of nothing after the last.
    let width = columns + 1;
    let mut longest = vec![0u32; (rows + 1) * width];
    for row in (0..rows).rev() {
        for column in (0..columns).rev() {
            longest[row * width + column] = if same(start + row, start + column) {
                longest[(row + 1) * width + column + 1] + 1
            } else {
                longest[(row + 1) * width + column].max(longest[row * width + column + 1])
            };
        }
    }
    let (mut row, mut column) = (0, 0);
    while row < rows && column < columns {
        if same(start + row, start + column) {
            kept[start + column] = Some(start + row);
            row += 1;
            column += 1;
        } else if longest[(row + 1) * width + column] >= longest[row * width + column + 1] {
            row += 1;
        } else {
            column += 1;
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::git::tests::TestRepo;
    use std::fs::Permissions;
    use std::os::unix::fs::symlink;

    fn repo(name: &str, text: &str) -> TestRepo {
        let test = TestRepo::new(&format!("edit-{name}"));
        std::fs::create_dir_all(test.repo.join("src")).unwrap();
        std::fs::write(test.repo.join("src/a.txt"), text).unwrap();
        test
    }

    fn now(test: &TestRepo) -> String {
        std::fs::read_to_string(test.repo.join("src/a.txt")).unwrap()
    }

    fn save(test: &TestRepo, text: &str, expected: &str) -> Result<FileSave, String> {
        write(&test.repo, "src/a.txt".into(), text, expected, || ())
    }

    /// Files of a save that weren't cleaned up, in the worktree or next to it.
    fn left_over(test: &TestRepo) -> Vec<String> {
        [test.repo.join("src"), test.repo.clone(), test.repo.parent().unwrap().to_path_buf()]
            .iter()
            .flat_map(|folder| std::fs::read_dir(folder).unwrap())
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".vixen-"))
            .collect()
    }

    #[test]
    fn a_save_changes_the_file_and_keeps_its_permissions() {
        let test = repo("saves", "one\n");
        let file = test.repo.join("src/a.txt");
        std::fs::set_permissions(&file, Permissions::from_mode(0o755)).unwrap();
        let save = save(&test, "two\n", "one\n").unwrap();
        assert_eq!((save.saved, save.file.text.as_deref()), (true, Some("two\n")));
        assert_eq!(now(&test), "two\n");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(left_over(&test).is_empty(), "{:?}", left_over(&test));
    }

    #[test]
    fn a_save_over_a_change_the_user_did_not_see_is_refused_with_what_is_there_now() {
        let test = repo("stale", "the agent's\n");
        let save = save(&test, "mine\n", "one\n").unwrap();
        assert_eq!((save.saved, save.file.text.as_deref()), (false, Some("the agent's\n")));
        assert_eq!(now(&test), "the agent's\n");
        assert!(left_over(&test).is_empty());
    }

    #[test]
    fn an_agent_writing_at_the_moment_of_the_save_keeps_its_text() {
        let test = repo("meanwhile", "one\n");
        let file = test.repo.join("src/a.txt");
        // In place, and as a new file renamed over it.
        let in_place: &dyn Fn() = &|| std::fs::write(&file, "the agent's\n").unwrap();
        let renamed: &dyn Fn() = &|| {
            std::fs::write(test.root.join("theirs"), "the agent's\n").unwrap();
            std::fs::rename(test.root.join("theirs"), &file).unwrap();
        };
        for agent_writes in [in_place, renamed] {
            std::fs::write(&file, "one\n").unwrap();
            let save = write(&test.repo, "src/a.txt".into(), "mine\n", "one\n", agent_writes).unwrap();
            assert_eq!((save.saved, save.file.text.as_deref()), (false, Some("the agent's\n")));
            assert_eq!(now(&test), "the agent's\n");
            assert!(left_over(&test).is_empty());
        }
    }

    #[test]
    fn an_agent_writing_twice_during_the_save_keeps_its_newest_text() {
        let test = repo("twice", "first\n");
        let file = test.repo.join("src/a.txt");
        let new = Replacement::write(&test.root, "a", 0o644, |file| file.write_all(b"mine\n")).unwrap();
        let exchanged = std::cell::Cell::new(0);
        let exchange = |new: &Replacement, target: &Path| {
            new.exchange(target)?;
            exchanged.set(exchanged.get() + 1);
            // It writes again while the user's text is in place.
            if exchanged.get() == 1 { std::fs::write(target, "second\n") } else { Ok(()) }
        };
        assert!(!put(new, &file, b"mine\n", b"one\n", exchange).unwrap());
        assert_eq!(now(&test), "second\n");
        assert!(left_over(&test).is_empty());
    }

    #[test]
    fn a_deleted_file_is_not_made_again() {
        let test = repo("deleted", "one\n");
        let file = test.repo.join("src/a.txt");
        let during = write(&test.repo, "src/a.txt".into(), "mine\n", "one\n", || std::fs::remove_file(&file).unwrap()).unwrap();
        assert!(!during.saved && during.file.text.is_none() && !file.exists(), "deleted while it was saved");
        let after = save(&test, "mine\n", "one\n").unwrap();
        assert!(!after.saved && after.file.problem.unwrap().contains("isn't in this task's files") && !file.exists());
        assert!(left_over(&test).is_empty());
    }

    #[test]
    fn a_disk_that_cannot_exchange_files_still_gets_a_checked_save() {
        let test = repo("no-exchange", "one\n");
        let file = test.repo.join("src/a.txt");
        let unsupported = |_: &Replacement, _: &Path| Err(std::io::Error::from_raw_os_error(libc::ENOTSUP));
        let new = || Replacement::write(&test.root, "a", 0o644, |file| file.write_all(b"mine\n")).unwrap();
        assert!(!put(new(), &file, b"mine\n", b"other\n", unsupported).unwrap());
        assert_eq!(now(&test), "one\n");
        assert!(put(new(), &file, b"mine\n", b"one\n", unsupported).unwrap());
        assert_eq!(now(&test), "mine\n");
        std::fs::remove_file(&file).unwrap();
        assert!(!put(new(), &file, b"mine\n", b"mine\n", unsupported).unwrap() && !file.exists());
    }

    #[test]
    fn a_save_that_fails_leaves_the_old_file_and_nothing_else() {
        let test = repo("failed", "one\n");
        // The new file is written, but can't take the old one's place.
        let folder = test.repo.join("src");
        std::fs::set_permissions(&folder, Permissions::from_mode(0o555)).unwrap();
        let result = save(&test, "two\n", "one\n");
        std::fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();
        assert!(result.unwrap_err().starts_with("Couldn't save “src/a.txt”"));
        assert_eq!(now(&test), "one\n");
        assert!(left_over(&test).is_empty());

        std::fs::set_permissions(folder.join("a.txt"), Permissions::from_mode(0o444)).unwrap();
        assert!(save(&test, "two\n", "one\n").unwrap_err().contains("read-only"));
        assert_eq!(now(&test), "one\n");
    }

    #[test]
    fn nothing_outside_the_worktree_changes_not_through_links_either_nor_gits_own_files() {
        let test = repo("outside", "one\n");
        let secret = test.root.join("secret.txt");
        std::fs::write(&secret, "one\n").unwrap();
        symlink(&secret, test.repo.join("link.txt")).unwrap();
        symlink(&test.root, test.repo.join("up")).unwrap();
        let full = secret.display().to_string();
        for path in ["../secret.txt", "src/../../secret.txt", "link.txt", "up/secret.txt", &full] {
            let refused = write(&test.repo, path.into(), "mine\n", "one\n", || ()).unwrap();
            assert!(!refused.saved && refused.file.text.is_none(), "{path}");
        }
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "one\n");
        // A folder swapped for a link while it's saved.
        let folder = test.repo.join("src");
        let swapped = write(&test.repo, "src/a.txt".into(), "mine\n", "one\n", || {
            std::fs::rename(&folder, test.repo.join("moved")).unwrap();
            std::fs::write(test.root.join("a.txt"), "outside\n").unwrap();
            symlink(&test.root, &folder).unwrap();
        });
        assert!(!swapped.unwrap().saved);
        assert_eq!(std::fs::read_to_string(test.root.join("a.txt")).unwrap(), "outside\n");

        let config = std::fs::read_to_string(test.repo.join(".git/config")).unwrap();
        for path in [".git/config", ".GIT/config"] {
            assert!(write(&test.repo, path.into(), "mine\n", &config, || ()).unwrap_err().contains("git's own"));
        }
        assert_eq!(std::fs::read_to_string(test.repo.join(".git/config")).unwrap(), config);
    }

    #[test]
    fn only_text_small_enough_to_show_whole_is_saved() {
        let test = repo("kinds", "one\n");
        let file = test.repo.join("src/a.txt");
        let large = "x".repeat(usize::try_from(MAX_FILE_BYTES).unwrap() + 1);
        for bytes in [&b"\x89P\0\x01"[..], &b"na\xefve\n"[..], large.as_bytes()] {
            std::fs::write(&file, bytes).unwrap();
            let refused = save(&test, "mine\n", "one\n").unwrap();
            assert!(!refused.saved && refused.file.problem.is_some());
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
        }
        std::fs::write(&file, "one\n").unwrap();
        assert!(save(&test, &large, "one\n").unwrap_err().contains("512 KB"));
        assert!(save(&test, "a\0b", "one\n").is_err());
        assert_eq!(now(&test), "one\n");
    }

    #[test]
    fn line_endings_and_the_last_newline_stay_as_they_were() {
        for (old, typed, new) in [
            ("a\r\nb\r\n", "a\nB\nc\n", "a\r\nB\r\nc\r\n"),
            ("a\r\nb", "a\nB", "a\r\nB"),
            ("a\nb", "a\nB", "a\nB"),
            ("a\nb\n", "a\nB\n", "a\nB\n"),
            ("a\rb\r", "a\nB\n", "a\rB\r"),
            ("one line", "one\ntwo\n", "one\ntwo\n"),
            // Several kinds: each line that was there keeps its own.
            ("a\r\nb\nc\r\nd\ne\r\n", "a\nx\nb\nc\nD\ne\n", "a\r\nx\r\nb\nc\r\nD\r\ne\r\n"),
            ("a\r\nb\nc\r\n", "", ""),
            ("\u{feff}a\r\n", "\u{feff}b\n", "\u{feff}b\r\n"),
        ] {
            assert_eq!(with_endings_of(old, typed), new, "{old:?} to {typed:?}");
        }
        // Opened and saved without a change, even a jumble isn't written.
        let jumble = "a\r\nb\nc\rd\n\r\n\ne";
        assert_eq!(with_endings_of(jumble, "a\nb\nc\nd\n\n\ne"), jumble);
    }

    #[test]
    fn of_saves_at_once_with_an_agent_writing_too_no_version_is_lost_unseen() {
        let test = repo("race", "0\n");
        let file = test.repo.join("src/a.txt");
        // The agent writes whole new versions, each once; saves only ever replace what they expect.
        for round in 0..40 {
            std::fs::write(&file, "0\n").unwrap();
            let mine = std::thread::scope(|scope| {
                let agent = scope.spawn(|| {
                    let theirs = test.root.join("theirs");
                    std::fs::write(&theirs, "agent\n").unwrap();
                    std::fs::rename(&theirs, &file).unwrap();
                });
                let mine = save(&test, "mine\n", "0\n").unwrap();
                agent.join().unwrap();
                mine
            });
            // Whether it came before or after the save, the agent's version is what's there.
            assert_eq!(now(&test), "agent\n", "round {round}: {mine:?}");
        }
        assert!(left_over(&test).is_empty());
    }

    #[test]
    fn the_agent_is_told_of_each_edited_file_once_beside_what_else_waits() {
        let one = with_edit(None, "a.txt");
        assert_eq!(one, format!("{EDITED}`a.txt`{LOOK_AGAIN}"));
        assert_eq!(with_edit(Some(one.clone()), "a.txt"), one);
        let two = with_edit(Some(format!("[Vixen] Restored.\n\n{one}")), "b.txt");
        assert_eq!(two, format!("[Vixen] Restored.\n\n{EDITED}`b.txt`, `a.txt`{LOOK_AGAIN}"));
        let edits = &two["[Vixen] Restored.\n\n".len()..];
        assert_eq!(with_edits_of(None, Some(&two)).as_deref(), Some(edits));
        assert_eq!(with_edits_of(Some("A summary.".into()), Some(&two)), Some(format!("A summary.\n\n{edits}")));
        assert_eq!(with_edits_of(Some("A summary.".into()), Some("[Vixen] Restored.")).as_deref(), Some("A summary."));
        assert_eq!(with_edits_of(None, None), None);
    }
}

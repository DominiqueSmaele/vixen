//! The files a task's replies name: finding the ones that exist, and reading one to show beside
//! the conversation. Only files inside the task's folder, never through a link out of it.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use super::{AgentManager, git};
use crate::code_map::{self, Content};

/// The most names looked up at once: more than any conversation shows at a time.
const MAX_NAMES: usize = 500;
/// The largest file shown beside the conversation, and so the largest edited there.
pub(super) const MAX_SHOWN_BYTES: usize = 512 * 1024;

/// Why a larger file isn't shown.
const TOO_LARGE: &str = "This file is too large to show here.";

/// One of the task's files as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct AgentFile {
    pub path: String,
    /// Null when it can't be shown as text; `problem` says why.
    pub text: Option<String>,
    pub problem: Option<String>,
}

impl AgentManager {
    /// For each name a reply gives a file, the file's path in the task's folder; null when there's
    /// no such file, or several it could be.
    pub async fn find_files(&self, id: &str, names: Vec<String>) -> Result<Vec<Option<String>>, String> {
        let (folder, project) = self.files_folder(id)?;
        tokio::task::spawn_blocking(move || find(&folder, &project, &names)).await.map_err(|e| e.to_string())
    }

    /// The task's file at `path`, to show.
    pub async fn read_file(&self, id: &str, path: String) -> Result<AgentFile, String> {
        let (folder, _) = self.files_folder(id)?;
        tokio::task::spawn_blocking(move || read(&folder, path)).await.map_err(|e| e.to_string())
    }

    /// Where the task's file at `path` is on disk, to open in another app.
    pub fn file_on_disk(&self, id: &str, path: &str) -> Result<PathBuf, String> {
        let (folder, _) = self.files_folder(id)?;
        let root = folder.canonicalize().map_err(|_| gone(path))?;
        existing(&root, Path::new(path)).map(|path| root.join(path)).ok_or_else(|| gone(path))
    }

    /// The folder the task works in, and its project's: the same while it only reads.
    fn files_folder(&self, id: &str) -> Result<(PathBuf, PathBuf), String> {
        let agent = self.agent(id)?;
        let project = self.project(&agent.project_id)?.path;
        Ok((if agent.looking { project.clone() } else { agent.worktree }, project))
    }
}

fn gone(path: &str) -> String {
    format!("“{path}” isn't in this task's files any more.")
}

/// `path` when it is a regular file inside `root`, which is a real path.
fn existing(root: &Path, path: &Path) -> Option<String> {
    let plain = !path.as_os_str().is_empty() && path.components().all(|part| matches!(part, Component::Normal(_)));
    let full = root.join(path);
    let inside = plain && full.symlink_metadata().is_ok_and(|meta| meta.is_file()) && full.canonicalize().is_ok_and(|real| real.starts_with(root));
    if inside { path.to_str().map(String::from) } else { None }
}

fn find(folder: &Path, project: &Path, names: &[String]) -> Vec<Option<String>> {
    let Ok(root) = folder.canonicalize() else { return vec![None; names.len()] };
    let mut listed: Option<Vec<String>> = None;
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            if index >= MAX_NAMES {
                return None;
            }
            let named = Path::new(name);
            // Agents also name files by their full path, in the worktree or in the project.
            let path = [folder, &root, project].iter().find_map(|start| named.strip_prefix(start).ok()).unwrap_or(named);
            let path: PathBuf = path.components().filter(|part| !matches!(part, Component::CurDir)).collect();
            if let Some(found) = existing(&root, &path) {
                return Some(found);
            }
            if path.is_absolute() {
                return None;
            }
            // Only the end of its path, such as `web.php`: the one file that ends so.
            let files = listed.get_or_insert_with(|| list(folder));
            let end = format!("/{}", path.to_str()?);
            let mut ending = files.iter().filter(|file| file.ends_with(&end));
            let only = ending.next().filter(|_| ending.next().is_none())?;
            existing(&root, Path::new(only))
        })
        .collect()
}

/// The folder's files, those git ignores left out.
fn list(folder: &Path) -> Vec<String> {
    let files = git::run(folder, &["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--deduplicate"]).unwrap_or_default();
    files.split('\0').filter(|file| !file.is_empty()).map(String::from).collect()
}

/// A file that went since is an answer too: the agent may delete one while it shows.
pub(super) fn read(folder: &Path, path: String) -> AgentFile {
    let problem = |problem: &str| (None, Some(problem.to_string()));
    let content = match folder.canonicalize() {
        Ok(root) if existing(&root, Path::new(&path)).is_some() => code_map::read_inside(folder, &root, &path),
        _ => Content::Unreadable,
    };
    let (text, problem) = match content {
        Content::Unreadable => problem(&gone(&path)),
        Content::TooBig => problem(TOO_LARGE),
        Content::Text(bytes) if bytes.len() > MAX_SHOWN_BYTES => problem(TOO_LARGE),
        Content::Text(bytes) if bytes.contains(&0) => problem("This file isn't text."),
        Content::Text(bytes) => match String::from_utf8(bytes) {
            Ok(text) => (Some(text), None),
            Err(_) => problem("This file isn't text."),
        },
    };
    AgentFile { path, text, problem }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::git::tests::TestRepo;

    fn repo(name: &str) -> TestRepo {
        let test = TestRepo::new(name);
        for (path, text) in [("routes/web.php", "<?php\n"), ("app/a/Same.php", "a"), ("app/b/Same.php", "b"), (".env", "KEY=1\n")] {
            let file = test.repo.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        test
    }

    fn found(test: &TestRepo, name: &str) -> Option<String> {
        find(&test.repo, &test.repo, &[name.to_string()]).remove(0)
    }

    #[test]
    fn a_file_is_found_by_its_path_its_full_path_or_the_only_name_it_can_be() {
        let test = repo("files-found");
        let full = test.repo.join("routes/web.php").display().to_string();
        for name in ["routes/web.php", "./routes/web.php", "web.php", &full] {
            assert_eq!(found(&test, name).as_deref(), Some("routes/web.php"), "{name}");
        }
        assert_eq!(found(&test, ".env").as_deref(), Some(".env"));
        assert_eq!(found(&test, "a/Same.php").as_deref(), Some("app/a/Same.php"));
        assert_eq!(found(&test, "Same.php"), None, "it could be either");
        assert_eq!(found(&test, "eb.php"), None, "only whole names");
        for name in ["missing.php", "routes", "/ping", ""] {
            assert_eq!(found(&test, name), None, "{name}");
        }
    }

    #[test]
    fn a_worktrees_file_is_found_by_its_path_in_the_project() {
        let (project, worktree) = (repo("files-project"), repo("files-worktree"));
        let named = project.repo.join("routes/web.php").display().to_string();
        assert_eq!(find(&worktree.repo, &project.repo, &[named]), [Some("routes/web.php".to_string())]);
    }

    #[test]
    fn nothing_outside_the_folder_is_found_or_read_not_through_links_either() {
        let test = repo("files-outside");
        std::fs::write(test.root.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(test.root.join("secret.txt"), test.repo.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&test.root, test.repo.join("up")).unwrap();
        let full = test.root.join("secret.txt").display().to_string();
        for name in ["../secret.txt", "routes/../../secret.txt", "link.txt", "up/secret.txt", &full] {
            assert_eq!(found(&test, name), None, "{name}");
            let file = read(&test.repo, name.to_string());
            assert!(file.text.is_none() && file.problem.unwrap().contains("isn't in this task's files"), "{name}");
        }
    }

    #[test]
    fn a_file_that_isnt_text_says_so_instead_of_showing() {
        let test = repo("files-read");
        std::fs::write(test.repo.join("logo.png"), [0x89, b'P', 0, 1]).unwrap();
        assert_eq!(read(&test.repo, "routes/web.php".into()).text.as_deref(), Some("<?php\n"));
        let picture = read(&test.repo, "logo.png".into());
        assert_eq!((picture.text, picture.problem.as_deref()), (None, Some("This file isn't text.")));
    }

    #[test]
    fn a_file_larger_than_is_shown_says_so_though_the_code_map_reads_it() {
        let test = repo("files-large");
        std::fs::write(test.repo.join("most.rs"), "x".repeat(MAX_SHOWN_BYTES)).unwrap();
        std::fs::write(test.repo.join("large.rs"), "x".repeat(MAX_SHOWN_BYTES + 1)).unwrap();
        assert_eq!(read(&test.repo, "most.rs".into()).problem, None);
        let large = read(&test.repo, "large.rs".into());
        assert_eq!((large.text, large.problem.as_deref()), (None, Some("This file is too large to show here.")));
    }
}

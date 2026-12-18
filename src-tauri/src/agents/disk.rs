//! How much disk tasks take, and clearing out tasks archived long ago. A task's worktree
//! holds its own copy of the project with the dependency folders copied in, so it grows
//! quietly; folders under the worktree root that no task owns any more are counted too.

use super::{AgentManager, Role, Stamp};
use serde::Serialize;
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What one task, or a folder no task owns, takes on disk.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TaskSize {
    /// None for a folder under the worktree root that no task owns.
    pub id: Option<String>,
    pub title: String,
    pub project_id: Option<String>,
    /// Its worktree, or the folder no task owns.
    pub path: String,
    pub archived: bool,
    /// Its worktree and the images in its conversation, as allocated on disk.
    #[ts(type = "number")]
    pub bytes: u64,
}

/// What clearing out old archived tasks did.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CleanUp {
    pub removed: usize,
    /// A sentence to show when a task's teardown or removal went wrong.
    pub warning: Option<String>,
}

/// The space a folder takes on disk: allocated blocks, each hard-linked file once, links not
/// followed. A file cloned on APFS counts in full here, though it shares its blocks with the
/// original until one of them changes.
pub fn folder_size(folder: &Path) -> u64 {
    let mut total = 0;
    let mut seen = HashSet::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.nlink() > 1 && !meta.is_dir() && !seen.insert((meta.dev(), meta.ino())) {
            continue;
        }
        total += meta.blocks() * 512;
        if meta.is_dir()
            && let Ok(entries) = std::fs::read_dir(&path)
        {
            pending.extend(entries.filter_map(|entry| entry.ok().map(|entry| entry.path())));
        }
    }
    total
}

/// The folders two levels under the worktree root (project, then task) that no task owns.
fn unowned_folders(root: &Path, owned: &HashSet<PathBuf>) -> Vec<PathBuf> {
    let children = |folder: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(folder).map(|entries| entries.filter_map(|entry| entry.ok().map(|entry| entry.path())).filter(|path| path.is_dir()).collect()).unwrap_or_default()
    };
    children(root).iter().flat_map(|project| children(project)).filter(|folder| !owned.contains(&folder.canonicalize().unwrap_or_else(|_| folder.clone()))).collect()
}

/// The milliseconds `days` days before `now`.
fn days_before(now: Stamp, days: u32) -> i64 {
    now.millis() - i64::from(days) * 86_400_000
}

impl AgentManager {
    /// What each task takes on disk, largest first, with the folders under the worktree root
    /// that no task owns. Tasks that take nothing are left out.
    pub async fn task_sizes(&self) -> Result<Vec<TaskSize>, String> {
        // A task's own worktree; a reviewer works in its author's, a task only looking has none.
        let tasks: Vec<(TaskSize, Option<PathBuf>, PathBuf)> = self
            .agents
            .lock()
            .unwrap()
            .values()
            .map(|saved| {
                let agent = &saved.agent;
                let own = agent.role != Role::Reviewer && !agent.looking && agent.archived.is_none() && !agent.base_commit.is_empty();
                let size = TaskSize {
                    id: Some(agent.id.clone()),
                    title: agent.title.clone(),
                    project_id: Some(agent.project_id.clone()),
                    path: agent.worktree.display().to_string(),
                    archived: agent.archived.is_some(),
                    bytes: 0,
                };
                (size, own.then(|| agent.worktree.clone()), self.attachments_dir(&agent.id))
            })
            .collect();
        // Canonical, as the tasks' worktrees are, so one folder reads the same everywhere.
        let root = self.worktree_root().canonicalize().unwrap_or_else(|_| self.worktree_root().to_path_buf());
        tokio::task::spawn_blocking(move || {
            let owned: HashSet<PathBuf> = tasks.iter().map(|(size, _, _)| PathBuf::from(&size.path)).map(|path| path.canonicalize().unwrap_or(path)).collect();
            let mut sizes: Vec<TaskSize> =
                tasks.into_iter().map(|(size, worktree, images)| TaskSize { bytes: worktree.map_or(0, |folder| folder_size(&folder)) + folder_size(&images), ..size }).collect();
            sizes.extend(unowned_folders(&root, &owned).into_iter().map(|folder| TaskSize {
                id: None,
                title: folder.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default(),
                project_id: None,
                path: folder.display().to_string(),
                archived: false,
                bytes: folder_size(&folder),
            }));
            sizes.retain(|size| size.bytes > 0);
            sizes.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.title.cmp(&b.title)));
            sizes
        })
        .await
        .map_err(|e| e.to_string())
    }

    /// The archived tasks archived more than `days` days ago.
    fn archived_before(&self, days: u32) -> Vec<String> {
        let before = days_before(Stamp::now(), days);
        self.agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.parent_id.is_none() && saved.agent.archived.as_ref().is_some_and(|archived| archived.at.millis() < before))
            .map(|saved| saved.agent.id.clone())
            .collect()
    }

    /// Delete the tasks archived more than `days` days ago, as Delete does one: their
    /// branches, conversations and images go. One that fails doesn't stop the others.
    pub async fn clean_up_archived(&self, days: u32) -> CleanUp {
        let mut removed = 0;
        let mut warnings = Vec::new();
        for id in self.archived_before(days) {
            match self.discard(&id).await {
                Ok(warning) => {
                    removed += 1;
                    warnings.extend(warning);
                }
                Err(error) => warnings.push(error),
            }
        }
        CleanUp { removed, warning: (!warnings.is_empty()).then(|| warnings.join(" ")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-disk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_folders_size_counts_what_is_in_it_and_a_hard_linked_file_once() {
        let dir = folder("size");
        let empty = folder_size(&dir);
        std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        std::fs::write(dir.join("node_modules/pkg/index.js"), vec![b'x'; 100_000]).unwrap();
        let one = folder_size(&dir);
        assert!(one >= empty + 100_000, "{one} counts the file");
        std::fs::hard_link(dir.join("node_modules/pkg/index.js"), dir.join("again.js")).unwrap();
        std::os::unix::fs::symlink(dir.join("node_modules"), dir.join("link")).unwrap();
        let linked = folder_size(&dir);
        assert!(linked < one + 50_000, "a hard link and a symlink add next to nothing: {one} then {linked}");
        assert_eq!(folder_size(&dir.join("gone")), 0);
    }

    #[test]
    fn folders_no_task_owns_are_found_two_levels_down() {
        let root = folder("unowned");
        std::fs::create_dir_all(root.join("shop/fix-login")).unwrap();
        std::fs::create_dir_all(root.join("shop/old-task")).unwrap();
        std::fs::write(root.join("shop/stray.txt"), "").unwrap();
        let owned = HashSet::from([root.join("shop/fix-login").canonicalize().unwrap()]);
        let found = unowned_folders(&root, &owned);
        assert_eq!(found, vec![root.join("shop/old-task")]);
    }

    #[test]
    fn thirty_days_before_is_counted_in_whole_days() {
        let now = Stamp::from_millis(100 * 86_400_000).unwrap();
        assert_eq!(days_before(now, 30), 70 * 86_400_000);
    }
}

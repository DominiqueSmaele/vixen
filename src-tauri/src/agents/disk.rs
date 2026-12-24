//! How much disk tasks take, and clearing out tasks archived long ago. A task's worktree
//! holds its own copy of the project with the dependency folders copied in, so it grows
//! quietly; folders under the worktree root that no task owns any more are counted too, and
//! removed by themselves when nothing in them would be lost.
//!
//! The installed Vixen and its debug build keep their worktrees under the same root, and
//! neither knows the other's tasks: a folder counts as left over only when no task of either
//! owns it. A Vixen started on another data folder has a worktree root of its own (see
//! `config::worktree_root`), so it never mistakes their tasks for leftovers.

use super::{AgentManager, Role, Stamp, git};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a folder no task owns must have been left alone before Vixen removes it by itself,
/// so a worktree still being set up for a new task is never taken for a leftover.
const LEFT_ALONE: Duration = Duration::from_hours(1);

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
    /// For a folder no task here owns: the other build of Vixen with a task in it, whose title
    /// `title` then is. None for a folder left over.
    pub kept_by: Option<String>,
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
/// followed. A file cloned on APFS counts only what it no longer shares with the original, as
/// the build output Vixen clones into a worktree would count in full many times over.
pub fn folder_size(folder: &Path) -> u64 {
    let mut total = 0;
    let mut seen = HashSet::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.nlink() > 1 && !meta.is_dir() && !seen.insert((meta.dev(), meta.ino())) {
            continue;
        }
        total += if meta.is_file() { private_bytes(&path).unwrap_or(meta.blocks() * 512) } else { meta.blocks() * 512 };
        if meta.is_dir()
            && let Ok(entries) = std::fs::read_dir(&path)
        {
            pending.extend(entries.filter_map(|entry| entry.ok().map(|entry| entry.path())));
        }
    }
    total
}

/// What a file takes on APFS that no clone of it shares. None where the disk can't tell.
fn private_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    #[repr(C, packed(4))]
    struct Answer {
        length: u32,
        private: libc::off_t,
    }
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut asked =
        libc::attrlist { bitmapcount: libc::ATTR_BIT_MAP_COUNT, reserved: 0, commonattr: 0, volattr: 0, dirattr: 0, fileattr: 0, forkattr: libc::ATTR_CMNEXT_PRIVATESIZE };
    let mut answer = Answer { length: 0, private: 0 };
    let size = std::mem::size_of::<Answer>();
    let options = libc::FSOPT_NOFOLLOW | libc::FSOPT_ATTR_CMN_EXTENDED;
    // `path` is a C string, and `answer` a buffer of `size` bytes, both alive through the call.
    let status = unsafe { libc::getattrlist(path.as_ptr(), (&raw mut asked).cast(), (&raw mut answer).cast(), size, options) };
    let Answer { length, private } = answer;
    // A disk without the attribute answers with only the length.
    (status == 0 && usize::try_from(length).is_ok_and(|length| length >= size)).then(|| u64::try_from(private).ok()).flatten()
}

/// The folders two levels under the worktree root (project, then task) that no task owns.
fn unowned_folders(root: &Path, owned: &HashSet<PathBuf>) -> Vec<PathBuf> {
    let children = |folder: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(folder).map(|entries| entries.filter_map(|entry| entry.ok().map(|entry| entry.path())).filter(|path| path.is_dir()).collect()).unwrap_or_default()
    };
    children(root).iter().flat_map(|project| children(project)).filter(|folder| !owned.contains(&folder.canonicalize().unwrap_or_else(|_| folder.clone()))).collect()
}

/// Vixen's other build (the installed app, or the debug build): its data folder, and its name
/// as the user knows it.
fn other_build(data_dir: &Path) -> Option<(PathBuf, &'static str)> {
    let name = data_dir.file_name()?.to_str()?;
    Some(match name.strip_suffix(".dev") {
        Some(installed) => (data_dir.with_file_name(installed), "the installed Vixen"),
        None => (data_dir.with_file_name(format!("{name}.dev")), "Vixen's debug build"),
    })
}

/// The worktrees of the other build's tasks, with their titles. None when one of its tasks
/// couldn't be read: then any folder may be one of them.
fn other_build_tasks(data_dir: &Path) -> Option<HashMap<PathBuf, String>> {
    #[derive(Deserialize)]
    struct Saved {
        agent: Owner,
    }
    #[derive(Deserialize)]
    struct Owner {
        title: String,
        worktree: PathBuf,
    }
    let Some((other, _)) = other_build(data_dir) else { return Some(HashMap::new()) };
    let entries = match std::fs::read_dir(other.join("agents")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(HashMap::new()),
        Err(_) => return None,
    };
    let mut tasks = HashMap::new();
    for entry in entries {
        let path = entry.ok()?.path();
        if !super::is_task_file(&path) {
            continue;
        }
        let saved: Saved = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
        let worktree = saved.agent.worktree.canonicalize().unwrap_or(saved.agent.worktree);
        tasks.insert(worktree, saved.agent.title);
    }
    Some(tasks)
}

/// Whether the data folder holds a task file that isn't one of the tasks `loaded`: one this
/// Vixen couldn't read, such as one a newer Vixen wrote.
fn has_unread_tasks(data_dir: &Path, loaded: &HashSet<String>) -> bool {
    std::fs::read_dir(data_dir.join("agents"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| super::is_task_file(path))
        .any(|path| path.file_stem().is_some_and(|id| !loaded.contains(id.to_string_lossy().as_ref())))
}

/// The repository a folder is a linked worktree of; None for anything else, a repository's own
/// folder included.
fn worktree_repo(folder: &Path) -> Option<PathBuf> {
    if !folder.join(".git").is_file() {
        return None;
    }
    let common = git::run(folder, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    Path::new(common.trim()).parent().map(Path::to_path_buf)
}

/// Remove a folder no task owns when nothing in it would be lost: an empty folder, or a
/// worktree without uncommitted changes, whose commits stay on a branch.
fn remove_if_nothing_lost(folder: &Path) -> bool {
    if std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none()) {
        return std::fs::remove_dir(folder).is_ok();
    }
    let Some(repo) = worktree_repo(folder) else { return false };
    let clean = git::has_uncommitted_changes(folder).is_ok_and(|changed| !changed);
    // Commits made on a detached HEAD, as in the middle of a rebase, are on no branch: they'd go with it.
    let on_a_branch = git::run(folder, &["for-each-ref", "--count=1", "--contains", "HEAD", "refs/heads", "refs/remotes"]).is_ok_and(|refs| !refs.trim().is_empty());
    // Git isn't asked about changes inside submodules, so a worktree with any is kept.
    let no_submodules = git::has_submodules(folder).is_ok_and(|any| !any);
    clean && on_a_branch && no_submodules && git::remove_worktree_folder(&repo, folder).is_ok()
}

/// How long since the folder itself last changed.
fn left_alone_for(folder: &Path) -> Duration {
    std::fs::metadata(folder).and_then(|meta| meta.modified()).ok().and_then(|modified| modified.elapsed().ok()).unwrap_or_default()
}

/// The milliseconds `days` days before `now`.
fn days_before(now: Stamp, days: u32) -> i64 {
    now.millis() - i64::from(days) * 86_400_000
}

impl AgentManager {
    /// Every task's worktree, canonical, whether it has one now or not.
    fn task_worktrees(&self) -> HashSet<PathBuf> {
        self.agents.lock().unwrap().values().map(|saved| saved.agent.worktree.canonicalize().unwrap_or_else(|_| saved.agent.worktree.clone())).collect()
    }

    /// The worktree root, canonical, as the tasks' worktrees are.
    fn canonical_worktree_root(&self) -> PathBuf {
        self.worktree_root().canonicalize().unwrap_or_else(|_| self.worktree_root().to_path_buf())
    }

    /// Remove the folders under the worktree root that no task of either build owns, where
    /// nothing would be lost (see `remove_if_nothing_lost`). Returns how many went.
    pub async fn clear_leftover_folders(&self) -> usize {
        if !self.options.lock().unwrap().clear_leftover_folders {
            return 0;
        }
        let (root, owned, data_dir) = (self.canonical_worktree_root(), self.task_worktrees(), self.data_dir.clone());
        let ids: HashSet<String> = self.agents.lock().unwrap().keys().cloned().collect();
        tokio::task::spawn_blocking(move || {
            // A task file this Vixen couldn't read may own any folder: then none is cleared by itself.
            if has_unread_tasks(&data_dir, &ids) {
                return 0;
            }
            let Some(others) = other_build_tasks(&data_dir) else { return 0 };
            unowned_folders(&root, &owned)
                .into_iter()
                .filter(|folder| !others.contains_key(&folder.canonicalize().unwrap_or_else(|_| folder.clone())))
                .filter(|folder| left_alone_for(folder) >= LEFT_ALONE)
                .filter(|folder| remove_if_nothing_lost(folder))
                .count()
        })
        .await
        .unwrap_or(0)
    }

    /// Delete a folder under the worktree root that no task of either build owns, changes and
    /// all. A worktree's branch stays, with its commits.
    pub async fn delete_leftover_folder(&self, path: &Path) -> Result<(), String> {
        let (root, owned, data_dir) = (self.canonical_worktree_root(), self.task_worktrees(), self.data_dir.clone());
        let folder = path.canonicalize().map_err(|_| "That folder is already gone.".to_string())?;
        tokio::task::spawn_blocking(move || {
            if !unowned_folders(&root, &owned).iter().any(|candidate| candidate.canonicalize().is_ok_and(|candidate| candidate == folder)) {
                return Err("A task works in that folder. Delete the task instead.".to_string());
            }
            let name = other_build(&data_dir).map_or("Vixen's other build", |(_, name)| name);
            let Some(others) = other_build_tasks(&data_dir) else {
                return Err(format!(
                    "Vixen couldn't read the tasks of {name}, so it can't tell whether one works in that folder. Open it there, or delete the folder in Finder if you're sure."
                ));
            };
            if let Some(title) = others.get(&folder) {
                return Err(format!("“{title}” in {name} works in that folder. Delete the task there instead."));
            }
            match worktree_repo(&folder) {
                Some(repo) => git::remove_worktree_folder(&repo, &folder),
                None => std::fs::remove_dir_all(&folder).map_err(|e| format!("Couldn't delete {}: {e}", folder.display())),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// What each task takes on disk, largest first, with the folders under the worktree root
    /// that no task here owns. Tasks that take nothing are left out. Leftover folders that hold
    /// nothing to lose are removed first.
    pub async fn task_sizes(&self) -> Result<Vec<TaskSize>, String> {
        self.clear_leftover_folders().await;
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
                    kept_by: None,
                };
                (size, own.then(|| agent.worktree.clone()), self.attachments_dir(&agent.id))
            })
            .collect();
        let root = self.canonical_worktree_root();
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let others = other_build_tasks(&data_dir).unwrap_or_default();
            let other_name = other_build(&data_dir).map(|(_, name)| name.to_string());
            let owned: HashSet<PathBuf> = tasks.iter().map(|(size, _, _)| PathBuf::from(&size.path)).map(|path| path.canonicalize().unwrap_or(path)).collect();
            let mut sizes: Vec<TaskSize> =
                tasks.into_iter().map(|(size, worktree, images)| TaskSize { bytes: worktree.map_or(0, |folder| folder_size(&folder)) + folder_size(&images), ..size }).collect();
            sizes.extend(unowned_folders(&root, &owned).into_iter().map(|folder| {
                let other_task = others.get(&folder.canonicalize().unwrap_or_else(|_| folder.clone()));
                TaskSize {
                    id: None,
                    title: other_task.cloned().unwrap_or_else(|| folder.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()),
                    project_id: None,
                    path: folder.display().to_string(),
                    archived: false,
                    bytes: folder_size(&folder),
                    kept_by: other_task.and(other_name.clone()),
                }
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
        let agents = self.agents.lock().unwrap();
        agents
            .values()
            .filter(|saved| !super::archive::is_with_its_task(&agents, &saved.agent) && saved.agent.archived.as_ref().is_some_and(|archived| archived.at.millis() < before))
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
    fn a_cloned_file_counts_only_what_has_changed_since() {
        let (project, worktree) = (folder("clone-project"), folder("clone-worktree"));
        std::fs::write(project.join("libapp.rlib"), vec![b'x'; 4_000_000]).unwrap();
        assert!(folder_size(&project) >= 4_000_000, "a file no clone shares counts in full");
        let empty = folder_size(&worktree);
        let cloned = std::process::Command::new("/bin/cp").arg("-c").arg(project.join("libapp.rlib")).arg(&worktree).status().unwrap();
        assert!(cloned.success());
        let clone = folder_size(&worktree);
        assert!(clone < empty + 100_000, "a clone takes next to nothing: {empty} then {clone}");

        let mut file = std::fs::File::options().write(true).open(worktree.join("libapp.rlib")).unwrap();
        std::io::Write::write_all(&mut file, &vec![b'y'; 1_000_000]).unwrap();
        file.sync_all().unwrap();
        let changed = folder_size(&worktree);
        assert!((empty + 1_000_000..empty + 1_200_000).contains(&changed), "what changed counts: {empty} then {changed}");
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
    fn the_installed_vixen_and_its_debug_build_know_each_others_data_folder() {
        let installed = Path::new("/Users/me/Library/Application Support/be.vulpo.vixen");
        let debug = Path::new("/Users/me/Library/Application Support/be.vulpo.vixen.dev");
        assert_eq!(other_build(installed), Some((debug.to_path_buf(), "Vixen's debug build")));
        assert_eq!(other_build(debug), Some((installed.to_path_buf(), "the installed Vixen")));
    }

    #[test]
    fn an_unreadable_task_of_the_other_build_means_any_folder_may_be_its() {
        let root = folder("other-build");
        let data = root.join("data");
        assert_eq!(other_build_tasks(&data), Some(HashMap::new()), "no other build: nothing of its");
        std::fs::create_dir_all(root.join("data.dev/agents")).unwrap();
        std::fs::write(root.join("data.dev/agents/a1.json"), "{ not json").unwrap();
        assert_eq!(other_build_tasks(&data), None);
    }

    #[test]
    fn a_leftover_worktree_goes_and_its_branch_stays_whatever_its_prefix() {
        let test = super::super::git::tests::TestRepo::new("leftover-prefix");
        for branch in ["vixen/left", "ann/left", "left"] {
            let worktree = test.worktree("left");
            git::create_worktree(&test.repo, &worktree, branch, "main").unwrap();
            std::fs::write(worktree.join("work.txt"), "work\n").unwrap();
            assert!(!remove_if_nothing_lost(&worktree), "{branch}: its work isn't committed");
            git::commit_all(&worktree, "Work").unwrap();
            assert!(remove_if_nothing_lost(&worktree) && !worktree.exists(), "{branch}");
            assert!(git::has_branch(&test.repo, branch), "{branch}: its commits stay");
            git::run(&test.repo, &["branch", "--quiet", "-D", branch]).unwrap();
        }
    }

    #[test]
    fn a_leftover_worktree_with_commits_on_no_branch_is_kept() {
        let test = super::super::git::tests::TestRepo::new("leftover-detached");
        let worktree = test.worktree("left");
        git::create_worktree(&test.repo, &worktree, "vixen/left", "main").unwrap();
        git::run(&worktree, &["checkout", "--quiet", "--detach"]).unwrap();
        std::fs::write(worktree.join("only-here.txt"), "work\n").unwrap();
        git::commit_all(&worktree, "On no branch").unwrap();
        assert!(!remove_if_nothing_lost(&worktree), "its commit is on no branch");
        assert!(worktree.join("only-here.txt").exists());

        git::run(&worktree, &["checkout", "--quiet", "-B", "vixen/left"]).unwrap();
        assert!(remove_if_nothing_lost(&worktree), "on a branch, nothing is lost");
        assert!(!worktree.exists());
        assert!(git::has_branch(&test.repo, "vixen/left"));
    }

    #[test]
    fn a_leftover_worktree_with_new_files_is_kept_when_the_users_git_hides_untracked_files() {
        let test = super::super::git::tests::TestRepo::new("leftover-hidden");
        git::run(&test.repo, &["config", "status.showUntrackedFiles", "no"]).unwrap();
        let worktree = test.worktree("left");
        git::create_worktree(&test.repo, &worktree, "vixen/left", "main").unwrap();
        std::fs::write(worktree.join("only-here.txt"), "work\n").unwrap();
        assert!(!remove_if_nothing_lost(&worktree), "its new file isn't committed");
        assert!(worktree.join("only-here.txt").exists());

        std::fs::remove_file(worktree.join("only-here.txt")).unwrap();
        assert!(remove_if_nothing_lost(&worktree), "with nothing new in it, it goes");
    }

    #[test]
    fn a_leftover_worktree_with_a_submodule_checked_out_is_kept() {
        let test = super::super::git::tests::TestRepo::new("leftover-submodule");
        let worktree = test.worktree("left");
        git::create_worktree(&test.repo, &worktree, "vixen/left", "main").unwrap();
        let sub = worktree.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        git::run(&sub, &["init", "--quiet"]).unwrap();
        git::run(&sub, &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "--quiet", "--allow-empty", "-m", "Start"]).unwrap();
        git::commit_all(&worktree, "With a submodule").unwrap();
        std::fs::write(sub.join("only-here.txt"), "work\n").unwrap();

        assert!(!remove_if_nothing_lost(&worktree), "what's in the submodule is nowhere else");
        assert!(sub.join("only-here.txt").exists());
    }

    #[test]
    fn thirty_days_before_is_counted_in_whole_days() {
        let now = Stamp::from_millis(100 * 86_400_000).unwrap();
        assert_eq!(days_before(now, 30), 70 * 86_400_000);
    }
}

//! What tasks' branches are called: the prefix picked in Settings, then the task's title. Only
//! new branches get the prefix, so Vixen knows its own by the tasks they belong to, never by
//! the prefix picked now: the user may have branches that start the same.

use super::{Agent, AgentManager, Project, git};
use std::collections::HashSet;
use std::path::PathBuf;

/// What new branches start with unless Settings says otherwise. Every branch from before that
/// could be picked does, and nobody else's: such a branch is Vixen's, also without its task.
pub const DEFAULT_PREFIX: &str = "vixen/";
/// The longest prefix, in characters.
const MAX_PREFIX: usize = 50;
/// First parts of a name git or Vixen would take for something other than a local branch.
const NOT_BRANCHES: &[&str] = &["refs", "heads", "tags", "remotes", "origin"];
/// Names never given to a task's branch, whatever the prefix: new tasks start from the first
/// two, and a Mac's disk takes the last for git's own HEAD.
const RESERVED: &[&str] = &["main", "master", "head"];

/// Whether git takes branches that start with `prefix`; the error says what to change. Empty is
/// fine: branches are then called after their task alone.
pub fn check_prefix(prefix: &str) -> Result<(), String> {
    if prefix.chars().count() > MAX_PREFIX {
        return Err(format!("Keep the branch prefix to {MAX_PREFIX} characters."));
    }
    if !prefix.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) {
        return Err("Use only letters without accents, digits, dashes, underscores, dots and slashes in the branch prefix.".into());
    }
    let folders: Vec<&str> = parents(prefix).filter_map(|parent| parent.rsplit('/').next()).collect();
    let last = prefix.rsplit('/').next().unwrap_or_default();
    let refused = prefix.starts_with('-')
        || prefix.contains("..")
        || last.starts_with('.')
        || folders.iter().any(|folder| folder.is_empty() || folder.starts_with('.') || folder.to_ascii_lowercase().ends_with(".lock"));
    if refused {
        return Err(format!("Git doesn't take branches that start with “{prefix}”. Use a prefix such as “{DEFAULT_PREFIX}” or “ann/”."));
    }
    match folders.first().filter(|first| NOT_BRANCHES.contains(&first.to_ascii_lowercase().as_str())) {
        Some(first) => Err(format!("Names that start with “{first}/” mean something else to git. Choose another branch prefix.")),
        None => Ok(()),
    }
}

/// The part of a branch's name after its prefix, which has no slashes: what the task's folder,
/// database and mail are named after.
pub(super) fn slug(branch: &str) -> &str {
    branch.rsplit('/').next().unwrap_or(branch)
}

/// What the task's database, mail and cache are named after. A branch that was there before the task
/// can end in the same name as another one, such as `feature/login` and `bugfix/login`, so it gets
/// part of the task's id with it.
pub(super) fn own_name(agent: &Agent) -> String {
    let slug = slug(&agent.branch);
    if !agent.existing_branch {
        return slug.to_string();
    }
    let id = &agent.id;
    format!("{slug}-{}", id.get(id.len().saturating_sub(6)..).unwrap_or(id))
}

/// The names before each slash in `name`: `a` and `a/b` for `a/b/c`. Git keeps those as
/// folders, so none of them can be a branch as well.
fn parents(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('/').map(|(at, _)| &name[..at])
}

/// Whether Vixen made `agent`'s branch. A task that only looked, or never got its worktree, just
/// has the name set aside: a branch of that name is the user's, and is never deleted with it.
/// Nor is one that was there before the task.
pub(super) fn made_its_branch(agent: &Agent) -> bool {
    !agent.existing_branch && (agent.branch.starts_with(DEFAULT_PREFIX) || !agent.base_commit.is_empty() || agent.worktree.join(".git").exists())
}

/// Whether `branch` was made for a task: one of `of_tasks`, or an older one whose task is gone.
pub(super) fn is_vixens(branch: &str, of_tasks: &HashSet<String>) -> bool {
    branch.starts_with(DEFAULT_PREFIX) || of_tasks.contains(branch)
}

/// The names a new branch in a project can't take. In lower case, as a Mac's disk, where git
/// keeps branches as files, takes `Fix` and `fix` for the same.
#[derive(Default)]
struct Taken {
    /// Local branches, and names set aside for tasks of the project.
    branches: HashSet<String>,
    /// Tags and branches on remotes: a branch of the same name would be mistaken for them, or
    /// be pushed over them.
    others: HashSet<String>,
    /// What other tasks' folders, databases and mail are named after.
    slugs: HashSet<String>,
}

impl Taken {
    fn is_free(&self, branch: &str) -> bool {
        let branch = branch.to_ascii_lowercase();
        let folder = format!("{branch}/");
        !RESERVED.contains(&branch.as_str())
            && !self.slugs.contains(slug(&branch))
            && !self.others.contains(&branch)
            && !self.branches.contains(&branch)
            && !self.branches.iter().any(|other| other.starts_with(&folder))
            && !parents(&branch).any(|parent| self.branches.contains(parent))
    }
}

impl AgentManager {
    /// The branches made for tasks of project `id`, archived ones too, whatever their prefix.
    /// Not those that were there before their task: they stay the user's to pick.
    pub(super) fn task_branches(&self, id: &str) -> HashSet<String> {
        let agents = self.agents.lock().unwrap();
        agents
            .values()
            .map(|saved| &saved.agent)
            .filter(|agent| agent.project_id == id && !agent.base_commit.is_empty() && !agent.existing_branch)
            .map(|agent| agent.branch.clone())
            .collect()
    }

    /// The prefix new branches get, and the names they can't have in `project`; those set aside
    /// for the agent `own` are still free for it. An error when no branch can have the prefix.
    fn taken_names(&self, project: &Project, own: Option<&str>) -> Result<(String, Taken), String> {
        let prefix = self.options_for(&project.id).branch_prefix;
        let mut taken = Taken::default();
        for name in git::run(&project.path, &["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes", "refs/tags"])?.lines() {
            let name = name.trim().to_ascii_lowercase();
            if let Some(branch) = name.strip_prefix("refs/heads/") {
                taken.branches.insert(branch.to_string());
            } else if let Some(branch) = name.strip_prefix("refs/remotes/") {
                taken.others.extend(git::local_name(branch).map(str::to_string));
                taken.others.insert(branch.to_string());
            } else if let Some(tag) = name.strip_prefix("refs/tags/") {
                taken.others.insert(tag.to_string());
            }
        }
        for saved in self.agents.lock().unwrap().values().filter(|saved| Some(saved.agent.id.as_str()) != own) {
            let branch = saved.agent.branch.to_ascii_lowercase();
            taken.slugs.insert(slug(&branch).to_string());
            if saved.agent.project_id == project.id {
                taken.branches.insert(branch);
            }
        }
        if let Some(parent) = parents(&prefix).find(|parent| taken.branches.contains(&parent.to_ascii_lowercase())) {
            // As it's saved now, which is where the prefix came from.
            let own = self.project(&project.id).is_ok_and(|project| project.settings.defaults.own_prefix().is_some());
            let place = if own { "the project's settings" } else { "Settings, under Git" };
            return Err(format!(
                "{} has a branch called “{parent}”, so git can't make branches that start with “{parent}/”. Choose another branch prefix in {place}.",
                project.name
            ));
        }
        Ok((prefix, taken))
    }

    /// A branch name and folder for a new task, not used by another agent, a branch or a tag.
    /// Those set aside for agent `own`, renamed before its worktree is made, are still free for it.
    pub(super) fn free_branch(&self, project: &Project, slug: &str, own: Option<&str>) -> Result<(String, PathBuf), String> {
        let (prefix, taken) = self.taken_names(project, own)?;
        let own_folder = own.and_then(|id| self.with_agent(id, |saved| saved.agent.worktree.clone()).ok());
        let folder = self.worktree_root.join(git::slugify(&project.name));
        Ok(numbered(slug)
            .map(|name| (format!("{prefix}{name}"), folder.join(&name)))
            .find(|(branch, folder)| (own_folder.as_ref() == Some(folder) || !folder.exists()) && is_unused(project, &taken, branch))
            .expect("an unused branch name"))
    }

    /// An unused branch name for the agent `id`, which may keep the one set aside for it. Its
    /// folder stays as it is.
    pub(super) fn free_branch_name(&self, project: &Project, slug: &str, id: &str) -> Result<String, String> {
        let (prefix, taken) = self.taken_names(project, Some(id))?;
        Ok(numbered(slug).map(|name| format!("{prefix}{name}")).find(|branch| is_unused(project, &taken, branch)).expect("an unused branch name"))
    }
}

/// `slug`, then `slug-2`, `slug-3` and so on.
fn numbered(slug: &str) -> impl Iterator<Item = String> {
    (1..=u32::MAX).map(move |n| if n == 1 { slug.to_string() } else { format!("{slug}-{n}") })
}

/// Whether `branch` is free and means nothing else to git either, such as the start of a commit's hash.
fn is_unused(project: &Project, taken: &Taken, branch: &str) -> bool {
    taken.is_free(branch) && git::run(&project.path, &["rev-parse", "--verify", "--quiet", branch]).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_is_taken_only_when_git_takes_every_branch_that_starts_with_it() {
        let valid = |branch: &str| git::run(&std::env::temp_dir(), &["check-ref-format", "--branch", branch]).is_ok();
        for prefix in ["", "vixen/", "ann/", "ann-", "team/ann/", "v1.2/", "a_b", "x.", "Feature/", "a.lock-"] {
            assert_eq!(check_prefix(prefix), Ok(()), "{prefix}");
            assert!(valid(&format!("{prefix}fix-login")), "{prefix}");
        }
        for prefix in ["/", "/a", "a//", "-", "--force", ".a/", "a/.b", "a/.", "a..", "a.lock/", "a b/", "a~", "a^", "a:", "a?", "a*", "a[", "a\\", "a@{", "a\n", "a\u{7f}", "é/"]
        {
            let error = check_prefix(prefix).unwrap_err();
            assert!(error.contains("prefix") && error.ends_with('.'), "{prefix:?}: {error}");
        }
        for prefix in ["$(id)/", "`id`", "a;b", "a'b", "a\"b", "a&b"] {
            assert!(check_prefix(prefix).is_err(), "scripts read the name, so nothing a shell would run: {prefix}");
        }
        for prefix in ["refs/", "refs/heads/", "origin/", "Heads/", "tags/a/"] {
            assert!(check_prefix(prefix).unwrap_err().contains("mean something else"), "{prefix}");
        }
        assert_eq!(check_prefix("origins/"), Ok(()));
        assert!(check_prefix(&"a".repeat(51)).unwrap_err().contains("50 characters"));
    }

    #[test]
    fn names_that_clash_in_git_or_on_the_disk_are_taken() {
        let names = |names: &[&str]| names.iter().map(ToString::to_string).collect::<HashSet<String>>();
        let taken = Taken { branches: names(&["fix", "docs/old"]), others: names(&["v1", "theirs"]), slugs: names(&["cart"]) };
        for branch in ["fix", "Fix", "fix/login", "docs", "v1", "theirs", "cart", "ann/cart", "main", "master", "HEAD"] {
            assert!(!taken.is_free(branch), "{branch}");
        }
        for branch in ["fix-2", "docs/new", "docs-2", "ann/main", "v1/x"] {
            assert!(taken.is_free(branch), "{branch}");
        }
    }

    #[test]
    fn the_slug_of_a_branch_is_what_comes_after_its_last_slash() {
        assert_eq!((slug("vixen/fix-login"), slug("team/ann/fix-login"), slug("fix-login")), ("fix-login", "fix-login", "fix-login"));
    }
}

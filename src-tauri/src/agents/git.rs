//! The git plumbing behind agents: one worktree and branch per agent, a diff
//! against where it started, and commit → rebase → fast-forward → push to finish.

use std::path::Path;
use std::process::Command;

pub fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

pub fn is_repository(dir: &Path) -> bool {
    run(dir, &["rev-parse", "--show-toplevel"]).is_ok()
}

/// The local branches, most recently committed to first.
pub fn local_branches(repo: &Path) -> Result<Vec<String>, String> {
    let out = run(repo, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/heads"])?;
    Ok(out.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect())
}

/// The branch the main checkout is on; agents branch off it and merge back into it.
pub fn current_branch(repo: &Path) -> Result<String, String> {
    run(repo, &["symbolic-ref", "--short", "HEAD"])
        .map(|branch| branch.trim().to_string())
        .map_err(|_| "The project isn't on a branch (detached HEAD).".to_string())
}

/// Create `worktree` on a new `branch` from the tip of `base`, returning the commit it started from.
pub fn create_worktree(repo: &Path, worktree: &Path, branch: &str, base: &str) -> Result<String, String> {
    if let Some(parent) = worktree.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let worktree_arg = worktree.to_string_lossy();
    run(repo, &["worktree", "add", "-b", branch, &worktree_arg, base])?;
    Ok(run(worktree, &["rev-parse", "HEAD"])?.trim().to_string())
}

/// Everything the agent changed since `base_commit`: its commits, uncommitted edits and new files.
pub fn diff(worktree: &Path, base_commit: &str) -> Result<String, String> {
    // Intent-to-add makes new files show up in `git diff` without staging their content.
    run(worktree, &["add", "--all", "--intent-to-add"])?;
    run(worktree, &["diff", "--find-renames", "--no-color", base_commit])
}

/// The files the agent changed since `base_commit`, new ones included.
/// Only reads: it takes no lock, so it can run while the agent or a merge uses git.
pub fn changed_files(worktree: &Path, base_commit: &str) -> Result<Vec<String>, String> {
    let tracked = run(worktree, &["--no-optional-locks", "diff", "--name-only", "--no-renames", base_commit])?;
    let new = run(worktree, &["--no-optional-locks", "ls-files", "--others", "--exclude-standard"])?;
    let mut files: Vec<String> = tracked.lines().chain(new.lines()).map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// Where the worktree stands against its base branch: the commit they last shared, how many
/// commits the base branch has gained since `base_commit`, and the files those changed.
pub struct Standing {
    pub merge_base: String,
    pub behind: u32,
    pub base_files: Vec<String>,
}

pub fn standing(worktree: &Path, base_commit: &str, base_branch: &str) -> Result<Standing, String> {
    let merge_base = run(worktree, &["--no-optional-locks", "merge-base", "HEAD", base_branch])?.trim().to_string();
    // The branch took in its base since (a rebase or merge): count from there.
    let from = if !merge_base.is_empty() && merge_base != base_commit && run(worktree, &["merge-base", "--is-ancestor", base_commit, &merge_base]).is_ok() { merge_base.as_str() } else { base_commit };
    let behind = run(worktree, &["rev-list", "--count", &format!("{from}..{base_branch}")])?.trim().parse().unwrap_or(0);
    let files = run(worktree, &["diff", "--name-only", "--no-renames", from, base_branch])?;
    Ok(Standing { merge_base: from.to_string(), behind, base_files: files.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect() })
}

/// Put the worktree's work, committed or not, on top of `base_branch`. Uncommitted work is
/// committed for the rebase and uncommitted again after. On a conflict nothing changes and
/// the error names the files.
pub fn rebase_onto(worktree: &Path, base_branch: &str) -> Result<String, String> {
    let parked = commit_all(worktree, "Vixen: work in progress")?;
    let unpark = || {
        if parked {
            let _ = run(worktree, &["reset", "--mixed", "--quiet", "HEAD~1"]);
        }
    };
    if let Err(error) = run(worktree, &["rebase", base_branch]) {
        let conflicted = run(worktree, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
        let _ = run(worktree, &["rebase", "--abort"]);
        unpark();
        let files: Vec<&str> = conflicted.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        return Err(if files.is_empty() { format!("It conflicts with {base_branch}.\n\n{error}") } else { format!("It conflicts with {base_branch} in {}.", files.join(", ")) });
    }
    unpark();
    Ok(run(worktree, &["rev-parse", base_branch])?.trim().to_string())
}

/// Stage and commit everything; `false` when there was nothing to commit.
pub fn commit_all(worktree: &Path, message: &str) -> Result<bool, String> {
    run(worktree, &["add", "--all"])?;
    if run(worktree, &["diff", "--cached", "--quiet"]).is_ok() {
        return Ok(false);
    }
    run(worktree, &["commit", "--quiet", "-m", message])?;
    Ok(true)
}

/// Replay the agent's branch onto `target` and fast-forward the main checkout to it.
pub fn merge(repo: &Path, worktree: &Path, branch: &str, target: &str) -> Result<(), String> {
    let checked_out = current_branch(repo)?;
    if checked_out != target {
        return Err(format!(
            "The project is on '{checked_out}', not '{target}'. Switch back to '{target}' before merging."
        ));
    }

    if let Err(error) = run(worktree, &["rebase", target]) {
        let _ = run(worktree, &["rebase", "--abort"]);
        return Err(format!("The branch conflicts with '{target}'. Ask the agent to rebase onto '{target}' and resolve it.\n\n{error}"));
    }

    run(repo, &["merge", "--ff-only", branch]).map(|_| ())
}

pub fn has_remote(repo: &Path) -> bool {
    run(repo, &["remote"]).map(|remotes| remotes.lines().any(|line| line.trim() == "origin")).unwrap_or(false)
}

/// How many commits `branch` has that `base` doesn't.
pub fn commits_ahead(repo: &Path, base: &str, branch: &str) -> Result<u32, String> {
    run(repo, &["rev-list", "--count", &format!("{base}..{branch}")])?.trim().parse().map_err(|_| "Couldn't count the branch's commits.".to_string())
}

/// Push a branch to origin and track it there.
pub fn push_branch(repo: &Path, branch: &str) -> Result<(), String> {
    run(repo, &["push", "--set-upstream", "origin", branch]).map(|_| ())
}

pub fn push(repo: &Path, branch: &str) -> Result<(), String> {
    run(repo, &["push", "origin", branch]).map(|_| ())
}

/// Remove the worktree folder and its branch, ignoring parts that are already gone.
pub fn remove_worktree(repo: &Path, worktree: &Path, branch: &str) -> Result<(), String> {
    if worktree.exists() {
        let worktree_arg = worktree.to_string_lossy();
        if run(repo, &["worktree", "remove", "--force", &worktree_arg]).is_err() {
            std::fs::remove_dir_all(worktree).map_err(|e| e.to_string())?;
        }
    }
    let _ = run(repo, &["worktree", "prune"]);
    let _ = run(repo, &["branch", "-D", branch]);
    Ok(())
}

/// A short, branch-safe slug from a task description: "Fix the login page!" → "fix-the-login-page".
pub fn slugify(text: &str) -> String {
    const MAX: usize = 40;
    let mut slug = String::new();
    for c in text.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let mut slug = slug.trim_matches('-').to_string();
    if slug.len() > MAX {
        // Cut at the last whole word that fits.
        let cut = slug[..=MAX].rfind('-').filter(|&at| at > MAX / 2).unwrap_or(MAX);
        slug.truncate(cut);
    }
    if slug.is_empty() {
        "task".to_string()
    } else {
        slug
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A throwaway repository with one commit on `main`.
    pub struct TestRepo {
        pub root: PathBuf,
        pub repo: PathBuf,
    }

    impl TestRepo {
        pub fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("vixen-git-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let repo = root.join("project");
            std::fs::create_dir_all(&repo).unwrap();
            run(&repo, &["init", "--quiet", "--initial-branch=main"]).unwrap();
            run(&repo, &["config", "user.email", "test@example.com"]).unwrap();
            run(&repo, &["config", "user.name", "Test"]).unwrap();
            std::fs::write(repo.join("readme.md"), "hello\n").unwrap();
            run(&repo, &["add", "."]).unwrap();
            run(&repo, &["commit", "--quiet", "-m", "Initial"]).unwrap();
            Self { root, repo }
        }

        pub fn worktree(&self, name: &str) -> PathBuf {
            self.root.join("worktrees").join(name)
        }
    }

    impl Drop for TestRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn slugifies_task_text() {
        assert_eq!(slugify("Fix the login page!"), "fix-the-login-page");
        assert_eq!(slugify("  Mail → filters  "), "mail-filters");
        assert_eq!(slugify("!!!"), "task");
        assert!(slugify(&"long words ".repeat(20)).len() <= 40);
        assert_eq!(
            slugify("Add a function shout(name) to greet.py that returns the greeting"),
            "add-a-function-shout-name-to-greet-py"
        );
    }

    #[test]
    fn creates_a_worktree_and_diffs_new_and_changed_files() {
        let test = TestRepo::new("diff");
        let worktree = test.worktree("one");
        let base = create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();

        assert_eq!(current_branch(&worktree).unwrap(), "vixen/one");
        std::fs::write(worktree.join("readme.md"), "hello world\n").unwrap();
        std::fs::write(worktree.join("new.txt"), "brand new\n").unwrap();

        let diff = diff(&worktree, &base).unwrap();
        assert!(diff.contains("+hello world"), "{diff}");
        assert!(diff.contains("new.txt"), "{diff}");
        assert!(diff.contains("+brand new"), "{diff}");
    }

    #[test]
    fn diff_includes_commits_the_agent_made_itself() {
        let test = TestRepo::new("diff-commits");
        let worktree = test.worktree("one");
        let base = create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(worktree.join("committed.txt"), "done\n").unwrap();
        assert!(commit_all(&worktree, "Agent commit").unwrap());

        assert!(diff(&worktree, &base).unwrap().contains("+done"));
    }

    #[test]
    fn commit_all_reports_when_there_is_nothing_to_commit() {
        let test = TestRepo::new("nothing");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();

        assert!(!commit_all(&worktree, "Empty").unwrap());
    }

    #[test]
    fn merges_by_rebasing_onto_a_moved_main_and_fast_forwarding() {
        let test = TestRepo::new("merge");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(worktree.join("feature.txt"), "feature\n").unwrap();
        commit_all(&worktree, "Add feature").unwrap();

        // Main moves on meanwhile with an unrelated change.
        std::fs::write(test.repo.join("other.txt"), "other\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "-m", "Other"]).unwrap();

        merge(&test.repo, &worktree, "vixen/one", "main").unwrap();

        assert!(test.repo.join("feature.txt").exists());
        let log = run(&test.repo, &["log", "--format=%s"]).unwrap();
        assert_eq!(log.lines().collect::<Vec<_>>(), vec!["Add feature", "Other", "Initial"]);
    }

    #[test]
    fn refuses_to_merge_a_conflicting_branch_and_leaves_both_sides_intact() {
        let test = TestRepo::new("conflict");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(worktree.join("readme.md"), "agent version\n").unwrap();
        commit_all(&worktree, "Agent edit").unwrap();

        std::fs::write(test.repo.join("readme.md"), "main version\n").unwrap();
        run(&test.repo, &["commit", "--quiet", "-am", "Main edit"]).unwrap();

        let error = merge(&test.repo, &worktree, "vixen/one", "main").unwrap_err();
        assert!(error.contains("conflicts"), "{error}");
        assert_eq!(std::fs::read_to_string(test.repo.join("readme.md")).unwrap(), "main version\n");
        assert_eq!(std::fs::read_to_string(worktree.join("readme.md")).unwrap(), "agent version\n");
    }

    #[test]
    fn refuses_to_merge_when_the_project_is_on_another_branch() {
        let test = TestRepo::new("other-branch");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        run(&test.repo, &["checkout", "--quiet", "-b", "experiment"]).unwrap();

        let error = merge(&test.repo, &worktree, "vixen/one", "main").unwrap_err();
        assert!(error.contains("'experiment'"), "{error}");
    }

    #[test]
    fn removes_the_worktree_and_its_branch() {
        let test = TestRepo::new("remove");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();

        remove_worktree(&test.repo, &worktree, "vixen/one").unwrap();

        assert!(!worktree.exists());
        assert!(run(&test.repo, &["rev-parse", "--verify", "vixen/one"]).is_err());
        // Removing again is harmless.
        remove_worktree(&test.repo, &worktree, "vixen/one").unwrap();
    }

    #[test]
    fn detects_the_origin_remote() {
        let test = TestRepo::new("remote");
        assert!(!has_remote(&test.repo));
        run(&test.repo, &["remote", "add", "origin", "https://example.com/repo.git"]).unwrap();
        assert!(has_remote(&test.repo));
    }

    #[test]
    fn pushes_to_origin() {
        let test = TestRepo::new("push");
        let remote = test.root.join("remote.git");
        run(&test.root, &["init", "--quiet", "--bare", remote.to_str().unwrap()]).unwrap();
        run(&test.repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();

        push(&test.repo, "main").unwrap();

        assert!(run(&remote, &["rev-parse", "--verify", "main"]).is_ok());
    }
}

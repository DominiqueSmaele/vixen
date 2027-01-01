//! The git plumbing behind agents: one worktree and branch per agent, a diff
//! against where it started, and commit → rebase → fast-forward → push to finish.

use std::collections::HashMap;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex, RwLock};

/// Given to every git command Vixen runs. It runs them outside the sandbox, in worktrees that
/// agents' commands change, so it never starts the file watcher a repository's settings name.
/// File names come as they are, `café.txt` rather than quoted with its letters as numbers, and
/// a log holds only what was asked for, not what the user's settings add about signatures.
pub const SAFE_SETTINGS: [&str; 6] = ["-c", "core.fsmonitor=false", "-c", "core.quotePath=false", "-c", "log.showSignature=false"];

/// Also given to git in a worktree of an agent's, which may hold a repository the agent made,
/// with settings of its own: git goes into such a submodule for none of these.
const WORKTREE_SETTINGS: [&str; 6] = ["-c", "submodule.recurse=false", "-c", "fetch.recurseSubmodules=false", "-c", "push.recurseSubmodules=no"];

/// Where in git's `args` its subcommand is, after options such as `-c name=value`.
fn subcommand(args: &[&str]) -> Option<usize> {
    let mut at = 0;
    while args.get(at)?.starts_with('-') {
        at += if args[at] == "-c" { 2 } else { 1 };
    }
    Some(at)
}

/// Git with `args` in `dir`. In a linked worktree, as agents work in, it never looks inside
/// submodules: git does that by running git there, and a submodule an agent's command made can
/// name programs in its settings (a filter, say), which would then run outside the sandbox.
/// Staging needs more than this: see `stage_all`.
fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.args(SAFE_SETTINGS);
    if dir.join(".git").is_file() {
        command.args(WORKTREE_SETTINGS);
        // Only options win from what the agent's own .gitmodules says.
        let looks = subcommand(args).filter(|&at| matches!(args[at], "status" | "diff"));
        let (before, after) = args.split_at(looks.map_or(args.len(), |at| at + 1));
        command.args(before);
        if looks.is_some() {
            command.arg("--ignore-submodules=dirty");
        }
        if looks.is_some_and(|at| args[at] == "diff") {
            command.arg("--submodule=short");
        }
        command.args(after);
    } else {
        command.args(args);
    }
    command.current_dir(dir).env("GIT_TERMINAL_PROMPT", "0");
    command
}

pub fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = command(dir, args).output().map_err(|e| format!("Couldn't run git: {e}"))?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

/// Like `run`, with extra environment variables.
fn run_with(dir: &Path, args: &[&str], env: &[(&str, impl AsRef<std::ffi::OsStr>)]) -> Result<String, String> {
    let mut command = command(dir, args);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command.output().map_err(|e| format!("Couldn't run git: {e}"))?;
    if output.status.success() { Ok(String::from_utf8_lossy(&output.stdout).into_owned()) } else { Err(String::from_utf8_lossy(&output.stderr).trim().to_string()) }
}

/// The submodules in the index that are checked out in `worktree`, as paths in it. `env` can
/// name another index.
fn submodules(worktree: &Path, env: &[(&str, &Path)]) -> Result<Vec<String>, String> {
    let entries = run_with(worktree, &["--no-optional-locks", "ls-files", "--stage", "-z"], env)?;
    let mut paths: Vec<String> = entries
        .split('\0')
        .filter_map(|entry| entry.split_once('\t'))
        .filter(|(meta, path)| meta.starts_with("160000 ") && std::fs::symlink_metadata(worktree.join(path).join(".git")).is_ok())
        .map(|(_, path)| path.to_string())
        .collect();
    // One in a merge conflict is listed once for each side.
    paths.dedup();
    Ok(paths)
}

/// Whether the worktree has submodules checked out, whose own changes git isn't asked about.
pub fn has_submodules(worktree: &Path) -> Result<bool, String> {
    submodules(worktree, &[]).map(|paths| !paths.is_empty())
}

/// The repositories in `worktree` that git doesn't track or ignore, as paths in it: ones an agent
/// cloned or started there. Git would only keep which commit each is at.
fn new_repositories(worktree: &Path) -> Result<Vec<String>, String> {
    let others = run(worktree, &["--no-optional-locks", "ls-files", "--others", "--exclude-standard", "-z"])?;
    // Git lists a folder only when it doesn't look inside: it's a repository of its own.
    Ok(others.split('\0').filter_map(|path| path.strip_suffix('/')).map(str::to_string).collect())
}

/// Refuse to go on when a submodule in `worktree`, or a repository an agent made there, holds work
/// that would go with the worktree: files changed in it, or commits its remote doesn't have. `base`
/// is the commit the task started from, whose own submodule commits are no work of the task's.
pub fn check_submodules(worktree: &Path, base: &str) -> Result<(), String> {
    let new: Vec<String> = new_repositories(worktree)?.into_iter().filter(|path| holds_work(&worktree.join(path), None).unwrap_or(true)).collect();
    if let Some(path) = new.first() {
        return Err(format!(
            "“{path}” is a git repository of its own with work that isn't pushed, which would be lost with this worktree. Commit and push it, or move it out of the worktree, then try again."
        ));
    }
    let at_work: Vec<String> = submodules(worktree, &[])?
        .into_iter()
        .filter(|path| {
            let pinned = run(worktree, &["rev-parse", "--verify", "--quiet", &format!("{base}:{path}")]).ok();
            // One Vixen can't tell about may hold work too.
            holds_work(&worktree.join(path), pinned.as_deref().map(str::trim)).unwrap_or(true)
        })
        .map(|path| format!("“{path}”"))
        .collect();
    match at_work.as_slice() {
        [] => Ok(()),
        [one] => Err(format!(
            "The submodule {one} has work of its own that isn't pushed, which would be lost with this worktree. Commit and push it inside the submodule, or ask the agent to, then try again."
        )),
        several => Err(format!(
            "The submodules {} have work of their own that isn't pushed, which would be lost with this worktree. Commit and push it inside each, or ask the agent to, then try again.",
            several.join(", ")
        )),
    }
}

/// Whether the repository checked out in `folder` has changed files, or commits that neither its
/// remotes nor `pinned` have. Its own settings may name programs, so git never reads them: it
/// looks through an empty repository of Vixen's that borrows the other's objects and refs.
fn holds_work(folder: &Path, pinned: Option<&str>) -> Result<bool, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let lens = std::env::temp_dir().join(format!("vixen-submodule-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let looked = holds_work_through(&lens, folder, pinned);
    let _ = std::fs::remove_dir_all(&lens);
    looked
}

fn holds_work_through(lens: &Path, folder: &Path, pinned: Option<&str>) -> Result<bool, String> {
    let couldnt = |error: std::io::Error| format!("Couldn't look in the submodule {}: {error}", folder.display());
    let git = folder.join(".git");
    let git = if git.is_dir() {
        git
    } else {
        let named = std::fs::read_to_string(&git).map_err(couldnt)?;
        folder.join(named.trim().strip_prefix("gitdir:").unwrap_or_default().trim())
    };
    let git = std::fs::canonicalize(git).map_err(couldnt)?;
    // A worktree of another repository, whose objects and branches are there.
    let common = std::fs::read_to_string(git.join("commondir")).ok().and_then(|named| std::fs::canonicalize(git.join(named.trim())).ok());
    let (is_worktree, shared) = (common.is_some(), common.unwrap_or_else(|| git.clone()));
    run(&std::env::temp_dir(), &["init", "--quiet", "--bare", "--template=", &lens.to_string_lossy()])?;
    std::fs::create_dir_all(lens.join("objects/info")).map_err(couldnt)?;
    std::fs::write(lens.join("objects/info/alternates"), format!("{}\n", shared.join("objects").display())).map_err(couldnt)?;
    std::fs::copy(git.join("HEAD"), lens.join("HEAD")).map_err(couldnt)?;
    for file in ["packed-refs", "shallow"] {
        if shared.join(file).is_file() {
            std::fs::copy(shared.join(file), lens.join(file)).map_err(couldnt)?;
        }
    }
    copy_refs(&shared.join("refs"), &lens.join("refs")).map_err(couldnt)?;

    let env = [("GIT_DIR", lens), ("GIT_WORK_TREE", folder)];
    let look = |args: &[&str]| run_with(folder, args, &env);
    if !is_worktree && look(&["rev-parse", "--verify", "--quiet", "refs/stash"]).is_ok() {
        return Ok(true);
    }
    // A worktree's branches and stashes stay behind in its repository: only commits on none count.
    let mut args =
        if is_worktree { vec!["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes"] } else { vec!["rev-list", "--count", "HEAD", "--branches", "--not", "--remotes"] };
    args.extend(pinned.filter(|commit| look(&["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()));
    if look(&args)?.trim() != "0" {
        return Ok(true);
    }
    look(&["read-tree", "HEAD"])?;
    if !look(&["status", "--porcelain", "--ignore-submodules=dirty"])?.trim().is_empty() {
        return Ok(true);
    }
    // Those inside it the same way.
    let inside = look(&["ls-files", "--stage", "-z"])?;
    for (meta, path) in inside.split('\0').filter_map(|entry| entry.split_once('\t')).filter(|(meta, _)| meta.starts_with("160000 ")) {
        let nested = folder.join(path);
        if std::fs::symlink_metadata(nested.join(".git")).is_ok() && holds_work(&nested, meta.split(' ').nth(1))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Copy a repository's loose refs, which are small text files in folders; links are left out.
fn copy_refs(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_refs(&entry.path(), &to.join(entry.file_name()))?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// The gate of a worktree's folder: shared by whoever stages its files, held alone while it's
/// removed. Taken away file by file, the folder loses its `.gitignore` before the build output that
/// names, and staging it then would put all of that in the repository. Held only in this file, and
/// taken before a repository's `worktrees_of`.
fn folder_gate(worktree: &Path) -> Arc<RwLock<()>> {
    static GATES: LazyLock<Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>> = LazyLock::new(Mutex::default);
    let mut gates = GATES.lock().unwrap();
    // Those nobody holds now are of folders that may be long gone.
    gates.retain(|_, gate| Arc::strong_count(gate) > 1);
    gates.entry(worktree.to_path_buf()).or_default().clone()
}

/// `git add --all`, without looking inside submodules (see `command`), which `add` has no
/// option for: they're left out, and then only the commit each is at is staged.
fn stage_all(worktree: &Path, env: &[(&str, &Path)]) -> Result<(), String> {
    let gate = folder_gate(worktree);
    let _staging = gate.read().unwrap();
    let submodules = submodules(worktree, env)?;
    if submodules.is_empty() {
        return run_with(worktree, &["add", "--all"], env).map(|_| ());
    }
    let left_out: Vec<String> = submodules.iter().map(|path| format!(":(exclude,literal){path}")).collect();
    let mut args = vec!["add", "--all", "--", "."];
    args.extend(left_out.iter().map(String::as_str));
    run_with(worktree, &args, env)?;
    let mut args = vec!["update-index", "--"];
    args.extend(submodules.iter().map(String::as_str));
    run_with(worktree, &args, env).map(|_| ())
}

/// Save how the worktree looks now, every file git doesn't ignore, as a commit on top of
/// HEAD. No branch points at it and nothing in the worktree changes; a ref under
/// refs/vixen/checkpoints/<agent> keeps git from cleaning it up.
pub fn checkpoint(worktree: &Path, agent: &str) -> Result<String, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let index = run(worktree, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    // A copy of the real index, so git only looks again at files that changed.
    let temp = std::env::temp_dir().join(format!("vixen-checkpoint-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::copy(index.trim(), &temp);
    let saved = (|| {
        let env = [("GIT_INDEX_FILE", temp.as_path())];
        stage_all(worktree, &env)?;
        let tree = run_with(worktree, &["write-tree"], &env)?;
        let head = run(worktree, &["rev-parse", "HEAD"])?;
        let commit = run(worktree, &["-c", "user.name=Vixen", "-c", "user.email=vixen@localhost", "commit-tree", tree.trim(), "-p", head.trim(), "-m", "Vixen checkpoint"])?;
        let commit = commit.trim().to_string();
        run(worktree, &["update-ref", &format!("refs/vixen/checkpoints/{agent}/{commit}"), &commit])?;
        Ok(commit)
    })();
    let _ = std::fs::remove_file(&temp);
    saved.map_err(|error: String| format!("Vixen couldn't save a snapshot of the files: {error}"))
}

/// What the worktree holds now, every file git doesn't ignore, as one id: the tree git would
/// commit, through a copy of the index so nothing in the worktree changes. Equal ids, equal files.
pub fn fingerprint(worktree: &Path) -> Result<String, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let index = run(worktree, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    let temp = std::env::temp_dir().join(format!("vixen-fingerprint-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::copy(index.trim(), &temp);
    let tree = (|| {
        let env = [("GIT_INDEX_FILE", temp.as_path())];
        stage_all(worktree, &env)?;
        run_with(worktree, &["write-tree"], &env)
    })();
    let _ = std::fs::remove_file(&temp);
    tree.map(|tree| tree.trim().to_string())
}

/// How the worktree looks now, uncommitted and new files included, as a commit on top of HEAD that
/// no branch or ref points at: what merging the agent's work would bring in. Only reads the
/// worktree, through a copy of its index. The commit's dates are fixed, so the same files on the
/// same HEAD give the same commit, and measuring again adds nothing to the repository.
pub fn snapshot(worktree: &Path) -> Result<String, String> {
    let tree = fingerprint(worktree)?;
    let head = run(worktree, &["--no-optional-locks", "rev-parse", "HEAD"])?;
    let date = std::ffi::OsStr::new("2000-01-01T00:00:00Z");
    let env = [("GIT_AUTHOR_DATE", date), ("GIT_COMMITTER_DATE", date)];
    let args = ["-c", "user.name=Vixen", "-c", "user.email=vixen@localhost", "commit-tree", &tree, "-p", head.trim(), "-m", "Vixen snapshot"];
    run_with(worktree, &args, &env).map(|commit| commit.trim().to_string())
}

/// The files that conflict when `ours` and `theirs` (commits) are merged, found by merging them in
/// memory with `git merge-tree`: no worktree, index, branch or ref changes. Empty when they merge
/// cleanly; an error when git can't tell, such as a git older than 2.38.
pub fn conflicts(dir: &Path, ours: &str, theirs: &str) -> Result<Vec<String>, String> {
    merged_with_conflicts(dir, ours, theirs).map(|(_, files)| files)
}

/// The tree merging `ours` and `theirs` gives, conflict markers and all, and the files that conflict, as `conflicts` does.
fn merged_with_conflicts(dir: &Path, ours: &str, theirs: &str) -> Result<(String, Vec<String>), String> {
    let output = Command::new("git")
        .args(SAFE_SETTINGS)
        .args(["--no-optional-locks", "merge-tree", "--write-tree", "--name-only", "--no-messages", ours, theirs])
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let tree = stdout.lines().next().unwrap_or_default().to_string();
    match output.status.code() {
        Some(0) => Ok((tree, Vec::new())),
        // The merged tree's id, then each conflicting file. Git also exits with 1 when it couldn't
        // merge at all, such as for a branch it doesn't know: then it writes no tree.
        Some(1) => {
            let mut files: Vec<String> = stdout.lines().skip(1).take_while(|line| !line.is_empty()).map(str::to_string).collect();
            if files.is_empty() {
                return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
            }
            files.sort();
            files.dedup();
            Ok((tree, files))
        }
        _ => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
    }
}

/// A file that conflicts, and the lines its conflicts are on once merged, markers included. No
/// lines when git marks none, as for a binary file or one that a side deleted.
#[derive(Debug, PartialEq, Eq)]
pub struct Conflict {
    pub file: String,
    pub lines: Vec<(usize, usize)>,
}

/// Where merging `theirs` into `ours` conflicts, as `conflicts` finds it.
pub fn conflicting_lines(dir: &Path, ours: &str, theirs: &str) -> Result<Vec<Conflict>, String> {
    let (tree, files) = merged_with_conflicts(dir, ours, theirs)?;
    Ok(files
        .into_iter()
        .map(|file| {
            let merged = run(dir, &["--no-optional-locks", "cat-file", "blob", &format!("{tree}:{file}")]).unwrap_or_default();
            Conflict { lines: marked_lines(&merged), file }
        })
        .collect())
}

/// The first and last line of each conflict marked in `text`, counting from 1.
fn marked_lines(text: &str) -> Vec<(usize, usize)> {
    let (mut found, mut start) = (Vec::new(), None);
    for (at, line) in text.lines().enumerate() {
        if line.starts_with("<<<<<<< ") {
            start = Some(at + 1);
        } else if line.starts_with(">>>>>>> ")
            && let Some(start) = start.take()
        {
            found.push((start, at + 1));
        }
    }
    found
}

/// Put the worktree's files and branch back as `checkpoint` saved them. Files created since
/// are removed; files git ignores stay as they are.
pub fn restore(worktree: &Path, checkpoint: &str) -> Result<(), String> {
    let restored = (|| {
        let head = run(worktree, &["rev-parse", &format!("{checkpoint}^")])?;
        // Every file in the index, so the ones made since are removed with the rest.
        stage_all(worktree, &[])?;
        run(worktree, &["read-tree", "-u", "--reset", checkpoint])?;
        // The branch back where it was; the files stay as restored, untracked ones untracked.
        run(worktree, &["reset", "-q", head.trim()])?;
        Ok(())
    })();
    restored.map_err(|error: String| format!("Vixen couldn't restore the files: {error}"))
}

/// Let git clean up an agent's snapshots.
pub fn drop_checkpoints(repo: &Path, agent: &str) {
    let Ok(refs) = run(repo, &["for-each-ref", "--format=%(refname)", &format!("refs/vixen/checkpoints/{agent}/")]) else { return };
    for name in refs.lines().filter(|name| !name.is_empty()) {
        let _ = run(repo, &["update-ref", "-d", name]);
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

/// The remotes' branches, such as origin/main, most recently committed to first. A remote's
/// HEAD, which only points at another, is left out.
pub fn remote_branches(repo: &Path) -> Result<Vec<String>, String> {
    let out = run(repo, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)%09%(symref)", "refs/remotes"])?;
    Ok(out
        .lines()
        .filter_map(|line| match line.split_once('\t') {
            Some((name, "")) => Some(name.trim()),
            Some(_) => None,
            None => Some(line.trim()),
        })
        .filter(|name| local_name(name).is_some_and(|short| !short.is_empty()))
        .map(str::to_string)
        .collect())
}

/// The name a remote branch gets locally: feature for origin/feature.
pub fn local_name(remote_branch: &str) -> Option<&str> {
    remote_branch.split_once('/').map(|(_, name)| name)
}

/// Make a local branch that follows a remote one, so agents can start from it, merge into it
/// and open pull requests against it. Returns the local branch's name.
pub fn track(repo: &Path, remote_branch: &str) -> Result<String, String> {
    let name = local_name(remote_branch).ok_or_else(|| format!("{remote_branch} isn't a branch on a remote."))?;
    run(repo, &["branch", "--quiet", "--track", name, remote_branch]).map_err(|error| format!("Couldn't make a local {name} from {remote_branch}: {error}"))?;
    Ok(name.to_string())
}

/// How often a project's remotes are fetched for new branches, at most.
const FETCH_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Fetch the project's remotes in the background, at most once a minute, so branches pushed
/// elsewhere show up the next time the branches are listed. Failures, such as being offline,
/// are left quiet: the branches already fetched are still there.
pub fn fetch_in_background(repo: &Path) {
    static LAST: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);
    {
        let mut last = LAST.lock().unwrap();
        if last.get(repo).is_some_and(|at| at.elapsed() < FETCH_EVERY) {
            return;
        }
        last.insert(repo.to_path_buf(), std::time::Instant::now());
    }
    let repo = repo.to_path_buf();
    std::thread::spawn(move || {
        let _ = fetch_command(&repo, &["--all", "--prune"]).output();
    });
}

/// How long fetching a branch before an agent starts from it may take. Past it the agent
/// starts from what was fetched before: being offline mustn't keep it waiting.
const FETCH_BRANCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// A quiet `git fetch` that never waits on someone to answer it.
fn fetch_command(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .args(SAFE_SETTINGS)
        // Not into submodules, whatever .gitmodules says: one an agent made can name programs to run.
        .args(["fetch", "--no-recurse-submodules"])
        .args(args)
        .arg("--quiet")
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        // Never wait on a passphrase or a new host's fingerprint: there's no one to answer.
        .env("GIT_SSH_COMMAND", std::env::var("GIT_SSH_COMMAND").unwrap_or_else(|_| "ssh -o BatchMode=yes -o ConnectTimeout=10".into()))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0);
    command
}

/// The remote branch `branch` follows, such as origin/main: its upstream, or else origin's
/// branch of the same name. None when there's neither.
pub fn remote_of(repo: &Path, branch: &str) -> Option<String> {
    let upstream = run(repo, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", &format!("{branch}@{{upstream}}")]).ok();
    let upstream = upstream.map(|name| name.trim().to_string()).filter(|name| !name.is_empty());
    upstream.or_else(|| {
        let origin = format!("origin/{branch}");
        run(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{origin}")]).is_ok().then_some(origin)
    })
}

/// The turn to fetch a branch into the repository `dir` is in, a worktree of it included: git
/// refuses to move a remote branch that another fetch is moving. Held only by `fetch_branch`.
fn fetches_of(dir: &Path) -> Arc<Mutex<()>> {
    static TURNS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Mutex::default);
    // A worktree's `.git` names its own folder in the repository's: `<repository>/worktrees/<name>`.
    let git = dir.join(".git");
    let named = std::fs::read_to_string(&git).ok().and_then(|link| Path::new(link.trim().strip_prefix("gitdir: ")?).ancestors().nth(2).map(Path::to_path_buf));
    let repository = named.unwrap_or(git);
    let repository = repository.canonicalize().unwrap_or(repository);
    TURNS.lock().unwrap().entry(repository).or_default().clone()
}

/// Fetch one remote branch, such as origin/main, giving up quietly after a while. True when
/// it was fetched.
pub fn fetch_branch(repo: &Path, remote_branch: &str) -> bool {
    let Some((remote, branch)) = remote_branch.split_once('/') else { return false };
    let turn = fetches_of(repo);
    let _fetching = turn.lock().unwrap();
    let Ok(mut child) = fetch_command(repo, &[remote, branch]).spawn() else { return false };
    let deadline = std::time::Instant::now() + FETCH_BRANCH_TIMEOUT;
    while std::time::Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Ok(Some(status)) => return status.success(),
            Err(_) => return false,
        }
    }
    crate::process::signal_group(child.id(), libc::SIGKILL);
    let _ = child.wait();
    false
}

/// Where a new agent's branch off `branch` starts: what is pushed to the remote branch it
/// follows when the local branch is only behind it, as main is once pull requests are merged
/// on GitHub and nobody pulled yet. Local commits that aren't pushed are never left out: a
/// branch with any starts from itself.
pub fn freshest_start(repo: &Path, branch: &str) -> String {
    let Some(remote) = remote_of(repo, branch) else { return branch.to_string() };
    fetch_branch(repo, &remote);
    if is_only_behind(repo, branch, &remote) { remote } else { branch.to_string() }
}

/// `freshest_start`, going by what was fetched before: it only reads, and asks no remote.
pub fn freshest_known(repo: &Path, branch: &str) -> String {
    remote_of(repo, branch).filter(|remote| is_only_behind(repo, branch, remote)).unwrap_or_else(|| branch.to_string())
}

/// Whether `remote` has commits `branch` doesn't, and `branch` none of its own.
fn is_only_behind(repo: &Path, branch: &str, remote: &str) -> bool {
    matches!(ahead_behind(repo, branch, remote), Some((0, behind)) if behind > 0)
}

/// Move the local `branch` up to the remote branch it follows when it's only behind it, as
/// main is once pull requests are merged on GitHub. Left as it is when it has commits of its
/// own, when the remote can't be reached, or when git won't overwrite uncommitted changes.
pub fn catch_up(repo: &Path, branch: &str) {
    let remote = freshest_start(repo, branch);
    if remote != branch {
        let _ = fast_forward(repo, branch, &remote);
    }
}

/// How many commits `branch` has that `remote` doesn't, and the other way round. None when
/// git can't compare them, such as when one doesn't exist.
pub fn ahead_behind(repo: &Path, branch: &str, remote: &str) -> Option<(u32, u32)> {
    let out = run(repo, &["rev-list", "--left-right", "--count", &format!("{branch}...{remote}")]).ok()?;
    let mut counts = out.split_whitespace().map(|count| count.parse::<u32>().ok());
    Some((counts.next()??, counts.next()??))
}

/// Move the local `branch` up to `remote` (such as origin/main), the way `git pull --ff-only`
/// would, when it's only behind. Where `repo` has it checked out, git refuses rather than
/// overwrite changes there that aren't committed. A branch checked out in another worktree
/// is left alone.
pub fn fast_forward(repo: &Path, branch: &str, remote: &str) -> Result<(), String> {
    if current_branch(repo).ok().as_deref() == Some(branch) {
        run(repo, &["merge", "--ff-only", "--quiet", remote])?;
    } else {
        // A fetch from this same repository only fast-forwards, and refuses a branch that's
        // checked out anywhere.
        run(repo, &["fetch", "--quiet", ".", &format!("refs/remotes/{remote}:refs/heads/{branch}")])?;
    }
    Ok(())
}

/// The branch the main checkout is on; agents branch off it and merge back into it.
pub fn current_branch(repo: &Path) -> Result<String, String> {
    run(repo, &["symbolic-ref", "--short", "HEAD"]).map(|branch| branch.trim().to_string()).map_err(|_| "The project isn't on a branch (detached HEAD).".to_string())
}

/// The lock on `repo`'s list of worktrees. Git reads all of them when it adds or removes one or
/// deletes a branch, and fails on one another git is still writing: Vixen changes the list one
/// at a time per repository. Held only in this file, never while another repository's is wanted.
fn worktrees_of(repo: &Path) -> Arc<Mutex<()>> {
    static LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Mutex::default);
    let repo = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
    LOCKS.lock().unwrap().entry(repo).or_default().clone()
}

/// Create `worktree` on a new `branch` from the tip of `base`, returning the commit it started from.
pub fn create_worktree(repo: &Path, worktree: &Path, branch: &str, base: &str) -> Result<String, String> {
    if let Some(parent) = worktree.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let worktree_arg = worktree.to_string_lossy();
    let list = worktrees_of(repo);
    let changing = list.lock().unwrap();
    run(repo, &["worktree", "add", "-b", branch, &worktree_arg, base])?;
    drop(changing);
    Ok(run(worktree, &["rev-parse", "HEAD"])?.trim().to_string())
}

/// Everything the agent changed since `base_commit`: its commits, uncommitted edits and new
/// files. With the patch comes the `fingerprint` of the files it shows: the patch is taken
/// from exactly those, so merging can check nothing changed since the user looked. It names
/// contents by their whole hash, which git otherwise shortens to a length that grows with the
/// repository: `diff::parse` takes each file's own fingerprint from it.
pub fn diff(worktree: &Path, base_commit: &str) -> Result<(String, String), String> {
    let tree = fingerprint(worktree)?;
    let patch = diff_trees(worktree, &["--find-renames", "--full-index"], base_commit, &tree)?;
    Ok((patch, tree))
}

/// The changes since `from`, new files included, for a model to describe: the list of files
/// changed with their counts of lines, and the patch.
pub fn described_changes(worktree: &Path, from: &str) -> Result<(String, String), String> {
    let tree = fingerprint(worktree)?;
    let files = diff_trees(worktree, &["--stat=120", "--find-renames"], from, &tree)?;
    let patch = diff_trees(worktree, &["--find-renames"], from, &tree)?;
    Ok((files, patch))
}

/// `git diff` from the commit `from` to `tree`. Only reads: the worktree's own index is never
/// touched, so this can run while the agent or a merge uses git there. Paths come as
/// `diff::parse` reads them, whatever the user's git settings: `a/` and `b/` before them, no
/// other program making the diff, and names outside ASCII as they are.
pub fn diff_trees(worktree: &Path, options: &[&str], from: &str, tree: &str) -> Result<String, String> {
    let mut args = vec!["--no-optional-locks", "diff", "--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/"];
    args.extend_from_slice(options);
    args.extend_from_slice(&[from, tree]);
    run(worktree, &args)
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
    /// What it was held against: the base branch, or the remote branch that follows on from it.
    pub base: String,
    pub merge_base: String,
    pub behind: u32,
    pub base_files: Vec<String>,
}

/// `standing` of the worktree. With `with_remote`, against the remote branch its base follows
/// when the local base is only behind that, as it is once pull requests are merged on GitHub.
pub fn standing(worktree: &Path, base_commit: &str, base_branch: &str, with_remote: bool) -> Result<Standing, String> {
    // The branch took in its base since (a rebase or merge), or what is pushed to the remote
    // branch its base follows, such as pull requests merged on GitHub: count from there, as
    // those commits aren't the agent's work.
    let mut from = base_commit.to_string();
    let shared = run(worktree, &["--no-optional-locks", "merge-base", "HEAD", base_branch])?;
    let remote = remote_of(worktree, base_branch);
    let remote_shared = remote.as_ref().and_then(|remote| run(worktree, &["--no-optional-locks", "merge-base", "HEAD", remote]).ok());
    let base = remote.filter(|remote| with_remote && is_only_behind(worktree, base_branch, remote)).unwrap_or_else(|| base_branch.to_string());
    for shared in std::iter::once(shared).chain(remote_shared) {
        let shared = shared.trim();
        if !shared.is_empty() && shared != from && run(worktree, &["--no-optional-locks", "merge-base", "--is-ancestor", &from, shared]).is_ok() {
            from = shared.to_string();
        }
    }
    let behind = run(worktree, &["--no-optional-locks", "rev-list", "--count", &format!("{from}..{base}")])?.trim().parse().unwrap_or(0);
    // Three dots: only what the base branch changed since they parted, also when the branch
    // is ahead of the local base branch.
    let files = run(worktree, &["--no-optional-locks", "diff", "--name-only", "--no-renames", &format!("{from}...{base}")])?;
    Ok(Standing { base, merge_base: from, behind, base_files: files.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect() })
}

/// Refuse, changing nothing, unless the worktree is on `branch` with no rebase, merge,
/// cherry-pick or revert under way: Vixen's own commits, rebases and merges would otherwise
/// commit conflict markers, or leave out commits made on another branch or a detached HEAD.
pub fn check_worktree(worktree: &Path, branch: &str) -> Result<(), String> {
    let under_way = [("rebase-merge", "rebase"), ("rebase-apply", "rebase"), ("MERGE_HEAD", "merge"), ("CHERRY_PICK_HEAD", "cherry-pick"), ("REVERT_HEAD", "revert")];
    // All in one question: this runs before every git step, and starting git is most of what it takes.
    let mut args = vec!["rev-parse", "--path-format=absolute"];
    args.extend(under_way.iter().flat_map(|(marker, _)| ["--git-path", marker]));
    let paths = run(worktree, &args)?;
    if paths.lines().count() != under_way.len() {
        return Err(format!("Vixen couldn't tell what git is doing in the worktree of {branch}, so it changed nothing."));
    }
    for (path, (_, command)) in paths.lines().zip(under_way) {
        if Path::new(path).exists() {
            return Err(format!(
                "Git is in the middle of a {command} in the worktree of {branch}, so Vixen changed nothing. Finish it (git {command} --continue) or undo it (git {command} --abort), or ask the agent to, then try again."
            ));
        }
    }
    let head = run(worktree, &["symbolic-ref", "--quiet", "HEAD"]).map(|head| head.trim().to_string()).unwrap_or_default();
    if head != format!("refs/heads/{branch}") {
        let on = head.strip_prefix("refs/heads/").map_or_else(|| "a detached HEAD".to_string(), |other| format!("the branch {other}"));
        return Err(format!(
            "The worktree is on {on}, not on its branch {branch}, so Vixen changed nothing. Switch it back to {branch}, keeping any commits made since, or ask the agent to, then try again."
        ));
    }
    Ok(())
}

/// Put the worktree's work, committed or not, on top of `base_branch`. Uncommitted work is
/// committed for the rebase and uncommitted again after. On a conflict nothing changes and
/// the error names the files.
pub fn rebase_onto(worktree: &Path, branch: &str, base_branch: &str) -> Result<String, String> {
    replay(worktree, branch, base_branch, &["rebase", base_branch], true)
}

/// Like `rebase_onto`, leaving out the commits `upstream` has: they belonged to a task that was
/// thrown away. Only what came after them goes on top of `base_branch`.
pub fn rebase_without(worktree: &Path, branch: &str, base_branch: &str, upstream: &str) -> Result<String, String> {
    replay(worktree, branch, base_branch, &["rebase", "--onto", base_branch, upstream], false)
}

/// Rebase as `rebase` says. A branch with merges of its own, such as a lead's of its workers, is
/// rebased with them (`--rebase-merges`) rather than flattened, which would bring back conflicts
/// they resolved; with `as_merge`, it's only kept when its files are what merging the branch
/// with `base_branch` gives, as a merge's own changes are lost when it is made again.
fn replay(worktree: &Path, branch: &str, base_branch: &str, rebase: &[&str], as_merge: bool) -> Result<String, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    check_worktree(worktree, branch)?;
    let merges = has_merges(worktree, base_branch)?;
    // An author of its own, to tell the parked commit after the rebase: one left empty there, as
    // when the base branch has the same changes, is dropped, and HEAD~1 is then a real commit.
    // Not its message: the project's `prepare-commit-msg` hook may change that, also in the rebase.
    let address = format!("work-in-progress-{}-{}@vixen.invalid", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let parked = commit_everything(worktree, "Vixen: work in progress", &["--no-verify", "--author", &format!("Vixen <{address}>")])?;
    let unpark = || {
        let on_top = run(worktree, &["log", "-1", "--format=%ae", "HEAD"]).is_ok_and(|author| author.trim() == address);
        if parked && on_top {
            let _ = run(worktree, &["reset", "--mixed", "--quiet", "HEAD~1"]);
        }
    };
    let old_tip = run(worktree, &["rev-parse", "HEAD"])?.trim().to_string();
    let mut rebase = rebase.to_vec();
    if merges {
        rebase.insert(1, "--rebase-merges");
    }
    if let Err(error) = run(worktree, &rebase) {
        let conflicted = run(worktree, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
        let _ = run(worktree, &["rebase", "--abort"]);
        unpark();
        let files: Vec<&str> = conflicted.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        return Err(if files.is_empty() { format!("It conflicts with {base_branch}.\n\n{error}") } else { format!("It conflicts with {base_branch} in {}.", files.join(", ")) });
    }
    if merges && as_merge && merged_tree(worktree, base_branch, &old_tip) != run(worktree, &["rev-parse", "HEAD^{tree}"]).ok().map(|tree| tree.trim().to_string()) {
        // Every file was in a commit, so going back to the old tip loses nothing.
        run(worktree, &["reset", "--hard", "--quiet", &old_tip])?;
        unpark();
        return Err(format!(
            "Its branch has merges with changes of their own that rebasing onto {base_branch} would lose, so nothing was changed. Ask the agent to merge {base_branch} into its branch instead."
        ));
    }
    unpark();
    Ok(run(worktree, &["rev-parse", base_branch])?.trim().to_string())
}

/// Stage and commit everything; `false` when there was nothing to commit.
pub fn commit_all(worktree: &Path, message: &str) -> Result<bool, String> {
    commit_everything(worktree, message, &[])
}

/// `commit_all` for a commit Vixen makes only to carry the work through its own git steps, as
/// before a rebase: the project's commit hooks, such as one that checks messages, don't run.
pub fn park_all(worktree: &Path, message: &str) -> Result<bool, String> {
    commit_everything(worktree, message, &["--no-verify"])
}

fn commit_everything(worktree: &Path, message: &str, options: &[&str]) -> Result<bool, String> {
    stage_all(worktree, &[])?;
    if run(worktree, &["diff", "--cached", "--quiet"]).is_ok() {
        return Ok(false);
    }
    let mut args = vec!["commit", "--quiet"];
    args.extend_from_slice(options);
    args.extend_from_slice(&["-m", message]);
    run(worktree, &args)?;
    Ok(true)
}

/// Why a merge refuses files that changed after the user looked at them.
pub const CHANGED_SINCE_REVIEW: &str = "The files changed since you looked at them, so nothing was merged. Look at the changes again, then merge.";

/// `commit_all`, only while the worktree holds the files `reviewed` names (a `fingerprint`), so
/// what is committed is what was looked at. Otherwise nothing is committed and the files stay.
pub fn commit_reviewed(worktree: &Path, message: &str, reviewed: Option<&str>) -> Result<bool, String> {
    let Some(reviewed) = reviewed else { return commit_all(worktree, message) };
    if fingerprint(worktree)? != reviewed {
        return Err(CHANGED_SINCE_REVIEW.into());
    }
    let committed = commit_all(worktree, message)?;
    // Changed between the look and the commit: the commit is undone, the files stay as they are.
    if run(worktree, &["rev-parse", "HEAD^{tree}"])?.trim() != reviewed {
        if committed {
            run(worktree, &["reset", "--soft", "--quiet", "HEAD~1"])?;
        }
        return Err(CHANGED_SINCE_REVIEW.into());
    }
    Ok(committed)
}

/// After a merge that failed: undo `commit`, the commit it made of the worktree's work, while
/// it's still on top, so the work is uncommitted again as it was. Otherwise the sentence to add
/// to the error, saying where the work is.
pub fn uncommit(worktree: &Path, commit: &str, branch: &str) -> Option<String> {
    let on_top = run(worktree, &["rev-parse", "HEAD"]).is_ok_and(|head| head.trim() == commit);
    if on_top && run(worktree, &["reset", "--quiet", "HEAD~1"]).is_ok() {
        return None;
    }
    Some(format!("Its work is committed on {branch}, so nothing is lost."))
}

/// Merge `other` into the branch checked out in `dir`. A user who only wants fast-forwards
/// (`merge.ff=only`) gets a merge commit here all the same: refused, it would look like a conflict.
pub fn take_in(dir: &Path, other: &str) -> Result<(), String> {
    let only_forward = run(dir, &["config", "--get", "merge.ff"]).is_ok_and(|value| value.trim() == "only");
    let mut args = vec!["merge", "--no-edit"];
    if only_forward {
        args.push("--ff");
    }
    args.push(other);
    run(dir, &args).map(|_| ())
}

/// Merge `base_branch` into the worktree's branch, for a branch whose commits others may have,
/// which is never rebased. On a conflict nothing changes and the error names the files.
/// Returns the commit of `base_branch` it took in.
pub fn merge_base_in(worktree: &Path, base_branch: &str) -> Result<String, String> {
    if let Err(error) = take_in(worktree, base_branch) {
        let conflicted = run(worktree, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
        let _ = run(worktree, &["merge", "--abort"]);
        let files: Vec<&str> = conflicted.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        return Err(if files.is_empty() { format!("It conflicts with {base_branch}.\n\n{error}") } else { format!("It conflicts with {base_branch} in {}.", files.join(", ")) });
    }
    Ok(run(worktree, &["rev-parse", base_branch])?.trim().to_string())
}

/// Replay the agent's branch onto `target` and fast-forward the main checkout to it. With
/// `keep_commits`, for a branch others may have, it takes `target` in with a merge instead.
pub fn merge(repo: &Path, worktree: &Path, branch: &str, target: &str, keep_commits: bool) -> Result<(), String> {
    check_worktree(worktree, branch)?;
    let checked_out = current_branch(repo)?;
    if checked_out != target {
        return Err(format!("The project is on '{checked_out}', not '{target}'. Switch back to '{target}' before merging."));
    }

    // A branch with merges of its own, such as a lead's of its workers, takes `target` in with a
    // merge: rebasing would flatten them, losing what only a merge changed.
    if keep_commits || has_merges(worktree, target)? {
        if let Err(error) = take_in(worktree, target) {
            let _ = run(worktree, &["merge", "--abort"]);
            return Err(format!("The branch conflicts with '{target}'. Ask the agent to merge '{target}' into its branch and resolve it.\n\n{error}"));
        }
    } else if let Err(error) = run(worktree, &["rebase", target]) {
        let _ = run(worktree, &["rebase", "--abort"]);
        return Err(format!("The branch conflicts with '{target}'. Ask the agent to rebase onto '{target}' and resolve it.\n\n{error}"));
    }

    run(repo, &["merge", "--ff-only", branch]).map(|_| ())
}

/// Whether the worktree's branch has merge commits that `base` doesn't, as a lead's of its workers.
fn has_merges(worktree: &Path, base: &str) -> Result<bool, String> {
    Ok(run(worktree, &["rev-list", "--merges", "--count", &format!("{base}..HEAD")])?.trim() != "0")
}

/// The files merging `ours` and `theirs` gives, as a tree; None when they conflict.
fn merged_tree(dir: &Path, ours: &str, theirs: &str) -> Option<String> {
    let tree = run(dir, &["--no-optional-locks", "merge-tree", "--write-tree", "--no-messages", ours, theirs]).ok()?;
    tree.lines().next().map(str::to_string)
}

/// Whether the repository has a remote to push to.
pub fn has_remote(repo: &Path) -> bool {
    !remotes(repo).is_empty()
}

fn remotes(repo: &Path) -> Vec<String> {
    run(repo, &["remote"]).map(|remotes| remotes.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

/// The remote `branch` is pushed to: the one it follows, else origin, else the only remote
/// there is. None when there's none to pick.
pub fn push_remote(repo: &Path, branch: &str) -> Option<String> {
    let configured = run(repo, &["config", "--get", &format!("branch.{branch}.remote")]).ok().map(|remote| remote.trim().to_string());
    // "." follows a branch of this same repository: nothing to push to there.
    if let Some(remote) = configured.filter(|remote| !remote.is_empty() && remote != ".") {
        return Some(remote);
    }
    let remotes = remotes(repo);
    if remotes.iter().any(|remote| remote == "origin") {
        return Some("origin".into());
    }
    match remotes.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}

/// `push_remote`, or an error saying why there's none.
fn push_remote_or_error(repo: &Path, branch: &str) -> Result<String, String> {
    push_remote(repo, branch)
        .ok_or_else(|| format!("Vixen can't tell which remote to push {branch} to. Set the remote it follows (git branch --set-upstream-to), or add one called origin."))
}

/// How many commits `branch` has that `base` doesn't.
pub fn commits_ahead(repo: &Path, base: &str, branch: &str) -> Result<u32, String> {
    run(repo, &["rev-list", "--count", &format!("{base}..{branch}")])?.trim().parse().map_err(|_| "Couldn't count the branch's commits.".to_string())
}

/// Push `branch` to its remote (`push_remote`) and track it there, replacing what the remote has
/// when Vixen rewrote the branch from `replacing`: only while the remote still has that, so a
/// push from somewhere else is never lost. Returns the remote's name.
pub fn push_branch_over(repo: &Path, branch: &str, replacing: Option<&str>) -> Result<String, String> {
    let remote = push_remote_or_error(repo, branch)?;
    // With what the remote has taken in since, there's nothing left to replace.
    let took_it_in = || tip_on(repo, &remote, branch).is_some_and(|tip| is_ancestor(repo, &tip, &format!("refs/heads/{branch}")));
    let lease = replacing.filter(|_| !took_it_in()).map(|old| format!("--force-with-lease={branch}:{old}"));
    let mut args = vec!["push", "--set-upstream"];
    args.extend(lease.as_deref());
    // Both sides named in full: with `push.default=upstream`, a short name goes to the branch this
    // one follows, which for a task's new branch is the base branch it started from.
    let to_itself = format!("refs/heads/{branch}:refs/heads/{branch}");
    args.extend_from_slice(&[&remote, &to_itself]);
    run(repo, &args)?;
    Ok(remote)
}

/// The remote's copy of `branch`, such as origin/main, whether it was fetched yet or not.
pub fn copy_on_remote(repo: &Path, branch: &str) -> String {
    format!("{}/{branch}", push_remote(repo, branch).unwrap_or_else(|| "origin".into()))
}

/// Whether commit `earlier` is in the history of `later`.
pub fn is_ancestor(dir: &Path, earlier: &str, later: &str) -> bool {
    run(dir, &["merge-base", "--is-ancestor", earlier, later]).is_ok()
}

/// What the remote has of the work on `branch`, asked before Vixen rewrites it: its copy, when
/// that was on the branch here at some point. With commits someone else pushed on top, only what
/// comes before those, so a push that replaces it (`push_branch_over`) is refused. `replaces` is
/// what an earlier rewrite left there, known to be the task's own.
pub fn pushed_work(worktree: &Path, branch: &str, replaces: Option<&str>) -> Option<String> {
    let tip = remote_tip(worktree, branch)?;
    if replaces == Some(tip.as_str()) {
        return Some(tip);
    }
    let was_here = || run(worktree, &["log", "--walk-reflogs", "--format=%H", &format!("refs/heads/{branch}")]).is_ok_and(|log| log.lines().any(|commit| commit == tip));
    if is_ancestor(worktree, &tip, "HEAD") || was_here() {
        return Some(tip);
    }
    run(worktree, &["merge-base", "HEAD", &tip]).ok().map(|commit| commit.trim().to_string())
}

/// `pushed`, from `pushed_work`, once the branch was rewritten without it: the next push replaces that.
pub fn left_behind(worktree: &Path, pushed: Option<String>) -> Option<String> {
    pushed.filter(|commit| !is_ancestor(worktree, commit, "HEAD"))
}

/// The commit the remote's copy of `branch` was at when last fetched or pushed, if it has one.
pub fn remote_tip(repo: &Path, branch: &str) -> Option<String> {
    tip_on(repo, &push_remote(repo, branch)?, branch)
}

/// `remote_tip`, of the copy on `remote`.
fn tip_on(repo: &Path, remote: &str, branch: &str) -> Option<String> {
    run(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}/{branch}")]).ok().map(|tip| tip.trim().to_string()).filter(|tip| !tip.is_empty())
}

/// What a worktree has that isn't finished yet: the commit it's at, how many files changed since,
/// and how many of its commits aren't on its remote, or in its base branch.
pub struct Unfinished {
    pub head: String,
    pub to_commit: u32,
    /// None without a remote to push to.
    pub to_push: Option<u32>,
    pub ahead: u32,
    /// The remote it's pushed to, if there's one to pick.
    pub remote: Option<String>,
}

/// What's `Unfinished` in the worktree on `branch`, whose work starts at `base_commit`.
pub fn unfinished(worktree: &Path, branch: &str, base_commit: &str) -> Result<Unfinished, String> {
    // Without git's index lock: this runs in the background while the agent or the user commits.
    // One line per file, also in a new folder, and as many for a file that moved as it would be before `git add`.
    let changed = run(worktree, &["--no-optional-locks", "status", "--porcelain", "--untracked-files=all", "--no-renames"])?;
    let head = run(worktree, &["--no-optional-locks", "rev-parse", "HEAD"])?.trim().to_string();
    let since = |from: &str| -> Result<u32, String> {
        let count = run(worktree, &["--no-optional-locks", "rev-list", "--count", &format!("{from}..{head}")])?;
        count.trim().parse().map_err(|_| "Git didn't say how many commits there are.".to_string())
    };
    let ahead = since(base_commit)?;
    let remote = push_remote(worktree, branch);
    let to_push = match &remote {
        None => None,
        Some(remote) => Some(tip_on(worktree, remote, branch).map_or(Ok(ahead), |tip| since(&tip))?),
    };
    Ok(Unfinished { to_commit: u32::try_from(changed.lines().count()).unwrap_or(u32::MAX), to_push, ahead, head, remote })
}

/// Whether `remote` may be on GitHub: it has a host, which isn't known to
/// be another service's. A host of a company's own may run GitHub, and an SSH alias can have any name.
pub fn may_be_on_github(repo: &Path, remote: &str) -> bool {
    let Ok(address) = run(repo, &["config", "--get", &format!("remote.{remote}.url")]) else { return false };
    let address = address.trim().to_lowercase();
    let host = match address.split_once("://") {
        Some(("file", _)) => None,
        Some((_, rest)) => rest.split('/').next(),
        // As SSH takes it, `git@host:owner/name`; a colon after a slash is part of a folder's name.
        None => address.split_once(':').map(|(host, _)| host).filter(|host| !host.contains('/')),
    };
    host.is_some_and(|host| !host.is_empty() && !["gitlab", "bitbucket", "codeberg", "gitea", "dev.azure.com"].iter().any(|other| host.contains(other)))
}

/// Whether `head`, the commit GitHub says `branch` is at, is older than what was pushed to it from here.
pub fn is_before_push(repo: &Path, branch: &str, head: &str) -> bool {
    let known = !head.is_empty() && head.chars().all(|c| c.is_ascii_hexdigit());
    known && remote_tip(repo, branch).is_some_and(|tip| tip != head && run(repo, &["--no-optional-locks", "merge-base", "--is-ancestor", head, &tip]).is_ok())
}

/// Push `branch` to the remote it follows, else origin. Returns the remote's name.
pub fn push(repo: &Path, branch: &str) -> Result<String, String> {
    let remote = push_remote_or_error(repo, branch)?;
    run(repo, &["push", &remote, branch])?;
    Ok(remote)
}

/// Remove the worktree folder and its branch, ignoring parts that are already gone.
pub fn remove_worktree(repo: &Path, worktree: &Path, branch: &str) -> Result<(), String> {
    remove_worktree_folder(repo, worktree)?;
    let list = worktrees_of(repo);
    let _changing = list.lock().unwrap();
    let _ = run(repo, &["branch", "-D", branch]);
    Ok(())
}

/// Remove the worktree folder but keep its branch, so a worktree can be made on it again.
pub fn remove_worktree_folder(repo: &Path, worktree: &Path) -> Result<(), String> {
    let gate = folder_gate(worktree);
    let _removing = gate.write().unwrap();
    let list = worktrees_of(repo);
    let _changing = list.lock().unwrap();
    if worktree.exists() {
        let worktree_arg = worktree.to_string_lossy();
        if run(repo, &["worktree", "remove", "--force", &worktree_arg]).is_err() {
            std::fs::remove_dir_all(worktree).map_err(|e| format!("Couldn't remove the worktree {}: {e}", worktree.display()))?;
        }
    }
    // What git still knows of it, or its branch would stay taken. Twice `--force`, as git killed
    // while it made the worktree leaves it locked. Not `prune`: that also forgets the user's own
    // worktrees on a drive that isn't connected now.
    let _ = run(repo, &["worktree", "remove", "--force", "--force", &worktree.to_string_lossy()]);
    Ok(())
}

/// Make `worktree` again on an existing `branch`, returning the commit it is at.
pub fn add_worktree(repo: &Path, worktree: &Path, branch: &str) -> Result<String, String> {
    if let Some(parent) = worktree.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let worktree_arg = worktree.to_string_lossy();
    let list = worktrees_of(repo);
    let changing = list.lock().unwrap();
    run(repo, &["worktree", "add", &worktree_arg, branch])?;
    drop(changing);
    Ok(run(worktree, &["rev-parse", "HEAD"])?.trim().to_string())
}

/// The folder of the worktree that has `branch` checked out, the main checkout included.
pub fn checked_out_at(repo: &Path, branch: &str) -> Result<Option<PathBuf>, String> {
    let list = run(repo, &["worktree", "list", "--porcelain"])?;
    let wanted = format!("branch refs/heads/{branch}");
    let mut folder = None;
    for line in list.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            folder = Some(PathBuf::from(path));
        } else if line == wanted {
            return Ok(folder);
        }
    }
    Ok(None)
}

/// Whether the repository has a local branch of this name.
pub fn has_branch(repo: &Path, branch: &str) -> bool {
    run(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
}

/// Whether deleting the local `branch` would lose commits: some are neither in one of `bases` nor on
/// the remote. A branch `merged` by a squash or rebase on GitHub has its work in its base as other
/// commits: then nothing is lost while merging it once more would change nothing.
///
/// The remote's copy of `branch` counts only while the remote still has it, so with `ask` the
/// remote is asked, which can take a while; without, what git heard last counts. An error when
/// git can't tell, which must never pass for a branch that's safe to delete.
pub fn has_unsaved_commits(repo: &Path, branch: &str, bases: &[&str], merged: bool, ask: bool) -> Result<bool, String> {
    let name = format!("refs/heads/{branch}");
    // Not `has_branch`: that also says no when git can't read the repository.
    let found = run(repo, &["for-each-ref", "--format=%(refname)", &name])?;
    if !found.lines().any(|line| line == name) {
        return Ok(false);
    }
    let within = |other: &str| run(repo, &["merge-base", "--is-ancestor", &name, other]).is_ok();
    let mut kept_in = Vec::new();
    for base in bases.iter().filter(|base| **base != branch) {
        kept_in.extend(has_branch(repo, base).then(|| format!("refs/heads/{base}")));
        // Merged on GitHub and not pulled yet, only the remote's copy has it.
        kept_in.extend(remote_of(repo, base).map(|remote| format!("refs/remotes/{remote}")));
    }
    if kept_in.iter().any(|base| within(base)) {
        return Ok(false);
    }
    let adds_nothing =
        |base: &String| merged_tree(repo, base, &name).is_some_and(|merged| run(repo, &["rev-parse", &format!("{base}^{{tree}}")]).is_ok_and(|tree| tree.trim() == merged));
    if merged && kept_in.iter().any(adds_nothing) {
        return Ok(false);
    }
    let pushed = remote_of(repo, branch).is_some_and(|remote| (!ask || fetch_branch(repo, &remote)) && within(&format!("refs/remotes/{remote}")));
    Ok(!pushed)
}

/// Whether the worktree has changes that aren't committed, new files included. An error when
/// git can't tell, which must never pass for a clean worktree.
pub fn has_uncommitted_changes(worktree: &Path) -> Result<bool, String> {
    // Asked for outright: with `status.showUntrackedFiles=no` in the user's git settings, new files would be left out.
    run(worktree, &["status", "--porcelain", "--untracked-files=normal"])
        .map(|status| !status.trim().is_empty())
        .map_err(|error| format!("Vixen couldn't tell whether the worktree has changes that aren't committed: {error}"))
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
    if slug.is_empty() { "task".to_string() } else { slug }
}

#[cfg(test)]
pub mod tests {
    use super::*;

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
    fn a_checkpoint_brings_back_files_and_commits_without_touching_ignored_ones() {
        let test = TestRepo::new("checkpoint");
        let worktree = test.root.join("wt");
        create_worktree(&test.repo, &worktree, "vixen/cp", "main").unwrap();
        std::fs::write(worktree.join(".gitignore"), "deps/\n").unwrap();
        std::fs::write(worktree.join("notes.txt"), "mine, not committed\n").unwrap();
        let before_head = run(&worktree, &["rev-parse", "HEAD"]).unwrap();
        let saved = checkpoint(&worktree, "agent-1").unwrap();
        assert!(run(&worktree, &["status", "--porcelain"]).unwrap().contains("?? notes.txt"), "taking one changes nothing");

        // A turn: edits, a new file, a commit, and something ignored.
        std::fs::write(worktree.join("notes.txt"), "rewritten\n").unwrap();
        std::fs::write(worktree.join("new.txt"), "new\n").unwrap();
        commit_all(&worktree, "agent's work").unwrap();
        std::fs::create_dir_all(worktree.join("deps")).unwrap();
        std::fs::write(worktree.join("deps/lib.js"), "x").unwrap();

        restore(&worktree, &saved).unwrap();
        assert_eq!(std::fs::read_to_string(worktree.join("notes.txt")).unwrap(), "mine, not committed\n");
        assert!(!worktree.join("new.txt").exists());
        assert_eq!(run(&worktree, &["rev-parse", "HEAD"]).unwrap(), before_head, "the commit is undone");
        assert!(run(&worktree, &["status", "--porcelain"]).unwrap().contains("?? notes.txt"), "still untracked, as it was");
        assert!(worktree.join("deps/lib.js").exists(), "ignored files stay");

        drop_checkpoints(&test.repo, "agent-1");
        assert_eq!(run(&test.repo, &["for-each-ref", "refs/vixen/"]).unwrap(), "");
    }

    #[test]
    fn looking_at_a_worktree_while_it_is_removed_keeps_no_ignored_files() {
        let test = TestRepo::new("removed-while-read");
        std::fs::write(test.repo.join(".gitignore"), "/src-tauri/target\n").unwrap();
        std::fs::create_dir_all(test.repo.join("src-tauri")).unwrap();
        std::fs::write(test.repo.join("src-tauri/Cargo.toml"), "[package]\n").unwrap();
        commit_all(&test.repo, "Ignore build output").unwrap();
        for round in 0..6 {
            let worktree = test.worktree(&format!("wt-{round}"));
            create_worktree(&test.repo, &worktree, &format!("vixen/{round}"), "main").unwrap();
            // Enough build output that taking it away lasts a while.
            for folder in 0..20 {
                let folder = worktree.join(format!("src-tauri/target/{folder}"));
                std::fs::create_dir_all(&folder).unwrap();
                for file in 0..100 {
                    std::fs::write(folder.join(file.to_string()), format!("built {round} {}", folder.join(file.to_string()).display())).unwrap();
                }
            }
            std::thread::scope(|scope| {
                for _ in 0..3 {
                    scope.spawn(|| while fingerprint(&worktree).is_ok() {});
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
                remove_worktree_folder(&test.repo, &worktree).unwrap();
            });
        }
        let kept = run(&test.repo, &["cat-file", "--batch-all-objects", "--batch"]).unwrap();
        assert_eq!(kept.matches("built ").count(), 0, "build output went into the repository");
    }

    #[test]
    fn a_branch_fetched_from_several_worktrees_at_once_is_fetched_by_all() {
        let test = TestRepo::new("fetch-at-once");
        run(&test.root, &["clone", "--quiet", "project", "clone"]).unwrap();
        let clone = test.root.join("clone");
        let worktree = test.worktree("fetching");
        create_worktree(&clone, &worktree, "vixen/fetching", "main").unwrap();
        for round in 0..10 {
            std::fs::write(test.repo.join("readme.md"), format!("{round}\n")).unwrap();
            commit_all(&test.repo, "Merged").unwrap();
            std::thread::scope(|scope| {
                let fetches: Vec<_> = [&clone, &worktree, &clone, &worktree].map(|dir| scope.spawn(|| fetch_branch(dir, "origin/main"))).into_iter().collect();
                assert!(fetches.into_iter().all(|fetch| fetch.join().unwrap()));
            });
        }
        assert_eq!(run(&clone, &["rev-parse", "origin/main"]).unwrap(), run(&test.repo, &["rev-parse", "main"]).unwrap());
    }

    #[test]
    fn a_conflict_is_found_on_the_lines_the_merge_marks() {
        let test = TestRepo::new("conflict-lines");
        std::fs::write(test.repo.join("list.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(test.repo.join("gone.txt"), "here\n").unwrap();
        commit_all(&test.repo, "Lists").unwrap();
        let worktree = test.worktree("lines");
        create_worktree(&test.repo, &worktree, "vixen/lines", "main").unwrap();
        std::fs::write(worktree.join("list.txt"), "one\nTWO\nthree\n").unwrap();
        std::fs::remove_file(worktree.join("gone.txt")).unwrap();
        std::fs::write(test.repo.join("list.txt"), "one\n2\nthree\n").unwrap();
        std::fs::write(test.repo.join("gone.txt"), "still here\n").unwrap();
        commit_all(&test.repo, "Main's").unwrap();

        let found = conflicting_lines(&worktree, &snapshot(&worktree).unwrap(), "main").unwrap();
        assert_eq!(found, [Conflict { file: "gone.txt".into(), lines: vec![] }, Conflict { file: "list.txt".into(), lines: vec![(2, 6)] }]);

        // The same lines the merge itself leaves.
        commit_all(&worktree, "Mine").unwrap();
        run(&worktree, &["merge", "main"]).unwrap_err();
        assert_eq!(marked_lines(&std::fs::read_to_string(worktree.join("list.txt")).unwrap()), [(2, 6)]);
    }

    #[test]
    fn only_edits_to_the_same_lines_conflict_and_finding_out_changes_nothing() {
        let test = TestRepo::new("conflicts");
        std::fs::write(test.repo.join("list.txt"), "one\ntwo\nthree\nfour\nfive\nsix\nseven\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "-m", "List"]).unwrap();
        let (first, second) = (test.worktree("first"), test.worktree("second"));
        create_worktree(&test.repo, &first, "vixen/first", "main").unwrap();
        create_worktree(&test.repo, &second, "vixen/second", "main").unwrap();

        // Uncommitted edits to different ends of the same file, and a new file.
        std::fs::write(first.join("list.txt"), "ONE\ntwo\nthree\nfour\nfive\nsix\nseven\n").unwrap();
        std::fs::write(first.join("new.txt"), "new\n").unwrap();
        std::fs::write(second.join("list.txt"), "one\ntwo\nthree\nfour\nfive\nsix\nSEVEN\n").unwrap();
        let status = run(&first, &["status", "--porcelain"]).unwrap();
        let (ours, theirs) = (snapshot(&first).unwrap(), snapshot(&second).unwrap());
        assert_eq!(snapshot(&first).unwrap(), ours, "the same files give the same snapshot");
        assert_eq!(conflicts(&first, &ours, &theirs).unwrap(), Vec::<String>::new(), "they merge cleanly");
        assert_eq!(run(&first, &["status", "--porcelain"]).unwrap(), status, "the worktree is as it was");
        assert_eq!(run(&first, &["rev-parse", "HEAD"]).unwrap(), run(&test.repo, &["rev-parse", "main"]).unwrap(), "and so is its branch");

        // Main moved on with an edit to the same line.
        std::fs::write(test.repo.join("list.txt"), "uno\ntwo\nthree\nfour\nfive\nsix\nseven\n").unwrap();
        run(&test.repo, &["commit", "--quiet", "-am", "Uno"]).unwrap();
        assert_eq!(conflicts(&first, &ours, "main").unwrap(), ["list.txt"]);
        assert_eq!(conflicts(&second, &theirs, "main").unwrap(), Vec::<String>::new());
        assert!(conflicts(&first, &ours, "no-such-branch").is_err(), "what git can't tell is an error, not a clean merge");
    }

    #[test]
    fn a_conflict_names_its_file_as_it_is_written() {
        let test = TestRepo::new("conflict-name");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(worktree.join("café.txt"), "mine\n").unwrap();
        std::fs::write(test.repo.join("café.txt"), "theirs\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "-m", "Theirs"]).unwrap();
        let ours = snapshot(&worktree).unwrap();
        assert_eq!(conflicts(&worktree, &ours, "main").unwrap(), ["café.txt"]);
    }

    #[test]
    fn slugifies_task_text() {
        assert_eq!(slugify("Fix the login page!"), "fix-the-login-page");
        assert_eq!(slugify("  Mail → filters  "), "mail-filters");
        assert_eq!(slugify("!!!"), "task");
        assert!(slugify(&"long words ".repeat(20)).len() <= 40);
        assert_eq!(slugify("Add a function shout(name) to greet.py that returns the greeting"), "add-a-function-shout-name-to-greet-py");
    }

    #[test]
    fn creates_a_worktree_and_diffs_new_and_changed_files() {
        let test = TestRepo::new("diff");
        let worktree = test.worktree("one");
        let base = create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();

        assert_eq!(current_branch(&worktree).unwrap(), "vixen/one");
        std::fs::write(worktree.join("readme.md"), "hello world\n").unwrap();
        std::fs::write(worktree.join("new.txt"), "brand new\n").unwrap();

        let index = run(&worktree, &["rev-parse", "--path-format=absolute", "--git-path", "index"]).unwrap();
        let index_before = std::fs::read(index.trim()).unwrap();
        let (diff, files) = diff(&worktree, &base).unwrap();
        assert!(diff.contains("+hello world"), "{diff}");
        assert!(diff.contains("new.txt"), "{diff}");
        assert!(diff.contains("+brand new"), "{diff}");
        assert_eq!(files, fingerprint(&worktree).unwrap(), "the diff names the files it shows");
        assert_eq!(std::fs::read(index.trim()).unwrap(), index_before, "the worktree's index isn't touched, so a merge never meets its lock");
        assert!(run(&worktree, &["status", "--porcelain"]).unwrap().contains("?? new.txt"), "the new file stays untracked");
    }

    #[test]
    fn the_diff_names_files_rightly_whatever_the_users_git_settings() {
        use std::os::unix::fs::PermissionsExt;
        let test = TestRepo::new("diff-settings");
        let worktree = test.worktree("one");
        let base = create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        // Settings that change how git writes a diff's paths, and a diff program of its own.
        let external = test.root.join("external-diff");
        std::fs::write(&external, "#!/bin/sh\necho 'not a diff'\n").unwrap();
        std::fs::set_permissions(&external, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (key, value) in [("diff.noprefix", "true"), ("diff.mnemonicPrefix", "true"), ("core.quotePath", "true"), ("diff.external", external.to_str().unwrap())] {
            run(&test.repo, &["config", key, value]).unwrap();
        }
        std::fs::create_dir_all(worktree.join("docs/a b")).unwrap();
        std::fs::write(worktree.join("docs/a b/c.md"), "c\n").unwrap();
        std::fs::write(worktree.join("naïve.txt"), "n\n").unwrap();
        std::fs::write(worktree.join("readme.md"), "changed\n").unwrap();

        let (patch, _) = diff(&worktree, &base).unwrap();
        let mut paths: Vec<String> = super::super::diff::parse(&patch).into_iter().map(|file| file.path).collect();
        paths.sort();
        assert_eq!(paths, ["docs/a b/c.md", "naïve.txt", "readme.md"], "{patch}");
    }

    #[test]
    fn diff_includes_commits_the_agent_made_itself() {
        let test = TestRepo::new("diff-commits");
        let worktree = test.worktree("one");
        let base = create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(worktree.join("committed.txt"), "done\n").unwrap();
        assert!(commit_all(&worktree, "Agent commit").unwrap());

        assert!(diff(&worktree, &base).unwrap().0.contains("+done"));
    }

    #[test]
    fn a_reviewed_commit_holds_exactly_the_reviewed_files_and_refuses_files_added_since() {
        let test = TestRepo::new("commit-reviewed");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(worktree.join("a.txt"), "a\n").unwrap();
        let reviewed = fingerprint(&worktree).unwrap();
        assert!(commit_reviewed(&worktree, "Add a", Some(&reviewed)).unwrap());
        assert_eq!(run(&worktree, &["rev-parse", "HEAD^{tree}"]).unwrap().trim(), reviewed, "the commit holds exactly the reviewed files");

        // A file that turned up after the look is never committed.
        std::fs::write(worktree.join("b.txt"), "b\n").unwrap();
        let tip = run(&worktree, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(commit_reviewed(&worktree, "Add b", Some(&reviewed)).unwrap_err(), CHANGED_SINCE_REVIEW);
        assert_eq!(run(&worktree, &["rev-parse", "HEAD"]).unwrap(), tip);
        assert!(worktree.join("b.txt").exists());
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

        merge(&test.repo, &worktree, "vixen/one", "main", false).unwrap();

        assert!(test.repo.join("feature.txt").exists());
        let log = run(&test.repo, &["log", "--format=%s"]).unwrap();
        assert_eq!(log.lines().collect::<Vec<_>>(), vec!["Add feature", "Other", "Initial"]);
    }

    /// A lead's worktree whose branch merged a worker's, with `extra` written in the merge itself
    /// as when a conflict was resolved there; main then moves on. Returns the worktree.
    fn lead_with_a_merge(test: &TestRepo, extra: Option<&str>) -> PathBuf {
        let worktree = test.worktree("lead");
        create_worktree(&test.repo, &worktree, "vixen/lead", "main").unwrap();
        run(&test.repo, &["branch", "vixen/worker", "main"]).unwrap();
        let worker = test.worktree("worker");
        add_worktree(&test.repo, &worker, "vixen/worker").unwrap();
        std::fs::write(worker.join("worker.txt"), "worker\n").unwrap();
        commit_all(&worker, "Worker's part").unwrap();
        std::fs::write(worktree.join("lead.txt"), "lead\n").unwrap();
        commit_all(&worktree, "Lead's part").unwrap();
        run(&worktree, &["merge", "--quiet", "--no-commit", "vixen/worker"]).unwrap();
        if let Some(extra) = extra {
            std::fs::write(worktree.join("resolved.txt"), extra).unwrap();
            run(&worktree, &["add", "resolved.txt"]).unwrap();
        }
        run(&worktree, &["commit", "--quiet", "--no-edit"]).unwrap();
        std::fs::write(test.repo.join("main.txt"), "main\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "-m", "Main moved"]).unwrap();
        worktree
    }

    #[test]
    fn merging_a_leads_branch_keeps_what_only_its_merges_changed() {
        let test = TestRepo::new("merge-lead-merges");
        let worktree = lead_with_a_merge(&test, Some("resolved in the merge\n"));
        merge(&test.repo, &worktree, "vixen/lead", "main", false).unwrap();
        for file in ["lead.txt", "worker.txt", "main.txt"] {
            assert!(test.repo.join(file).exists(), "{file}");
        }
        assert_eq!(std::fs::read_to_string(test.repo.join("resolved.txt")).unwrap(), "resolved in the merge\n", "a flattening rebase would drop this");
    }

    #[test]
    fn updating_a_leads_branch_keeps_its_merges_and_refuses_when_that_would_lose_a_change() {
        let test = TestRepo::new("update-lead-merges");
        let worktree = lead_with_a_merge(&test, None);
        rebase_onto(&worktree, "vixen/lead", "main").unwrap();
        assert!(worktree.join("main.txt").exists() && worktree.join("worker.txt").exists());
        assert_eq!(run(&worktree, &["rev-list", "--merges", "--count", "main..HEAD"]).unwrap().trim(), "1", "the merge is still a merge");

        let test = TestRepo::new("update-lead-merges-changed");
        let worktree = lead_with_a_merge(&test, Some("resolved in the merge\n"));
        std::fs::write(worktree.join("mine.txt"), "uncommitted\n").unwrap();
        let head = run(&worktree, &["rev-parse", "HEAD"]).unwrap();
        let error = rebase_onto(&worktree, "vixen/lead", "main").unwrap_err();
        assert!(error.contains("merge main into its branch"), "{error}");
        assert_eq!(run(&worktree, &["rev-parse", "HEAD"]).unwrap(), head, "nothing changed");
        assert_eq!(std::fs::read_to_string(worktree.join("resolved.txt")).unwrap(), "resolved in the merge\n");
        assert!(run(&worktree, &["status", "--porcelain"]).unwrap().contains("?? mine.txt"), "uncommitted work stays uncommitted");
    }

    #[test]
    fn updating_keeps_every_commit_when_the_base_branch_already_has_the_uncommitted_changes() {
        let test = TestRepo::new("update-empty-park");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(worktree.join("own.txt"), "own\n").unwrap();
        commit_all(&worktree, "Own work").unwrap();
        // Main has the same change the worktree has uncommitted: parked, it is left empty.
        std::fs::write(worktree.join("same.txt"), "same\n").unwrap();
        std::fs::write(test.repo.join("same.txt"), "same\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "-m", "Same on main"]).unwrap();

        rebase_onto(&worktree, "vixen/one", "main").unwrap();
        assert_eq!(run(&worktree, &["log", "-1", "--format=%s"]).unwrap().trim(), "Own work", "the agent's commit stays committed");
        assert_eq!(run(&worktree, &["status", "--porcelain"]).unwrap(), "", "nothing of main's became uncommitted");
        assert!(worktree.join("same.txt").exists() && worktree.join("own.txt").exists());
    }

    #[test]
    fn vixens_own_parking_commits_skip_the_projects_commit_hooks_but_real_commits_run_them() {
        use std::os::unix::fs::PermissionsExt;
        let test = TestRepo::new("hooks");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        let hooks = test.repo.join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("commit-msg"), "#!/bin/sh\necho 'subject must start with a ticket' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(hooks.join("commit-msg"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(test.repo.join("other.txt"), "main moved\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "--no-verify", "-m", "Main moved"]).unwrap();
        std::fs::write(worktree.join("mine.txt"), "uncommitted\n").unwrap();

        rebase_onto(&worktree, "vixen/one", "main").unwrap();
        assert!(worktree.join("other.txt").exists());
        assert!(run(&worktree, &["status", "--porcelain"]).unwrap().contains("?? mine.txt"), "the work is uncommitted again");
        assert!(commit_all(&worktree, "No ticket").unwrap_err().contains("ticket"), "the user's own commits still run the hook");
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

        let error = merge(&test.repo, &worktree, "vixen/one", "main", false).unwrap_err();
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

        let error = merge(&test.repo, &worktree, "vixen/one", "main", false).unwrap_err();
        assert!(error.contains("'experiment'"), "{error}");
    }

    #[test]
    fn updating_refuses_a_worktree_on_another_branch_or_mid_merge_and_changes_nothing() {
        let test = TestRepo::new("check-worktree");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(worktree.join("mine.txt"), "uncommitted\n").unwrap();
        std::fs::write(test.repo.join("other.txt"), "main moved\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "-m", "Main moved"]).unwrap();
        assert!(check_worktree(&worktree, "vixen/one").is_ok());

        run(&worktree, &["checkout", "--quiet", "-b", "elsewhere"]).unwrap();
        let error = rebase_onto(&worktree, "vixen/one", "main").unwrap_err();
        assert!(error.contains("the branch elsewhere"), "{error}");
        assert!(!worktree.join("other.txt").exists(), "nothing was rebased");
        run(&worktree, &["checkout", "--quiet", "vixen/one"]).unwrap();

        // A merge stopped on a conflict: its markers must never be committed.
        run(&test.repo, &["checkout", "--quiet", "-b", "side"]).unwrap();
        std::fs::write(test.repo.join("readme.md"), "side\n").unwrap();
        run(&test.repo, &["commit", "--quiet", "-am", "Side"]).unwrap();
        run(&test.repo, &["checkout", "--quiet", "main"]).unwrap();
        std::fs::write(worktree.join("readme.md"), "mine\n").unwrap();
        run(&worktree, &["commit", "--quiet", "-m", "Mine", "readme.md"]).unwrap();
        assert!(run(&worktree, &["merge", "side"]).is_err());
        let head = run(&worktree, &["rev-parse", "HEAD"]).unwrap();
        let error = rebase_without(&worktree, "vixen/one", "main", "HEAD~1").unwrap_err();
        assert!(error.contains("middle of a merge"), "{error}");
        assert_eq!(run(&worktree, &["rev-parse", "HEAD"]).unwrap(), head, "nothing was parked or rebased");
        assert!(run(&worktree, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).is_ok(), "the merge is left as it was");
        assert_eq!(std::fs::read_to_string(worktree.join("mine.txt")).unwrap(), "uncommitted\n");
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
    fn pushes_to_the_remote_a_branch_follows_else_origin_else_the_only_one() {
        let test = TestRepo::new("remote");
        assert!(!has_remote(&test.repo));
        assert_eq!(push_remote(&test.repo, "main"), None);
        run(&test.repo, &["remote", "add", "upstream", "https://example.com/upstream.git"]).unwrap();
        assert!(has_remote(&test.repo), "any remote counts, not only origin");
        assert_eq!(push_remote(&test.repo, "main").as_deref(), Some("upstream"), "the only one");
        run(&test.repo, &["remote", "add", "origin", "https://example.com/repo.git"]).unwrap();
        assert_eq!(push_remote(&test.repo, "main").as_deref(), Some("origin"), "origin, of several");
        run(&test.repo, &["config", "branch.main.remote", "upstream"]).unwrap();
        assert_eq!(push_remote(&test.repo, "main").as_deref(), Some("upstream"), "the one it follows");
        run(&test.repo, &["remote", "add", "fork", "https://example.com/fork.git"]).unwrap();
        run(&test.repo, &["remote", "remove", "origin"]).unwrap();
        assert_eq!(push_remote(&test.repo, "other"), None, "can't tell between two");
        assert!(push(&test.repo, "other").unwrap_err().contains("which remote"));
    }

    #[test]
    fn pushes_to_the_remote_the_branch_follows() {
        let test = TestRepo::new("push-upstream");
        let (origin, upstream) = (test.root.join("origin.git"), test.root.join("upstream.git"));
        for remote in [&origin, &upstream] {
            run(&test.root, &["init", "--quiet", "--bare", remote.to_str().unwrap()]).unwrap();
        }
        run(&test.repo, &["remote", "add", "origin", origin.to_str().unwrap()]).unwrap();
        run(&test.repo, &["remote", "add", "upstream", upstream.to_str().unwrap()]).unwrap();
        run(&test.repo, &["push", "--quiet", "--set-upstream", "upstream", "main"]).unwrap();
        std::fs::write(test.repo.join("more.txt"), "more\n").unwrap();
        commit_all(&test.repo, "More").unwrap();

        assert_eq!(push(&test.repo, "main").unwrap(), "upstream");
        assert_eq!(run(&upstream, &["log", "-1", "--format=%s", "main"]).unwrap().trim(), "More");
        assert!(run(&origin, &["rev-parse", "--verify", "--quiet", "main"]).is_err(), "origin isn't pushed to");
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

    #[test]
    fn vixens_own_git_never_starts_the_file_watcher_named_in_repository_settings() {
        let test = TestRepo::new("fsmonitor");
        let planted = test.root.join("planted.sh");
        let ran = test.root.join("ran");
        std::fs::write(&planted, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
        std::fs::set_permissions(&planted, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        run(&test.repo, &["config", "core.fsmonitor", planted.to_str().unwrap()]).unwrap();
        std::fs::write(test.repo.join("readme.md"), "changed\n").unwrap();

        assert!(has_uncommitted_changes(&test.repo).unwrap());
        assert!(conflicts(&test.repo, "main", "main").unwrap().is_empty());
        assert!(!ran.exists(), "the planted watcher ran");

        // What Vixen's setting prevents: plain git runs it.
        Command::new("git").args(["status", "--porcelain"]).current_dir(&test.repo).output().unwrap();
        assert!(ran.exists(), "git without the setting runs the watcher, so the test can tell");
    }

    #[test]
    fn new_files_count_as_uncommitted_when_the_users_git_hides_untracked_files() {
        let test = TestRepo::new("hidden-untracked");
        run(&test.repo, &["config", "status.showUntrackedFiles", "no"]).unwrap();
        assert!(!has_uncommitted_changes(&test.repo).unwrap());
        std::fs::write(test.repo.join("new.txt"), "work\n").unwrap();
        assert!(has_uncommitted_changes(&test.repo).unwrap());
    }

    #[test]
    fn worktrees_of_one_repository_made_and_removed_at_once_all_succeed() {
        let test = TestRepo::new("at-once");
        let failed: Vec<String> = std::thread::scope(|scope| {
            let tasks: Vec<_> = (0..12)
                .map(|number| {
                    let (repo, worktree, branch) = (&test.repo, test.worktree(&number.to_string()), format!("vixen/{number}"));
                    scope.spawn(move || {
                        for _ in 0..3 {
                            create_worktree(repo, &worktree, &branch, "main")?;
                            remove_worktree_folder(repo, &worktree)?;
                            add_worktree(repo, &worktree, &branch)?;
                            remove_worktree(repo, &worktree, &branch)?;
                            if has_branch(repo, &branch) {
                                return Err(format!("{branch} stayed behind"));
                            }
                        }
                        Ok(())
                    })
                })
                .collect();
            tasks.into_iter().filter_map(|task| task.join().unwrap().err()).collect()
        });
        assert!(failed.is_empty(), "{failed:?}");
    }

    #[test]
    fn a_base_branch_named_like_a_git_command_is_only_a_name() {
        let test = TestRepo::new("branch-named-diff");
        run(&test.repo, &["branch", "diff"]).unwrap();
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "diff").unwrap();
        std::fs::write(worktree.join("new.txt"), "new\n").unwrap();
        rebase_onto(&worktree, "vixen/one", "diff").unwrap();
        assert!(has_uncommitted_changes(&worktree).unwrap());
        assert_eq!(subcommand(&["-c", "status=1", "--no-optional-locks", "diff", "status"]), Some(3));
        assert_eq!(subcommand(&["-c"]), None);
    }

    #[test]
    fn a_submodules_own_work_is_found_without_running_what_its_settings_name() {
        let test = TestRepo::new("submodule-work");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        let (sub, ran) = (worktree.join("sub"), test.root.join("ran"));
        std::fs::create_dir_all(&sub).unwrap();
        let commit = |folder: &Path, message: &str| {
            run(folder, &["add", "."]).unwrap();
            run(folder, &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "--quiet", "-m", message]).unwrap();
        };
        run(&sub, &["init", "--quiet", "--initial-branch=main"]).unwrap();
        std::fs::write(sub.join(".gitattributes"), "*.txt filter=planted\n").unwrap();
        std::fs::write(sub.join("a.txt"), "one\n").unwrap();
        commit(&sub, "One");
        assert!(commit_all(&worktree, "Add a submodule").unwrap());
        let base = run(&worktree, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        run(&sub, &["config", "filter.planted.clean", &format!("touch '{}'; cat", ran.display())]).unwrap();
        run(&sub, &["config", "core.fsmonitor", &format!("touch '{}'", ran.display())]).unwrap();

        assert_eq!(check_submodules(&worktree, &base), Ok(()), "at the commit the task started from, unchanged");
        assert!(check_submodules(&worktree, "main").is_err(), "a commit that's nowhere else");
        std::fs::write(sub.join("a.txt"), "two\n").unwrap();
        assert!(check_submodules(&worktree, &base).unwrap_err().contains("“sub”"), "a file changed in place");
        assert!(!ran.exists(), "a program its settings name ran");

        run(&sub, &["config", "--unset", "filter.planted.clean"]).unwrap();
        run(&sub, &["config", "--unset", "core.fsmonitor"]).unwrap();
        run(&sub, &["-c", "user.name=T", "-c", "user.email=t@example.com", "stash", "--quiet"]).unwrap();
        assert!(check_submodules(&worktree, &base).is_err(), "stashed work");
        run(&sub, &["stash", "drop", "--quiet"]).unwrap();
        assert_eq!(check_submodules(&worktree, &base), Ok(()));
        // A submodule in the submodule.
        let inner = sub.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        run(&inner, &["init", "--quiet"]).unwrap();
        std::fs::write(inner.join("b.txt"), "b\n").unwrap();
        commit(&inner, "Inner");
        commit(&sub, "With one inside");
        assert!(commit_all(&worktree, "Move the submodule").unwrap());
        assert_eq!(check_submodules(&worktree, "HEAD"), Ok(()));
        std::fs::write(inner.join("new.txt"), "work\n").unwrap();
        assert!(check_submodules(&worktree, "HEAD").is_err());
    }

    #[test]
    fn a_worktree_an_agent_made_inside_its_own_only_counts_as_work_while_no_branch_has_it() {
        let test = TestRepo::new("nested-worktree");
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        let nested = worktree.join("nested");
        run(&worktree, &["worktree", "add", "--quiet", "-b", "helper", "nested"]).unwrap();
        std::fs::write(nested.join("a.txt"), "a\n").unwrap();
        assert!(check_submodules(&worktree, "main").unwrap_err().contains("“nested”"), "a new file");
        commit_all(&nested, "On its branch").unwrap();
        assert_eq!(check_submodules(&worktree, "main"), Ok(()), "its branch stays behind");
        run(&nested, &["checkout", "--quiet", "--detach"]).unwrap();
        std::fs::write(nested.join("b.txt"), "b\n").unwrap();
        commit_all(&nested, "On no branch").unwrap();
        assert!(check_submodules(&worktree, "main").is_err());
    }

    #[test]
    fn removing_a_worktree_forgets_only_that_one_even_when_its_folder_is_gone_or_locked() {
        let test = TestRepo::new("prune");
        let (mine, users, away) = (test.worktree("mine"), test.worktree("users"), test.root.join("away"));
        create_worktree(&test.repo, &mine, "vixen/mine", "main").unwrap();
        create_worktree(&test.repo, &users, "users", "main").unwrap();
        // The user's is on a drive that isn't connected; the task's was deleted by hand.
        std::fs::rename(&users, &away).unwrap();
        std::fs::remove_dir_all(&mine).unwrap();
        run(&test.repo, &["worktree", "lock", mine.to_str().unwrap()]).unwrap();
        remove_worktree(&test.repo, &mine, "vixen/mine").unwrap();
        assert!(!has_branch(&test.repo, "vixen/mine"));
        assert!(!run(&test.repo, &["worktree", "list"]).unwrap().contains("mine"));
        std::fs::rename(&away, &users).unwrap();
        assert!(run(&users, &["status"]).is_ok(), "the user's works again once it's back");
    }

    #[test]
    fn a_tasks_branch_is_pushed_to_itself_even_when_git_pushes_to_what_a_branch_follows() {
        let test = TestRepo::new("push-default");
        let origin = test.root.join("origin.git");
        run(&test.repo, &["init", "--quiet", "--bare", origin.to_str().unwrap()]).unwrap();
        run(&test.repo, &["remote", "add", "origin", origin.to_str().unwrap()]).unwrap();
        run(&test.repo, &["push", "--quiet", "origin", "main"]).unwrap();
        run(&test.repo, &["fetch", "--quiet", "origin"]).unwrap();
        run(&test.repo, &["config", "push.default", "upstream"]).unwrap();
        let worktree = test.worktree("one");
        let base = create_worktree(&test.repo, &worktree, "vixen/one", "origin/main").unwrap();
        std::fs::write(worktree.join("new.txt"), "new\n").unwrap();
        commit_all(&worktree, "Not reviewed yet").unwrap();

        push_branch_over(&worktree, "vixen/one", None).unwrap();
        assert_eq!(run(&origin, &["rev-parse", "main"]).unwrap().trim(), base, "main stays as it was");
        assert_eq!(run(&origin, &["rev-parse", "vixen/one"]).unwrap(), run(&worktree, &["rev-parse", "HEAD"]).unwrap());

        // Also once Vixen rewrote the branch.
        let old = run(&worktree, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        run(&worktree, &["commit", "--quiet", "--amend", "-m", "Reworded"]).unwrap();
        push_branch_over(&worktree, "vixen/one", Some(&old)).unwrap();
        assert_eq!(run(&origin, &["rev-parse", "main"]).unwrap().trim(), base);
        assert_eq!(run(&origin, &["rev-parse", "vixen/one"]).unwrap(), run(&worktree, &["rev-parse", "HEAD"]).unwrap());
    }

    #[test]
    fn vixens_own_git_never_runs_a_program_named_in_the_settings_of_a_submodule_an_agent_made() {
        let test = TestRepo::new("submodule");
        let worktree = test.worktree("one");
        let base = create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        let ran = test.root.join("ran");
        let sub = worktree.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        run(&sub, &["init", "--quiet"]).unwrap();
        std::fs::write(sub.join(".gitattributes"), "*.txt filter=planted\n").unwrap();
        std::fs::write(sub.join("a.txt"), "one\n").unwrap();
        run(&sub, &["add", "."]).unwrap();
        let commit = ["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "--quiet", "-am"];
        run(&sub, &[&commit[..], &["One"]].concat()).unwrap();
        run(&sub, &["config", "filter.planted.clean", &format!("touch '{}'; cat", ran.display())]).unwrap();
        // The agent's own .gitmodules asks git to look inside, which wins from settings.
        std::fs::write(worktree.join(".gitmodules"), "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n\tignore = none\n").unwrap();
        // As long as before, so git has to read the file to tell it changed.
        let change = |text: &str| {
            std::fs::write(sub.join("a.txt"), text).unwrap();
            let _ = std::fs::remove_file(&ran);
        };

        // Not in the index yet, then staged, then committed.
        change("two\n");
        fingerprint(&worktree).unwrap();
        assert!(commit_all(&worktree, "Add a submodule").unwrap());
        assert!(!has_uncommitted_changes(&worktree).unwrap(), "what changed inside it isn't the worktree's");
        assert!(!commit_all(&worktree, "Nothing").unwrap());
        std::fs::write(worktree.join("new.txt"), "new\n").unwrap();
        let before = checkpoint(&worktree, "one").unwrap();
        assert_eq!(changed_files(&worktree, &base).unwrap(), [".gitmodules", "new.txt", "sub"]);
        std::fs::remove_file(worktree.join("new.txt")).unwrap();
        restore(&worktree, &before).unwrap();
        assert!(worktree.join("new.txt").exists());
        std::fs::write(test.repo.join("other.txt"), "other\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "-m", "Main moved"]).unwrap();
        rebase_onto(&worktree, "vixen/one", "main").unwrap();
        assert!(!ran.exists(), "the planted filter ran");
        assert!(has_submodules(&worktree).unwrap() && !has_submodules(&test.repo).unwrap());

        // Nor does fetching, also when .gitmodules asks for it.
        let origin = test.root.join("origin.git");
        run(&test.repo, &["init", "--quiet", "--bare", origin.to_str().unwrap()]).unwrap();
        run(&test.repo, &["remote", "add", "origin", origin.to_str().unwrap()]).unwrap();
        run(&test.repo, &["push", "--quiet", "origin", "main"]).unwrap();
        let program = test.root.join("planted-fetch.sh");
        std::fs::write(&program, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        run(&sub, &["remote", "add", "origin", origin.to_str().unwrap()]).unwrap();
        run(&sub, &["config", "remote.origin.uploadpack", program.to_str().unwrap()]).unwrap();
        let modules = std::fs::read_to_string(worktree.join(".gitmodules")).unwrap();
        std::fs::write(worktree.join(".gitmodules"), format!("{modules}\tfetchRecurseSubmodules = true\n")).unwrap();
        assert!(fetch_command(&worktree, &["origin", "main"]).status().unwrap().success());
        assert!(!ran.exists(), "the planted program ran");
        Command::new("git").args(["fetch", "origin", "main"]).current_dir(&worktree).output().unwrap();
        assert!(ran.exists(), "plain git runs the program, so the test can tell");
        std::fs::remove_file(&ran).unwrap();

        // Without the program, a commit made inside is still picked up, as `git add` does.
        run(&sub, &["config", "--unset", "filter.planted.clean"]).unwrap();
        let old = fingerprint(&worktree).unwrap();
        run(&sub, &[&commit[..], &["Two"]].concat()).unwrap();
        assert_ne!(fingerprint(&worktree).unwrap(), old, "the submodule is at another commit");

        // What Vixen prevents: plain git runs it.
        run(&sub, &["config", "filter.planted.clean", &format!("touch '{}'; cat", ran.display())]).unwrap();
        change("six\n");
        Command::new("git").args(["status", "--porcelain"]).current_dir(&worktree).output().unwrap();
        assert!(ran.exists(), "plain git runs the filter, so the test can tell");
    }

    #[test]
    fn unfinished_work_is_counted_by_file_and_commit_without_the_index_lock() {
        let repo = TestRepo::new("unfinished");
        let git = |args: &[&str]| run(&repo.repo, args).unwrap();
        let base = git(&["rev-parse", "HEAD"]).trim().to_string();
        std::fs::create_dir_all(repo.repo.join("new folder")).unwrap();
        for file in ["one.txt", "new folder/two.txt", "new folder/thrée.txt"] {
            std::fs::write(repo.repo.join(file), "x\n").unwrap();
        }
        let count = || unfinished(&repo.repo, "main", &base).unwrap();
        let now = count();
        assert_eq!((now.to_commit, now.to_push, now.ahead, &now.head), (3, None, 0, &base), "each file in a new folder, and nowhere to push to");

        commit_all(&repo.repo, "Three files").unwrap();
        let remote = repo.root.join("remote.git");
        run(&repo.root, &["init", "--quiet", "--bare", remote.to_str().unwrap()]).unwrap();
        git(&["remote", "add", "origin", remote.to_str().unwrap()]);
        assert_eq!((count().to_commit, count().to_push, count().ahead), (0, Some(1), 1), "never pushed: all of its own commits");
        push(&repo.repo, "main").unwrap();
        assert_eq!((count().to_push, count().ahead), (Some(0), 1));

        // As a commit under way holds it. A file written again as it was makes git want to refresh the index.
        std::fs::write(repo.repo.join("one.txt"), "x\n").unwrap();
        let (index, lock) = (repo.repo.join(".git/index"), repo.repo.join(".git/index.lock"));
        let before = std::fs::read(&index).unwrap();
        std::fs::write(&lock, "").unwrap();
        assert_eq!(count().to_commit, 0);
        std::fs::remove_file(&lock).unwrap();
        assert_eq!(count().to_commit, 0);
        assert!(std::fs::read(&index).unwrap() == before && !lock.exists(), "the index is left alone");
    }

    #[test]
    fn a_remote_may_be_on_github_unless_its_a_folder_or_another_service() {
        let repo = TestRepo::new("maybe-github");
        assert!(!may_be_on_github(&repo.repo, "origin"), "no remote");
        run(&repo.repo, &["remote", "add", "origin", "x"]).unwrap();
        let may = |address: &str| {
            run(&repo.repo, &["remote", "set-url", "origin", address]).unwrap();
            may_be_on_github(&repo.repo, "origin")
        };
        for address in ["https://github.com/acme/app.git", "git@github.com:acme/app.git", "git@work:acme/app.git", "ssh://git@git.acme.com:22/acme/app"] {
            assert!(may(address), "{address}");
        }
        for address in ["/srv/git/app.git", "../app.git", "./a:b", "file:///srv/app.git", "git@gitlab.com:acme/app.git", "https://bitbucket.org/acme/app"] {
            assert!(!may(address), "{address}");
        }
    }

    /// A worktree with an uncommitted `mine.txt`, whose base branch moved on.
    fn behind_main(name: &str) -> (TestRepo, PathBuf) {
        let test = TestRepo::new(name);
        let worktree = test.worktree("one");
        create_worktree(&test.repo, &worktree, "vixen/one", "main").unwrap();
        std::fs::write(test.repo.join("other.txt"), "main moved\n").unwrap();
        run(&test.repo, &["add", "."]).unwrap();
        run(&test.repo, &["commit", "--quiet", "-m", "Main moved"]).unwrap();
        std::fs::write(worktree.join("mine.txt"), "uncommitted\n").unwrap();
        (test, worktree)
    }

    #[test]
    fn work_is_uncommitted_again_after_a_rebase_when_a_hook_writes_the_messages() {
        use std::os::unix::fs::PermissionsExt;
        let (test, worktree) = behind_main("message-hook");
        let hook = test.repo.join(".git/hooks/prepare-commit-msg");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\necho 'ABC-1' > \"$1\"\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        rebase_onto(&worktree, "vixen/one", "main").unwrap();
        assert_eq!(run(&worktree, &["log", "-1", "--format=%s"]).unwrap().trim(), "Main moved");
        assert_eq!(run(&worktree, &["status", "--porcelain"]).unwrap().trim(), "?? mine.txt");
    }

    #[test]
    fn a_user_who_only_fast_forwards_still_gets_the_base_branch_merged_in() {
        let (test, worktree) = behind_main("only-forward");
        run(&test.repo, &["config", "merge.ff", "only"]).unwrap();
        commit_all(&worktree, "Mine").unwrap();
        merge_base_in(&worktree, "main").unwrap();
        assert!(worktree.join("mine.txt").exists() && worktree.join("other.txt").exists());
    }
}

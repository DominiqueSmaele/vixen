//! New projects: a folder made into a git repository so agents can work in it, and the
//! scratch project that chats about no project in particular run in. Agents always work in a
//! git repository, so a chat without a project gets one of its own in Vixen's data folder.

use super::{AgentManager, Project, git};
use crate::agents::setup::ProjectSettings;
use std::path::{Path, PathBuf};

/// The id of the scratch project: the screen starts chats with No project in it.
pub const SCRATCH_ID: &str = "scratch";
/// What the screen calls the scratch project.
const SCRATCH_NAME: &str = "No project";
/// The scratch project's repository, in Vixen's data folder.
const SCRATCH_FOLDER: &str = "scratch";
/// The branch a repository Vixen makes starts on.
const FIRST_BRANCH: &str = "main";
/// The first commit of a repository Vixen makes.
const FIRST_COMMIT: &str = "First commit";
/// Who commits in a repository Vixen makes when git doesn't know the user's name and email.
const FALLBACK_NAME: &str = "Vixen";
const FALLBACK_EMAIL: &str = "vixen@localhost";

impl AgentManager {
    /// Make `path` a project: the folder is made if it's missing, and made a git repository with
    /// a first commit of the files in it if it isn't one yet.
    pub fn create_project(&self, path: &Path) -> Result<Project, String> {
        if !path.is_absolute() {
            return Err(format!("Give the whole path of the new project, such as ~/code/{}.", path.display()));
        }
        std::fs::create_dir_all(path).map_err(|e| format!("Couldn't make the folder {}: {e}", path.display()))?;
        make_repository(path, &[])?;
        self.add_project(path)
    }

    /// The projects as the screen lists them: the user's, then No project, before its first chat too.
    pub fn projects_with_scratch(&self) -> Vec<Project> {
        let mut projects = self.projects();
        if !projects.iter().any(|project| project.scratch) {
            projects.push(self.scratch_entry());
        }
        projects
    }

    /// The scratch project, its repository made the first time a chat needs it.
    pub(super) fn scratch_project(&self) -> Result<Project, String> {
        // Under the lock, so two first chats don't both make the repository.
        let mut projects = self.projects.lock().unwrap();
        let known = projects.iter().find(|project| project.scratch).cloned();
        // Asked for often, as agents work: once made, only a quick look that it's still there.
        if let Some(project) = &known
            && was_committed_to(&project.path.join(".git"))
        {
            return Ok(project.clone());
        }
        let project = known.unwrap_or_else(|| self.scratch_entry());
        std::fs::create_dir_all(&project.path).map_err(|e| format!("Couldn't make the folder for chats without a project, {}: {e}", project.path.display()))?;
        // Vixen's own repository: the user's signing key and hooks have no say in it, or could stop it.
        make_repository(&project.path, &["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])?;
        if !projects.iter().any(|known| known.scratch) {
            projects.push(project.clone());
            self.save_projects(&projects);
        }
        Ok(project)
    }

    fn scratch_entry(&self) -> Project {
        Project {
            id: SCRATCH_ID.into(),
            name: SCRATCH_NAME.into(),
            path: self.data_dir.join(SCRATCH_FOLDER),
            base_branch: FIRST_BRANCH.into(),
            settings: ProjectSettings::default(),
            app: super::project_app::AppSettings::default(),
            scratch: true,
            dismissed_instructions: Vec::new(),
        }
    }
}

/// Whether `dir` is the top of a git repository, not only a folder inside one.
fn is_repository_root(dir: &Path) -> bool {
    let Ok(top) = git::run(dir, &["rev-parse", "--show-toplevel"]) else { return false };
    let resolved = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    resolved(&PathBuf::from(top.trim())) == resolved(dir)
}

/// Whether the repository of Vixen's own has its first commit, told from its files: running git
/// each time would be slow. When they don't tell, `make_repository` looks properly.
fn was_committed_to(git_dir: &Path) -> bool {
    git_dir.join("refs/heads").join(FIRST_BRANCH).is_file() || git_dir.join("packed-refs").is_file()
}

/// `git init` in `dir` unless it's a repository, then a first commit of what's in it unless it
/// has one, so agents have a branch to start from. What stopped halfway is finished the next time.
/// `options` go before the commit command.
fn make_repository(dir: &Path, options: &[&str]) -> Result<(), String> {
    if !is_repository_root(dir) {
        git::run(dir, &["init", "--quiet", &format!("--initial-branch={FIRST_BRANCH}")]).map_err(|e| format!("Couldn't make {} a git repository: {e}", dir.display()))?;
    } else if git::run(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() {
        return Ok(());
    }
    // Commits need a name and email; without them git refuses, so this repository gets Vixen's.
    for (key, fallback) in [("user.name", FALLBACK_NAME), ("user.email", FALLBACK_EMAIL)] {
        if git::run(dir, &["config", key]).is_err() {
            git::run(dir, &["config", key, fallback])?;
        }
    }
    git::run(dir, &["add", "--all"])?;
    let commit = [options, &["commit", "--quiet", "--allow-empty", "-m", FIRST_COMMIT]].concat();
    git::run(dir, &commit).map_err(|e| format!("Couldn't make the first commit in {}: {e}", dir.display()))?;
    Ok(())
}

/// For an agent in the scratch project, in place of the prompt about the project's checkout.
pub(super) fn scratch_prompt(folder: &Path, looking: bool, instructions: &str) -> String {
    let files = if looking {
        format!(
            "Your working directory, {folder}, is empty. If the task needs files, make them there: the first time you write or edit \
             a file, or run a command that does more than read, Vixen sets {folder} up as a scratch git worktree and asks you to \
             do it again there.",
            folder = folder.display()
        )
    } else {
        format!("Your working directory, {}, is a scratch folder for any files the task needs.", folder.display())
    };
    let mut prompt = format!(
        "You are running inside Vixen, in a chat that isn't about any project of the user's. Answer the user directly. {files} \
         Don't look through the user's other folders unless they ask."
    );
    if !instructions.trim().is_empty() {
        prompt.push_str("\n\nThe user's own instructions for every task:\n");
        prompt.push_str(instructions.trim());
    }
    prompt
}

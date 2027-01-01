//! Each project's own version of its languages, for everything Vixen runs in it. Whatever starts
//! something for a project takes its environment through `AgentManager::language_env`, so no
//! place can forget the versions; `crate::languages` decides which they are.

use super::{AgentManager, Entry, Project};
use crate::languages::{self, Choice, Language, Languages, LanguagesView, PhpSettings, PhpView, ProjectLanguage, Users, view::note_users};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::process::Command;

/// The command that starts the coding CLI at `path`, for a process that gets `env`. When that
/// has versions of the project's own, a CLI written for Node still runs on the login shell's:
/// only what it starts gets the project's.
pub(super) fn cli_command(path: &Path, login_env: &[(String, String)], env: &[(String, String)]) -> Command {
    if !languages::has_versions(env) {
        return Command::new(path);
    }
    let (program, first) = languages::with_its_own_node(path, login_env);
    let mut command = Command::new(program);
    command.args(first);
    command
}

impl AgentManager {
    /// Give projects their own versions of languages. Set once, when the app starts; without
    /// it, as in most tests, everything runs with the login shell's.
    pub fn set_languages(&self, languages: Arc<Languages>) {
        let _ = self.languages.set(languages);
    }

    /// `env` for anything that runs in `folder`, which is the project's own or one of its
    /// worktrees: the versions the project picks, or asks for in that folder, go first on its
    /// PATH. An error says which picked version is gone. May run a program to ask its version,
    /// so it's never called while holding a lock.
    pub(crate) fn language_env(&self, project: &Project, folder: &Path, env: Vec<(String, String)>) -> Result<Vec<(String, String)>, String> {
        match self.languages.get() {
            Some(languages) => languages.environment(&project.settings.languages, folder, env),
            None => Ok(env),
        }
    }

    /// Refuse to start on a project whose picked version is gone, before anything is made for it.
    pub(super) fn check_languages(&self, project: &Project) -> Result<(), String> {
        self.language_env(project, &project.path, self.launch.wait().env.clone()).map(drop)
    }

    /// Say in the task's conversation which version its project asks for in vain.
    pub(super) fn tell_of_missing_languages(&self, id: &str, project: &Project, folder: &Path) {
        let Some(languages) = self.languages.get() else { return };
        let choices = languages.choices(&project.settings.languages, folder, &self.launch.wait().env);
        for text in choices.iter().filter_map(Choice::notice) {
            if let Ok(index) = self.update(id, |saved| saved.transcript.push(Entry::Notice { text, is_error: false })) {
                self.emit_entry(id, index);
            }
        }
    }

    fn known_languages(&self) -> Result<Arc<Languages>, String> {
        self.languages.get().cloned().ok_or_else(|| "Vixen is still starting. Try again in a moment.".to_string())
    }

    /// What runs on which version: the projects, as they are and in their tasks' worktrees, and
    /// the login shell. Runs off the async threads, as it reads files and may ask programs.
    fn language_users(&self, languages: &Languages) -> Users {
        let env = self.login_env();
        let mut users = Users::new();
        for one in languages.in_login_shell(&env) {
            users.entry((one.language, one.id())).or_default().push("Your login shell".into());
        }
        let worktrees: Vec<(String, PathBuf)> = self
            .agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.archived.is_none())
            .map(|saved| (saved.agent.project_id.clone(), saved.agent.worktree.clone()))
            .collect();
        for project in self.projects() {
            let own = worktrees.iter().filter(|(id, worktree)| *id == project.id && worktree.join(".git").exists()).map(|(_, worktree)| worktree);
            for folder in std::iter::once(&project.path).chain(own) {
                note_users(&mut users, &project.name, &languages.choices(&project.settings.languages, folder, &env));
            }
        }
        users
    }

    /// The names of what runs on the version `id` of a language.
    fn users_of(&self, languages: &Languages, language: &str, id: &str) -> Vec<String> {
        Language::from_id(language).and_then(|language| self.language_users(languages).remove(&(language, id.to_string()))).unwrap_or_default()
    }

    /// The Services view's Languages part.
    pub async fn languages_view(self: &Arc<Self>) -> Result<LanguagesView, String> {
        let (languages, manager) = (self.known_languages()?, self.clone());
        tokio::task::spawn_blocking(move || languages.view(&manager.login_env(), &manager.language_users(&languages)))
            .await
            .map_err(|e| format!("Vixen couldn't look for languages: {e}"))
    }

    /// Ask Homebrew which versions it has, looking for new ones first with `update`.
    pub async fn refresh_languages(&self, update: bool) -> Result<(), String> {
        self.known_languages()?.refresh_formulas(update).await
    }

    pub async fn install_language(&self, language: &str, line: &str) -> Result<(), String> {
        self.known_languages()?.install(language, line).await
    }

    /// Update a version; refused when that takes it away from what runs on it, unless `even_in_use`.
    pub async fn update_language(&self, language: &str, id: &str, even_in_use: bool) -> Result<(), String> {
        let languages = self.known_languages()?;
        languages.update(language, id, even_in_use, || self.users_of(&languages, language, id)).await
    }

    /// Remove a version; refused while something runs on it, unless `even_in_use`.
    pub async fn remove_language(&self, language: &str, id: &str, even_in_use: bool) -> Result<(), String> {
        let languages = self.known_languages()?;
        languages.remove(language, id, even_in_use, || self.users_of(&languages, language, id)).await
    }

    /// What a project runs with of each language, for its settings. `picks` are those on the
    /// screen, which may not be saved yet.
    pub async fn project_languages(&self, id: &str, picks: &languages::Picks) -> Result<Vec<ProjectLanguage>, String> {
        languages::check_picks(picks)?;
        let project = self.project(id)?;
        Ok(self.known_languages()?.project_view(picks, &project.path, &self.login_env()).await)
    }

    /// A Homebrew PHP's settings and extensions.
    pub async fn php_view(&self, id: &str) -> Result<PhpView, String> {
        self.known_languages()?.php_view(id, &self.login_env()).await
    }

    pub fn save_php(&self, id: &str, settings: PhpSettings) -> Result<(), String> {
        self.known_languages()?.save_php(id, settings)
    }

    pub async fn add_php_extension(&self, id: &str, name: &str) -> Result<(), String> {
        self.known_languages()?.add_php_extension(id, name, &self.login_env()).await
    }

    pub fn remove_php_extension(&self, id: &str, name: &str) -> Result<(), String> {
        self.known_languages()?.remove_php_extension(id, name)
    }

    /// The arguments for the terminal's `shell`, so the versions in `env` stay first in it, and
    /// what to show before its first prompt.
    pub(super) fn terminal_shell(&self, shell: &Path, env: &mut Vec<(String, String)>) -> (Vec<String>, &'static str) {
        match self.languages.get() {
            Some(languages) => languages::shell::terminal(shell, &languages.shell_dir(), env),
            None => (vec!["-l".into()], ""),
        }
    }
}

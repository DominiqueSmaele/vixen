//! Each project's own version of its languages, for everything Vixen runs in it. Whatever starts
//! something for a project takes its environment through `AgentManager::language_env`, so no
//! place can forget the versions; `crate::languages` decides which they are.

use super::{AgentManager, Entry, Project};
use crate::languages::{self, Choice, Languages};
use std::path::Path;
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

    /// The arguments for the terminal's `shell`, so the versions in `env` stay first in it, and
    /// what to show before its first prompt.
    pub(super) fn terminal_shell(&self, shell: &Path, env: &mut Vec<(String, String)>) -> (Vec<String>, &'static str) {
        match self.languages.get() {
            Some(languages) => languages::shell::terminal(shell, &languages.shell_dir(), env),
            None => (vec!["-l".into()], ""),
        }
    }
}

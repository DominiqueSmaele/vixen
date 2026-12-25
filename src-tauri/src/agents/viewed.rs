//! The files of a task's changes the user marked as viewed. A mark holds the fingerprint of the
//! changes that were on screen, so it only counts while the file's changes are still those. The
//! marks are saved with the task, and go with it.

use super::AgentManager;

impl AgentManager {
    /// Mark the file at `path` as viewed with the `fingerprint` its changes had on screen, or
    /// take its mark away. Like pinning, it doesn't count as something happening in the task.
    pub fn set_file_viewed(&self, id: &str, path: String, fingerprint: Option<String>) -> Result<(), String> {
        let pending = {
            let mut agents = self.agents.lock().unwrap();
            let saved = agents.get_mut(id).ok_or("That agent no longer exists.")?;
            match fingerprint {
                Some(fingerprint) => saved.viewed.insert(path, fingerprint),
                None => saved.viewed.remove(&path),
            };
            Self::serialize(saved).ok_or("Vixen couldn't save which files you viewed.")?
        };
        self.try_write_saved(pending)
    }
}

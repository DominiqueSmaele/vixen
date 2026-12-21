//! The `--mcp-config` a Claude Code agent reaches Vixen's tools with, handed over as a file
//! only the user can read rather than as the JSON itself. It holds the agent's token for
//! Vixen's hub, and any process on the Mac can read another's arguments (`ps -axww`), the
//! commands of sandboxed agents included, which could then act as that agent. The sandbox
//! keeps its commands from reading the folder these files are in.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The folder in Vixen's data folder that holds the files while their agents run.
pub const FOLDER: &str = "mcp";

/// One agent's MCP config, removed when this is dropped: when its Claude Code ended.
#[derive(Debug)]
pub struct McpConfigFile {
    path: PathBuf,
}

impl McpConfigFile {
    /// Write `config` for the agent `agent` into `data_dir`, readable by the user alone.
    pub fn write(data_dir: &Path, agent: &str, config: &str) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let folder = data_dir.join(FOLDER);
        let failed = |e: std::io::Error| format!("Vixen couldn't save how the agent reaches its tools in {}: {e}", folder.display());
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder).map_err(failed)?;
        let name: String = agent.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let path = folder.join(format!("{name}-{}-{}.json", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(failed)?;
        // From here on, dropping it removes it, written or not.
        let written = Self { path };
        file.write_all(config.as_bytes()).map_err(failed)?;
        Ok(written)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for McpConfigFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Remove the files a Vixen that stopped without cleaning up left behind. Their tokens died
/// with it, but they needn't lie around.
pub fn remove_leftovers(data_dir: &Path) {
    let _ = std::fs::remove_dir_all(data_dir.join(FOLDER));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_config_is_a_file_only_the_user_can_read_and_goes_away_with_the_agent() {
        let data = std::env::temp_dir().join(format!("vixen-mcp-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let file = McpConfigFile::write(&data, "agent/../1", r#"{"token":"secret"}"#).unwrap();
        let path = file.path().to_path_buf();
        assert!(path.starts_with(data.join(FOLDER)), "{}", path.display());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"token":"secret"}"#);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(data.join(FOLDER)).unwrap().permissions().mode() & 0o777, 0o700);
        let other = McpConfigFile::write(&data, "agent/../1", "{}").unwrap();
        assert_ne!(other.path(), path, "each run gets its own file");
        drop(file);
        assert!(!path.exists());
        remove_leftovers(&data);
        assert!(!data.join(FOLDER).exists());
    }
}

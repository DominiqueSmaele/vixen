//! Makes a fresh worktree usable straight away: the untracked files and installed
//! dependencies of the main checkout are copied in, so the agent can run tests.

use std::path::Path;
use std::process::Command;

/// Untracked files copied as they are.
const FILES: &[&str] = &[".env", ".env.testing"];

/// Installed dependencies and build output. Copied, never symlinked: Composer's
/// autoloader resolves its real path, so a symlinked `vendor` would load the main
/// checkout's classes instead of the agent's.
const FOLDERS: &[&str] = &["vendor", "node_modules", "public/build"];

/// Returns what was copied, for the transcript.
pub fn prepare(project: &Path, worktree: &Path) -> Result<Vec<String>, String> {
    let mut copied = Vec::new();

    for file in FILES {
        let (source, target) = (project.join(file), worktree.join(file));
        if source.is_file() && !target.exists() {
            std::fs::copy(&source, &target).map_err(|e| format!("Couldn't copy {file}: {e}"))?;
            copied.push(file.to_string());
        }
    }

    for folder in FOLDERS {
        let (source, target) = (project.join(folder), worktree.join(folder));
        if source.is_dir() && !target.exists() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            clone_folder(&source, &target).map_err(|e| format!("Couldn't copy {folder}: {e}"))?;
            copied.push(folder.to_string());
        }
    }

    Ok(copied)
}

/// `cp -c` makes an APFS clone: instant and taking no extra disk space until a file changes.
fn clone_folder(source: &Path, target: &Path) -> Result<(), String> {
    let attempt = |flags: &str| {
        Command::new("/bin/cp")
            .arg(flags)
            .arg(source)
            .arg(target)
            .output()
            .map_err(|e| e.to_string())
            .and_then(|output| {
                if output.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
                }
            })
    };

    attempt("-Rc").or_else(|_| {
        let _ = std::fs::remove_dir_all(target);
        attempt("-R")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_env_files_and_dependency_folders() {
        let root = std::env::temp_dir().join(format!("vixen-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (project, worktree) = (root.join("project"), root.join("worktree"));
        std::fs::create_dir_all(project.join("vendor/composer")).unwrap();
        std::fs::create_dir_all(project.join("public/build")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(project.join(".env"), "APP_KEY=secret\n").unwrap();
        std::fs::write(project.join("vendor/composer/autoload.php"), "<?php\n").unwrap();
        std::fs::write(project.join("public/build/manifest.json"), "{}").unwrap();

        let copied = prepare(&project, &worktree).unwrap();

        assert_eq!(copied, vec![".env", "vendor", "public/build"]);
        assert_eq!(std::fs::read_to_string(worktree.join(".env")).unwrap(), "APP_KEY=secret\n");
        assert!(worktree.join("vendor/composer/autoload.php").is_file());
        assert!(!worktree.join("vendor").is_symlink(), "vendor must be a real copy");
        assert!(worktree.join("public/build/manifest.json").is_file());

        // A worktree that already has them is left alone.
        std::fs::write(worktree.join(".env"), "CHANGED=1\n").unwrap();
        assert!(prepare(&project, &worktree).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(worktree.join(".env")).unwrap(), "CHANGED=1\n");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn does_nothing_for_a_project_without_them() {
        let root = std::env::temp_dir().join(format!("vixen-setup-empty-{}", std::process::id()));
        let (project, worktree) = (root.join("project"), root.join("worktree"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();

        assert!(prepare(&project, &worktree).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(root);
    }
}

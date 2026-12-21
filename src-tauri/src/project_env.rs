//! The project's own `.env`, in its main checkout, as the editor in Vixen's window reads and
//! saves it: the file new worktrees copy and the user's own app reads.
//!
//! What a save always keeps:
//! - Only `<project>/.env` changes: never a worktree's copy, never any other file.
//! - It never overwrites what it didn't see: if the file isn't what the editor opened (changed in
//!   another editor, created or removed since), it's refused and the file stays as it is. That's
//!   checked right before the new file takes its place; another program writing in that instant
//!   isn't locked out, as no lock other editors respect exists.
//! - The file is the old text or the new, never half of each: the new text goes to a file beside
//!   it, then takes its place. A failed save leaves the old file and nothing else behind.
//! - The file keeps its permissions (a new one is the owner's alone); through a symbolic link,
//!   the file it points to changes and the link stays.
//! - Saves happen one at a time, so of two at once the second finds the file changed.
//! - What the file holds never goes into an error message: it holds secrets.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// The file's name, in the project's folder.
pub const NAME: &str = ".env";
/// The longest `.env` the editor saves; any real one is far shorter.
const MOST_BYTES: usize = 1024 * 1024;
/// Permissions for a `.env` that didn't exist yet: it holds secrets.
const NEW_MODE: u32 = 0o600;

/// One save at a time, in any project: the check and the rename go together.
static SAVING: Mutex<()> = Mutex::new(());
static TEMPORARY: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ProjectEnv {
    /// Where the file is, to show the user.
    pub path: String,
    /// What it holds; None when the project has no `.env` yet.
    pub text: Option<String>,
}

/// The `.env` in the project's folder `project`.
pub fn path(project: &Path) -> PathBuf {
    project.join(NAME)
}

/// What the project's `.env` holds now.
pub fn read(project: &Path) -> Result<ProjectEnv, String> {
    let path = path(project);
    Ok(ProjectEnv { text: current(&path)?, path: path.to_string_lossy().into_owned() })
}

/// Save `text` as the project's `.env`, if it still holds `expected` (None: if there is none).
pub fn save(project: &Path, text: &str, expected: Option<&str>) -> Result<(), String> {
    if text.len() > MOST_BYTES {
        return Err("That's too long for a .env: it can be at most 1 MB.".into());
    }
    if !project.is_dir() {
        return Err(format!("The project's folder isn't there any more: {}", project.display()));
    }
    let _saving = SAVING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let link = path(project);
    if current(&link)?.as_deref() != expected {
        return Err("The .env changed since you opened it, so Vixen didn't save over it. Close the editor and open it again to see what it holds now.".into());
    }
    // Through a link, the file it points to; else the file itself, or where it will be.
    let target = match std::fs::canonicalize(&link) {
        Ok(real) => real,
        Err(error) if error.kind() == ErrorKind::NotFound => link.clone(),
        Err(error) => return Err(format!("Couldn't find where the .env is: {error}")),
    };
    let mode = match std::fs::metadata(&target) {
        Ok(metadata) => metadata.permissions().mode() & 0o7777,
        Err(_) => NEW_MODE,
    };
    replace(&target, text.as_bytes(), mode).map_err(|error| format!("Couldn't save the .env: {error}"))
}

/// What the file at `path` holds; None if there's none.
fn current(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| "The .env isn't plain text (UTF-8), so Vixen can't edit it.".to_string()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) if error.kind() == ErrorKind::IsADirectory => Err("The project's .env is a folder, not a file.".into()),
        Err(error) => Err(format!("Couldn't read the .env: {error}")),
    }
}

/// Put `bytes` in `target` all at once: written beside it, then renamed over it.
fn replace(target: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let folder = target.parent().ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "the .env has no folder"))?;
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let temporary = folder.join(format!("{name}.vixen-{}-{}.tmp", std::process::id(), TEMPORARY.fetch_add(1, Ordering::Relaxed)));
    let written = (|| {
        let mut file: File = OpenOptions::new().write(true).create_new(true).mode(mode).open(&temporary)?;
        // The umask may have taken bits away from what the old file had.
        file.set_permissions(Permissions::from_mode(mode))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("vixen-project-env-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn entries(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn saves_the_text_as_typed_comments_order_and_all() {
        let project = folder("saves");
        let old = "# Mail\nMAIL_HOST=127.0.0.1\n\nAPP_KEY=old\n";
        std::fs::write(project.join(".env"), old).unwrap();
        assert_eq!(read(&project).unwrap().text.as_deref(), Some(old));
        let new = "# Mail\nMAIL_HOST=127.0.0.1\n\nAPP_KEY=\"new value\"\nSTRIPE_KEY=sk_test_1";
        save(&project, new, Some(old)).unwrap();
        assert_eq!(std::fs::read_to_string(project.join(".env")).unwrap(), new);
        assert_eq!(entries(&project), vec![".env"], "no temporary file is left behind");
    }

    #[test]
    fn never_saves_over_a_change_it_did_not_see() {
        let project = folder("stale");
        std::fs::write(project.join(".env"), "A=1\n").unwrap();
        let opened = read(&project).unwrap().text;
        std::fs::write(project.join(".env"), "A=1\nB=from-vs-code\n").unwrap();
        let error = save(&project, "A=2\n", opened.as_deref()).unwrap_err();
        assert!(error.contains("changed since you opened it"), "{error}");
        assert_eq!(std::fs::read_to_string(project.join(".env")).unwrap(), "A=1\nB=from-vs-code\n");

        // Created or removed since it was opened counts too.
        let missing = folder("stale-missing");
        std::fs::write(missing.join(".env"), "MADE=elsewhere\n").unwrap();
        assert!(save(&missing, "A=1\n", None).is_err());
        assert_eq!(std::fs::read_to_string(missing.join(".env")).unwrap(), "MADE=elsewhere\n");
        std::fs::remove_file(missing.join(".env")).unwrap();
        assert!(save(&missing, "A=1\n", Some("MADE=elsewhere\n")).is_err());
        assert!(!missing.join(".env").exists());
    }

    #[test]
    fn creates_a_missing_env_for_the_owner_alone() {
        let project = folder("new");
        assert_eq!(read(&project).unwrap().text, None);
        save(&project, "APP_ENV=local\n", None).unwrap();
        assert_eq!(std::fs::read_to_string(project.join(".env")).unwrap(), "APP_ENV=local\n");
        assert_eq!(std::fs::metadata(project.join(".env")).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn keeps_the_files_permissions_and_its_symbolic_link() {
        let project = folder("link");
        let shared = folder("link-shared");
        std::fs::write(shared.join("app.env"), "A=1\n").unwrap();
        std::fs::set_permissions(shared.join("app.env"), Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(shared.join("app.env"), project.join(".env")).unwrap();

        save(&project, "A=2\n", Some("A=1\n")).unwrap();
        assert!(std::fs::symlink_metadata(project.join(".env")).unwrap().file_type().is_symlink(), "the link stays a link");
        assert_eq!(std::fs::read_to_string(shared.join("app.env")).unwrap(), "A=2\n", "the file it points to changed");
        assert_eq!(std::fs::metadata(shared.join("app.env")).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(entries(&shared), vec!["app.env"]);
    }

    #[test]
    fn a_failed_save_leaves_the_old_file_and_nothing_else() {
        let project = folder("failed");
        std::fs::write(project.join(".env"), "A=1\n").unwrap();
        // A folder Vixen may not write in: the temporary file can't be made.
        std::fs::set_permissions(&project, Permissions::from_mode(0o555)).unwrap();
        let result = save(&project, "A=2\n", Some("A=1\n"));
        std::fs::set_permissions(&project, Permissions::from_mode(0o755)).unwrap();
        let error = result.unwrap_err();
        assert!(error.starts_with("Couldn't save the .env"), "{error}");
        assert_eq!(std::fs::read_to_string(project.join(".env")).unwrap(), "A=1\n");
        assert_eq!(entries(&project), vec![".env"]);
    }

    #[test]
    fn of_two_saves_at_once_only_one_lands() {
        let project = folder("race");
        std::fs::write(project.join(".env"), "A=0\n").unwrap();
        let results: Vec<Result<(), String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (1..=8)
                .map(|n| {
                    let project = &project;
                    scope.spawn(move || save(project, &format!("A={n}\n"), Some("A=0\n")))
                })
                .collect();
            handles.into_iter().map(|handle| handle.join().unwrap()).collect()
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1, "{results:?}");
        let saved = std::fs::read_to_string(project.join(".env")).unwrap();
        assert!(saved != "A=0\n" && saved.starts_with("A="), "{saved}");
        assert_eq!(entries(&project), vec![".env"]);
    }

    #[test]
    fn errors_never_hold_what_the_file_holds() {
        let project = folder("secret");
        std::fs::write(project.join(".env"), "SECRET=hunter2\n").unwrap();
        let error = save(&project, "SECRET=correct-horse\n", Some("SECRET=other\n")).unwrap_err();
        assert!(!error.contains("hunter2") && !error.contains("correct-horse") && !error.contains("other"), "{error}");
        assert!(save(&project, &"x".repeat(MOST_BYTES + 1), Some("SECRET=hunter2\n")).unwrap_err().contains("1 MB"));
        std::fs::write(project.join(".env"), [0xff, 0xfe]).unwrap();
        assert!(read(&project).unwrap_err().contains("UTF-8"));
    }

    #[test]
    fn only_the_projects_own_env_is_the_one() {
        assert_eq!(path(Path::new("/Users/me/shop")), PathBuf::from("/Users/me/shop/.env"));
        assert!(save(Path::new("/nowhere/at/all"), "A=1\n", None).unwrap_err().contains("isn't there any more"));
    }
}

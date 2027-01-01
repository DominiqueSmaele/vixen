//! The files an agent puts in a page's file field. Chrome only reads a file when the page does,
//! often much later, and runs outside the agents' sandbox. Were it given the agent's own path, a
//! link put there meanwhile would have it send a file from anywhere on the Mac. So each file is
//! checked once it's open, and Chrome gets a copy in a folder agents can't write in.

use crate::engine::tools;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// How the folders with copies start, one per running Vixen. The dot keeps the browser's
/// installer from taking one for a version.
const FOLDER: &str = ".uploads-";
/// Numbers each set of copies, so two never share a folder.
static COPIES: AtomicU64 = AtomicU64::new(0);

/// Copies of the files for one file field, deleted with this.
pub struct Copies {
    folder: PathBuf,
    pub files: Vec<PathBuf>,
}

impl Drop for Copies {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Copy the files at `paths`, all inside `root`, into the browser's folder `dir`.
pub fn copy(dir: &Path, root: &Path, paths: &[String]) -> Result<Copies, String> {
    let folder = dir.join(format!("{FOLDER}{}", std::process::id())).join(COPIES.fetch_add(1, Ordering::Relaxed).to_string());
    let mut copies = Copies { folder, files: Vec::new() };
    for (index, path) in paths.iter().enumerate() {
        let (mut file, name) = open_inside(root, path)?;
        // Each in a folder of its own: two may have the same name, which the page gets to see.
        let place = copies.folder.join(index.to_string());
        let copy = place.join(name);
        std::fs::create_dir_all(&place)
            .and_then(|()| File::create(&copy))
            .and_then(|mut to| std::io::copy(&mut file, &mut to))
            .map_err(|e| format!("Vixen couldn't copy {path} for the browser: {e}"))?;
        copies.files.push(copy);
    }
    Ok(copies)
}

/// The file at `path` opened, and its name; an error unless it's really inside `root`.
fn open_inside(root: &Path, path: &str) -> Result<(File, std::ffi::OsString), String> {
    let real = tools::resolve(root, path)?;
    // Without waiting, as opening a pipe would.
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&real).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("There is no file {path}."),
        _ => format!("Couldn't read {path}: {e}"),
    })?;
    let about = file.metadata().map_err(|e| format!("Couldn't read {path}: {e}"))?;
    if about.is_dir() {
        return Err(format!("{path} is a folder. Name the files in it."));
    }
    if !about.is_file() {
        return Err(format!("{path} isn't a file a page can take."));
    }
    // Where the open file is, should a folder on the way have become a link since.
    let root = std::fs::canonicalize(root).map_err(|e| format!("Couldn't find the worktree: {e}"))?;
    if !crate::real_path::of(&file).is_some_and(|opened| opened.starts_with(&root)) {
        return Err(format!("{path} is outside the project. Only files in the agent's worktree can be uploaded."));
    }
    let name = Path::new(path.trim()).file_name().or_else(|| real.file_name()).ok_or_else(|| format!("{path} has no name."))?;
    Ok((file, name.to_os_string()))
}

/// Delete the copies in `dir` of a Vixen that quit or crashed before it could.
pub fn clear_leftovers(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let owner = entry.file_name().to_str().and_then(|name| name.strip_prefix(FOLDER)?.parse::<u32>().ok());
        if owner.is_some_and(|pid| !crate::process::alive(pid)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A browser folder and a worktree, with a secret beside them.
    fn folders(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("vixen-uploads-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (dir, root) = (base.join("browser"), base.join("worktree"));
        std::fs::create_dir_all(root.join("images")).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(base.join("secret.txt"), "secret").unwrap();
        std::fs::write(root.join("images/cat.png"), "a cat").unwrap();
        (base, dir, root)
    }

    fn copied(dir: &Path, root: &Path, path: &str) -> Result<Copies, String> {
        copy(dir, root, &[path.to_string()])
    }

    #[test]
    fn only_files_really_inside_the_worktree_are_copied() {
        let (base, dir, root) = folders("inside");
        symlink(base.join("secret.txt"), root.join("link.png")).unwrap();
        symlink(&base, root.join("out")).unwrap();
        symlink("images/cat.png", root.join("avatar.png")).unwrap();
        let secret = base.join("secret.txt");
        for outside in ["../secret.txt", "images/../../secret.txt", "link.png", "out/secret.txt", secret.to_str().unwrap()] {
            let error = copied(&dir, &root, outside).err().unwrap_or_else(|| panic!("{outside} was copied"));
            assert!(error.contains("is outside the project"), "{outside}: {error}");
        }
        assert!(copied(&dir, &root, "images").err().unwrap().contains("is a folder"));
        assert!(copied(&dir, &root, "dog.png").err().unwrap().contains("There is no file dog.png"));

        let inside = root.join("images/cat.png");
        for (path, name) in [("images/cat.png", "cat.png"), (inside.to_str().unwrap(), "cat.png"), ("avatar.png", "avatar.png")] {
            let copies = copied(&dir, &root, path).unwrap();
            assert_eq!(std::fs::read_to_string(&copies.files[0]).unwrap(), "a cat");
            assert!(copies.files[0].ends_with(name) && copies.files[0].starts_with(&dir), "{:?}", copies.files);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_file_swapped_for_a_link_after_it_was_chosen_isnt_what_the_page_gets() {
        let (base, dir, root) = folders("swapped");
        let copies = copied(&dir, &root, "images/cat.png").unwrap();
        std::fs::remove_file(root.join("images/cat.png")).unwrap();
        symlink(base.join("secret.txt"), root.join("images/cat.png")).unwrap();
        assert_eq!(std::fs::read_to_string(&copies.files[0]).unwrap(), "a cat");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn files_of_one_name_stay_apart_and_copies_go_with_their_tab_or_when_one_fails() {
        let (base, dir, root) = folders("gone");
        std::fs::write(root.join("cat.png"), "another cat").unwrap();
        let copies = copy(&dir, &root, &["cat.png".into(), "images/cat.png".into()]).unwrap();
        let held: Vec<String> = copies.files.iter().map(|file| std::fs::read_to_string(file).unwrap()).collect();
        assert_eq!(held, ["another cat", "a cat"]);
        let mine = copies.folder.parent().unwrap().to_path_buf();
        assert!(copy(&dir, &root, &["cat.png".into(), "../secret.txt".into()]).is_err());
        assert_eq!(std::fs::read_dir(&mine).unwrap().count(), 1, "nothing is left of the set that failed");
        drop(copies);
        assert_eq!(std::fs::read_dir(&mine).unwrap().count(), 0);

        // Left by a Vixen that crashed; no process has this number.
        let left = dir.join(format!("{FOLDER}{}", i32::MAX));
        std::fs::create_dir_all(&left).unwrap();
        clear_leftovers(&dir);
        assert!(!left.exists() && mine.exists(), "another running Vixen's copies stay");
        let _ = std::fs::remove_dir_all(&base);
    }
}

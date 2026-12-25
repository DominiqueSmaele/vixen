//! Putting new text in a file all at once, so whoever reads it gets the old text or the new,
//! never half of each: the text goes to a file of its own first, which then takes the place of
//! the old one. For the editors in Vixen's window (`project_env`, `agents::edit_file`).

use std::ffi::CString;
use std::fs::{File, OpenOptions, Permissions};
use std::io::{Error, ErrorKind};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A file written to take another's place. Deleted when dropped, unless it did.
pub struct Replacement {
    path: PathBuf,
    placed: bool,
}

impl Replacement {
    /// Make a file in `folder`, on the same disk as the one it will replace, that `write` fills.
    /// Its name starts with `name`, and it gets the permissions `mode`.
    pub fn write(folder: &Path, name: &str, mode: u32, write: impl FnOnce(&mut File) -> std::io::Result<()>) -> std::io::Result<Self> {
        let path = folder.join(format!("{name}.vixen-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut file = OpenOptions::new().write(true).create_new(true).mode(mode).open(&path)?;
        // From here on it's deleted however this ends.
        let replacement = Self { path, placed: false };
        // The umask may have taken bits away from what the old file had.
        file.set_permissions(Permissions::from_mode(mode))?;
        write(&mut file)?;
        file.sync_all()?;
        Ok(replacement)
    }

    /// Where it is: the new file, or after `exchange` the old one.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Take the place of `target`, or be it when there's none.
    pub fn replace(mut self, target: &Path) -> std::io::Result<()> {
        std::fs::rename(&self.path, target)?;
        self.placed = true;
        Ok(())
    }

    /// Change places with `target` in one step, which leaves the file that was there to be looked
    /// at. Fails when there's no file at `target`, rather than making one.
    pub fn exchange(&self, target: &Path) -> std::io::Result<()> {
        let c_path = |path: &Path| CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::from(ErrorKind::InvalidInput));
        let (from, to) = (c_path(&self.path)?, c_path(target)?);
        // Both are paths ending in a 0 that live until the call returns.
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } == 0 { Ok(()) } else { Err(Error::last_os_error()) }
    }
}

impl Drop for Replacement {
    fn drop(&mut self) {
        if !self.placed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("vixen-replace-file-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn entries(folder: &Path) -> usize {
        std::fs::read_dir(folder).unwrap().count()
    }

    #[test]
    fn a_write_that_fails_halfway_leaves_nothing_behind() {
        let folder = folder("halfway");
        let failed = Replacement::write(&folder, "a.txt", 0o644, |file| {
            file.write_all(b"half of")?;
            assert_eq!(entries(&folder), 1, "it was being written");
            Err(Error::from(ErrorKind::StorageFull))
        });
        assert_eq!(failed.err().map(|error| error.kind()), Some(ErrorKind::StorageFull));
        assert_eq!(entries(&folder), 0);
    }

    #[test]
    fn exchanging_keeps_the_old_file_to_look_at_and_never_makes_a_missing_one() {
        let folder = folder("exchange");
        let target = folder.join("a.txt");
        let new = Replacement::write(&folder, "a.txt", 0o640, |file| file.write_all(b"new")).unwrap();
        assert_eq!(new.exchange(&target).unwrap_err().kind(), ErrorKind::NotFound);
        assert!(!target.exists());

        std::fs::write(&target, "old").unwrap();
        new.exchange(&target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(std::fs::read_to_string(new.path()).unwrap(), "old");
        drop(new);
        assert_eq!((entries(&folder), std::fs::read_to_string(&target).unwrap().as_str()), (1, "new"));
    }
}

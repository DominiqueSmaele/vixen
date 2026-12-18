//! Where a file Vixen opened really is, as macOS knows it: through no symbolic link, and as it
//! is now, not as it was when a path was looked up before.

use std::fs::File;
use std::os::fd::AsRawFd as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;

/// The path of the open `file`, or `None` if the system can't say.
pub fn of(file: &File) -> Option<PathBuf> {
    let mut buffer = vec![0u8; usize::try_from(libc::PATH_MAX).ok()?];
    // `F_GETPATH` writes at most `PATH_MAX` bytes, the path and its closing 0, into `buffer`.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
        return None;
    }
    let length = buffer.iter().position(|byte| *byte == 0)?;
    buffer.truncate(length);
    Some(PathBuf::from(std::ffi::OsString::from_vec(buffer)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_where_an_open_file_is_now_even_after_it_moved() {
        let folder = std::env::temp_dir().join(format!("vixen-real-path-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let folder = folder.canonicalize().unwrap();
        std::fs::write(folder.join("a.txt"), "a").unwrap();
        let file = File::open(folder.join("a.txt")).unwrap();
        assert_eq!(of(&file), Some(folder.join("a.txt")));
        std::fs::rename(folder.join("a.txt"), folder.join("b.txt")).unwrap();
        assert_eq!(of(&file), Some(folder.join("b.txt")));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

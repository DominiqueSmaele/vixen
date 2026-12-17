//! One Vixen per data folder. Two copies on the same folder, such as the Vixen in
//! Applications and a release build being checked, would each take the other's agents for
//! leftovers of a crash and stop them, and save over each other's tasks. The first to open
//! holds a lock on the folder until it quits; a second one says so and quits.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

/// The file in the data folder that is locked while a Vixen uses it.
const LOCK_FILE: &str = "vixen.lock";
/// How long a Vixen waits for the one before it to let go of the folder: restarting into
/// an update starts the new Vixen a moment before the old one has quit.
const RESTART_WAIT: Duration = Duration::from_secs(5);
/// How often it looks again while it waits.
const RETRY_EVERY: Duration = Duration::from_millis(100);

/// Held for as long as this Vixen uses its data folder. The lock goes with the process, so
/// a Vixen that crashed never keeps the next one out.
pub struct DataLock {
    _file: File,
}

/// Take the data folder for this Vixen, or say why it can't be.
pub fn lock_data_folder(folder: &Path) -> Result<DataLock, String> {
    lock_waiting(folder, RESTART_WAIT)
}

fn lock_waiting(folder: &Path, wait: Duration) -> Result<DataLock, String> {
    let path = folder.join(LOCK_FILE);
    let file = OpenOptions::new().create(true).write(true).truncate(false).open(&path).map_err(|e| format!("Vixen couldn't open {}: {e}", path.display()))?;
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(RETRY_EVERY),
            result => return held(file, result, folder, &path),
        }
    }
}

fn held(file: File, result: Result<(), TryLockError>, folder: &Path, path: &Path) -> Result<DataLock, String> {
    match result {
        Ok(()) => Ok(DataLock { _file: file }),
        Err(TryLockError::WouldBlock) => Err(format!(
            "Another Vixen is already open with the data in {}. Two at once would stop each other's agents, so quit the other one first, or start this one with VIXEN_DATA_DIR set to another folder.",
            folder.display()
        )),
        Err(TryLockError::Error(e)) => Err(format!("Vixen couldn't lock {}: {e}", path.display())),
    }
}

/// Tell the user why this Vixen won't open, in a macOS alert: nothing else of it runs yet.
pub fn explain_and_quit(message: &str) -> ! {
    // The text goes in as arguments, never into the script itself.
    let _ = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", "display alert (item 1 of argv) message (item 2 of argv) as critical", "-e", "end run", "Vixen is already open", message])
        .status();
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-instance-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_second_vixen_on_the_same_data_folder_is_refused_until_the_first_quits() {
        let folder = temp_dir("same");
        let first = lock_data_folder(&folder).unwrap();
        let refused = lock_waiting(&folder, Duration::ZERO).err().unwrap();
        assert!(refused.contains("Another Vixen is already open"), "{refused}");
        assert!(refused.contains(&folder.display().to_string()));

        drop(first);
        assert!(lock_data_folder(&folder).is_ok(), "free again once the first is gone");
    }

    #[test]
    fn a_vixen_restarting_into_an_update_waits_for_the_old_one_to_quit() {
        let folder = temp_dir("restart");
        let old = lock_data_folder(&folder).unwrap();
        let quitting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(old);
        });
        assert!(lock_data_folder(&folder).is_ok(), "the new one opens once the old one has gone");
        quitting.join().unwrap();
    }

    #[test]
    fn vixens_on_different_data_folders_open_side_by_side() {
        let (one, other) = (temp_dir("one"), temp_dir("other"));
        let _first = lock_data_folder(&one).unwrap();
        assert!(lock_data_folder(&other).is_ok());
    }
}

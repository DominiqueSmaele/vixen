//! Signals to processes Vixen started, in one place. A process id that doesn't fit a
//! `pid_t`, or is 0, is never signalled: a wrapped number or 0 (Vixen's own process group)
//! would reach processes that aren't the one meant.

use std::path::PathBuf;

fn pid_t(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0)
}

/// Send `signal` to the process group `pid` leads.
pub fn signal_group(pid: u32, signal: i32) {
    if let Some(pid) = pid_t(pid) {
        unsafe {
            libc::killpg(pid, signal);
        }
    }
}

/// Send `signal` to the process `pid`.
pub fn signal(pid: u32, signal: i32) {
    if let Some(pid) = pid_t(pid) {
        unsafe {
            libc::kill(pid, signal);
        }
    }
}

/// Whether the process `pid` still runs.
pub fn alive(pid: u32) -> bool {
    pid_t(pid).is_some_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
}

/// Give the child `reads` as its file descriptor 3 and `writes` as 4, the pipe Chrome's
/// `--remote-debugging-pipe` talks over. Both stay open in Vixen until the command is dropped.
pub fn pass_pipes(command: &mut tokio::process::Command, reads: std::os::fd::OwnedFd, writes: std::os::fd::OwnedFd) {
    use std::os::fd::AsRawFd;
    let (read_fd, write_fd) = (reads.as_raw_fd(), writes.as_raw_fd());
    let keep_open = (reads, writes);
    // Runs in the child between fork and exec, so it only makes async-signal-safe calls.
    // Both are first copied above 9, so placing one at 3 or 4 can't overwrite the other.
    unsafe {
        command.pre_exec(move || {
            let _ = &keep_open;
            let high_read = libc::fcntl(read_fd, libc::F_DUPFD, 10);
            let high_write = libc::fcntl(write_fd, libc::F_DUPFD, 10);
            if high_read < 0 || high_write < 0 || libc::dup2(high_read, 3) < 0 || libc::dup2(high_write, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(high_read);
            libc::close(high_write);
            Ok(())
        });
    }
}

/// The program file the process runs.
pub fn program(pid: u32) -> Option<PathBuf> {
    let pid = pid_t(pid)?;
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let size = u32::try_from(buffer.len()).ok()?;
    let length = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), size) };
    let length = usize::try_from(length).ok().filter(|length| *length > 0)?;
    Some(PathBuf::from(String::from_utf8_lossy(&buffer[..length]).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_signals_process_zero_or_a_wrapped_id() {
        assert_eq!(pid_t(0), None);
        assert_eq!(pid_t(u32::MAX), None);
        assert_eq!(pid_t(42), Some(42));
        assert!(alive(std::process::id()));
        assert!(!alive(0));
        assert!(program(std::process::id()).is_some());
    }

    #[tokio::test]
    async fn a_child_reads_and_writes_the_pipes_it_was_given_as_3_and_4() {
        let (child_reads, mut we_write) = std::io::pipe().unwrap();
        let (mut we_read, child_writes) = std::io::pipe().unwrap();
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "read line <&3; echo \"got $line\" >&4"]);
        pass_pipes(&mut command, child_reads.into(), child_writes.into());
        let mut child = command.spawn().unwrap();
        drop(command);
        std::io::Write::write_all(&mut we_write, b"hello\n").unwrap();
        drop(we_write);
        assert!(child.wait().await.unwrap().success());
        let mut answer = String::new();
        std::io::Read::read_to_string(&mut we_read, &mut answer).unwrap();
        assert_eq!(answer, "got hello\n");
    }
}

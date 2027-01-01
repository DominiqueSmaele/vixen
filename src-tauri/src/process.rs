//! Signals to processes Vixen started, in one place. A process id that doesn't fit a
//! `pid_t`, or is 0, is never signalled: a wrapped number or 0 (Vixen's own process group)
//! would reach processes that aren't the one meant.

use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long to wait for killed processes to be gone, which takes the system a moment.
const KILL_PATIENCE: Duration = Duration::from_secs(1);
/// How often `end_groups` looks whether the processes are gone.
const GROUP_POLL: Duration = Duration::from_millis(20);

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

/// Whether anything still runs in the process group `pid` leads.
pub fn group_alive(pid: u32) -> bool {
    pid_t(pid).is_some_and(|pid| unsafe { libc::killpg(pid, 0) } == 0)
}

/// End the process groups `pids` lead and wait until they're gone: asked to stop first, and
/// killed once `grace` has passed.
pub fn end_groups(pids: &[u32], grace: Duration) {
    for (signal, patience) in [(libc::SIGTERM, grace), (libc::SIGKILL, KILL_PATIENCE)] {
        let left = || pids.iter().copied().filter(|pid| group_alive(*pid));
        left().for_each(|pid| signal_group(pid, signal));
        let deadline = Instant::now() + patience;
        while left().next().is_some() && Instant::now() < deadline {
            std::thread::sleep(GROUP_POLL);
        }
    }
}

/// Whether the process `pid` still runs.
pub fn alive(pid: u32) -> bool {
    pid_t(pid).is_some_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
}

/// Whether a program in the process group `pid` leads listens on `port` of this Mac.
pub fn group_listens(pid: u32, port: u16) -> bool {
    let found = std::process::Command::new("/usr/sbin/lsof")
        // `-a`: in that group and on that port, both.
        .args(["-nP", "-t", "-a", "-g", &pid.to_string(), &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
        .stdin(std::process::Stdio::null())
        .output();
    pid_t(pid).is_some() && found.is_ok_and(|output| !output.stdout.is_empty())
}

/// Have `socket` take connections from inside this Mac only, whatever address it listens on. To be
/// called before it's bound.
pub fn only_inside(socket: &impl std::os::fd::AsRawFd) -> std::io::Result<()> {
    let inside = unsafe { libc::if_nametoindex(c"lo0".as_ptr()) };
    let length = libc::socklen_t::try_from(size_of_val(&inside)).map_err(std::io::Error::other)?;
    let set = unsafe { libc::setsockopt(socket.as_raw_fd(), libc::IPPROTO_IP, libc::IP_BOUND_IF, (&raw const inside).cast(), length) };
    // Index 0 would mean every network.
    if inside == 0 || set != 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// Wait for `child` on a thread of its own, so a short program Vixen starts and has no other
/// reason to wait for (`open`, a banner's `osascript`) isn't left behind as a zombie process.
pub fn reap_when_done(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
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

/// When the process started, in microseconds since 1970. With its pid, it tells one process
/// from a later one that was given the same pid, even after the process ran another program.
pub fn started(pid: u32) -> Option<u64> {
    let pid = pid_t(pid)?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    // Fills at most `size` bytes of `info` and says how many it filled.
    let filled = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    if filled != size {
        return None;
    }
    // Every byte was filled, and any bytes make a valid `proc_bsdinfo`.
    let info = unsafe { info.assume_init() };
    info.pbi_start_tvsec.checked_mul(1_000_000)?.checked_add(info.pbi_start_tvusec)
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

    #[test]
    fn ending_a_group_takes_all_of_it_and_kills_what_wont_stop() {
        use std::os::unix::process::CommandExt;
        let start = |script: &str| {
            let child = std::process::Command::new("/bin/sh").args(["-c", script]).process_group(0).spawn().unwrap();
            let pid = child.id();
            reap_when_done(child);
            pid
        };
        let willing = start("sleep 600 & sleep 600");
        // Ignored signals stay ignored in what it starts.
        let stubborn = start("trap '' TERM; while :; do sleep 1; done");
        std::thread::sleep(Duration::from_millis(200));
        assert!(group_alive(willing) && group_alive(stubborn));
        end_groups(&[willing], Duration::from_secs(10));
        assert!(!group_alive(willing));
        end_groups(&[stubborn], Duration::from_millis(200));
        assert!(!group_alive(stubborn));
        assert!(!group_alive(0), "Vixen's own group is never meant");
    }

    #[test]
    fn a_program_vixen_doesnt_wait_for_is_reaped_once_it_ends() {
        let child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = child.id();
        reap_when_done(child);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        // A zombie still counts as alive: only a reaped process is gone.
        while alive(pid) {
            assert!(std::time::Instant::now() < deadline, "{pid} was never reaped");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn a_process_keeps_its_start_time_and_a_later_one_has_another() {
        let mine = started(std::process::id()).unwrap();
        assert_eq!(started(std::process::id()), Some(mine));
        let mut child = std::process::Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let theirs = started(child.id()).unwrap();
        assert!(theirs > mine, "{theirs} after {mine}");
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(started(child.id()), None, "a process that's gone has no start time");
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

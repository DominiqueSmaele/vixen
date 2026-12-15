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
}

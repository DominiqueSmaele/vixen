//! A program on a pseudo-terminal: what the built-in terminal runs its shell on. The
//! program leads a session of its own, so `crate::process::signal_group` reaches
//! everything it starts, and Vixen's own process group is never touched.

use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// The terminal side Vixen holds: write to it to type, and resize it.
pub struct Pty {
    master: File,
}

/// A started program: its terminal, the program itself, and a reader for what it writes.
pub struct Spawned {
    pub pty: Pty,
    pub child: Child,
    pub output: File,
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 }
}

fn close_on_exec(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: fcntl on a descriptor this function borrows; F_SETFD only changes its flags.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Start `program` in `cwd` with exactly `env`, on a new terminal `cols` wide and `rows` high.
pub fn spawn(program: &Path, args: &[&str], cwd: &Path, env: &[(String, String)], cols: u16, rows: u16) -> Result<Spawned, String> {
    let fail = |error: io::Error| format!("Couldn't open a terminal: {error}");
    let mut master: libc::c_int = -1;
    let mut slave: libc::c_int = -1;
    let mut size = winsize(cols, rows);
    // SAFETY: openpty writes two descriptors into the variables it is given; the name and
    // terminal-settings pointers may be null.
    let opened = unsafe { libc::openpty(&raw mut master, &raw mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &raw mut size) };
    if opened != 0 {
        return Err(fail(io::Error::last_os_error()));
    }
    // SAFETY: openpty succeeded, so both are open descriptors nothing else owns.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // Other programs Vixen starts must not inherit either end.
    close_on_exec(&master).map_err(fail)?;
    close_on_exec(&slave).map_err(fail)?;

    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::from(slave.try_clone().map_err(fail)?))
        .stdout(Stdio::from(slave.try_clone().map_err(fail)?))
        .stderr(Stdio::from(slave));
    // SAFETY: between fork and exec the child only calls setsid and ioctl, both safe there.
    // setsid makes it lead a new session and process group; TIOCSCTTY makes the terminal
    // (already its stdin) that session's, so Ctrl-C and job control reach its programs.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY.into(), 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().map_err(|error| format!("Couldn't start {}: {error}", program.display()))?;
    let master = File::from(master);
    let output = master.try_clone().map_err(fail)?;
    Ok(Spawned { pty: Pty { master }, child, output })
}

impl Pty {
    /// Type into the terminal.
    pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
        self.master.write_all(data).map_err(|error| format!("Couldn't type into the terminal: {error}"))
    }

    /// Another handle on the same terminal, to type from another thread.
    pub fn try_clone(&self) -> Result<Pty, String> {
        Ok(Pty { master: self.master.try_clone().map_err(|error| format!("Couldn't open a terminal: {error}"))? })
    }

    /// Tell the program the terminal's new size; it gets SIGWINCH.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        let size = winsize(cols, rows);
        // SAFETY: TIOCSWINSZ reads one winsize from the pointer, which outlives the call.
        if unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &raw const size) } == -1 {
            return Err(format!("Couldn't resize the terminal: {}", io::Error::last_os_error()));
        }
        Ok(())
    }
}

/// Text from bytes that arrive in pieces: a character split between two reads waits for
/// its other half, and bytes that aren't UTF-8 become U+FFFD.
#[derive(Default)]
pub struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        let mut pending = std::mem::take(&mut self.pending);
        pending.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest = pending.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    let Some(length) = error.error_len() else {
                        // The last character isn't complete yet.
                        rest = after;
                        break;
                    };
                    text.push(char::REPLACEMENT_CHARACTER);
                    rest = &after[length..];
                }
            }
        }
        self.pending = rest.to_vec();
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_character_split_between_reads_comes_out_whole() {
        let mut stream = Utf8Stream::default();
        let euro = "€".as_bytes();
        assert_eq!(stream.push(&[b'a', euro[0]]), "a");
        assert_eq!(stream.push(&euro[1..]), "€");
        assert_eq!(stream.push(&[0xff, b'b']), "\u{fffd}b", "a byte that isn't UTF-8 is replaced");
    }

    #[test]
    fn a_program_on_the_terminal_reads_what_is_typed_and_knows_its_size() {
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let Spawned { mut pty, mut child, mut output } = spawn(Path::new("/bin/sh"), &[], Path::new("/"), &env, 100, 30).unwrap();
        pty.write(b"stty size; tty -s && echo has-a-tty; exit\n").unwrap();
        let mut seen = Vec::new();
        // Reading ends with an error once the program and its terminal are gone.
        let _ = output.read_to_end(&mut seen);
        let seen = String::from_utf8_lossy(&seen);
        assert!(seen.contains("30 100"), "{seen}");
        assert!(seen.contains("has-a-tty"), "{seen}");
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn the_program_leads_its_own_process_group() {
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let Spawned { pty, mut child, .. } = spawn(Path::new("/bin/sleep"), &["5"], Path::new("/"), &env, 80, 24).unwrap();
        pty.resize(120, 40).unwrap();
        let pid = child.id();
        // SAFETY: getpgid only reads the process table.
        assert_eq!(unsafe { libc::getpgid(libc::pid_t::try_from(pid).unwrap()) }, libc::pid_t::try_from(pid).unwrap());
        crate::process::signal_group(pid, libc::SIGHUP);
        assert!(!child.wait().unwrap().success());
    }
}

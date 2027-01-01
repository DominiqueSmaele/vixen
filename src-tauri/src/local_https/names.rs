//! Names under `.test` for tasks' apps, which macOS doesn't find by itself: a small DNS server that
//! only this Mac can ask, and the file that has macOS ask it, `/etc/resolver/test`. Herd and Valet
//! use that same file, so Vixen leaves it alone while one of them is installed or anything answers.
//!
//! Writing there takes the user's password. The commands run with it check again that the file is
//! what Vixen saw, so another program's is never overwritten or removed.

use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// What has macOS send `.test` names somewhere.
pub const RESOLVER: &str = "/etc/resolver/test";
/// Where the DNS server listens, unless another program has that port when it's set up.
const FIRST_PORT: u16 = 26053;
const LAST_PORT: u16 = 26073;
/// How long a program may remember an answer, in seconds.
const REMEMBER: u32 = 5;
/// How long to wait after an error before taking questions again.
const AFTER_ERROR: std::time::Duration = std::time::Duration::from_millis(50);
/// The largest question taken. Without extensions, DNS over UDP has 512 bytes.
const MAX_QUESTION: usize = 1500;

/// Answers every name under `.test` with this Mac. Dropped, it stops.
pub struct NameServer {
    pub port: u16,
    listening: JoinHandle<()>,
}

impl NameServer {
    /// Listen on `port`, which macOS was told.
    pub async fn start(port: u16) -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let port = socket.local_addr()?.port();
        let listening = tokio::spawn(async move {
            let mut question = [0; MAX_QUESTION];
            loop {
                let Ok((length, from)) = socket.recv_from(&mut question).await else {
                    // About an earlier answer nobody waited for, as a rule.
                    tokio::time::sleep(AFTER_ERROR).await;
                    continue;
                };
                if let Some(answer) = answer(&question[..length]) {
                    let _ = socket.send_to(&answer, from).await;
                }
            }
        });
        Ok(Self { port, listening })
    }

    /// Listen on a port nothing has, to tell macOS.
    pub async fn start_anywhere() -> Result<Self, String> {
        for port in FIRST_PORT..=LAST_PORT {
            if let Ok(server) = Self::start(port).await {
                return Ok(server);
            }
        }
        Err("Other programs use every port Vixen can answer .test names on. Restart your Mac and try again.".into())
    }

    /// Stop, and wait until the port is free again.
    pub async fn stop(mut self) {
        self.listening.abort();
        let _ = (&mut self.listening).await;
    }
}

impl Drop for NameServer {
    fn drop(&mut self) {
        self.listening.abort();
    }
}

/// The answer to one DNS question (RFC 1035); None for what isn't one.
fn answer(question: &[u8]) -> Option<Vec<u8>> {
    const ADDRESS: [u8; 2] = [0, 1];
    const INTERNET: [u8; 2] = [0, 1];
    let header = question.get(..12)?;
    // An answer, something other than a lookup, or not exactly one question.
    if header[2] & 0xF8 != 0 || header[4..6] != [0, 1] {
        return None;
    }
    let mut end = 12;
    let mut last: &[u8] = &[];
    loop {
        let length = usize::from(*question.get(end)?);
        end += 1;
        if length == 0 {
            break;
        }
        // Longer ones are references to elsewhere, which a question has no use for.
        if length > 63 {
            return None;
        }
        last = question.get(end..end + length)?;
        end += length;
    }
    let (kind, class) = (question.get(end..end + 2)?, question.get(end + 2..end + 4)?);
    let ours = last.eq_ignore_ascii_case(b"test");
    // For other kinds, such as IPv6, the name is there without one of those.
    let found = ours && kind == ADDRESS && class == INTERNET;

    let mut answer = header[..2].to_vec();
    // An answer with authority, keeping whether more servers may be asked; refused for other names.
    answer.extend([0x84 | (header[2] & 1), if ours { 0x80 } else { 0x85 }]);
    answer.extend([0, 1, 0, u8::from(found), 0, 0, 0, 0]);
    answer.extend(&question[12..end + 4]);
    if found {
        // The name is the one at byte 12.
        answer.extend([0xC0, 12]);
        answer.extend(ADDRESS);
        answer.extend(INTERNET);
        answer.extend(REMEMBER.to_be_bytes());
        answer.extend([0, 4]);
        answer.extend(Ipv4Addr::LOCALHOST.octets());
    }
    Some(answer)
}

/// What Vixen writes in the file for a DNS server on `port`. Part of it is its own, so it's told
/// from that of another Vixen.
pub fn content(port: u16) -> String {
    let own: String = crate::hub::random_token().chars().filter(char::is_ascii_alphanumeric).take(12).collect();
    format!("# Made by Vixen for its .test addresses ({own}). Turning those off removes it.\nnameserver 127.0.0.1\nport {port}\n")
}

/// The port in a file Vixen wrote.
pub fn port_in(content: &str) -> Option<u16> {
    content.lines().find_map(|line| line.strip_prefix("port "))?.parse().ok()
}

/// Where Vixen notes what it wrote, beside its folder `dir`: that one goes with the certificate,
/// and this has to stay for as long as the file does.
fn note(dir: &Path) -> PathBuf {
    dir.with_extension("names")
}

/// Note what's about to be written, before it is: a Vixen that stops halfway still knows its own.
pub fn remember(dir: &Path, content: &str) -> Result<(), String> {
    crate::agents::write_atomically(&note(dir), content).map_err(|error| format!("Vixen couldn't note that it sets up .test names, so it didn't: {error}"))
}

pub fn forget(dir: &Path) {
    let _ = std::fs::remove_file(note(dir));
}

/// Whether `found` in the file is what this Vixen wrote.
pub fn is_ours(dir: &Path, found: &str) -> bool {
    std::fs::read_to_string(note(dir)).is_ok_and(|noted| !noted.is_empty() && noted == found)
}

/// The commands that write `content` to `file`, where there's none, or still the one in `replacing`.
fn install_commands(file: &str, content: &str, replacing: Option<&str>) -> String {
    let folder = file.rsplit_once('/').map_or("/", |(folder, _)| folder);
    let remove = replacing.map(|seen| format!("{} && ", remove_commands(file, seen))).unwrap_or_default();
    // `set -C` has the shell refuse a file that's there after all.
    format!("umask 022; /bin/mkdir -p '{folder}' && {remove}set -C && printf '%s' '{content}' > '{file}'")
}

/// The commands that remove `file`, if it's still the one in `content`.
fn remove_commands(file: &str, content: &str) -> String {
    let seen = sha1_smol::Sha1::from(content).digest().to_string();
    format!("[ \"$(/usr/bin/shasum < '{file}' | /usr/bin/cut -c1-40)\" = {seen} ] && /bin/rm '{file}'")
}

/// Have macOS send `.test` names to Vixen, which asks for the user's password.
pub fn install(content: &str, replacing: Option<&str>) -> Result<(), String> {
    as_administrator(&install_commands(RESOLVER, content, replacing), "Vixen wants to have your Mac find .test addresses.")
        .map_err(|error| format!("Your Mac wasn't changed, so addresses stay as they are. {error}").trim_end().to_string())
}

/// Take that away again, which asks for the password too.
pub fn remove(content: &str) -> Result<(), String> {
    as_administrator(&remove_commands(RESOLVER, content), "Vixen wants to stop your Mac sending .test addresses to it.")
        .map_err(|error| format!("Your Mac still sends .test addresses to Vixen. Remove that in Settings → Agents. {error}").trim_end().to_string())
}

/// Run shell `commands` as root once the user typed their password in macOS's own window.
fn as_administrator(commands: &str, why: &str) -> Result<(), String> {
    let script = ["on run argv", "do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges", "end run"];
    let output = Command::new("/usr/bin/osascript")
        .args(script.iter().flat_map(|line| ["-e", line]))
        .args([commands, why])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("macOS couldn't ask for your password: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    // -128: the user pressed Cancel, who knows that.
    Err(if error.contains("(-128)") { String::new() } else { "The file changed meanwhile, or macOS refused. Try again.".into() })
}

/// The program installed on this Mac that needs `.test` names itself. Only whether it's there is
/// looked at, nothing of it is read.
pub fn other_program(home: &Path) -> Option<&'static str> {
    let herd = [PathBuf::from("/Applications/Herd.app"), home.join("Applications/Herd.app")];
    // Its command rather than its settings folder, which stays behind once it's removed.
    let valet = [home.join(".composer/vendor/bin/valet"), home.join(".config/composer/vendor/bin/valet"), "/opt/homebrew/bin/valet".into(), "/usr/local/bin/valet".into()];
    let there = |paths: &[PathBuf]| paths.iter().any(|path| path.exists());
    if there(&herd) {
        Some("Herd")
    } else if there(&valet) {
        Some("Valet")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A question for `name`, of the kind `kind`, with the additional record most programs send.
    fn question(name: &str, kind: u8) -> Vec<u8> {
        let mut question = vec![0xAB, 0xCD, 1, 0, 0, 1, 0, 0, 0, 0, 0, 1];
        for part in name.split('.') {
            question.push(u8::try_from(part.len()).unwrap());
            question.extend(part.as_bytes());
        }
        question.extend([0, 0, kind, 0, 1]);
        question.extend([0, 0, 41, 16, 0, 0, 0, 0, 0, 0, 0]);
        question
    }

    #[test]
    fn names_under_test_are_this_mac_and_others_are_refused() {
        for name in ["fix-login.test", "tenant.Fix-Login.TEST"] {
            let answer = answer(&question(name, 1)).unwrap();
            assert_eq!((&answer[..2], answer[3] & 0x0F, answer[7]), (&[0xAB, 0xCD][..], 0, 1), "{name}");
            assert!(answer.ends_with(&[0, 4, 127, 0, 0, 1]));
        }
        let ipv6 = answer(&question("fix-login.test", 28)).unwrap();
        assert_eq!((ipv6[3] & 0x0F, ipv6[7]), (0, 0), "it's there, without such an address");
        for name in ["example.com", "test.example", "latest"] {
            let other = answer(&question(name, 1)).unwrap();
            assert_eq!((other[3] & 0x0F, other[7]), (5, 0), "{name}");
        }
    }

    #[tokio::test]
    async fn macos_own_dig_understands_the_answers() {
        let server = NameServer::start(0).await.unwrap();
        let dig = |name: &'static str, kind: &'static str| {
            let port = server.port.to_string();
            tokio::task::spawn_blocking(move || {
                let output = Command::new("/usr/bin/dig").args(["@127.0.0.1", "-p", &port, name, kind, "+tries=1", "+time=5"]).output().unwrap();
                String::from_utf8(output.stdout).unwrap()
            })
        };
        let found = dig("tenant.cart.test", "A").await.unwrap();
        assert!(found.contains("status: NOERROR") && found.contains("127.0.0.1\n") && !found.contains("WARNING"), "{found}");
        let ipv6 = dig("cart.test", "AAAA").await.unwrap();
        assert!(ipv6.contains("status: NOERROR") && ipv6.contains("ANSWER: 0"), "{ipv6}");
        assert!(dig("example.com", "A").await.unwrap().contains("status: REFUSED"));
    }

    #[test]
    fn what_is_no_question_gets_no_answer() {
        let good = question("fix-login.test", 1);
        for length in 0..good.len() - 11 {
            assert_eq!(answer(&good[..length]), None, "cut off at {length}");
        }
        let mut reply = good.clone();
        reply[2] |= 0x80;
        assert_eq!(answer(&reply), None, "two servers never keep answering each other");
        let mut reference = good;
        reference[12] = 0xC0;
        assert_eq!(answer(&reference), None);
    }

    #[test]
    fn the_file_is_only_written_or_removed_while_it_is_what_vixen_saw() {
        let dir = std::env::temp_dir().join(format!("vixen-names-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("resolver/test");
        let file = path.display().to_string();
        let run = |commands: String| Command::new("/bin/sh").args(["-c", &commands]).stderr(Stdio::null()).status().unwrap().success();
        let read = || std::fs::read_to_string(&path).unwrap();
        let (ours, theirs) = (content(26053), "nameserver 127.0.0.1\n");
        assert_eq!(port_in(&ours), Some(26053));

        assert!(run(install_commands(&file, &ours, None)));
        assert_eq!(read(), ours);
        std::fs::write(&path, theirs).unwrap();
        assert!(!run(install_commands(&file, &ours, None)), "another program made it meanwhile");
        assert!(!run(install_commands(&file, &ours, Some("something else"))));
        assert!(!run(remove_commands(&file, &ours)));
        assert_eq!(read(), theirs);

        assert!(run(install_commands(&file, &ours, Some(theirs))), "the one the user agreed to replace");
        assert_eq!(read(), ours);
        assert!(run(remove_commands(&file, &ours)) && !path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn valet_is_known_by_its_command_and_not_by_a_folder_it_left() {
        let home = std::env::temp_dir().join(format!("vixen-names-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".config/valet")).unwrap();
        // This Mac may have either itself.
        let before = other_program(&home);
        std::fs::create_dir_all(home.join(".composer/vendor/bin")).unwrap();
        std::fs::write(home.join(".composer/vendor/bin/valet"), "").unwrap();
        assert_eq!(other_program(&home), before.or(Some("Valet")));
        std::fs::create_dir_all(home.join("Applications/Herd.app")).unwrap();
        assert_eq!(other_program(&home), Some("Herd"));
        let _ = std::fs::remove_dir_all(&home);
    }
}

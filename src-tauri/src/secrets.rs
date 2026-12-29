//! API keys in the macOS login Keychain, through `/usr/bin/security`.
//! Keys are written over stdin (`security -i`), never as arguments, so they don't show in `ps`.

use base64::Engine;
use std::io::Write;
use std::process::{Command, Stdio};

const SERVICE: &str = "be.vulpo.vixen.provider";
const SECURITY: &str = "/usr/bin/security";

/// Account names are provider ids: hex, so they need no quoting.
fn check_account(account: &str) -> Result<(), String> {
    if account.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && account.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        Ok(())
    } else {
        Err(format!("Bad keychain account: {account}"))
    }
}

/// Store a key. `crate::providers::validate_key` has already refused spaces and quotes.
pub fn set(account: &str, secret: &str) -> Result<(), String> {
    check_account(account)?;
    crate::providers::validate_key(secret)?;
    let mut child =
        Command::new(SECURITY).arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Couldn't open the Keychain: {e}"))?;
    child.stdin.take().ok_or("No stdin")?.write_all(format!("add-generic-password -U -a {account} -s {SERVICE} -l Vixen -w {secret}\n").as_bytes()).map_err(|e| e.to_string())?;
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    // `security -i` exits 0 even when a command fails: read the key back to be sure.
    if get(account).as_deref() == Some(secret) { Ok(()) } else { Err(format!("Couldn't save the key in the Keychain. {}", String::from_utf8_lossy(&output.stderr).trim())) }
}

pub fn get(account: &str) -> Option<String> {
    check_account(account).ok()?;
    let output = Command::new(SECURITY).args(["find-generic-password", "-a", account, "-s", SERVICE, "-w"]).stderr(Stdio::null()).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim_end_matches('\n').to_string()).filter(|key| !key.is_empty())
}

/// Marks a password kept encoded: it holds characters the `security` tool can't be given.
const ENCODED: &str = "vixen-base64:";

/// Store a password of the user's, which may hold any character, unlike a key.
pub fn set_password(account: &str, password: &str) -> Result<(), String> {
    set(account, &kept(password))
}

/// The password `set_password` stored; one from before it encoded any comes as it is.
pub fn get_password(account: &str) -> Option<String> {
    get(account).map(|kept| read(&kept))
}

/// A password as it's stored: encoded only when it has to be.
fn kept(password: &str) -> String {
    if crate::providers::validate_key(password).is_ok() && !password.starts_with(ENCODED) {
        password.to_string()
    } else {
        format!("{ENCODED}{}", base64::engine::general_purpose::STANDARD.encode(password))
    }
}

fn read(kept: &str) -> String {
    let decoded = kept.strip_prefix(ENCODED).and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok()).and_then(|bytes| String::from_utf8(bytes).ok());
    decoded.unwrap_or_else(|| kept.to_string())
}

pub fn delete(account: &str) {
    if check_account(account).is_ok() {
        let _ = Command::new(SECURITY).args(["delete-generic-password", "-a", account, "-s", SERVICE]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_that_could_inject_commands_are_refused() {
        assert!(check_account("18c2a9f3e1").is_ok());
        for bad in ["", "a b", "a\nadd-generic-password", "a;b", "-s"] {
            assert!(check_account(bad).is_err(), "{bad:?}");
        }
        assert!(set("a b", "key").is_err());
        assert!(set("abc", "two words").is_err());
        assert_eq!(get("a b"), None);
    }

    #[test]
    fn a_password_with_spaces_quotes_or_accents_is_kept_as_typed_and_an_old_one_still_reads() {
        for password in ["abcd efgh ijkl", "it's-me", "pässword", "a\\b\"c", " edge ", "vixen-base64:odd"] {
            let kept = kept(password);
            assert_eq!(crate::providers::validate_key(&kept), Ok(()), "{password}");
            assert_eq!(read(&kept), password);
        }
        assert_eq!(kept("plain-Pass1"), "plain-Pass1");
        assert_eq!(read("saved-before"), "saved-before");
    }
}

//! Vixen's own certificate authority, made on this Mac: it signs the certificates of tasks' apps
//! and nothing else, since a name constraint limits it to names under `.localhost` and `.test`. Its
//! certificate is a file in Vixen's folder; its private key is only ever in the Keychain, and goes
//! to `openssl` over stdin.
//!
//! The certificates are made by macOS's own `/usr/bin/openssl`, which every Mac has, rather than
//! by a crate: it's asked for three things, and a crate would bring a second cryptography library.

use super::names;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const OPENSSL: &str = "/usr/bin/openssl";
const SECURITY: &str = "/usr/bin/security";
/// The authority's certificate in Vixen's `https` folder.
const CERTIFICATE_FILE: &str = "authority.pem";
/// The folder with the same certificate, named the way OpenSSL looks certificates up.
const LOOKUP_FOLDER: &str = "certificates";
/// The certificate of the checked name, which tells whether macOS trusts the authority.
const CHECK_FILE: &str = "check.pem";
/// Left beside the certificate from before macOS is asked to trust it until that trust is gone, so
/// Vixen takes it away also when it closed halfway or lost the key.
const TRUST_MARK: &str = "trusted";
/// What the name macOS is asked about starts with.
const CHECKED_NAME: &str = "vixen-check";
/// Makes an elliptic curve key, in a few milliseconds.
const QUICK_KEY: &[&str] = &["ecparam", "-name", "prime256v1", "-genkey", "-noout"];
/// How long the authority lasts, in days: ten years, so nobody has to trust a new one soon.
const AUTHORITY_DAYS: &str = "3650";
/// How long an app's certificate lasts, in days. Each run of Vixen makes new ones.
const APP_DAYS: &str = "397";

/// What Vixen needs from macOS for the authority: the Keychain, the certificates the user trusts,
/// and how names are looked up. Tests have a pretend one, so they never touch the real ones.
pub trait System: Send + Sync {
    fn keep_key(&self, account: &str, key: &str) -> Result<(), String>;
    fn key(&self, account: &str) -> Option<String>;
    fn forget_key(&self, account: &str);
    /// Whether macOS accepts the certificate in the file `certificate` for a website called `name`.
    fn accepts(&self, certificate: &Path, name: &str) -> bool;
    /// Have macOS trust the authority in `certificate` for websites. macOS asks the user first.
    fn trust(&self, certificate: &Path, fingerprint: &str) -> Result<(), String>;
    /// Take that trust away again, and the certificate out of the Keychain. macOS asks the user.
    fn untrust(&self, certificate: &Path, fingerprint: &str) -> Result<(), String>;
    /// Where macOS finds `name`; empty when it doesn't.
    fn look_up(&self, name: &str) -> Vec<IpAddr>;
    /// The port HTTPS has when an address names none.
    fn usual_port(&self) -> u16;
    /// The program installed here that needs `.test` names itself, such as Herd.
    fn other_program(&self) -> Option<&'static str>;
    /// What's in the file that has macOS send `.test` names somewhere, if there is one.
    fn names_file(&self) -> Option<String>;
    /// Write `content` there, if there's nothing or still what's in `replacing`. macOS asks for the password.
    fn install_names(&self, content: &str, replacing: Option<&str>) -> Result<(), String>;
    /// Remove it again, if it's still `content`. macOS asks for the password.
    fn remove_names(&self, content: &str) -> Result<(), String>;
}

/// The Mac Vixen runs on.
pub struct ThisMac;

impl System for ThisMac {
    fn keep_key(&self, account: &str, key: &str) -> Result<(), String> {
        crate::secrets::set(account, key)
    }

    fn key(&self, account: &str) -> Option<String> {
        crate::secrets::get(account)
    }

    fn forget_key(&self, account: &str) {
        crate::secrets::delete(account);
    }

    fn accepts(&self, certificate: &Path, name: &str) -> bool {
        // `-L`: from this Mac alone, without the network.
        let asked = Command::new(SECURITY).args(["verify-cert", "-L", "-p", "ssl", "-s", name, "-c"]).arg(certificate).stdin(Stdio::null()).output();
        asked.is_ok_and(|output| output.status.success())
    }

    fn trust(&self, certificate: &Path, fingerprint: &str) -> Result<(), String> {
        // The user's own settings, which need no root, and for websites only. Without `-k` macOS
        // saves the trust but not the certificate, and then can't find what an app's was signed by.
        let trusted = default_keychain().and_then(|keychain| security(&["add-trusted-cert", "-r", "trustRoot", "-p", "ssl", "-k", &keychain], Some(certificate)));
        if trusted.is_err() {
            // It's put in the Keychain before macOS asks: refused, it goes again.
            let _ = security(&["delete-certificate", "-Z", fingerprint], None);
        }
        trusted.map(drop).map_err(|error| format!("macOS doesn't trust Vixen's certificate yet, so apps keep their plain addresses. {error}").trim_end().to_string())
    }

    fn untrust(&self, certificate: &Path, fingerprint: &str) -> Result<(), String> {
        match security(&["remove-trusted-cert"], Some(certificate)) {
            // Taken away already, as in Keychain Access.
            Err(error) if error.contains("could not be found") => {}
            removed => removed
                .map(drop)
                .map_err(|error| format!("macOS still trusts Vixen's certificate. Remove it again, and allow it when macOS asks. {error}").trim_end().to_string())?,
        }
        let _ = security(&["delete-certificate", "-Z", fingerprint], None);
        Ok(())
    }

    fn look_up(&self, name: &str) -> Vec<IpAddr> {
        use std::net::ToSocketAddrs;
        (name, 0).to_socket_addrs().map(|found| found.map(|address| address.ip()).collect()).unwrap_or_default()
    }

    fn usual_port(&self) -> u16 {
        443
    }

    fn other_program(&self) -> Option<&'static str> {
        names::other_program(Path::new(&std::env::var_os("HOME").unwrap_or_default()))
    }

    fn names_file(&self) -> Option<String> {
        match std::fs::read(names::RESOLVER) {
            Ok(content) => Some(String::from_utf8_lossy(&content).into_owned()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            // It's there, and not Vixen's, which everyone can read.
            Err(_) => Some(String::new()),
        }
    }

    fn install_names(&self, content: &str, replacing: Option<&str>) -> Result<(), String> {
        names::install(content, replacing)
    }

    fn remove_names(&self, content: &str) -> Result<(), String> {
        names::remove(content)
    }
}

/// The file of the user's default keychain, usually the login one.
fn default_keychain() -> Result<String, String> {
    keychain_in(&security(&["default-keychain", "-d", "user"], None)?).ok_or_else(|| "Your Mac has no default keychain.".into())
}

/// The path in what `security default-keychain` prints: indented and between quotes.
pub(super) fn keychain_in(printed: &str) -> Option<String> {
    let path = printed.trim().trim_matches('"');
    (!path.is_empty()).then(|| path.to_string())
}

/// Run macOS's `security` and return what it printed; the error is the last line of its errors.
fn security(args: &[&str], certificate: Option<&Path>) -> Result<String, String> {
    let output = Command::new(SECURITY).args(args).args(certificate).stdin(Stdio::null()).output().map_err(|e| format!("Couldn't open the Keychain: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().lines().last().unwrap_or_default().to_string())
    }
}

/// The authority, ready to sign. Without `Debug`, so its key can't end up in a log.
pub struct Authority {
    dir: PathBuf,
    certificate: String,
    key: String,
}

impl Authority {
    /// The authority kept in `dir`, or a new one when there's none yet.
    pub fn open(dir: &Path, system: &dyn System) -> Result<Self, String> {
        let authority = match std::fs::read_to_string(dir.join(CERTIFICATE_FILE)) {
            Ok(certificate) => {
                // Not replaced: the user may have trusted this one, and only its own file takes that away.
                let key = account(&certificate).and_then(|account| system.key(&account)).and_then(|kept| BASE64.decode(kept).ok()).and_then(|key| String::from_utf8(key).ok());
                let key = key.ok_or("The key of Vixen's certificate isn't in the Keychain. Turn HTTPS addresses off and on again to make a new one.")?;
                Self { dir: dir.to_path_buf(), certificate, key }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::make(dir, system)?,
            Err(error) => return Err(format!("Vixen couldn't read its certificate: {error}")),
        };
        authority.write_lookup_folder()?;
        Ok(authority)
    }

    fn make(dir: &Path, system: &dyn System) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("Vixen couldn't make a folder for its certificate: {e}"))?;
        let key = new_key(QUICK_KEY)?;
        // Part of its name is its own, so one is told from another Vixen's in Keychain Access.
        let own: String = crate::hub::random_token().chars().filter(char::is_ascii_alphanumeric).take(6).collect();
        let settings = format!(
            "[req]\ndistinguished_name=name\nprompt=no\nx509_extensions=limits\n[name]\nO=Vixen\nCN=Vixen Local Authority {own}\n\
             [limits]\nbasicConstraints=critical,CA:true,pathlen:0\nkeyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\nnameConstraints=critical,@names\n\
             [names]\npermitted;DNS.0=localhost\npermitted;DNS.1=test\nexcluded;IP.0=0.0.0.0/0.0.0.0\nexcluded;IP.1=::/::\n"
        );
        let scratch = Scratch::new(dir)?;
        let config = scratch.write("authority.cnf", &settings)?;
        let certificate = openssl(&["req", "-new", "-x509", "-sha256", "-days", AUTHORITY_DAYS, "-key", "/dev/stdin", "-config", &config], &key)?;
        let certificate = text(certificate)?;
        let account = account(&certificate).ok_or("Vixen couldn't read the certificate it made.")?;
        system.keep_key(&account, &BASE64.encode(&key))?;
        // The key first: a certificate without one can't be used. Without its file, the key goes too.
        if let Err(error) = crate::agents::write_atomically(&dir.join(CERTIFICATE_FILE), &certificate) {
            system.forget_key(&account);
            return Err(format!("Vixen couldn't save its certificate: {error}"));
        }
        Ok(Self { dir: dir.to_path_buf(), certificate, key })
    }

    /// What TLS needs to answer as `name`: a certificate made for it, with the app key `key`.
    pub fn identity(&self, name: &str, key: &str) -> Result<native_tls::Identity, String> {
        let scratch = Scratch::new(&self.dir)?;
        let certificate = scratch.write("app.pem", &self.sign(name, key)?)?;
        let password = text(openssl(&["rand", "-hex", "16"], "")?)?.trim().to_string();
        let file = scratch.write("password", &password)?;
        let bundle = openssl(&["pkcs12", "-export", "-in", &certificate, "-inkey", "/dev/stdin", "-passout", &format!("file:{file}")], key)?;
        // Not `from_pkcs8`: its keychain locks after five minutes or a sleep, and macOS then asks
        // the user for a password nobody knows. This one's never locks.
        native_tls::Identity::from_pkcs12(&bundle, &password).map_err(|e| e.to_string())
    }

    /// A certificate for `name` and every name right under it, for the app key `key`.
    pub fn sign(&self, name: &str, key: &str) -> Result<String, String> {
        let scratch = Scratch::new(&self.dir)?;
        let config = scratch.write(
            "app.cnf",
            &format!(
                "[req]\ndistinguished_name=name\nprompt=no\n[name]\nO=Vixen\n\
                 [limits]\nbasicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n\
                 authorityKeyIdentifier=keyid\nsubjectAltName=DNS:{name},DNS:*.{name}\n"
            ),
        )?;
        let request = text(openssl(&["req", "-new", "-sha256", "-key", "/dev/stdin", "-config", &config], key)?)?;
        let request = scratch.write("app.csr", &request)?;
        let authority = scratch.write("authority.pem", &self.certificate)?;
        let serial = format!("0x1{}", text(openssl(&["rand", "-hex", "15"], "")?)?.trim());
        let signed = openssl(
            &[
                "x509",
                "-req",
                "-sha256",
                "-days",
                APP_DAYS,
                "-in",
                &request,
                "-CA",
                &authority,
                "-CAkey",
                "/dev/stdin",
                "-set_serial",
                &serial,
                "-extfile",
                &config,
                "-extensions",
                "limits",
            ],
            &self.key,
        )?;
        text(signed)
    }

    /// Whether macOS trusts what the authority signs, asked about a certificate of its own.
    pub fn is_trusted(&self, system: &dyn System) -> bool {
        let name = checked_name(super::LOCALHOST);
        let file = self.dir.join(CHECK_FILE);
        let signed = new_key(QUICK_KEY).and_then(|key| self.sign(&name, &key)).and_then(|certificate| crate::agents::write_atomically(&file, &certificate));
        let trusted = signed.is_ok() && system.accepts(&file, &name);
        let _ = std::fs::remove_file(&file);
        trusted
    }

    /// Have macOS trust the authority, which asks the user.
    pub fn trust(&self, system: &dyn System) -> Result<(), String> {
        let mark = self.dir.join(TRUST_MARK);
        // An earlier try may have left its trust behind, also when this one is refused.
        let marked = mark.exists();
        std::fs::write(&mark, "").map_err(|e| format!("Vixen couldn't note that its certificate is trusted, so it didn't ask macOS: {e}"))?;
        let trusted = system.trust(&self.file(), &fingerprint(&self.certificate).unwrap_or_default());
        if trusted.is_err() && !marked && !self.is_trusted(system) {
            let _ = std::fs::remove_file(&mark);
        }
        trusted
    }

    /// The authority's certificate, for programs that are given one to trust.
    pub fn file(&self) -> PathBuf {
        self.dir.join(CERTIFICATE_FILE)
    }

    /// The folder OpenSSL finds the certificate in.
    pub fn lookup_folder(&self) -> PathBuf {
        self.dir.join(LOOKUP_FOLDER)
    }

    fn write_lookup_folder(&self) -> Result<(), String> {
        let hash = text(openssl(&["x509", "-noout", "-subject_hash"], &self.certificate)?)?;
        let folder = self.lookup_folder();
        std::fs::create_dir_all(&folder)
            .map_err(|e| e.to_string())
            .and_then(|()| crate::agents::write_atomically(&folder.join(format!("{}.0", hash.trim())), &self.certificate))
            .map_err(|error| format!("Vixen couldn't save its certificate: {error}"))
    }
}

/// Take away everything the authority in `dir` left on this Mac: the trust, its key and its
/// files. When macOS keeps the trust, as when the user says no, everything stays to try again.
pub fn remove(dir: &Path, system: &dyn System) -> Result<(), String> {
    let file = dir.join(CERTIFICATE_FILE);
    let certificate = match std::fs::read_to_string(&file) {
        Ok(certificate) => certificate,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("Vixen couldn't read its certificate, so it's still there: {error}")),
    };
    if was_trusted(dir) {
        system.untrust(&file, &fingerprint(&certificate).unwrap_or_default())?;
    }
    if let Some(account) = account(&certificate) {
        system.forget_key(&account);
    }
    std::fs::remove_dir_all(dir).map_err(|e| format!("Vixen couldn't remove its certificate's folder: {e}"))
}

/// A name ending in `ending` for asking macOS about.
pub fn checked_name(ending: &str) -> String {
    format!("{CHECKED_NAME}{ending}")
}

/// Whether macOS was asked to trust the authority in `dir`, and that trust isn't taken away yet.
pub fn was_trusted(dir: &Path) -> bool {
    dir.join(TRUST_MARK).exists()
}

/// A new private key for the apps' certificates. macOS's TLS takes only RSA keys in this form.
pub fn app_key() -> Result<String, String> {
    new_key(&["genrsa", "2048"])
}

/// What Chrome's `--ignore-certificate-errors-spki-list` calls `key`: a hash of its public half.
pub fn key_pin(key: &str) -> Result<String, String> {
    let public = openssl(&["rsa", "-in", "/dev/stdin", "-pubout", "-outform", "DER"], key)?;
    Ok(BASE64.encode(openssl(&["dgst", "-sha256", "-binary"], public)?))
}

/// A private key made by the `openssl` command `args`, as PKCS#8.
fn new_key(args: &[&str]) -> Result<String, String> {
    let key = openssl(args, "")?;
    text(openssl(&["pkcs8", "-topk8", "-nocrypt"], key)?)
}

/// What the key of `certificate` is called in the Keychain: each goes only with its own.
fn account(certificate: &str) -> Option<String> {
    Some(format!("local-https-{}", fingerprint(certificate)?))
}

/// The SHA-1 that macOS's `security` knows a certificate by.
fn fingerprint(certificate: &str) -> Option<String> {
    let encoded: String = certificate.lines().skip_while(|line| !line.starts_with("-----BEGIN")).skip(1).take_while(|line| !line.starts_with("-----END")).collect();
    let der = BASE64.decode(encoded).ok().filter(|der| !der.is_empty())?;
    Some(sha1_smol::Sha1::from(der).digest().to_string().to_uppercase())
}

fn text(output: Vec<u8>) -> Result<String, String> {
    String::from_utf8(output).map_err(|_| "macOS's openssl answered something Vixen can't read.".into())
}

/// Run macOS's `openssl` with `input`, often a private key, on its stdin: never in its arguments,
/// which every process can read.
fn openssl(args: &[&str], input: impl AsRef<[u8]>) -> Result<Vec<u8>, String> {
    let failed = |error: String| format!("Vixen couldn't make a certificate: {error}");
    // Without the user's environment, where OPENSSL_CONF may name settings for another openssl.
    let mut child = Command::new(OPENSSL).args(args).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| failed(e.to_string()))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A command that reads no input may be gone already: how it ended tells.
        let _ = stdin.write_all(input.as_ref());
    }
    let output = child.wait_with_output().map_err(|e| failed(e.to_string()))?;
    if output.status.success() { Ok(output.stdout) } else { Err(failed(String::from_utf8_lossy(&output.stderr).trim().lines().last().unwrap_or_default().to_string())) }
}

/// A folder for what `openssl` reads from files: no key, and only the password of a bundle that's never
/// in a file. Gone once dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(dir: &Path) -> Result<Self, String> {
        let folder = dir.join(format!("making-{}", crate::hub::random_token()));
        std::fs::create_dir_all(&folder).map_err(|e| format!("Vixen couldn't make a folder for a certificate: {e}"))?;
        Ok(Self(folder))
    }

    /// Write `content` to a file called `name`; returns its path.
    fn write(&self, name: &str, content: &str) -> Result<String, String> {
        let path = self.0.join(name);
        std::fs::write(&path, content).map_err(|e| format!("Vixen couldn't write a certificate: {e}"))?;
        Ok(path.display().to_string())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

//! Sends a caught mail on to a real inbox, through an SMTP server the user sets up, so they can
//! see it in Gmail, Outlook or Apple Mail. Nothing is ever sent unless the user asks for that mail.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// How mail reaches the server: STARTTLS on a plain connection, TLS from the start, or neither.
pub const SECURITY: &[&str] = &["starttls", "tls", "none"];
/// The Keychain account of the server's password.
pub const PASSWORD_ACCOUNT: &str = "mail_relay";
/// How long the server may take to answer one step.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// How much of a mail is written at a time; each piece gets `STEP_TIMEOUT`, so a big mail on a
/// slow line still goes, while a server that stops reading is given up on.
const WRITE_PIECE: usize = 64 * 1024;

/// The outgoing server, saved in `config.json`; its password is in the Keychain.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct Relay {
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub security: String,
    #[serde(default)]
    pub username: String,
    /// The sender the server accepts; empty keeps the mail's own.
    #[serde(default)]
    pub from: String,
    /// Where a mail was last sent, offered the next time.
    #[serde(default)]
    pub last_to: String,
}

impl Relay {
    pub fn is_set_up(&self) -> bool {
        !self.host.trim().is_empty()
    }

    /// Check the settings before saving them; an empty host turns sending off.
    pub fn validate(&self) -> Result<(), String> {
        if !self.is_set_up() {
            return Ok(());
        }
        if self.host.chars().any(|c| c.is_whitespace() || c == '/' || c == ':') {
            return Err("Enter the server's name only, like smtp.gmail.com, without a port or slashes.".into());
        }
        if self.port == 0 {
            return Err("Enter the server's port, like 587.".into());
        }
        if !SECURITY.contains(&self.security.as_str()) {
            return Err("Choose how to secure the connection.".into());
        }
        if !self.from.is_empty() && check_address(&self.from).is_err() {
            return Err("The sender should be one email address, like you@example.com.".into());
        }
        Ok(())
    }
}

/// The addresses in `list`, split on commas, or a sentence on what's wrong.
pub fn recipients(list: &str) -> Result<Vec<String>, String> {
    let addresses: Vec<String> = list.split([',', ';']).map(str::trim).filter(|address| !address.is_empty()).map(str::to_string).collect();
    if addresses.is_empty() {
        return Err("Enter an email address to send the mail to.".into());
    }
    for address in &addresses {
        check_address(address)?;
    }
    Ok(addresses)
}

fn check_address(address: &str) -> Result<(), String> {
    let valid = address.split_once('@').is_some_and(|(user, domain)| !user.is_empty() && domain.contains('.'))
        && !address.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | '"'));
    if valid { Ok(()) } else { Err(format!("“{address}” isn't an email address.")) }
}

/// The bare address in "Name <address>".
pub fn bare_address(mailbox: &str) -> &str {
    mailbox.rsplit_once('<').and_then(|(_, rest)| rest.split_once('>')).map_or(mailbox, |(address, _)| address).trim()
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// One conversation with the server.
struct Session {
    stream: BufReader<Box<dyn Stream>>,
    host: String,
    /// How long one step may take: `STEP_TIMEOUT`, shorter in tests.
    patience: Duration,
}

impl Session {
    /// The server's answer to the last step: its code and its last line of text.
    async fn reply(&mut self) -> Result<(u16, String), String> {
        loop {
            let mut line = String::new();
            let read = tokio::time::timeout(self.patience, self.stream.read_line(&mut line)).await.map_err(|_| format!("{} stopped answering.", self.host))?;
            if read.map_err(|error| format!("The connection to {} broke: {error}.", self.host))? == 0 {
                return Err(format!("{} closed the connection.", self.host));
            }
            let code = line.get(..3).and_then(|code| code.parse().ok()).ok_or_else(|| format!("{} doesn't speak SMTP.", self.host))?;
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok((code, line.get(4..).unwrap_or_default().trim().to_string()));
            }
        }
    }

    /// Write `bytes` to the server, giving up when it stops taking them.
    async fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        for piece in bytes.chunks(WRITE_PIECE) {
            tokio::time::timeout(self.patience, self.stream.write_all(piece))
                .await
                .map_err(|_| format!("{} stopped answering.", self.host))?
                .map_err(|error| format!("The connection to {} broke: {error}.", self.host))?;
        }
        Ok(())
    }

    /// Send `command` and expect an answer starting with `expected`; `what` names the step in errors.
    async fn step(&mut self, command: &str, expected: u16, what: &str) -> Result<String, String> {
        self.send(format!("{command}\r\n").as_bytes()).await?;
        let (code, text) = self.reply().await?;
        if code / 100 == expected / 100 { Ok(text) } else { Err(format!("{} refused {what}: {code} {text}", self.host)) }
    }

    async fn hello(&mut self) -> Result<Vec<String>, String> {
        self.send(b"EHLO vixen.local\r\n").await?;
        let mut extensions = Vec::new();
        loop {
            let mut line = String::new();
            tokio::time::timeout(self.patience, self.stream.read_line(&mut line))
                .await
                .map_err(|_| format!("{} stopped answering.", self.host))?
                .map_err(|error| error.to_string())?;
            if !line.starts_with("250") {
                return Err(format!("{} refused to say hello: {}", self.host, line.trim()));
            }
            extensions.push(line.get(4..).unwrap_or_default().trim().to_ascii_uppercase());
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok(extensions);
            }
        }
    }
}

/// Secure the connection, trusting the certificates macOS trusts and, in tests, `trusted` too.
async fn tls(host: &str, stream: Box<dyn Stream>, trusted: &[native_tls::Certificate], patience: Duration) -> Result<Box<dyn Stream>, String> {
    let mut builder = native_tls::TlsConnector::builder();
    for certificate in trusted {
        builder.add_root_certificate(certificate.clone());
    }
    let connector = builder.build().map_err(|error| error.to_string())?;
    let connector = tokio_native_tls::TlsConnector::from(connector);
    let handshake = connector.connect(host, stream);
    let stream = tokio::time::timeout(patience, handshake).await.map_err(|_| format!("{host} stopped answering."))?.map_err(|error| {
        let error = error.to_string();
        let error = error.trim_end_matches('.');
        if error.to_lowercase().contains("trust") || error.to_lowercase().contains("certificate") {
            format!("A secure connection to {host} failed: {error}. If the server uses a certificate it made itself, mark that certificate as trusted in Keychain Access, then try again.")
        } else {
            format!("A secure connection to {host} failed: {error}.")
        }
    })?;
    Ok(Box::new(stream))
}

/// Send the caught mail `id` on to the addresses in `to`, through `relay`. Gives back the
/// addresses it went to, to offer the next time.
pub async fn release(store: &crate::mail::MailStore, relay: &Relay, password: Option<&str>, id: &str, to: &str) -> Result<String, String> {
    release_trusting(store, relay, password, id, to, &[]).await
}

async fn release_trusting(
    store: &crate::mail::MailStore,
    relay: &Relay,
    password: Option<&str>,
    id: &str,
    to: &str,
    trusted: &[native_tls::Certificate],
) -> Result<String, String> {
    if !relay.is_set_up() {
        return Err("Set up an outgoing server in Settings > Mail to send mail on to a real inbox.".into());
    }
    let addresses = recipients(to)?;
    let detail = store.peek(id)?;
    let sender = if relay.from.is_empty() { bare_address(&detail.summary.from).to_string() } else { relay.from.clone() };
    if sender.is_empty() {
        return Err("This mail has no sender. Enter one under Sender in Settings > Mail.".into());
    }
    // The mail's own From is whatever the app wrote, and goes into the MAIL FROM command.
    if check_address(&sender).is_err() {
        return Err(format!("This mail's sender, “{sender}”, isn't an email address. Enter one under Sender in Settings > Mail."));
    }
    // The stored bytes, not the text shown: a mail in Latin-1 or with 8-bit parts goes on unchanged.
    let raw = store.source(id)?;
    deliver(relay, password, &raw, &sender, &addresses, trusted, STEP_TIMEOUT).await?;
    Ok(addresses.join(", "))
}

/// Send the message `raw` to `to`, from `sender`, through `relay`.
#[cfg(test)]
async fn send(relay: &Relay, password: Option<&str>, raw: &[u8], sender: &str, to: &[String]) -> Result<(), String> {
    deliver(relay, password, raw, sender, to, &[], STEP_TIMEOUT).await
}

async fn deliver(relay: &Relay, password: Option<&str>, raw: &[u8], sender: &str, to: &[String], trusted: &[native_tls::Certificate], patience: Duration) -> Result<(), String> {
    let host = relay.host.trim().to_string();
    // Signing in without encryption sends the password as it is: only to a server on this Mac.
    if relay.security == "none" && !relay.username.is_empty() && !is_this_mac(&host) {
        return Err(format!("Vixen won't send your password to {host} unencrypted. Choose STARTTLS or TLS in Settings > Mail."));
    }
    let connect = TcpStream::connect((host.as_str(), relay.port));
    let tcp = tokio::time::timeout(patience, connect)
        .await
        .map_err(|_| format!("{host} didn't answer on port {}.", relay.port))?
        .map_err(|error| format!("Vixen couldn't reach {host} on port {}: {error}. Check the server and port in Settings > Mail.", relay.port))?;
    let mut stream: Box<dyn Stream> = Box::new(tcp);
    if relay.security == "tls" {
        stream = tls(&host, stream, trusted, patience).await?;
    }
    let mut session = Session { stream: BufReader::new(stream), host: host.clone(), patience };
    let (code, text) = session.reply().await?;
    if code != 220 {
        return Err(format!("{host} isn't taking mail: {code} {text}"));
    }
    let mut extensions = session.hello().await?;
    if relay.security == "starttls" {
        if !extensions.iter().any(|extension| extension == "STARTTLS") {
            return Err(format!("{host} doesn't offer STARTTLS on port {}. Choose TLS or another port in Settings > Mail.", relay.port));
        }
        session.step("STARTTLS", 220, "to secure the connection").await?;
        let plain = session.stream.into_inner();
        session = Session { stream: BufReader::new(tls(&host, plain, trusted, patience).await?), host: host.clone(), patience };
        extensions = session.hello().await?;
    }
    if !relay.username.is_empty() {
        let encoded = |text: &str| base64::engine::general_purpose::STANDARD.encode(text);
        let password = password.unwrap_or_default();
        let offers = |way: &str| extensions.iter().filter_map(|extension| extension.strip_prefix("AUTH")).any(|ways| ways.split([' ', '=']).any(|offered| offered == way));
        if offers("PLAIN") {
            let credentials = encoded(&format!("\0{}\0{password}", relay.username));
            session.step(&format!("AUTH PLAIN {credentials}"), 235, "the username or password").await?;
        } else if offers("LOGIN") {
            // The only way Exchange offers.
            session.step("AUTH LOGIN", 334, "to sign in").await?;
            session.step(&encoded(&relay.username), 334, "the username").await?;
            session.step(&encoded(password), 235, "the username or password").await?;
        } else if relay.security == "none" {
            return Err(format!("{host} doesn't let Vixen sign in here. Turn on a secure connection in Settings > Mail."));
        } else {
            return Err(format!("{host} doesn't take a username and password. Use a server that does, set in Settings > Mail."));
        }
    }
    // Bytes over 127 need the server to know they're coming; one that can't take them gets them anyway.
    let eight_bit = if !raw.is_ascii() && extensions.iter().any(|extension| extension == "8BITMIME") { " BODY=8BITMIME" } else { "" };
    session.step(&format!("MAIL FROM:<{sender}>{eight_bit}"), 250, &format!("the sender {sender}")).await?;
    for address in to {
        session.step(&format!("RCPT TO:<{address}>"), 250, &format!("the address {address}")).await?;
    }
    session.step("DATA", 354, "the mail").await?;
    session.send(&dot_stuffed(raw)).await?;
    session.step(".", 250, "the mail").await?;
    let _ = session.step("QUIT", 221, "to say goodbye").await;
    Ok(())
}

/// Whether `host` is this Mac, where nothing sent leaves it.
fn is_this_mac(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// The message with CRLF line ends and lines that start with a dot doubled, as SMTP needs.
/// Bytes, not text: a mail need not be UTF-8.
fn dot_stuffed(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 64);
    for line in raw.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.starts_with(b".") {
            out.push(b'.');
        }
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::MailStore;
    use std::sync::Arc;

    /// Vixen's own catcher, standing in for a real mail server.
    async fn catcher(name: &str) -> (Arc<MailStore>, u16) {
        let dir = std::env::temp_dir().join(format!("vixen-relay-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(MailStore::open(dir));
        let listener = crate::smtp::bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(crate::smtp::serve(listener, store.clone(), |_| {}));
        (store, port)
    }

    fn relay(port: u16, security: &str) -> Relay {
        Relay { host: "127.0.0.1".into(), port, security: security.into(), username: "me@example.com".into(), ..Relay::default() }
    }

    #[tokio::test]
    async fn a_mail_is_sent_on_signed_in_to_every_address_with_dotted_lines_intact() {
        let (store, port) = catcher("send").await;
        let raw = b"From: Shop <shop@example.com>\nTo: ann@example.com\nSubject: Your order\n\nThanks!\n.\n..and more\n";

        send(&relay(port, "none"), Some("secret"), raw, "shop@example.com", &["me@real.example".into(), "qa@real.example".into()]).await.unwrap();

        let mails = store.list();
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].envelope_to, ["me@real.example", "qa@real.example"]);
        assert_eq!(mails[0].smtp_user.as_deref(), Some("me@example.com"));
        let source = store.peek(&mails[0].id).unwrap().source;
        assert!(source.contains("Subject: Your order\r\n") && source.ends_with("Thanks!\r\n.\r\n..and more\r\n\r\n"), "{source:?}");
    }

    #[tokio::test]
    async fn a_server_without_starttls_or_that_isnt_there_says_what_to_change() {
        let (_store, port) = catcher("starttls").await;
        let refused = send(&relay(port, "starttls"), None, b"Subject: x\r\n\r\nx", "a@b.example", &["c@d.example".into()]).await.unwrap_err();
        assert!(refused.contains("doesn't offer STARTTLS") && refused.contains("Settings > Mail"), "{refused}");

        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let missing = send(&relay(closed, "none"), None, b"x", "a@b.example", &["c@d.example".into()]).await.unwrap_err();
        assert!(missing.contains("couldn't reach 127.0.0.1"), "{missing}");
    }

    #[tokio::test]
    async fn a_refused_address_comes_back_in_the_servers_words() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut lines = BufReader::new(reader).lines();
            writer.write_all(b"220 strict ready\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                let answer: &[u8] = if line.starts_with("EHLO") {
                    b"250 strict\r\n"
                } else if line.starts_with("RCPT") {
                    b"550 5.7.1 Relaying denied\r\n"
                } else {
                    b"250 OK\r\n"
                };
                writer.write_all(answer).await.unwrap();
            }
        });
        let relay = Relay { username: String::new(), ..relay(port, "none") };

        let error = send(&relay, None, b"x", "a@b.example", &["c@d.example".into()]).await.unwrap_err();

        assert_eq!(error, "127.0.0.1 refused the address c@d.example: 550 5.7.1 Relaying denied");
    }

    #[tokio::test]
    async fn a_server_that_only_takes_a_login_in_steps_is_signed_in_to_that_way() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut lines = BufReader::new(reader).lines();
            writer.write_all(b"220 exchange ready\r\n").await.unwrap();
            let (mut said, mut in_mail) = (Vec::new(), false);
            while let Ok(Some(line)) = lines.next_line().await {
                if in_mail && line != "." {
                    continue;
                }
                in_mail = line == "DATA";
                let answer: &[u8] = match line.as_str() {
                    line if line.starts_with("EHLO") => b"250-exchange\r\n250 AUTH LOGIN XOAUTH2\r\n",
                    "AUTH LOGIN" => b"334 VXNlcm5hbWU6\r\n",
                    // me@example.com, then secret.
                    "bWVAZXhhbXBsZS5jb20=" => b"334 UGFzc3dvcmQ6\r\n",
                    "c2VjcmV0" => b"235 Signed in\r\n",
                    "DATA" => b"354 Go on\r\n",
                    _ => b"250 OK\r\n",
                };
                said.push(line);
                // Hung up on after QUIT, the answer to that reaches nobody.
                if writer.write_all(answer).await.is_err() {
                    break;
                }
            }
            said
        });

        send(&relay(port, "none"), Some("secret"), b"Subject: x\r\n\r\nx", "a@b.example", &["c@d.example".into()]).await.unwrap();

        let said = server.await.unwrap();
        assert_eq!(said[1..4], ["AUTH LOGIN", "bWVAZXhhbXBsZS5jb20=", "c2VjcmV0"]);
    }

    /// What the test mail server below was told, and whether the connection was secure by then.
    #[derive(Debug, Default)]
    struct Heard {
        /// The username and password, and whether they came over TLS.
        sign_in: Option<(String, String, bool)>,
        envelope: Vec<String>,
        /// The message, and whether it came over TLS.
        message: Option<(String, bool)>,
    }

    /// A certificate for localhost and 127.0.0.1 that a test server made itself, as a local or
    /// company mail server does. Made with the `openssl` every Mac has, in `dir`.
    #[expect(clippy::disallowed_methods, reason = "a test is over long before its keychain locks")]
    fn own_certificate(dir: &std::path::Path) -> (native_tls::Certificate, native_tls::Identity) {
        std::fs::create_dir_all(dir).unwrap();
        let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
        let made = std::process::Command::new("/usr/bin/openssl")
            .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "30", "-subj", "/CN=localhost"])
            .args(["-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1", "-addext", "extendedKeyUsage=serverAuth", "-keyout"])
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let (cert, key) = (std::fs::read(cert).unwrap(), std::fs::read(key).unwrap());
        (native_tls::Certificate::from_pem(&cert).unwrap(), native_tls::Identity::from_pkcs8(&cert, &key).unwrap())
    }

    /// A mail server on this Mac with a certificate of its own. With `implicit` it speaks TLS
    /// from the start; otherwise it offers STARTTLS, and signing in only once it's secure, as
    /// real servers do. It serves one connection.
    async fn secure_server(name: &str, implicit: bool) -> (u16, native_tls::Certificate, Arc<std::sync::Mutex<Heard>>) {
        let dir = std::env::temp_dir().join(format!("vixen-relay-tls-{name}-{}", std::process::id()));
        let (certificate, identity) = own_certificate(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        let acceptor = tokio_native_tls::TlsAcceptor::from(native_tls::TlsAcceptor::new(identity).unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heard = Arc::new(std::sync::Mutex::new(Heard::default()));
        let told = heard.clone();
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut secure = implicit;
            let stream: Box<dyn Stream> = if implicit {
                match acceptor.accept(socket).await {
                    Ok(tls) => Box::new(tls),
                    Err(_) => return,
                }
            } else {
                Box::new(socket)
            };
            let mut stream = BufReader::new(stream);
            stream.write_all(b"220 own-cert.test ready\r\n").await.unwrap();
            loop {
                let mut line = String::new();
                if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let line = line.trim_end().to_string();
                let answer = if line.starts_with("EHLO") {
                    if secure { "250-own-cert.test\r\n250 AUTH PLAIN LOGIN\r\n" } else { "250-own-cert.test\r\n250 STARTTLS\r\n" }.to_string()
                } else if line == "STARTTLS" {
                    stream.write_all(b"220 Go ahead\r\n").await.unwrap();
                    // A client that doesn't trust the certificate hangs up here.
                    let Ok(tls) = acceptor.accept(stream.into_inner()).await else { return };
                    stream = BufReader::new(Box::new(tls));
                    secure = true;
                    continue;
                } else if let Some(credentials) = line.strip_prefix("AUTH PLAIN ") {
                    let decoded = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(credentials).unwrap()).unwrap();
                    let mut parts = decoded.split('\0').skip(1);
                    told.lock().unwrap().sign_in = Some((parts.next().unwrap_or_default().into(), parts.next().unwrap_or_default().into(), secure));
                    "235 Signed in\r\n".into()
                } else if line.starts_with("MAIL FROM:") || line.starts_with("RCPT TO:") {
                    told.lock().unwrap().envelope.push(line.clone());
                    "250 OK\r\n".into()
                } else if line == "DATA" {
                    stream.write_all(b"354 Go on\r\n").await.unwrap();
                    let mut message = String::new();
                    loop {
                        let mut line = String::new();
                        stream.read_line(&mut line).await.unwrap();
                        if line == ".\r\n" {
                            break;
                        }
                        message.push_str(&line);
                    }
                    told.lock().unwrap().message = Some((message, secure));
                    "250 Queued\r\n".into()
                } else if line == "QUIT" {
                    let _ = stream.write_all(b"221 Bye\r\n").await;
                    return;
                } else {
                    "502 Not here\r\n".into()
                };
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        (port, certificate, heard)
    }

    /// A mail an app sent to Vixen's catcher, caught the usual way, over SMTP.
    async fn caught_mail(name: &str) -> (Arc<MailStore>, String) {
        let (store, port) = catcher(name).await;
        let relay = Relay { host: "127.0.0.1".into(), port, security: "none".into(), ..Relay::default() };
        let raw = b"From: Shop <shop@example.com>\nTo: ann@example.com\nSubject: Your receipt\n\nThanks for your order.\n";
        send(&relay, None, raw, "shop@example.com", &["ann@example.com".into()]).await.unwrap();
        let id = store.list()[0].id.clone();
        (store, id)
    }

    fn own_cert_relay(port: u16, security: &str) -> Relay {
        Relay { host: "localhost".into(), port, security: security.into(), username: "me@company.example".into(), ..Relay::default() }
    }

    #[tokio::test]
    async fn a_caught_mail_goes_on_over_starttls_signed_in_to_a_server_with_its_own_trusted_certificate() {
        let (store, id) = caught_mail("starttls-own").await;
        let (port, certificate, heard) = secure_server("starttls", false).await;

        let sent_to = release_trusting(&store, &own_cert_relay(port, "starttls"), Some("hunter2"), &id, "me@real.example, qa@real.example", &[certificate]).await.unwrap();

        assert_eq!(sent_to, "me@real.example, qa@real.example");
        let heard = heard.lock().unwrap();
        assert_eq!(heard.sign_in, Some(("me@company.example".into(), "hunter2".into(), true)), "signed in, only once the connection was secure");
        assert_eq!(heard.envelope, ["MAIL FROM:<shop@example.com>", "RCPT TO:<me@real.example>", "RCPT TO:<qa@real.example>"], "from the mail's own sender");
        let (message, secure) = heard.message.clone().unwrap();
        assert!(secure);
        assert!(message.contains("Subject: Your receipt\r\n") && message.contains("Thanks for your order."), "{message}");
    }

    #[tokio::test]
    async fn a_caught_mail_goes_on_over_tls_from_the_start() {
        let (store, id) = caught_mail("tls-own").await;
        let (port, certificate, heard) = secure_server("tls", true).await;
        let relay = Relay { from: "qa@company.example".into(), ..own_cert_relay(port, "tls") };

        release_trusting(&store, &relay, Some("hunter2"), &id, "me@real.example", &[certificate]).await.unwrap();

        let heard = heard.lock().unwrap();
        assert!(heard.sign_in.as_ref().is_some_and(|(_, _, secure)| *secure));
        assert_eq!(heard.envelope[0], "MAIL FROM:<qa@company.example>", "the sender set in Settings");
        assert!(heard.message.is_some());
    }

    #[tokio::test]
    async fn a_server_whose_own_certificate_isnt_trusted_gets_no_password_and_no_mail() {
        for (name, security, implicit) in [("untrusted-starttls", "starttls", false), ("untrusted-tls", "tls", true)] {
            let (store, id) = caught_mail(name).await;
            let (port, _certificate, heard) = secure_server(name, implicit).await;

            let error = release(&store, &own_cert_relay(port, security), Some("hunter2"), &id, "me@real.example").await.unwrap_err();

            assert!(error.starts_with("A secure connection to localhost failed") && error.contains("Keychain Access"), "{security}: {error}");
            let heard = heard.lock().unwrap();
            assert!(heard.sign_in.is_none() && heard.message.is_none(), "{security}: {heard:?}");
        }
    }

    #[tokio::test]
    async fn releasing_says_what_to_set_up_before_anything_is_sent() {
        let (store, id) = caught_mail("unset").await;
        let error = release(&store, &Relay::default(), None, &id, "me@real.example").await.unwrap_err();
        assert!(error.contains("Settings > Mail"), "{error}");
        let error = release(&store, &own_cert_relay(1025, "none"), None, &id, "").await.unwrap_err();
        assert!(error.contains("Enter an email address"), "{error}");
    }

    /// A plain mail server that offers 8BITMIME and serves one connection: the commands it
    /// heard, then the message's bytes as they came, dot-stuffing and all.
    async fn recording_server() -> (u16, tokio::task::JoinHandle<(Vec<String>, Vec<u8>)>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heard = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            let (mut commands, mut message) = (Vec::new(), Vec::new());
            stream.write_all(b"220 recorder ready\r\n").await.unwrap();
            loop {
                let mut line = Vec::new();
                if stream.read_until(b'\n', &mut line).await.unwrap_or(0) == 0 {
                    return (commands, message);
                }
                let command = String::from_utf8_lossy(&line).trim_end().to_string();
                let answer: &[u8] = match command.as_str() {
                    command if command.starts_with("EHLO") => b"250-recorder\r\n250 8BITMIME\r\n",
                    "DATA" => {
                        stream.write_all(b"354 Go on\r\n").await.unwrap();
                        loop {
                            let mut line = Vec::new();
                            stream.read_until(b'\n', &mut line).await.unwrap();
                            if line == b".\r\n" {
                                break;
                            }
                            message.extend_from_slice(&line);
                        }
                        b"250 Queued\r\n"
                    }
                    "QUIT" => {
                        let _ = stream.write_all(b"221 Bye\r\n").await;
                        return (commands, message);
                    }
                    _ => b"250 OK\r\n",
                };
                commands.push(command);
                stream.write_all(answer).await.unwrap();
            }
        });
        (port, heard)
    }

    #[tokio::test]
    async fn a_mail_that_isnt_utf8_goes_on_byte_for_byte_announced_as_eight_bit() {
        let dir = std::env::temp_dir().join(format!("vixen-relay-latin1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = MailStore::open(dir);
        // "Café" in Latin-1, and a line of raw bytes as an 8-bit attachment might have.
        let raw = b"From: shop@example.com\r\nSubject: \xe9t\xe9\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: 8bit\r\n\r\n\xe9t\xe9 \xff\xfe\x80\r\n.dot\r\n".to_vec();
        let id = store.add(raw.clone(), vec![], None).unwrap().id;
        let (port, heard) = recording_server().await;
        let relay = Relay { host: "127.0.0.1".into(), port, security: "none".into(), ..Relay::default() };

        release(&store, &relay, None, &id, "me@real.example").await.unwrap();

        let (commands, message) = heard.await.unwrap();
        assert!(commands.contains(&"MAIL FROM:<shop@example.com> BODY=8BITMIME".to_string()), "{commands:?}");
        let dotted = b"From: shop@example.com\r\nSubject: \xe9t\xe9\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: 8bit\r\n\r\n\xe9t\xe9 \xff\xfe\x80\r\n..dot\r\n\r\n";
        assert_eq!(message, dotted, "{}", String::from_utf8_lossy(&message));
    }

    #[tokio::test]
    async fn a_mail_whose_sender_isnt_an_address_is_not_sent_on() {
        let dir = std::env::temp_dir().join(format!("vixen-relay-bad-sender-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = MailStore::open(dir);
        let id = store.add(b"From: Shop <shop at example>\r\nSubject: Hi\r\n\r\nHi\r\n".to_vec(), vec![], None).unwrap().id;
        let (port, heard) = recording_server().await;
        let relay = Relay { host: "127.0.0.1".into(), port, security: "none".into(), ..Relay::default() };

        let error = release(&store, &relay, None, &id, "me@real.example").await.unwrap_err();

        assert!(error.contains("isn't an email address") && error.contains("Settings > Mail"), "{error}");
        assert!(!heard.is_finished(), "nothing reached the server");
        heard.abort();

        let (port, heard) = recording_server().await;
        let with_sender = Relay { port, from: "qa@company.example".into(), ..relay };
        release(&store, &with_sender, None, &id, "me@real.example").await.unwrap();
        assert!(heard.await.unwrap().0.contains(&"MAIL FROM:<qa@company.example>".to_string()), "the sender from Settings stands in");
    }

    #[tokio::test]
    async fn a_server_that_stops_reading_the_mail_is_given_up_on() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            stream.write_all(b"220 stuck ready\r\n").await.unwrap();
            loop {
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let data = line.starts_with("DATA");
                stream.write_all(if data { b"354 Go on\r\n" } else { b"250 OK\r\n" }).await.unwrap();
                if data {
                    // Takes nothing more, but keeps the connection open.
                    std::future::pending::<()>().await;
                }
            }
        });
        let relay = Relay { username: String::new(), ..relay(port, "none") };
        let big = vec![b'x'; 32 * 1024 * 1024];

        let sent = tokio::time::timeout(Duration::from_secs(10), deliver(&relay, None, &big, "a@b.example", &["c@d.example".into()], &[], Duration::from_millis(300))).await;

        assert_eq!(sent.expect("it gives up by itself").unwrap_err(), "127.0.0.1 stopped answering.");
        server.abort();
    }

    #[test]
    fn addresses_and_settings_are_checked_before_anything_is_sent() {
        assert_eq!(recipients(" ann@example.com, bob@example.com ").unwrap(), ["ann@example.com", "bob@example.com"]);
        assert!(recipients("").unwrap_err().contains("Enter an email address"));
        assert!(recipients("ann@example.com\r\nRCPT TO:<x@y.z>").is_err(), "no smuggled commands");
        assert_eq!(bare_address("Shop <shop@example.com>"), "shop@example.com");
        assert_eq!(bare_address("shop@example.com"), "shop@example.com");

        assert!(Relay::default().validate().is_ok(), "empty turns sending off");
        let good = Relay { host: "smtp.example.com".into(), port: 587, security: "starttls".into(), ..Relay::default() };
        assert!(good.validate().is_ok());
        assert!(Relay { host: "smtp.example.com:587".into(), ..good.clone() }.validate().unwrap_err().contains("without a port"));
        assert!(Relay { security: "ssl3".into(), ..good }.validate().is_err());
    }

    #[tokio::test]
    async fn a_password_only_goes_unencrypted_to_a_server_on_this_mac() {
        let away = Relay { host: "mail.example.com".into(), port: 25, security: "none".into(), username: "me@example.com".into(), ..Relay::default() };
        let refused = send(&away, Some("secret"), b"x", "a@b.example", &["c@d.example".into()]).await.unwrap_err();
        assert!(refused.contains("won't send your password to mail.example.com unencrypted"), "{refused}");
        assert!(is_this_mac("127.0.0.1") && is_this_mac("localhost") && is_this_mac("[::1]") && !is_this_mac("192.168.1.4"));
    }
}

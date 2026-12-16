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
}

impl Session {
    /// The server's answer to the last step: its code and its last line of text.
    async fn reply(&mut self) -> Result<(u16, String), String> {
        loop {
            let mut line = String::new();
            let read = tokio::time::timeout(STEP_TIMEOUT, self.stream.read_line(&mut line)).await.map_err(|_| format!("{} stopped answering.", self.host))?;
            if read.map_err(|error| format!("The connection to {} broke: {error}.", self.host))? == 0 {
                return Err(format!("{} closed the connection.", self.host));
            }
            let code = line.get(..3).and_then(|code| code.parse().ok()).ok_or_else(|| format!("{} doesn't speak SMTP.", self.host))?;
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok((code, line.get(4..).unwrap_or_default().trim().to_string()));
            }
        }
    }

    /// Send `command` and expect an answer starting with `expected`; `what` names the step in errors.
    async fn step(&mut self, command: &str, expected: u16, what: &str) -> Result<String, String> {
        self.stream.write_all(format!("{command}\r\n").as_bytes()).await.map_err(|error| format!("The connection to {} broke: {error}.", self.host))?;
        let (code, text) = self.reply().await?;
        if code / 100 == expected / 100 { Ok(text) } else { Err(format!("{} refused {what}: {code} {text}", self.host)) }
    }

    async fn hello(&mut self) -> Result<Vec<String>, String> {
        self.stream.write_all(b"EHLO vixen.local\r\n").await.map_err(|error| error.to_string())?;
        let mut extensions = Vec::new();
        loop {
            let mut line = String::new();
            tokio::time::timeout(STEP_TIMEOUT, self.stream.read_line(&mut line))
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

async fn tls(host: &str, stream: Box<dyn Stream>) -> Result<Box<dyn Stream>, String> {
    let connector = native_tls::TlsConnector::new().map_err(|error| error.to_string())?;
    let stream = tokio_native_tls::TlsConnector::from(connector).connect(host, stream).await.map_err(|error| format!("A secure connection to {host} failed: {error}."))?;
    Ok(Box::new(stream))
}

/// Send the message `raw` to `to`, from `sender`, through `relay`.
pub async fn send(relay: &Relay, password: Option<&str>, raw: &[u8], sender: &str, to: &[String]) -> Result<(), String> {
    let host = relay.host.trim().to_string();
    let connect = TcpStream::connect((host.as_str(), relay.port));
    let tcp = tokio::time::timeout(STEP_TIMEOUT, connect)
        .await
        .map_err(|_| format!("{host} didn't answer on port {}.", relay.port))?
        .map_err(|error| format!("Vixen couldn't reach {host} on port {}: {error}. Check the server and port in Settings > Mail.", relay.port))?;
    let mut stream: Box<dyn Stream> = Box::new(tcp);
    if relay.security == "tls" {
        stream = tls(&host, stream).await?;
    }
    let mut session = Session { stream: BufReader::new(stream), host: host.clone() };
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
        session = Session { stream: BufReader::new(tls(&host, plain).await?), host: host.clone() };
        extensions = session.hello().await?;
    }
    if !relay.username.is_empty() {
        if !extensions.iter().any(|extension| extension.starts_with("AUTH") && extension.contains("PLAIN")) {
            return Err(format!("{host} doesn't let Vixen sign in here. Turn on a secure connection in Settings > Mail."));
        }
        let credentials = base64::engine::general_purpose::STANDARD.encode(format!("\0{}\0{}", relay.username, password.unwrap_or_default()));
        session.step(&format!("AUTH PLAIN {credentials}"), 235, "the username or password").await?;
    }
    session.step(&format!("MAIL FROM:<{sender}>"), 250, &format!("the sender {sender}")).await?;
    for address in to {
        session.step(&format!("RCPT TO:<{address}>"), 250, &format!("the address {address}")).await?;
    }
    session.step("DATA", 354, "the mail").await?;
    session.stream.write_all(&dot_stuffed(raw)).await.map_err(|error| error.to_string())?;
    session.step(".", 250, "the mail").await?;
    let _ = session.step("QUIT", 221, "to say goodbye").await;
    Ok(())
}

/// The message with CRLF line ends and lines that start with a dot doubled, as SMTP needs.
fn dot_stuffed(raw: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(raw.len() + 64);
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.into_bytes()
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
}

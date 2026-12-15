//! A minimal SMTP server that accepts every message and stores it instead of delivering it.

use crate::mail::{MailStore, MailSummary};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const MAX_MESSAGE_SIZE: usize = 50 * 1024 * 1024;
const MAX_LINE_LENGTH: usize = 64 * 1024;

pub async fn bind(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(("127.0.0.1", port)).await
}

/// Accept connections forever; `on_mail` runs for every stored message.
pub async fn serve<F>(listener: TcpListener, store: Arc<MailStore>, on_mail: F)
where
    F: Fn(MailSummary) + Send + Sync + Clone + 'static,
{
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let store = store.clone();
        let on_mail = on_mail.clone();

        tokio::spawn(async move {
            let _ = handle(stream, store, on_mail).await;
        });
    }
}

async fn handle<F>(stream: TcpStream, store: Arc<MailStore>, on_mail: F) -> std::io::Result<()>
where
    F: Fn(MailSummary),
{
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let mut recipients: Vec<String> = Vec::new();
    // The username the client signed in with: Vixen gives each agent's app its own.
    let mut user: Option<String> = None;

    writer.write_all(b"220 vixen ESMTP ready\r\n").await?;

    loop {
        let Some(line) = read_line(&mut reader).await? else {
            return Ok(());
        };
        let line = String::from_utf8_lossy(&line).trim_end().to_string();
        let (verb, argument) = match line.split_once(' ') {
            Some((verb, argument)) => (verb.to_ascii_uppercase(), argument.trim().to_string()),
            None => (line.to_ascii_uppercase(), String::new()),
        };

        let reply: &[u8] = match verb.as_str() {
            "EHLO" => b"250-vixen\r\n250-SIZE 52428800\r\n250-8BITMIME\r\n250-SMTPUTF8\r\n250-AUTH PLAIN LOGIN\r\n250 HELP\r\n",
            "HELO" => b"250 vixen\r\n",
            // Any credentials are fine: this server only catches mail.
            "AUTH" => {
                user = authenticate(&argument, &mut reader, &mut writer).await?;
                b"235 2.7.0 Authentication successful\r\n"
            }
            "MAIL" => {
                recipients.clear();
                b"250 2.1.0 OK\r\n"
            }
            "RCPT" => {
                recipients.push(angle_address(&argument));
                b"250 2.1.5 OK\r\n"
            }
            "DATA" if recipients.is_empty() => b"503 5.5.1 RCPT first\r\n",
            "DATA" => {
                writer.write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n").await?;
                let Some(message) = read_data(&mut reader).await? else {
                    writer.write_all(b"552 5.3.4 Message too big\r\n").await?;
                    continue;
                };

                match store.add(message, std::mem::take(&mut recipients), user.clone()) {
                    Ok(summary) => {
                        on_mail(summary);
                        b"250 2.0.0 OK: caught by vixen\r\n"
                    }
                    Err(_) => b"451 4.3.0 Could not store message\r\n",
                }
            }
            "RSET" => {
                recipients.clear();
                b"250 2.0.0 OK\r\n"
            }
            "NOOP" => b"250 2.0.0 OK\r\n",
            "VRFY" => b"252 2.0.0 Cannot verify\r\n",
            "STARTTLS" => b"454 4.7.0 TLS not available\r\n",
            "QUIT" => {
                writer.write_all(b"221 2.0.0 Bye\r\n").await?;
                return Ok(());
            }
            _ => b"502 5.5.2 Command not recognized\r\n",
        };

        writer.write_all(reply).await?;
    }
}

/// Walk through the AUTH exchange without checking the password; returns the username.
async fn authenticate<R, W>(argument: &str, reader: &mut R, writer: &mut W) -> std::io::Result<Option<String>>
where
    R: AsyncBufReadExt + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let mut parts = argument.split_whitespace();
    let mechanism = parts.next().unwrap_or_default().to_ascii_uppercase();
    let initial = parts.next().map(str::to_string);

    let mut ask = async |prompt: &[u8]| -> std::io::Result<String> {
        writer.write_all(prompt).await?;
        Ok(read_line(reader).await?.map(|line| String::from_utf8_lossy(&line).trim().to_string()).unwrap_or_default())
    };
    let user = match mechanism.as_str() {
        "PLAIN" => {
            let response = match initial {
                Some(response) => response,
                None => ask(b"334 \r\n").await?,
            };
            // authzid NUL authcid NUL password
            decode(&response).and_then(|plain| plain.split('\0').nth(1).map(str::to_string))
        }
        "LOGIN" => {
            let name = match initial {
                Some(name) => name,
                None => ask(b"334 VXNlcm5hbWU6\r\n").await?,
            };
            ask(b"334 UGFzc3dvcmQ6\r\n").await?;
            decode(&name)
        }
        _ => None,
    };
    Ok(user.map(|user| user.trim().to_string()).filter(|user| !user.is_empty() && user != "null"))
}

fn decode(text: &str) -> Option<String> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(text.trim()).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

async fn read_line<R>(reader: &mut R) -> std::io::Result<Option<Vec<u8>>>
where
    R: AsyncBufReadExt + Unpin,
{
    let mut line = Vec::new();
    let read = reader.read_until(b'\n', &mut line).await?;

    if read == 0 || line.len() > MAX_LINE_LENGTH {
        return Ok(None);
    }

    Ok(Some(line))
}

/// Read the message up to the lone `.` line, undoing dot-stuffing.
/// Returns `None` when it is larger than the advertised size.
async fn read_data<R>(reader: &mut R) -> std::io::Result<Option<Vec<u8>>>
where
    R: AsyncBufReadExt + Unpin,
{
    let mut message = Vec::new();
    let mut too_big = false;

    loop {
        let mut line = Vec::new();
        if reader.read_until(b'\n', &mut line).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }

        if line == b".\r\n" || line == b".\n" {
            break;
        }

        let line = if line.starts_with(b"..") { &line[1..] } else { &line[..] };

        if message.len() + line.len() > MAX_MESSAGE_SIZE {
            too_big = true;
            continue;
        }

        message.extend_from_slice(line);
    }

    Ok((!too_big).then_some(message))
}

/// `TO:<john@example.com> SIZE=123` → `john@example.com`
fn angle_address(argument: &str) -> String {
    let start = argument.find('<').map(|i| i + 1);
    let end = argument.find('>');

    match (start, end) {
        (Some(start), Some(end)) if start <= end => argument[start..end].to_string(),
        _ => argument
            .split_once(':')
            .map(|(_, address)| address.trim().to_string())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn parses_envelope_addresses() {
        assert_eq!(angle_address("TO:<john@example.com> SIZE=12"), "john@example.com");
        assert_eq!(angle_address("TO: john@example.com"), "john@example.com");
    }

    #[tokio::test]
    async fn catches_a_message_over_smtp() {
        let dir = std::env::temp_dir().join(format!("vixen-test-{}", std::process::id()));
        let store = Arc::new(MailStore::open(dir.clone()));
        let listener = bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve(listener, store.clone(), |_| {}));

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let script = "EHLO test\r\nAUTH LOGIN\r\ndXNlcg==\r\ncGFzcw==\r\nMAIL FROM:<app@example.com>\r\nRCPT TO:<client@example.com>\r\nDATA\r\nFrom: App <app@example.com>\r\nTo: client@example.com\r\nSubject: Hello\r\n\r\n..leading dot\r\nBody\r\n.\r\nQUIT\r\n";
        client.write_all(script.as_bytes()).await.unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();

        assert!(response.contains("235"), "{response}");
        assert!(response.contains("caught by vixen"), "{response}");

        let mails = store.list();
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].subject, "Hello");
        assert_eq!(mails[0].from, "App <app@example.com>");
        assert_eq!(mails[0].envelope_to, vec!["client@example.com"]);
        assert_eq!(mails[0].smtp_user.as_deref(), Some("user"), "the app's SMTP username is kept");

        let detail = store.detail(&mails[0].id).unwrap();
        assert!(detail.text.unwrap().starts_with(".leading dot"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn reads_the_username_from_auth_plain() {
        let (client, server) = tokio::io::duplex(4096);
        let (server_read, mut server_write) = tokio::io::split(server);
        let mut reader = BufReader::new(server_read);
        drop(client);
        // "\0agent-fix-login\0secret"
        let user = authenticate("PLAIN AGFnZW50LWZpeC1sb2dpbgBzZWNyZXQ=", &mut reader, &mut server_write).await.unwrap();
        assert_eq!(user.as_deref(), Some("agent-fix-login"));
    }
}

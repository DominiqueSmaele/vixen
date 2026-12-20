//! A minimal SMTP server that accepts every message and stores it instead of delivering it.

use crate::mail::{MailStore, MailSummary};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The biggest message accepted, as advertised in EHLO's SIZE.
const MAX_MESSAGE_SIZE: usize = 50 * 1024 * 1024;
/// The longest command line; a longer one ends the connection.
const MAX_LINE_LENGTH: usize = 64 * 1024;
/// How much of a message line is read at a time: lines in a message may be any length.
const DATA_PIECE: u64 = 64 * 1024;
/// How many commands it doesn't know a client may send before the connection is closed.
const MAX_UNKNOWN_COMMANDS: usize = 3;
/// How long a client may stay silent before the connection is closed, as RFC 5321 suggests.
const IDLE: Duration = Duration::from_mins(5);

pub async fn bind(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(("127.0.0.1", port)).await
}

/// Accept connections forever; `on_mail` runs for every stored message.
pub async fn serve<F>(listener: TcpListener, store: Arc<MailStore>, on_mail: F)
where
    F: Fn(MailSummary) + Send + Sync + Clone + 'static,
{
    serve_idle(listener, store, on_mail, IDLE).await;
}

/// `serve`, closing connections that stay silent for `idle`.
async fn serve_idle<F>(listener: TcpListener, store: Arc<MailStore>, on_mail: F, idle: Duration)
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
            let _ = handle(stream, store, on_mail, idle).await;
        });
    }
}

async fn handle<F>(stream: TcpStream, store: Arc<MailStore>, on_mail: F, idle: Duration) -> std::io::Result<()>
where
    F: Fn(MailSummary),
{
    let (reader, mut writer) = stream.into_split();
    let mut reader = Idle { inner: BufReader::new(reader), idle };
    let mut recipients: Vec<String> = Vec::new();
    // The username the client signed in with: Vixen gives each agent's app its own.
    let mut user: Option<String> = None;
    // A web page can post to this port: the browser's HTTP lines come first, and the commands
    // it smuggles in the body after. Mail clients say hello first, and know their commands.
    let mut greeted = false;
    let mut unknown = 0;

    writer.write_all(b"220 vixen ESMTP ready\r\n").await?;

    loop {
        let Some(line) = reader.line().await? else {
            return Ok(());
        };
        let line = String::from_utf8_lossy(&line).trim_end().to_string();
        let (verb, argument) = match line.split_once(' ') {
            Some((verb, argument)) => (verb.to_ascii_uppercase(), argument.trim().to_string()),
            None => (line.to_ascii_uppercase(), String::new()),
        };

        if matches!(verb.as_str(), "EHLO" | "HELO") {
            greeted = true;
        }
        let reply: &[u8] = match verb.as_str() {
            "EHLO" => b"250-vixen\r\n250-SIZE 52428800\r\n250-8BITMIME\r\n250-SMTPUTF8\r\n250-AUTH PLAIN LOGIN\r\n250 HELP\r\n",
            "HELO" => b"250 vixen\r\n",
            // Any credentials are fine: this server only catches mail.
            "AUTH" => match authenticate(&argument, &mut reader, &mut writer).await? {
                Auth::SignedIn(name) => {
                    user = name;
                    b"235 2.7.0 Authentication successful\r\n"
                }
                Auth::Refused(reply) => reply,
            },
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
                    // The transaction is over: a DATA after it needs new recipients.
                    recipients.clear();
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
            _ => {
                unknown += 1;
                if !greeted || unknown >= MAX_UNKNOWN_COMMANDS {
                    writer.write_all(b"500 5.5.1 Not a mail client; closing the connection\r\n").await?;
                    return Ok(());
                }
                b"502 5.5.2 Command not recognized\r\n"
            }
        };

        writer.write_all(reply).await?;
    }
}

/// How an AUTH exchange ended.
#[derive(Debug, PartialEq)]
enum Auth {
    /// Signed in, with the username if it gave a real one.
    SignedIn(Option<String>),
    /// Not signed in, with the reply that says why; the earlier username stays.
    Refused(&'static [u8]),
}

/// Walk through the AUTH exchange without checking the password.
async fn authenticate<R, W>(argument: &str, reader: &mut Idle<R>, writer: &mut W) -> std::io::Result<Auth>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWriteExt + Unpin,
{
    const CANCELLED: &[u8] = b"501 5.7.0 Authentication cancelled\r\n";
    const UNREADABLE: &[u8] = b"501 5.5.2 Cannot decode the response\r\n";
    let mut parts = argument.split_whitespace();
    let mechanism = parts.next().unwrap_or_default().to_ascii_uppercase();
    let initial = parts.next().map(str::to_string);

    let mut ask = async |prompt: &[u8]| -> std::io::Result<String> {
        writer.write_all(prompt).await?;
        Ok(reader.line().await?.map(|line| String::from_utf8_lossy(&line).trim().to_string()).unwrap_or_default())
    };
    let user = match mechanism.as_str() {
        "PLAIN" => {
            let response = match initial {
                Some(response) => response,
                None => ask(b"334 \r\n").await?,
            };
            if response == "*" {
                return Ok(Auth::Refused(CANCELLED));
            }
            // authzid NUL authcid NUL password
            let Some(plain) = decode(&response) else { return Ok(Auth::Refused(UNREADABLE)) };
            let mut fields = plain.split('\0');
            match (fields.next(), fields.next(), fields.next()) {
                (Some(_), Some(name), Some(_)) => name.to_string(),
                _ => return Ok(Auth::Refused(UNREADABLE)),
            }
        }
        "LOGIN" => {
            let name = match initial {
                Some(name) => name,
                None => ask(b"334 VXNlcm5hbWU6\r\n").await?,
            };
            if name == "*" {
                return Ok(Auth::Refused(CANCELLED));
            }
            let Some(name) = decode(&name) else { return Ok(Auth::Refused(UNREADABLE)) };
            let password = ask(b"334 UGFzc3dvcmQ6\r\n").await?;
            if password == "*" {
                return Ok(Auth::Refused(CANCELLED));
            }
            if decode(&password).is_none() {
                return Ok(Auth::Refused(UNREADABLE));
            }
            name
        }
        "" => return Ok(Auth::Refused(b"501 5.5.4 Name an authentication mechanism\r\n")),
        _ => return Ok(Auth::Refused(b"504 5.5.4 Unrecognized authentication type\r\n")),
    };
    let user = user.trim().to_string();
    Ok(Auth::SignedIn((!user.is_empty() && user != "null").then_some(user)))
}

fn decode(text: &str) -> Option<String> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(text.trim()).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// A client's side of the connection, closed when the client stays silent too long.
struct Idle<R> {
    inner: R,
    idle: Duration,
}

impl<R: AsyncBufRead + Unpin> Idle<R> {
    /// One command line: None at the end of the stream, an error when it's too long or late.
    async fn line(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        let read = crate::hub::http::read_line_within(&mut self.inner, MAX_LINE_LENGTH);
        tokio::time::timeout(self.idle, read).await.map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?
    }

    /// Up to `DATA_PIECE` bytes of a message line, ending at its `\n` if that comes first.
    async fn piece(&mut self) -> std::io::Result<Vec<u8>> {
        let mut piece = Vec::new();
        let mut limited = (&mut self.inner).take(DATA_PIECE);
        if tokio::time::timeout(self.idle, limited.read_until(b'\n', &mut piece)).await.map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        Ok(piece)
    }
}

/// Read the message up to the lone `.` line, undoing dot-stuffing.
/// Returns `None` when it is larger than the advertised size.
async fn read_data<R: AsyncBufRead + Unpin>(reader: &mut Idle<R>) -> std::io::Result<Option<Vec<u8>>> {
    let mut message = Vec::new();
    let mut too_big = false;
    // A line longer than a piece comes in several; only its first piece starts the line.
    let mut at_line_start = true;

    loop {
        let piece = reader.piece().await?;
        let starts_line = at_line_start;
        at_line_start = piece.ends_with(b"\n");

        if starts_line && (piece == b".\r\n" || piece == b".\n") {
            break;
        }

        let piece = if starts_line && piece.starts_with(b"..") { &piece[1..] } else { &piece[..] };

        if too_big || message.len() + piece.len() > MAX_MESSAGE_SIZE {
            if !too_big {
                too_big = true;
                message = Vec::new();
            }
            continue;
        }

        message.extend_from_slice(piece);
    }

    Ok((!too_big).then_some(message))
}

/// `TO:<john@example.com> SIZE=123` → `john@example.com`
fn angle_address(argument: &str) -> String {
    let start = argument.find('<').map(|i| i + 1);
    let end = argument.find('>');

    match (start, end) {
        (Some(start), Some(end)) if start <= end => argument[start..end].to_string(),
        _ => argument.split_once(':').map(|(_, address)| address.trim().to_string()).unwrap_or_default(),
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

    /// A catcher on a free port, with its store in a fresh folder, closing silent clients after `idle`.
    async fn catcher(name: &str, idle: Duration) -> (Arc<MailStore>, u16) {
        let dir = std::env::temp_dir().join(format!("vixen-smtp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(MailStore::open(dir));
        let listener = bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_idle(listener, store.clone(), |_| {}, idle));
        (store, port)
    }

    /// Everything the server says until it closes the connection, failing after 10 seconds.
    async fn until_closed(client: &mut TcpStream) -> String {
        let mut response = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(10), client.read_to_end(&mut response)).await;
        assert!(read.is_ok(), "the server kept the connection open: {}", String::from_utf8_lossy(&response));
        String::from_utf8_lossy(&response).into_owned()
    }

    #[tokio::test]
    async fn a_command_line_that_never_ends_closes_the_connection() {
        let (store, port) = catcher("endless", IDLE).await;
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let endless = format!("EHLO {}", "x".repeat(MAX_LINE_LENGTH * 2));
        // The server may hang up before it has all of it.
        let _ = client.write_all(endless.as_bytes()).await;

        let response = until_closed(&mut client).await;

        assert!(!response.contains("250"), "{response}");
        assert!(store.list().is_empty());
    }

    #[tokio::test]
    async fn a_message_with_a_very_long_line_is_caught_whole_with_its_dots_undone() {
        let (store, port) = catcher("long-line", IDLE).await;
        let long = "y".repeat(usize::try_from(DATA_PIECE).unwrap() * 3 + 7);
        let script = format!("EHLO test\r\nMAIL FROM:<a@example.com>\r\nRCPT TO:<b@example.com>\r\nDATA\r\nSubject: Long\r\n\r\n{long}..\r\n..dotted\r\n.\r\nQUIT\r\n");
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client.write_all(script.as_bytes()).await.unwrap();

        let response = until_closed(&mut client).await;

        assert!(response.contains("caught by vixen"), "{response}");
        let text = store.peek(&store.list()[0].id).unwrap().text.unwrap();
        assert_eq!(text, format!("{long}..\r\n.dotted\r\n"), "only a dot that starts a line is undone");
    }

    #[tokio::test]
    async fn a_client_that_goes_silent_is_disconnected() {
        let (_store, port) = catcher("silent", Duration::from_millis(200)).await;
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client.write_all(b"EHLO test\r\n").await.unwrap();

        let response = until_closed(&mut client).await;

        assert!(response.starts_with("220") && response.contains("250 HELP"), "{response}");
    }

    #[tokio::test]
    async fn a_message_turned_away_as_too_big_leaves_no_recipients_for_the_next() {
        let (store, port) = catcher("too-big", IDLE).await;
        let line = format!("{}\r\n", "z".repeat(998));
        let body = line.repeat(MAX_MESSAGE_SIZE / line.len() + 1);
        let script = format!("EHLO test\r\nMAIL FROM:<a@example.com>\r\nRCPT TO:<b@example.com>\r\nDATA\r\n{body}.\r\nDATA\r\nQUIT\r\n");
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client.write_all(script.as_bytes()).await.unwrap();

        let response = until_closed(&mut client).await;

        assert!(response.contains("552 5.3.4"), "{response}");
        assert!(response.contains("503 5.5.1 RCPT first") && !response.ends_with("354"), "{response}");
        assert!(store.list().is_empty());
    }

    #[tokio::test]
    async fn a_web_page_posting_to_the_mail_port_cant_smuggle_in_a_mail() {
        let (store, port) = catcher("cross-protocol", IDLE).await;
        let body = "EHLO evil\r\nMAIL FROM:<a@example.com>\r\nRCPT TO:<b@example.com>\r\nDATA\r\nSubject: Smuggled\r\n\r\nHi\r\n.\r\nQUIT\r\n";
        let post = format!("POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let _ = client.write_all(post.as_bytes()).await;

        let response = until_closed(&mut client).await;

        assert!(response.contains("500 5.5.1") && !response.contains("250"), "{response}");
        assert!(store.list().is_empty());
    }

    #[tokio::test]
    async fn a_mail_client_may_mistype_a_command_but_not_keep_on() {
        let (_store, port) = catcher("unknown", IDLE).await;
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client.write_all(b"EHLO test\r\nXFOO\r\nNOOP\r\nXBAR\r\nXBAZ\r\nNOOP\r\n").await.unwrap();

        let response = until_closed(&mut client).await;

        let codes: Vec<&str> = response.lines().map(|line| &line[..3]).filter(|code| *code != "250").collect();
        assert_eq!(codes, ["220", "502", "502", "500"], "{response}");
    }

    #[tokio::test]
    async fn reads_the_username_from_auth_plain() {
        let (client, server) = tokio::io::duplex(4096);
        let (server_read, mut server_write) = tokio::io::split(server);
        let mut reader = Idle { inner: BufReader::new(server_read), idle: IDLE };
        drop(client);
        // "\0agent-fix-login\0secret"
        let user = authenticate("PLAIN AGFnZW50LWZpeC1sb2dpbgBzZWNyZXQ=", &mut reader, &mut server_write).await.unwrap();
        assert_eq!(user, Auth::SignedIn(Some("agent-fix-login".into())));
    }

    #[tokio::test]
    async fn a_failed_sign_in_is_refused_and_keeps_the_username_from_before() {
        let (store, port) = catcher("auth", IDLE).await;
        // "\0first\0pw", then an unknown mechanism, a cancelled LOGIN, PLAIN that isn't base64 and a LOGIN password that isn't.
        let script = "EHLO test\r\nAUTH PLAIN AGZpcnN0AHB3\r\nAUTH CRAM-MD5\r\nAUTH LOGIN\r\n*\r\nAUTH PLAIN not-base64!\r\nAUTH LOGIN c2Vjb25k\r\n%%%\r\nAUTH\r\n\
            MAIL FROM:<a@example.com>\r\nRCPT TO:<b@example.com>\r\nDATA\r\nSubject: Hi\r\n\r\nHi\r\n.\r\nQUIT\r\n";
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client.write_all(script.as_bytes()).await.unwrap();

        let response = until_closed(&mut client).await;

        let codes: Vec<&str> = response.lines().filter(|line| ["235", "50"].iter().any(|code| line.starts_with(code))).map(|line| &line[..3]).collect();
        assert_eq!(codes, ["235", "504", "501", "501", "501", "501"], "{response}");
        assert_eq!(store.list()[0].smtp_user.as_deref(), Some("first"), "only a sign-in that worked sets the username");
    }
}

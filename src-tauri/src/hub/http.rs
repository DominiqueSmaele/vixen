//! Just enough HTTP/1.1 for Vixen's local hub: requests with a body of known length or
//! chunked, keep-alive connections, and plain responses. It only ever listens on 127.0.0.1.

use std::future::Future;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 20 * 1024 * 1024;
/// Longer than clients keep idle connections, so they always close first.
const IDLE: Duration = Duration::from_secs(120);

#[derive(Debug, Default)]
pub struct Request {
    pub method: String,
    /// The path and query as they were sent, not decoded: what a forwarded request keeps.
    pub target: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    pub fn query(&self, key: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == key).map(|(_, value)| value.as_str()).filter(|value| !value.is_empty())
    }
}

impl Request {
    /// Refuses a request that deletes by filter when a filter is empty or isn't one of `filters`:
    /// left out, as it is when only reading, it would delete everything else too.
    pub fn check_filters(&self, filters: &[&str]) -> Result<(), Response> {
        let refused = |error: String| Err(Response::json(400, &serde_json::json!({ "error": error })));
        for (key, value) in &self.query {
            if !filters.contains(&key.as_str()) {
                return refused(format!("There's no filter called {key}, so nothing was deleted. Use {}.", filters.join(", ")));
            }
            if value.is_empty() {
                return refused(format!("The filter {key} is empty, so nothing was deleted. Give it a value, or leave it out."));
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    /// Empty when `headers` give it, as they do for an answer passed on from an app.
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl Response {
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self { status, content_type: "application/json", body: value.to_string().into_bytes(), headers: Vec::new() }
    }

    pub fn text(status: u16, text: impl Into<String>) -> Self {
        Self { status, content_type: "text/plain; charset=utf-8", body: text.into().into_bytes(), headers: Vec::new() }
    }

    pub fn empty(status: u16) -> Self {
        Self { status, content_type: "text/plain", body: Vec::new(), headers: Vec::new() }
    }
}

/// Answer requests on `listener` with `handler`, forever.
pub async fn serve<H, F>(listener: TcpListener, handler: H)
where
    H: Fn(Request) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = Response> + Send,
{
    serve_with(listener, MAX_BODY, is_wait, handler).await;
}

/// Whether a request only waits for something to happen. Once its client is gone nobody hears of
/// it, and what it would have been given is left for the next one that waits.
fn is_wait(request: &Request) -> bool {
    request.method == "GET" && request.path.starts_with("/api/") && request.path.ends_with("/wait")
}

/// `serve`, turning away bodies bigger than `max_body` bytes with a 413, and finishing every
/// request also when its client is gone.
pub async fn serve_limited<H, F>(listener: TcpListener, max_body: usize, handler: H)
where
    H: Fn(Request) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = Response> + Send,
{
    serve_with(listener, max_body, |_| false, handler).await;
}

/// `serve_limited`, dropping a request that `ends_with_client` when its client goes away.
async fn serve_with<H, F>(listener: TcpListener, max_body: usize, ends_with_client: fn(&Request) -> bool, handler: H)
where
    H: Fn(Request) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = Response> + Send,
{
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let handler = handler.clone();
        tokio::spawn(async move {
            let _ = connection(stream, max_body, ends_with_client, handler).await;
        });
    }
}

async fn connection<H, F>(stream: TcpStream, max_body: usize, ends_with_client: fn(&Request) -> bool, handler: H) -> std::io::Result<()>
where
    H: Fn(Request) -> F,
    F: Future<Output = Response>,
{
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    loop {
        let request = match tokio::time::timeout(IDLE, read_request(&mut reader, max_body)).await {
            Ok(Ok(Some(request))) => request,
            Ok(Ok(None)) | Err(_) => return Ok(()),
            Ok(Err(error)) => {
                let status = if error.kind() == std::io::ErrorKind::FileTooLarge { 413 } else { 400 };
                write_response(&mut writer, &Response::text(status, error.to_string()), false).await?;
                return Ok(());
            }
        };
        let keep_alive = !request.header("connection").is_some_and(|value| value.eq_ignore_ascii_case("close"));
        let watched = ends_with_client(&request);
        let answer = handler(request);
        let response = if watched {
            tokio::select! {
                response = answer => response,
                () = client_left(&mut reader) => return Ok(()),
            }
        } else {
            answer.await
        };
        write_response(&mut writer, &response, keep_alive).await?;
        if !keep_alive {
            return Ok(());
        }
    }
}

/// Wait until the client closes its side. One that sent its next request already is still there.
async fn client_left<R: AsyncBufRead + Unpin>(reader: &mut R) {
    if reader.fill_buf().await.is_ok_and(|more| !more.is_empty()) {
        std::future::pending::<()>().await;
    }
}

/// Read one line, `\n` included, of at most `limit` bytes: None at the end of the stream, an
/// error once the line runs longer. A longer line is never held in memory whole, so a client
/// can't fill the memory by never ending one.
pub(crate) async fn read_line_within<R: AsyncBufRead + Unpin>(reader: &mut R, limit: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let cap = u64::try_from(limit.saturating_add(1)).unwrap_or(u64::MAX);
    if reader.take(cap).read_until(b'\n', &mut line).await? == 0 {
        return Ok(None);
    }
    if line.len() > limit {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "The line is too long."));
    }
    Ok(Some(line))
}

async fn read_request<R: AsyncBufReadExt + Unpin>(reader: &mut R, max_body: usize) -> std::io::Result<Option<Request>> {
    let invalid = |message: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, message.to_string());
    let too_big = || std::io::Error::new(std::io::ErrorKind::FileTooLarge, "The request body is too big.");
    let head_too_big = |_| invalid("The request head is too big.");
    let mut head = Vec::new();
    loop {
        let Some(line) = read_line_within(reader, MAX_HEAD - head.len()).await.map_err(head_too_big)? else {
            return if head.is_empty() { Ok(None) } else { Err(invalid("The request broke off.")) };
        };
        if head.is_empty() && (line == b"\r\n" || line == b"\n") {
            continue;
        }
        head.extend_from_slice(&line);
        if line == b"\r\n" || line == b"\n" {
            break;
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let (method, target) = (first.next().unwrap_or_default().to_string(), first.next().unwrap_or("/").to_string());
    let headers: Vec<(String, String)> = lines.filter_map(|line| line.split_once(':')).map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_string())).collect();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let mut request = Request {
        method,
        target: target.clone(),
        path: percent_decode(path),
        query: query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
            .map(|(k, v)| (percent_decode(k), percent_decode(v)))
            .collect(),
        headers,
        body: Vec::new(),
    };

    if request.header("transfer-encoding").is_some_and(|value| value.to_ascii_lowercase().contains("chunked")) {
        loop {
            let size = read_line_within(reader, MAX_HEAD).await.map_err(head_too_big)?.ok_or_else(|| invalid("The request broke off."))?;
            let size = String::from_utf8_lossy(&size);
            let size = usize::from_str_radix(size.trim().split(';').next().unwrap_or_default(), 16).map_err(|_| invalid("Bad chunk size."))?;
            // A size near usize::MAX must not wrap around and pass.
            if request.body.len().checked_add(size).is_none_or(|total| total > max_body) {
                return Err(too_big());
            }
            let mut chunk = vec![0; size + 2];
            reader.read_exact(&mut chunk).await?;
            if size > 0 && !chunk.ends_with(b"\r\n") {
                return Err(invalid("A chunk is longer than its size says."));
            }
            if size == 0 {
                // Trailers, if any, end with an empty line.
                if chunk != b"\r\n" {
                    while read_line_within(reader, MAX_HEAD).await.map_err(head_too_big)?.is_some_and(|line| line.len() > 2) {}
                }
                break;
            }
            request.body.extend_from_slice(&chunk[..size]);
        }
    } else if let Some(length) = request.header("content-length") {
        let length: usize = length.parse().map_err(|_| invalid("Bad content length."))?;
        if length > max_body {
            return Err(too_big());
        }
        request.body = vec![0; length];
        reader.read_exact(&mut request.body).await?;
    }
    Ok(Some(request))
}

async fn write_response<W: AsyncWriteExt + Unpin>(writer: &mut W, response: &Response, keep_alive: bool) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {} {}\r\ncontent-length: {}\r\ncache-control: no-store\r\n", response.status, reason(response.status), response.body.len());
    if !response.content_type.is_empty() {
        head.push_str(&format!("content-type: {}\r\n", response.content_type));
    }
    for (key, value) in &response.headers {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str(if keep_alive { "connection: keep-alive\r\nkeep-alive: timeout=110\r\n\r\n" } else { "connection: close\r\n\r\n" });
    writer.write_all(head.as_bytes()).await?;
    writer.write_all(&response.body).await?;
    writer.flush().await
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        410 => "Gone",
        413 => "Content Too Large",
        419 => "Page Expired",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        // An app's own status, passed on: any phrase of its class will do.
        _ => match status / 100 {
            1 => "Informational",
            2 => "Success",
            3 => "Redirection",
            4 => "Client Error",
            _ => "Internal Server Error",
        },
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    out.push(byte);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_query_strings() {
        assert_eq!(percent_decode("a%40b.com"), "a@b.com");
        assert_eq!(percent_decode("Reset+your%20password"), "Reset your password");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[tokio::test]
    async fn a_line_that_never_ends_is_refused_once_it_passes_the_limit() {
        let mut endless = BufReader::new(tokio::io::repeat(b'x'));
        let read = tokio::time::timeout(Duration::from_secs(10), read_line_within(&mut endless, 1024)).await.expect("it stops reading at the limit");
        assert_eq!(read.unwrap_err().kind(), std::io::ErrorKind::InvalidData);

        let mut two = BufReader::new(&b"short\nlast"[..]);
        assert_eq!(read_line_within(&mut two, 1024).await.unwrap().as_deref(), Some(&b"short\n"[..]));
        assert_eq!(read_line_within(&mut two, 1024).await.unwrap().as_deref(), Some(&b"last"[..]));
        assert_eq!(read_line_within(&mut two, 1024).await.unwrap(), None);
    }

    /// What a server answering every request with 200 says to `request`, sent on its own connection.
    async fn answer_to(request: &[u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, |request: Request| async move { Response::text(200, format!("got {} bytes", request.body.len())) }));
        let mut stream = TcpStream::connect(address).await.unwrap();
        // The server may answer and hang up before it has read all of it.
        let _ = stream.write_all(request).await;
        let mut answer = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut answer)).await;
        assert!(read.is_ok(), "no answer: {}", String::from_utf8_lossy(&answer));
        String::from_utf8_lossy(&answer).into_owned()
    }

    #[tokio::test]
    async fn a_header_that_never_ends_is_turned_away_before_it_fills_the_memory() {
        let mut request = b"GET / HTTP/1.1\r\nx-endless: ".to_vec();
        request.extend(std::iter::repeat_n(b'x', MAX_HEAD * 4));

        let answer = answer_to(&request).await;

        assert!(answer.starts_with("HTTP/1.1 400") && answer.contains("The request head is too big."), "{answer}");
    }

    #[tokio::test]
    async fn a_chunk_size_that_would_wrap_around_is_too_big_not_a_crash() {
        let answer = answer_to(b"POST / HTTP/1.1\r\ntransfer-encoding: chunked\r\n\r\n1\r\na\r\nffffffffffffffff\r\nb\r\n0\r\n\r\n").await;
        assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
    }

    #[tokio::test]
    async fn a_chunk_longer_than_its_size_is_refused() {
        let answer = answer_to(b"POST / HTTP/1.1\r\ntransfer-encoding: chunked\r\n\r\n3\r\nabcde\r\n0\r\n\r\n").await;
        assert!(answer.starts_with("HTTP/1.1 400") && answer.contains("longer than its size"), "{answer}");
    }

    #[tokio::test]
    async fn answers_several_requests_on_one_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, |request: Request| async move {
            Response::text(200, format!("{} {} {:?} {}", request.method, request.path, request.query("to"), String::from_utf8_lossy(&request.body)))
        }));
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"POST /mcp HTTP/1.1\r\nhost: x\r\ncontent-length: 2\r\n\r\nhiGET /api/messages?to=a%40b.com HTTP/1.1\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n3\r\nabc\r\n0\r\n\r\n")
            .await
            .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(answer.contains("POST /mcp None hi"), "{answer}");
        assert!(answer.contains("GET /api/messages Some(\"a@b.com\") abc"), "{answer}");
        assert!(answer.ends_with("abc"), "the connection closes when asked: {answer}");
    }
}

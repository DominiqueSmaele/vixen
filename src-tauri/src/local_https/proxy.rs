//! The proxy behind tasks' HTTPS addresses. Only this Mac can reach it. It picks the task by the
//! host name of each request, and passes it on to that task's own port: never anywhere else, and
//! only while Vixen runs the task's app, as another program may have the port otherwise.
//!
//! HTTP is hyper's, which the app already holds for reqwest: web sockets, streamed answers, uploads
//! of any size and connections used more than once are easy to get wrong by hand. TLS is macOS's,
//! through native-tls. That knows one certificate per listener, so the name a browser asks for is
//! read from its first message, and the certificate picked by it.

use super::authority::{self, Authority};
use super::{App, Host, Running};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONNECTION, CONTENT_TYPE, EXPECT, HOST, HeaderMap, HeaderName, HeaderValue, LOCATION, UPGRADE};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::collections::HashMap;
use std::convert::Infallible;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{OnceCell, watch};
use tokio::task::{JoinHandle, JoinSet};

/// The part before a task's name that reaches its second port, for a dev server beside the app.
pub const SECOND: &str = "vixen-vite";
/// How long a browser may take to say which name it wants, and to agree on the encryption.
const HANDSHAKE: Duration = Duration::from_secs(10);
/// The longest first message read to find the name in it. Browsers send about 2 KB.
const MAX_HELLO: usize = 16 * 1024 + 5;
/// How long to wait before taking connections again when macOS has no room for more.
const NO_ROOM: Duration = Duration::from_millis(100);
/// How long the program on a second port is known to be the task's before Vixen looks again.
const KNOWN_FOR: Duration = Duration::from_secs(10);
/// The name of the certificate shown for names no task has.
const NOBODY: &str = "no-task.localhost";

type Body = BoxBody<Bytes, hyper::Error>;

/// The certificates of tasks' apps, made the first time a browser asks for one. They share a key,
/// new in each run of Vixen and never saved, so the agents' browser can be told of it once.
pub struct Certificates {
    authority: Authority,
    key: String,
    made: Mutex<HashMap<String, Arc<OnceCell<tokio_native_tls::TlsAcceptor>>>>,
}

impl Certificates {
    pub fn new(authority: Authority) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self { authority, key: authority::app_key()?, made: Mutex::default() }))
    }

    pub fn authority(&self) -> &Authority {
        &self.authority
    }

    /// What Chrome knows the apps' key by.
    pub fn pin(&self) -> Result<String, String> {
        authority::key_pin(&self.key)
    }

    /// What answers a browser that wants `name`, which is one of a task or `NOBODY`.
    async fn acceptor(self: &Arc<Self>, name: &str) -> Result<tokio_native_tls::TlsAcceptor, String> {
        let cell = self.made.lock().unwrap().entry(name.to_string()).or_default().clone();
        let (certificates, name) = (self.clone(), name.to_string());
        // Made once when several ask at the same time; one that fails is tried again by the next.
        let made = cell.get_or_try_init(|| async move {
            tokio::task::spawn_blocking(move || {
                let certificate = certificates.authority.sign(&name, &certificates.key)?;
                let identity = native_tls::Identity::from_pkcs8(certificate.as_bytes(), certificates.key.as_bytes()).map_err(|e| e.to_string())?;
                native_tls::TlsAcceptor::new(identity).map(tokio_native_tls::TlsAcceptor::from).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
        });
        made.await.cloned()
    }

    /// Forget the certificates of names `is_used` says no task has any more.
    fn forget_unused(&self, is_used: impl Fn(&str) -> bool) {
        self.made.lock().unwrap().retain(|name, _| name == NOBODY || is_used(name));
    }
}

/// Where the proxy listens, and what the names it answers to end in.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    /// 0 for any free one.
    pub port: u16,
    pub ending: &'static str,
    /// It's a port below 1024, which macOS gives without root only on every address at once. It's
    /// tied to the network inside this Mac then, so nothing outside reaches it.
    pub low: bool,
}

/// The proxy while it listens. Dropped, it stops, with every connection through it.
pub struct Proxy {
    pub port: u16,
    listening: Vec<JoinHandle<()>>,
    /// Tells connections that became web sockets, which outlive their request, to end.
    _open: watch::Sender<()>,
}

/// What every connection needs.
struct Serving {
    port: u16,
    ending: &'static str,
    /// Addresses name no port, as it's the one browsers use by themselves.
    low: bool,
    certificates: Arc<Certificates>,
    host: Arc<dyn Host>,
    /// Second ports found to be their task's own, by the app's process group and port, and when.
    own_ports: Mutex<HashMap<(u32, u16), Instant>>,
    /// Closes when the proxy stops.
    open: watch::Receiver<()>,
}

impl Proxy {
    /// Listen at `place`. An error when another program has the port.
    pub async fn start(place: Place, certificates: Arc<Certificates>, host: Arc<dyn Host>) -> Result<Self, String> {
        let Place { port, ending, low } = place;
        let taken = || {
            let instead = if low { "Stop it, or turn .test addresses off." } else { "Choose another port." };
            format!("Another program already uses port {port}, so apps keep their plain addresses. {instead}")
        };
        // One that listens on every address leaves 127.0.0.1 free to take: that would be taking its visitors.
        if port != 0 && answers(port).await {
            return Err(taken());
        }
        let first = if low { listen_inside(port) } else { TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await };
        let first = first.map_err(|_| taken())?;
        let port = first.local_addr().map_err(|e| e.to_string())?.port();
        let mut listeners = vec![first];
        // macOS gives ::1 first for names under .localhost; Vixen's own only ever 127.0.0.1.
        if !low {
            match TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await {
                Ok(listener) => listeners.push(listener),
                Err(error) if error.kind() == io::ErrorKind::AddrNotAvailable => {}
                Err(_) => return Err(taken()),
            }
        }
        let (sender, open) = watch::channel(());
        let serving = Arc::new(Serving { port, ending, low, certificates, host, own_ports: Mutex::default(), open });
        let listening = listeners.into_iter().map(|listener| tokio::spawn(listen(listener, serving.clone()))).collect();
        Ok(Self { port, listening, _open: sender })
    }

    /// Stop, and wait until the port is free again.
    pub async fn stop(mut self) {
        for listening in std::mem::take(&mut self.listening) {
            listening.abort();
            let _ = listening.await;
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        for listening in &self.listening {
            listening.abort();
        }
    }
}

/// Listen on `port` of every address, tied to the network inside this Mac before it's taken: there's
/// no moment others can connect.
fn listen_inside(port: u16) -> io::Result<TcpListener> {
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    crate::process::only_inside(&socket)?;
    socket.bind((Ipv4Addr::UNSPECIFIED, port).into())?;
    socket.listen(1024)
}

/// Whether anything on this Mac answers on `port`.
pub async fn answers(port: u16) -> bool {
    tokio::task::spawn_blocking(move || crate::agents::environment::answers_on(port)).await.unwrap_or(false)
}

impl Serving {
    /// The port of `running` that is its second one, if the app itself listens there. Nothing keeps
    /// that port for the task, so any other program may have it.
    async fn second_port(&self, running: &Running) -> Option<u16> {
        let (group, port) = (running.group, running.second_port);
        let known = self.own_ports.lock().unwrap().get(&(group, port)).is_some_and(|seen| seen.elapsed() < KNOWN_FOR);
        if known {
            return Some(port);
        }
        if !tokio::task::spawn_blocking(move || crate::process::group_listens(group, port)).await.unwrap_or(false) {
            return None;
        }
        let mut own_ports = self.own_ports.lock().unwrap();
        own_ports.retain(|_, seen| seen.elapsed() < KNOWN_FOR);
        own_ports.insert((group, port), Instant::now());
        Some(port)
    }
}

/// Take connections until the proxy stops, which ends them with it: they're all in `connections`.
async fn listen(listener: TcpListener, serving: Arc<Serving>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            taken = listener.accept() => match taken {
                // A second lock on the door: what listens is tied to this Mac already.
                Ok((_, from)) if !from.ip().is_loopback() => {}
                Ok((stream, _)) => {
                    connections.spawn(serve(stream, serving.clone()));
                }
                Err(_) => tokio::time::sleep(NO_ROOM).await,
            },
            Some(_) = connections.join_next() => {}
        }
    }
}

/// Serve one connection for as long as the browser keeps it.
async fn serve(mut stream: TcpStream, serving: Arc<Serving>) {
    let Ok(Some(read)) = tokio::time::timeout(HANDSHAKE, first_message(&mut stream)).await else { return };
    let _ = stream.set_nodelay(true);
    let encrypted = read.first() == Some(&HANDSHAKE_RECORD);
    let asked = server_name(&read);
    let stream = Replayed { read: Bytes::from(read), stream };
    let builder = hyper::server::conn::http1::Builder::new();
    if !encrypted {
        // Typed without https://, or a link an app made without it: sent on to the same page over HTTPS.
        let answer = service_fn(|request| {
            let serving = serving.clone();
            async move { Ok::<_, Infallible>(to_https(&request, &serving)) }
        });
        let _ = builder.serve_connection(TokioIo::new(stream), answer).await;
        return;
    }
    let task = asked.as_deref().and_then(|host| Route::of(host, serving.ending)).map(|route| route.task).filter(|task| serving.host.app(task).is_some());
    let name = task.as_ref().map_or_else(|| NOBODY.to_string(), |task| format!("{task}{}", serving.ending));
    serving.certificates.forget_unused(|name| name.strip_suffix(serving.ending).is_some_and(|task| serving.host.app(task).is_some()));
    let acceptor = match serving.certificates.acceptor(&name).await {
        Ok(acceptor) => acceptor,
        Err(error) => {
            eprintln!("Vixen couldn't make a certificate for {name}: {error}");
            return;
        }
    };
    let Ok(Ok(stream)) = tokio::time::timeout(HANDSHAKE, acceptor.accept(stream)).await else { return };
    let answer = service_fn(|request| {
        let (serving, task) = (serving.clone(), task.clone());
        async move { Ok::<_, Infallible>(pass_on(request, &serving, task.as_deref()).await) }
    });
    let _ = builder.serve_connection(TokioIo::new(stream), answer).with_upgrades().await;
}

/// Where a host name leads.
#[derive(Debug, PartialEq, Eq)]
struct Route {
    /// The task's name: the last part before the ending.
    task: String,
    /// Its second port is meant, not the app's.
    second: bool,
}

impl Route {
    /// The route of a `Host` header or a name asked for, whatever port it gives. None for one
    /// that doesn't end in `ending`, as any other name that leads to this Mac.
    fn of(host: &str, ending: &str) -> Option<Self> {
        let name = match host.rsplit_once(':') {
            Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
            Some(_) => return None,
            None => host,
        };
        let name = name.to_ascii_lowercase();
        let parts: Vec<&str> = name.strip_suffix(ending)?.split('.').collect();
        let is_part = |part: &&str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !parts.iter().all(is_part) {
            return None;
        }
        let task = (*parts.last()?).to_string();
        Some(Self { task, second: parts.len() == 2 && parts[0] == SECOND })
    }
}

/// The one host a request is for. None when it gives none, several, or two that differ.
fn host_of<B>(request: &Request<B>) -> Option<&str> {
    let mut hosts = request.headers().get_all(HOST).iter();
    let host = hosts.next()?.to_str().ok()?;
    let agrees = request.uri().authority().is_none_or(|authority| authority.as_str().eq_ignore_ascii_case(host));
    (hosts.next().is_none() && agrees).then_some(host)
}

/// Pass `request` on to the app its host name belongs to. `task` is the one whose certificate the
/// connection got: a request for another task's name doesn't belong on it.
async fn pass_on(mut request: Request<Incoming>, serving: &Serving, task: Option<&str>) -> Response<Body> {
    let Some(host) = host_of(&request).map(str::to_string) else { return page(StatusCode::BAD_REQUEST, "Vixen can’t tell which app this is for", "", false) };
    let found = Route::of(&host, serving.ending).and_then(|route| Some((serving.host.app(&route.task)?, route)));
    let Some((app, route)) = found.filter(|_| request.method() != Method::CONNECT) else {
        return page(StatusCode::NOT_FOUND, "No task has this address", "The task may be archived or merged.", false);
    };
    if task != Some(route.task.as_str()) {
        return page(StatusCode::MISDIRECTED_REQUEST, "This address needs a connection of its own", "Load the page again.", false);
    }
    let App { title, running } = app;
    let Some(running) = running else {
        return page(StatusCode::SERVICE_UNAVAILABLE, &format!("“{title}” isn’t running"), "Open the task in Vixen, click App and choose Preview in Your Browser.", false);
    };
    let port = if route.second { serving.second_port(&running).await } else { Some(running.port) };
    let Some(port) = port else {
        return page(StatusCode::SERVICE_UNAVAILABLE, &format!("“{title}” runs nothing at this address"), "Its app has no second server running.", false);
    };
    let Ok(stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await else {
        return page(StatusCode::SERVICE_UNAVAILABLE, &format!("“{title}” is starting"), "This page loads again by itself.", true);
    };
    let _ = stream.set_nodelay(true);

    let upgrade = wanted_upgrade(request.headers());
    let browser_side = upgrade.is_some().then(|| hyper::upgrade::on(&mut request));
    let (mut parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().map_or("/", |path| path.as_str()).to_string();
    let Ok(uri) = path.parse() else { return page(StatusCode::BAD_REQUEST, "Vixen can’t read this address", "", false) };
    parts.uri = uri;
    parts.version = hyper::Version::HTTP_11;
    remove_connection_headers(&mut parts.headers);
    tell_where_from(&mut parts.headers, &host, serving.port);
    if let Some(upgrade) = upgrade {
        parts.headers.insert(CONNECTION, HeaderValue::from_static("upgrade"));
        parts.headers.insert(UPGRADE, upgrade);
    }

    let broke_off = |title: &str| page(StatusCode::BAD_GATEWAY, &format!("“{title}” broke off its answer"), "Its output in Vixen may say why.", false);
    let Ok((mut sender, connection)) = hyper::client::conn::http1::handshake::<_, Incoming>(TokioIo::new(stream)).await else { return broke_off(&title) };
    // Ends by itself once the answer is read, or the browser is gone.
    tokio::spawn(connection.with_upgrades());
    let Ok(mut answer) = sender.send_request(Request::from_parts(parts, body)).await else { return broke_off(&title) };

    if answer.status() == StatusCode::SWITCHING_PROTOCOLS {
        let Some(browser_side) = browser_side else { return broke_off(&title) };
        let app_side = hyper::upgrade::on(&mut answer);
        let mut open = serving.open.clone();
        tokio::spawn(async move {
            let (Ok(browser_side), Ok(app_side)) = tokio::join!(browser_side, app_side) else { return };
            let (mut browser_side, mut app_side) = (TokioIo::new(browser_side), TokioIo::new(app_side));
            tokio::select! {
                _ = tokio::io::copy_bidirectional(&mut browser_side, &mut app_side) => {}
                // Only ever an error: the proxy stopped.
                _ = open.changed() => {}
            }
        });
        return answer.map(|_| empty());
    }
    let (mut parts, body) = answer.into_parts();
    remove_connection_headers(&mut parts.headers);
    // An app may still answer as HTTP/1.0, which would end the browser's connection each time.
    parts.version = hyper::Version::HTTP_11;
    Response::from_parts(parts, body.boxed())
}

/// The protocol a request wants to go on in, such as `websocket`.
fn wanted_upgrade(headers: &HeaderMap) -> Option<HeaderValue> {
    let listed = headers.get_all(CONNECTION).iter().filter_map(|value| value.to_str().ok()).flat_map(|value| value.split(','));
    let asks = listed.into_iter().any(|name| name.trim().eq_ignore_ascii_case("upgrade"));
    headers.get(UPGRADE).filter(|protocol| asks && !protocol.as_bytes().eq_ignore_ascii_case(b"h2c")).cloned()
}

/// Take out the headers that are about one connection, not the request or the answer.
fn remove_connection_headers(headers: &mut HeaderMap) {
    let listed: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| name.trim().parse().ok())
        // A page can't have these taken out by listing them.
        .filter(|name| *name != HOST)
        .collect();
    for name in listed {
        headers.remove(name);
    }
    for name in ["connection", "keep-alive", "proxy-connection", "proxy-authenticate", "proxy-authorization", "te", "transfer-encoding", "upgrade"] {
        headers.remove(name);
    }
    // The proxy answers this itself once the app takes the upload.
    headers.remove(EXPECT);
}

/// Tell the app the address the browser used, so it makes links to that. What the browser says
/// about it itself is dropped: the app may trust these headers.
fn tell_where_from(headers: &mut HeaderMap, host: &str, port: u16) {
    let claimed: Vec<HeaderName> = headers.keys().filter(|name| name.as_str().starts_with("x-forwarded-") || matches!(name.as_str(), "forwarded" | "x-real-ip")).cloned().collect();
    for name in claimed {
        headers.remove(name);
    }
    headers.insert("x-forwarded-for", HeaderValue::from_static("127.0.0.1"));
    headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    headers.insert("x-forwarded-port", HeaderValue::from(port));
    if let Ok(host) = HeaderValue::from_str(host) {
        headers.insert("x-forwarded-host", host);
    }
}

/// Send a request without HTTPS on to the same page with it, if it's for a task's app.
fn to_https(request: &Request<Incoming>, serving: &Serving) -> Response<Body> {
    let route = host_of(request).and_then(|host| Route::of(host, serving.ending)).filter(|route| serving.host.app(&route.task).is_some());
    let name = host_of(request).map(|host| host.split(':').next().unwrap_or_default()).unwrap_or_default();
    let path = request.uri().path_and_query().map_or("/", |path| path.as_str());
    let port = if serving.low { String::new() } else { format!(":{}", serving.port) };
    let Some(to) = route.and_then(|_| HeaderValue::from_str(&format!("https://{name}{port}{path}")).ok()) else {
        return page(StatusCode::NOT_FOUND, "No task has this address", "The task may be archived or merged.", false);
    };
    let mut answer = Response::new(empty());
    // Keeps the method and what a form sent, and isn't remembered by the browser.
    *answer.status_mut() = StatusCode::TEMPORARY_REDIRECT;
    answer.headers_mut().insert(LOCATION, to);
    answer
}

fn empty() -> Body {
    Full::default().map_err(|never| match never {}).boxed()
}

/// A page of Vixen's own, where the app's would be.
fn page(status: StatusCode, title: &str, help: &str, again: bool) -> Response<Body> {
    let (title, help) = (escape(title), escape(help));
    let again = if again { "<meta http-equiv=\"refresh\" content=\"2\">" } else { "" };
    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width\">{again}\n<title>{title}</title>\n\
         <style>:root {{ color-scheme: light dark; }} body {{ margin: 0; min-height: 100vh; display: grid; place-content: center; text-align: center; font: 15px/1.6 -apple-system, sans-serif; }} h1 {{ margin: 0 0 8px; font-size: 20px; }} p {{ margin: 0; }}</style>\n\
         <h1>{title}</h1>\n<p>{help}</p>\n</html>\n"
    );
    let mut answer = Response::new(Full::from(html).map_err(|never| match never {}).boxed());
    *answer.status_mut() = status;
    answer.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    answer.headers_mut().insert("cache-control", HeaderValue::from_static("no-store"));
    answer
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

// ---- The first message of a connection ----------------------------------------

/// The first byte of an encrypted connection; no HTTP request starts with it.
const HANDSHAKE_RECORD: u8 = 0x16;

/// What a browser sends first: all of its greeting when it wants encryption, or else whatever
/// came. None when it sends nothing, or a greeting too long to be one.
async fn first_message(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut read = Vec::with_capacity(4096);
    loop {
        if stream.read_buf(&mut read).await.ok()? == 0 {
            return None;
        }
        if read[0] != HANDSHAKE_RECORD || greeting(&read).is_some() {
            return Some(read);
        }
        if read.len() > MAX_HELLO {
            return None;
        }
    }
}

/// The greeting in the encryption records `read` starts with, once all of it is there. It may be
/// spread over several records.
fn greeting(read: &[u8]) -> Option<Vec<u8>> {
    let mut rest = read;
    let mut message = Vec::new();
    while let [HANDSHAKE_RECORD, _, _, high, low, after @ ..] = rest {
        let length = usize::from(u16::from_be_bytes([*high, *low]));
        message.extend_from_slice(after.get(..length)?);
        rest = &after[length..];
        if let [_, a, b, c, body @ ..] = message.as_slice() {
            let length = usize::try_from(u32::from_be_bytes([0, *a, *b, *c])).ok()?;
            if let Some(body) = body.get(..length) {
                return Some(body.to_vec());
            }
        }
    }
    None
}

/// The name a browser asks for in its greeting (RFC 6066's `server_name`).
fn server_name(read: &[u8]) -> Option<String> {
    let greeting = greeting(read)?;
    // The version and 32 random bytes come first.
    let mut rest = Fields(greeting.get(34..)?);
    rest.short()?;
    rest.long()?;
    rest.short()?;
    let mut extensions = Fields(rest.long()?);
    while let Some(kind) = extensions.number() {
        let content = extensions.long()?;
        if kind == 0 {
            let mut names = Fields(Fields(content).long()?);
            // Its kind, of which a host name is the only one there is.
            return (names.take(1)? == [0]).then(|| names.long()).flatten().and_then(|name| String::from_utf8(name.to_vec()).ok());
        }
    }
    None
}

/// Reads fields that start with their own length.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    fn number(&mut self) -> Option<u16> {
        self.take(2).map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// A field whose length is in one byte.
    fn short(&mut self) -> Option<&'a [u8]> {
        let length = self.take(1)?[0];
        self.take(length.into())
    }

    /// A field whose length is in two bytes.
    fn long(&mut self) -> Option<&'a [u8]> {
        let length = self.number()?;
        self.take(length.into())
    }
}

/// A connection whose first bytes were read already: they come first again.
struct Replayed {
    read: Bytes,
    stream: TcpStream,
}

impl AsyncRead for Replayed {
    fn poll_read(mut self: Pin<&mut Self>, context: &mut Context<'_>, buffer: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.read.is_empty() {
            return Pin::new(&mut self.stream).poll_read(context, buffer);
        }
        let length = self.read.len().min(buffer.remaining());
        buffer.put_slice(&self.read.split_to(length));
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Replayed {
    fn poll_write(mut self: Pin<&mut Self>, context: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_name_leads_to_the_task_in_front_of_localhost_and_no_other_name_does() {
        let task = |host: &str| Route::of(host, ".localhost").map(|route| (route.task, route.second));
        for host in ["fix-login.localhost:8443", "fix-login.localhost", "Fix-Login.LOCALHOST:8443", "tenant.fix-login.localhost:8443", "a.b.fix-login.localhost"] {
            assert_eq!(task(host), Some(("fix-login".into(), false)), "{host}");
        }
        assert_eq!(task("vixen-vite.fix-login.localhost:8443"), Some(("fix-login".into(), true)));
        for host in [
            "localhost:8443",
            "localhost",
            ".localhost",
            "127.0.0.1:8443",
            "[::1]:8443",
            "fix-login.localhost.evil.example",
            "evil.example",
            "fix-loginlocalhost",
            "a..localhost",
            "fix-login.localhost:80@evil.example",
            "fix login.localhost",
            "fix-login.test",
            "",
        ] {
            assert_eq!(task(host), None, "{host}");
        }
    }

    #[test]
    fn a_request_that_names_two_hosts_is_for_none() {
        let request = |uri: &str, hosts: &[&str]| {
            let request = hosts.iter().fold(Request::builder().uri(uri), |request, host| request.header(HOST, *host)).body(()).unwrap();
            host_of(&request).map(str::to_string)
        };
        assert_eq!(request("/", &["a.localhost"]).as_deref(), Some("a.localhost"));
        assert_eq!(request("http://a.localhost/x", &["a.localhost"]).as_deref(), Some("a.localhost"));
        assert_eq!(request("/", &["a.localhost", "b.localhost"]), None);
        assert_eq!(request("http://b.localhost/", &["a.localhost"]), None);
        assert_eq!(request("/", &[]), None);
    }

    #[test]
    fn an_app_hears_the_address_from_the_proxy_and_never_from_the_page() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("x-forwarded-host", "evil.example"),
            ("x-forwarded-proto", "http"),
            ("x-forwarded-prefix", "/evil"),
            ("forwarded", "host=evil.example"),
            ("connection", "x-secret, host, keep-alive"),
            ("x-secret", "1"),
            ("host", "fix-login.localhost:8443"),
            ("cookie", "a=b"),
        ] {
            headers.append(name, HeaderValue::from_static(value));
        }
        remove_connection_headers(&mut headers);
        tell_where_from(&mut headers, "fix-login.localhost:8443", 8443);
        let mut told: Vec<(String, String)> = headers.iter().map(|(name, value)| (name.to_string(), value.to_str().unwrap().to_string())).collect();
        told.sort();
        let expected = [
            ("cookie", "a=b"),
            ("host", "fix-login.localhost:8443"),
            ("x-forwarded-for", "127.0.0.1"),
            ("x-forwarded-host", "fix-login.localhost:8443"),
            ("x-forwarded-port", "8443"),
            ("x-forwarded-proto", "https"),
        ];
        assert_eq!(told, expected.map(|(name, value)| (name.to_string(), value.to_string())));
    }

    /// A greeting that asks for `name`, in records of at most `size` bytes.
    fn hello(name: &str, size: usize) -> Vec<u8> {
        let length = |bytes: &[u8]| u16::try_from(bytes.len()).unwrap().to_be_bytes();
        let entry = [&[0][..], &length(name.as_bytes()), name.as_bytes()].concat();
        let list = [&length(&entry)[..], &entry].concat();
        let extensions = [&[0, 43, 0, 1, 7, 0, 0][..], &length(&list), &list].concat();
        let body = [&[3, 3][..], &[9; 32], &[2, 1, 1], &[0, 2, 0x13, 1], &[1, 0], &length(&extensions), &extensions].concat();
        let message = [&[1, 0][..], &length(&body), &body].concat();
        message.chunks(size).flat_map(|part| [&[HANDSHAKE_RECORD, 3, 1][..], &length(part), part].concat()).collect()
    }

    #[test]
    fn the_name_asked_for_is_read_from_a_greeting_however_it_is_cut_up() {
        for size in [7, 60, 4096] {
            let hello = hello("tenant.fix-login.localhost", size);
            assert_eq!(server_name(&hello).as_deref(), Some("tenant.fix-login.localhost"), "records of {size}");
            for end in 0..hello.len() {
                assert_eq!(server_name(&hello[..end]), None, "cut off at {end}");
            }
        }
        assert_eq!(server_name(b"GET / HTTP/1.1\r\n\r\n"), None);
        assert_eq!(server_name(&[HANDSHAKE_RECORD; 400]), None);
    }

    #[test]
    fn a_page_of_vixens_shows_a_title_as_text() {
        assert_eq!(escape("<img src=x onerror=\"a\">&"), "&lt;img src=x onerror=&quot;a&quot;&gt;&amp;");
    }
}

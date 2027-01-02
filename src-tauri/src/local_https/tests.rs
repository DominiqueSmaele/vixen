//! The addresses end to end: real certificates from `openssl`, real TLS and real sockets, with a
//! pretend Keychain and pretend trust settings. Nothing here touches the Mac's own.

use super::proxy::{Certificates, Proxy};
use super::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A Mac of a test's own.
#[derive(Default)]
struct PretendMac {
    keys: Mutex<HashMap<String, String>>,
    trusted: AtomicBool,
    /// The user says no when macOS asks.
    says_no: AtomicBool,
    /// macOS saves the trust, but doesn't accept what the certificate signs.
    unaccepted: AtomicBool,
    /// The Keychain can't be written.
    locked: AtomicBool,
    /// An older macOS, which doesn't find names under `.localhost`.
    older: AtomicBool,
    /// Herd is installed.
    herd: AtomicBool,
    /// Another program answers names under `.test`.
    answered: AtomicBool,
    /// What has macOS send `.test` names somewhere.
    file: Mutex<Option<String>>,
    /// How often the password was asked for.
    asked: AtomicUsize,
    /// What takes the place of port 443.
    usual: std::sync::OnceLock<u16>,
}

/// Whether the DNS server on `port` says `name` is on this Mac.
fn asks(port: u16, name: &str) -> bool {
    let mut question = vec![0, 7, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for part in name.split('.') {
        question.push(u8::try_from(part.len()).unwrap());
        question.extend(part.as_bytes());
    }
    question.extend([0, 0, 1, 0, 1]);
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut answer = [0; 512];
    let asked = socket.connect(("127.0.0.1", port)).and_then(|()| socket.send(&question)).and_then(|_| socket.recv(&mut answer));
    asked.is_ok_and(|length| answer[..length].ends_with(&[127, 0, 0, 1]))
}

impl System for PretendMac {
    fn keep_key(&self, account: &str, key: &str) -> Result<(), String> {
        if self.locked.load(Ordering::SeqCst) {
            return Err("Couldn't save the key in the Keychain.".into());
        }
        self.keys.lock().unwrap().insert(account.into(), key.into());
        Ok(())
    }

    fn key(&self, account: &str) -> Option<String> {
        self.keys.lock().unwrap().get(account).cloned()
    }

    fn forget_key(&self, account: &str) {
        self.keys.lock().unwrap().remove(account);
    }

    fn accepts(&self, certificate: &Path, _name: &str) -> bool {
        assert!(std::fs::read_to_string(certificate).unwrap().starts_with("-----BEGIN CERTIFICATE"));
        self.trusted.load(Ordering::SeqCst) && !self.unaccepted.load(Ordering::SeqCst)
    }

    fn trust(&self, _certificate: &Path, _fingerprint: &str) -> Result<(), String> {
        if self.says_no.load(Ordering::SeqCst) {
            return Err("macOS doesn't trust Vixen's certificate yet.".into());
        }
        self.trusted.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn untrust(&self, certificate: &Path, _fingerprint: &str) -> Result<(), String> {
        assert!(certificate.exists(), "the certificate is needed to take its trust away");
        if self.says_no.load(Ordering::SeqCst) {
            return Err("macOS still trusts Vixen's certificate.".into());
        }
        self.trusted.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn look_up(&self, name: &str) -> Vec<IpAddr> {
        let ours = self.names_file().and_then(|file| names::port_in(&file)).is_some_and(|port| asks(port, name));
        let found = if name.ends_with(TEST) { ours || self.answered.load(Ordering::SeqCst) } else { !self.older.load(Ordering::SeqCst) };
        if found { vec![std::net::Ipv4Addr::LOCALHOST.into()] } else { Vec::new() }
    }

    fn usual_port(&self) -> u16 {
        *self.usual.get_or_init(unused_port)
    }

    fn other_program(&self) -> Option<&'static str> {
        self.herd.load(Ordering::SeqCst).then_some("Herd")
    }

    fn names_file(&self) -> Option<String> {
        self.file.lock().unwrap().clone()
    }

    fn install_names(&self, content: &str, replacing: Option<&str>) -> Result<(), String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.says_no.load(Ordering::SeqCst) {
            return Err("Your Mac wasn't changed.".into());
        }
        let mut file = self.file.lock().unwrap();
        assert_eq!(file.as_deref(), replacing, "only what the user saw is replaced");
        *file = Some(content.into());
        Ok(())
    }

    fn remove_names(&self, content: &str) -> Result<(), String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.says_no.load(Ordering::SeqCst) {
            return Err("Your Mac still sends .test addresses to Vixen.".into());
        }
        assert_eq!(self.file.lock().unwrap().take().as_deref(), Some(content));
        Ok(())
    }
}

/// The rest of Vixen: its tasks' apps, and what it was told in order.
#[derive(Default)]
struct PretendVixen {
    /// Each app by name: its port and its process group, or None while it doesn't run.
    apps: Mutex<HashMap<String, Option<(u16, u32)>>>,
    told: Mutex<Vec<String>>,
    saved: Mutex<Option<LocalHttpsSettings>>,
    /// The port tasks' addresses have now, which has to answer whenever there is one.
    given: Mutex<Option<u16>>,
}

impl PretendVixen {
    fn runs(&self, name: &str, port: u16) {
        self.apps.lock().unwrap().insert(name.into(), Some((port, 0)));
    }

    fn told(&self) -> Vec<String> {
        std::mem::take(&mut *self.told.lock().unwrap())
    }
}

impl Host for PretendVixen {
    fn app(&self, name: &str) -> Option<App> {
        let app = *self.apps.lock().unwrap().get(name)?;
        Some(App { title: format!("The <{name}> task"), help: "Preview in Your Browser.", running: app.map(|(port, group)| Running { port, second_port: port, group }) })
    }

    fn is_an_apps(&self, port: u16) -> bool {
        self.apps.lock().unwrap().values().flatten().any(|(own, _)| *own == port)
    }

    fn use_addresses(&self, address: Option<&Address>) {
        let before = std::mem::replace(&mut *self.given.lock().unwrap(), address.map(|address| address.port));
        for port in before.into_iter().chain(address.map(|address| address.port)) {
            assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok(), "an address tasks have, or just had, still answers");
        }
        if before.is_some() != address.is_some() {
            self.told.lock().unwrap().push(if address.is_some() { "https" } else { "plain" }.into());
        }
    }

    fn accept_key(&self, pin: Option<String>) -> BoxFuture<'static, ()> {
        if pin.is_some() {
            self.told.lock().unwrap().push("browser".into());
        }
        Box::pin(async {})
    }

    fn save(&self, settings: &LocalHttpsSettings) -> Result<(), String> {
        *self.saved.lock().unwrap() = Some(settings.clone());
        Ok(())
    }

    fn changed(&self, _status: &LocalHttpsStatus) {}
}

/// A folder of a test's own, gone with it.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vixen-https-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The addresses in a pretend Vixen on a pretend Mac.
struct Fixture {
    mac: Arc<PretendMac>,
    vixen: Arc<PretendVixen>,
    https: Arc<LocalHttps>,
    folder: Folder,
}

/// The addresses on or off, with names under `.localhost`.
fn chosen(on: bool, port: u16) -> LocalHttpsSettings {
    LocalHttpsSettings { on, port, test_names: false }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let (mac, vixen, folder) = (Arc::new(PretendMac::default()), Arc::new(PretendVixen::default()), Folder::new(name));
        let https = LocalHttps::new(folder.0.clone(), mac.clone(), vixen.clone(), LocalHttpsSettings::default());
        Self { mac, vixen, https, folder }
    }
}

/// A port nothing has now.
fn unused_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

const ANYWHERE: Place = Place { port: 0, ending: LOCALHOST, low: false };

/// A proxy on a free port, and the certificate to trust for it.
async fn proxy(name: &str, vixen: &Arc<PretendVixen>) -> (Proxy, String, Folder) {
    let folder = Folder::new(name);
    let authority = Authority::open(&folder.0, &PretendMac::default()).unwrap();
    let certificate = std::fs::read_to_string(authority.file()).unwrap();
    let proxy = Proxy::start(ANYWHERE, Certificates::new(authority).unwrap(), vixen.clone()).await.unwrap();
    (proxy, certificate, folder)
}

/// An app that answers every connection with what `answer` makes of the request's head.
async fn app(answer: impl Fn(String) -> String + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let answer = answer.clone();
            tokio::spawn(async move {
                let head = head(&mut stream).await;
                let body = answer(head);
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    port
}

/// What comes before the body of a request or an answer.
async fn head(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> String {
    let mut read = Vec::new();
    while !read.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => read.push(byte),
            Err(_) => break,
        }
    }
    String::from_utf8(read).unwrap()
}

/// A browser that finds every name on this Mac and trusts `certificate`, and nothing else new.
fn browser(certificate: &str) -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .add_root_certificate(reqwest::Certificate::from_pem(certificate.as_bytes()).unwrap())
        .build()
        .unwrap()
}

async fn text(client: &reqwest::Client, url: String) -> (u16, String) {
    let answer = client.get(&url).send().await.unwrap_or_else(|error| panic!("{url}: {error:?}"));
    (answer.status().as_u16(), answer.text().await.unwrap())
}

/// An encrypted connection that asked for `name`, for what a browser wouldn't send.
async fn connect(port: u16, name: &str) -> tokio_native_tls::TlsStream<TcpStream> {
    let connector = native_tls::TlsConnector::builder().danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true).build().unwrap();
    tokio_native_tls::TlsConnector::from(connector).connect(name, TcpStream::connect(("127.0.0.1", port)).await.unwrap()).await.unwrap()
}

#[tokio::test]
async fn a_request_reaches_only_the_app_its_name_belongs_to_and_hears_the_address_it_was_made_to() {
    let vixen = Arc::new(PretendVixen::default());
    vixen.runs("fix-login", app(|head| format!("login {head}")).await);
    vixen.runs("cart", app(|head| format!("cart {head}")).await);
    vixen.apps.lock().unwrap().insert("asleep".into(), None);
    vixen.runs("waking", unused_port());
    let (proxy, certificate, _folder) = proxy("routes", &vixen).await;
    let (port, client) = (proxy.port, browser(&certificate));

    let (status, body) = text(&client, format!("https://fix-login.localhost:{port}/a%20b?c=d")).await;
    assert_eq!(status, 200);
    let body = body.to_lowercase();
    assert!(body.starts_with("login get /a%20b?c=d http/1.1"), "{body}");
    for header in [
        format!("host: fix-login.localhost:{port}\r\n"),
        format!("x-forwarded-host: fix-login.localhost:{port}\r\n"),
        format!("x-forwarded-port: {port}\r\n"),
        "x-forwarded-proto: https\r\n".into(),
    ] {
        assert!(body.contains(&header), "{header} in {body}");
    }
    assert!(text(&client, format!("https://tenant.fix-login.localhost:{port}/")).await.1.starts_with("login "), "a name under it reaches the same app");
    assert!(text(&client, format!("https://cart.localhost:{port}/")).await.1.starts_with("cart "));

    let (status, body) = text(&client, format!("https://asleep.localhost:{port}/")).await;
    assert!(status == 503 && body.contains("“The &lt;asleep&gt; task” isn’t running") && body.contains("Preview in Your Browser"), "{status} {body}");
    let (status, body) = text(&client, format!("https://waking.localhost:{port}/")).await;
    assert!(status == 503 && body.contains("is starting") && body.contains("refresh"), "{status} {body}");

    assert!(client.get(format!("https://nobody.localhost:{port}/")).send().await.is_err(), "a name no task has gets no certificate of its own");
    // What only something other than a browser sends, each on a connection for fix-login.
    for (host, status) in
        [("nobody.localhost", 404), ("evil.example", 404), ("127.0.0.1", 404), ("localhost", 404), ("cart.localhost", 421), ("fix-login.localhost\r\nHost: cart.localhost", 400)]
    {
        let mut stream = connect(port, "fix-login.localhost").await;
        stream.write_all(format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes()).await.unwrap();
        let head = head(&mut stream).await;
        assert!(head.starts_with(&format!("HTTP/1.1 {status} ")), "{host}: {head}");
    }
    let mut stream = connect(port, "fix-login.localhost").await;
    stream.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).await.unwrap();
    assert!(head(&mut stream).await.starts_with("HTTP/1.1 404 "), "it's no proxy to anywhere else");

    vixen.apps.lock().unwrap().remove("fix-login");
    let mut stream = connect(port, "fix-login.localhost").await;
    stream.write_all(b"GET / HTTP/1.1\r\nHost: fix-login.localhost\r\n\r\n").await.unwrap();
    assert!(head(&mut stream).await.starts_with("HTTP/1.1 404 "), "a name is free as soon as its task is gone");
}

#[tokio::test]
async fn a_second_port_is_reached_only_while_the_app_itself_listens_there() {
    let port = unused_port();
    let vixen = Arc::new(PretendVixen::default());
    let start = |script: &str| tokio::process::Command::new("/bin/bash").args(["-c", script]).process_group(0).kill_on_drop(true).spawn().unwrap();
    // Answers once, so it's waited for without asking it; and only after the request came, as an
    // answer nobody asked for yet is refused.
    let mut own = start(&format!(
        "f=$(mktemp -u); mkfifo $f; exec 3<>$f; rm $f; nc -l 127.0.0.1 {port} <&3 | {{ read -r _; printf 'HTTP/1.1 200 OK\\r\\nContent-Length: 10\\r\\n\\r\\nhot reload' >&3; cat >/dev/null; }}"
    ));
    // A process group without that listener: another program has the port.
    let mut other = start("sleep 60");
    let (own_group, other_group) = (own.id().unwrap(), other.id().unwrap());
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !crate::process::group_listens(own_group, port) {
        assert!(std::time::Instant::now() < deadline, "the second server never listened");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    vixen.apps.lock().unwrap().extend([("mine".to_string(), Some((port, own_group))), ("theirs".to_string(), Some((port, other_group)))]);
    let (proxy, certificate, _folder) = proxy("second", &vixen).await;
    let client = browser(&certificate);
    let (status, body) = text(&client, format!("https://vixen-vite.theirs.localhost:{}/", proxy.port)).await;
    assert!(status == 503 && !body.contains("hot reload"), "{status} {body}");
    assert_eq!(text(&client, format!("https://vixen-vite.mine.localhost:{}/", proxy.port)).await, (200, "hot reload".into()));
    crate::process::end_groups(&[own_group, other_group], Duration::ZERO);
    let _ = (own.wait().await, other.wait().await);
}

#[tokio::test]
async fn a_websocket_goes_both_ways_until_the_proxy_stops() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let vixen = Arc::new(PretendVixen::default());
    vixen.runs("chat", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let head = head(&mut stream).await.to_lowercase();
        assert!(head.contains("connection: upgrade\r\n") && head.contains("upgrade: websocket\r\n") && head.contains("sec-websocket-key: abc\r\n"), "{head}");
        stream.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n").await.unwrap();
        let (mut reads, mut writes) = stream.split();
        let _ = tokio::io::copy(&mut reads, &mut writes).await;
    });
    let (proxy, _, _folder) = proxy("websocket", &vixen).await;
    let mut stream = connect(proxy.port, "chat.localhost").await;
    stream.write_all(b"GET /ws HTTP/1.1\r\nHost: chat.localhost\r\nConnection: keep-alive, Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: abc\r\n\r\n").await.unwrap();
    let head = head(&mut stream).await.to_lowercase();
    assert!(head.starts_with("http/1.1 101 ") && head.contains("upgrade: websocket\r\n"), "{head}");
    for message in [&b"ping"[..], b"pong"] {
        stream.write_all(message).await.unwrap();
        let mut back = [0; 4];
        stream.read_exact(&mut back).await.unwrap();
        assert_eq!(back, message);
    }
    let port = proxy.port;
    proxy.stop().await;
    let ended = tokio::time::timeout(Duration::from_secs(10), stream.read_u8()).await;
    assert!(ended.expect("it ends with the proxy").is_err());
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err() && TcpStream::connect(("::1", port)).await.is_err(), "and nothing listens any more");
}

#[tokio::test]
async fn an_answer_streams_as_it_comes_and_a_large_upload_arrives_whole() {
    const UPLOAD: usize = 40 * 1024 * 1024;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let vixen = Arc::new(PretendVixen::default());
    vixen.runs("stream", listener.local_addr().unwrap().port());
    let (go_on, mut may_go_on) = tokio::sync::mpsc::channel::<()>(1);
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        head(&mut stream).await;
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: first\n\n").await.unwrap();
        may_go_on.recv().await;
        stream.write_all(b"data: second\n\n").await.unwrap();
        drop(stream);
        let (mut stream, _) = listener.accept().await.unwrap();
        head(&mut stream).await;
        let mut received = vec![0; UPLOAD];
        stream.read_exact(&mut received).await.unwrap();
        let whole = received.iter().all(|byte| *byte == 7);
        stream.write_all(format!("HTTP/1.0 200 OK\r\n\r\n{whole}").as_bytes()).await.unwrap();
    });
    let (proxy, certificate, _folder) = proxy("stream", &vixen).await;
    let client = browser(&certificate);
    let url = format!("https://stream.localhost:{}/", proxy.port);
    let mut events = client.get(&url).send().await.unwrap();
    assert_eq!(events.chunk().await.unwrap().unwrap(), "data: first\n\n", "it's here while the app still has more to say");
    go_on.send(()).await.unwrap();
    assert_eq!(events.chunk().await.unwrap().unwrap(), "data: second\n\n");
    assert_eq!(events.chunk().await.unwrap(), None);
    let answer = client.post(&url).body(vec![7; UPLOAD]).send().await.unwrap();
    assert_eq!(answer.text().await.unwrap(), "true");
}

#[tokio::test]
async fn an_address_without_https_leads_to_the_same_page_with_it() {
    let vixen = Arc::new(PretendVixen::default());
    vixen.runs("cart", app(|_| "never over http".into()).await);
    let (proxy, certificate, _folder) = proxy("plain", &vixen).await;
    let client = browser(&certificate);
    let answer = client.get(format!("http://a.cart.localhost:{}/x?y=1", proxy.port)).send().await.unwrap();
    assert_eq!((answer.status().as_u16(), answer.headers()["location"].to_str().unwrap()), (307, format!("https://a.cart.localhost:{}/x?y=1", proxy.port).as_str()));
    for host in ["evil.example", "nobody.localhost"] {
        let answer = client.get(format!("http://127.0.0.1:{}/", proxy.port)).header("host", host).send().await.unwrap();
        assert_eq!(answer.status().as_u16(), 404, "{host}");
    }
}

#[tokio::test]
async fn only_this_mac_can_connect() {
    let (proxy, _, _folder) = proxy("loopback", &Arc::new(PretendVixen::default())).await;
    let found = std::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", "-a", "-p", &std::process::id().to_string(), &format!("-iTCP:{}", proxy.port), "-sTCP:LISTEN", "-Fn"])
        .output()
        .unwrap();
    let found = String::from_utf8(found.stdout).unwrap();
    let mut listening: Vec<&str> = found.lines().filter_map(|line| line.strip_prefix('n')).collect();
    listening.sort_unstable();
    assert_eq!(listening, [format!("127.0.0.1:{}", proxy.port), format!("[::1]:{}", proxy.port)]);
}

#[tokio::test]
async fn the_authority_signs_only_names_under_localhost_and_test_as_macos_sees_it() {
    let folder = Folder::new("constraint");
    let authority = Authority::open(&folder.0, &PretendMac::default()).unwrap();
    let accepted = |name: &str| {
        let file = folder.0.join("leaf.pem");
        std::fs::write(&file, authority.sign(name, &authority::app_key().unwrap()).unwrap()).unwrap();
        // `-r` has this one check take the authority as trusted; nothing is saved.
        let asked = std::process::Command::new("/usr/bin/security").args(["verify-cert", "-L", "-p", "ssl", "-s", name, "-r"]).arg(authority.file()).arg("-c").arg(&file).output();
        asked.unwrap().status.success()
    };
    assert!(accepted("fix-login.localhost"));
    assert!(accepted("fix-login.test"));
    assert!(!accepted("evil.example") && !accepted("latest"), "the limit in the certificate holds");
}

#[test]
fn the_key_is_only_in_the_keychain_and_a_failed_save_leaves_nothing() {
    let (mac, folder) = (PretendMac::default(), Folder::new("key"));
    mac.locked.store(true, Ordering::SeqCst);
    assert!(Authority::open(&folder.0, &mac).is_err());
    assert!(!folder.0.join("authority.pem").exists(), "no certificate without its key");

    mac.locked.store(false, Ordering::SeqCst);
    let authority = Authority::open(&folder.0, &mac).unwrap();
    authority.sign("fix-login.localhost", &authority::app_key().unwrap()).unwrap();
    let mut folders = vec![folder.0.clone()];
    while let Some(dir) = folders.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            if entry.path().is_dir() {
                folders.push(entry.path());
            } else {
                assert!(!std::fs::read_to_string(entry.path()).unwrap().contains("PRIVATE"), "{}", entry.path().display());
            }
        }
    }
    let first = std::fs::read_to_string(authority.file()).unwrap();
    assert_eq!(std::fs::read_to_string(Authority::open(&folder.0, &mac).unwrap().file()).unwrap(), first, "the next start keeps it");

    mac.keys.lock().unwrap().clear();
    assert!(Authority::open(&folder.0, &mac).err().unwrap().contains("off and on again"));
    assert!(authority.file().exists(), "a certificate that may be trusted is never just replaced");
}

#[tokio::test]
async fn apps_get_https_addresses_only_once_the_certificate_is_trusted_and_lose_them_first() {
    let fixture = Fixture::new("lifecycle");
    let Fixture { mac, vixen, https, folder } = &fixture;
    https.start().await;
    assert_eq!((https.status().state, https.status().port), (LocalHttpsState::Off, DEFAULT_PORT));
    assert!(vixen.told().is_empty() && !folder.0.exists() && mac.keys.lock().unwrap().is_empty(), "off, it leaves no trace");

    let port = unused_port();
    assert!(https.switch(chosen(true, 443), false).await.unwrap_err().contains("1024"));
    assert_eq!(*vixen.saved.lock().unwrap(), None);
    let status = https.switch(chosen(true, port), false).await.unwrap();
    assert_eq!((status.state, status.problem, status.trusted), (LocalHttpsState::NeedsTrust, None, false));
    assert_eq!(vixen.saved.lock().unwrap().clone(), Some(chosen(true, port)));
    assert!(vixen.told().is_empty(), "apps keep their plain addresses until then");

    mac.says_no.store(true, Ordering::SeqCst);
    assert!(https.trust().await.is_err());
    assert_eq!((https.status().state, https.status().trusted), (LocalHttpsState::NeedsTrust, false));
    assert!(vixen.told().is_empty());

    mac.says_no.store(false, Ordering::SeqCst);
    let status = https.trust().await.unwrap();
    assert_eq!((status.state, status.trusted), (LocalHttpsState::InUse, true));
    assert_eq!(vixen.told(), ["browser", "https"]);

    // Taken away in Keychain Access.
    mac.trusted.store(false, Ordering::SeqCst);
    assert_eq!(https.look_again().await.state, LocalHttpsState::NeedsTrust);
    assert_eq!(vixen.told(), ["plain"]);
    https.trust().await.unwrap();
    vixen.told();

    // `use_addresses` checks that the proxy still answers while apps move back.
    let status = https.switch(chosen(false, port), false).await.unwrap();
    assert_eq!((status.state, status.trusted), (LocalHttpsState::Off, false));
    assert_eq!(vixen.told(), ["plain"]);
    assert!(!mac.trusted.load(Ordering::SeqCst) && mac.keys.lock().unwrap().is_empty() && !folder.0.exists(), "nothing stays behind");
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

#[tokio::test]
async fn a_trust_that_does_not_work_is_said_and_still_taken_away() {
    let fixture = Fixture::new("unaccepted");
    let Fixture { mac, vixen, https, folder } = &fixture;
    let port = unused_port();
    https.switch(chosen(true, port), false).await.unwrap();
    mac.unaccepted.store(true, Ordering::SeqCst);
    assert!(https.trust().await.unwrap_err().contains("still doesn't accept"));
    assert_eq!(https.status().state, LocalHttpsState::NeedsTrust);
    assert!(vixen.told().is_empty(), "apps keep their plain addresses");

    // Refused the second time, what the first left is still known.
    mac.says_no.store(true, Ordering::SeqCst);
    assert!(https.trust().await.is_err());
    assert!(https.status().trusted);

    mac.says_no.store(false, Ordering::SeqCst);
    https.switch(chosen(false, port), false).await.unwrap();
    assert!(!mac.trusted.load(Ordering::SeqCst) && !folder.0.exists(), "nothing stays behind");
}

#[test]
fn the_default_keychain_is_read_from_what_macos_prints() {
    assert_eq!(authority::keychain_in("    \"/Users/ann lee/Library/Keychains/login.keychain-db\"\n").as_deref(), Some("/Users/ann lee/Library/Keychains/login.keychain-db"));
    assert_eq!(authority::keychain_in("\n"), None);
}

#[tokio::test]
async fn a_trust_macos_keeps_can_be_removed_later() {
    let fixture = Fixture::new("keeps");
    let port = unused_port();
    fixture.https.switch(chosen(true, port), false).await.unwrap();
    fixture.https.trust().await.unwrap();
    fixture.mac.says_no.store(true, Ordering::SeqCst);
    assert!(fixture.https.switch(chosen(false, port), false).await.unwrap_err().contains("still trusts"));
    let status = fixture.https.status();
    assert_eq!((status.on, status.state, status.trusted), (false, LocalHttpsState::Off, true), "it's off, and says what's left");
    assert_eq!(fixture.vixen.told().last().unwrap(), "plain");
    assert_eq!(fixture.mac.keys.lock().unwrap().len(), 1);

    fixture.mac.says_no.store(false, Ordering::SeqCst);
    let status = fixture.https.remove_trust().await.unwrap();
    assert_eq!((status.state, status.trusted, status.problem), (LocalHttpsState::Off, false, None));
    assert!(!fixture.folder.0.exists());
}

#[tokio::test]
async fn a_taken_port_an_older_macos_or_a_lost_key_leaves_apps_their_plain_addresses() {
    let fixture = Fixture::new("failures");
    let Fixture { mac, vixen, https, .. } = &fixture;
    mac.trusted.store(true, Ordering::SeqCst);
    // On every address, which would leave 127.0.0.1 free to take.
    let other = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let port = other.local_addr().unwrap().port();
    let status = https.switch(chosen(true, port), false).await.unwrap();
    assert!(status.state == LocalHttpsState::Failed && status.problem.as_ref().unwrap().contains(&port.to_string()), "{status:?}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok(), "the other program keeps it");
    drop(other);
    assert_eq!(https.look_again().await.state, LocalHttpsState::InUse, "and it's used once it's free");

    vixen.runs("cart", 8105);
    let status = https.switch(chosen(true, 8105), false).await.unwrap();
    assert!(status.problem.unwrap().contains("your apps has port 8105"));
    assert_eq!(*vixen.given.lock().unwrap(), None);

    mac.older.store(true, Ordering::SeqCst);
    let status = https.switch(chosen(true, unused_port()), false).await.unwrap();
    assert!(status.state == LocalHttpsState::Failed && status.problem.as_ref().unwrap().contains("Chrome and Firefox"), "{status:?}");
    assert_eq!(*vixen.given.lock().unwrap(), None);

    mac.older.store(false, Ordering::SeqCst);
    mac.keys.lock().unwrap().clear();
    let status = https.switch(chosen(true, unused_port()), false).await.unwrap();
    assert!(status.state == LocalHttpsState::Failed && status.problem.as_ref().unwrap().contains("isn't in the Keychain"), "{status:?}");
    assert_eq!(*vixen.given.lock().unwrap(), None);
}

#[tokio::test]
async fn switching_on_and_off_at_once_ends_as_the_last_one_says() {
    let fixture = Fixture::new("at-once");
    fixture.mac.trusted.store(true, Ordering::SeqCst);
    let port = unused_port();
    for on in [true, false] {
        let (one, other) = (fixture.https.clone(), fixture.https.clone());
        // Started in this order, and each waits for the one before.
        let (first, second) = tokio::join!(one.switch(chosen(!on, port), false), other.switch(chosen(on, port), false));
        assert!(first.is_ok() && second.is_ok());
        fixture.https.look_again().await;
        let status = fixture.https.status();
        assert_eq!(status.on, on);
        assert_eq!(fixture.vixen.saved.lock().unwrap().as_ref().unwrap().on, on);
        assert_eq!(fixture.vixen.given.lock().unwrap().is_some(), on);
        assert_eq!(TcpStream::connect(("127.0.0.1", port)).await.is_ok(), on, "the proxy runs only while it's on");
    }
}

#[tokio::test]
async fn quitting_stops_the_proxy_and_keeps_the_choice_for_the_next_start() {
    let fixture = Fixture::new("quit");
    fixture.mac.trusted.store(true, Ordering::SeqCst);
    let port = unused_port();
    fixture.https.switch(chosen(true, port), false).await.unwrap();
    fixture.vixen.told();
    fixture.https.stop_now();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(std::time::Instant::now() < deadline, "the proxy still answers");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fixture.vixen.told().is_empty(), "apps keep their addresses for the next start");
    *fixture.vixen.given.lock().unwrap() = None;

    let chosen = fixture.vixen.saved.lock().unwrap().clone().unwrap();
    let next = LocalHttps::new(fixture.folder.0.clone(), fixture.mac.clone(), fixture.vixen.clone(), chosen);
    next.start().await;
    assert_eq!(next.status().state, LocalHttpsState::InUse);
}

#[tokio::test]
async fn several_browsers_at_once_get_one_certificate_for_a_name() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let vixen = Arc::new(PretendVixen::default());
    vixen.runs("busy", app(|_| ASKED.fetch_add(1, Ordering::SeqCst).to_string()).await);
    let (proxy, _, _folder) = proxy("busy", &vixen).await;
    let asking: Vec<_> = (0..8)
        .map(|_| {
            let port = proxy.port;
            tokio::spawn(async move {
                let mut stream = connect(port, "busy.localhost").await;
                stream.write_all(b"GET / HTTP/1.1\r\nHost: busy.localhost\r\n\r\n").await.unwrap();
                head(&mut stream).await;
                stream.get_ref().peer_certificate().unwrap().unwrap().to_der().unwrap()
            })
        })
        .collect();
    let mut shown = Vec::new();
    for asked in asking {
        shown.push(asked.await.unwrap());
    }
    shown.dedup();
    assert_eq!((shown.len(), ASKED.load(Ordering::SeqCst)), (1, 8));
}

#[test]
fn settings_from_before_https_addresses_have_them_off_on_the_usual_port() {
    let saved: LocalHttpsSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(saved, LocalHttpsSettings { on: false, port: 8443, test_names: false });
}

/// A Mac with names under `.test` in use.
async fn with_test_names(name: &str) -> (Fixture, LocalHttpsSettings) {
    let fixture = Fixture::new(name);
    fixture.mac.trusted.store(true, Ordering::SeqCst);
    let wanted = LocalHttpsSettings { on: true, port: unused_port(), test_names: true };
    let status = fixture.https.switch(wanted.clone(), false).await.unwrap();
    assert_eq!((status.state, status.test_names, status.names_left), (LocalHttpsState::InUse, true, false), "{status:?}");
    (fixture, wanted)
}

#[tokio::test]
async fn names_under_test_need_no_port_and_the_password_once_and_leave_nothing_when_off() {
    let (fixture, wanted) = with_test_names("test-names").await;
    let Fixture { mac, vixen, https, folder } = &fixture;
    assert_eq!(*vixen.given.lock().unwrap(), Some(mac.usual_port()));
    vixen.runs("cart", app(|head| head).await);
    let certificate = std::fs::read_to_string(folder.0.join("authority.pem")).unwrap();
    let here = std::net::SocketAddr::from(([127, 0, 0, 1], mac.usual_port()));
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("tenant.cart.test", here)
        .add_root_certificate(reqwest::Certificate::from_pem(certificate.as_bytes()).unwrap())
        .build()
        .unwrap();
    // As on port 443, where a browser leaves the port out.
    let asked = |scheme: &str| client.get(format!("{scheme}://tenant.cart.test:{}/x", here.port())).header("host", "tenant.cart.test").send();
    let answer = asked("https").await.unwrap().text().await.unwrap();
    assert!(answer.contains("host: tenant.cart.test\r\n") && answer.contains("x-forwarded-host: tenant.cart.test\r\n"), "{answer}");
    assert_eq!(asked("http").await.unwrap().headers()["location"], "https://tenant.cart.test/x");

    https.switch(wanted, false).await.unwrap();
    let next = LocalHttps::new(folder.0.clone(), mac.clone(), vixen.clone(), vixen.saved.lock().unwrap().clone().unwrap());
    https.stop_now();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while next.status().state != LocalHttpsState::InUse {
        assert!(std::time::Instant::now() < deadline, "{:?}", next.status());
        *vixen.given.lock().unwrap() = None;
        next.start().await;
    }
    assert_eq!(mac.asked.load(Ordering::SeqCst), 1, "the next start doesn't ask again");

    let status = next.switch(LocalHttpsSettings { on: false, port: 8443, test_names: true }, false).await.unwrap();
    assert!(!status.test_names && !status.names_left, "{status:?}");
    assert!(mac.names_file().is_none() && !folder.0.exists() && !folder.0.with_extension("names").exists());
    assert!(TcpStream::connect(here).await.is_err());
}

#[tokio::test]
async fn names_under_test_stay_with_whoever_has_them() {
    let fixture = Fixture::new("test-blocked");
    let Fixture { mac, vixen, https, .. } = &fixture;
    mac.trusted.store(true, Ordering::SeqCst);
    let localhost = chosen(true, unused_port());
    https.switch(localhost.clone(), false).await.unwrap();
    let wanted = LocalHttpsSettings { test_names: true, ..localhost.clone() };
    let refused = async |why: &str, replace: bool| {
        let error = https.switch(wanted.clone(), replace).await.unwrap_err();
        assert!(error.contains(why), "{error}");
        assert_eq!((https.status().state, vixen.given.lock().unwrap().is_some()), (LocalHttpsState::InUse, true), "the addresses in use stay");
        assert_eq!(vixen.saved.lock().unwrap().clone(), Some(localhost.clone()));
    };

    mac.herd.store(true, Ordering::SeqCst);
    refused("Herd is installed", true).await;
    assert!(https.status().test_problem.is_some());
    mac.herd.store(false, Ordering::SeqCst);

    *mac.file.lock().unwrap() = Some("nameserver 127.0.0.1\n".into());
    mac.answered.store(true, Ordering::SeqCst);
    refused("Another program on this Mac answers", true).await;
    mac.answered.store(false, Ordering::SeqCst);

    let other = std::net::TcpListener::bind(("127.0.0.1", mac.usual_port())).unwrap();
    refused("Another program uses port", true).await;
    drop(other);

    refused("replace it", false).await;
    assert!(https.status().replaces_names);
    assert_eq!(mac.asked.load(Ordering::SeqCst), 0, "the password is never asked for nothing");
    mac.says_no.store(true, Ordering::SeqCst);
    refused("wasn't changed", true).await;
    assert_eq!(mac.names_file().unwrap(), "nameserver 127.0.0.1\n");
    mac.says_no.store(false, Ordering::SeqCst);
    assert!(https.switch(wanted.clone(), true).await.unwrap().test_names);
}

#[tokio::test]
async fn tasks_go_back_to_localhost_once_herd_is_installed() {
    let (fixture, wanted) = with_test_names("test-herd").await;
    let Fixture { mac, vixen, https, folder } = &fixture;
    mac.herd.store(true, Ordering::SeqCst);
    let status = https.look_again().await;
    assert_eq!((status.state, status.test_names, status.names_left), (LocalHttpsState::InUse, false, true));
    assert_eq!((*vixen.given.lock().unwrap(), mac.asked.load(Ordering::SeqCst)), (Some(wanted.port), 1), "looking never asks for the password");
    assert!(TcpStream::connect(("127.0.0.1", mac.usual_port())).await.is_err(), "its port is free for Herd");
    assert_eq!(vixen.saved.lock().unwrap().clone(), Some(chosen(true, wanted.port)));
    https.stop_now();
    *vixen.given.lock().unwrap() = None;

    // The next start asks to take the file away, so Herd can have it.
    let next = LocalHttps::new(folder.0.clone(), mac.clone(), vixen.clone(), chosen(false, wanted.port));
    next.start().await;
    assert!(mac.names_file().is_none() && !next.status().names_left);

    // And when Herd wrote its own by then, that one is left alone.
    let (fixture, _) = with_test_names("test-herd-wrote").await;
    fixture.mac.herd.store(true, Ordering::SeqCst);
    *fixture.mac.file.lock().unwrap() = Some("nameserver 127.0.0.1\n".into());
    fixture.https.look_again().await;
    let status = fixture.https.switch(chosen(false, 8443), false).await.unwrap();
    assert!(!status.names_left && fixture.mac.names_file().is_some());
    assert_eq!(fixture.mac.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_file_macos_keeps_can_be_removed_later() {
    let (fixture, wanted) = with_test_names("test-keeps").await;
    let Fixture { mac, vixen, https, .. } = &fixture;
    mac.says_no.store(true, Ordering::SeqCst);
    assert!(https.switch(chosen(true, wanted.port), false).await.unwrap_err().contains("still sends"));
    let status = https.status();
    assert_eq!((status.state, status.test_names, status.names_left), (LocalHttpsState::InUse, false, true), "tasks moved all the same");
    assert_eq!(*vixen.given.lock().unwrap(), Some(wanted.port));
    mac.says_no.store(false, Ordering::SeqCst);
    assert!(!https.remove_names().await.unwrap().names_left);
    assert!(mac.names_file().is_none());
}

#[tokio::test]
async fn a_port_on_every_address_is_still_only_reached_from_this_mac() {
    let folder = Folder::new("inside");
    let certificates = Certificates::new(Authority::open(&folder.0, &PretendMac::default()).unwrap()).unwrap();
    let proxy = Proxy::start(Place { port: 0, ending: TEST, low: true }, certificates, Arc::new(PretendVixen::default())).await.unwrap();
    assert!(TcpStream::connect(("127.0.0.1", proxy.port)).await.is_ok());
    // The address other computers know this Mac by, if it's on a network: nothing is sent to find
    // it. macOS keeps this connection inside the Mac, so it gets as far as the proxy's own check.
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let Ok(outside) = socket.connect("192.0.2.1:9").and_then(|()| socket.local_addr()) else { return };
    let Ok(mut stream) = TcpStream::connect((outside.ip(), proxy.port)).await else { return };
    let _ = stream.write_all(b"GET / HTTP/1.1\r\nHost: fix-login.test\r\n\r\n").await;
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut answer)).await.expect("it's hung up on");
    assert!(answer.is_empty(), "{}", String::from_utf8_lossy(&answer));
}

/// An app with a page that signs in with a secure cookie, and says what comes back over a WebSocket.
async fn shop(name: &'static str) -> u16 {
    use base64::Engine;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let head = head(&mut stream).await;
                let header =
                    |wanted: &str| head.lines().filter_map(|line| line.split_once(": ")).find(|(key, _)| key.eq_ignore_ascii_case(wanted)).map(|(_, value)| value.to_string());
                if let Some(key) = header("sec-websocket-key") {
                    let accepted = sha1_smol::Sha1::from(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")).digest().bytes();
                    let accepted = base64::engine::general_purpose::STANDARD.encode(accepted);
                    let answer = format!("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accepted}\r\n\r\n");
                    stream.write_all(answer.as_bytes()).await.unwrap();
                    // One unmasked text message.
                    stream.write_all(&[&[0x81, 10][..], b"hot reload"].concat()).await.unwrap();
                    let _ = stream.read_u8().await;
                    return;
                }
                let (cookies, signs_in) = (header("cookie").unwrap_or_else(|| "none".into()), head.starts_with("GET /sign-in "));
                let body = format!(
                    "<title>{name}</title><p>Cookies: {cookies}</p><p id=\"socket\"></p><script>
                     document.title += isSecureContext ? ' secure' : ' insecure';
                     new WebSocket(`wss://${{location.host}}/hmr`).onmessage = (event) => (document.getElementById('socket').textContent = `Socket: ${{event.data}}`);</script>"
                );
                let cookie = if signs_in { format!("Set-Cookie: __Host-who={name}; Path=/; Secure; HttpOnly\r\n") } else { String::new() };
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{cookie}Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    port
}

#[tokio::test]
#[ignore = "starts a real browser: npm run test:browser"]
async fn real_browser_opens_tasks_apps_over_https_and_still_refuses_other_certificates() {
    let vixen = Arc::new(PretendVixen::default());
    vixen.runs("cart", shop("cart").await);
    vixen.runs("login", shop("login").await);
    let folder = Folder::new("chrome");
    let certificates = Certificates::new(Authority::open(&folder.0, &PretendMac::default()).unwrap()).unwrap();
    let pin = certificates.pin().unwrap();
    let ours = Proxy::start(ANYWHERE, certificates, vixen.clone()).await.unwrap();
    // The same names, from an authority this browser wasn't told of.
    let (other, _, _other_folder) = proxy("chrome-other", &vixen).await;

    let browser = crate::browser::tests::real_browser();
    let url = |name: &str, path: &str| format!("https://{name}.localhost:{}{path}", ours.port);
    let before = browser.tab("agent-1").await.unwrap();
    assert!(before.open(&url("cart", "/")).await.is_err(), "not before it's told");

    browser.accept_key(Some(pin)).await;
    let tab = browser.tab("agent-1").await.unwrap();
    tab.open(&url("cart", "/sign-in")).await.unwrap();
    let mut page = tab.open(&url("cart", "/")).await.unwrap();
    assert!(page.contains("cart secure") && page.contains("Cookies: __Host-who=cart"), "a secure cookie is kept: {page}");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !page.contains("Socket: hot reload") {
        assert!(std::time::Instant::now() < deadline, "no WebSocket: {page}");
        page = tab.snapshot().await.unwrap();
    }
    let page = tab.open(&url("login", "/")).await.unwrap();
    assert!(page.contains("Cookies: none"), "another task's app never sees it: {page}");
    let page = tab.open(&url("tenant.cart", "/")).await.unwrap();
    assert!(page.contains("cart secure"), "{page}");

    let refused = tab.open(&format!("https://cart.localhost:{}/", other.port)).await;
    assert!(refused.as_ref().is_err_and(|error| error.contains("CERT")), "{refused:?}");
    browser.stop().await;
}

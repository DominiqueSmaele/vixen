//! The webhook catcher end to end: a fake tunnel program that prints an address the way the
//! real ones do, apps that are small HTTP servers on this Mac, and requests sent to the
//! catcher as the tunnel would. Nothing goes over the internet.

use super::*;
use crate::hub::http::{self, Request, Response};
use std::os::unix::fs::PermissionsExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PUBLIC: &str = "https://dense-quiet-river-fox.trycloudflare.com";

struct FakeHost {
    settings: Mutex<TunnelSettings>,
    /// The fake program, under whichever name is asked for.
    program: PathBuf,
    keys: Mutex<HashMap<&'static str, String>>,
    targets: Mutex<Vec<Target>>,
    statuses: Mutex<Vec<TunnelState>>,
    /// How often the catcher looked at every app or searched for programs.
    lookups: std::sync::atomic::AtomicUsize,
}

impl Host for FakeHost {
    fn settings(&self) -> TunnelSettings {
        self.settings.lock().unwrap().clone()
    }
    fn key(&self, provider: Provider) -> Option<String> {
        self.keys.lock().unwrap().get(provider.program()).cloned()
    }
    fn find_program(&self, _name: &str) -> Option<PathBuf> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        Some(self.program.clone())
    }
    fn program_env(&self) -> Vec<(String, String)> {
        vec![("PATH".into(), "/usr/bin:/bin".into()), ("LOGIN_SHELL_MARK".into(), "from the login shell".into())]
    }
    fn targets(&self) -> Vec<Target> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        self.targets.lock().unwrap().clone()
    }
    fn changed(&self, status: &WebhookStatus) {
        self.statuses.lock().unwrap().push(status.state);
    }
    fn received(&self, _webhook: &WebhookSummary) {}
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vixen-webhooks-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A program that does what `script` says, standing in for a tunnel's.
fn program(dir: &std::path::Path, script: &str) -> PathBuf {
    let path = dir.join("tunnel");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Like cloudflared: the address in a box on stderr, then it keeps running.
fn cloudflared(dir: &std::path::Path) -> PathBuf {
    program(dir, &format!("echo 'INF Requesting new quick Tunnel on trycloudflare.com...' >&2\necho 'INF |  {PUBLIC}   |' >&2\nexec sleep 600"))
}

fn target(id: &str, app_url: Result<String, String>, env_file: Option<PathBuf>, add_key: bool) -> Target {
    Target { id: id.into(), label: id.trim_start_matches("agent:").trim_start_matches("project:").into(), project: "Shop".into(), app_url, env_file, add_key }
}

fn catcher(dir: &std::path::Path, program: PathBuf, targets: Vec<Target>) -> (Arc<Webhooks>, Arc<FakeHost>) {
    let host = Arc::new(FakeHost {
        settings: Mutex::new(TunnelSettings::default()),
        program,
        keys: Mutex::new(HashMap::new()),
        targets: Mutex::new(targets),
        statuses: Mutex::new(Vec::new()),
        lookups: std::sync::atomic::AtomicUsize::new(0),
    });
    (Webhooks::new(&dir.join("data"), host.clone(), 0, 100), host)
}

/// An app that writes down what it gets and answers 200 with "OK".
async fn app() -> (String, Arc<Mutex<Vec<Request>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let got = Arc::new(Mutex::new(Vec::new()));
    let seen = got.clone();
    tokio::spawn(http::serve(listener, move |request: Request| {
        let seen = seen.clone();
        async move {
            seen.lock().unwrap().push(request);
            Response::text(200, "OK")
        }
    }));
    (url, got)
}

/// Send `raw` to the catcher as the tunnel would, and read the whole answer.
async fn send(port: u16, raw: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

fn mollie(path: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nhost: dense-quiet-river-fox.trycloudflare.com\r\ncontent-type: application/x-www-form-urlencoded\r\nuser-agent: Mollie HTTP client\r\ncontent-length: 16\r\nconnection: close\r\n\r\nid=tr_WDqYK6vllg"
    )
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn token_in(url: &str) -> String {
    url.rsplit('/').next().unwrap().to_string()
}

#[tokio::test]
async fn switching_on_gives_each_app_a_public_address_and_keeps_it_in_their_env_files() {
    let dir = folder("addresses");
    let agent_env = dir.join("agent.env");
    std::fs::write(&agent_env, "APP_URL=http://127.0.0.1:8101\n").unwrap();
    let own_env = dir.join("own.env");
    std::fs::write(&own_env, "APP_URL=https://shop.test\nVIXEN_WEBHOOK_URL=\n").unwrap();
    let untouched_env = dir.join("blog.env");
    std::fs::write(&untouched_env, "APP_URL=https://blog.test\n").unwrap();
    let targets = vec![
        target("agent:fix-checkout", Ok("http://127.0.0.1:8101".into()), Some(agent_env.clone()), true),
        target("project:shop", Ok("https://shop.test".into()), Some(own_env.clone()), false),
        target("project:blog", Ok("https://blog.test".into()), Some(untouched_env.clone()), false),
    ];
    let (webhooks, host) = catcher(&dir, cloudflared(&dir), targets);

    let status = webhooks.switch_on().await.unwrap();

    assert_eq!(status.state, TunnelState::On);
    assert_eq!(status.url.as_deref(), Some(PUBLIC));
    let agent_url = status.targets[0].url.clone().unwrap();
    assert!(agent_url.starts_with(&format!("{PUBLIC}/")), "{agent_url}");
    assert_ne!(token_in(&agent_url), token_in(status.targets[1].url.as_deref().unwrap()), "each app has its own address");
    assert_eq!(webhooks.url_for("agent:fix-checkout").as_deref(), Some(agent_url.as_str()));
    let agent_text = std::fs::read_to_string(&agent_env).unwrap();
    assert!(agent_text.contains(&format!("VIXEN_WEBHOOK_URL={agent_url}")), "{agent_text}");
    let own_text = std::fs::read_to_string(&own_env).unwrap();
    assert!(own_text.contains(&format!("VIXEN_WEBHOOK_URL={}", status.targets[1].url.as_deref().unwrap())), "the key the user added is kept up to date: {own_text}");
    assert_eq!(std::fs::read_to_string(&untouched_env).unwrap(), "APP_URL=https://blog.test\n", "a project's own .env only changes once it has the key");
    assert_eq!(host.statuses.lock().unwrap().last(), Some(&TunnelState::On));

    let reopened = Webhooks::new(&dir.join("data"), host.clone(), 0, 100);
    assert_eq!(reopened.token_for("agent:fix-checkout"), token_in(&agent_url), "an app keeps its address across a restart");
    webhooks.switch_off();
}

#[tokio::test]
async fn a_webhook_reaches_its_app_as_sent_and_is_kept_with_the_apps_answer() {
    let dir = folder("deliver");
    let (app_url, got) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url.clone()), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());

    let answer = send(status.port, &mollie(&format!("/{token}/webhooks/mollie?testmode=true&a=b%20c"))).await;

    assert!(answer.starts_with("HTTP/1.1 200"), "the provider gets the app's answer: {answer}");
    assert!(answer.ends_with("OK"), "{answer}");
    {
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].method, "POST");
        assert_eq!(got[0].target, "/webhooks/mollie?testmode=true&a=b%20c", "the path and query arrive as sent, without the token");
        assert_eq!(got[0].body, b"id=tr_WDqYK6vllg");
        assert_eq!(got[0].header("content-type"), Some("application/x-www-form-urlencoded"));
        assert_eq!(got[0].header("user-agent"), Some("Mollie HTTP client"));
    }
    let kept = webhooks.store.list();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].target, "agent:fix-checkout");
    assert_eq!(kept[0].path, "/webhooks/mollie?testmode=true&a=b%20c");
    assert_eq!(kept[0].status, Some(200));
    assert_eq!(webhooks.store.detail(&kept[0].id).unwrap().response_body, "OK");

    let replay = webhooks.replay(&kept[0].id).await.unwrap();
    assert_eq!(replay.replay_of.as_deref(), Some(kept[0].id.as_str()));
    assert_eq!(replay.status, Some(200));
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "the replay reached the app");
    assert_eq!(got[1].body, b"id=tr_WDqYK6vllg");
    assert_eq!(got[1].target, "/webhooks/mollie?testmode=true&a=b%20c");
    drop(got);
    webhooks.switch_off();
}

#[tokio::test]
async fn requests_without_a_known_token_are_turned_away_and_not_kept() {
    let dir = folder("strangers");
    let (app_url, got) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();

    for path in ["/", "/wp-login.php", "/webhooks/mollie", "/0123456789abcdef0123456789abcdef/x"] {
        let answer = send(status.port, &mollie(path)).await;
        assert!(answer.starts_with("HTTP/1.1 404"), "{path}: {answer}");
    }
    assert!(got.lock().unwrap().is_empty(), "nothing reached the app");
    assert!(webhooks.store.list().is_empty());
    webhooks.switch_off();
}

#[tokio::test]
async fn a_webhook_for_an_app_that_isnt_answering_is_kept_with_the_reason() {
    let dir = folder("down");
    // A port nothing listens on: bound, then let go.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let targets =
        vec![target("agent:fix-checkout", Ok(format!("http://127.0.0.1:{free}")), None, true), target("project:blog", Err("Its .env has no APP_URL.".into()), None, false)];
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), targets);
    let status = webhooks.switch_on().await.unwrap();

    let answer = send(status.port, &mollie(&format!("/{}/webhooks/mollie", token_in(status.targets[0].url.as_deref().unwrap())))).await;
    assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
    let answer = send(status.port, &mollie(&format!("/{}/webhooks/mollie", token_in(status.targets[1].url.as_deref().unwrap())))).await;
    assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");

    let kept = webhooks.store.list();
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].error.as_deref(), Some("Its .env has no APP_URL."));
    assert!(kept[1].error.as_deref().unwrap().starts_with(&format!("Nothing answers at http://127.0.0.1:{free}.")), "{:?}", kept[1].error);
    assert_eq!(kept[1].status, None);
    webhooks.switch_off();
}

#[tokio::test]
async fn ngrok_gets_its_key_from_the_environment_and_a_failing_tunnel_says_why() {
    let dir = folder("ngrok");
    let script = r#"if [ "$NGROK_AUTHTOKEN" = "2abc" ]; then
  echo '{"lvl":"info","msg":"started tunnel","url":"https://a1b2.ngrok-free.app"}'
  exec sleep 600
fi
printf '%s\n' '{"err":"authentication failed: The authtoken you specified is invalid.\n\nERR_NGROK_107","lvl":"eror","msg":"failed to reconnect session"}'
exit 1"#;
    let (webhooks, host) = catcher(&dir, program(&dir, script), vec![]);
    host.settings.lock().unwrap().provider = Provider::Ngrok;

    let error = webhooks.switch_on().await.unwrap_err();
    assert_eq!(error, "ngrok stopped: authentication failed: The authtoken you specified is invalid. Check Settings > Webhooks, then switch it on again.");
    assert_eq!(webhooks.status().state, TunnelState::Failed);
    assert_eq!(webhooks.status().error.as_deref(), Some(error.as_str()));

    host.keys.lock().unwrap().insert("ngrok", "2abc".into());
    let status = webhooks.switch_on().await.unwrap();
    assert_eq!(status.url.as_deref(), Some("https://a1b2.ngrok-free.app"));
    assert_eq!(status.provider, Provider::Ngrok);
    assert_eq!(status.error, None);
    webhooks.switch_off();
}

#[tokio::test]
async fn switching_off_stops_the_tunnels_program_and_forgets_the_address() {
    let dir = folder("off");
    let (webhooks, host) = catcher(&dir, cloudflared(&dir), vec![]);
    webhooks.switch_on().await.unwrap();
    let pid = webhooks.run.lock().unwrap().pid.unwrap();
    assert!(crate::process::alive(pid));

    webhooks.switch_off();

    let status = webhooks.status();
    assert_eq!(status.state, TunnelState::Off);
    assert_eq!(status.url, None);
    assert_eq!(webhooks.url_for("agent:any"), None);
    wait_until(|| !crate::process::alive(pid)).await;
    // The program ending after it was switched off isn't a failure.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(webhooks.status().state, TunnelState::Off);
    assert_eq!(host.statuses.lock().unwrap().last(), Some(&TunnelState::Off));
}

#[tokio::test]
async fn a_wait_gets_the_webhook_that_arrives_and_the_next_wait_the_one_after() {
    let dir = folder("wait");
    let (app_url, _) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());

    let waiting = {
        let webhooks = webhooks.clone();
        tokio::spawn(async move { webhooks.wait(Duration::from_secs(10), |webhook| webhook.path.contains("mollie")).await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    send(status.port, &mollie(&format!("/{token}/webhooks/mollie"))).await;
    let first = waiting.await.unwrap().expect("the webhook that arrived");
    assert_eq!(first.path, "/webhooks/mollie");

    assert!(webhooks.wait(Duration::from_millis(200), |_| true).await.is_none(), "a webhook a wait returned isn't returned again");
    webhooks.switch_off();
}

#[tokio::test]
async fn the_tunnel_runs_in_the_login_shells_environment_not_vixens() {
    let dir = folder("login-env");
    // Opened from Finder, Vixen's own environment lacks what the login shell sets up.
    let script = format!(
        "if [ \"$LOGIN_SHELL_MARK\" != 'from the login shell' ] || [ -n \"$CARGO_PKG_NAME\" ]; then echo 'ERR not the login shell' >&2; exit 1; fi\necho 'INF |  {PUBLIC}   |' >&2\nexec sleep 600"
    );
    let (webhooks, _) = catcher(&dir, program(&dir, &script), vec![]);
    let status = webhooks.switch_on().await.unwrap();
    assert_eq!(status.url.as_deref(), Some(PUBLIC));
    webhooks.switch_off();
}

#[tokio::test]
async fn a_request_with_a_method_no_http_client_sends_is_turned_away_and_not_kept() {
    let dir = folder("bad-method");
    let (app_url, got) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());

    let answer = send(status.port, &mollie(&format!("/{token}/webhooks/mollie")).replacen("POST", "POST;rm", 1)).await;

    assert!(answer.starts_with("HTTP/1.1 405"), "{answer}");
    assert!(got.lock().unwrap().is_empty(), "nothing reached the app");
    assert!(webhooks.store.list().is_empty(), "nothing was kept");
    webhooks.switch_off();
}

#[tokio::test]
async fn a_tunnel_that_never_gives_an_address_is_stopped_and_shown_as_failed() {
    let dir = folder("timeout");
    let script = "echo 'INF Requesting new quick Tunnel...' >&2\nexec sleep 600";
    let (_, host) = catcher(&dir, program(&dir, script), vec![]);
    let webhooks = Webhooks::open(&dir.join("data"), host.clone(), 0, 100, Duration::from_secs(2));

    let starting = {
        let webhooks = webhooks.clone();
        tokio::spawn(async move { webhooks.switch_on().await })
    };
    wait_until(|| webhooks.run.lock().unwrap().pid.is_some()).await;
    let pid = webhooks.run.lock().unwrap().pid.unwrap();
    let error = starting.await.unwrap().unwrap_err();

    assert!(error.starts_with("Cloudflare Tunnel didn't give an address within"), "{error}");
    let status = webhooks.status();
    assert_eq!(status.state, TunnelState::Failed);
    assert_eq!(status.error.as_deref(), Some(error.as_str()));
    wait_until(|| !crate::process::alive(pid)).await;
    // Its program ending after the timeout doesn't replace the reason.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(webhooks.status().error.as_deref(), Some(error.as_str()));
    assert_eq!(host.statuses.lock().unwrap().last(), Some(&TunnelState::Failed));
}

#[tokio::test]
async fn switching_on_twice_at_once_leaves_one_tunnel_running() {
    let dir = folder("twice");
    let pids = dir.join("pids");
    let script = format!("echo $$ >> '{}'\necho 'INF |  {PUBLIC}   |' >&2\nexec sleep 600", pids.display());
    let (webhooks, _) = catcher(&dir, program(&dir, &script), vec![]);

    let (first, second) = tokio::join!(webhooks.switch_on(), webhooks.switch_on());
    assert!(first.is_ok() && second.is_ok());

    // A program stopped before it wrote its pid down isn't running either.
    let started = || -> Vec<u32> { std::fs::read_to_string(&pids).unwrap_or_default().lines().filter_map(|line| line.trim().parse().ok()).collect() };
    let tracked = webhooks.run.lock().unwrap().pid.unwrap();
    wait_until(|| started().contains(&tracked) && started().into_iter().filter(|pid| crate::process::alive(*pid)).count() == 1).await;
    assert!(crate::process::alive(tracked), "the one still running is the one Vixen knows about");
    webhooks.switch_off();
    wait_until(|| !crate::process::alive(tracked)).await;
}

#[tokio::test]
async fn a_new_address_turns_the_old_one_away_and_reaches_the_env_file() {
    let dir = folder("renew");
    let (app_url, got) = app().await;
    let env_file = dir.join("agent.env");
    std::fs::write(&env_file, "APP_URL=http://127.0.0.1:8101\n").unwrap();
    let (webhooks, host) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), Some(env_file.clone()), true)]);
    let status = webhooks.switch_on().await.unwrap();
    let old = token_in(status.targets[0].url.as_deref().unwrap());

    webhooks.renew("agent:fix-checkout");

    let new_url = webhooks.url_for("agent:fix-checkout").unwrap();
    let new = token_in(&new_url);
    assert_ne!(new, old);
    assert!(send(status.port, &mollie(&format!("/{old}/webhooks/mollie"))).await.starts_with("HTTP/1.1 404"), "the old address is turned away");
    assert!(send(status.port, &mollie(&format!("/{new}/webhooks/mollie"))).await.starts_with("HTTP/1.1 200"), "the new one reaches the app");
    assert_eq!(got.lock().unwrap().len(), 1);
    assert!(std::fs::read_to_string(&env_file).unwrap().contains(&format!("VIXEN_WEBHOOK_URL={new_url}")));
    assert_eq!(host.statuses.lock().unwrap().last(), Some(&TunnelState::On), "the view hears of it");
    let reopened = Webhooks::new(&dir.join("data"), host.clone(), 0, 100);
    assert_eq!(reopened.token_for("agent:fix-checkout"), new, "the new token is saved");
    webhooks.switch_off();
}

#[tokio::test]
async fn switching_off_while_the_tunnel_starts_stops_it_without_an_error() {
    let dir = folder("cancel");
    let script = "echo 'INF Requesting new quick Tunnel...' >&2\nexec sleep 600";
    let (webhooks, _) = catcher(&dir, program(&dir, script), vec![]);

    let starting = {
        let webhooks = webhooks.clone();
        tokio::spawn(async move { webhooks.switch_on().await })
    };
    wait_until(|| webhooks.run.lock().unwrap().pid.is_some()).await;
    let pid = webhooks.run.lock().unwrap().pid.unwrap();
    webhooks.switch_off();

    let status = starting.await.unwrap().expect("switching off isn't a failure");
    assert_eq!(status.state, TunnelState::Off);
    assert_eq!(status.error, None);
    wait_until(|| !crate::process::alive(pid)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(webhooks.status().state, TunnelState::Off, "its program ending afterwards changes nothing");
    assert_eq!(webhooks.status().error, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waits_at_once_never_get_the_same_webhook_and_forget_deleted_ones() {
    let dir = folder("wait-race");
    let (app_url, _) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());
    send(status.port, &mollie(&format!("/{token}/webhooks/mollie"))).await;

    let waits: Vec<_> = (0..8)
        .map(|_| {
            let webhooks = webhooks.clone();
            tokio::spawn(async move { webhooks.wait(Duration::from_millis(300), |_| true).await })
        })
        .collect();
    let mut got = Vec::new();
    for wait in waits {
        got.extend(wait.await.unwrap());
    }
    assert_eq!(got.len(), 1, "one wait gets it: {got:?}");

    webhooks.store.delete(&got[0].id);
    assert!(webhooks.wait(Duration::from_millis(10), |_| true).await.is_none());
    assert!(webhooks.waited.lock().unwrap().is_empty(), "a deleted webhook's id is let go");
    webhooks.switch_off();
}

#[tokio::test]
async fn an_address_whose_app_is_gone_is_turned_away_and_not_kept() {
    let dir = folder("gone");
    let (app_url, got) = app().await;
    let (webhooks, host) = catcher(&dir, cloudflared(&dir), vec![target("agent:archived", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());
    host.targets.lock().unwrap().clear();

    for _ in 0..3 {
        let answer = send(status.port, &mollie(&format!("/{token}/webhooks/mollie"))).await;
        assert!(answer.starts_with("HTTP/1.1 410"), "{answer}");
    }
    assert!(got.lock().unwrap().is_empty(), "nothing reached the app");
    assert!(webhooks.store.list().is_empty(), "nothing was kept");
    webhooks.switch_off();
}

#[tokio::test]
async fn a_stopped_tunnels_address_is_emptied_from_the_env_files_vixen_manages() {
    let dir = folder("blank");
    let agent_env = dir.join("agent.env");
    std::fs::write(&agent_env, "APP_URL=http://127.0.0.1:8101\n").unwrap();
    let own_env = dir.join("own.env");
    std::fs::write(&own_env, "APP_URL=https://shop.test\nVIXEN_WEBHOOK_URL=\n").unwrap();
    let targets = vec![
        target("agent:fix-checkout", Ok("http://127.0.0.1:8101".into()), Some(agent_env.clone()), true),
        target("project:shop", Ok("https://shop.test".into()), Some(own_env.clone()), false),
    ];
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), targets);
    let has_address = |file: &PathBuf| std::fs::read_to_string(file).unwrap().contains(&format!("VIXEN_WEBHOOK_URL={PUBLIC}/"));

    webhooks.switch_on().await.unwrap();
    assert!(has_address(&agent_env) && has_address(&own_env));
    webhooks.switch_off();
    let agent_text = std::fs::read_to_string(&agent_env).unwrap();
    assert!(agent_text.contains("VIXEN_WEBHOOK_URL=") && !has_address(&agent_env), "switched off: {agent_text}");
    assert!(has_address(&own_env), "a project's own .env is the user's to change");

    // The program dying is a failure, and empties it too.
    webhooks.switch_on().await.unwrap();
    assert!(has_address(&agent_env));
    let pid = webhooks.run.lock().unwrap().pid.unwrap();
    crate::process::signal_group(pid, libc::SIGKILL);
    wait_until(|| webhooks.status().state == TunnelState::Failed).await;
    assert!(!has_address(&agent_env), "failed: {}", std::fs::read_to_string(&agent_env).unwrap());
}

#[tokio::test]
async fn homebrew_installs_one_tunnel_at_a_time() {
    let dir = folder("install");
    let said = dir.join("brew-args");
    let gate = dir.join("go");
    let brew = dir.join("brew");
    std::fs::write(&brew, format!("#!/bin/sh\necho \"$@\" >> '{}'\nwhile [ ! -e '{}' ]; do sleep 0.05; done\n", said.display(), gate.display())).unwrap();
    std::fs::set_permissions(&brew, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![]);

    let first = {
        let (webhooks, brew) = (webhooks.clone(), brew.clone());
        tokio::spawn(async move { webhooks.install(&brew, Provider::Ngrok).await.map(|_| ()) })
    };
    wait_until(|| said.exists()).await;
    let second = webhooks.install(&brew, Provider::Cloudflared).await.map(|_| ());
    assert_eq!(second, Err("Homebrew is installing a tunnel already. Wait for it to finish.".into()));

    std::fs::write(&gate, "").unwrap();
    assert_eq!(first.await.unwrap(), Ok(()));
    assert_eq!(webhooks.install(&brew, Provider::Cloudflared).await.map(|_| ()), Ok(()), "the next install may go once the first is done");
    assert_eq!(std::fs::read_to_string(&said).unwrap(), "install --cask ngrok\ninstall cloudflared\n");
    assert!(webhooks.install(&brew, Provider::Expose).await.is_err(), "Expose comes through Composer");
}

#[tokio::test]
async fn the_provider_gets_the_apps_answer_even_when_vixen_cant_keep_the_webhook() {
    let dir = folder("full-disk");
    let (app_url, got) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());
    let caught = dir.join("data").join("caught");
    std::fs::set_permissions(&caught, std::fs::Permissions::from_mode(0o500)).unwrap();

    let answer = send(status.port, &mollie(&format!("/{token}/webhooks/mollie"))).await;
    std::fs::set_permissions(&caught, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert!(answer.starts_with("HTTP/1.1 200"), "the app handled it, so the provider mustn't send it again: {answer}");
    assert_eq!(got.lock().unwrap().len(), 1);
    assert!(webhooks.store.list().is_empty());
    webhooks.switch_off();
}

#[tokio::test]
async fn a_request_bigger_than_any_webhook_is_turned_away_and_not_kept() {
    let dir = folder("too-big");
    let (app_url, got) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());

    let head = format!("POST /{token}/webhooks/mollie HTTP/1.1\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", 2 * 1024 * 1024);
    let answer = send(status.port, &head).await;

    assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
    assert!(got.lock().unwrap().is_empty(), "nothing reached the app");
    assert!(webhooks.store.list().is_empty(), "nothing was kept");
    assert!(send(status.port, &mollie(&format!("/{token}/webhooks/mollie"))).await.starts_with("HTTP/1.1 200"), "a webhook of a normal size still goes through");
    webhooks.switch_off();
}

#[tokio::test]
async fn one_apps_addresses_are_found_without_looking_at_every_app() {
    let dir = folder("target-urls");
    let (webhooks, host) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok("http://127.0.0.1:8101".into()), None, true)]);
    assert_eq!(webhooks.target_urls("agent:fix-checkout"), (None, None), "off, and not listening yet");
    let status = webhooks.switch_on().await.unwrap();
    let view = &status.targets[0];

    host.lookups.store(0, Ordering::Relaxed);
    assert_eq!(webhooks.target_urls("agent:fix-checkout"), (view.url.clone(), view.local_url.clone()));
    assert_eq!(host.lookups.load(Ordering::Relaxed), 0);
    webhooks.switch_off();
    assert_eq!(webhooks.target_urls("agent:fix-checkout").0, None);
}

#[tokio::test]
async fn a_tunnel_that_loses_its_connection_and_keeps_retrying_is_shown_as_failed() {
    let dir = folder("lost");
    let gate = dir.join("drop");
    let script = format!(
        "echo '| Public URL | https://k3vq9.sharedwithexpose.com |'\nwhile [ ! -e '{}' ]; do sleep 0.05; done\necho 'Connection to server closed.'\nexec sleep 600",
        gate.display()
    );
    let (webhooks, host) = catcher(&dir, program(&dir, &script), vec![]);
    host.settings.lock().unwrap().provider = Provider::Expose;
    assert_eq!(webhooks.switch_on().await.unwrap().state, TunnelState::On);
    let pid = webhooks.run.lock().unwrap().pid.unwrap();

    std::fs::write(&gate, "").unwrap();

    wait_until(|| webhooks.status().state == TunnelState::Failed).await;
    assert_eq!(webhooks.status().error.as_deref(), Some("Expose lost its connection: Connection to server closed. Switch it on again."));
    assert_eq!(webhooks.url_for("agent:any"), None);
    wait_until(|| !crate::process::alive(pid)).await;
}

#[tokio::test]
async fn an_ngrok_tunnel_that_loses_its_session_is_shown_as_failed_but_other_errors_leave_it_on() {
    let dir = folder("ngrok-lost");
    let (harmless, gate) = (dir.join("harmless"), dir.join("drop"));
    let script = format!(
        r#"echo '{{"lvl":"info","msg":"started tunnel","url":"https://a1b2.ngrok-free.app"}}'
while [ ! -e '{harmless}' ]; do sleep 0.05; done
echo '{{"lvl":"eror","msg":"failed to check for update","err":"timeout"}}'
echo checked > '{harmless}.done'
while [ ! -e '{gate}' ]; do sleep 0.05; done
echo '{{"lvl":"eror","msg":"failed to reconnect session","err":"session closed"}}'
exec sleep 600"#,
        harmless = harmless.display(),
        gate = gate.display()
    );
    let (webhooks, host) = catcher(&dir, program(&dir, &script), vec![]);
    host.settings.lock().unwrap().provider = Provider::Ngrok;
    assert_eq!(webhooks.switch_on().await.unwrap().state, TunnelState::On);
    let pid = webhooks.run.lock().unwrap().pid.unwrap();

    std::fs::write(&harmless, "").unwrap();
    wait_until(|| dir.join("harmless.done").exists()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(webhooks.status().state, TunnelState::On, "a failed update check doesn't stop the tunnel");

    std::fs::write(&gate, "").unwrap();
    wait_until(|| webhooks.status().state == TunnelState::Failed).await;
    assert_eq!(webhooks.status().error.as_deref(), Some("ngrok lost its connection: session closed. Switch it on again."));
    wait_until(|| !crate::process::alive(pid)).await;
}

#[tokio::test]
async fn a_webhook_with_a_malformed_header_still_reaches_its_app_without_it() {
    let dir = folder("bad-header");
    let (app_url, got) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());
    let request = mollie(&format!("/{token}/webhooks/mollie")).replace("user-agent:", "x bad name: oops\r\nuser-agent:");

    let answer = send(status.port, &request).await;

    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let kept = webhooks.store.list();
    assert!(webhooks.replay(&kept[0].id).await.unwrap().status == Some(200), "a replay goes through too");
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].header("user-agent"), Some("Mollie HTTP client"), "the other headers go on");
    assert_eq!(got[0].header("x bad name"), None);
    drop(got);
    webhooks.switch_off();
}

#[tokio::test]
async fn saved_addresses_keep_their_tokens_and_a_routes_file_cut_short_is_set_aside() {
    let dir = folder("routes");
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("data/routes.json"), r#"{"agent:fix-login": "kept-token"}"#).unwrap();
    let (webhooks, _) = catcher(&dir, PathBuf::from("/nonexistent"), Vec::new());
    assert_eq!(webhooks.token_for("agent:fix-login"), "kept-token", "a file an earlier Vixen wrote still reads");

    std::fs::write(dir.join("data/routes.json"), r#"{"agent:fix-login": "kept-tok"#).unwrap();
    let (webhooks, _) = catcher(&dir, PathBuf::from("/nonexistent"), Vec::new());
    webhooks.token_for("agent:other");
    let names: Vec<String> = std::fs::read_dir(dir.join("data")).unwrap().filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    let aside = names.iter().find(|name| name.starts_with("routes.json.unreadable-")).map(|name| std::fs::read_to_string(dir.join("data").join(name)).unwrap());
    assert_eq!(aside.as_deref(), Some(r#"{"agent:fix-login": "kept-tok"#), "the old addresses are kept to recover: {names:?}");
    let saved: HashMap<String, String> = serde_json::from_str(&std::fs::read_to_string(dir.join("data/routes.json")).unwrap()).unwrap();
    assert!(saved.contains_key("agent:other"), "and the new one is saved whole");
}

#[tokio::test]
async fn the_provider_gets_the_headers_an_app_answers_with() {
    let dir = folder("answer-headers");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(http::serve(listener, |_: Request| async {
        let mut answer = Response::text(200, "challenge");
        answer.headers = vec![("X-Hook-Secret".into(), "abc".into()), ("Set-Cookie".into(), "a=1".into()), ("Set-Cookie".into(), "b=2".into())];
        answer
    }));
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());
    let answer = send(status.port, &mollie(&format!("/{token}/hooks"))).await.to_ascii_lowercase();
    for header in ["x-hook-secret: abc", "set-cookie: a=1", "set-cookie: b=2"] {
        assert!(answer.contains(header), "{answer}");
    }
    for once in ["\r\ncontent-length:", "\r\nconnection:", "\r\ncontent-type:"] {
        assert_eq!(answer.matches(once).count(), 1, "{once} {answer}");
    }
    webhooks.switch_off();
}

#[tokio::test]
async fn a_header_with_other_letters_than_asciis_reaches_the_app() {
    let dir = folder("utf8-header");
    let (app_url, got) = app().await;
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());
    let sent = mollie(&format!("/{token}/webhooks/mollie")).replace("connection: close", "x-shop: Café Zoë\r\nconnection: close");
    assert!(send(status.port, &sent).await.starts_with("HTTP/1.1 200"));
    assert_eq!(got.lock().unwrap()[0].header("x-shop"), Some("Café Zoë"));
    webhooks.switch_off();
}

#[tokio::test]
async fn an_app_whose_answer_breaks_off_isnt_taken_to_have_handled_the_webhook() {
    let dir = folder("broken-answer");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut asked = [0; 4096];
            let _ = socket.read(&mut asked).await;
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\nhalf").await;
        }
    });
    let (webhooks, _) = catcher(&dir, cloudflared(&dir), vec![target("agent:fix-checkout", Ok(app_url), None, true)]);
    let status = webhooks.switch_on().await.unwrap();
    let token = token_in(status.targets[0].url.as_deref().unwrap());
    let answer = send(status.port, &mollie(&format!("/{token}/webhooks/mollie"))).await;
    assert!(answer.starts_with("HTTP/1.1 502"), "the provider sends it again: {answer}");
    let kept = webhooks.store.list();
    assert_eq!((kept.len(), kept[0].status), (1, None), "it's kept to replay");
    webhooks.switch_off();
}

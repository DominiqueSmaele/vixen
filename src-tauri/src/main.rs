mod agents;
mod browser;
mod clock;
mod code_map;
mod coding_agents;
mod config;
mod dictation;
mod engine;
mod fonts;
mod hub;
mod instance;
mod json;
mod kept;
mod languages;
mod lines;
mod local_https;
mod mail;
mod mail_check;
mod mail_relay;
mod missing_page;
mod notify_rules;
mod phone;
mod process;
mod project_env;
mod providers;
mod pty;
mod real_path;
mod replace_file;
mod reports;
mod runtime_context;
mod schedules;
mod screenshot;
mod secrets;
mod services;
mod settings;
mod setup;
mod smtp;
mod triggers;
mod updates;
mod usage_menu;
mod webhooks;

use agents::existing_branch::WorkOn;
use agents::{AgentManager, AgentView, Launch, ModelChoice, Picks, Project};
use browser::pane::{BrowserStep, BrowserView, PageInput, PickedElement};
use browser::size::Device;
use config::{Config, Preferences};
use mail::{MailDetail, MailStore, MailSummary};
use providers::Provider;
use serde::Serialize;
use serde_json::Value;
use services::{ServiceManager, ServiceView};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::async_runtime::JoinHandle;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
struct MailServerStatus {
    port: u16,
    running: bool,
    error: Option<String>,
}

struct MailServer {
    status: Mutex<MailServerStatus>,
    task: Mutex<Option<JoinHandle<()>>>,
}

struct AppState {
    config: Arc<Mutex<Config>>,
    data_dir: PathBuf,
    /// Provider keys read from the Keychain, so it's asked once per key, not on every save.
    keys: Mutex<HashMap<String, Option<String>>>,
    /// Has triggers look at once, rather than at their next time.
    look_for_triggers: triggers::Wakes,
}

impl AppState {
    fn key_of(&self, provider_id: &str) -> Option<String> {
        self.keys
            .lock()
            .unwrap()
            .entry(provider_id.to_string())
            .or_insert_with(|| if provider_id == mail_relay::PASSWORD_ACCOUNT { secrets::get_password(provider_id) } else { secrets::get(provider_id) })
            .clone()
    }
}

fn preferences(app: &AppHandle) -> Preferences {
    app.state::<AppState>().config.lock().unwrap().preferences.clone()
}

fn window_is_in_front(app: &AppHandle) -> bool {
    app.get_webview_window("main").map(|window| window.is_focused().unwrap_or(false) && window.is_visible().unwrap_or(false)).unwrap_or(false)
}

fn notify(app: &AppHandle, alert: config::Alert, title: &str, body: &str, about: phone::About) {
    let preferences = preferences(app);
    let allowed = notify_rules::allowed(&preferences, alert, clock::time_of_day());
    if allowed.mac {
        settings::run_notification(settings::notification(window_is_in_front(app), &preferences, alert, title, body, &vixen_sounds(app)));
    }
    if allowed.phone {
        notify_phone(app, &preferences, title, body, about);
    }
}

/// Send the notification to the phone too, when Settings says so: by default only while the
/// user is away from the Mac, and never for caught mail.
fn notify_phone(app: &AppHandle, preferences: &Preferences, title: &str, body: &str, about: phone::About) {
    if !phone::wanted(&preferences.phone, about) {
        return;
    }
    let state = app.state::<AppState>();
    let request = match phone::request(&preferences.phone, |account| state.key_of(account), title, body) {
        Ok(request) => request,
        // Half set up, say: Settings says why nothing arrives.
        Err(error) => return phone::note_error(&preferences.phone, error),
    };
    let away_only = preferences.phone_when.is_empty();
    let away_after = phone::away_after(&preferences.phone_away_after);
    tauri::async_runtime::spawn(async move {
        if away_only && !tokio::task::spawn_blocking(move || phone::is_away(away_after)).await.unwrap_or(true) {
            return;
        }
        // Settings shows why it didn't get there.
        let _ = phone::send_noted(request).await;
    });
}

/// Where phone notifications go on each service, as far as Settings may show it, so switching
/// services shows the right one.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct PhoneView {
    ntfy: PhoneService,
    pushover: PhoneService,
}

/// Where one service sends, and why its last notification didn't get there.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct PhoneService {
    hint: String,
    error: String,
}

fn phone_view(app: &AppHandle) -> PhoneView {
    let state = app.state::<AppState>();
    let service = |id: &str| PhoneService { hint: phone::hint(id, |account| state.key_of(account)), error: phone::last_error(id) };
    PhoneView { ntfy: service("ntfy"), pushover: service("pushover") }
}

/// Save where phone notifications go in the Keychain: ntfy's topic, or Pushover's user key and
/// app token. An empty address removes what's saved for the service.
#[tauri::command]
fn set_phone_address(app: AppHandle, service: String, address: String, token: String) -> Result<PhoneView, String> {
    let saved: Vec<(&str, Option<String>)> = match service.as_str() {
        "ntfy" if address.trim().is_empty() => vec![(phone::NTFY_TOPIC, None)],
        "ntfy" => {
            let (server, topic) = phone::ntfy_address(&address)?;
            vec![(phone::NTFY_TOPIC, Some(format!("{server}/{topic}")))]
        }
        "pushover" if address.trim().is_empty() => vec![(phone::PUSHOVER_USER, None), (phone::PUSHOVER_TOKEN, None)],
        "pushover" => vec![(phone::PUSHOVER_USER, Some(phone::pushover_key(&address, "user key")?)), (phone::PUSHOVER_TOKEN, Some(phone::pushover_key(&token, "app token")?))],
        _ => return Err(format!("Unknown phone notification service: {service}")),
    };
    let state = app.state::<AppState>();
    for (account, secret) in saved {
        match &secret {
            Some(secret) => secrets::set(account, secret)?,
            None => secrets::delete(account),
        }
        state.keys.lock().unwrap().insert(account.to_string(), secret);
    }
    // A failure was for what was saved before.
    phone::note_error(&service, String::new());
    Ok(phone_view(&app))
}

/// Send a notification to the phone now, whether or not the user is away, to see it arrive.
#[tauri::command]
async fn test_phone(app: AppHandle) -> Result<PhoneView, String> {
    let request = {
        let state = app.state::<AppState>();
        phone::request(&preferences(&app).phone, |account| state.key_of(account), "Vixen", "Notifications from Vixen reach this phone.")?
    };
    phone::send_noted(request).await?;
    Ok(phone_view(&app))
}

/// Where Vixen's own sounds are: in the app bundle's resources.
fn vixen_sounds(app: &AppHandle) -> PathBuf {
    app.path().resource_dir().map(|dir| dir.join("sounds")).unwrap_or_default()
}

// ---- Mail -------------------------------------------------------------------

#[tauri::command]
fn list_mails(store: State<Arc<MailStore>>) -> Vec<MailSummary> {
    store.list()
}

/// The ids of the mails whose body says `query`; the list itself holds the rest of what a search looks at.
#[tauri::command]
async fn search_mail_bodies(store: State<'_, Arc<MailStore>>, query: String) -> Result<Vec<String>, String> {
    let store = store.inner().clone();
    // The first search reads every mail from disk.
    tauri::async_runtime::spawn_blocking(move || store.search_bodies(&query)).await.map_err(|e| format!("Couldn't search the mail: {e}"))
}

#[tauri::command]
fn get_mail(app: AppHandle, store: State<Arc<MailStore>>, id: String) -> Result<MailDetail, String> {
    let detail = store.detail(&id);
    update_badge(&app);
    detail
}

/// Save the server caught mail is sent on through. A password of None keeps the saved one; "" removes it.
#[tauri::command]
fn save_relay(state: State<AppState>, relay: mail_relay::Relay, password: Option<String>) -> Result<(), String> {
    relay.validate()?;
    // The password last, so a server that couldn't be saved never leaves the old one with a new password.
    let before = {
        let mut config = state.config.lock().unwrap();
        let before = config.relay.clone();
        config.change_and_save(|config| {
            config.relay = mail_relay::Relay { last_to: before.last_to.clone(), ..relay };
            Ok(())
        })?;
        before
    };
    let kept = match password.as_deref() {
        Some("") => {
            secrets::delete(mail_relay::PASSWORD_ACCOUNT);
            Ok(())
        }
        Some(password) => secrets::set_password(mail_relay::PASSWORD_ACCOUNT, password),
        None => Ok(()),
    };
    if let Err(error) = kept {
        let mut config = state.config.lock().unwrap();
        config.relay = before;
        config.save();
        return Err(error);
    }
    if let Some(password) = password {
        state.keys.lock().unwrap().insert(mail_relay::PASSWORD_ACCOUNT.to_string(), (!password.is_empty()).then_some(password));
    }
    Ok(())
}

#[tauri::command]
fn get_relay(state: State<AppState>) -> mail_relay::Relay {
    state.config.lock().unwrap().relay.clone()
}

/// Send a caught mail on to real addresses through the server set up in Settings > Mail.
#[tauri::command]
async fn release_mail(state: State<'_, AppState>, store: State<'_, Arc<MailStore>>, id: String, to: String) -> Result<(), String> {
    let relay = state.config.lock().unwrap().relay.clone();
    let password = if relay.is_set_up() { state.key_of(mail_relay::PASSWORD_ACCOUNT) } else { None };
    let sent_to = mail_relay::release(&store, &relay, password.as_deref(), &id, &to).await?;
    let mut config = state.config.lock().unwrap();
    config.relay.last_to = sent_to;
    config.save();
    Ok(())
}

/// Open each link in a mail and say which work; one-time links only with `include_one_time`.
#[tauri::command]
async fn check_mail_links(store: State<'_, Arc<MailStore>>, id: String, include_one_time: bool) -> Result<Vec<mail_check::LinkCheck>, String> {
    let links = store.peek(&id)?.links;
    Ok(mail_check::check_links(&mail_check::client()?, &links, include_one_time).await)
}

#[tauri::command]
fn delete_mail(app: AppHandle, store: State<Arc<MailStore>>, id: String) {
    store.delete(&id);
    update_badge(&app);
}

#[tauri::command]
fn clear_mails(app: AppHandle, store: State<Arc<MailStore>>, inbox: Option<String>) {
    store.clear(inbox.as_deref());
    update_badge(&app);
}

#[tauri::command]
fn mark_all_read(app: AppHandle, store: State<Arc<MailStore>>, inbox: Option<String>) {
    let marked = store.mark_all_read(inbox.as_deref());
    update_badge(&app);
    // Each is a file written to disk, and this runs on the main thread.
    let store = store.inner().clone();
    tauri::async_runtime::spawn_blocking(move || store.save_read(&marked));
}

#[tauri::command]
fn open_attachment(app: AppHandle, store: State<Arc<MailStore>>, id: String, index: usize) -> Result<(), String> {
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("attachments").join(&id);
    let path = store.attachment_to_open(&id, index, &dir)?;
    open_with_system(&[path.display().to_string()])
}

#[tauri::command]
fn save_attachment(app: AppHandle, store: State<Arc<MailStore>>, id: String, index: usize) -> Result<String, String> {
    let downloads = app.path().download_dir().map_err(|e| e.to_string())?;
    let path = store.export_attachment(&id, index, &downloads)?;
    open_with_system(&["-R".into(), path.display().to_string()])?;
    Ok(path.display().to_string())
}

#[tauri::command]
fn mail_server_status(server: State<MailServer>) -> MailServerStatus {
    server.status.lock().unwrap().clone()
}

#[tauri::command]
async fn set_smtp_port(app: AppHandle, state: State<'_, AppState>, port: u16) -> Result<MailServerStatus, String> {
    if port < 1024 {
        return Err("Choose a port of 1024 or higher.".into());
    }
    {
        state.config.lock().unwrap().change_and_save(|config| {
            config.smtp_port = port;
            Ok(())
        })?;
    }
    start_mail_server(&app, port).await;
    Ok(app.state::<MailServer>().status.lock().unwrap().clone())
}

// ---- HTTPS addresses for tasks' apps ------------------------------------------

/// Bridges the HTTPS addresses to the settings, the agents, their browser and the window.
struct TauriLocalHttps {
    app: AppHandle,
}

impl local_https::Host for TauriLocalHttps {
    fn app(&self, name: &str) -> Option<local_https::App> {
        self.app.try_state::<Arc<AgentManager>>()?.app_named(name)
    }

    fn is_an_apps(&self, port: u16) -> bool {
        self.app.try_state::<Arc<AgentManager>>().is_some_and(|agents| agents.is_an_apps_port(port))
    }

    fn use_addresses(&self, address: Option<&local_https::Address>) {
        if let Some(agents) = self.app.try_state::<Arc<AgentManager>>() {
            agents.use_https(address);
        }
    }

    fn accept_key(&self, pin: Option<String>) -> engine::tools::BoxFuture<'static, ()> {
        let browser = self.app.state::<Arc<browser::Browser>>().inner().clone();
        Box::pin(async move { browser.accept_key(pin).await })
    }

    fn save(&self, settings: &local_https::LocalHttpsSettings) -> Result<(), String> {
        self.app.state::<AppState>().config.lock().unwrap().change_and_save(|config| {
            config.local_https = settings.clone();
            Ok(())
        })
    }

    fn changed(&self, status: &local_https::LocalHttpsStatus) {
        let _ = self.app.emit("local-https-changed", status);
    }
}

/// How tasks' HTTPS addresses are. Looks again whether they work, which "local-https-changed" tells.
#[tauri::command]
fn local_https_status(https: State<Arc<local_https::LocalHttps>>) -> local_https::LocalHttpsStatus {
    let looking = https.inner().clone();
    tauri::async_runtime::spawn(async move { looking.look_again().await });
    https.status()
}

/// Switch tasks' HTTPS addresses on or off, on a port or with names under `.test`.
#[tauri::command]
async fn set_local_https(https: State<'_, Arc<local_https::LocalHttps>>, on: bool, port: u16, test_names: bool, replace: bool) -> Result<local_https::LocalHttpsStatus, String> {
    https.switch(local_https::LocalHttpsSettings { on, port, test_names }, replace).await
}

/// Have macOS stop sending `.test` names to Vixen, which asks for the user's password.
#[tauri::command]
async fn remove_test_names(https: State<'_, Arc<local_https::LocalHttps>>) -> Result<local_https::LocalHttpsStatus, String> {
    https.remove_names().await
}

/// Have macOS trust Vixen's certificate, which asks the user, or take that trust away again.
#[tauri::command]
async fn trust_local_https(https: State<'_, Arc<local_https::LocalHttps>>, trust: bool) -> Result<local_https::LocalHttpsStatus, String> {
    if trust { https.trust().await } else { https.remove_trust().await }
}

// ---- Webhooks ---------------------------------------------------------------

/// Bridges the webhook catcher to the settings, the Keychain, the agents and the window.
struct TauriWebhooks {
    app: AppHandle,
}

impl webhooks::Host for TauriWebhooks {
    // try_state throughout: the catcher may ask while Vixen is still starting or already closing.
    fn settings(&self) -> webhooks::TunnelSettings {
        self.app.try_state::<AppState>().map(|state| state.config.lock().unwrap().webhooks.clone()).unwrap_or_default()
    }

    fn key(&self, provider: webhooks::Provider) -> Option<String> {
        let account = provider.key_account()?;
        self.app.try_state::<AppState>()?.key_of(account)
    }

    fn find_program(&self, name: &str) -> Option<PathBuf> {
        let home = self.app.path().home_dir().unwrap_or_default();
        // Where Homebrew, Composer and Herd (which comes with Expose) put programs, for a login
        // shell whose PATH lacks them.
        let fallbacks = [
            PathBuf::from("/opt/homebrew/bin").join(name),
            PathBuf::from("/usr/local/bin").join(name),
            home.join(".composer/vendor/bin").join(name),
            home.join(".config/composer/vendor/bin").join(name),
            home.join("Library/Application Support/Herd/bin").join(name),
        ];
        self.app.try_state::<Arc<AgentManager>>().and_then(|agents| agents.cli_path(name)).or_else(|| fallbacks.into_iter().find(|path| webhooks::tunnel::runnable(path)))
    }

    fn program_env(&self) -> Vec<(String, String)> {
        self.app.try_state::<Arc<AgentManager>>().map_or_else(|| std::env::vars().collect(), |agents| agents.login_env())
    }

    fn targets(&self) -> Vec<webhooks::Target> {
        self.app.try_state::<Arc<AgentManager>>().map(|agents| agents.webhook_targets()).unwrap_or_default()
    }

    fn changed(&self, status: &webhooks::WebhookStatus) {
        let _ = self.app.emit("webhooks-changed", status);
    }

    fn received(&self, webhook: &webhooks::WebhookSummary) {
        let _ = self.app.emit("webhook-received", webhook);
        if webhook.app_failed()
            && let Some(state) = self.app.try_state::<AppState>()
        {
            state.look_for_triggers.webhook_failed.notify_one();
        }
    }
}

#[tauri::command]
fn webhook_status(webhooks: State<Arc<webhooks::Webhooks>>) -> webhooks::WebhookStatus {
    webhooks.status()
}

/// Switch the tunnel on or off. On waits until it has a public address.
#[tauri::command]
async fn switch_webhooks(webhooks: State<'_, Arc<webhooks::Webhooks>>, on: bool) -> Result<webhooks::WebhookStatus, String> {
    if on {
        webhooks.switch_on().await
    } else {
        webhooks.switch_off();
        Ok(webhooks.status())
    }
}

/// Save Settings > Webhooks. An ngrok key of None keeps the saved one; "" removes it. Expose
/// has no key here: it uses the token `expose token` saved.
#[tauri::command]
fn save_webhook_settings(
    state: State<AppState>,
    webhooks: State<Arc<webhooks::Webhooks>>,
    settings: webhooks::TunnelSettings,
    ngrok_key: Option<String>,
) -> Result<webhooks::WebhookStatus, String> {
    // The key last, so settings that couldn't be saved never leave a new key behind.
    let before = {
        let mut config = state.config.lock().unwrap();
        let before = config.webhooks.clone();
        config.change_and_save(|config| {
            config.webhooks = settings;
            Ok(())
        })?;
        before
    };
    if let (Some(account), Some(key)) = (webhooks::Provider::Ngrok.key_account(), ngrok_key) {
        let key = key.trim().to_string();
        if key.is_empty() {
            secrets::delete(account);
        } else if let Err(error) = secrets::set(account, &key) {
            let mut config = state.config.lock().unwrap();
            config.webhooks = before;
            config.save();
            return Err(format!("Couldn't save the ngrok key: {error}"));
        }
        state.keys.lock().unwrap().insert(account.to_string(), (!key.is_empty()).then_some(key));
    }
    Ok(webhooks.status())
}

/// Install a tunnel's program with Homebrew.
#[tauri::command]
async fn install_tunnel(webhooks: State<'_, Arc<webhooks::Webhooks>>, provider: webhooks::Provider) -> Result<webhooks::WebhookStatus, String> {
    let brew = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
        .iter()
        .map(PathBuf::from)
        .find(|path| path.exists())
        .ok_or("Homebrew was not found. Install it from https://brew.sh first.")?;
    webhooks.install(&brew, provider).await
}

/// Give an app a new webhook address, so the old one stops working.
#[tauri::command]
fn renew_webhook_address(webhooks: State<Arc<webhooks::Webhooks>>, target: String) -> webhooks::WebhookStatus {
    webhooks.renew(&target);
    webhooks.status()
}

#[tauri::command]
fn list_webhooks(webhooks: State<Arc<webhooks::Webhooks>>) -> Vec<webhooks::WebhookSummary> {
    webhooks.store.list()
}

#[tauri::command]
fn get_webhook(webhooks: State<Arc<webhooks::Webhooks>>, id: String) -> Result<webhooks::WebhookDetail, String> {
    webhooks.store.detail(&id)
}

#[tauri::command]
fn delete_webhook(webhooks: State<Arc<webhooks::Webhooks>>, id: String) {
    webhooks.store.delete(&id);
}

/// What Vixen catches and keeps, of which Settings picks how many.
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Caught {
    Mails,
    Webhooks,
}

/// How many of the oldest go if only `keep` are kept, to say before it's saved.
#[tauri::command]
fn caught_past_limit(mails: State<Arc<MailStore>>, webhooks: State<Arc<webhooks::Webhooks>>, what: Caught, keep: usize) -> usize {
    match what {
        Caught::Mails => mails.past_limit(keep),
        Caught::Webhooks => webhooks.store.past_limit(keep),
    }
}

/// Delete the webhooks of one project, or all with None.
#[tauri::command]
fn clear_webhooks(webhooks: State<Arc<webhooks::Webhooks>>, project: Option<String>) -> usize {
    webhooks.store.delete_where(|webhook| project.as_ref().is_none_or(|project| &webhook.project == project))
}

/// Send a caught webhook to its app again; it arrives as a new one.
#[tauri::command]
async fn replay_webhook(webhooks: State<'_, Arc<webhooks::Webhooks>>, id: String) -> Result<webhooks::WebhookSummary, String> {
    webhooks.replay(&id).await
}

// ---- Requests ---------------------------------------------------------------

/// What every task's app did on each request, newest first.
#[tauri::command]
fn list_requests(hub: State<Arc<hub::Hub>>) -> Vec<runtime_context::RequestSummary> {
    hub.runtime.summaries()
}

/// One request with its queries, log lines, jobs, dumps and HTTP calls.
#[tauri::command]
fn get_request(hub: State<Arc<hub::Hub>>, id: String) -> Result<runtime_context::RequestDetail, String> {
    hub.runtime.detail(&id)
}

/// Delete every recorded request.
#[tauri::command]
fn clear_requests(hub: State<Arc<hub::Hub>>) {
    hub.runtime.clear();
}

// ---- Services ---------------------------------------------------------------

#[tauri::command]
fn list_services(manager: State<Arc<ServiceManager>>) -> Vec<ServiceView> {
    manager.views()
}

#[tauri::command]
async fn start_service(manager: State<'_, Arc<ServiceManager>>, id: String) -> Result<(), String> {
    manager.start(&id).await
}

#[tauri::command]
fn stop_service(manager: State<Arc<ServiceManager>>, id: String) -> Result<(), String> {
    manager.stop(&id)
}

#[tauri::command]
async fn install_service(manager: State<'_, Arc<ServiceManager>>, id: String) -> Result<(), String> {
    manager.install(&id).await
}

#[tauri::command]
fn service_logs(manager: State<Arc<ServiceManager>>, id: String) -> Result<Vec<String>, String> {
    manager.logs(&id)
}

#[tauri::command]
fn clear_service_logs(manager: State<Arc<ServiceManager>>, id: String) -> Result<(), String> {
    manager.clear_logs(&id)
}

#[tauri::command]
fn set_service_port(manager: State<Arc<ServiceManager>>, id: String, port: u16) -> Result<(), String> {
    manager.set_port(&id, port)
}

#[tauri::command]
fn set_service_autostart(manager: State<Arc<ServiceManager>>, id: String, autostart: bool) -> Result<(), String> {
    manager.set_autostart(&id, autostart)
}

#[tauri::command]
async fn create_database(manager: State<'_, Arc<ServiceManager>>, id: String, name: String) -> Result<String, String> {
    manager.create_database(&id, &name).await
}

/// Run another version of a service beside the usual one, such as `mysql@8.0`.
#[tauri::command]
fn add_service_version(manager: State<Arc<ServiceManager>>, id: String) -> Result<Vec<ServiceView>, String> {
    manager.add_version(&id)
}

#[tauri::command]
fn remove_service_version(manager: State<Arc<ServiceManager>>, id: String, delete_data: bool) -> Result<Vec<ServiceView>, String> {
    manager.remove_version(&id, delete_data)
}

#[tauri::command]
async fn list_databases(manager: State<'_, Arc<ServiceManager>>, id: String) -> Result<Vec<services::databases::DatabaseView>, String> {
    manager.databases(&id).await
}

#[tauri::command]
async fn take_snapshot(manager: State<'_, Arc<ServiceManager>>, id: String, name: String) -> Result<services::databases::Snapshot, String> {
    manager.take_snapshot(&id, &name).await
}

#[tauri::command]
async fn restore_snapshot(manager: State<'_, Arc<ServiceManager>>, id: String, name: String, snapshot: String) -> Result<(), String> {
    manager.restore_snapshot(&id, &name, &snapshot).await
}

#[tauri::command]
fn delete_snapshot(manager: State<Arc<ServiceManager>>, id: String, name: String, snapshot: String) -> Result<(), String> {
    manager.delete_snapshot(&id, &name, &snapshot)
}

#[tauri::command]
async fn drop_database(manager: State<'_, Arc<ServiceManager>>, id: String, name: String) -> Result<(), String> {
    manager.drop_database(&id, &name).await
}

/// Open a service, or one of its databases, in a database app such as TablePlus.
#[tauri::command]
fn open_database(manager: State<Arc<ServiceManager>>, id: String, name: Option<String>) -> Result<(), String> {
    manager.open_in_app(&id, name.as_deref())
}

/// Redis's databases 0–15 and how many keys each holds.
#[tauri::command]
async fn redis_databases(manager: State<'_, Arc<ServiceManager>>, id: String) -> Result<Vec<services::browse::RedisDatabase>, String> {
    manager.redis_databases(&id).await
}

#[tauri::command]
async fn redis_keys(manager: State<'_, Arc<ServiceManager>>, id: String, db: u32, pattern: String) -> Result<services::browse::RedisKeys, String> {
    manager.redis_keys(&id, db, pattern).await
}

#[tauri::command]
async fn redis_value(manager: State<'_, Arc<ServiceManager>>, id: String, db: u32, key: String) -> Result<services::browse::RedisValue, String> {
    manager.redis_value(&id, db, key).await
}

#[tauri::command]
async fn mongo_databases(manager: State<'_, Arc<ServiceManager>>, id: String) -> Result<Vec<services::browse::MongoDatabase>, String> {
    manager.mongo_databases(&id).await
}

#[tauri::command]
async fn mongo_collections(manager: State<'_, Arc<ServiceManager>>, id: String, db: String) -> Result<Vec<services::browse::MongoCollection>, String> {
    manager.mongo_collections(&id, db).await
}

#[tauri::command]
async fn mongo_documents(manager: State<'_, Arc<ServiceManager>>, id: String, db: String, collection: String, skip: u64) -> Result<services::browse::MongoDocuments, String> {
    manager.mongo_documents(&id, db, collection, skip).await
}

#[tauri::command]
fn open_data_folder(manager: State<Arc<ServiceManager>>, id: String) -> Result<(), String> {
    let dir = manager.data_dir_of(&id)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    open_with_system(&[dir.display().to_string()])
}

// ---- Agents -----------------------------------------------------------------

/// Bridges the agent manager to the window, the menu bar and macOS notifications.
struct TauriHost {
    app: AppHandle,
}

impl agents::Host for TauriHost {
    fn emit(&self, event: &str, payload: Value) {
        let _ = self.app.emit(event, payload);
        usage_menu::heard(&self.app, event);
    }

    fn notify(&self, alert: config::Alert, title: &str, body: &str) {
        let about = if alert == config::Alert::CleanedUp { phone::About::Upkeep } else { phone::About::Task };
        notify(&self.app, alert, title, body, about);
    }

    fn attention_changed(&self) {
        update_badge(&self.app);
    }

    fn smtp_port(&self) -> Option<u16> {
        Some(self.app.state::<AppState>().config.lock().unwrap().smtp_port)
    }

    /// On the local server listening on the database's port; started first if it's stopped.
    fn create_database(&self, database: &agents::environment::Database) -> engine::tools::BoxFuture<'static, Result<agents::environment::Created, String>> {
        let manager = self.app.state::<Arc<ServiceManager>>().inner().clone();
        let database = database.clone();
        Box::pin(async move { manager.create_agent_database(database.port, &database.name).await })
    }

    fn create_filled_database(
        &self,
        database: &agents::environment::Database,
        start: &agents::environment::StartSnapshot,
        progress: agents::environment::Progress,
    ) -> engine::tools::BoxFuture<'static, Result<agents::environment::Created, String>> {
        let manager = self.app.state::<Arc<ServiceManager>>().inner().clone();
        let (database, start) = (database.clone(), start.clone());
        Box::pin(async move { manager.create_filled_agent_database(database.port, &database.name, &start, &progress).await })
    }

    fn start_snapshots_changed(&self, wanted: Vec<agents::environment::StartSnapshot>) {
        self.app.state::<Arc<ServiceManager>>().keep_templates(wanted);
    }

    fn drop_database(&self, database: &agents::environment::Database) -> engine::tools::BoxFuture<'static, Result<(), String>> {
        let manager = self.app.state::<Arc<ServiceManager>>().inner().clone();
        let database = database.clone();
        Box::pin(async move { manager.drop_agent_database(database.port, &database.name).await })
    }

    fn webhook_url(&self, agent_id: &str) -> Option<String> {
        self.app.try_state::<Arc<webhooks::Webhooks>>()?.url_for(&format!("agent:{agent_id}"))
    }

    fn caught_webhooks(&self) -> Option<Arc<webhooks::WebhookStore>> {
        Some(self.app.try_state::<Arc<webhooks::Webhooks>>()?.store.clone())
    }
}

#[tauri::command]
fn list_projects(manager: State<Arc<AgentManager>>) -> Vec<Project> {
    manager.projects_with_scratch()
}

/// macOS folder picker; `None` when the user cancels.
#[tauri::command]
async fn choose_project_folder() -> Result<Option<String>, String> {
    ask_for_path("POSIX path of (choose folder with prompt \"Choose a project (a git repository)\")").await
}

/// The macOS dialog that names a new project and picks where it goes; `None` when the user cancels.
#[tauri::command]
async fn choose_new_project_folder() -> Result<Option<String>, String> {
    ask_for_path("POSIX path of (choose file name with prompt \"Name the new project and choose where it goes\" default name \"new-project\")").await
}

/// Show a macOS dialog that answers with a path; `None` when the user cancels.
async fn ask_for_path(script: &'static str) -> Result<Option<String>, String> {
    let output =
        tokio::task::spawn_blocking(move || std::process::Command::new("osascript").args(["-e", script]).output()).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;

    let path = String::from_utf8_lossy(&output.stdout).trim().trim_end_matches('/').to_string();
    Ok((output.status.success() && !path.is_empty()).then_some(path))
}

#[tauri::command]
fn add_project(manager: State<Arc<AgentManager>>, path: String) -> Result<Project, String> {
    let project = manager.add_project(std::path::Path::new(&path))?;
    manager.run_wanted_project_apps();
    Ok(project)
}

/// Make a project of `path` (`~` is home): a new folder, or one that isn't a git repository yet.
#[tauri::command]
fn create_project(app: AppHandle, manager: State<Arc<AgentManager>>, path: String) -> Result<Project, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let project = manager.create_project(&setup::expand_home(Path::new(&path), &home))?;
    manager.run_wanted_project_apps();
    Ok(project)
}

/// Whether `path` is in a git repository, so it can be added as a project as it is.
#[tauri::command]
fn is_git_repository(path: String) -> bool {
    agents::git::is_repository(Path::new(&path))
}

#[tauri::command]
fn remove_project(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.remove_project(&id)
}

/// Every project's own app, and how it stands.
#[tauri::command]
fn project_apps(manager: State<Arc<AgentManager>>) -> Vec<agents::project_app::ProjectApp> {
    manager.project_apps()
}

#[tauri::command]
async fn start_project_app(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.inner().start_project_app(&id).await
}

#[tauri::command]
fn stop_project_app(manager: State<Arc<AgentManager>>, id: String) {
    manager.stop_project_app(&id);
}

#[tauri::command]
fn project_app_logs(manager: State<Arc<AgentManager>>, id: String) -> Vec<String> {
    manager.project_app_logs(&id)
}

#[tauri::command]
fn set_project_app_port(manager: State<Arc<AgentManager>>, id: String, port: u16) -> Result<(), String> {
    manager.set_project_app_port(&id, port)?;
    // One that's on may have waited for a free port.
    manager.run_wanted_project_apps();
    Ok(())
}

#[tauri::command]
fn rename_project(manager: State<Arc<AgentManager>>, id: String, name: String) -> Result<Project, String> {
    manager.rename_project(&id, &name)
}

#[tauri::command]
fn list_agents(manager: State<Arc<AgentManager>>, hub: State<Arc<hub::Hub>>) -> Vec<AgentView> {
    hub.ui_loaded();
    manager.views()
}

#[tauri::command]
fn agent_transcript(manager: State<Arc<AgentManager>>, id: String) -> Result<Vec<agents::stream::Entry>, String> {
    manager.transcript(&id)
}

#[tauri::command]
// Tauri takes each argument from a field of the call's object: a struct would change every caller.
#[allow(clippy::too_many_arguments)]
async fn create_agent(
    manager: State<'_, Arc<AgentManager>>,
    project_id: String,
    prompt: String,
    choice: Option<ModelChoice>,
    effort: Option<String>,
    permission_mode: Option<String>,
    base_branch: Option<String>,
    lead: Option<bool>,
    after: Option<String>,
    stacked_on: Option<String>,
    images: Option<Vec<agents::Upload>>,
    files: Option<Vec<String>>,
    on_branch: Option<String>,
    pull_request: Option<String>,
    own_words: Option<String>,
) -> Result<AgentView, String> {
    let after = after.filter(|id| !id.is_empty());
    let (images, files) = (images.unwrap_or_default(), files.unwrap_or_default());
    let picks =
        Picks { choice, effort, permission_mode, base_branch, lead: lead.unwrap_or(false), after, stacked_on, images, files, existing: None, own_words, ..Picks::default() };
    match (pull_request, on_branch) {
        (Some(url), _) => manager.create_on(&project_id, &prompt, picks, WorkOn::PullRequest(url)).await,
        (None, Some(branch)) => manager.create_on(&project_id, &prompt, picks, WorkOn::Branch(branch)).await,
        (None, None) => manager.create_picked(&project_id, &prompt, picks),
    }
}

/// Merge the task on its own once it's ready, with or without a reviewer's approval first.
#[tauri::command]
fn set_merge_when_ready(manager: State<Arc<AgentManager>>, id: String, on: bool, review: bool) -> Result<(), String> {
    manager.set_merge_when_ready(&id, on, review)
}

#[tauri::command]
fn start_agent_now(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.start_now(&id)
}

#[tauri::command]
async fn update_agent_from_base(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<String, String> {
    manager.update_from_base(&id).await
}

#[tauri::command]
fn review_agent(manager: State<Arc<AgentManager>>, id: String) -> Result<AgentView, String> {
    manager.review(&id)
}

#[tauri::command]
fn send_review(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.send_review(&id)
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct ProjectSettingsView {
    settings: agents::setup::ProjectSettings,
    /// The project's folder has its own `.vixen/setup.sh`, which runs after the project's script.
    repo_script: bool,
    /// The project's folder has its own `.vixen/teardown.sh`, which runs after the project's teardown.
    repo_teardown: bool,
    /// A check guessed from the project's test runner, run in parallel when it can be.
    suggested_check: Option<String>,
    /// What its tasks' databases can start as a copy of; None without a local MySQL or PostgreSQL.
    start_snapshots: Option<services::templates::StartSnapshots>,
}

#[tauri::command]
fn project_settings(manager: State<Arc<AgentManager>>, services: State<Arc<ServiceManager>>, project_id: String) -> Result<ProjectSettingsView, String> {
    let project = manager.projects().into_iter().find(|project| project.id == project_id).ok_or("That project no longer exists.")?;
    let database = std::fs::read_to_string(project.path.join(".env")).ok().and_then(|env| agents::environment::named_database(&env));
    Ok(ProjectSettingsView {
        start_snapshots: database.and_then(|database| services.start_snapshots(database.port, &database.name)),
        suggested_check: agents::test_runner::suggested_check(&project.path),
        settings: project.settings,
        repo_script: manager.has_repo_script(&project_id)?,
        repo_teardown: manager.has_repo_teardown(&project_id)?,
    })
}

#[tauri::command]
fn save_project_settings(manager: State<Arc<AgentManager>>, project_id: String, settings: agents::setup::ProjectSettings) -> Result<Project, String> {
    let project = manager.save_project_settings(&project_id, settings)?;
    // It may have a dev command now.
    manager.run_wanted_project_apps();
    Ok(project)
}

/// The versions of each language on this Mac, and those Homebrew has besides.
#[tauri::command]
async fn list_languages(manager: State<'_, Arc<AgentManager>>) -> Result<languages::LanguagesView, String> {
    manager.languages_view().await
}

/// Read which versions Homebrew has; with `update`, look for new ones first.
#[tauri::command]
async fn refresh_languages(manager: State<'_, Arc<AgentManager>>, update: bool) -> Result<(), String> {
    manager.refresh_languages(update).await
}

/// Install a version of a language with Homebrew.
#[tauri::command]
async fn install_language(manager: State<'_, Arc<AgentManager>>, language: String, line: String) -> Result<(), String> {
    manager.install_language(&language, &line).await
}

/// Update a version Homebrew installed. Away from what runs on it only with `even_in_use`.
#[tauri::command]
async fn update_language(manager: State<'_, Arc<AgentManager>>, language: String, id: String, even_in_use: bool) -> Result<(), String> {
    manager.update_language(&language, &id, even_in_use).await
}

/// Remove a version Homebrew installed. One something runs on only with `even_in_use`.
#[tauri::command]
async fn remove_language(manager: State<'_, Arc<AgentManager>>, language: String, id: String, even_in_use: bool) -> Result<(), String> {
    manager.remove_language(&language, &id, even_in_use).await
}

/// A Homebrew PHP's settings and extensions.
#[tauri::command]
async fn php_settings(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<languages::PhpView, String> {
    manager.php_view(&id).await
}

/// Save a Homebrew PHP's settings, in a file of Vixen's own.
#[tauri::command]
fn save_php_settings(manager: State<Arc<AgentManager>>, id: String, settings: languages::PhpSettings) -> Result<(), String> {
    manager.save_php(&id, settings)
}

/// Build an extension for a Homebrew PHP and load it in what Vixen runs.
#[tauri::command]
async fn add_php_extension(manager: State<'_, Arc<AgentManager>>, id: String, extension: String) -> Result<(), String> {
    manager.add_php_extension(&id, &extension).await
}

/// Remove an extension Vixen added.
#[tauri::command]
fn remove_php_extension(manager: State<Arc<AgentManager>>, id: String, extension: String) -> Result<(), String> {
    manager.remove_php_extension(&id, &extension)
}

/// What a project runs with of each language, with the picks on the screen.
#[tauri::command]
async fn project_languages(manager: State<'_, Arc<AgentManager>>, project_id: String, picks: languages::Picks) -> Result<Vec<languages::ProjectLanguage>, String> {
    manager.project_languages(&project_id, &picks).await
}

/// The project's own `.env`, in its main checkout, for the editor.
#[tauri::command]
fn project_env(manager: State<Arc<AgentManager>>, project_id: String) -> Result<project_env::ProjectEnv, String> {
    project_env::read(&env_project_folder(&manager, &project_id)?)
}

/// Save the project's own `.env`, if it still holds what the editor opened with.
#[tauri::command]
fn save_project_env(manager: State<Arc<AgentManager>>, project_id: String, text: String, expected: Option<String>) -> Result<(), String> {
    project_env::save(&env_project_folder(&manager, &project_id)?, &text, expected.as_deref())
}

/// The folder of a project that has a `.env` to edit: any but No project's.
fn env_project_folder(manager: &AgentManager, project_id: &str) -> Result<std::path::PathBuf, String> {
    if project_id == agents::SCRATCH_ID {
        return Err("Chats without a project have no .env.".into());
    }
    let project = manager.projects().into_iter().find(|project| project.id == project_id).ok_or("That project no longer exists.")?;
    Ok(project.path)
}

#[tauri::command]
fn agent_dev_server(manager: State<Arc<AgentManager>>, id: String) -> Result<agents::DevServerView, String> {
    manager.dev_server(&id)
}

/// Start the agent's app if needed, wait until it answers, and open it in the browser.
#[tauri::command]
async fn preview_agent(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<String, String> {
    let url = manager.inner().clone().preview(&id).await?;
    open_with_system(std::slice::from_ref(&url))?;
    Ok(url)
}

/// Whether the browser is downloaded, for the pane to offer it.
#[tauri::command]
fn browser_status(browser: State<Arc<browser::Browser>>) -> browser::BrowserStatus {
    browser.status()
}

/// Open a task's browser pane at an address, or on its app.
#[tauri::command]
async fn open_browser_pane(hub: State<'_, Arc<hub::Hub>>, id: String, url: Option<String>, width: u32, height: u32, device: Device) -> Result<(), String> {
    hub.open_pane(&id, url.as_deref(), width, height, device).await
}

/// What a task's browser pane shows, once it's newer than what the window has.
#[tauri::command]
async fn look_at_browser_pane(hub: State<'_, Arc<hub::Hub>>, id: String, seen: u64, frame: u64) -> Result<BrowserView, String> {
    hub.pane(&id)?.look(seen, frame).await
}

/// Lay the page in a task's browser pane out for its size, as a desktop, tablet or phone shows it.
#[tauri::command]
async fn resize_browser_pane(hub: State<'_, Arc<hub::Hub>>, id: String, width: u32, height: u32, device: Device) -> Result<(), String> {
    hub.pane(&id)?.resize(width, height, device).await
}

/// Go back, forward, reload or stop in a task's browser pane.
#[tauri::command]
async fn step_browser_pane(hub: State<'_, Arc<hub::Hub>>, id: String, step: BrowserStep) -> Result<(), String> {
    hub.pane(&id)?.step(step).await
}

/// Pass the user's mouse and keys on to the page in a task's browser pane.
#[tauri::command]
async fn use_browser_pane(hub: State<'_, Arc<hub::Hub>>, id: String, inputs: Vec<PageInput>) -> Result<(), String> {
    hub.pane(&id)?.play(&inputs).await
}

/// Put what's selected on the page in a task's browser pane on the clipboard; with `cut`, it's
/// deleted there too. False when nothing is selected.
#[tauri::command]
async fn copy_from_browser_pane(hub: State<'_, Arc<hub::Hub>>, id: String, cut: bool) -> Result<bool, String> {
    let page = hub.pane(&id)?;
    let text = page.selected().await?;
    if text.is_empty() {
        return Ok(false);
    }
    write_clipboard(&text).await?;
    if cut {
        page.delete_selected().await?;
    }
    Ok(true)
}

/// Answer the dialog the page in a task's browser pane waits on.
#[tauri::command]
async fn answer_page_dialog(hub: State<'_, Arc<hub::Hub>>, id: String, accept: bool, text: String) -> Result<(), String> {
    hub.pane(&id)?.answer_dialog(accept, &text).await
}

/// The element at a place on the page in a task's browser pane, to comment on.
#[tauri::command]
async fn inspect_browser_pane(hub: State<'_, Arc<hub::Hub>>, id: String, x: f64, y: f64) -> Result<Option<PickedElement>, String> {
    hub.inspect_pane(&id, x, y).await
}

/// Close a task's browser pane for good, forgetting its cookies.
#[tauri::command]
async fn close_browser_pane(hub: State<'_, Arc<hub::Hub>>, id: String) -> Result<(), String> {
    hub.close_pane(&id).await;
    Ok(())
}

/// The user stopped the agent's app; auto-start leaves it stopped.
#[tauri::command]
fn stop_agent_dev_server(manager: State<Arc<AgentManager>>, id: String) {
    manager.stop_dev_server_for_user(&id);
}

/// Run one of the project's actions in the task's worktree, as the user picked it. Async, so it
/// runs where the command's process can be started.
#[tauri::command]
async fn run_action(manager: State<'_, Arc<AgentManager>>, id: String, action_id: String) -> Result<agents::actions::ActionRun, String> {
    manager.inner().run_action(&id, &action_id)
}

/// Stop an action that runs in the task, with everything it started.
#[tauri::command]
fn stop_action(manager: State<Arc<AgentManager>>, id: String, action_id: String) {
    manager.stop_action(&id, &action_id);
}

/// The latest run of each action in the task.
#[tauri::command]
fn action_runs(manager: State<Arc<AgentManager>>, id: String) -> Vec<agents::actions::ActionRun> {
    manager.action_runs(&id)
}

/// What an action's latest run in the task printed.
#[tauri::command]
fn action_output(manager: State<Arc<AgentManager>>, id: String, action_id: String) -> Result<agents::actions::ActionOutput, String> {
    manager.action_output(&id, &action_id)
}

/// The user opened a task: its app starts when auto-start is on for its project. Async, so
/// it runs where the app's process can be started.
#[tauri::command]
async fn agent_opened(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.inner().auto_start_dev_server(&id);
    manager.pull_request_opened(&id);
    Ok(())
}

/// Read a task's pull request on GitHub again. The task's "agent-changed" event brings what it says.
#[tauri::command]
async fn refresh_pull_request(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.refresh_pull_request(&id).await
}

/// Have the agent resolve its pull request's conflicts, or fix its failed checks, and push that.
#[tauri::command]
async fn fix_pull_request(manager: State<'_, Arc<AgentManager>>, id: String, problem: agents::pull_request_status::Problem) -> Result<(), String> {
    manager.inner().fix_prepared(&id, problem).await
}

#[tauri::command]
fn open_terminal(manager: State<Arc<AgentManager>>, id: String, cols: u16, rows: u16) -> Result<String, String> {
    manager.inner().open_terminal(&id, cols, rows)
}

#[tauri::command]
fn write_terminal(manager: State<Arc<AgentManager>>, id: String, data: String) -> Result<(), String> {
    manager.write_terminal(&id, &data)
}

#[tauri::command]
fn resize_terminal(manager: State<Arc<AgentManager>>, id: String, cols: u16, rows: u16) -> Result<(), String> {
    manager.resize_terminal(&id, cols, rows)
}

#[tauri::command]
fn close_terminal(manager: State<Arc<AgentManager>>, id: String) {
    manager.close_terminal(&id);
}

#[tauri::command]
fn project_branches(manager: State<Arc<AgentManager>>, project_id: String) -> Result<agents::Branches, String> {
    manager.branches(&project_id)
}

/// The commands the message box offers after a slash: an open agent's, or a new task's.
#[tauri::command]
async fn chat_commands(
    manager: State<'_, Arc<AgentManager>>,
    id: Option<String>,
    project_id: String,
    choice: Option<agents::ModelChoice>,
) -> Result<Vec<agents::commands::ChatCommand>, String> {
    manager.chat_commands(id.as_deref(), &project_id, choice.as_ref()).await
}

#[tauri::command]
fn send_to_agent(
    manager: State<Arc<AgentManager>>,
    id: String,
    text: String,
    images: Option<Vec<agents::Upload>>,
    files: Option<Vec<String>>,
    own_words: Option<String>,
) -> Result<(), String> {
    manager.send_typed(&id, &text, &images.unwrap_or_default(), &files.unwrap_or_default(), own_words.as_deref())
}

/// Attach a file to a message that's still being written: gives the id its bytes and its message go by.
#[tauri::command]
fn start_attachment(manager: State<Arc<AgentManager>>, name: String, size: u64) -> Result<String, String> {
    manager.start_attachment(&name, size)
}

/// The next piece of an attached file, as the request's raw body, with the file's id in a header.
#[tauri::command]
async fn add_to_attachment(manager: State<'_, Arc<AgentManager>>, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let file = request.headers().get("attachment").and_then(|id| id.to_str().ok()).ok_or("Vixen couldn't tell which file that was. Attach it again.")?;
    match request.body() {
        tauri::ipc::InvokeBody::Raw(piece) => manager.add_to_attachment(file, piece),
        // How Tauri passes bytes on when the window can't reach it directly.
        tauri::ipc::InvokeBody::Json(piece) => {
            let piece: Vec<u8> = serde_json::from_value(piece.clone()).map_err(|_| "Vixen couldn't read that file. Attach it again.")?;
            manager.add_to_attachment(file, &piece)
        }
    }
}

/// Take an attached file off a message that wasn't sent.
#[tauri::command]
fn discard_attachment(manager: State<Arc<AgentManager>>, file: String) {
    manager.discard_attachment(&file);
}

#[tauri::command]
fn attachment_data(manager: State<Arc<AgentManager>>, path: String) -> Result<String, String> {
    manager.attachment_data(&path)
}

#[tauri::command]
fn answer_permission(manager: State<Arc<AgentManager>>, id: String, request_id: String, allow: bool) -> Result<(), String> {
    manager.answer_permission(&id, &request_id, allow)
}

/// Approve an agent's plan, as edited (`plan`) or as written, and let it go on in `mode`.
#[tauri::command]
fn approve_plan(manager: State<Arc<AgentManager>>, id: String, request_id: String, mode: String, plan: Option<String>) -> Result<(), String> {
    manager.approve_plan(&id, &request_id, &mode, plan)
}

/// Answer a question an agent asked: the options picked, what the user wrote, or both.
#[tauri::command]
fn answer_question(manager: State<Arc<AgentManager>>, id: String, request_id: String, picked: Vec<String>, text: String) -> Result<(), String> {
    manager.answer_question(&id, &request_id, agents::question::QuestionAnswer { picked, text })
}

/// Keep an agent planning, telling it what should change in its plan.
#[tauri::command]
fn revise_plan(manager: State<Arc<AgentManager>>, id: String, request_id: String, feedback: String) -> Result<(), String> {
    manager.revise_plan(&id, &request_id, &feedback)
}

#[tauri::command]
fn continue_agent(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.continue_agent(&id)
}

/// Continue every task that was interrupted when Vixen closed, as room allows. Returns a
/// sentence to show about those that couldn't go on.
#[tauri::command]
async fn continue_all_agents(manager: State<'_, Arc<AgentManager>>) -> Result<Option<String>, String> {
    let manager = manager.inner().clone();
    // It takes snapshots with git and starts agents, which waits.
    tokio::task::spawn_blocking(move || manager.continue_all()).await.map_err(|e| format!("Vixen couldn't continue the tasks: {e}"))
}

/// Leave a task the Claude limit stopped as it is, rather than have it go on after the reset.
#[tauri::command]
fn cancel_limit_wait(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.cancel_limit_wait(&id)
}

#[tauri::command]
fn list_templates(state: State<AppState>) -> Vec<config::Template> {
    state.config.lock().unwrap().templates.clone()
}

#[tauri::command]
fn save_template(state: State<AppState>, name: String, text: String) -> Result<Vec<config::Template>, String> {
    let mut config = state.config.lock().unwrap();
    config.change_and_save(|config| config.save_template(&name, &text))?;
    Ok(config.templates.clone())
}

/// Change the template `original`, its name too, or add one with None. A name another has is refused.
#[tauri::command]
fn edit_template(state: State<AppState>, original: Option<String>, name: String, text: String) -> Result<Vec<config::Template>, String> {
    let mut config = state.config.lock().unwrap();
    config.change_and_save(|config| config.edit_template(original.as_deref(), &name, &text))?;
    Ok(config.templates.clone())
}

#[tauri::command]
fn delete_template(state: State<AppState>, name: String) -> Vec<config::Template> {
    let mut config = state.config.lock().unwrap();
    config.delete_template(&name);
    config.save();
    config.templates.clone()
}

fn schedule_views(config: &Config) -> Vec<schedules::ScheduleView> {
    let now = jiff::ZonedDateTime::now();
    config.schedules.iter().map(|schedule| schedule.view(&now)).collect()
}

#[tauri::command]
fn list_schedules(state: State<AppState>) -> Vec<schedules::ScheduleView> {
    schedule_views(&state.config.lock().unwrap())
}

#[tauri::command]
fn save_schedule(app: AppHandle, state: State<AppState>, manager: State<Arc<AgentManager>>, schedule: schedules::ScheduleInput) -> Result<Vec<schedules::ScheduleView>, String> {
    schedule.check_project(manager.projects_with_scratch().iter().any(|project| project.id == schedule.project_id))?;
    let mut config = state.config.lock().unwrap();
    config.change_and_save(|config| schedules::save(&mut config.schedules, schedule).map(drop))?;
    // The composer makes schedules too: Settings shows them at once.
    let _ = app.emit("schedules-changed", ());
    Ok(schedule_views(&config))
}

#[tauri::command]
fn delete_schedule(app: AppHandle, state: State<AppState>, id: String) -> Vec<schedules::ScheduleView> {
    let mut config = state.config.lock().unwrap();
    config.schedules.retain(|schedule| schedule.id != id);
    config.save();
    // Removed from the composer's dialog too: Settings shows it at once.
    let _ = app.emit("schedules-changed", ());
    schedule_views(&config)
}

fn trigger_views(config: &Config) -> Vec<triggers::TriggerView> {
    config.triggers.iter().map(triggers::Trigger::view).collect()
}

/// The triggers, with what each last did.
#[tauri::command]
fn list_triggers(state: State<AppState>) -> Vec<triggers::TriggerView> {
    trigger_views(&state.config.lock().unwrap())
}

/// Add or change a trigger, and look for it at once: what's there now starts nothing.
#[tauri::command]
fn save_trigger(state: State<AppState>, manager: State<Arc<AgentManager>>, trigger: triggers::TriggerInput) -> Result<Vec<triggers::TriggerView>, String> {
    trigger.check_project(manager.projects_with_scratch().iter().any(|project| project.id == trigger.project_id))?;
    let mut config = state.config.lock().unwrap();
    config.change_and_save(|config| triggers::save(&mut config.triggers, trigger))?;
    state.look_for_triggers.saved.notify_one();
    Ok(trigger_views(&config))
}

/// Remove a trigger. The tasks it started stay.
#[tauri::command]
fn delete_trigger(state: State<AppState>, id: String) -> Result<Vec<triggers::TriggerView>, String> {
    let mut config = state.config.lock().unwrap();
    config.change_and_save(|config| {
        config.triggers.retain(|trigger| trigger.picked.id != id);
        Ok(())
    })?;
    Ok(trigger_views(&config))
}

/// Start a schedule's task now, as if its time had come.
#[tauri::command]
fn run_schedule_now(state: State<AppState>, manager: State<Arc<AgentManager>>, id: String) -> Result<AgentView, String> {
    let mut view = None;
    schedules::run_now(&state.config, &id, &jiff::ZonedDateTime::now(), |schedule| {
        let started = manager.create_picked(&schedule.project_id, &schedule.prompt, Picks::default());
        let id = started.as_ref().map(|started| started.agent.id.clone()).map_err(Clone::clone);
        view = started.ok();
        id
    })?;
    view.ok_or_else(|| "The schedule's task couldn't start. Its row in Settings says why.".into())
}

#[tauri::command]
fn raise_budget(manager: State<Arc<AgentManager>>, id: String, more: f64) -> Result<(), String> {
    manager.raise_budget(&id, more)
}

#[tauri::command]
fn restore_checkpoint(manager: State<Arc<AgentManager>>, id: String, entry: usize) -> Result<(), String> {
    manager.restore_checkpoint(&id, entry)
}

/// Give an agent's reply a thumbs up or down; without `good`, take the rating back.
#[tauri::command]
fn rate_reply(manager: State<Arc<AgentManager>>, id: String, entry: usize, good: Option<bool>) -> Result<(), String> {
    manager.rate_reply(&id, entry, good)
}

/// What to start from when the user wants one of their messages kept as a project instruction.
#[tauri::command]
fn suggest_instruction(manager: State<Arc<AgentManager>>, id: String, entry: usize) -> Result<String, String> {
    manager.suggest_instruction(&id, entry)
}

/// Keep an instruction for the agent's project: one Vixen offered from the message at `offered`, or the user's own.
#[tauri::command]
fn keep_instruction(manager: State<Arc<AgentManager>>, id: String, text: String, offered: Option<usize>) -> Result<agents::KeptInstruction, String> {
    manager.keep_instruction(&id, &text, offered)
}

/// Don't offer the instruction from the message at `entry` again.
#[tauri::command]
fn dismiss_instruction(manager: State<Arc<AgentManager>>, id: String, entry: usize) -> Result<(), String> {
    manager.dismiss_instruction(&id, entry)
}

/// Have an agent answer again what its last reply answered, from the files as they were then.
#[tauri::command]
fn redo_reply(manager: State<Arc<AgentManager>>, id: String, reply: usize) -> Result<(), String> {
    manager.redo_reply(&id, reply)
}

/// Start a new task from this one: as it is now, or from before the user message at `entry`.
#[tauri::command]
fn fork_agent(manager: State<Arc<AgentManager>>, id: String, entry: Option<usize>) -> Result<AgentView, String> {
    manager.fork(&id, entry)
}

/// Ask a question beside a task, in its side conversation. Gives that conversation's agent.
#[tauri::command]
fn ask_side(manager: State<Arc<AgentManager>>, id: String, question: String) -> Result<AgentView, String> {
    manager.ask_side(&id, &question)
}

/// Make a side conversation a task of its own, with its history.
#[tauri::command]
fn keep_side(manager: State<Arc<AgentManager>>, id: String) -> Result<AgentView, String> {
    manager.keep_side(&id)
}

#[tauri::command]
fn stop_agent(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.stop(&id)
}

#[tauri::command]
fn set_agent_effort(manager: State<Arc<AgentManager>>, id: String, effort: Option<String>) -> Result<(), String> {
    manager.set_effort(&id, effort)
}

#[tauri::command]
fn set_agent_model(manager: State<Arc<AgentManager>>, id: String, choice: Option<ModelChoice>) -> Result<(), String> {
    manager.set_model(&id, choice)
}

#[tauri::command]
fn set_agent_permission_mode(manager: State<Arc<AgentManager>>, id: String, permission_mode: Option<String>) -> Result<(), String> {
    manager.set_permission_mode(&id, permission_mode)
}

/// Go on over the daily or weekly spending limit that's reached, for the rest of today.
#[tauri::command]
async fn go_on_over_limit(manager: State<'_, Arc<AgentManager>>) -> Result<(), String> {
    manager.go_on_over_limit();
    Ok(())
}

/// The last seven days' spending, by project and by provider, for the usage card.
#[tauri::command]
fn spending(manager: State<Arc<AgentManager>>) -> agents::spending::Spending {
    manager.spending()
}

/// The spending of the last `days` days and how its tasks ended, for the usage history.
/// Go on with a task the Claude limit stopped on another account; an empty one is the default.
#[tauri::command]
async fn continue_on_account(manager: State<'_, Arc<AgentManager>>, id: String, account: String) -> Result<(), String> {
    manager.continue_on_account(&id, agents::accounts::picked(&account)).await
}

/// The Claude accounts tasks can run on, the default one first.
#[tauri::command]
fn claude_accounts(manager: State<Arc<AgentManager>>) -> Vec<agents::accounts::ClaudeAccount> {
    manager.claude_accounts()
}

/// Whether each Claude account is signed in, and to what.
#[tauri::command]
async fn claude_sign_ins(manager: State<'_, Arc<AgentManager>>) -> Result<Vec<agents::accounts::ClaudeSignIn>, String> {
    manager.claude_sign_ins().await
}

/// Add a Claude account, and open Terminal to sign in to it.
#[tauri::command]
async fn add_claude_account(manager: State<'_, Arc<AgentManager>>, name: String) -> Result<(), String> {
    let id = manager.add_claude_account(&name)?;
    open_with_system(&[manager.claude_account_sign_in_script(&id).await?.display().to_string()])
}

#[tauri::command]
fn rename_claude_account(manager: State<Arc<AgentManager>>, id: String, name: String) -> Result<(), String> {
    manager.rename_claude_account(&id, &name)
}

/// Sign in to an extra Claude account in Terminal.
#[tauri::command]
async fn sign_in_to_claude_account(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<(), String> {
    open_with_system(&[manager.claude_account_sign_in_script(&id).await?.display().to_string()])
}

/// Sign out of an extra Claude account and take it off the list. Gives the folder its
/// conversations stay in.
#[tauri::command]
async fn remove_claude_account(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<String, String> {
    manager.remove_claude_account(&id).await.map(|folder| folder.display().to_string())
}

#[tauri::command]
fn usage_history(manager: State<Arc<AgentManager>>, days: i64) -> agents::spending::History {
    manager.usage_history(days)
}

#[tauri::command]
fn claude_usage(manager: State<Arc<AgentManager>>) -> Option<agents::stream::Usage> {
    manager.usage()
}

#[tauri::command]
fn mark_agent_seen(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.mark_seen(&id)
}

/// Have a finished task ask to be looked at again.
#[tauri::command]
fn mark_agent_unseen(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.mark_unseen(&id)
}

/// Give a task the name the user typed. Its branch keeps its own.
#[tauri::command]
fn rename_agent(manager: State<Arc<AgentManager>>, id: String, title: String) -> Result<(), String> {
    manager.rename(&id, &title)
}

/// Have a model name a task again, after what was asked in it.
#[tauri::command]
async fn regenerate_agent_title(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.regenerate_title(&id).await
}

/// Keep a task on top of the sidebar, or let it go back to its place.
#[tauri::command]
fn pin_agent(manager: State<Arc<AgentManager>>, id: String, pinned: bool) -> Result<(), String> {
    manager.set_pinned(&id, pinned)
}

/// Put a task on hold, until the user brings it back or until `until`. Returns a sentence to show
/// when something of its app still runs.
#[tauri::command]
async fn hold_agent(manager: State<'_, Arc<AgentManager>>, id: String, until: Option<clock::Stamp>) -> Result<Option<String>, String> {
    manager.hold(&id, until, clock::Stamp::now()).await
}

/// Bring a task back from hold.
#[tauri::command]
fn bring_back_agent(manager: State<Arc<AgentManager>>, id: String) -> Result<(), String> {
    manager.take_off_hold(&id)
}

/// The agent's changes, and the fingerprint of those files that merging takes back.
#[tauri::command]
async fn agent_diff(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<agents::diff::AgentDiff, String> {
    manager.diff(&id).await
}

/// Mark a file of a task's changes as viewed, as they were on screen, or take the mark away.
#[tauri::command]
fn set_file_viewed(manager: State<Arc<AgentManager>>, id: String, path: String, fingerprint: Option<String>) -> Result<(), String> {
    manager.set_file_viewed(&id, path, fingerprint)
}

/// Merge the agent's work, only while its files are still those the user reviewed.
#[tauri::command]
async fn merge_agent(manager: State<'_, Arc<AgentManager>>, id: String, message: String, reviewed: String) -> Result<String, String> {
    manager.merge_reviewed(&id, &message, &reviewed).await
}

#[tauri::command]
async fn open_pull_request(manager: State<'_, Arc<AgentManager>>, id: String, message: String) -> Result<String, String> {
    manager.open_pull_request(&id, &message).await.inspect(|_| manager.pull_request_pushed(&id))
}

/// Where a task's branch stands: what's left to commit and push. Its pull request is read again
/// too, unless that was just done.
#[tauri::command]
async fn branch_state(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<agents::finish::BranchState, String> {
    manager.pull_request_opened(&id);
    manager.branch_state(&id).await
}

/// Merge a task's pull request on GitHub, only at the commit the user was shown.
#[tauri::command]
async fn merge_pull_request(manager: State<'_, Arc<AgentManager>>, id: String, head: String) -> Result<String, String> {
    manager.merge_pull_request(&id, &head).await
}

/// Commit the agent's work on its branch; an empty message is written from the changes.
#[tauri::command]
async fn commit_agent(manager: State<'_, Arc<AgentManager>>, id: String, message: String) -> Result<String, String> {
    manager.commit(&id, &message).await
}

/// Commit the agent's work and push its branch; an empty message is written from the changes.
#[tauri::command]
async fn push_agent(manager: State<'_, Arc<AgentManager>>, id: String, message: String) -> Result<String, String> {
    manager.push(&id, &message).await.inspect(|_| manager.pull_request_pushed(&id))
}

/// A commit message a model writes for the agent's work, to show before it's used.
#[tauri::command]
async fn write_commit_message(manager: State<'_, Arc<AgentManager>>, id: String, whole_branch: bool) -> Result<String, String> {
    manager.write_commit_message(&id, whole_branch).await
}

#[tauri::command]
async fn discard_agent(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<Option<String>, String> {
    manager.discard(&id).await
}

/// Archived tasks, for the archive list.
#[tauri::command]
fn list_archived(manager: State<Arc<AgentManager>>) -> Vec<agents::ArchivedTask> {
    manager.archived()
}

/// A project's code as a graph: its files, their definitions, and which import which.
#[tauri::command]
async fn code_graph(manager: State<'_, Arc<AgentManager>>, project_id: String) -> Result<code_map::graph::CodeGraph, String> {
    manager.code_graph(&project_id).await
}

/// The places in conversations that mention every word of `query`, for ⌘K.
#[tauri::command]
async fn search_conversations(manager: State<'_, Arc<AgentManager>>, query: String) -> Result<Vec<agents::ConversationHit>, String> {
    // Off the main thread: long conversations take a while to read through.
    let manager = manager.inner().clone();
    tokio::task::spawn_blocking(move || manager.search_conversations(&query)).await.map_err(|e| format!("Searching the conversations failed: {e}"))
}

#[tauri::command]
async fn archive_agent(manager: State<'_, Arc<AgentManager>>, id: String) -> Result<Option<String>, String> {
    manager.archive(&id).await
}

/// What each task takes on disk, for Settings › Storage.
#[tauri::command]
async fn task_sizes(manager: State<'_, Arc<AgentManager>>) -> Result<Vec<agents::disk::TaskSize>, String> {
    manager.task_sizes().await
}

/// Delete a folder under the worktree root that no task owns, from Settings › Storage.
#[tauri::command]
async fn delete_leftover_folder(manager: State<'_, Arc<AgentManager>>, path: String) -> Result<(), String> {
    manager.delete_leftover_folder(std::path::Path::new(&path)).await
}

/// Delete the tasks archived more than `days` days ago.
#[tauri::command]
async fn clean_up_archived(manager: State<'_, Arc<AgentManager>>, days: u32) -> Result<agents::clean_up::CleanUp, String> {
    Ok(manager.clean_up_archived(days).await)
}

/// What Vixen would delete by itself now, with tasks deleted `days` days after they were archived.
#[tauri::command]
async fn clean_up_preview(manager: State<'_, Arc<AgentManager>>, days: u32) -> Result<agents::clean_up::CleanUpPreview, String> {
    Ok(manager.clean_up_preview(days).await)
}

#[tauri::command]
fn restore_agent(manager: State<Arc<AgentManager>>, id: String) -> Result<AgentView, String> {
    manager.restore(&id)
}

/// The files a task's replies name that exist, by name; null for the others.
#[tauri::command]
async fn find_agent_files(manager: State<'_, Arc<AgentManager>>, id: String, names: Vec<String>) -> Result<Vec<Option<String>>, String> {
    manager.find_files(&id, names).await
}

/// One of a task's files, to show beside its conversation.
#[tauri::command]
async fn read_agent_file(manager: State<'_, Arc<AgentManager>>, id: String, path: String) -> Result<agents::files::AgentFile, String> {
    manager.read_file(&id, path).await
}

/// Save the user's edit of one of a task's files, if it still holds what the editor opened with.
#[tauri::command]
async fn save_agent_file(manager: State<'_, Arc<AgentManager>>, id: String, path: String, text: String, expected: String) -> Result<agents::edit_file::FileSave, String> {
    manager.save_file(&id, path, text, expected).await
}

/// Open one of a task's files in the chosen editor.
#[tauri::command]
fn open_agent_file(app: AppHandle, manager: State<Arc<AgentManager>>, id: String, path: String) -> Result<(), String> {
    let file = manager.file_on_disk(&id, &path)?;
    open_with_system(&settings::open_arguments("editor", &file, &preferences(&app)))
}

/// Open the agent's worktree in the chosen editor, terminal or Finder.
#[tauri::command]
fn open_agent_in(app: AppHandle, manager: State<Arc<AgentManager>>, id: String, target: String) -> Result<(), String> {
    let worktree = manager.worktree_of(&id)?;
    open_with_system(&settings::open_arguments(&target, &worktree, &preferences(&app)))
}

/// Open a project's own folder in the chosen editor, terminal or Finder.
#[tauri::command]
fn open_project_in(app: AppHandle, manager: State<Arc<AgentManager>>, project_id: String, target: String) -> Result<(), String> {
    let project = manager.projects().into_iter().find(|project| project.id == project_id).ok_or("That project is no longer in Vixen.")?;
    open_with_system(&settings::open_arguments(&target, &project.path, &preferences(&app)))
}

/// The clipboard's text, for Paste in Vixen's own right-click menu (the web view may not read it).
#[tauri::command]
fn read_clipboard() -> Result<String, String> {
    let output = std::process::Command::new("/usr/bin/pbpaste").output().map_err(|e| format!("Couldn't read the clipboard: {e}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Put text on the clipboard. The web view only may just after a click or key, not once an answer came.
async fn write_clipboard(text: &str) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let failed = |e: std::io::Error| format!("Couldn't copy: {e}");
    let mut child = tokio::process::Command::new("/usr/bin/pbcopy")
        // Without it, pbcopy takes the text for Mac Roman when Vixen was opened from Finder.
        .env("LC_CTYPE", "UTF-8")
        .stdin(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes()).await.map_err(failed)?;
    }
    let status = child.wait().await.map_err(failed)?;
    if status.success() { Ok(()) } else { Err("The clipboard didn't take the text. Try again.".into()) }
}

// ---- Settings ---------------------------------------------------------------

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct SoundOption {
    value: &'static str,
    label: &'static str,
    group: &'static str,
}

/// macOS's own sounds first, then Vixen's.
fn sound_options() -> Vec<SoundOption> {
    let system = config::SOUNDS.iter().map(|(value, label)| SoundOption { value, label, group: "macOS" });
    let vixens = config::VIXEN_SOUNDS.iter().map(|(value, label)| SoundOption { value, label, group: "Vixen" });
    system.chain(vixens).collect()
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct SettingsView {
    preferences: Preferences,
    open_at_login: bool,
    editors: Vec<String>,
    terminals: Vec<String>,
    sounds: Vec<SoundOption>,
    providers: Vec<Provider>,
    provider_kinds: &'static [providers::Kind],
    /// Web search services and the last four characters of their saved keys.
    search_services: Vec<SearchService>,
    claude_path: Option<String>,
    /// The other coding CLIs agents can run in, and where the login shell finds them.
    clis: Vec<CliView>,
    /// Every coding CLI's version and updates.
    coding_tools: Vec<agents::cli_updates::CodingToolView>,
    worktree_root: String,
    data_dir: String,
    version: String,
    templates: Vec<config::Template>,
    schedules: Vec<schedules::ScheduleView>,
    /// Tasks that start when something happens.
    triggers: Vec<triggers::TriggerView>,
    /// The end of the saved Linear API key; empty when there's none.
    linear_key_hint: String,
    /// The end of the saved Sentry token; empty when there's none.
    sentry_token_hint: String,
    /// Where phone notifications go.
    phone: PhoneView,
    /// The browser agents use to try their app.
    browser: browser::BrowserStatus,
    /// Where test suites read caught mail; empty until the hub listens.
    mail_api: String,
    /// The server caught mail is sent on through, and whether its password is saved.
    relay: mail_relay::Relay,
    relay_password: bool,
    /// How Vixen's entry stands in each coding agent outside Vixen.
    coding_agents: Vec<coding_agents::ClientStatus>,
}

/// A coding CLI agents can run in, for the Settings page and the model picker.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct CliView {
    /// Its built-in provider's id.
    provider: &'static str,
    name: &'static str,
    /// Where the login shell finds it; None when it isn't installed.
    path: Option<String>,
    /// What to do when it isn't there, or to sign in when it is.
    help: String,
}

/// The coding CLIs besides Claude Code; empty until the login shell has been read.
fn cli_views(manager: &AgentManager) -> Vec<CliView> {
    if manager.claude_path().is_none() {
        return Vec::new();
    }
    [(providers::CODEX, agents::cli::CODEX), (providers::GEMINI_CLI, agents::cli::GEMINI)]
        .into_iter()
        .map(|(provider, cli)| {
            let path = manager.cli_path(cli.program);
            let help = if path.is_some() { format!("Found through your login shell. Run `{}` once in a terminal to sign in.", cli.program) } else { cli.missing() };
            CliView { provider, name: cli.name, path: path.map(|path| path.display().to_string()), help }
        })
        .collect()
}

#[tauri::command]
fn get_settings(
    app: AppHandle,
    state: State<AppState>,
    manager: State<Arc<AgentManager>>,
    browser: State<Arc<browser::Browser>>,
    hub: State<Arc<hub::Hub>>,
) -> Result<SettingsView, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let roots = settings::application_roots(&home);
    let (preferences, providers, templates, schedules, triggers) = {
        let config = state.config.lock().unwrap();
        (config.preferences.clone(), config.providers.clone(), config.templates.clone(), schedule_views(&config), trigger_views(&config))
    };
    // Keep the chosen app in the list even if it was uninstalled since.
    let with_chosen = |mut apps: Vec<String>, chosen: &str| {
        if !apps.iter().any(|app| app == chosen) {
            apps.push(chosen.to_string());
        }
        apps
    };
    Ok(SettingsView {
        open_at_login: settings::login_item_path(&home).exists(),
        editors: with_chosen(settings::installed_apps(config::EDITORS, &roots), &preferences.editor),
        terminals: with_chosen(settings::installed_apps(config::TERMINALS, &roots), &preferences.terminal),
        sounds: sound_options(),
        providers,
        provider_kinds: providers::KINDS,
        search_services: search_services(&state),
        claude_path: manager.claude_path().map(|path| path.display().to_string()),
        clis: cli_views(&manager),
        coding_tools: manager.coding_tools(),
        worktree_root: manager.worktree_root().display().to_string(),
        data_dir: state.data_dir.display().to_string(),
        version: app.package_info().version.to_string(),
        preferences,
        templates,
        schedules,
        triggers,
        sentry_token_hint: state.key_of(config::SENTRY_ACCOUNT).map(|token| providers::key_hint(&token)).unwrap_or_default(),
        linear_key_hint: state.key_of(config::LINEAR_ACCOUNT).map(|key| providers::key_hint(&key)).unwrap_or_default(),
        phone: phone_view(&app),
        browser: browser.status(),
        mail_api: match hub.port() {
            0 => String::new(),
            port => format!("http://127.0.0.1:{port}/api/mails"),
        },
        relay: state.config.lock().unwrap().relay.clone(),
        relay_password: state.key_of(mail_relay::PASSWORD_ACCOUNT).is_some(),
        coding_agents: coding_agents::statuses(&home),
    })
}

/// Download the browser agents use; progress arrives as `browser-changed` events.
#[tauri::command]
async fn install_browser(browser: State<'_, Arc<browser::Browser>>) -> Result<browser::BrowserStatus, String> {
    browser.install().await?;
    Ok(browser.status())
}

#[tauri::command]
async fn remove_browser(browser: State<'_, Arc<browser::Browser>>) -> Result<browser::BrowserStatus, String> {
    browser.remove().await?;
    Ok(browser.status())
}

#[tauri::command]
fn save_preferences(
    app: AppHandle,
    state: State<AppState>,
    manager: State<Arc<AgentManager>>,
    dictation: State<dictation::Dictation>,
    preferences: Preferences,
) -> Result<(), String> {
    {
        let mut config = state.config.lock().unwrap();
        preferences.validate(&config.providers)?;
        // Only its own command flips it, since that edits coding agents' settings files.
        config.change_and_save(|config| {
            config.preferences = Preferences { coding_agents_mcp: config.preferences.coding_agents_mcp, ..preferences.clone() };
            Ok(())
        })?;
    }
    if !preferences.dictation {
        dictation.cancel();
    }
    apply_preferences(&app, &manager, &preferences);
    Ok(())
}

/// Start dictating in the message box, in a recording the window calls `session`. Answers once
/// the microphone is on, or with false when it was stopped before that.
#[tauri::command]
async fn start_dictation(state: State<'_, AppState>, dictation: State<'_, dictation::Dictation>, session: String) -> Result<bool, String> {
    let (on, language) = {
        let preferences = &state.config.lock().unwrap().preferences;
        (preferences.dictation, preferences.dictation_language.clone())
    };
    if !on {
        return Err("Switch on Dictation in Settings › General first.".into());
    }
    dictation.start(session, language).await
}

/// Close the microphone; with `keep_last_words`, what was just said still comes.
#[tauri::command]
fn stop_dictation(dictation: State<dictation::Dictation>, session: String, keep_last_words: bool) {
    dictation.stop(session, keep_last_words);
}

/// The fonts Settings offers for code.
#[tauri::command]
async fn code_fonts() -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(fonts::code_fonts).await.map_err(|e| format!("Vixen couldn't list this Mac's fonts: {e}"))
}

/// The languages Settings offers for dictation.
#[tauri::command]
async fn dictation_languages(dictation: State<'_, dictation::Dictation>) -> Result<Vec<dictation::DictationLanguage>, String> {
    dictation.languages().await
}

/// The window can't show that it's listening any more, so it stops.
fn stop_listening(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<dictation::Dictation>() {
        dictation.cancel();
    }
}

/// Vixen's settings, where the coding agents switch and what it made are kept.
struct ConfigSettings(Arc<Mutex<Config>>);

impl coding_agents::Settings for ConfigSettings {
    fn switched_on(&self) -> bool {
        self.0.lock().unwrap().preferences.coding_agents_mcp
    }
    fn record(&self) -> coding_agents::Record {
        self.0.lock().unwrap().coding_agents.clone()
    }
    fn save(&self, on: bool, record: &coding_agents::Record) -> Result<(), String> {
        let mut config = self.0.lock().unwrap();
        config.change_and_save(|config| {
            config.preferences.coding_agents_mcp = on;
            config.coding_agents = record.clone();
            Ok(())
        })
    }
}

/// Add Vixen's tools to Claude Code, Codex and Cursor, or take them out again. Returns how
/// each coding agent's entry stands now.
#[tauri::command]
async fn set_coding_agents_mcp(app: AppHandle, hub: State<'_, Arc<hub::Hub>>, enabled: bool) -> Result<Vec<coding_agents::ClientStatus>, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let settings = ConfigSettings(app.state::<AppState>().config.clone());
    let hub = hub.inner().clone();
    // The Keychain and the files are slow work for the async runtime's threads.
    tauri::async_runtime::spawn_blocking(move || {
        let accept = |token: Option<&str>| hub.set_external_token(token);
        coding_agents::switch(&home, enabled, hub.port(), &coding_agents::Keychain, &settings, &accept)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct SearchService {
    id: &'static str,
    name: &'static str,
    key_url: &'static str,
    key_hint: String,
}

fn search_services(state: &AppState) -> Vec<SearchService> {
    engine::SEARCH_SERVICES
        .iter()
        .map(|(id, name, key_url)| SearchService {
            id,
            name,
            key_url,
            key_hint: state.key_of(&config::search_account(id)).map(|key| providers::key_hint(&key)).unwrap_or_default(),
        })
        .collect()
}

/// Save a web search service's key in the Keychain; an empty key removes it.
#[tauri::command]
fn set_search_key(app: AppHandle, service: String, key: String) -> Result<Vec<SearchService>, String> {
    if service.is_empty() || !config::WEB_SEARCH.contains(&service.as_str()) {
        return Err(format!("Unknown search service: {service}"));
    }
    let key = key.trim().to_string();
    let account = config::search_account(&service);
    if key.is_empty() {
        secrets::delete(&account);
    } else {
        providers::validate_key(&key)?;
        secrets::set(&account, &key)?;
    }
    let state = app.state::<AppState>();
    state.keys.lock().unwrap().insert(account, (!key.is_empty()).then_some(key));
    apply_preferences(&app, &app.state::<Arc<AgentManager>>(), &preferences(&app));
    Ok(search_services(&state))
}

/// Save the Linear API key in the Keychain; an empty key removes it. Returns the end of the saved key.
#[tauri::command]
fn set_linear_key(app: AppHandle, key: String) -> Result<String, String> {
    set_service_key(&app, config::LINEAR_ACCOUNT, &key)
}

/// Save the Sentry token in the Keychain; an empty one removes it. Returns the end of the saved token.
#[tauri::command]
fn set_sentry_token(app: AppHandle, token: String) -> Result<String, String> {
    let hint = set_service_key(&app, config::SENTRY_ACCOUNT, &token)?;
    app.state::<AppState>().look_for_triggers.saved.notify_one();
    Ok(hint)
}

/// Keep `key` as the Keychain's `account` and have agents use it; an empty one removes it.
/// Returns the end of the saved key.
fn set_service_key(app: &AppHandle, account: &str, key: &str) -> Result<String, String> {
    let key = key.trim().to_string();
    if key.is_empty() {
        secrets::delete(account);
    } else {
        providers::validate_key(&key)?;
        secrets::set(account, &key)?;
    }
    let state = app.state::<AppState>();
    state.keys.lock().unwrap().insert(account.to_string(), (!key.is_empty()).then(|| key.clone()));
    apply_preferences(app, &app.state::<Arc<AgentManager>>(), &preferences(app));
    Ok(if key.is_empty() { String::new() } else { providers::key_hint(&key) })
}

fn apply_preferences(app: &AppHandle, manager: &AgentManager, preferences: &Preferences) {
    reports::set_sending(preferences.error_reports);
    let state = app.state::<AppState>();
    let providers = state.config.lock().unwrap().providers.clone();
    manager.set_options(settings::agent_options(preferences, &providers, |id| state.key_of(id)));
    if let Some(mails) = app.try_state::<Arc<MailStore>>() {
        mails.set_limit(preferences.mails_to_keep());
        update_badge(app);
    }
    if let Some(webhooks) = app.try_state::<Arc<webhooks::Webhooks>>() {
        webhooks.store.set_limit(preferences.webhooks_to_keep());
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_theme(match preferences.appearance.as_str() {
            "light" => Some(tauri::Theme::Light),
            "dark" => Some(tauri::Theme::Dark),
            _ => None,
        });
    }
    usage_menu::refresh(app);
}

// ---- AI providers -------------------------------------------------------------

/// What a provider change sends back: every provider, and the preferences, whose default
/// model may have fallen back to Claude Code's sign-in.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct ProvidersView {
    providers: Vec<Provider>,
    preferences: Preferences,
}

/// Change the providers under the config lock, save, and give agents the new endpoints.
fn change_providers<T>(app: &AppHandle, change: impl FnOnce(&mut Vec<Provider>) -> Result<T, String>) -> Result<ProvidersView, String> {
    let state = app.state::<AppState>();
    let (providers, preferences) = {
        let mut config = state.config.lock().unwrap();
        let mut providers = config.providers.clone();
        change(&mut providers)?;
        config.change_and_save(|config| {
            config.set_providers(providers.clone());
            Ok(())
        })?;
        (providers, config.preferences.clone())
    };
    apply_preferences(app, &app.state::<Arc<AgentManager>>(), &preferences);
    Ok(ProvidersView { providers, preferences })
}

fn new_provider_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    format!("p{nanos:x}")
}

fn find_provider<'a>(providers: &'a mut [Provider], id: &str) -> Result<&'a mut Provider, String> {
    providers.iter_mut().find(|provider| provider.id == id).ok_or_else(|| "That provider no longer exists.".to_string())
}

#[tauri::command]
fn add_provider(app: AppHandle, kind: String) -> Result<ProvidersView, String> {
    let kind = providers::kind(&kind).ok_or_else(|| format!("Unknown provider: {kind}"))?;
    change_providers(&app, |providers| providers::add(providers, kind, new_provider_id()))
}

/// Name, base URL, switched on, and which models are on. The key and the model list have their own commands.
#[tauri::command]
fn save_provider(app: AppHandle, provider: Provider) -> Result<ProvidersView, String> {
    change_providers(&app, |providers| {
        let current = find_provider(providers, &provider.id)?;
        provider.validate(current)?;
        *current = Provider { name: provider.name.trim().to_string(), base_url: provider.base_url.trim().to_string(), ..provider };
        Ok(())
    })
}

#[tauri::command]
fn remove_provider(app: AppHandle, id: String) -> Result<ProvidersView, String> {
    let view = change_providers(&app, |providers| providers::remove(providers, &id))?;
    secrets::delete(&id);
    app.state::<AppState>().keys.lock().unwrap().remove(&id);
    Ok(view)
}

/// Save a key in the Keychain; an empty key removes it.
#[tauri::command]
fn set_provider_key(app: AppHandle, id: String, key: String) -> Result<ProvidersView, String> {
    let key = key.trim().to_string();
    if !app.state::<AppState>().config.lock().unwrap().providers.iter().any(|provider| provider.id == id) {
        return Err("That provider no longer exists.".into());
    }
    if key.is_empty() {
        secrets::delete(&id);
    } else {
        providers::validate_key(&key)?;
        secrets::set(&id, &key)?;
    }
    app.state::<AppState>().keys.lock().unwrap().insert(id.clone(), (!key.is_empty()).then(|| key.clone()));
    change_providers(&app, |providers| {
        find_provider(providers, &id)?.key_hint = providers::key_hint(&key);
        Ok(())
    })
}

/// Ask the provider for every model the key can use.
#[tauri::command]
async fn refresh_provider_models(app: AppHandle, id: String) -> Result<ProvidersView, String> {
    let provider = app.state::<AppState>().config.lock().unwrap().providers.iter().find(|provider| provider.id == id).cloned().ok_or("That provider no longer exists.")?;
    let key = app.state::<AppState>().key_of(&id);
    let listed = providers::fetch_models(&provider, key.as_deref()).await?;
    if listed.is_empty() {
        return Err(format!("{} has no models for this key.", provider.name));
    }
    change_providers(&app, |providers| {
        find_provider(providers, &id)?.take_listing(listed);
        Ok(())
    })
}

#[tauri::command]
fn set_open_at_login(app: AppHandle, enabled: bool) -> Result<(), String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    settings::set_login_item(&home, &login_item_program(&app)?, enabled)
}

/// What the login item runs for this build: see `settings::login_item_program`.
fn login_item_program(app: &AppHandle) -> Result<Vec<String>, String> {
    let executable = std::env::current_exe().map_err(|e| format!("Vixen couldn't find its own program: {e}"))?;
    Ok(settings::login_item_program(&executable, (!cfg!(debug_assertions)).then_some(app.config().identifier.as_str())))
}

#[tauri::command]
fn play_sound(app: AppHandle, name: String) -> Result<(), String> {
    if name.is_empty() || !config::is_sound(&name) {
        return Err(format!("Unknown sound: {name}"));
    }
    settings::run_notification(settings::Notification { banner: None, sound: settings::sound_files(&name, &vixen_sounds(&app)) });
    Ok(())
}

/// Show Vixen's worktrees or data folder in Finder, or with `path` one folder in the worktrees.
#[tauri::command]
fn reveal_folder(state: State<AppState>, manager: State<Arc<AgentManager>>, which: String, path: Option<String>) -> Result<(), String> {
    let folder = match which.as_str() {
        "worktrees" => manager.worktree_root().to_path_buf(),
        "data" => state.data_dir.clone(),
        "worktree" => {
            let folder = std::path::PathBuf::from(path.unwrap_or_default());
            let root = manager.worktree_root().canonicalize().map_err(|e| e.to_string())?;
            if !folder.canonicalize().is_ok_and(|folder| folder.starts_with(&root) && folder != root) {
                return Err("That folder is no longer in Vixen's worktrees.".into());
            }
            return open_with_system(&[folder.display().to_string()]);
        }
        _ => return Err(format!("Unknown folder: {which}")),
    };
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    open_with_system(&[folder.display().to_string()])
}

// ---- Shared -----------------------------------------------------------------

/// What the setup page shows: Claude Code, API keys in the login shell, and Vixen's tools.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
struct SetupView {
    claude: setup::ClaudeCodeStatus,
    keys: Vec<setup::FoundKey>,
    tools: Vec<setup::Tool>,
    browser: browser::BrowserStatus,
    mail: MailServerStatus,
}

#[tauri::command]
async fn setup_status(manager: State<'_, Arc<AgentManager>>, browser: State<'_, Arc<browser::Browser>>, server: State<'_, MailServer>) -> Result<SetupView, String> {
    let launch = manager.launch_ready().await?;
    let (claude, tools) = tokio::join!(setup::claude_code(&launch), setup::tools(&launch.env));
    Ok(SetupView { claude, keys: setup::keys_in(&launch.env), tools, browser: browser.status(), mail: server.status.lock().unwrap().clone() })
}

/// The git projects Claude Code has worked in that aren't added yet, most recent first.
#[tauri::command]
async fn find_projects(app: AppHandle, manager: State<'_, Arc<AgentManager>>) -> Result<Vec<setup::FoundProject>, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let launch = manager.launch_ready().await?;
    // A home folder kept in git (dotfiles) isn't a project.
    let known: Vec<PathBuf> = manager.projects().into_iter().map(|project| project.path).chain([home.clone()]).collect();
    let dir = setup::claude_projects_dir(&launch.env, &home);
    tokio::task::spawn_blocking(move || setup::find_projects(&dir, &known)).await.map_err(|e| format!("Couldn't look for projects: {e}"))
}

/// The folders in `path` whose names start with `prefix`, for typing a project's path.
#[tauri::command]
fn list_folders(app: AppHandle, path: String, prefix: String) -> Result<Vec<setup::Folder>, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    setup::folders_in(Path::new(&path), &prefix, &home)
}

/// Add a provider with the API key the login shell has for it.
#[tauri::command]
async fn add_provider_from_shell(app: AppHandle, manager: State<'_, Arc<AgentManager>>, kind: String) -> Result<ProvidersView, String> {
    let launch = manager.launch_ready().await?;
    let key = setup::key_for(&launch.env, &kind).ok_or("Your login shell has no key for that provider any more. Add one on the Settings page.")?;
    let view = add_provider(app.clone(), kind)?;
    let id = view.providers.last().map(|provider| provider.id.clone()).ok_or("The provider couldn't be added. Try again.")?;
    set_provider_key(app, id, key)
}

/// Sign in to Claude Code in Terminal, installing it first if it isn't there.
#[tauri::command]
async fn sign_in_to_claude(state: State<'_, AppState>, manager: State<'_, Arc<AgentManager>>) -> Result<(), String> {
    let launch = manager.launch_ready().await?;
    let claude = agents::shell_env::is_executable(&launch.claude).then_some(launch.claude.as_path());
    let script = setup::write_sign_in_script(&state.data_dir, claude)?;
    open_with_system(&[script.display().to_string()])
}

/// Show the setup page on start: it hasn't been finished, and there's no project yet.
#[tauri::command]
fn needs_setup(state: State<AppState>, manager: State<Arc<AgentManager>>) -> bool {
    !state.config.lock().unwrap().setup_done && manager.projects().is_empty()
}

#[tauri::command]
fn finish_setup(state: State<AppState>) {
    let mut config = state.config.lock().unwrap();
    config.setup_done = true;
    config.save();
}

/// Take Screenshot, from the right-click menu: the user drags out an area of the screen, which
/// goes to the clipboard. False if they pressed Escape.
#[tauri::command]
async fn take_screenshot() -> Result<bool, String> {
    screenshot::take().await
}

/// Links in a mail preview open in the default browser, never inside the app.
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    let allowed = ["http://", "https://", "mailto:"].iter().any(|scheme| url.starts_with(scheme));
    if !allowed {
        return Err("Only web and mail links can be opened.".into());
    }
    open_with_system(&[url])
}

fn open_with_system(args: &[String]) -> Result<(), String> {
    let child = std::process::Command::new("open").args(args).spawn().map_err(|e| format!("Vixen couldn't run open: {e}"))?;
    process::reap_when_done(child);
    Ok(())
}

/// Dock badge: unread mail plus agents that need you. Menu bar: the agent count next to the icon.
fn update_badge(app: &AppHandle) {
    let unread = app.state::<Arc<MailStore>>().unread_count();
    let attention = app.try_state::<Arc<AgentManager>>().map(|manager| manager.attention_count()).unwrap_or(0);
    let total = unread + attention;

    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_badge_count(i64::try_from(total).ok().filter(|total| *total > 0));
    }
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_title((attention > 0).then(|| attention.to_string()));
        let _ = tray.set_tooltip(Some(tray_tooltip(unread, attention)));
    }
}

fn tray_tooltip(unread: usize, attention: usize) -> String {
    let mut parts = Vec::new();
    match attention {
        0 => {}
        1 => parts.push("1 agent needs you".to_string()),
        n => parts.push(format!("{n} agents need you")),
    }
    match unread {
        0 => {}
        1 => parts.push("1 new mail".to_string()),
        n => parts.push(format!("{n} new mails")),
    }
    if parts.is_empty() { "Vixen".to_string() } else { format!("Vixen · {}", parts.join(" · ")) }
}

/// (Re)start the SMTP listener on `port`, replacing any listener already running.
async fn start_mail_server(app: &AppHandle, port: u16) {
    let server = app.state::<MailServer>();
    if let Some(task) = server.task.lock().unwrap().take() {
        task.abort();
    }
    // Give the aborted listener a moment to release its port.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let status = match smtp::bind(port).await {
        Ok(listener) => {
            let store = app.state::<Arc<MailStore>>().inner().clone();
            let handle = app.clone();
            let task = tauri::async_runtime::spawn(smtp::serve(listener, store, move |summary| {
                if let Some(hub) = handle.try_state::<Arc<hub::Hub>>() {
                    hub.mail_received(&summary);
                }
                if preferences(&handle).mail_notifications && !window_is_in_front(&handle) {
                    let from = if summary.from.is_empty() { "Unknown sender".to_string() } else { format!("From {}", summary.from) };
                    let subject = if summary.subject.is_empty() { "(no subject)" } else { summary.subject.as_str() };
                    notify(&handle, config::Alert::Mail, subject, &from, phone::About::Mail);
                }
                let _ = handle.emit("mail-received", summary);
                update_badge(&handle);
            }));
            *server.task.lock().unwrap() = Some(task);

            MailServerStatus { port, running: true, error: None }
        }
        Err(error) => MailServerStatus {
            port,
            running: false,
            error: Some(if error.kind() == std::io::ErrorKind::AddrInUse {
                format!("Port {port} is already in use. Another mail catcher may still be running: quit it, or pick another port in Settings › Mail.")
            } else {
                error.to_string()
            }),
        },
    };

    *server.status.lock().unwrap() = status.clone();
    let _ = app.emit("mail-server-changed", status);
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Vixen", true, None::<&str>)?;
    let agents = MenuItem::with_id(app, "agents", "Agents", true, None::<&str>)?;
    let mail = MenuItem::with_id(app, "mail", "Mail", true, None::<&str>)?;
    let webhooks = MenuItem::with_id(app, "webhooks", "Webhooks", true, None::<&str>)?;
    let requests = MenuItem::with_id(app, "requests", "Requests", true, None::<&str>)?;
    let services = MenuItem::with_id(app, "services", "Services", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Vixen", true, Some("CmdOrCtrl+Q"))?;
    let menu = Menu::with_items(app, &[&open, &PredefinedMenuItem::separator(app)?, &agents, &mail, &webhooks, &requests, &services, &PredefinedMenuItem::separator(app)?, &quit])?;

    TrayIconBuilder::with_id("main")
        .icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .tooltip("Vixen")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "quit" => app.exit(0),
            "agents" | "mail" | "webhooks" | "requests" | "services" => {
                show_main_window(app);
                let _ = app.emit("navigate", event.id.as_ref());
            }
            id if usage_menu::is_line(id) => {
                show_main_window(app);
                let _ = app.emit("navigate", "usage");
            }
            _ => show_main_window(app),
        })
        .build(app)?;
    usage_menu::start(app, menu);

    Ok(())
}

/// Tauri runs plain (not async) commands on the main thread, which isn't one of its async
/// runtime's: a Tokio process, timer or task one of them starts panics there and aborts the
/// app, as Review Changes once did. Entered for the app's whole life, the runtime is there.
/// The port the hub tries first. A second Vixen, such as a build being checked next to
/// the one in use, sets `VIXEN_DATA_DIR` and `VIXEN_HUB_PORT` to keep out of its way.
fn hub_port(chosen: Option<&str>) -> u16 {
    chosen.and_then(|port| port.trim().parse().ok()).filter(|&port| port != 0).unwrap_or(hub::DEFAULT_PORT)
}

fn enter_async_runtime() -> tokio::runtime::EnterGuard<'static> {
    let handle: &'static tokio::runtime::Handle = Box::leak(Box::new(tauri::async_runtime::handle().inner().clone()));
    handle.enter()
}

// ---- Updates ----------------------------------------------------------------

#[tauri::command]
fn update_status(app: AppHandle, updates: State<Arc<updates::Updates>>) -> updates::UpdateStatus {
    updates.status(&app)
}

/// Check Now on the Settings page: the newer version, if there is one. It downloads in the
/// background, announced with `update-status` events, and arrives as an `update-ready` event.
#[tauri::command]
async fn check_for_updates(app: AppHandle, updates: State<'_, Arc<updates::Updates>>) -> Result<Option<String>, String> {
    updates::check_now(&app, &updates).await
}

/// Update Now beside a coding CLI on the Settings page: look for a newer version of it and
/// install it, unless something uses it. Every CLI as it is afterwards; how it went is in its status.
#[tauri::command]
async fn update_coding_tool(manager: State<'_, Arc<AgentManager>>, program: String) -> Result<Vec<agents::cli_updates::CodingToolView>, String> {
    manager.update_coding_tool_now(&program).await
}

/// Put the downloaded update in place and restart into it. Quitting stops agents' turns the
/// way any quit does; they pick up where they left off with Continue.
#[tauri::command]
async fn install_update(app: AppHandle, updates: State<'_, Arc<updates::Updates>>) -> Result<(), String> {
    let installing = updates.inner().clone();
    tokio::task::spawn_blocking(move || installing.install()).await.map_err(|e| format!("Vixen couldn't install the update ({e}). Try again."))??;
    app.request_restart();
    Ok(())
}

/// Report an error thrown in Vixen's window. It never fails, so reporting can't cause a report.
#[tauri::command]
fn report_window_error(error: reports::WindowError) {
    reports::window_error(&error);
}

fn main() {
    // First, so a panic while Vixen starts is caught; nothing is sent until the settings say so.
    let _reports = reports::start();
    let _inside = enter_async_runtime();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let custom_data_dir = std::env::var_os("VIXEN_DATA_DIR").map(PathBuf::from);
            let data_dir: PathBuf = match &custom_data_dir {
                Some(dir) => dir.clone(),
                None => config::data_folder(&app.path().app_data_dir()?),
            };
            std::fs::create_dir_all(&data_dir)?;
            // Before anything reads the folder or stops an agent process noted in it.
            let data_lock = instance::lock_data_folder(&data_dir).unwrap_or_else(|message| instance::explain_and_quit(&message));
            app.manage(data_lock);

            let config = Arc::new(Mutex::new(Config::load(&data_dir.join("config.json"))));
            let smtp_port = config.lock().unwrap().smtp_port;

            let (mails_kept, webhooks_kept) = {
                let preferences = &config.lock().unwrap().preferences;
                (preferences.mails_to_keep(), preferences.webhooks_to_keep())
            };
            app.manage(Arc::new(MailStore::open_keeping(data_dir.join("mails"), mails_kept)));
            app.manage(MailServer { status: Mutex::new(MailServerStatus { port: smtp_port, running: false, error: None }), task: Mutex::new(None) });
            let manager = ServiceManager::new(Arc::new(services::TauriEvents(app.handle().clone())), data_dir.join("services"), config.clone());
            app.manage(manager.clone());
            app.manage(AppState { config: config.clone(), data_dir: data_dir.clone(), keys: Mutex::new(HashMap::new()), look_for_triggers: triggers::Wakes::default() });
            let listener = app.handle().clone();
            app.manage(dictation::Dictation::new(move |heard| {
                let _ = listener.emit("dictation-heard", heard);
            }));
            let announcer = app.handle().clone();
            let browser = browser::Browser::new(
                data_dir.join("browser"),
                Arc::new(move |status: &browser::BrowserStatus| {
                    let _ = announcer.emit("browser-changed", status);
                }),
            );
            app.manage(browser.clone());

            let home = app.path().home_dir()?;
            // A login item an older Vixen wrote runs the program where the app was then; write it
            // afresh. A debug build's runs its own program anyway.
            if !cfg!(debug_assertions)
                && settings::login_item_path(&home).exists()
                && let Err(error) = login_item_program(app.handle()).and_then(|program| settings::set_login_item(&home, &program, true))
            {
                eprintln!("{error}");
            }
            let worktree_root = config::worktree_root(&home, custom_data_dir.as_deref());
            let languages = Arc::new(languages::Languages::of_this_mac(home.clone(), data_dir.join("languages")));
            let agents = AgentManager::new(Arc::new(TauriHost { app: app.handle().clone() }), data_dir.clone(), worktree_root, move || {
                let env = agents::shell_env::login_environment();
                let fallback = home.join(".local").join("bin").join("claude");
                let claude = agents::shell_env::find_executable("claude", &env, std::slice::from_ref(&fallback)).unwrap_or(fallback);
                Launch { claude, env }
            });
            let told = app.handle().clone();
            languages.on_change(move || {
                let _ = told.emit("languages-changed", ());
            });
            agents.set_languages(languages);
            // Before anything below puts a new date on a task: those tell it whether the clock can be right.
            agents.clean_up_by_itself();
            agents.tell_start_snapshots();
            // Copy first: apply_preferences locks the config itself.
            let preferences = config.lock().unwrap().preferences.clone();
            apply_preferences(app.handle(), &agents, &preferences);

            let hub = hub::Hub::new(app.state::<Arc<MailStore>>().inner().clone(), manager.clone());
            hub.set_agents(&agents);
            hub.set_browser(browser.clone());
            // Weak: the agents reach the mail store through the hub, so a strong link would be a cycle.
            let namer = Arc::downgrade(&agents);
            app.state::<Arc<MailStore>>().name_inboxes_with(Box::new(move |user| namer.upgrade()?.inbox_for(user)));
            agents.set_tools(Arc::new(hub::HubTools(hub.clone())));
            agents.refresh_all();
            agents.watch_pull_requests();
            agents.keep_awake();
            agents.continue_after_limits();
            agents.end_snoozes_in_time();
            agents.keep_coding_tools_updated();
            // Not on a copy of the data: the Vixen in use starts these tasks already.
            if custom_data_dir.is_none() {
                let starter = agents.clone();
                let told = app.handle().clone();
                schedules::watch(
                    config.clone(),
                    move |schedule| starter.start_scheduled(schedule),
                    move || {
                        let _ = told.emit("schedules-changed", ());
                    },
                );
            }
            let tidy = agents.clone();
            tauri::async_runtime::spawn(async move {
                tidy.clear_leftover_folders().await;
            });
            agents.unload_idle_code_maps();
            let started = hub.clone();
            let with_apps = agents.clone();
            // Not on a copy of the data: the Vixen in use runs the same apps on the same ports.
            let keeps_apps_on = custom_data_dir.is_none();
            let (tell_addresses, addresses_known) = tokio::sync::oneshot::channel::<()>();
            // A Vixen on a copy of the data, such as a build being checked, leaves the coding
            // agents pointed at the Vixen in use.
            let coding_agents = custom_data_dir.is_none().then(|| (app.path().home_dir(), ConfigSettings(config.clone())));
            tauri::async_runtime::spawn(async move {
                match started.start(hub_port(std::env::var("VIXEN_HUB_PORT").ok().as_deref())).await {
                    Ok(port) => {
                        if let Some((Ok(home), settings)) = coding_agents {
                            // The port may differ from the last launch's: the entries follow it.
                            let _ = tauri::async_runtime::spawn_blocking(move || {
                                let accept = |token: Option<&str>| started.set_external_token(token);
                                if let Err(error) = coding_agents::refresh(&home, port, &coding_agents::Keychain, &settings, &accept) {
                                    eprintln!("Vixen couldn't update its entries in your coding agents: {error}");
                                }
                            })
                            .await;
                        }
                    }
                    Err(error) => {
                        eprintln!("Vixen's hub couldn't start: {error}");
                        reports::error("Vixen's hub couldn't start", &error.to_string());
                    }
                }
                // Once the hub listens, so they report their requests from the start, and their
                // addresses are known, so they needn't start twice.
                if keeps_apps_on {
                    let _ = addresses_known.await;
                    with_apps.keep_project_apps_on();
                }
            });
            let caught = webhooks::Webhooks::new(&data_dir.join("webhooks"), Arc::new(TauriWebhooks { app: app.handle().clone() }), webhooks::DEFAULT_PORT, webhooks_kept);
            hub.set_webhooks(caught.clone());
            let window = app.handle().clone();
            hub.runtime.on_change(move || {
                let _ = window.emit("requests-changed", ());
            });
            app.manage(caught);
            app.manage(hub);
            // Once there are caught webhooks to look at, and not on a copy of the data, as for schedules.
            if custom_data_dir.is_none() {
                let told = app.handle().clone();
                triggers::watch(config.clone(), agents::events::Events(agents.clone()), app.state::<AppState>().look_for_triggers.clone(), move || {
                    let _ = told.emit("triggers-changed", ());
                });
            }
            app.manage(agents);

            // A copy of the data names the same worktrees as the Vixen in use, which says what
            // address is in their `.env`: there it's off until it's switched on by hand.
            let chosen = if custom_data_dir.is_none() { config.lock().unwrap().local_https.clone() } else { local_https::LocalHttpsSettings::default() };
            let https =
                local_https::LocalHttps::new(data_dir.join("https"), Arc::new(local_https::authority::ThisMac), Arc::new(TauriLocalHttps { app: app.handle().clone() }), chosen);
            app.manage(https.clone());
            if custom_data_dir.is_none() {
                tauri::async_runtime::spawn(async move {
                    https.start().await;
                    let _ = tell_addresses.send(());
                });
            }

            missing_page::explain_if_missing(app.handle());
            build_tray(app.handle())?;
            update_badge(app.handle());

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                start_mail_server(&handle, smtp_port).await;
            });
            manager.autostart_all();

            let updates = Arc::new(updates::Updates::default());
            app.manage(updates.clone());
            let saved = config.clone();
            updates::watch(app.handle().clone(), updates, move || saved.lock().unwrap().preferences.check_for_updates);

            Ok(())
        })
        // Closing the window keeps the app (and its servers) running in the menu bar.
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                stop_listening(window.app_handle());
                let _ = window.hide();
            }
            WindowEvent::Destroyed => stop_listening(window.app_handle()),
            _ => {}
        })
        // A page that loads again no longer knows of a recording the one before it started.
        .on_page_load(|webview, page| {
            if page.event() == tauri::webview::PageLoadEvent::Started {
                stop_listening(webview.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            setup_status,
            find_projects,
            list_folders,
            add_provider_from_shell,
            sign_in_to_claude,
            needs_setup,
            finish_setup,
            list_mails,
            search_mail_bodies,
            get_mail,
            check_mail_links,
            save_relay,
            get_relay,
            release_mail,
            delete_mail,
            clear_mails,
            mark_all_read,
            open_attachment,
            save_attachment,
            mail_server_status,
            set_smtp_port,
            local_https_status,
            set_local_https,
            remove_test_names,
            trust_local_https,
            webhook_status,
            switch_webhooks,
            save_webhook_settings,
            install_tunnel,
            renew_webhook_address,
            list_webhooks,
            get_webhook,
            delete_webhook,
            clear_webhooks,
            replay_webhook,
            list_requests,
            get_request,
            clear_requests,
            list_services,
            start_service,
            stop_service,
            install_service,
            service_logs,
            clear_service_logs,
            set_service_port,
            set_service_autostart,
            create_database,
            list_databases,
            add_service_version,
            remove_service_version,
            take_snapshot,
            restore_snapshot,
            delete_snapshot,
            drop_database,
            open_database,
            open_data_folder,
            redis_databases,
            redis_keys,
            redis_value,
            mongo_databases,
            mongo_collections,
            mongo_documents,
            open_url,
            take_screenshot,
            list_projects,
            choose_project_folder,
            choose_new_project_folder,
            add_project,
            create_project,
            is_git_repository,
            remove_project,
            rename_project,
            list_agents,
            agent_transcript,
            create_agent,
            send_to_agent,
            chat_commands,
            answer_permission,
            approve_plan,
            answer_question,
            revise_plan,
            restore_checkpoint,
            rate_reply,
            suggest_instruction,
            keep_instruction,
            dismiss_instruction,
            redo_reply,
            fork_agent,
            ask_side,
            keep_side,
            continue_agent,
            continue_all_agents,
            cancel_limit_wait,
            continue_on_account,
            claude_accounts,
            claude_sign_ins,
            add_claude_account,
            rename_claude_account,
            sign_in_to_claude_account,
            remove_claude_account,
            raise_budget,
            go_on_over_limit,
            attachment_data,
            start_attachment,
            add_to_attachment,
            discard_attachment,
            set_linear_key,
            set_sentry_token,
            set_phone_address,
            test_phone,
            list_templates,
            save_template,
            edit_template,
            delete_template,
            set_merge_when_ready,
            list_schedules,
            save_schedule,
            delete_schedule,
            run_schedule_now,
            list_triggers,
            save_trigger,
            delete_trigger,
            stop_agent,
            mark_agent_seen,
            mark_agent_unseen,
            rename_agent,
            regenerate_agent_title,
            pin_agent,
            hold_agent,
            bring_back_agent,
            claude_usage,
            spending,
            usage_history,
            set_agent_effort,
            set_agent_model,
            project_branches,
            project_settings,
            save_project_settings,
            list_languages,
            refresh_languages,
            install_language,
            update_language,
            remove_language,
            php_settings,
            save_php_settings,
            add_php_extension,
            remove_php_extension,
            project_languages,
            project_apps,
            start_project_app,
            stop_project_app,
            project_app_logs,
            set_project_app_port,
            project_env,
            save_project_env,
            agent_dev_server,
            review_agent,
            start_agent_now,
            update_agent_from_base,
            send_review,
            preview_agent,
            stop_agent_dev_server,
            agent_opened,
            run_action,
            stop_action,
            action_runs,
            action_output,
            open_terminal,
            write_terminal,
            resize_terminal,
            close_terminal,
            open_pull_request,
            branch_state,
            merge_pull_request,
            refresh_pull_request,
            fix_pull_request,
            open_project_in,
            read_clipboard,
            set_agent_permission_mode,
            set_search_key,
            install_browser,
            remove_browser,
            browser_status,
            open_browser_pane,
            look_at_browser_pane,
            resize_browser_pane,
            step_browser_pane,
            use_browser_pane,
            copy_from_browser_pane,
            answer_page_dialog,
            inspect_browser_pane,
            close_browser_pane,
            agent_diff,
            set_file_viewed,
            merge_agent,
            commit_agent,
            push_agent,
            write_commit_message,
            discard_agent,
            list_archived,
            search_conversations,
            code_graph,
            archive_agent,
            restore_agent,
            task_sizes,
            clean_up_archived,
            clean_up_preview,
            caught_past_limit,
            delete_leftover_folder,
            find_agent_files,
            read_agent_file,
            save_agent_file,
            open_agent_file,
            open_agent_in,
            get_settings,
            save_preferences,
            start_dictation,
            stop_dictation,
            dictation_languages,
            code_fonts,
            add_provider,
            save_provider,
            remove_provider,
            set_provider_key,
            refresh_provider_models,
            set_open_at_login,
            set_coding_agents_mcp,
            play_sound,
            reveal_folder,
            report_window_error,
            update_status,
            check_for_updates,
            update_coding_tool,
            install_update,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Vixen");

    app.run(|app, event| match event {
        RunEvent::Reopen { .. } => show_main_window(app),
        RunEvent::Exit => {
            // First: stopping the rest can take seconds.
            stop_listening(app);
            app.state::<Arc<AgentManager>>().stop_all();
            app.state::<Arc<browser::Browser>>().stop_now();
            app.state::<Arc<local_https::LocalHttps>>().stop_now();
            app.state::<Arc<webhooks::Webhooks>>().switch_off();
            app.state::<Arc<ServiceManager>>().stop_all_blocking();
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::{enter_async_runtime, hub_port, tray_tooltip};

    #[test]
    fn a_second_vixen_can_put_its_hub_on_another_port() {
        assert_eq!(hub_port(Some("2680")), 2680);
        assert_eq!(hub_port(None), crate::hub::DEFAULT_PORT);
        assert_eq!(hub_port(Some("soon")), crate::hub::DEFAULT_PORT, "a port that isn't a number is ignored");
        assert_eq!(hub_port(Some("0")), crate::hub::DEFAULT_PORT);
    }

    #[test]
    fn a_plain_command_on_the_main_thread_can_start_tokio_work() {
        // A thread outside the runtime, as Tauri's main thread is.
        let outside = std::thread::spawn(|| tokio::process::Command::new("/usr/bin/true").spawn().map(|_| ())).join();
        assert!(outside.is_err(), "without the runtime, starting a Tokio process panics");

        std::thread::spawn(|| {
            let _inside = enter_async_runtime();
            let child = tokio::process::Command::new("/usr/bin/true").kill_on_drop(true).spawn().expect("a Tokio process starts");
            let task = tauri::async_runtime::spawn(async { 1 + 1 });
            // Tauri's own blocking calls on the main thread keep working too.
            let (status, sum) = tauri::async_runtime::block_on(async move { (child.wait_with_output().await, task.await) });
            assert!(status.unwrap().status.success());
            assert_eq!(sum.unwrap(), 2);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn tray_tooltip_mentions_agents_first_then_mail() {
        assert_eq!(tray_tooltip(0, 0), "Vixen");
        assert_eq!(tray_tooltip(1, 0), "Vixen · 1 new mail");
        assert_eq!(tray_tooltip(3, 1), "Vixen · 1 agent needs you · 3 new mails");
        assert_eq!(tray_tooltip(0, 2), "Vixen · 2 agents need you");
    }
}

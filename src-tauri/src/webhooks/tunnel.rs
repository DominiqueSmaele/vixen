//! The tunnel that makes Vixen's webhook catcher reachable from the internet: Cloudflare's
//! quick tunnels (no account), ngrok or Expose. Each is a program on the user's Mac that Vixen
//! runs and reads the public address from.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Which service the tunnel goes through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename = "TunnelProvider")]
pub enum Provider {
    /// `cloudflared`'s quick tunnels: free, no account, a new address each time.
    #[default]
    Cloudflared,
    Ngrok,
    Expose,
}

/// How the tunnel is set up, in Settings > Webhooks. Keys are in the Keychain, not here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(default)]
pub struct TunnelSettings {
    pub provider: Provider,
    /// ngrok's static domain, such as `shop.ngrok-free.app`; empty for a new address each time.
    pub ngrok_domain: String,
    /// Expose's subdomain, on paid plans; empty for a new one each time.
    pub expose_subdomain: String,
    /// Expose's custom domain, on paid plans.
    pub expose_domain: String,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Cloudflared, Provider::Ngrok, Provider::Expose];

    pub fn name(self) -> &'static str {
        match self {
            Provider::Cloudflared => "Cloudflare Tunnel",
            Provider::Ngrok => "ngrok",
            Provider::Expose => "Expose",
        }
    }

    /// The program that runs it.
    pub fn program(self) -> &'static str {
        match self {
            Provider::Cloudflared => "cloudflared",
            Provider::Ngrok => "ngrok",
            Provider::Expose => "expose",
        }
    }

    /// The Keychain account its key is saved under. Cloudflare's quick tunnels need none, and
    /// Expose only takes one on its command line, where every process could read it, so it
    /// uses the token `expose token` saved instead.
    pub fn key_account(self) -> Option<&'static str> {
        match self {
            Provider::Cloudflared | Provider::Expose => None,
            Provider::Ngrok => Some("webhooks-ngrok"),
        }
    }

    /// What to do when its program isn't installed.
    pub fn install_help(self) -> &'static str {
        match self {
            Provider::Cloudflared => "Install it with `brew install cloudflared`.",
            Provider::Ngrok => "Install it with `brew install ngrok`, and sign up at ngrok.com for a free authtoken.",
            Provider::Expose => "Herd comes with it. Or install it with `composer global require exposedev/expose`, then run `expose token` with your token from expose.dev.",
        }
    }

    /// What `brew` is given to install it, when Vixen can: ngrok is a cask. Expose comes
    /// through Composer, which Vixen leaves to the user.
    pub fn brew_install(self) -> Option<&'static [&'static str]> {
        match self {
            Provider::Cloudflared => Some(&["install", "cloudflared"]),
            Provider::Ngrok => Some(&["install", "--cask", "ngrok"]),
            Provider::Expose => None,
        }
    }

    /// The arguments and environment that share `local` (`http://127.0.0.1:<port>`).
    /// Keys never go in the arguments, which `ps` shows every process: ngrok reads its
    /// authtoken from the environment, and Expose uses the token `expose token` saved, so
    /// `key` is ignored for it.
    pub fn command(self, local: &str, settings: &TunnelSettings, key: Option<&str>) -> (Vec<String>, Vec<(String, String)>) {
        let mut args: Vec<String> = Vec::new();
        let mut env = Vec::new();
        match self {
            Provider::Cloudflared => {
                args.extend(["tunnel", "--no-autoupdate", "--url", local].map(String::from));
            }
            Provider::Ngrok => {
                args.extend(["http", local, "--log", "stdout", "--log-format", "json"].map(String::from));
                let domain = settings.ngrok_domain.trim().trim_start_matches("https://").trim_end_matches('/');
                if !domain.is_empty() {
                    // `--url` only arrived in ngrok 3.16; `--domain` works before and since.
                    args.push(format!("--domain={domain}"));
                }
                if let Some(key) = key {
                    env.push(("NGROK_AUTHTOKEN".to_string(), key.to_string()));
                }
            }
            Provider::Expose => {
                args.extend(["share".to_string(), local.to_string()]);
                if !settings.expose_subdomain.trim().is_empty() {
                    args.push(format!("--subdomain={}", settings.expose_subdomain.trim()));
                }
                if !settings.expose_domain.trim().is_empty() {
                    args.push(format!("--domain={}", settings.expose_domain.trim()));
                }
            }
        }
        (args, env)
    }

    /// The public address in a line of its output, once it has one.
    pub fn public_url(self, line: &str) -> Option<String> {
        let line = strip_ansi(line);
        match self {
            Provider::Cloudflared => https_urls(&line).find(|url| url.ends_with(".trycloudflare.com") || url.ends_with(".cfargotunnel.com")),
            Provider::Ngrok => {
                let entry: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
                (entry["msg"] == "started tunnel").then(|| entry["url"].as_str().map(str::to_string)).flatten().filter(|url| url.starts_with("https://"))
            }
            // Expose 3 prints a "Public URL" row; Expose 2, which an older Herd may bring, "Expose-URL:".
            Provider::Expose => (line.contains("Public URL") || line.contains("Expose-URL")).then(|| https_urls(&line).next()).flatten(),
        }
    }

    /// A line that says the running tunnel lost its connection: ngrok and Expose keep running
    /// and retrying then, while nothing reaches Vixen. Cloudflare's tunnels reconnect by
    /// themselves, and say so in error lines that aren't fatal.
    pub fn lost(self, line: &str) -> Option<String> {
        match self {
            Provider::Cloudflared => None,
            Provider::Ngrok => {
                let entry: serde_json::Value = serde_json::from_str(strip_ansi(line).trim()).ok()?;
                let session = entry["msg"].as_str().is_some_and(|msg| msg.contains("session"));
                (entry["lvl"] == "crit" || (entry["lvl"] == "eror" && session)).then(|| self.problem(line)).flatten()
            }
            Provider::Expose => {
                let line = strip_ansi(line);
                line.to_lowercase().contains("connection to server closed").then(|| line.trim().to_string())
            }
        }
    }

    /// A line of its output that says what went wrong, worded for the user.
    pub fn problem(self, line: &str) -> Option<String> {
        let line = strip_ansi(line);
        let line = line.trim();
        match self {
            Provider::Ngrok => {
                let entry: serde_json::Value = serde_json::from_str(line).ok()?;
                if entry["lvl"] != "eror" && entry["lvl"] != "crit" {
                    return None;
                }
                entry["err"].as_str().or(entry["msg"].as_str()).map(|text| text.lines().next().unwrap_or(text).trim().to_string())
            }
            Provider::Cloudflared => line.contains(" ERR ").then(|| line.split(" ERR ").nth(1).unwrap_or(line).trim().to_string()),
            Provider::Expose => {
                let lower = line.to_lowercase();
                (lower.contains("error") || lower.contains("invalid") || lower.contains("not allowed") || lower.contains("could not")).then(|| line.to_string())
            }
        }
    }
}

/// Whether `path` is a program that can run.
pub fn runnable(path: &Path) -> bool {
    crate::agents::shell_env::is_executable(path)
}

/// The `https://…` addresses in `text`.
fn https_urls(text: &str) -> impl Iterator<Item = String> + '_ {
    text.match_indices("https://").map(move |(at, _)| {
        let rest = &text[at..];
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '|' | '"' | '\'' | '<' | '>' | '│')).unwrap_or(rest.len());
        rest[..end].trim_end_matches(['/', '.', ',']).to_string()
    })
}

/// `text` without terminal colour codes.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_public_address_each_tunnel_prints() {
        let cloudflare = "2026-12-18T10:00:00Z INF |  https://dense-quiet-river-fox.trycloudflare.com                                |";
        assert_eq!(Provider::Cloudflared.public_url(cloudflare).as_deref(), Some("https://dense-quiet-river-fox.trycloudflare.com"));
        assert_eq!(Provider::Cloudflared.public_url("INF Requesting new quick Tunnel on trycloudflare.com... see https://developers.cloudflare.com/x"), None);

        let ngrok = r#"{"addr":"http://127.0.0.1:2590","lvl":"info","msg":"started tunnel","name":"command_line","obj":"tunnels","t":"2026-12-18T10:00:00+01:00","url":"https://a1b2-81-82-83-84.ngrok-free.app"}"#;
        assert_eq!(Provider::Ngrok.public_url(ngrok).as_deref(), Some("https://a1b2-81-82-83-84.ngrok-free.app"));
        assert_eq!(Provider::Ngrok.public_url(r#"{"lvl":"info","msg":"client session established"}"#), None);

        let expose = "\u{1b}[32m| Public URL   | https://k3vq9.sharedwithexpose.com |\u{1b}[0m";
        assert_eq!(Provider::Expose.public_url(expose).as_deref(), Some("https://k3vq9.sharedwithexpose.com"));
        assert_eq!(Provider::Expose.public_url("| Dashboard | http://127.0.0.1:4040 |"), None);
        assert_eq!(Provider::Expose.public_url("Expose-URL: https://k3vq9.sharedwithexpose.com").as_deref(), Some("https://k3vq9.sharedwithexpose.com"), "as Expose 2 says it");
    }

    #[test]
    fn says_what_went_wrong_in_the_tunnels_own_words() {
        let ngrok = r#"{"err":"authentication failed: The authtoken you specified is invalid.\n\nERR_NGROK_107","lvl":"eror","msg":"failed to reconnect session"}"#;
        assert_eq!(Provider::Ngrok.problem(ngrok).as_deref(), Some("authentication failed: The authtoken you specified is invalid."));
        assert_eq!(Provider::Ngrok.problem(r#"{"lvl":"info","msg":"open config file"}"#), None);
        let cloudflare = "2026-12-18T10:00:00Z ERR Couldn't start tunnel error=\"Cannot use quick tunnels with a config file\"";
        assert_eq!(Provider::Cloudflared.problem(cloudflare).as_deref(), Some("Couldn't start tunnel error=\"Cannot use quick tunnels with a config file\""));
        assert_eq!(
            Provider::Expose.problem("Authentication failed. Please check your authentication token and try again. Invalid token."),
            Some("Authentication failed. Please check your authentication token and try again. Invalid token.".into())
        );
    }

    #[test]
    fn knows_when_a_running_tunnel_lost_its_connection() {
        let ngrok = r#"{"err":"session closed","lvl":"eror","msg":"failed to reconnect session","obj":"tunnels.session"}"#;
        assert_eq!(Provider::Ngrok.lost(ngrok).as_deref(), Some("session closed"));
        assert_eq!(Provider::Ngrok.lost(r#"{"lvl":"eror","msg":"failed to check for update"}"#), None, "not every error is a lost tunnel");
        assert_eq!(Provider::Ngrok.lost(r#"{"lvl":"info","msg":"client session established"}"#), None);
        assert_eq!(Provider::Expose.lost("\u{1b}[31mConnection to server closed.\u{1b}[0m").as_deref(), Some("Connection to server closed."));
        assert_eq!(Provider::Cloudflared.lost("2026-12-18T10:00:00Z ERR Connection terminated error=\"timeout\""), None, "cloudflared reconnects by itself");
    }

    #[test]
    fn keeps_ngroks_key_out_of_the_arguments_and_uses_the_chosen_domains() {
        let settings = TunnelSettings { ngrok_domain: "https://shop.ngrok-free.app/".into(), expose_subdomain: "shop".into(), ..TunnelSettings::default() };
        let (args, env) = Provider::Ngrok.command("http://127.0.0.1:2590", &settings, Some("2abcSECRET"));
        assert_eq!(args, ["http", "http://127.0.0.1:2590", "--log", "stdout", "--log-format", "json", "--domain=shop.ngrok-free.app"]);
        assert_eq!(env, [("NGROK_AUTHTOKEN".to_string(), "2abcSECRET".to_string())]);

        let (args, env) = Provider::Cloudflared.command("http://127.0.0.1:2590", &settings, None);
        assert_eq!(args, ["tunnel", "--no-autoupdate", "--url", "http://127.0.0.1:2590"]);
        assert!(env.is_empty());

        let (args, _) = Provider::Expose.command("http://127.0.0.1:2590", &settings, None);
        assert_eq!(args, ["share", "http://127.0.0.1:2590", "--subdomain=shop"], "without a key, Expose uses the token it saved itself");
    }

    #[test]
    fn never_puts_a_key_in_exposes_arguments_where_every_process_could_read_it() {
        let settings = TunnelSettings { expose_subdomain: "shop".into(), expose_domain: "hooks.example.com".into(), ..TunnelSettings::default() };
        let (args, env) = Provider::Expose.command("http://127.0.0.1:2590", &settings, Some("exSECRET"));
        assert!(args.iter().all(|arg| !arg.contains("exSECRET")), "{args:?}");
        assert!(env.iter().all(|(_, value)| !value.contains("exSECRET")), "{env:?}");
        assert_eq!(Provider::Expose.key_account(), None, "Vixen keeps no Expose key to pass");
    }
}

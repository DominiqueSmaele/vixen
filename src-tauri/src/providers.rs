//! AI providers the user adds on the Settings page: which ones Vixen knows, how to
//! list their models, and how Vixen's agent engine talks to them.
//!
//! API keys never go into `config.json`: they live in the macOS Keychain (see `secrets`).

use crate::clock::Stamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// How a provider wants its key sent.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    Bearer,
    /// Anthropic's `x-api-key` (custom gateways also get a Bearer header).
    Anthropic,
    /// Google's `x-goog-api-key`.
    Google,
    /// A Bearer key only when one is saved: Ollama runs locally without one, and its cloud
    /// (<https://ollama.com>) with one.
    OptionalBearer,
    /// Local servers.
    None,
}

/// The shape of a provider's list-models answer.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Listing {
    /// `{"data": [{"id": …}]}`: OpenAI, Anthropic and everyone copying them.
    Data,
    /// `{"models": [{"name": "models/…", "displayName": …}]}`
    Google,
    /// `{"models": [{"name": …}]}`
    Ollama,
}

/// The API a provider's chat endpoint speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Api {
    /// Not an API: agents run in the Claude Code CLI with its own sign-in.
    ClaudeCode,
    /// Not an API: agents run in OpenAI's Codex CLI with its own sign-in.
    Codex,
    /// Not an API: agents run in Google's Gemini CLI with its own sign-in.
    GeminiCli,
    /// Anthropic's Messages API.
    Anthropic,
    /// OpenAI's Chat Completions, which most providers copy.
    OpenAi,
    /// Google's Gemini `generateContent`.
    Google,
}

/// A model Vixen ships with, so a provider is usable before its list is refreshed.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct Seed {
    pub id: &'static str,
    pub name: &'static str,
}

/// A kind of provider the user can add.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct Kind {
    pub id: &'static str,
    pub name: &'static str,
    pub default_base_url: &'static str,
    /// Appended to the base URL to list models.
    pub models_path: &'static str,
    pub auth: Auth,
    pub listing: Listing,
    /// Where to get a key, for the Settings page.
    pub key_url: &'static str,
    /// What agents speak to this provider.
    pub api: Api,
    /// Appended to the base URL to reach the chat endpoint (Gemini adds the model itself).
    pub chat_path: &'static str,
    /// The base URL has to be filled in.
    pub needs_base_url: bool,
    /// A coding CLI that runs agents with its own sign-in, such as Claude Code itself. There
    /// from the start and always first; each but Claude Code can be removed and added again.
    pub builtin: bool,
    pub seeds: &'static [Seed],
}

impl Kind {
    /// The provider can't be used without a key.
    pub fn needs_key(&self) -> bool {
        !matches!(self.auth, Auth::None | Auth::OptionalBearer)
    }

    /// The provider can be given a key.
    pub fn takes_key(&self) -> bool {
        self.auth != Auth::None
    }

    /// Whether the provider can be asked for its models.
    pub fn refreshable(&self) -> bool {
        !self.models_path.is_empty()
    }
}

/// The id of the built-in Claude Code provider: agents run with however Claude Code is signed in.
pub const CLAUDE_CODE: &str = "claude_code";

/// Whether a provider id means Claude Code's own sign-in. Empty is what older settings saved.
pub fn is_claude_code(id: &str) -> bool {
    id.is_empty() || id == CLAUDE_CODE
}

/// The id of the built-in Codex provider: agents run in OpenAI's Codex CLI, signed in as it is.
pub const CODEX: &str = "codex";

/// The id of the built-in Gemini provider: agents run in Google's Gemini CLI, signed in as it
/// is. Not `google`, which is Gemini's API with a key.
pub const GEMINI_CLI: &str = "gemini_cli";

/// Whether a provider id means a coding CLI's own sign-in rather than an API: Claude Code's,
/// or another built-in CLI's. Their ids are their kinds' ids.
pub fn is_builtin(id: &str) -> bool {
    is_claude_code(id) || kind(id).is_some_and(|kind| kind.builtin)
}

/// The built-in coding CLIs the user removed: those `providers` lacks. Never Claude Code, which
/// agents fall back to.
pub fn removed_clis(providers: &[Provider]) -> Vec<String> {
    KINDS.iter().filter(|kind| kind.builtin && !is_claude_code(kind.id) && !providers.iter().any(|provider| provider.id == kind.id)).map(|kind| kind.id.to_string()).collect()
}

/// Add a provider of `kind`: a built-in CLI that was removed back in its own place, any other
/// at the end under `new_id`.
pub fn add(providers: &mut Vec<Provider>, kind: &Kind, new_id: String) -> Result<(), String> {
    if !kind.builtin {
        let provider = Provider::new(new_id, kind, providers);
        providers.push(provider);
        return Ok(());
    }
    if providers.iter().any(|provider| provider.id == kind.id) {
        return Err(format!("{} is already there.", kind.name));
    }
    let before = KINDS.iter().take_while(|other| other.id != kind.id).filter(|other| providers.iter().any(|provider| other.builtin && provider.id == other.id)).count();
    providers.insert(before, Provider::builtin(kind));
    Ok(())
}

/// Remove the provider `id`. Claude Code stays: it's what agents fall back to.
pub fn remove(providers: &mut Vec<Provider>, id: &str) -> Result<(), String> {
    if is_claude_code(id) {
        return Err("Claude Code can't be removed: agents fall back to it when another provider is gone.".into());
    }
    let at = providers.iter().position(|provider| provider.id == id).ok_or("That provider no longer exists.")?;
    providers.remove(at);
    Ok(())
}

macro_rules! seeds {
    ($($id:literal => $name:literal),* $(,)?) => { &[$(Seed { id: $id, name: $name }),*] };
}

pub const KINDS: &[Kind] = &[
    Kind {
        id: CLAUDE_CODE,
        name: "Claude Code",
        default_base_url: "",
        models_path: "",
        auth: Auth::None,
        listing: Listing::Data,
        key_url: "",
        api: Api::ClaudeCode,
        chat_path: "",
        needs_base_url: false,
        builtin: true,
        // Claude Code's own aliases, which follow the newest version, then each version Anthropic
        // hasn't deprecated, newest first. Other model ids can be added on the Settings page.
        seeds: seeds![
            "fable" => "Fable",
            "opus" => "Opus",
            "sonnet" => "Sonnet",
            "haiku" => "Haiku",
            "claude-opus-5-6" => "Opus 5.6",
            "claude-sonnet-5-6" => "Sonnet 5.6",
            "claude-opus-5-5" => "Opus 5.5",
            "claude-sonnet-5-5" => "Sonnet 5.5",
            "claude-fable-5-2" => "Fable 5.2",
            "claude-haiku-5-5" => "Haiku 5.5",
            "claude-fable-5-1" => "Fable 5.1",
            "claude-fable-5" => "Fable 5",
            "claude-opus-5" => "Opus 5",
            "claude-sonnet-5" => "Sonnet 5",
            "claude-opus-4-8" => "Opus 4.8",
            "claude-opus-4-7" => "Opus 4.7",
            "claude-opus-4-6" => "Opus 4.6",
            "claude-sonnet-4-6" => "Sonnet 4.6",
            "claude-haiku-4-5" => "Haiku 4.5",
        ],
    },
    Kind {
        id: CODEX,
        name: "Codex",
        default_base_url: "",
        models_path: "",
        auth: Auth::None,
        listing: Listing::Data,
        key_url: "",
        api: Api::Codex,
        chat_path: "",
        needs_base_url: false,
        builtin: true,
        // The models `codex app-server` lists (model/list) for a ChatGPT plan, newest first.
        seeds: seeds!["gpt-6.3-astra" => "GPT-6.3-Astra", "gpt-6.2-sol" => "GPT-6.2-Sol", "gpt-6.1-terra" => "GPT-6.1 Terra", "gpt-6-luna" => "GPT-6-Luna"],
    },
    Kind {
        id: GEMINI_CLI,
        name: "Gemini",
        default_base_url: "",
        models_path: "",
        auth: Auth::None,
        listing: Listing::Data,
        key_url: "",
        api: Api::GeminiCli,
        chat_path: "",
        needs_base_url: false,
        builtin: true,
        // The models `gemini --acp` offers a new session; its own default picks among them.
        seeds: seeds![
            "gemini-3.1-pro-preview" => "Gemini 3.1 Pro Preview",
            "gemini-3.8-flash" => "Gemini 3.8 Flash",
            "gemini-3.5-flash-lite" => "Gemini 3.5 Flash-Lite",
            "gemini-2.5-pro" => "Gemini 2.5 Pro",
        ],
    },
    Kind {
        id: "anthropic",
        name: "Anthropic",
        default_base_url: "https://api.anthropic.com",
        models_path: "/v1/models?limit=1000",
        auth: Auth::Anthropic,
        listing: Listing::Data,
        key_url: "https://console.anthropic.com/settings/keys",
        api: Api::Anthropic,
        chat_path: "/v1/messages",
        needs_base_url: false,
        builtin: false,
        seeds: seeds![
            "claude-fable-5-2" => "Claude Fable 5.2",
            "claude-opus-5-6" => "Claude Opus 5.6",
            "claude-sonnet-5-6" => "Claude Sonnet 5.6",
            "claude-opus-5-5" => "Claude Opus 5.5",
            "claude-sonnet-5-5" => "Claude Sonnet 5.5",
            "claude-haiku-5-5" => "Claude Haiku 5.5",
            "claude-opus-4-5" => "Claude Opus 4.5",
            "claude-sonnet-4-5" => "Claude Sonnet 4.5",
            "claude-haiku-4-5" => "Claude Haiku 4.5",
        ],
    },
    Kind {
        id: "openai",
        name: "OpenAI",
        default_base_url: "https://api.openai.com/v1",
        models_path: "/models",
        auth: Auth::Bearer,
        listing: Listing::Data,
        key_url: "https://platform.openai.com/api-keys",
        api: Api::OpenAi,
        chat_path: "/chat/completions",
        needs_base_url: false,
        builtin: false,
        seeds: seeds![
            "gpt-5" => "GPT-5",
            "gpt-5-mini" => "GPT-5 mini",
            "gpt-5-nano" => "GPT-5 nano",
            "gpt-4.1" => "GPT-4.1",
            "gpt-4.1-mini" => "GPT-4.1 mini",
            "gpt-4o" => "GPT-4o",
            "o3" => "o3",
            "o4-mini" => "o4-mini",
        ],
    },
    Kind {
        id: "google",
        name: "Google Gemini",
        default_base_url: "https://generativelanguage.googleapis.com/v1beta",
        models_path: "/models?pageSize=1000",
        auth: Auth::Google,
        listing: Listing::Google,
        key_url: "https://aistudio.google.com/apikey",
        api: Api::Google,
        chat_path: "",
        needs_base_url: false,
        builtin: false,
        // Google's aliases for its newest models: a key made today can't use a model from
        // last year (2.5 Flash answers "no longer available to new users"), and these follow.
        seeds: seeds![
            "gemini-pro-latest" => "Gemini Pro Latest",
            "gemini-flash-latest" => "Gemini Flash Latest",
            "gemini-flash-lite-latest" => "Gemini Flash-Lite Latest",
        ],
    },
    Kind {
        id: "mistral",
        name: "Mistral",
        default_base_url: "https://api.mistral.ai/v1",
        models_path: "/models",
        auth: Auth::Bearer,
        listing: Listing::Data,
        key_url: "https://console.mistral.ai/api-keys",
        api: Api::OpenAi,
        chat_path: "/chat/completions",
        needs_base_url: false,
        builtin: false,
        seeds: seeds![
            "mistral-large-latest" => "Mistral Large",
            "mistral-medium-latest" => "Mistral Medium",
            "mistral-small-latest" => "Mistral Small",
            "codestral-latest" => "Codestral",
        ],
    },
    Kind {
        id: "xai",
        name: "xAI",
        default_base_url: "https://api.x.ai/v1",
        models_path: "/models",
        auth: Auth::Bearer,
        listing: Listing::Data,
        key_url: "https://console.x.ai",
        api: Api::OpenAi,
        chat_path: "/chat/completions",
        needs_base_url: false,
        builtin: false,
        seeds: seeds!["grok-4" => "Grok 4", "grok-3" => "Grok 3", "grok-3-mini" => "Grok 3 mini"],
    },
    Kind {
        id: "deepseek",
        name: "DeepSeek",
        default_base_url: "https://api.deepseek.com",
        models_path: "/models",
        auth: Auth::Bearer,
        listing: Listing::Data,
        key_url: "https://platform.deepseek.com/api_keys",
        api: Api::Anthropic,
        chat_path: "/anthropic/v1/messages",
        needs_base_url: false,
        builtin: false,
        seeds: seeds!["deepseek-chat" => "DeepSeek Chat", "deepseek-reasoner" => "DeepSeek Reasoner"],
    },
    Kind {
        id: "moonshot",
        name: "Moonshot (Kimi)",
        default_base_url: "https://api.moonshot.ai",
        models_path: "/v1/models",
        auth: Auth::Bearer,
        listing: Listing::Data,
        key_url: "https://platform.moonshot.ai/console/api-keys",
        api: Api::Anthropic,
        chat_path: "/anthropic/v1/messages",
        needs_base_url: false,
        builtin: false,
        seeds: seeds![],
    },
    Kind {
        id: "groq",
        name: "Groq",
        default_base_url: "https://api.groq.com/openai/v1",
        models_path: "/models",
        auth: Auth::Bearer,
        listing: Listing::Data,
        key_url: "https://console.groq.com/keys",
        api: Api::OpenAi,
        chat_path: "/chat/completions",
        needs_base_url: false,
        builtin: false,
        seeds: seeds![
            "llama-3.3-70b-versatile" => "Llama 3.3 70B",
            "llama-3.1-8b-instant" => "Llama 3.1 8B",
            "openai/gpt-oss-120b" => "GPT-OSS 120B",
        ],
    },
    Kind {
        id: "openrouter",
        name: "OpenRouter",
        default_base_url: "https://openrouter.ai/api",
        models_path: "/v1/models",
        auth: Auth::Bearer,
        listing: Listing::Data,
        key_url: "https://openrouter.ai/settings/keys",
        api: Api::OpenAi,
        chat_path: "/v1/chat/completions",
        needs_base_url: false,
        builtin: false,
        seeds: seeds![
            "anthropic/claude-sonnet-4.5" => "Anthropic: Claude Sonnet 4.5",
            "openai/gpt-5" => "OpenAI: GPT-5",
            "google/gemini-2.5-pro" => "Google: Gemini 2.5 Pro",
        ],
    },
    Kind {
        id: "ollama",
        name: "Ollama",
        default_base_url: "http://localhost:11434",
        models_path: "/api/tags",
        auth: Auth::OptionalBearer,
        listing: Listing::Ollama,
        key_url: "",
        api: Api::OpenAi,
        chat_path: "/v1/chat/completions",
        needs_base_url: false,
        builtin: false,
        seeds: seeds![],
    },
    Kind {
        id: "custom_anthropic",
        name: "Custom (Anthropic-compatible)",
        default_base_url: "",
        models_path: "/v1/models",
        auth: Auth::Anthropic,
        listing: Listing::Data,
        key_url: "",
        api: Api::Anthropic,
        chat_path: "/v1/messages",
        needs_base_url: true,
        builtin: false,
        seeds: seeds![],
    },
    Kind {
        id: "custom_openai",
        name: "Custom (OpenAI-compatible)",
        default_base_url: "",
        models_path: "/models",
        auth: Auth::Bearer,
        listing: Listing::Data,
        key_url: "",
        api: Api::OpenAi,
        chat_path: "/chat/completions",
        needs_base_url: true,
        builtin: false,
        seeds: seeds![],
    },
];

pub fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|kind| kind.id == id)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
pub struct Model {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// Typed in by the user rather than listed by the provider; kept across refreshes.
    #[serde(default)]
    pub custom: bool,
    /// How many tokens it reads at once, when the provider's list says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_window: Option<u64>,
}

/// One provider the user added. Several of the same kind are fine (a work and a personal key).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
pub struct Provider {
    pub id: String,
    pub kind: String,
    pub name: String,
    /// Empty uses the kind's default.
    #[serde(default)]
    pub base_url: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Every model the provider offers, as last listed.
    #[serde(default)]
    pub available: Vec<Model>,
    /// The models the user turned on: the ones agents can pick.
    #[serde(default)]
    pub models: Vec<String>,
    /// The last four characters of the saved key, so the page can show which one it is.
    #[serde(default)]
    pub key_hint: String,
    #[serde(default)]
    pub refreshed_at: Option<Stamp>,
}

fn yes() -> bool {
    true
}

impl Provider {
    /// Add built-in models a newer Vixen knows about, switched on, in the kind's order.
    /// Returns whether anything was added.
    pub fn add_missing_seeds(&mut self) -> bool {
        let kind = self.kind();
        let missing: Vec<&Seed> = kind.seeds.iter().filter(|seed| !self.available.iter().any(|model| model.id == seed.id)).collect();
        for seed in &missing {
            let at = kind.seeds.iter().position(|other| other.id == seed.id).unwrap_or(0).min(self.available.len());
            self.available.insert(at, Model { id: seed.id.into(), name: seed.name.into(), custom: false, context_window: None });
            let at = at.min(self.models.len());
            self.models.insert(at, seed.id.into());
        }
        !missing.is_empty()
    }

    /// The built-in Claude Code provider, as a fresh config gets it.
    pub fn claude_code() -> Self {
        Self::builtin(kind(CLAUDE_CODE).expect("Claude Code kind"))
    }

    /// A built-in provider, as a fresh config gets it: its id is its kind's.
    pub fn builtin(kind: &Kind) -> Self {
        Self::new(kind.id.into(), kind, &[])
    }

    /// A fresh provider of `kind` with its built-in models switched on.
    pub fn new(id: String, kind: &Kind, existing: &[Provider]) -> Self {
        let same = existing.iter().filter(|provider| provider.kind == kind.id).count();
        let name = if same == 0 { kind.name.to_string() } else { format!("{} {}", kind.name, same + 1) };
        let available: Vec<Model> = kind.seeds.iter().map(|seed| Model { id: seed.id.into(), name: seed.name.into(), custom: false, context_window: None }).collect();
        Self {
            id,
            kind: kind.id.into(),
            name,
            base_url: String::new(),
            enabled: true,
            models: available.iter().map(|model| model.id.clone()).collect(),
            available,
            key_hint: String::new(),
            refreshed_at: None,
        }
    }

    pub fn kind(&self) -> &'static Kind {
        kind(&self.kind).expect("validated kind")
    }

    pub fn base_url(&self) -> String {
        let url = if self.base_url.trim().is_empty() { self.kind().default_base_url } else { self.base_url.trim() };
        let url = url.trim_end_matches('/');
        // Ollama's paths (/api/tags, /v1/chat/completions) start at the server's root, but its
        // OpenAI-style address ends in /v1, so either is accepted.
        if self.kind == "ollama" {
            return url.strip_suffix("/v1").unwrap_or(url).trim_end_matches('/').to_string();
        }
        url.to_string()
    }

    /// Check a provider sent back by the Settings page against the one Vixen has.
    pub fn validate(&self, current: &Provider) -> Result<(), String> {
        if self.id != current.id || self.kind != current.kind {
            return Err("A provider can't change its kind.".into());
        }
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 60 {
            return Err("Give the provider a name of up to 60 characters.".into());
        }
        if !self.base_url.trim().is_empty() {
            validate_base_url(self.base_url.trim())?;
        } else if self.kind().needs_base_url {
            return Err("This provider needs a base URL.".into());
        }
        for model in &self.available {
            validate_model_id(&model.id)?;
        }
        if let Some(missing) = self.models.iter().find(|id| !self.available.iter().any(|model| &model.id == *id)) {
            return Err(format!("Unknown model: {missing}"));
        }
        if self.key_hint != current.key_hint || self.refreshed_at != current.refreshed_at {
            return Err("The key and the model list are changed by their own buttons.".into());
        }
        if self.kind().builtin && (!self.enabled || !self.base_url.trim().is_empty()) {
            return Err(format!("{} is always on and uses its own sign-in.", self.kind().name));
        }
        Ok(())
    }

    /// Take a freshly listed set of models: keep the user's own, and the switched-on models that still exist.
    pub fn take_listing(&mut self, mut listed: Vec<Model>) {
        listed.sort_by(|a, b| a.id.cmp(&b.id));
        listed.dedup_by(|a, b| a.id == b.id);
        for model in self.available.iter().filter(|model| model.custom) {
            if !listed.iter().any(|other| other.id == model.id) {
                listed.push(model.clone());
            }
        }
        self.models.retain(|id| listed.iter().any(|model| &model.id == id));
        self.available = listed;
        self.refreshed_at = Some(Stamp::now());
    }
}

pub fn validate_base_url(url: &str) -> Result<(), String> {
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    let ok = host.is_some_and(|host| !host.is_empty() && !host.starts_with('/'))
        && url.len() <= 300
        && !url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\\');
    if ok { Ok(()) } else { Err(format!("Not a usable base URL: {url}")) }
}

/// Model ids end up as a `--model` argument, so keep them to what model ids look like.
pub fn validate_model_id(id: &str) -> Result<(), String> {
    let ok =
        !id.is_empty() && id.len() <= 200 && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && id.chars().all(|c| c.is_ascii_alphanumeric() || "._:/@+-".contains(c));
    if ok { Ok(()) } else { Err(format!("Not a valid model id: {id}")) }
}

/// API keys are stored and sent as they are; refuse anything that isn't a plain token.
pub fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > 1000 || !key.chars().all(|c| c.is_ascii_graphic() && c != '"' && c != '\\' && c != '\'') {
        return Err("That doesn't look like an API key. Paste it without spaces or quotes.".into());
    }
    Ok(())
}

pub fn key_hint(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

// ---- Listing models -----------------------------------------------------------------

/// The headers that sign a request to a provider: its key, the way it wants it.
pub fn auth_headers(kind: &Kind, key: Option<&str>) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        match kind.auth {
            Auth::Bearer | Auth::OptionalBearer => headers.push(("Authorization".into(), format!("Bearer {key}"))),
            Auth::Anthropic => {
                headers.push(("x-api-key".into(), key.to_string()));
                if kind.id != "anthropic" {
                    headers.push(("Authorization".into(), format!("Bearer {key}")));
                }
            }
            Auth::Google => headers.push(("x-goog-api-key".into(), key.to_string())),
            Auth::None => {}
        }
    }
    if kind.auth == Auth::Anthropic || kind.api == Api::Anthropic {
        headers.push(("anthropic-version".into(), "2023-06-01".into()));
    }
    headers
}

/// The URL and headers (as `Name: value` lines) that list a provider's models.
pub fn models_request(provider: &Provider, key: Option<&str>) -> (String, Vec<String>) {
    let kind = provider.kind();
    let url = format!("{}{}", provider.base_url(), kind.models_path);
    let headers = auth_headers(kind, key).into_iter().map(|(name, value)| format!("{name}: {value}")).collect();
    (url, headers)
}

/// A listed model's context window, under the name each provider has for it.
fn context_window(model: &Value) -> Option<u64> {
    // OpenRouter and Together, Groq, Mistral, Anthropic, Google.
    const NAMES: &[&str] = &["context_length", "context_window", "max_context_length", "max_input_tokens", "inputTokenLimit"];
    NAMES.iter().find_map(|name| model[*name].as_u64()).filter(|window| *window > 0)
}

/// The models in a list-models answer, sorted, without duplicates.
pub fn parse_models(listing: Listing, body: &str) -> Result<Vec<Model>, String> {
    let json: Value = serde_json::from_str(body).map_err(|_| "The provider didn't answer with a model list.".to_string())?;
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let mut models: Vec<Model> = match listing {
        Listing::Data => json
            .get("data")
            .and_then(Value::as_array)
            .ok_or("The provider didn't answer with a model list.")?
            .iter()
            .map(|item| Model {
                id: text(item, "id"),
                name: [text(item, "display_name"), text(item, "name")].into_iter().find(|name| !name.is_empty()).unwrap_or_default(),
                custom: false,
                context_window: context_window(item),
            })
            .collect(),
        Listing::Google => json
            .get("models")
            .and_then(Value::as_array)
            .ok_or("The provider didn't answer with a model list.")?
            .iter()
            .filter(|item| {
                // Embedding and other models that can't chat are left out.
                item.get("supportedGenerationMethods").and_then(Value::as_array).is_none_or(|methods| methods.iter().any(|method| method == "generateContent"))
            })
            .map(|item| Model {
                id: text(item, "name").trim_start_matches("models/").to_string(),
                name: text(item, "displayName"),
                custom: false,
                context_window: context_window(item),
            })
            .collect(),
        Listing::Ollama => json
            .get("models")
            .and_then(Value::as_array)
            .ok_or("Ollama didn't answer with a model list.")?
            .iter()
            .map(|item| Model { id: text(item, "name"), name: String::new(), custom: false, context_window: None })
            .collect(),
    };
    models.retain(|model| validate_model_id(&model.id).is_ok());
    if models.iter().all(|model| model.name == model.id) {
        for model in &mut models {
            model.name.clear();
        }
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    Ok(models)
}

/// A short reason from an error answer: `{"error": {"message": …}}` and its relatives.
pub fn error_message(status: u16, body: &str) -> String {
    let json: Option<Value> = serde_json::from_str(body).ok();
    let message = json
        .as_ref()
        .and_then(|json| [json.pointer("/error/message"), json.pointer("/message"), json.get("error")].into_iter().flatten().find_map(|value| value.as_str().map(str::to_string)));
    let reason = match status {
        401 | 403 => "The key was refused",
        404 => "That address has no model list",
        429 => "Rate limited",
        _ => "The provider answered with an error",
    };
    match message {
        Some(message) if !message.is_empty() => format!("{reason} ({status}): {}", message.chars().take(200).collect::<String>()),
        _ => format!("{reason} ({status})."),
    }
}

/// Ask the provider for its models, with curl so no key ever lands on a command line:
/// the headers go in on stdin.
pub async fn fetch_models(provider: &Provider, key: Option<&str>) -> Result<Vec<Model>, String> {
    use tokio::io::AsyncWriteExt;

    let kind = provider.kind();
    if !kind.refreshable() {
        return Err(format!("{} has no model list to fetch. Add model ids yourself.", provider.name));
    }
    if kind.needs_key() && key.is_none_or(str::is_empty) {
        return Err("Save an API key first.".into());
    }
    let (url, headers) = models_request(provider, key);
    let mut child = tokio::process::Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", "20", "-H", "@-", "-w", "\n%{http_code}", "--", &url])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Couldn't run curl: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("No stdin")?;
    stdin.write_all(format!("{}\n", headers.join("\n")).as_bytes()).await.map_err(|e| e.to_string())?;
    drop(stdin);

    let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (body, status) = stdout.rsplit_once('\n').unwrap_or(("", &stdout));
    let status: u16 = status.trim().parse().unwrap_or(0);
    if status == 0 {
        let detail = String::from_utf8_lossy(&output.stderr).trim().trim_start_matches("curl: ").to_string();
        return Err(if kind.id == "ollama" {
            format!("Ollama isn't reachable at {}. Is it running?", provider.base_url())
        } else {
            format!("Couldn't reach {}: {detail}", provider.base_url())
        });
    }
    if status >= 400 {
        return Err(error_message(status, body));
    }
    parse_models(kind.listing, body)
}

// ---- Agents ---------------------------------------------------------------------------

/// Where Vixen's engine sends an agent's requests, and how it signs them.
#[derive(Clone, PartialEq)]
pub struct Endpoint {
    pub api: Api,
    /// The provider's kind id, for the few things only one provider does.
    pub kind: &'static str,
    /// The provider's name, for messages.
    pub name: String,
    /// The chat endpoint; for Gemini, the base the model is added to.
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The models the user turned on for this provider: the ones a Task subagent may run on.
    pub models: Vec<String>,
    /// The context windows of its models, by model id, where its list says.
    pub windows: HashMap<String, u64>,
}

impl std::fmt::Debug for Endpoint {
    // Headers carry the key: leave them out.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint").field("api", &self.api).field("kind", &self.kind).field("url", &self.url).finish_non_exhaustive()
    }
}

/// How the engine reaches a provider. None for the coding CLIs, which run as their own programs.
pub fn endpoint(provider: &Provider, key: Option<&str>) -> Option<Endpoint> {
    let kind = provider.kind();
    if kind.builtin {
        return None;
    }
    Some(Endpoint {
        api: kind.api,
        kind: kind.id,
        name: provider.name.clone(),
        url: format!("{}{}", provider.base_url(), kind.chat_path),
        headers: auth_headers(kind, key),
        models: provider.models.clone(),
        windows: provider.available.iter().filter_map(|model| Some((model.id.clone(), model.context_window?))).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(kind_id: &str) -> Provider {
        Provider::new("p1".into(), kind(kind_id).unwrap(), &[])
    }

    #[test]
    fn every_kind_is_consistent() {
        let mut ids: Vec<&str> = KINDS.iter().map(|kind| kind.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), KINDS.len(), "kind ids are unique");
        assert_eq!(KINDS.iter().filter(|kind| kind.builtin).map(|kind| kind.id).collect::<Vec<_>>(), [CLAUDE_CODE, CODEX, GEMINI_CLI]);
        for kind in KINDS.iter().filter(|kind| !kind.builtin) {
            assert_eq!(kind.needs_base_url, kind.default_base_url.is_empty(), "{}", kind.id);
            assert!(kind.refreshable(), "{}", kind.id);
            if !kind.needs_base_url {
                validate_base_url(kind.default_base_url).unwrap();
            }
            for seed in kind.seeds {
                validate_model_id(seed.id).unwrap();
            }
        }
    }

    #[test]
    fn a_new_gemini_provider_starts_on_models_that_follow_googles_newest() {
        assert_eq!(provider("google").models, ["gemini-pro-latest", "gemini-flash-latest", "gemini-flash-lite-latest"]);
    }

    #[test]
    fn a_new_provider_gets_its_built_in_models_and_a_unique_name() {
        let first = provider("openai");
        assert_eq!(first.name, "OpenAI");
        assert!(first.models.contains(&"gpt-5".to_string()));
        assert_eq!(first.models.len(), first.available.len());

        let second = Provider::new("p2".into(), kind("openai").unwrap(), &[first]);
        assert_eq!(second.name, "OpenAI 2");
    }

    #[test]
    fn model_ids_that_could_become_flags_are_refused() {
        for good in ["gpt-5", "anthropic/claude-sonnet-4.5", "llama3.2:latest", "claude-opus-4-5-20251101", "gpt-oss@v1+x"] {
            assert!(validate_model_id(good).is_ok(), "{good}");
        }
        for bad in ["", "--dangerously-skip-permissions", "-m", "a b", "a;rm -rf /", "x\"y", &"a".repeat(201)] {
            assert!(validate_model_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn keys_and_urls_are_checked() {
        assert!(validate_key("sk-ant-api03-abc_DEF-123").is_ok());
        for bad in ["", "sk 123", "sk\"x", "sk\\x", "key\n"] {
            assert!(validate_key(bad).is_err(), "{bad:?}");
        }
        assert_eq!(key_hint("sk-abcdef1234"), "1234");
        assert_eq!(key_hint("ab"), "ab");

        assert!(validate_base_url("http://localhost:4000").is_ok());
        for bad in ["localhost:4000", "ftp://x", "https://", "https://a b", "file:///etc"] {
            assert!(validate_base_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_settings_page_cant_change_the_kind_key_or_enable_unknown_models() {
        let current = provider("openai");
        let mut edited = current.clone();
        edited.name = "Work".into();
        edited.models = vec!["gpt-5".into()];
        edited.base_url = "https://proxy.example.com/v1".into();
        assert!(edited.validate(&current).is_ok());

        let mut wrong_kind = current.clone();
        wrong_kind.kind = "anthropic".into();
        assert!(wrong_kind.validate(&current).is_err());

        let mut unknown = current.clone();
        unknown.models.push("gpt-9".into());
        assert!(unknown.validate(&current).unwrap_err().contains("gpt-9"));

        let mut hint = current.clone();
        hint.key_hint = "abcd".into();
        assert!(hint.validate(&current).is_err());

        let mut nameless = current.clone();
        nameless.name = "  ".into();
        assert!(nameless.validate(&current).is_err());

        let custom = provider("custom_openai");
        assert!(custom.validate(&custom).unwrap_err().contains("base URL"));
    }

    #[test]
    fn claude_code_is_built_in_and_always_on() {
        let claude = Provider::claude_code();
        assert_eq!((claude.id.as_str(), claude.name.as_str()), (CLAUDE_CODE, "Claude Code"));
        assert_eq!(claude.models[..5], ["fable", "opus", "sonnet", "haiku", "claude-opus-5-6"], "the aliases, then the versions");
        assert!(endpoint(&claude, None).is_none());
        assert!(is_claude_code("") && is_claude_code(CLAUDE_CODE) && !is_claude_code("p1"));

        let mut off = claude.clone();
        off.enabled = false;
        assert!(off.validate(&claude).is_err());
        let mut proxied = claude.clone();
        proxied.base_url = "https://example.com".into();
        assert!(proxied.validate(&claude).is_err());

        let mut custom = claude.clone();
        custom.available.push(Model { id: "claude-opus-9".into(), name: String::new(), custom: true, context_window: None });
        custom.models.push("claude-opus-9".into());
        assert!(custom.validate(&claude).is_ok());
    }

    #[test]
    fn new_versions_join_saved_models_once_and_stay_off_when_switched_off() {
        let saved = |id: &str, custom: bool| Model { id: id.into(), name: String::new(), custom, context_window: None };
        let mut claude = Provider::claude_code();
        claude.available = vec![saved("fable", false), saved("opus", false), saved("sonnet", false), saved("haiku", false), saved("claude-opus-5-5", true)];
        claude.models = vec!["opus".into(), "claude-opus-5-5".into()];
        assert!(claude.add_missing_seeds());
        assert!(claude.models.contains(&"claude-opus-5-6".to_string()));
        assert!(!claude.models.contains(&"haiku".to_string()), "what was off stays off");
        assert_eq!(claude.models.iter().filter(|id| *id == "claude-opus-5-5").count(), 1, "a version the user had added isn't doubled");
        assert_eq!(claude.available.iter().filter(|model| model.id == "claude-opus-5-5").count(), 1);

        claude.models.retain(|id| id != "claude-opus-5-6");
        assert!(!claude.add_missing_seeds());
        assert!(!claude.models.contains(&"claude-opus-5-6".to_string()), "nor does a version come back on the next start");
    }

    #[test]
    fn a_removed_cli_can_be_added_back_in_its_own_place_but_claude_code_stays() {
        let ids = |providers: &[Provider]| providers.iter().map(|provider| provider.id.clone()).collect::<Vec<_>>();
        let mut all: Vec<Provider> = KINDS.iter().filter(|kind| kind.builtin).map(Provider::builtin).collect();
        add(&mut all, kind("openrouter").unwrap(), "or".into()).unwrap();
        assert!(removed_clis(&all).is_empty());

        remove(&mut all, CODEX).unwrap();
        remove(&mut all, GEMINI_CLI).unwrap();
        assert_eq!((ids(&all), removed_clis(&all)), (vec![CLAUDE_CODE.to_string(), "or".into()], vec![CODEX.to_string(), GEMINI_CLI.into()]));
        assert!(remove(&mut all, CODEX).is_err(), "it's gone already");
        assert!(remove(&mut all, CLAUDE_CODE).is_err() && remove(&mut all, "").is_err());

        add(&mut all, kind(GEMINI_CLI).unwrap(), "unused".into()).unwrap();
        add(&mut all, kind(CODEX).unwrap(), "unused".into()).unwrap();
        assert_eq!(ids(&all), [CLAUDE_CODE, CODEX, GEMINI_CLI, "or"]);
        assert_eq!(add(&mut all, kind(CODEX).unwrap(), "unused".into()).unwrap_err(), "Codex is already there.");
    }

    #[test]
    fn codex_is_built_in_always_on_and_runs_without_an_endpoint() {
        let codex = Provider::builtin(kind(CODEX).unwrap());
        assert_eq!((codex.id.as_str(), codex.name.as_str()), (CODEX, "Codex"));
        assert_eq!(codex.models[0], "gpt-6.3-astra");
        assert!(endpoint(&codex, None).is_none());
        assert!(is_builtin(CODEX) && is_builtin(CLAUDE_CODE) && is_builtin("") && !is_builtin("openai") && !is_builtin("p1"));
        let mut off = codex.clone();
        off.enabled = false;
        assert_eq!(off.validate(&codex).unwrap_err(), "Codex is always on and uses its own sign-in.");
    }

    #[test]
    fn the_gemini_cli_is_built_in_apart_from_geminis_api() {
        let gemini = Provider::builtin(kind(GEMINI_CLI).unwrap());
        assert_eq!((gemini.id.as_str(), gemini.name.as_str()), (GEMINI_CLI, "Gemini"));
        assert!(gemini.models.contains(&"gemini-3.1-pro-preview".to_string()));
        assert!(endpoint(&gemini, None).is_none(), "it runs as its own program");
        assert!(is_builtin(GEMINI_CLI) && !is_builtin("google"), "Google's API still takes a key");
    }

    #[test]
    fn a_refresh_keeps_custom_models_and_drops_vanished_ones() {
        let mut provider = provider("openai");
        provider.available.push(Model { id: "my-finetune".into(), name: String::new(), custom: true, context_window: None });
        provider.models = vec!["gpt-5".into(), "o3".into(), "my-finetune".into()];

        provider.take_listing(vec![
            Model { id: "gpt-5".into(), name: String::new(), custom: false, context_window: None },
            Model { id: "gpt-5-2025-08-07".into(), name: String::new(), custom: false, context_window: None },
            Model { id: "gpt-5".into(), name: String::new(), custom: false, context_window: None },
        ]);

        let ids: Vec<&str> = provider.available.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["gpt-5", "gpt-5-2025-08-07", "my-finetune"]);
        assert_eq!(provider.models, ["gpt-5", "my-finetune"]);
        assert!(provider.refreshed_at.is_some());
    }

    #[test]
    fn builds_the_list_models_request_for_each_auth_style() {
        let (url, headers) = models_request(&provider("anthropic"), Some("sk-ant"));
        assert_eq!(url, "https://api.anthropic.com/v1/models?limit=1000");
        assert_eq!(headers, ["x-api-key: sk-ant", "anthropic-version: 2023-06-01"]);

        let mut openai = provider("openai");
        openai.base_url = "https://proxy.example.com/v1/".into();
        let (url, headers) = models_request(&openai, Some("sk-1"));
        assert_eq!(url, "https://proxy.example.com/v1/models");
        assert_eq!(headers, ["Authorization: Bearer sk-1"]);

        let (url, headers) = models_request(&provider("google"), Some("AIza"));
        assert_eq!(url, "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000");
        assert_eq!(headers, ["x-goog-api-key: AIza"]);

        let (url, headers) = models_request(&provider("ollama"), None);
        assert_eq!(url, "http://localhost:11434/api/tags");
        assert!(headers.is_empty());
    }

    #[test]
    fn ollama_takes_a_key_only_for_its_cloud() {
        let kind = kind("ollama").unwrap();
        assert!(!kind.needs_key(), "a local Ollama runs without a key");
        assert!(kind.takes_key());

        let mut cloud = provider("ollama");
        cloud.base_url = "https://ollama.com/v1/".into();
        assert_eq!(cloud.base_url(), "https://ollama.com", "its OpenAI-style address works too");
        let (url, headers) = models_request(&cloud, Some("ollama-key"));
        assert_eq!(url, "https://ollama.com/api/tags");
        assert_eq!(headers, vec!["Authorization: Bearer ollama-key".to_string()]);
        let chat = endpoint(&cloud, Some("ollama-key")).unwrap();
        assert_eq!(chat.url, "https://ollama.com/v1/chat/completions");
        assert!(chat.headers.contains(&("Authorization".to_string(), "Bearer ollama-key".to_string())));
    }

    #[test]
    fn parses_each_model_list_shape() {
        let openai = r#"{"object":"list","data":[{"id":"gpt-5","object":"model"},{"id":"gpt-4o-2024-08-06"},{"id":"--bad"}]}"#;
        let ids: Vec<String> = parse_models(Listing::Data, openai).unwrap().into_iter().map(|model| model.id).collect();
        assert_eq!(ids, ["gpt-4o-2024-08-06", "gpt-5"]);

        let anthropic = r#"{"data":[{"id":"claude-opus-4-5-20251101","display_name":"Claude Opus 4.5","type":"model"}],"has_more":false}"#;
        assert_eq!(parse_models(Listing::Data, anthropic).unwrap()[0].name, "Claude Opus 4.5");

        let google = r#"{"models":[
            {"name":"models/gemini-2.5-pro","displayName":"Gemini 2.5 Pro","supportedGenerationMethods":["generateContent","countTokens"]},
            {"name":"models/text-embedding-004","displayName":"Embedding","supportedGenerationMethods":["embedContent"]}]}"#;
        let models = parse_models(Listing::Google, google).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!((models[0].id.as_str(), models[0].name.as_str()), ("gemini-2.5-pro", "Gemini 2.5 Pro"));

        let ollama = r#"{"models":[{"name":"qwen3-coder:30b","size":1},{"name":"llama3.2:latest"}]}"#;
        let ids: Vec<String> = parse_models(Listing::Ollama, ollama).unwrap().into_iter().map(|model| model.id).collect();
        assert_eq!(ids, ["llama3.2:latest", "qwen3-coder:30b"]);

        assert!(parse_models(Listing::Data, "<html>").is_err());
        assert!(parse_models(Listing::Data, r#"{"models":[]}"#).is_err());
    }

    #[test]
    fn a_models_context_window_is_read_under_each_providers_name_for_it() {
        let listed = r#"{"data":[{"id":"a","context_length":128000},{"id":"b","max_input_tokens":200000},{"id":"c","context_window":0},{"id":"d"}]}"#;
        let windows: Vec<Option<u64>> = parse_models(Listing::Data, listed).unwrap().into_iter().map(|model| model.context_window).collect();
        assert_eq!(windows, [Some(128_000), Some(200_000), None, None]);
        let google = r#"{"models":[{"name":"models/gemini-2.5-pro","inputTokenLimit":1048576}]}"#;
        assert_eq!(parse_models(Listing::Google, google).unwrap()[0].context_window, Some(1_048_576));

        let mut provider = provider("openrouter");
        provider.take_listing(parse_models(Listing::Data, listed).unwrap());
        assert_eq!(endpoint(&provider, None).unwrap().windows, HashMap::from([("a".to_string(), 128_000), ("b".to_string(), 200_000)]));
    }

    #[test]
    fn a_model_saved_before_context_windows_loads_without_one() {
        let saved: Model = serde_json::from_str(r#"{"id":"gpt-5","name":"GPT-5","custom":false}"#).unwrap();
        assert_eq!((saved.id.as_str(), saved.context_window), ("gpt-5", None));
    }

    #[test]
    fn error_answers_become_short_reasons() {
        let message = error_message(401, r#"{"error":{"message":"Incorrect API key provided","type":"invalid_request_error"}}"#);
        assert_eq!(message, "The key was refused (401): Incorrect API key provided");
        assert_eq!(error_message(404, "not json"), "That address has no model list (404).");
        assert!(error_message(500, r#"{"error":"boom"}"#).ends_with("boom"));
    }

    #[test]
    fn every_provider_but_the_coding_clis_gets_an_engine_endpoint() {
        assert!(endpoint(&Provider::claude_code(), None).is_none());

        let anthropic = endpoint(&provider("anthropic"), Some("sk-ant")).unwrap();
        assert_eq!((anthropic.api, anthropic.url.as_str()), (Api::Anthropic, "https://api.anthropic.com/v1/messages"));
        assert!(anthropic.headers.contains(&("x-api-key".into(), "sk-ant".into())));
        assert!(anthropic.headers.contains(&("anthropic-version".into(), "2023-06-01".into())));
        assert!(!format!("{anthropic:?}").contains("sk-ant"), "keys stay out of logs");

        let openai = endpoint(&provider("openai"), Some("sk-oa")).unwrap();
        assert_eq!((openai.api, openai.url.as_str()), (Api::OpenAi, "https://api.openai.com/v1/chat/completions"));
        assert_eq!(openai.headers, [("Authorization".to_string(), "Bearer sk-oa".to_string())]);

        let google = endpoint(&provider("google"), Some("g")).unwrap();
        assert_eq!((google.api, google.url.as_str()), (Api::Google, "https://generativelanguage.googleapis.com/v1beta"));
        assert_eq!(google.headers, [("x-goog-api-key".to_string(), "g".to_string())]);

        let deepseek = endpoint(&provider("deepseek"), Some("d")).unwrap();
        assert_eq!(deepseek.url, "https://api.deepseek.com/anthropic/v1/messages");
        assert!(deepseek.headers.contains(&("Authorization".into(), "Bearer d".into())));

        assert_eq!(endpoint(&provider("openrouter"), Some("k")).unwrap().url, "https://openrouter.ai/api/v1/chat/completions");
        let ollama = endpoint(&provider("ollama"), None).unwrap();
        assert_eq!((ollama.url.as_str(), ollama.headers.len()), ("http://localhost:11434/v1/chat/completions", 0));
    }
}

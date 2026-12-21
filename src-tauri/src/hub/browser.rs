//! The browser tools: an agent opens its app in a headless browser of its own, acts on the
//! page the way a person would, and reads what the page logged. Together with `dev_server`
//! and the mail tools, that lets it try a whole sign-up flow end to end.

use super::Hub;
use super::team::Def;
use crate::agents::stream::SCREENSHOT_SAVED;
use crate::engine::Attachment;
use crate::engine::tools::{Outcome, Spec, fail};
use serde_json::{Value, json};

pub const DEFS: &[Def] = &[
    Def {
        name: "browser_open",
        description: "Open a page in your own headless browser (it keeps cookies between calls) and wait for it to load. Returns the page as an outline: elements you can act on carry a ref such as [ref=e12]. A path such as /login opens on this worktree's app; start the app with dev_server first.",
        schema: || json!({"type": "object", "properties": {"url": {"type": "string", "description": "A full URL, or a path on this worktree's app."}}, "required": ["url"]}),
        read_only: false,
    },
    Def {
        name: "browser_snapshot",
        description: "The page open in your browser, as an outline with refs. Take one when the page may have changed by itself.",
        schema: || json!({"type": "object", "properties": {}}),
        read_only: true,
    },
    Def {
        name: "browser_click",
        description: "Click an element by its ref from the latest outline, then wait for what the click started (a navigation or requests) and return the new outline.",
        schema: || {
            json!({"type": "object", "properties": {
                "ref": {"type": "string", "description": "Such as e12."},
                "element": {"type": "string", "description": "What it is in a few words, such as “Sign up button”, for the user following along."}
            }, "required": ["ref"]})
        },
        read_only: false,
    },
    Def {
        name: "browser_type",
        description: "Replace the text in a field by its ref, optionally pressing Enter afterwards to submit, and return the new outline.",
        schema: || {
            json!({"type": "object", "properties": {
                "ref": {"type": "string", "description": "The field's ref, such as e12."},
                "element": {"type": "string", "description": "What it is in a few words, such as “email field”, for the user following along."},
                "text": {"type": "string", "description": "What to type; empty clears the field."},
                "submit": {"type": "boolean", "description": "Press Enter after typing."}
            }, "required": ["ref", "text"]})
        },
        read_only: false,
    },
    Def {
        name: "browser_select",
        description: "Pick an option of a select box (a combobox in the outline) by its label or value, and return the new outline.",
        schema: || {
            json!({"type": "object", "properties": {
                "ref": {"type": "string", "description": "The select box's ref."},
                "element": {"type": "string", "description": "What it is in a few words, such as “plan picker”, for the user following along."},
                "option": {"type": "string", "description": "The option's label or value."}
            }, "required": ["ref", "option"]})
        },
        read_only: false,
    },
    Def {
        name: "browser_press",
        description: "Press a key on whatever has focus: Enter, Tab, Escape, Backspace, Delete, Space, the arrow keys, Home, End, PageUp or PageDown. Returns the new outline.",
        schema: || json!({"type": "object", "properties": {"key": {"type": "string"}}, "required": ["key"]}),
        read_only: false,
    },
    Def {
        name: "browser_screenshot",
        description: "A picture of the page open in your browser, to check layout and looks. The outline is cheaper for reading text and finding refs; take a screenshot only when how it looks matters and your model can see images.",
        schema: || json!({"type": "object", "properties": {"full_page": {"type": "boolean", "description": "The whole page, not only the window."}}}),
        read_only: true,
    },
    Def {
        name: "browser_console",
        description: "What the page logged since you last asked: console messages, uncaught errors, failed requests and HTTP errors.",
        schema: || json!({"type": "object", "properties": {}}),
        read_only: true,
    },
    Def {
        name: "browser_close",
        description: "Close your browser tab, forgetting its cookies and storage, for example to start again signed out.",
        schema: || json!({"type": "object", "properties": {}}),
        read_only: false,
    },
];

pub fn offered(hub: &Hub) -> bool {
    hub.browser().is_some()
}

pub fn is_browser_tool(name: &str) -> bool {
    DEFS.iter().any(|def| def.name == name)
}

pub fn specs() -> impl Iterator<Item = Spec> {
    DEFS.iter().map(|def| Spec { name: def.name.into(), description: def.description.into(), schema: (def.schema)() })
}

/// Where `browser_open` goes: a path opens on the agent's own app.
pub fn address(url: &str, app: Option<&str>) -> Result<String, String> {
    let url = url.trim();
    if url.starts_with('/') {
        let app = app.ok_or("This agent's app has no address. Give a full URL instead.")?;
        return Ok(format!("{}{url}", app.trim_end_matches('/')));
    }
    // A scheme, unless what follows the colon is a port, as in localhost:3000.
    if let Some((scheme, rest)) = url.split_once(':')
        && !rest.starts_with(|c: char| c.is_ascii_digit())
        && !scheme.is_empty()
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        let scheme = scheme.to_ascii_lowercase();
        return if matches!(scheme.as_str(), "http" | "https" | "about" | "data") { Ok(url.to_string()) } else { Err("Only http and https pages can be opened.".into()) };
    }
    if url.is_empty() {
        return Err("url is required.".into());
    }
    // "localhost:8000/login" or "example.com": the way people type addresses.
    let host = url.split(['/', ':', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let local = host == "localhost" || host == "127.0.0.1" || host.rsplit('.').next() == Some("test");
    Ok(format!("{}://{url}", if local { "http" } else { "https" }))
}

/// Take a screenshot and save it with the agent's attachments, where the conversation shows it.
pub async fn screenshot(hub: &Hub, agent: &str, input: &Value) -> Outcome {
    screenshot_for(hub, agent, input, hub.agents().is_some()).await
}

/// Take a screenshot of `owner`'s tab. An agent's is kept with its attachments when
/// `with_agent`; any other goes to a temporary file, and comes with the answer as well.
pub async fn screenshot_for(hub: &Hub, owner: &str, input: &Value, with_agent: bool) -> Outcome {
    let taken = async {
        let tab = hub.browser().and_then(|browser| browser.open_tab(owner)).ok_or("No page is open. Open one with browser_open first.")?;
        let jpeg = tab.screenshot(input["full_page"].as_bool().unwrap_or(false)).await?;
        if with_agent && let Some(agents) = hub.agents() {
            return agents.store_screenshot(owner, &jpeg);
        }
        let name: String = owner.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
        let path = std::env::temp_dir().join(format!("vixen-screenshot-{name}-{}-{}.jpg", std::process::id(), super::random_token()));
        std::fs::write(&path, &jpeg).map_err(|e| format!("Vixen couldn't save the screenshot: {e}"))?;
        Ok(Attachment { media_type: "image/jpeg".into(), path })
    }
    .await;
    match taken {
        Ok(image) => Outcome { output: format!("{SCREENSHOT_SAVED}{}\nThe picture follows.", image.path.display()), is_error: false, image: Some(image) },
        Err(error) => fail(error),
    }
}

pub async fn call(hub: &Hub, agent: &str, name: &str, input: &Value) -> Result<String, String> {
    let app = hub.agents().and_then(|agents| agents.agent(agent).ok()).and_then(|found| found.env.url());
    call_for(hub, agent, app.as_deref(), name, input).await
}

/// A browser tool on `owner`'s tab, where a path opens on `app`.
pub async fn call_for(hub: &Hub, owner: &str, app: Option<&str>, name: &str, input: &Value) -> Result<String, String> {
    let browser = hub.browser().ok_or("The browser isn't available in this Vixen.")?;
    let text = |key: &str| input[key].as_str().map(str::trim).unwrap_or_default().to_string();
    let reference = || {
        let reference = text("ref");
        if reference.is_empty() { Err("ref is required: use one the outline shows, such as e12.".to_string()) } else { Ok(reference) }
    };
    let open_tab = || browser.open_tab(owner).ok_or("No page is open. Open one with browser_open first.".to_string());
    match name {
        "browser_open" => {
            let url = address(&text("url"), app)?;
            browser.tab(owner).await?.open(&url).await
        }
        "browser_snapshot" => open_tab()?.snapshot().await,
        "browser_click" => open_tab()?.click(&reference()?).await,
        "browser_type" => open_tab()?.type_text(&reference()?, input["text"].as_str().unwrap_or_default(), input["submit"].as_bool().unwrap_or(false)).await,
        "browser_select" => open_tab()?.select(&reference()?, &text("option")).await,
        "browser_press" => open_tab()?.press(&text("key")).await,
        "browser_console" => Ok(open_tab()?.console()),
        "browser_close" => Ok(if browser.close_tab(owner).await { "Closed the tab; its cookies are gone." } else { "No tab was open." }.to_string()),
        _ => Err(format!("There is no browser tool called {name}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_completed_the_way_people_type_them() {
        let app = Some("http://127.0.0.1:8001");
        assert_eq!(address("/login", app).unwrap(), "http://127.0.0.1:8001/login");
        assert_eq!(address("/login", Some("http://127.0.0.1:8001/")).unwrap(), "http://127.0.0.1:8001/login");
        assert!(address("/login", None).unwrap_err().contains("full URL"));
        assert_eq!(address("https://laravel.com/docs", app).unwrap(), "https://laravel.com/docs");
        assert_eq!(address("localhost:3000/cart", app).unwrap(), "http://localhost:3000/cart");
        assert_eq!(address("shop.test/cart", app).unwrap(), "http://shop.test/cart");
        assert_eq!(address("example.com", app).unwrap(), "https://example.com");
        assert!(address("file:///etc/passwd", app).is_err());
        assert!(address("javascript:alert(1)", app).is_err());
        assert!(address("  ", app).is_err());
    }
}

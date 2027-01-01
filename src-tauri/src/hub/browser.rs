//! The browser tools: an agent opens its app in a headless browser of its own, acts on the
//! page the way a person would, and reads what the page logged. Together with `dev_server`
//! and the mail tools, that lets it try a whole sign-up flow end to end.

use super::Hub;
use super::team::Def;
use crate::agents::comparison::Compared;
use crate::agents::stream::SCREENSHOT_SAVED;
use crate::browser::size::Size;
use crate::engine::Attachment;
use crate::engine::tools::{Outcome, Spec, fail};
use serde_json::{Value, json};
use std::path::Path;

pub const DEFS: &[Def] = &[
    Def {
        name: "browser_open",
        description: "Open a page in your own headless browser (it keeps cookies between calls) and wait for it to load. Returns the page as an outline: elements you can act on carry a ref such as [ref=e12]. A path such as /login opens on this worktree's app; start the app with dev_server first.",
        schema: || json!({"type": "object", "properties": {"url": {"type": "string", "description": "A full URL, or a path on this worktree's app."}}, "required": ["url"]}),
        read_only: false,
    },
    Def {
        name: "browser_size",
        description: "Show pages in your tab at another size from now on: desktop (1280×800), tablet (820×1180) or phone (390×844). Tablet and phone have a touch screen and a mobile browser. Returns the new outline.",
        schema: || {
            json!({"type": "object", "properties": {
                "size": {"type": "string", "enum": ["desktop", "tablet", "phone"]},
                "width": {"type": "integer", "description": "Instead of the size's own, 200 to 4000."},
                "height": {"type": "integer", "description": "Instead of the size's own, 200 to 4000."}
            }, "required": ["size"]})
        },
        read_only: true,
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
        name: "browser_hover",
        description: "Rest the pointer on an element by its ref, for a menu or tooltip that shows on hover, and return the new outline.",
        schema: || {
            json!({"type": "object", "properties": {
                "ref": {"type": "string", "description": "Such as e12."},
                "element": {"type": "string", "description": "What it is in a few words, for the user following along."}
            }, "required": ["ref"]})
        },
        read_only: true,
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
        name: "browser_upload",
        description: "Fill a file field with files from the folder you work in, by its ref or that of the button that asks for them. They replace what it held. Returns the new outline.",
        schema: || {
            json!({"type": "object", "properties": {
                "ref": {"type": "string", "description": "Such as e12."},
                "element": {"type": "string", "description": "What it is in a few words, for the user following along."},
                "files": {"type": "array", "items": {"type": "string"}, "description": "Their paths."}
            }, "required": ["ref", "files"]})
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
        description: "A picture of the page open in your browser, to check layout and looks. The outline is cheaper for reading text and finding refs; take a screenshot only when how it looks matters and your model can see images. With before or after, the user gets to compare the two pictures of a page you changed.",
        schema: || {
            json!({"type": "object", "properties": {
                "full_page": {"type": "boolean", "description": "The whole page, not only the window."},
                "before": {"type": "string", "description": "Keep this as the picture from before your change. A short name for the page and its state, such as “Checkout, empty cart”."},
                "after": {"type": "string", "description": "Keep this as the picture from after your change. The same name as its before picture."}
            }})
        },
        read_only: true,
    },
    Def {
        name: "browser_accessibility",
        description: "Check the open page for common accessibility problems: missing names, labels and alt text, low contrast, heading order, language and zoom. Each comes with a ref and how to fix it.",
        schema: || json!({"type": "object", "properties": {}}),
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

/// For the agent's system prompt.
pub const INSTRUCTIONS: &str = "\n- browser_open opens a page in a headless browser of your own; browser_click, browser_hover, browser_type, browser_select, browser_upload and browser_press act on elements by the refs its outline shows, and browser_console shows what the page logged. browser_size shows pages as a tablet or phone does; check a change to a page's layout there too. browser_accessibility lists a page's accessibility problems; run it on pages you build or change. Use them to try a change end to end the way a person would: start the app with dev_server, open it, go through the flow, and follow mail it sends with mail_wait.\
    \n- When you change how a page looks, let the user compare. Before your first edit, start the app with dev_server, open the page and call browser_screenshot with before set to a short name for it, such as “Checkout”. Once you're done, open it again and call browser_screenshot with after set to the same name, with the page in the same state, at the same size and with the same full_page. Do this for each page the change shows on, up to about five. Skip it when your model can't see images, the app can't run or nothing visible changes.";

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
    // Only an agent's own conversation has a view to compare pictures in.
    let compared = match Compared::asked(input) {
        Ok(compared) => compared.filter(|_| with_agent),
        Err(error) => return fail(error),
    };
    let taken: Result<(Attachment, Size), String> = async {
        let tab = hub.browser().and_then(|browser| browser.open_tab(owner)).ok_or("No page is open. Open one with browser_open first.")?;
        let (jpeg, size) = tab.screenshot(input["full_page"].as_bool().unwrap_or(false)).await?;
        if with_agent && let Some(agents) = hub.agents() {
            return Ok((agents.store_screenshot(owner, &jpeg)?, size));
        }
        let name: String = owner.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
        let path = std::env::temp_dir().join(format!("vixen-screenshot-{name}-{}-{}.jpg", std::process::id(), super::random_token()));
        std::fs::write(&path, &jpeg).map_err(|e| format!("Vixen couldn't save the screenshot: {e}"))?;
        Ok((Attachment { media_type: "image/jpeg".into(), path }, size))
    }
    .await;
    match taken {
        Ok((image, size)) => {
            let mut output = format!("{SCREENSHOT_SAVED}{}\n", image.path.display());
            if let Some(compared) = compared.map(|compared| compared.at(size)) {
                output.push_str(&compared.note());
                output.push('\n');
                let entries = hub.agents().and_then(|agents| agents.transcript(owner).ok()).unwrap_or_default();
                if let Some(unmatched) = compared.unmatched(&entries) {
                    output.push_str(&unmatched);
                    output.push('\n');
                }
            } else {
                output.push_str(&format!("Size: {size}.\n"));
            }
            output.push_str("The picture follows.");
            Outcome { output, is_error: false, image: Some(image) }
        }
        Err(error) => fail(error),
    }
}

pub async fn call(hub: &Hub, agent: &str, name: &str, input: &Value) -> Result<String, String> {
    let app = hub.agents().and_then(|agents| agents.agent(agent).ok()).and_then(|found| found.env.url());
    // Its worktree, or the project's own folder while it only looks.
    let folder = hub.agents().and_then(|agents| agents.rules_for(agent)).map(|(_, folder)| folder);
    call_for(hub, agent, Workplace { app: app.as_deref(), folder: folder.as_deref() }, name, input).await
}

/// Where whoever uses the browser works.
#[derive(Clone, Copy)]
pub struct Workplace<'a> {
    /// The address of its app, on which a path opens.
    pub app: Option<&'a str>,
    /// The folder uploads come from, and never from outside.
    pub folder: Option<&'a Path>,
}

/// A browser tool on `owner`'s tab.
pub async fn call_for(hub: &Hub, owner: &str, workplace: Workplace<'_>, name: &str, input: &Value) -> Result<String, String> {
    let browser = hub.browser().ok_or("The browser isn't available in this Vixen.")?;
    let text = |key: &str| input[key].as_str().map(str::trim).unwrap_or_default().to_string();
    let reference = || {
        let reference = text("ref");
        if reference.is_empty() { Err("ref is required: use one the outline shows, such as e12.".to_string()) } else { Ok(reference) }
    };
    let open_tab = || browser.open_tab(owner).ok_or("No page is open. Open one with browser_open first.".to_string());
    match name {
        "browser_open" => {
            let url = address(&text("url"), workplace.app)?;
            browser.tab(owner).await?.open(&url).await
        }
        "browser_size" => {
            let size = Size::asked(input)?;
            match browser.set_size(owner, size).await? {
                Some(tab) => Ok(format!("Your tab is now {size}. A page that picks its layout while it loads needs opening again.\n\n{}", tab.snapshot().await?)),
                None => Ok(format!("The next page you open shows at {size}.")),
            }
        }
        "browser_snapshot" => open_tab()?.snapshot().await,
        "browser_click" => open_tab()?.click(&reference()?).await,
        "browser_hover" => open_tab()?.hover(&reference()?).await,
        "browser_type" => open_tab()?.type_text(&reference()?, input["text"].as_str().unwrap_or_default(), input["submit"].as_bool().unwrap_or(false)).await,
        "browser_select" => open_tab()?.select(&reference()?, &text("option")).await,
        "browser_upload" => {
            let (tab, reference) = (open_tab()?, reference()?);
            let folder = workplace.folder.ok_or("Vixen doesn't know which project's files to take. Pass project.")?;
            tab.upload(&reference, browser.copies(folder, files(input)?).await?).await
        }
        "browser_press" => open_tab()?.press(&text("key")).await,
        "browser_accessibility" => open_tab()?.accessibility().await,
        "browser_console" => Ok(open_tab()?.console()),
        "browser_close" => Ok(if browser.close_tab(owner).await { "Closed the tab; its cookies are gone." } else { "No tab was open." }.to_string()),
        _ => Err(format!("There is no browser tool called {name}.")),
    }
}

/// The paths a `browser_upload` call names.
fn files(input: &Value) -> Result<Vec<String>, String> {
    let paths: Option<Vec<String>> = input["files"].as_array().map(|paths| paths.iter().filter_map(Value::as_str).map(str::to_string).collect());
    paths
        .filter(|paths| !paths.is_empty() && paths.len() == input["files"].as_array().map_or(0, Vec::len) && paths.iter().all(|path| !path.trim().is_empty()))
        .ok_or_else(|| "files is required: a list of paths in the folder you work in, such as [\"tests/photo.png\"].".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_names_its_files_in_a_list() {
        assert_eq!(files(&json!({"files": ["a.png", "b/c.png"]})).unwrap(), ["a.png", "b/c.png"]);
        for wrong in [json!({}), json!({"files": "a.png"}), json!({"files": []}), json!({"files": ["a.png", 1]}), json!({"files": [" "]})] {
            assert!(files(&wrong).unwrap_err().contains("a list of paths"), "{wrong}");
        }
    }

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

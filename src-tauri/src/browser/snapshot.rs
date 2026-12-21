//! A page as an agent reads it: Chrome's accessibility tree turned into a short outline.
//! Elements an agent can act on carry a ref (`[ref=e25]`), which the browser tools take to
//! click or type. Layout-only wrappers disappear, and text that only repeats a button's or
//! a link's name is left out, so a page fits in a few hundred lines.

use serde_json::Value;
use std::collections::HashMap;

/// The longest outline an agent gets; a longer page is cut.
const MAX_CHARS: usize = 25_000;
/// The longest name or text shown for one element.
const MAX_NAME: usize = 200;
/// How deep the outline follows elements inside elements. Each level takes room on the
/// stack, and a page nested deeper would crash Vixen; nobody reads that deep anyway.
const MAX_DEPTH: usize = 250;

/// Roles that only group or style what's inside them: their children take their place.
const TRANSPARENT: &[&str] =
    &["generic", "none", "presentation", "strong", "emphasis", "LabelText", "mark", "time", "abbr", "Abbr", "subscript", "superscript", "MenuListPopup", "Section"];
/// Roles that never show: their text is already part of something else.
const HIDDEN: &[&str] = &["InlineTextBox", "ListMarker", "LineBreak"];
/// Roles whose name is their text, so the text inside isn't shown again.
const NAMED_BY_CONTENT: &[&str] = &[
    "link",
    "button",
    "heading",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "tab",
    "option",
    "treeitem",
    "cell",
    "columnheader",
    "rowheader",
    "checkbox",
    "radio",
    "switch",
];
/// Roles that hold a value someone types or picks: what's inside is the value.
const FIELDS: &[&str] = &["textbox", "searchbox", "spinbutton", "slider"];
/// Roles an agent can act on, so they get a ref even when they aren't focusable.
const ACTIONABLE: &[&str] = &[
    "link",
    "button",
    "textbox",
    "searchbox",
    "combobox",
    "listbox",
    "checkbox",
    "radio",
    "switch",
    "slider",
    "spinbutton",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "tab",
    "option",
    "treeitem",
];

/// One piece of the outline.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Text(String),
    /// An element's line and what it contains.
    Element(String, Vec<Item>),
}

struct Tree<'a> {
    nodes: HashMap<&'a str, &'a Value>,
}

/// The outline of a page from `Accessibility.getFullAXTree`'s nodes.
pub fn render(nodes: &[Value]) -> String {
    let tree = Tree { nodes: nodes.iter().filter_map(|node| Some((node["nodeId"].as_str()?, node))).collect() };
    let Some(root) = nodes.iter().find(|node| node.get("parentId").is_none()) else {
        return "The page is empty.".into();
    };
    let title = clean(str_of(&root["name"]["value"]));
    let url = property(root, "url").and_then(Value::as_str).unwrap_or_default();
    let mut out = format!("Page: {}\nURL: {}\n\n", if title.is_empty() { "(no title)" } else { &title }, shorten(url, MAX_NAME));
    let items = tree.children(root, false, 0);
    if items.is_empty() {
        out.push_str("(nothing on the page)\n");
    }
    write(&mut out, &merge_text(items), 0);
    if out.chars().count() > MAX_CHARS {
        let cut: String = out.chars().take(MAX_CHARS).collect();
        let end = cut.rfind('\n').unwrap_or(cut.len());
        return format!("{}\n… (the page goes on; this is the first part)", &cut[..end]);
    }
    out.trim_end().to_string()
}

impl Tree<'_> {
    fn children(&self, node: &Value, skip_text: bool, depth: usize) -> Vec<Item> {
        if depth >= MAX_DEPTH {
            return vec![Item::Text("… (nested too deep to show)".into())];
        }
        node["childIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|id| self.nodes.get(id))
            .flat_map(|child| self.items(child, skip_text, depth + 1))
            .collect()
    }

    fn items(&self, node: &Value, skip_text: bool, depth: usize) -> Vec<Item> {
        let role = str_of(&node["role"]["value"]);
        if HIDDEN.contains(&role) {
            return Vec::new();
        }
        if node["ignored"].as_bool().unwrap_or(false) || TRANSPARENT.contains(&role) {
            return self.children(node, skip_text, depth);
        }
        let name = clean(str_of(&node["name"]["value"]));
        if role == "StaticText" {
            return if skip_text || name.is_empty() { Vec::new() } else { vec![Item::Text(name)] };
        }
        let line = line(node, role, &name);
        if FIELDS.contains(&role) {
            return vec![Item::Element(line, Vec::new())];
        }
        let inside = merge_text(self.children(node, skip_text || NAMED_BY_CONTENT.contains(&role), depth));
        // A plain container of text reads as one line: "paragraph: It takes a minute."
        if let [Item::Text(text)] = inside.as_slice()
            && !ACTIONABLE.contains(&role)
        {
            return vec![Item::Element(format!("{line}: {text}"), Vec::new())];
        }
        if inside.is_empty() && name.is_empty() && !is_actionable(node, role) && !matches!(role, "image" | "img" | "separator") {
            return Vec::new();
        }
        vec![Item::Element(line, inside)]
    }
}

/// `link "Log in" [ref=e13] -> /login`, `textbox "Email" [ref=e25] [required]: ada@example.com`.
fn line(node: &Value, role: &str, name: &str) -> String {
    let mut line = role.to_string();
    if !name.is_empty() {
        line.push_str(&format!(" \"{}\"", name.replace('"', "\\\"")));
    }
    if is_actionable(node, role)
        && let Some(id) = node["backendDOMNodeId"].as_u64()
    {
        line.push_str(&format!(" [ref=e{id}]"));
    }
    for state in states(node, role) {
        line.push_str(&format!(" [{state}]"));
    }
    if role == "link"
        && let Some(url) = property(node, "url").and_then(Value::as_str)
        && !url.is_empty()
    {
        line.push_str(&format!(" -> {}", shorten(url, MAX_NAME)));
    }
    let value = clean(str_of(&node["value"]["value"]));
    if !value.is_empty() && value != name {
        line.push_str(&format!(": {value}"));
    }
    line
}

fn is_actionable(node: &Value, role: &str) -> bool {
    ACTIONABLE.contains(&role) || (role != "RootWebArea" && property(node, "focusable").and_then(Value::as_bool).unwrap_or(false))
}

/// The states worth knowing before acting: `checked`, `disabled`, `level=1`.
fn states(node: &Value, role: &str) -> Vec<String> {
    let mut states = Vec::new();
    for item in node["properties"].as_array().into_iter().flatten() {
        let value = &item["value"]["value"];
        let on = value.as_bool() == Some(true) || value.as_str() == Some("true");
        match item["name"].as_str().unwrap_or_default() {
            "checked" | "pressed" if value.as_str() == Some("mixed") => states.push("mixed".into()),
            "checked" if on => states.push("checked".into()),
            "pressed" if on => states.push("pressed".into()),
            "selected" if on => states.push("selected".into()),
            "disabled" if on => states.push("disabled".into()),
            "required" if on => states.push("required".into()),
            "invalid" if on => states.push("invalid".into()),
            "expanded" => states.push(if on { "expanded" } else { "collapsed" }.into()),
            "focused" if on => states.push("focused".into()),
            "level" if role == "heading" => {
                if let Some(level) = value.as_u64() {
                    states.push(format!("level={level}"));
                }
            }
            _ => {}
        }
    }
    states
}

/// Text next to text becomes one piece, as it reads on the page.
fn merge_text(items: Vec<Item>) -> Vec<Item> {
    let mut merged: Vec<Item> = Vec::with_capacity(items.len());
    for item in items {
        match (merged.last_mut(), item) {
            (Some(Item::Text(before)), Item::Text(text)) => {
                before.push(' ');
                before.push_str(&text);
            }
            (_, item) => merged.push(item),
        }
    }
    merged
}

fn write(out: &mut String, items: &[Item], depth: usize) {
    let indent = "  ".repeat(depth);
    for item in items {
        match item {
            Item::Text(text) => out.push_str(&format!("{indent}- text: {text}\n")),
            Item::Element(line, inside) => {
                out.push_str(&format!("{indent}- {line}\n"));
                write(out, inside, depth + 1);
            }
        }
    }
}

fn property<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    node["properties"].as_array()?.iter().find(|item| item["name"] == name).map(|item| &item["value"]["value"])
}

fn str_of(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// Whitespace collapsed to single spaces, and at most `MAX_NAME` characters.
fn clean(text: &str) -> String {
    shorten(&text.split_whitespace().collect::<Vec<_>>().join(" "), MAX_NAME)
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max { text.to_string() } else { format!("{}…", text.chars().take(max).collect::<String>()) }
}

/// The element id behind a ref such as `e25`, as the outline shows it.
pub fn parse_ref(reference: &str) -> Option<i64> {
    let reference = reference.trim().trim_start_matches('[').trim_end_matches(']');
    let reference = reference.strip_prefix("ref=").unwrap_or(reference);
    reference.strip_prefix('e')?.parse().ok().filter(|id| *id > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sign_up_form() -> Vec<Value> {
        serde_json::from_str(include_str!("fixtures/sign-up-form.json")).unwrap()
    }

    #[test]
    fn a_form_reads_as_a_short_outline_with_refs_on_what_can_be_acted_on() {
        let outline = render(&sign_up_form());
        let body = outline.split_once("\n\n").unwrap().1;
        assert!(outline.starts_with("Page: Sign up\nURL: data:text/html"), "{outline}");
        assert_eq!(
            body,
            [
                "- navigation",
                "  - link \"Home\" [ref=e10]",
                "  - link \"Log in\" [ref=e13]",
                "- main",
                "  - heading \"Create your account\" [level=1]",
                "  - paragraph: It takes a minute. No card needed.",
                "  - form",
                "    - text: Email",
                "    - textbox \"Email\" [ref=e25] [required]: ada@example.com",
                "    - text: Password",
                "    - textbox \"Password\" [ref=e30]",
                "    - checkbox \"Send me news\" [ref=e33] [checked]",
                "    - combobox \"Plan\" [ref=e35] [collapsed]: Pro",
                "      - option \"Free\" [ref=e37]",
                "      - option \"Pro\" [ref=e38] [selected]",
                "    - button \"Sign up\" [ref=e39]",
                "    - button \"Cancel\" [ref=e41] [disabled]",
                "  - text: Already have one?",
                "  - image \"Logo\"",
                "  - list",
                "    - listitem: Fast",
                "    - listitem: Private",
            ]
            .join("\n"),
        );
    }

    /// A page of `depth` wrappers of `role`, each inside the last, with `text` at the bottom.
    fn nested(depth: usize, role: &str, text: &str) -> Vec<Value> {
        let mut nodes = vec![json!({ "nodeId": "0", "role": { "value": "RootWebArea" }, "name": { "value": "Deep" }, "childIds": ["1"] })];
        for level in 1..=depth {
            nodes.push(json!({ "nodeId": level.to_string(), "parentId": (level - 1).to_string(), "role": { "value": role }, "childIds": [(level + 1).to_string()] }));
        }
        nodes.push(json!({ "nodeId": (depth + 1).to_string(), "parentId": depth.to_string(), "role": { "value": "StaticText" }, "name": { "value": text } }));
        nodes
    }

    #[test]
    fn a_page_nested_very_deep_is_shown_down_to_a_limit_instead_of_crashing() {
        assert!(render(&nested(100, "generic", "Found it")).contains("Found it"), "a page nested as deep as real ones is shown whole");
        let deep = render(&nested(100_000, "generic", "Found it"));
        assert!(deep.contains("nested too deep to show") && !deep.contains("Found it"), "{deep}");
        let mut looping = nested(3, "generic", "Never");
        looping[3]["childIds"] = json!(["1"]);
        assert!(render(&looping).contains("nested too deep to show"), "a tree that points back up ends too");
    }

    #[test]
    fn links_show_where_they_go_and_long_pages_are_cut() {
        let link = json!({"nodeId": "2", "parentId": "1", "role": {"value": "link"}, "name": {"value": "Docs"}, "backendDOMNodeId": 7,
            "properties": [{"name": "focusable", "value": {"value": true}}, {"name": "url", "value": {"value": "https://example.com/docs"}}]});
        let root = json!({"nodeId": "1", "role": {"value": "RootWebArea"}, "name": {"value": ""}, "childIds": ["2"]});
        let outline = render(&[root, link]);
        assert!(outline.contains("Page: (no title)"), "{outline}");
        assert!(outline.ends_with("- link \"Docs\" [ref=e7] -> https://example.com/docs"), "{outline}");

        let mut nodes = vec![json!({"nodeId": "0", "role": {"value": "RootWebArea"}, "name": {"value": "Long"}, "childIds": (1..3000).map(|i| i.to_string()).collect::<Vec<_>>()})];
        nodes.extend(
            (1..3000)
                .map(|i| json!({"nodeId": i.to_string(), "parentId": "0", "role": {"value": "button"}, "name": {"value": format!("Button number {i}")}, "backendDOMNodeId": i})),
        );
        let outline = render(&nodes);
        assert!(outline.chars().count() < MAX_CHARS + 100);
        assert!(outline.ends_with("(the page goes on; this is the first part)"), "{}", &outline[outline.len() - 100..]);
    }

    #[test]
    fn refs_are_read_the_way_the_outline_writes_them() {
        assert_eq!(parse_ref("e25"), Some(25));
        assert_eq!(parse_ref("[ref=e25]"), Some(25));
        assert_eq!(parse_ref("ref=e25"), Some(25));
        assert_eq!(parse_ref("25"), None);
        assert_eq!(parse_ref("e0"), None);
        assert_eq!(parse_ref("ex"), None);
    }
}

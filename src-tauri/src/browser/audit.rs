//! The accessibility check: common problems on the open page, each with the element's ref and how
//! to fix it. It reads what Chrome itself knows, the accessibility tree (`Accessibility.getFullAXTree`)
//! and a snapshot of the elements with their styles (`DOMSnapshot.captureSnapshot`). Nothing is put
//! in the page, so a strict content security policy doesn't stop it and no network is needed.
//!
//! Only what's certain is called a problem. Text over a picture or gradient is listed apart, to
//! look at in a screenshot.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// The computed styles the snapshot has to come with, in this order.
pub const STYLES: [&str; 9] = ["color", "background-color", "background-image", "font-size", "font-weight", "opacity", "visibility", "overflow-x", "color-scheme"];
/// The most elements listed for one kind of problem.
const MAX_LISTED: usize = 8;
/// The most refs given for text in the same two colours.
const MAX_ALIKE: usize = 4;
/// The longest text quoted to find an element by.
const MAX_QUOTE: usize = 40;
/// Roles someone presses, which a screen reader calls by name.
const PRESSED: &[&str] = &["link", "button", "menuitem", "menuitemcheckbox", "menuitemradio", "tab"];
/// Roles someone fills in, which need a label.
const FILLED_IN: &[&str] = &["textbox", "searchbox", "combobox", "listbox", "checkbox", "radio", "switch", "slider", "spinbutton", "Date", "DateTime", "InputTime", "ColorWell"];
/// Elements that show a picture, over which the colour behind text can't be known.
const PICTURES: &[&str] = &["IMG", "VIDEO", "CANVAS", "IFRAME", "OBJECT", "EMBED", "svg"];
/// Input types whose value isn't text on the page.
const WITHOUT_TEXT: &[&str] = &["checkbox", "radio", "range", "color", "file", "hidden", "image"];

/// A colour: red, green and blue from 0 to 255, and how opaque it is from 0 to 1.
pub type Color = [f64; 4];

/// A kind of problem, in the order the report has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Page,
    NoName,
    NoLabel,
    OnlyPlaceholder,
    NoAlt,
    HeadingOrder,
    EmptyHeading,
    Contrast,
}

impl Kind {
    const ALL: [Self; 8] = [Self::Page, Self::NoName, Self::NoLabel, Self::OnlyPlaceholder, Self::NoAlt, Self::HeadingOrder, Self::EmptyHeading, Self::Contrast];

    /// What's wrong, and how to fix it.
    const fn about(self) -> (&'static str, &'static str) {
        match self {
            Self::Page => ("The page itself", ""),
            Self::NoName => ("Buttons and links without a name", "Give each text, or an aria-label when it only shows an icon. A picture in it can name it with alt."),
            Self::NoLabel => ("Fields without a label", "Tie a <label> to each, or add an aria-label."),
            Self::OnlyPlaceholder => ("Fields named only by their placeholder, which goes once someone types", "Add a <label> or an aria-label."),
            Self::NoAlt => ("Images without alt text", "Say what each shows in alt (aria-label on an svg), or use alt=\"\" for decoration."),
            Self::HeadingOrder => ("Headings that skip a level", "Go down one level at a time, and set the size with CSS."),
            Self::EmptyHeading => ("Empty headings", "Give each text, or remove it."),
            Self::Contrast => ("Text too close to the colour behind it", "Change either colour until the ratio is reached."),
        }
    }
}

struct Problem {
    kind: Kind,
    /// The line about it, which starts with its ref when it's about an element.
    line: String,
}

/// The report on a page: `tree` is its accessibility tree, `snapshot` its elements, and `colors`
/// what the page's own colours are that `unknown_colors` named.
pub fn report(tree: &[Value], snapshot: &Value, colors: &HashMap<String, Color>) -> String {
    let Some(page) = Snapshot::read(snapshot) else { return "The browser said nothing about this page. Open it again.".into() };
    let mut problems = about_page(tree, &page);
    problems.extend(about_names(tree, &page));
    problems.extend(about_headings(tree));
    let (contrast, unsure) = about_contrast(&page, colors);
    problems.extend(contrast);

    let root = tree.iter().find(|node| node.get("parentId").is_none());
    let title = root.and_then(|root| root["name"]["value"].as_str()).filter(|title| !title.trim().is_empty()).unwrap_or("(no title)");
    let mut out = match problems.len() {
        0 => format!("Accessibility of “{}”: no problems found. This checks common ones, not everything: try the page with only the keyboard too.", quote(title)),
        1 => format!("Accessibility of “{}”: 1 problem.", quote(title)),
        count => format!("Accessibility of “{}”: {count} problems.", quote(title)),
    };
    for kind in Kind::ALL {
        let lines: Vec<&str> = problems.iter().filter(|problem| problem.kind == kind).map(|problem| problem.line.as_str()).collect();
        if lines.is_empty() {
            continue;
        }
        let (what, fix) = kind.about();
        out.push_str(&format!("\n\n{what} ({}).", lines.len()));
        if !fix.is_empty() {
            out.push_str(&format!(" {fix}"));
        }
        for line in lines.iter().take(MAX_LISTED) {
            out.push_str(&format!("\n- {line}"));
        }
        if lines.len() > MAX_LISTED {
            out.push_str(&format!("\n- … and {} more", lines.len() - MAX_LISTED));
        }
    }
    if !unsure.is_empty() {
        out.push_str(&format!("\n\nText over a picture or gradient, whose contrast only a screenshot shows: {}", some_of(&unsure)));
    }
    if page.has_frames() {
        out.push_str("\n\nPages in frames weren't checked: open each by its own address.");
    }
    out
}

/// The colours in the snapshot that aren't written as rgb, such as `oklch(0.7 0.1 200)`: the
/// browser has to say what they are.
pub fn unknown_colors(snapshot: &Value) -> Vec<String> {
    let Some(page) = Snapshot::read(snapshot) else { return Vec::new() };
    let found: HashSet<&str> =
        (0..page.boxes.len()).flat_map(|index| [page.style(index, 0), page.style(index, 1)]).filter(|color| !color.is_empty() && parse_rgb(color).is_none()).collect();
    found.into_iter().map(str::to_string).collect()
}

// ---- Names, labels and headings ------------------------------------------------------

fn about_page(tree: &[Value], page: &Snapshot) -> Vec<Problem> {
    let mut lines = Vec::new();
    let named = |node: &Value| node["name"]["value"].as_str().is_some_and(|name| !name.trim().is_empty());
    if !tree.iter().find(|node| node.get("parentId").is_none()).is_some_and(named) {
        lines.push("It has no title: add a <title> that says which page this is.");
    }
    let html = page.names.iter().position(|name| *name == "HTML");
    if html.is_some_and(|html| page.attribute(html, "lang").is_none_or(|lang| lang.trim().is_empty())) {
        lines.push("It doesn't say its language: add lang to <html>, such as lang=\"en\".");
    }
    let viewport = (0..page.names.len()).find(|node| page.names[*node] == "META" && page.attribute(*node, "name").is_some_and(|name| name.eq_ignore_ascii_case("viewport")));
    if viewport.and_then(|meta| page.attribute(meta, "content")).is_some_and(blocks_zoom) {
        lines.push("Visitors can't zoom in: take user-scalable and maximum-scale out of the viewport tag.");
    }
    if !tree.iter().any(|node| role(node) == Some("heading") && level(node) == Some(1)) {
        lines.push("It has no main heading: make the one that says what the page is an <h1>.");
    }
    lines.into_iter().map(|line| Problem { kind: Kind::Page, line: line.into() }).collect()
}

/// Whether a viewport tag keeps visitors from zooming to twice the size.
fn blocks_zoom(content: &str) -> bool {
    content.split([',', ';']).filter_map(|part| part.split_once('=')).any(|(key, value)| match key.trim().to_ascii_lowercase().as_str() {
        "user-scalable" => matches!(value.trim().to_ascii_lowercase().as_str(), "no" | "0"),
        "maximum-scale" => value.trim().parse::<f64>().is_ok_and(|scale| scale < 2.0),
        _ => false,
    })
}

/// A node's role, unless the tree leaves the node out.
fn role(node: &Value) -> Option<&str> {
    if node["ignored"].as_bool().unwrap_or(false) { None } else { node["role"]["value"].as_str() }
}

fn level(node: &Value) -> Option<u64> {
    node["properties"].as_array()?.iter().find(|property| property["name"] == "level")?["value"]["value"].as_u64()
}

/// Where an element's name came from: the first source that gave one.
fn source(node: &Value) -> Option<&Value> {
    node["name"]["sources"].as_array()?.iter().find(|source| source.get("value").is_some() && source["superseded"] != true)
}

fn about_names(tree: &[Value], page: &Snapshot) -> Vec<Problem> {
    let parents: HashMap<&str, &str> = tree.iter().filter_map(|node| Some((node["nodeId"].as_str()?, node["parentId"].as_str()?))).collect();
    let mut problems = Vec::new();
    let mut nameless = HashSet::new();
    let mut images = Vec::new();
    for node in tree {
        let (Some(role), Some(id)) = (role(node), node["backendDOMNodeId"].as_u64()) else { continue };
        let has_name = node["name"]["value"].as_str().is_some_and(|name| !name.trim().is_empty());
        let element = page.by_id.get(&id).copied();
        let is_file = element.is_some_and(|element| page.names[element] == "INPUT" && page.attribute(element, "type").is_some_and(|kind| kind.eq_ignore_ascii_case("file")));
        // Chrome calls a file field without a label by its button's own text.
        let only_button = is_file && source(node).is_some_and(|source| source["type"] == "contents");
        let kind = match role {
            _ if is_file && (!has_name || only_button) => Kind::NoLabel,
            role if PRESSED.contains(&role) && !has_name => Kind::NoName,
            role if FILLED_IN.contains(&role) && !has_name => Kind::NoLabel,
            role if FILLED_IN.contains(&role) && source(node).is_some_and(|source| source["type"] == "placeholder") => Kind::OnlyPlaceholder,
            // Chrome calls every svg an image; one that doesn't say so itself is an icon beside text.
            "image" | "img" if !has_name && element.is_none_or(|element| page.names[element] != "svg" || page.attribute(element, "role").is_some()) => Kind::NoAlt,
            _ => continue,
        };
        let line = format!("e{id} {}", element.map_or_else(|| role.to_string(), |element| page.label(element)));
        if kind == Kind::NoAlt {
            images.push((node["nodeId"].as_str().unwrap_or_default(), line));
            continue;
        }
        nameless.extend(node["nodeId"].as_str().filter(|_| kind == Kind::NoName));
        problems.push(Problem { kind, line });
    }
    for (node, line) in images {
        // A picture that should have named its link is that link's problem, not one more.
        let in_nameless = std::iter::successors(Some(node), |node| parents.get(node).copied()).take(tree.len()).any(|node| nameless.contains(node));
        if !in_nameless {
            problems.push(Problem { kind: Kind::NoAlt, line });
        }
    }
    problems
}

fn about_headings(tree: &[Value]) -> Vec<Problem> {
    let nodes: HashMap<&str, &Value> = tree.iter().filter_map(|node| Some((node["nodeId"].as_str()?, node))).collect();
    let mut problems = Vec::new();
    let mut before: Option<u64> = None;
    // In the order they're read: the tree lists its nodes in another.
    let mut left: Vec<&Value> = tree.iter().find(|node| node.get("parentId").is_none()).into_iter().collect();
    let mut seen = HashSet::new();
    while let Some(node) = left.pop() {
        if !seen.insert(node["nodeId"].as_str().unwrap_or_default()) {
            continue;
        }
        left.extend(node["childIds"].as_array().into_iter().flatten().rev().filter_map(Value::as_str).filter_map(|id| nodes.get(id)));
        let (Some("heading"), Some(level), Some(id)) = (role(node), level(node), node["backendDOMNodeId"].as_u64()) else { continue };
        let text = node["name"]["value"].as_str().unwrap_or_default();
        if text.trim().is_empty() {
            problems.push(Problem { kind: Kind::EmptyHeading, line: format!("e{id} h{level}") });
        } else if let Some(before) = before.filter(|before| level > before + 1) {
            problems.push(Problem { kind: Kind::HeadingOrder, line: format!("e{id} h{level} “{}” comes after an h{before}", quote(text)) });
        }
        before = Some(level);
    }
    problems
}

// ---- Contrast --------------------------------------------------------------------------

/// Something painted behind text.
struct Paint {
    /// Painted in this order.
    order: (i64, usize),
    place: [f64; 4],
    /// None for a picture or gradient, which could be any colour.
    color: Option<Color>,
    /// The page's own background reaches past its box.
    everywhere: bool,
}

/// Text in one pair of colours that are too close.
struct Alike {
    color: Color,
    behind: Color,
    needed: f64,
    ratio: f64,
    quote: String,
    elements: Vec<u64>,
}

/// The text too close to the colour behind it, and the elements whose text lies on a picture.
fn about_contrast(page: &Snapshot, colors: &HashMap<String, Color>) -> (Vec<Problem>, Vec<u64>) {
    let color_of = |text: &str| parse_rgb(text).or_else(|| colors.get(text).copied());
    let opacities: Vec<f64> = (0..page.names.len()).map(|node| page.opacity(node)).collect();
    let mut paints: Vec<Paint> = (0..page.boxes.len())
        .filter(|index| !page.is_text(page.boxes[*index]) && page.style(*index, 6) != "hidden")
        .flat_map(|index| {
            let (node, name) = (page.boxes[index], page.names[page.boxes[index]]);
            let paint = |color| Paint { order: (page.orders[index], index), place: page.places[index], color, everywhere: matches!(name, "HTML" | "BODY") };
            let [red, green, blue, alpha] = color_of(page.style(index, 1)).unwrap_or([0.0; 4]);
            let alpha = alpha * opacities[node];
            let image = page.style(index, 2);
            let pictured = PICTURES.contains(&name) || !(image.is_empty() || image == "none");
            [(alpha > 0.0).then(|| paint(Some([red, green, blue, alpha]))), (pictured && opacities[node] > 0.0).then(|| paint(None))]
        })
        .flatten()
        .collect();
    paints.sort_by_key(|paint| paint.order);
    // Without a colour of its own, a page is white; one that only has a dark scheme is nearly black.
    let dark = (0..page.boxes.len()).any(|index| page.names[page.boxes[index]] == "HTML" && page.style(index, 8).split_whitespace().eq(["dark"]));
    let canvas = if dark { [18.0, 18.0, 18.0, 1.0] } else { [255.0, 255.0, 255.0, 1.0] };

    let (mut alike, mut unsure): (Vec<Alike>, Vec<u64>) = (Vec::new(), Vec::new());
    for index in 0..page.boxes.len() {
        let Some((element, text)) = page.shown_text(index) else { continue };
        let (Some(id), Some(own)) = (page.ids[element], color_of(page.style(index, 0))) else { continue };
        let opacity = opacities[element];
        if opacity <= 0.0 || page.is_disabled(element) || page.is_clipped_away(element) {
            continue;
        }
        let [x, y, width, height] = page.places[index];
        let (middle_x, middle_y) = (x + width / 2.0, y + height / 2.0);
        let order = (page.orders[index], index);
        let mut behind = Some(canvas);
        for paint in paints.iter().take_while(|paint| paint.order <= order) {
            let [left, top, wide, high] = paint.place;
            let covers = (left..=left + wide).contains(&middle_x) && (top..=top + high).contains(&middle_y);
            if !covers && !paint.everywhere {
                continue;
            }
            behind = match (paint.color, behind) {
                (Some(color), _) if color[3] >= 1.0 => Some(color),
                (Some(color), Some(under)) => Some(over(color, under)),
                _ => None,
            };
        }
        let Some(behind) = behind else {
            if !unsure.contains(&id) {
                unsure.push(id);
            }
            continue;
        };
        let color = over([own[0], own[1], own[2], own[3] * opacity], behind);
        let needed = if page.is_large(index) { 3.0 } else { 4.5 };
        let ratio = contrast(color, behind);
        if ratio >= needed {
            continue;
        }
        let same = |one: Color, other: Color| hex(one) == hex(other);
        match alike.iter_mut().find(|group| same(group.color, color) && same(group.behind, behind) && group.needed.total_cmp(&needed).is_eq()) {
            Some(group) if group.elements.contains(&id) => {}
            Some(group) => group.elements.push(id),
            None => alike.push(Alike { color, behind, needed, ratio, quote: quote(text), elements: vec![id] }),
        }
    }
    // The hardest to read first.
    alike.sort_by(|one, other| one.ratio.total_cmp(&other.ratio));
    let problems = alike.into_iter().map(|group| {
        // Rounded down, so 4.499 doesn't read as enough.
        let ratio = (group.ratio * 100.0).floor() / 100.0;
        let also = if group.elements.len() > 1 { format!("; the same for {}", some_of(&group.elements[1..])) } else { String::new() };
        let line = format!("e{} “{}”: {} on {} is {ratio}:1, and needs {}:1{also}", group.elements[0], group.quote, hex(group.color), hex(group.behind), group.needed);
        Problem { kind: Kind::Contrast, line }
    });
    (problems.collect(), unsure)
}

/// `color` painted over an opaque one.
fn over(color: Color, under: Color) -> Color {
    let mix = |index: usize| color[index] * color[3] + under[index] * (1.0 - color[3]);
    [mix(0), mix(1), mix(2), 1.0]
}

/// How far apart two opaque colours are, from 1 to 21, as WCAG counts it.
fn contrast(one: Color, other: Color) -> f64 {
    let light = |color: Color| {
        let part = |value: f64| {
            let value = value / 255.0;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(color[0]) + 0.7152 * part(color[1]) + 0.0722 * part(color[2]) + 0.05
    };
    let (one, other) = (light(one), light(other));
    one.max(other) / one.min(other)
}

fn hex(color: Color) -> String {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to what fits")]
    let byte = |part: f64| part.round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", byte(color[0]), byte(color[1]), byte(color[2]))
}

/// `rgb(1, 2, 3)` or `rgba(1, 2, 3, 0.5)`, as Chrome writes most colours.
fn parse_rgb(text: &str) -> Option<Color> {
    let parts = text.strip_prefix("rgba(").or_else(|| text.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<f64> = parts.split(',').map(|part| part.trim().parse().ok()).collect::<Option<_>>()?;
    match parts[..] {
        [red, green, blue] => Some([red, green, blue, 1.0]),
        [red, green, blue, alpha] => Some([red, green, blue, alpha]),
        _ => None,
    }
}

// ---- The snapshot ----------------------------------------------------------------------

/// The page's elements and where they're drawn, from `DOMSnapshot.captureSnapshot`. Nodes and
/// boxes go by their index; a node that isn't drawn has no box.
struct Snapshot<'a> {
    strings: Vec<&'a str>,
    parents: Vec<Option<usize>>,
    names: Vec<&'a str>,
    ids: Vec<Option<u64>>,
    attributes: Vec<Vec<(&'a str, &'a str)>>,
    /// What's typed in a field, by node.
    typed: HashMap<usize, &'a str>,
    by_id: HashMap<u64, usize>,
    /// The node of each box.
    boxes: Vec<usize>,
    box_of: HashMap<usize, usize>,
    places: Vec<[f64; 4]>,
    orders: Vec<i64>,
    texts: Vec<&'a str>,
    styles: &'a [Value],
}

impl<'a> Snapshot<'a> {
    /// The page's own document, without those in its frames. None when Chrome sent none.
    fn read(snapshot: &'a Value) -> Option<Self> {
        let strings: Vec<&str> = snapshot["strings"].as_array()?.iter().map(|text| text.as_str().unwrap_or_default()).collect();
        let document = snapshot["documents"].get(0)?;
        let (nodes, layout) = (&document["nodes"], &document["layout"]);
        let index_of = |value: &Value| value.as_u64().and_then(|index| usize::try_from(index).ok());
        let text_at = |value: &Value| index_of(value).and_then(|index| strings.get(index).copied()).unwrap_or_default();
        let list = |value: &'a Value| value.as_array().map(Vec::as_slice).unwrap_or_default();
        let names: Vec<&str> = list(&nodes["nodeName"]).iter().map(text_at).collect();
        let count = names.len();
        // Every list is as long as the names, whatever Chrome sent.
        let filled = |value: &'a Value| (0..count).map(move |index| value.get(index).unwrap_or(&Value::Null));
        let parents = filled(&nodes["parentIndex"]).map(|parent| index_of(parent).filter(|parent| *parent < count)).collect();
        let ids: Vec<Option<u64>> = filled(&nodes["backendNodeId"]).map(Value::as_u64).collect();
        let attributes = filled(&nodes["attributes"]).map(|pairs| list(pairs).as_chunks::<2>().0.iter().map(|[key, value]| (text_at(key), text_at(value))).collect()).collect();
        let typed = ["inputValue", "textValue"]
            .into_iter()
            .flat_map(|key| list(&nodes[key]["index"]).iter().zip(list(&nodes[key]["value"])))
            .filter_map(|(node, value)| Some((index_of(node)?, text_at(value))))
            .collect();
        let boxes: Vec<usize> = list(&layout["nodeIndex"]).iter().map(|node| index_of(node).filter(|node| *node < count)).collect::<Option<_>>()?;
        let drawn = |key: &str| (0..boxes.len()).map(|index| &layout[key][index]).collect::<Vec<&Value>>();
        Some(Self {
            by_id: ids.iter().enumerate().filter_map(|(node, id)| Some(((*id)?, node))).collect(),
            box_of: boxes.iter().enumerate().rev().map(|(index, node)| (*node, index)).collect(),
            places: drawn("bounds").into_iter().map(|place| [0, 1, 2, 3].map(|side| place[side].as_f64().unwrap_or_default())).collect(),
            orders: drawn("paintOrders").into_iter().map(|order| order.as_i64().unwrap_or_default()).collect(),
            texts: drawn("text").into_iter().map(text_at).collect(),
            styles: list(&layout["styles"]),
            strings,
            parents,
            names,
            ids,
            attributes,
            typed,
            boxes,
        })
    }

    /// A box's computed style, by its place in `STYLES`.
    fn style(&self, index: usize, style: usize) -> &'a str {
        let text = self.styles.get(index).and_then(|styles| styles.get(style)).and_then(Value::as_u64);
        text.and_then(|text| usize::try_from(text).ok()).and_then(|text| self.strings.get(text).copied()).unwrap_or_default()
    }

    fn attribute(&self, node: usize, name: &str) -> Option<&'a str> {
        self.attributes[node].iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| *value)
    }

    fn is_text(&self, node: usize) -> bool {
        self.names[node] == "#text"
    }

    /// A node and what it's in, from the inside out.
    fn with_ancestors(&self, node: usize) -> impl Iterator<Item = usize> {
        // No longer than there are nodes, should Chrome ever send a loop.
        std::iter::successors(Some(node), |node| self.parents[*node]).take(self.names.len())
    }

    /// An element as a selector would find it: `button#save.primary`.
    fn label(&self, node: usize) -> String {
        let mut label = self.names[node].to_ascii_lowercase();
        if let Some(id) = self.attribute(node, "id").filter(|id| !id.is_empty()) {
            label.push_str(&format!("#{id}"));
        }
        for class in self.attribute(node, "class").unwrap_or_default().split_whitespace().take(2) {
            label.push_str(&format!(".{class}"));
        }
        for name in ["type", "name", "placeholder", "href", "src"] {
            if let Some(value) = self.attribute(node, name).filter(|value| !value.is_empty()) {
                label.push_str(&format!(" {name}={}", quote(value)));
            }
        }
        label
    }

    fn has_frames(&self) -> bool {
        self.boxes.iter().any(|node| self.names[*node] == "IFRAME")
    }

    /// The text a box shows and the element it's of; None for a box without text to read.
    fn shown_text(&self, index: usize) -> Option<(usize, &'a str)> {
        let node = self.boxes[index];
        let (element, text) = if self.is_text(node) {
            // What CSS puts before or after an element is that element's.
            let element = self.with_ancestors(node).skip(1).find(|node| !self.names[*node].starts_with("::"))?;
            (element, self.texts[index])
        } else if matches!(self.names[node], "INPUT" | "TEXTAREA") && !self.attribute(node, "type").is_some_and(|kind| WITHOUT_TEXT.contains(&kind.to_ascii_lowercase().as_str())) {
            (node, *self.typed.get(&node)?)
        } else {
            return None;
        };
        let [x, y, width, height] = self.places[index];
        let on_page = width > 0.0 && height > 0.0 && x + width > 0.0 && y + height > 0.0;
        // An svg's text has a fill rather than a colour, and symbols and icon fonts aren't read.
        let in_drawing = matches!(self.names[element], "text" | "tspan" | "textPath");
        (on_page && !in_drawing && self.style(index, 6) == "visible" && text.chars().any(char::is_alphanumeric)).then_some((element, text))
    }

    /// How opaque a node is, with everything it's in.
    fn opacity(&self, node: usize) -> f64 {
        self.with_ancestors(node).filter_map(|node| self.box_of.get(&node)).filter_map(|index| self.style(*index, 5).parse::<f64>().ok()).product()
    }

    fn is_disabled(&self, node: usize) -> bool {
        self.with_ancestors(node).any(|node| self.attribute(node, "disabled").is_some() || self.attribute(node, "aria-disabled") == Some("true"))
    }

    /// Whether an element is only there for screen readers, or folded away: in a box too small to see.
    fn is_clipped_away(&self, node: usize) -> bool {
        self.with_ancestors(node).filter_map(|node| self.box_of.get(&node)).any(|index| {
            let [_, _, width, height] = self.places[*index];
            (width <= 1.0 || height <= 1.0) && !matches!(self.style(*index, 7), "visible" | "")
        })
    }

    /// Whether a box's text is large: 24 pixels, or 18.66 when bold.
    fn is_large(&self, index: usize) -> bool {
        let size = self.style(index, 3).trim_end_matches("px").parse::<f64>().unwrap_or_default();
        size >= 24.0 || (size >= 18.66 && self.style(index, 4).parse::<f64>().unwrap_or_default() >= 700.0)
    }
}

/// `e4, e9 and 3 more`.
fn some_of(elements: &[u64]) -> String {
    let named: Vec<String> = elements.iter().take(MAX_ALIKE).map(|id| format!("e{id}")).collect();
    let more = elements.len().saturating_sub(MAX_ALIKE);
    if more > 0 { format!("{} and {more} more", named.join(", ")) } else { named.join(", ") }
}

/// Text on one line, shortened.
fn quote(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > MAX_QUOTE { format!("{}…", text.chars().take(MAX_QUOTE).collect::<String>().trim_end()) } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A box of a made page.
    #[derive(Clone)]
    struct Drawn {
        node: usize,
        place: [f64; 4],
        text: String,
        styles: Vec<String>,
    }

    /// A page put together as Chrome would send it.
    struct Made {
        strings: Vec<String>,
        nodes: Vec<(i64, String, Vec<i64>)>,
        layout: Vec<Drawn>,
        typed: Vec<(usize, String)>,
        tree: Vec<Value>,
    }

    impl Made {
        /// An otherwise flawless page.
        fn new() -> Self {
            let mut page = Self { strings: Vec::new(), nodes: Vec::new(), layout: Vec::new(), typed: Vec::new(), tree: Vec::new() };
            page.tree.push(json!({ "nodeId": "root", "role": { "value": "RootWebArea" }, "name": { "value": "Shop" }, "childIds": [] }));
            page.element(None, "HTML", &[("lang", "en")], [0.0, 0.0, 1000.0, 1000.0], &[]);
            page.element(Some(0), "BODY", &[], [0.0, 0.0, 1000.0, 500.0], &[]);
            page.tree_node("heading", "Shop", 1, json!([{ "name": "level", "value": { "value": 1 } }]), json!([]));
            page
        }

        fn string(&mut self, text: &str) -> i64 {
            let found = self.strings.iter().position(|known| known == text).unwrap_or_else(|| {
                self.strings.push(text.into());
                self.strings.len() - 1
            });
            i64::try_from(found).unwrap()
        }

        /// A drawn element; its ref is its index plus 100. `styles` are the ones that aren't usual.
        fn element(&mut self, parent: Option<usize>, name: &str, attributes: &[(&str, &str)], place: [f64; 4], styles: &[(&str, &str)]) -> usize {
            let attributes = attributes.iter().flat_map(|(key, value)| [self.string(key), self.string(value)]).collect();
            self.nodes.push((parent.map_or(-1, |parent| i64::try_from(parent).unwrap()), name.into(), attributes));
            let usual = ["rgb(0, 0, 0)", "rgba(0, 0, 0, 0)", "none", "16px", "400", "1", "visible", "visible", "normal"];
            let style = |index: usize| styles.iter().find(|(key, _)| *key == STYLES[index]).map_or(usual[index], |(_, value)| *value).to_string();
            let node = self.nodes.len() - 1;
            self.layout.push(Drawn { node, place, text: String::new(), styles: (0..STYLES.len()).map(style).collect() });
            node
        }

        /// Text in `parent`, with its styles as Chrome repeats them.
        fn text(&mut self, parent: usize, text: &str) {
            let around = self.layout.iter().find(|drawn| drawn.node == parent).unwrap().clone();
            self.nodes.push((i64::try_from(parent).unwrap(), "#text".into(), Vec::new()));
            self.layout.push(Drawn { node: self.nodes.len() - 1, text: text.into(), ..around });
        }

        /// A paragraph at `y` with these styles.
        fn paragraph(&mut self, parent: usize, y: f64, text: &str, styles: &[(&str, &str)]) -> usize {
            let node = self.element(Some(parent), "P", &[], [0.0, y, 100.0, 20.0], styles);
            self.text(node, text);
            node
        }

        fn tree_node(&mut self, role: &str, name: &str, node: usize, properties: Value, sources: Value) {
            let id = format!("n{}", self.tree.len());
            self.tree[0]["childIds"].as_array_mut().unwrap().push(json!(id));
            self.tree.push(json!({ "nodeId": id, "parentId": "root", "backendDOMNodeId": node + 100, "role": { "value": role },
                "name": { "value": name, "sources": sources }, "properties": properties }));
        }

        fn snapshot(&mut self) -> Value {
            let (nodes, layout, typed) = (self.nodes.clone(), self.layout.clone(), self.typed.clone());
            let names: Vec<i64> = nodes.iter().map(|node| self.string(&node.1)).collect();
            let texts: Vec<i64> = layout.iter().map(|drawn| if drawn.text.is_empty() { -1 } else { self.string(&drawn.text) }).collect();
            let styles: Vec<Vec<i64>> = layout.iter().map(|drawn| drawn.styles.iter().map(|style| self.string(style)).collect()).collect();
            let values: Vec<i64> = typed.iter().map(|(_, text)| self.string(text)).collect();
            json!({ "strings": self.strings, "documents": [{
                "nodes": {
                    "parentIndex": nodes.iter().map(|node| node.0).collect::<Vec<_>>(),
                    "nodeName": names,
                    "backendNodeId": (100..100 + nodes.len()).collect::<Vec<_>>(),
                    "attributes": nodes.iter().map(|node| node.2.clone()).collect::<Vec<_>>(),
                    "inputValue": { "index": typed.iter().map(|(node, _)| *node).collect::<Vec<_>>(), "value": values },
                },
                "layout": {
                    "nodeIndex": layout.iter().map(|drawn| drawn.node).collect::<Vec<_>>(),
                    "bounds": layout.iter().map(|drawn| drawn.place).collect::<Vec<_>>(),
                    "text": texts,
                    "styles": styles,
                    "paintOrders": layout.iter().map(|_| 1).collect::<Vec<_>>(),
                },
            }] })
        }

        fn report(&mut self) -> String {
            let snapshot = self.snapshot();
            report(&self.tree, &snapshot, &HashMap::new())
        }
    }

    #[test]
    fn a_page_without_problems_says_so_and_what_isnt_checked() {
        let mut page = Made::new();
        page.paragraph(1, 0.0, "Readable", &[]);
        let said = page.report();
        assert!(said.starts_with("Accessibility of “Shop”: no problems found.") && said.lines().count() == 1, "{said}");
    }

    #[test]
    fn nameless_buttons_fields_and_images_are_told_apart_each_with_its_ref() {
        let mut page = Made::new();
        let place = [0.0, 0.0, 20.0, 20.0];
        let icon = page.element(Some(1), "BUTTON", &[("id", "save"), ("class", "icon big wide")], place, &[]);
        page.tree_node("button", "", icon, json!([]), json!([]));
        let field = page.element(Some(1), "INPUT", &[("name", "email")], place, &[]);
        page.tree_node("textbox", "", field, json!([]), json!([]));
        let hinted = page.element(Some(1), "INPUT", &[("name", "city")], place, &[]);
        page.tree_node("textbox", "City", hinted, json!([]), json!([{ "type": "attribute" }, { "type": "placeholder", "value": { "value": "City" } }]));
        let labelled = page.element(Some(1), "INPUT", &[("name", "fine")], place, &[]);
        page.tree_node(
            "textbox",
            "Name",
            labelled,
            json!([]),
            json!([{ "type": "relatedElement", "value": { "value": "Name" } }, { "type": "placeholder", "value": { "value": "Ann" } }]),
        );
        let file = page.element(Some(1), "INPUT", &[("type", "file")], place, &[]);
        page.tree_node("button", "Choose File", file, json!([]), json!([{ "type": "contents", "value": { "value": "Choose File" } }]));
        let image = page.element(Some(1), "IMG", &[("src", "/cat.png")], place, &[]);
        page.tree_node("image", "", image, json!([]), json!([]));
        // An icon beside text, and one that says it's an image.
        let decoration = page.element(Some(1), "svg", &[], place, &[]);
        page.tree_node("image", "", decoration, json!([]), json!([]));
        let chart = page.element(Some(1), "svg", &[("role", "img")], place, &[]);
        page.tree_node("image", "", chart, json!([]), json!([]));
        // The picture in a nameless link is the link's problem.
        let link = page.element(Some(1), "A", &[("href", "/cart")], place, &[]);
        page.tree_node("link", "", link, json!([]), json!([]));
        let inside = page.element(Some(link), "IMG", &[], place, &[]);
        page.tree_node("image", "", inside, json!([]), json!([]));
        let parent = page.tree[page.tree.len() - 2]["nodeId"].clone();
        page.tree.last_mut().unwrap()["parentId"] = parent;
        // What's hidden from screen readers isn't read, so it needs no name.
        page.tree_node("button", "", icon, json!([]), json!([]));
        page.tree.last_mut().unwrap()["ignored"] = json!(true);

        let said = page.report();
        assert!(said.starts_with("Accessibility of “Shop”: 7 problems."), "{said}");
        for part in [
            format!(
                "Buttons and links without a name (2). Give each text, or an aria-label when it only shows an icon. A picture in it can name it with alt.\n- e{} button#save.icon.big\n- e{} a href=/cart",
                icon + 100,
                link + 100
            ),
            format!("Fields without a label (2). Tie a <label> to each, or add an aria-label.\n- e{} input name=email\n- e{} input type=file", field + 100, file + 100),
            format!("once someone types (1). Add a <label> or an aria-label.\n- e{} input name=city", hinted + 100),
            format!(
                "Images without alt text (2). Say what each shows in alt (aria-label on an svg), or use alt=\"\" for decoration.\n- e{} img src=/cat.png\n- e{} svg",
                image + 100,
                chart + 100
            ),
        ] {
            assert!(said.contains(&part), "no “{part}” in:\n{said}");
        }
    }

    #[test]
    fn headings_are_followed_in_reading_order() {
        let mut page = Made::new();
        for (level, text) in [(2, "Cart"), (4, "Totals"), (2, "Help"), (3, " ")] {
            let node = page.element(Some(1), "H2", &[], [0.0; 4], &[]);
            page.tree_node("heading", text, node, json!([{ "name": "level", "value": { "value": level } }]), json!([]));
        }
        // Chrome lists the nodes in another order than they're read in.
        page.tree[1..].reverse();
        let said = page.report();
        assert!(said.contains("Headings that skip a level (1).") && said.contains("h4 “Totals” comes after an h2"), "{said}");
        assert!(said.contains("Empty headings (1).") && said.contains(" h3"), "{said}");
    }

    #[test]
    fn a_page_without_a_title_language_zoom_or_main_heading_hears_each() {
        let mut page = Made::new();
        page.nodes[0].2.clear();
        page.tree[0]["name"]["value"] = json!(" ");
        page.tree.truncate(1);
        page.element(Some(0), "META", &[("name", "viewport"), ("content", "width=device-width, maximum-scale=1.0")], [0.0; 4], &[]);
        let said = page.report();
        assert!(said.starts_with("Accessibility of “(no title)”: 4 problems.\n\nThe page itself (4).\n- It has no title"), "{said}");
        assert!(blocks_zoom("width=device-width,user-scalable = No") && blocks_zoom("maximum-scale=1"));
        assert!(!blocks_zoom("width=device-width, initial-scale=1") && !blocks_zoom("maximum-scale=5, user-scalable=yes"));
    }

    #[test]
    fn contrast_is_counted_as_wcag_does() {
        let (black, white) = ([0.0, 0.0, 0.0, 1.0], [255.0, 255.0, 255.0, 1.0]);
        assert!((contrast(black, white) - 21.0).abs() < 0.001);
        // The grey known for being just enough on white, and the one just short of it.
        assert!(contrast(parse_rgb("rgb(118, 118, 118)").unwrap(), white) >= 4.5);
        assert!(contrast(parse_rgb("rgb(119, 119, 119)").unwrap(), white) < 4.5);
        assert_eq!(hex(over([0.0, 0.0, 0.0, 0.5], white)), "#808080");
        assert_eq!(parse_rgb("oklch(0.7 0.1 200)"), None);
    }

    #[test]
    fn text_is_compared_with_whats_painted_behind_it_and_alike_ones_are_told_once() {
        let mut page = Made::new();
        let grey = [("color", "rgb(170, 170, 170)")];
        let first = page.paragraph(1, 0.0, "Too light", &grey);
        let second = page.paragraph(1, 30.0, "Also too light", &grey);
        page.paragraph(1, 60.0, "—", &grey);
        page.paragraph(1, 90.0, "Large enough", &[("color", "rgb(140, 140, 140)"), ("font-size", "24px")]);
        let dark = page.element(Some(1), "DIV", &[], [0.0, 120.0, 200.0, 40.0], &[("background-color", "rgb(0, 0, 0)")]);
        page.paragraph(dark, 120.0, "Fine on black", &grey);
        let faded = page.element(Some(1), "DIV", &[], [0.0, 200.0, 200.0, 40.0], &[("opacity", "0.3")]);
        let pale = page.paragraph(faded, 200.0, "Black, but faded", &[]);
        let field = page.element(Some(1), "INPUT", &[], [0.0, 300.0, 100.0, 20.0], &[("color", "rgb(255, 255, 255)")]);
        page.typed.push((field, "White on white".into()));

        let said = page.report();
        assert!(said.contains("Text too close to the colour behind it (3)."), "{said}");
        assert!(said.contains(&format!("- e{} “Too light”: #aaaaaa on #ffffff is 2.32:1, and needs 4.5:1; the same for e{}", first + 100, second + 100)), "{said}");
        assert!(said.contains(&format!("- e{} “Black, but faded”: #b3b3b3 on #ffffff", pale + 100)), "{said}");
        let hardest = said.lines().find(|line| line.starts_with("- ")).unwrap();
        assert!(hardest.contains("White on white") && hardest.contains("is 1:1"), "the hardest to read comes first: {said}");
    }

    #[test]
    fn text_nobody_sees_or_whose_background_is_a_picture_isnt_called_a_problem() {
        let mut page = Made::new();
        let white = ("color", "rgb(255, 255, 255)");
        page.paragraph(1, 0.0, "Hidden", &[white, ("visibility", "hidden")]);
        page.paragraph(1, 0.0, "Off the page", &[white]);
        page.layout.iter_mut().rev().take(2).for_each(|drawn| drawn.place = [-9999.0, 0.0, 100.0, 20.0]);
        let only_read = page.element(Some(1), "SPAN", &[], [0.0, 0.0, 1.0, 1.0], &[("overflow-x", "hidden")]);
        page.paragraph(only_read, 0.0, "For screen readers", &[white]);
        let disabled = page.element(Some(1), "BUTTON", &[("disabled", "")], [0.0, 0.0, 100.0, 20.0], &[white]);
        page.text(disabled, "Not yet");
        let hero = page.element(Some(1), "DIV", &[], [0.0, 100.0, 500.0, 100.0], &[("background-image", "linear-gradient(red, blue)")]);
        let over_it = page.paragraph(hero, 100.0, "On a gradient", &[white]);
        // A card on the picture has a colour of its own again.
        let card = page.element(Some(hero), "DIV", &[], [0.0, 150.0, 200.0, 40.0], &[("background-color", "rgb(0, 0, 0)")]);
        page.paragraph(card, 150.0, "On a card", &[white]);

        let said = page.report();
        assert!(said.contains("no problems found"), "{said}");
        assert!(said.ends_with(&format!("only a screenshot shows: e{}", over_it + 100)), "{said}");
    }

    #[test]
    fn a_page_full_of_problems_still_gets_a_short_report() {
        let mut page = Made::new();
        for index in 0..500 {
            let node = page.element(Some(1), "BUTTON", &[("class", &"long-class-name".repeat(3))], [0.0, 0.0, 20.0, 20.0], &[]);
            page.tree_node("button", "", node, json!([]), json!([]));
            page.paragraph(1, 30.0, &"word ".repeat(50), &[("color", &format!("rgb({0}, {0}, {0})", 150 + index % 100))]);
        }
        let said = page.report();
        assert!(said.contains("… and 492 more"), "{said}");
        assert!(said.len() < 4000, "{} characters", said.len());
    }

    #[test]
    fn what_chrome_leaves_out_is_no_reason_to_fail() {
        for snapshot in [
            json!(null),
            json!({}),
            json!({ "strings": [], "documents": [] }),
            json!({ "strings": ["P"], "documents": [{ "nodes": { "nodeName": [0, 7] }, "layout": { "nodeIndex": [1, 0] } }] }),
        ] {
            assert!(!report(&[], &snapshot, &HashMap::new()).is_empty());
            assert!(unknown_colors(&snapshot).is_empty());
        }
    }
}

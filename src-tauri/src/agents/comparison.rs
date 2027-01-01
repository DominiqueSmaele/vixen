//! Before and after pictures: screenshots an agent takes of a page before and after it changes
//! how that page looks, which the user compares with a slider. What a picture shows is said in
//! the tool's answer and read back from there, since not every coding CLI reports what a tool
//! was called with.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::stream::Entry;
use crate::browser::size::Size;

/// The longest page name kept; the view shows it on one line.
const MAX_NAME_CHARS: usize = 80;

/// Which of a page's two pictures a screenshot is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Before,
    After,
}

impl Side {
    const fn word(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

/// What a screenshot kept for comparing shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct Compared {
    pub side: Side,
    /// The agent's name for the page, the same on both pictures.
    pub page: String,
    /// The size the page was shown at, such as `phone 390×844`: only pictures of one size are
    /// compared. None in conversations from before there was another size than the desktop's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size: Option<String>,
}

impl Compared {
    /// What a `browser_screenshot` call asks to keep its picture as; None for one the agent
    /// takes only to look at.
    pub fn asked(input: &Value) -> Result<Option<Self>, String> {
        // On one line, as the answer that names it is read back line by line.
        let name = |side: Side| {
            let name = input[side.word()].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
            name.chars().take(MAX_NAME_CHARS).collect::<String>().trim_end().to_string()
        };
        match (name(Side::Before), name(Side::After)) {
            (before, after) if before.is_empty() && after.is_empty() => Ok(None),
            (page, after) if after.is_empty() => Ok(Some(Self { side: Side::Before, page, size: None })),
            (before, page) if before.is_empty() => Ok(Some(Self { side: Side::After, page, size: None })),
            _ => Err("A picture is either the before or the after. Give only one of them.".into()),
        }
    }

    /// The same, of a page shown at `size`.
    pub fn at(self, size: Size) -> Self {
        Self { size: Some(size.to_string()), ..self }
    }

    /// The size the page was shown at, also for a picture from before sizes were kept.
    fn shown_at(&self) -> String {
        self.size.clone().unwrap_or_else(|| Size::default().to_string())
    }

    /// The line of the tool's answer that says what the picture was kept as.
    pub fn note(&self) -> String {
        let size = self.size.as_ref().map(|size| format!(", {size}")).unwrap_or_default();
        format!("Kept as the {} picture of “{}”{size}.", self.side.word(), self.page)
    }

    /// What `note` says, read back from a tool's answer.
    pub fn in_answer(output: &str) -> Option<Self> {
        let line = output.lines().nth(1)?;
        [Side::Before, Side::After].into_iter().find_map(|side| {
            let kept = line.strip_prefix(&format!("Kept as the {} picture of “", side.word()))?.strip_suffix('.')?;
            // The last quote closes the name, which may hold quotes of its own.
            let (page, rest) = kept.rsplit_once('”')?;
            let size = if rest.is_empty() { None } else { Some(rest.strip_prefix(", ")?.to_string()) };
            Some(Self { side, page: page.to_string(), size })
        })
    }

    /// For an after picture without a before of the same name and size, what to tell the agent: it
    /// may have called the page something else, or show it at another size.
    pub fn unmatched(&self, entries: &[Entry]) -> Option<String> {
        if self.side == Side::Before {
            return None;
        }
        let earlier = || {
            entries.iter().filter_map(|entry| match entry {
                Entry::Tool { compared: Some(before), .. } if before.side == Side::Before => Some(before),
                _ => None,
            })
        };
        let mut sizes: Vec<String> = Vec::new();
        for before in earlier().filter(|before| before.page.to_lowercase() == self.page.to_lowercase()) {
            let size = before.shown_at();
            if size == self.shown_at() {
                return None;
            }
            if !sizes.contains(&size) {
                sizes.push(size);
            }
        }
        if !sizes.is_empty() {
            return Some(format!(
                "The before picture of “{}” is {}, and this one is {}, so the user can't compare them. Pick the same size with browser_size, then take this one again.",
                self.page,
                sizes.join(" and "),
                self.shown_at()
            ));
        }
        let mut names: Vec<&str> = Vec::new();
        for before in earlier() {
            if !names.contains(&before.page.as_str()) {
                names.push(&before.page);
            }
        }
        let alone = format!("There is no before picture of “{}”, so the user sees this one alone.", self.page);
        if names.is_empty() {
            return Some(alone);
        }
        let names: Vec<String> = names.iter().map(|name| format!("“{name}”")).collect();
        Some(format!("{alone} Before pictures so far: {}. If this is one of those pages, take it again with that name.", names.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::size::Device;
    use serde_json::json;

    fn picture(side: Side, page: &str) -> Compared {
        Compared { side, page: page.into(), size: None }
    }

    fn on_a_phone(side: Side, page: &str) -> Compared {
        picture(side, page).at(Size::of(Device::Phone))
    }

    fn before(page: &str) -> Entry {
        kept(picture(Side::Before, page))
    }

    fn kept(compared: Compared) -> Entry {
        Entry::Tool {
            id: "t".into(),
            name: "browser_screenshot".into(),
            summary: String::new(),
            input: json!({}),
            output: None,
            is_error: false,
            image: Some("/shot.jpg".into()),
            compared: Some(compared),
        }
    }

    #[test]
    fn a_picture_is_the_before_or_the_after_of_a_named_page() {
        assert_eq!(Compared::asked(&json!({})), Ok(None));
        assert_eq!(Compared::asked(&json!({"before": "  "})), Ok(None));
        assert_eq!(Compared::asked(&json!({"before": "Checkout"})), Ok(Some(picture(Side::Before, "Checkout"))));
        assert_eq!(Compared::asked(&json!({"after": " Checkout,\n dark ", "before": ""})), Ok(Some(picture(Side::After, "Checkout, dark"))));
        assert!(Compared::asked(&json!({"before": "Checkout", "after": "Checkout"})).unwrap_err().contains("only one"));
        let long = Compared::asked(&json!({"before": "é".repeat(200)})).unwrap().unwrap();
        assert_eq!(long.page.chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn what_a_picture_shows_is_read_back_from_the_tools_answer() {
        for kept in [picture(Side::Before, "Checkout"), picture(Side::After, "The “Pay” page."), on_a_phone(Side::Before, "Checkout"), on_a_phone(Side::After, "“Pay”, phone 1×1")]
        {
            assert_eq!(Compared::in_answer(&format!("Screenshot saved as /a.jpg\n{}\nThe picture follows.", kept.note())), Some(kept));
        }
        assert_eq!(Compared::in_answer("Screenshot saved as /a.jpg\nThe picture follows."), None);
        assert_eq!(Compared::in_answer(""), None);
    }

    #[test]
    fn an_after_picture_under_another_name_says_which_before_pictures_there_are() {
        let entries = [before("Checkout"), before("Cart"), before("Cart")];
        assert_eq!(picture(Side::After, "checkout").unmatched(&entries), None);
        assert_eq!(picture(Side::Before, "Anything").unmatched(&entries), None);
        let note = picture(Side::After, "Checkout page").unmatched(&entries).unwrap();
        assert!(note.contains("“Checkout”, “Cart”. If"), "{note}");
        let alone = picture(Side::After, "New page").unmatched(&[]).unwrap();
        assert!(alone.ends_with("sees this one alone."), "{alone}");
    }

    #[test]
    fn an_after_picture_at_another_size_says_which_size_to_take_it_at() {
        let entries = [before("Checkout"), kept(on_a_phone(Side::Before, "Cart"))];
        let note = on_a_phone(Side::After, "checkout").unmatched(&entries).unwrap();
        assert!(note.starts_with("The before picture of “checkout” is desktop 1280×800, and this one is phone 390×844") && note.contains("browser_size"), "{note}");
        assert_eq!(on_a_phone(Side::After, "Cart").unmatched(&entries), None);
        // One kept before Vixen had sizes was the desktop's.
        assert_eq!(picture(Side::After, "Checkout").at(Size::default()).unmatched(&entries), None);
        // The same page may be compared at both.
        let both = [before("Cart"), kept(on_a_phone(Side::Before, "Cart"))];
        assert_eq!(on_a_phone(Side::After, "Cart").unmatched(&both), None);
    }

    #[test]
    fn a_picture_kept_before_there_were_sizes_still_loads() {
        let saved: Compared = serde_json::from_str(r#"{"side": "before", "page": "Checkout"}"#).unwrap();
        assert_eq!(saved, picture(Side::Before, "Checkout"));
        assert_eq!(serde_json::to_string(&saved).unwrap(), r#"{"side":"before","page":"Checkout"}"#);
    }
}

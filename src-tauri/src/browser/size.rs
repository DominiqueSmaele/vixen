//! The sizes a tab shows pages at: a desktop window, a tablet or a phone. The last two aren't
//! only smaller. They lay pages out as a mobile browser does, have a touch screen without a
//! pointer and more pixels per point, and tell sites they're Chrome on Android.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt;

/// The smallest and largest side a page is laid out for.
pub const SIDES: (u32, u32) = (200, 4000);
/// How many fingers a touch screen feels at once.
pub(super) const FINGERS: u32 = 5;

/// What kind of screen a page shows on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum Device {
    #[default]
    Desktop,
    Tablet,
    Phone,
}

impl Device {
    const ALL: [Self; 3] = [Self::Desktop, Self::Tablet, Self::Phone];

    const fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Tablet => "tablet",
            Self::Phone => "phone",
        }
    }

    /// Whether it's used with fingers: no pointer to hover with, and a mobile browser.
    pub const fn touch(self) -> bool {
        !matches!(self, Self::Desktop)
    }

    /// Pixels per point of its screen.
    pub const fn density(self) -> u32 {
        match self {
            Self::Desktop => 1,
            Self::Tablet => 2,
            Self::Phone => 3,
        }
    }

    /// Pixels per point of a screenshot: a phone's is small enough to be sharper. The whole
    /// page is taken at one, or a long one would be taller than models accept.
    pub const fn picture_density(self, full_page: bool) -> u32 {
        if matches!(self, Self::Phone) && !full_page { 2 } else { 1 }
    }

    /// What `Network.setUserAgentOverride` takes to say what browser this is. `desktop` is
    /// Chrome's own user agent, whose version the mobile ones share.
    pub fn user_agent(self, desktop: &str) -> Value {
        if !self.touch() {
            return json!({ "userAgent": desktop });
        }
        let version = desktop.split("Chrome/").nth(1).and_then(|rest| rest.split(['.', ' ']).next()).filter(|version| !version.is_empty()).unwrap_or("150");
        let (phone, mobile) = if self == Self::Phone { (true, " Mobile") } else { (false, "") };
        json!({
            "userAgent": format!("Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{version}.0.0.0{mobile} Safari/537.36"),
            "platform": "Linux armv81",
            "userAgentMetadata": {
                "brands": [{ "brand": "Chromium", "version": version }, { "brand": "Google Chrome", "version": version }],
                "platform": "Android",
                "platformVersion": "10",
                "architecture": "",
                "model": "",
                "mobile": phone,
            },
        })
    }
}

/// The size of a tab: what it shows pages on, and the window's sides in the page's points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub device: Device,
    pub width: u32,
    pub height: u32,
}

impl Default for Size {
    /// A laptop's window, which every tab starts with.
    fn default() -> Self {
        Self::of(Device::Desktop)
    }
}

/// As an agent and the user read it: `phone 390×844`.
impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}×{}", self.device.name(), self.width, self.height)
    }
}

impl Size {
    /// The usual size of a device. The browser pane offers the same widths (`WIDTHS` in
    /// `ui/browser-pane-logic.ts`).
    pub const fn of(device: Device) -> Self {
        let (width, height) = match device {
            Device::Desktop => (1280, 800),
            Device::Tablet => (820, 1180),
            Device::Phone => (390, 844),
        };
        Self { device, width, height }
    }

    /// The size a `browser_size` call asks for: a device's, with a side of its own when given.
    pub fn asked(input: &Value) -> Result<Self, String> {
        let name = input["size"].as_str().unwrap_or_default().trim().to_ascii_lowercase();
        let device = Device::ALL.into_iter().find(|device| device.name() == name).ok_or("size is required: desktop, tablet or phone. Add width and height for other measures.")?;
        let side = |key: &str, usual: u32| match &input[key] {
            Value::Null => Ok(usual),
            given => given
                .as_u64()
                .and_then(|side| u32::try_from(side).ok())
                .filter(|side| (SIDES.0..=SIDES.1).contains(side))
                .ok_or_else(|| format!("{key} must be a whole number from {} to {}.", SIDES.0, SIDES.1)),
        };
        let usual = Self::of(device);
        Ok(Self { device, width: side("width", usual.width)?, height: side("height", usual.height)? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_a_devices_own_unless_a_side_is_given() {
        let asked = |input: Value| Size::asked(&input).map(|size| size.to_string());
        assert_eq!(asked(json!({"size": "phone"})).unwrap(), "phone 390×844");
        assert_eq!(asked(json!({"size": "Tablet"})).unwrap(), "tablet 820×1180");
        assert_eq!(asked(json!({"size": "desktop"})).unwrap(), Size::default().to_string());
        assert_eq!(asked(json!({"size": "phone", "width": 320})).unwrap(), "phone 320×844");
        assert_eq!(asked(json!({"size": "desktop", "width": 1920, "height": 1080})).unwrap(), "desktop 1920×1080");
        for side in [json!(199), json!(4001), json!(-5), json!(390.5), json!("390"), json!(u64::MAX)] {
            let error = asked(json!({"size": "phone", "width": side})).unwrap_err();
            assert_eq!(error, "width must be a whole number from 200 to 4000.");
        }
        assert!(asked(json!({"width": 390, "height": 844})).unwrap_err().contains("desktop, tablet or phone"));
        assert!(asked(json!({"size": "watch"})).is_err());
    }

    #[test]
    fn a_phone_and_a_tablet_pass_for_chrome_on_android_and_only_the_phone_says_mobile() {
        let chrome = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.8154.107 Safari/537.36";
        assert_eq!(Device::Desktop.user_agent(chrome), json!({ "userAgent": chrome }));
        let (phone, tablet) = (Device::Phone.user_agent(chrome), Device::Tablet.user_agent(chrome));
        assert!(phone["userAgent"].as_str().unwrap().contains("Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Mobile Safari"));
        assert!(tablet["userAgent"].as_str().unwrap().contains("Chrome/159.0.0.0 Safari"));
        assert_eq!((&phone["userAgentMetadata"]["mobile"], &tablet["userAgentMetadata"]["mobile"]), (&json!(true), &json!(false)));
    }
}

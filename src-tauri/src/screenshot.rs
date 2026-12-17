//! Take Screenshot, from Vixen's right-click menu: macOS's own area picker over the whole
//! screen, Vixen's window or anything else, copied to the clipboard for pasting anywhere.

use tokio::process::Command;

const SCREENCAPTURE: &str = "/usr/sbin/screencapture";

/// Pick an area by dragging (Space picks a window instead), put it on the clipboard, and
/// make no shutter sound.
const ARGUMENTS: [&str; 3] = ["-i", "-c", "-x"];

/// Asks the clipboard how often it changed: screencapture says nothing when the user presses
/// Escape, but a picture taken changes the clipboard.
const CHANGE_COUNT: &str = "ObjC.import('AppKit'); $.NSPasteboard.generalPasteboard.changeCount";

/// Let the user drag out an area of the screen and copy it. True if they took one, false if
/// they pressed Escape.
pub async fn take() -> Result<bool, String> {
    let before = change_count().await;
    let status =
        Command::new(SCREENCAPTURE).args(ARGUMENTS).process_group(0).kill_on_drop(true).status().await.map_err(|e| format!("Vixen couldn't start macOS's screenshot tool: {e}"))?;
    if !status.success() {
        return Ok(false);
    }
    Ok(match (before, change_count().await) {
        (Some(before), Some(after)) => after != before,
        // Without the count, trust the tool.
        _ => true,
    })
}

async fn change_count() -> Option<u64> {
    let output = Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e", CHANGE_COUNT]).process_group(0).kill_on_drop(true).output().await.ok()?;
    parse_count(&String::from_utf8_lossy(&output.stdout))
}

fn parse_count(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_copies_an_area_the_user_drags_out_without_a_sound() {
        assert_eq!(ARGUMENTS, ["-i", "-c", "-x"]);
        assert!(std::path::Path::new(SCREENCAPTURE).exists(), "macOS's screenshot tool is where Vixen looks for it");
    }

    #[test]
    fn the_clipboards_change_count_is_read_from_what_osascript_prints() {
        assert_eq!(parse_count("42\n"), Some(42));
        assert_eq!(parse_count("execution error"), None);
    }

    #[tokio::test]
    async fn the_clipboards_change_count_can_be_read() {
        // Reading it changes nothing; it's what tells a screenshot taken from Escape pressed.
        let first = change_count().await.expect("osascript answers with a number");
        assert!(change_count().await.unwrap() >= first);
    }
}

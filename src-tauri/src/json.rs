//! JSON written by JavaScript, which can hold half an emoji: a text cut in the middle of one is
//! written as an escape such as `\ud83d` on its own. Rust's strings can't hold that, so reading it
//! fails as a whole.

use serde::de::DeserializeOwned;

/// Read `bytes`, with a replacement character in place of each half emoji.
pub fn read<T: DeserializeOwned>(bytes: &[u8]) -> serde_json::Result<T> {
    serde_json::from_slice(bytes).or_else(|error| match without_halves(bytes) {
        Some(repaired) => serde_json::from_slice(&repaired),
        None => Err(error),
    })
}

/// `bytes` with every escaped surrogate that isn't in a pair replaced; None when there's none.
fn without_halves(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut replaced = false;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let length = match escaped_unit(&bytes[at..]) {
            Some(0xD800..=0xDBFF) if matches!(escaped_unit(&bytes[at + 6..]), Some(0xDC00..=0xDFFF)) => 12,
            Some(0xD800..=0xDFFF) => {
                out.extend_from_slice(b"\\ufffd");
                replaced = true;
                at += 6;
                continue;
            }
            Some(_) => 6,
            // An escaped backslash, say: what follows it is no escape.
            None if byte == b'\\' => 2,
            None => 1,
        };
        let end = (at + length).min(bytes.len());
        out.extend_from_slice(&bytes[at..end]);
        at = end;
    }
    replaced.then_some(out)
}

/// The number of a `\uXXXX` that `bytes` starts with.
fn escaped_unit(bytes: &[u8]) -> Option<u16> {
    let digits = bytes.strip_prefix(b"\\u")?.get(..4)?;
    u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn half_an_emoji_becomes_a_replacement_character_and_the_rest_stays() {
        let read = |text: &str| read::<Value>(text.as_bytes()).unwrap();
        assert_eq!(read(r#"{"id":1,"cut":"x\u00e9 \ud83d…"}"#), json!({ "id": 1, "cut": "xé \u{fffd}…" }));
        assert_eq!(read(r#"["\ude00","\ud83d\ude00","\ud83d\u0041","\ud83d"]"#), json!(["\u{fffd}", "😀", "\u{fffd}A", "\u{fffd}"]));
        assert_eq!(read(r#"["\\ud83d","\ud83d"]"#), json!(["\\ud83d", "\u{fffd}"]), "an escaped backslash starts no escape");
        assert!(super::read::<Value>(b"{\"a\":").is_err());
        assert!(super::read::<Value>(b"[\"\\ud8").is_err(), "cut off in the middle");
    }
}

//! What a command prints, read as it comes: bytes turned into text across reads, so a
//! character split between two reads stays whole, and only the start and end of long output
//! kept, so a command that prints without end can't fill Vixen's memory.

use std::collections::VecDeque;

/// Turns UTF-8 that arrives in pieces into text, holding back a character whose last bytes
/// haven't arrived yet.
#[derive(Default)]
pub struct Decoder {
    pending: Vec<u8>,
}

impl Decoder {
    /// The text of what came before and `bytes`, up to the last whole character. Bytes that
    /// aren't UTF-8 at all become �.
    pub fn text(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut text = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(whole) => {
                    text.push_str(whole);
                    self.pending.clear();
                    return text;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    text.push_str(&String::from_utf8_lossy(&self.pending[..valid]));
                    match error.error_len() {
                        // A character cut off at the end: the rest comes with the next read.
                        None => {
                            self.pending.drain(..valid);
                            return text;
                        }
                        Some(bad) => {
                            text.push(char::REPLACEMENT_CHARACTER);
                            self.pending.drain(..valid + bad);
                        }
                    }
                }
            }
        }
    }

    /// What's left once the output ended: a character that never got its last bytes.
    pub fn finish(&mut self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned()
    }
}

/// The start and end of text that may be long, with how many characters between them were
/// left out.
pub struct Kept {
    /// How many characters are kept at the start, and as many at the end.
    each: usize,
    head: String,
    head_chars: usize,
    tail: VecDeque<char>,
    /// Characters left out between `head` and `tail`.
    left_out: usize,
}

impl Kept {
    /// Keeps up to `each` characters of the start and `each` of the end.
    pub fn new(each: usize) -> Self {
        Self { each, head: String::new(), head_chars: 0, tail: VecDeque::new(), left_out: 0 }
    }

    pub fn push(&mut self, text: &str) {
        for c in text.chars() {
            if self.head_chars < self.each {
                self.head.push(c);
                self.head_chars += 1;
                continue;
            }
            self.tail.push_back(c);
            if self.tail.len() > self.each {
                self.tail.pop_front();
                self.left_out += 1;
            }
        }
    }

    /// Add what `other` kept after this, as if its whole text had been pushed. Both keep as
    /// much; then whatever `other` left out lies between this one's start and its new end.
    pub fn append(&mut self, other: &Kept) {
        self.push(&other.head);
        if other.left_out > 0 {
            self.left_out += other.left_out + self.tail.len();
            self.tail.clear();
        }
        self.push(&other.tail.iter().collect::<String>());
    }

    /// The last character, if any.
    pub fn last(&self) -> Option<char> {
        self.tail.back().copied().or_else(|| self.head.chars().next_back())
    }

    /// The text, with a line saying how much was cut from the middle, if anything was.
    pub fn text(&self) -> String {
        let tail: String = self.tail.iter().collect();
        if self.left_out == 0 { format!("{}{tail}", self.head) } else { format!("{}\n… {} characters cut …\n{tail}", self.head, self.left_out) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_split_between_two_reads_stays_whole() {
        let bytes = "héllo 日本".as_bytes();
        let mut decoder = Decoder::default();
        let mut text = String::new();
        for piece in bytes.chunks(1) {
            text.push_str(&decoder.text(piece));
        }
        text.push_str(&decoder.finish());
        assert_eq!(text, "héllo 日本");

        let mut broken = Decoder::default();
        assert_eq!(broken.text(b"a\xffb\xe6\x97"), "a\u{fffd}b", "bytes that aren't text show as such, and a cut-off character waits");
        assert_eq!(broken.finish(), "\u{fffd}", "one that never got its last byte shows at the end");
    }

    #[test]
    fn long_text_keeps_its_start_and_end_and_counts_what_was_left_out() {
        let mut kept = Kept::new(3);
        kept.push("abcdé");
        assert_eq!(kept.text(), "abcdé", "short enough to keep whole");
        kept.push("fghij");
        assert_eq!(kept.text(), "abc\n… 4 characters cut …\nhij");
        assert_eq!(kept.last(), Some('j'));
    }

    #[test]
    fn appending_keeps_what_pushing_the_whole_text_would() {
        let texts = ["", "ab", "abcdefghij", "日本語のテキスト"];
        for first in texts {
            for second in texts {
                let (mut one, mut other, mut whole) = (Kept::new(3), Kept::new(3), Kept::new(3));
                one.push(first);
                other.push(second);
                one.append(&other);
                whole.push(&format!("{first}{second}"));
                assert_eq!(one.text(), whole.text(), "{first:?} then {second:?}");
            }
        }
    }
}

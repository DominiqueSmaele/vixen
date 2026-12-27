//! Reading what a program prints, a line at a time.

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

/// Hand each line `stream` prints to `heard`, until it ends or `heard` answers false. Reads bytes,
/// not text: one line that isn't UTF-8 mustn't end the log, nor close the pipe on the program.
pub async fn each_line(stream: impl AsyncRead + Unpin, mut heard: impl FnMut(String) -> bool) {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    while matches!(reader.read_until(b'\n', &mut line).await, Ok(read) if read > 0) {
        if !heard(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']).to_string()) {
            return;
        }
        line.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_line_that_isnt_utf8_is_shown_and_the_ones_after_it_too() {
        let mut lines = Vec::new();
        each_line(&b"one\r\nna\xefve\n\nlast"[..], |line| {
            lines.push(line);
            true
        })
        .await;
        assert_eq!(lines, ["one", "na\u{fffd}ve", "", "last"]);
    }
}

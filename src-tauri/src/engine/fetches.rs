//! Whether the curl and wget commands on a command line only reach this machine, such as the
//! app's dev server: auto mode runs those without asking. Every argument has to be understood:
//! an option this doesn't know may name another address, so it counts as one.

use super::tools::WRITES_TO;

/// curl's options of one letter that take no value.
const CURL_FLAGS: &str = "sSfiILkvNgGjJORB#012346a";
/// curl's options of one letter whose next word is their value, and never where it connects to.
const CURL_VALUES: &str = "XdHowAbcFumeTrDEyYzC";
const CURL_LONG_FLAGS: &[&str] = &[
    "silent",
    "show-error",
    "fail",
    "fail-with-body",
    "include",
    "head",
    "location",
    "insecure",
    "verbose",
    "no-buffer",
    "globoff",
    "get",
    "compressed",
    "remote-name",
    "http1.1",
    "http2",
    "ipv4",
    "ipv6",
    "no-progress-meter",
    "create-dirs",
    "retry-connrefused",
    "retry-all-errors",
];
const CURL_LONG_VALUES: &[&str] = &[
    "request",
    "data",
    "data-raw",
    "data-binary",
    "data-urlencode",
    "json",
    "header",
    "output",
    "write-out",
    "user-agent",
    "cookie",
    "cookie-jar",
    "form",
    "form-string",
    "user",
    "max-time",
    "connect-timeout",
    "retry",
    "retry-delay",
    "retry-max-time",
    "referer",
    "upload-file",
    "range",
    "dump-header",
    "max-redirs",
];
const WGET_FLAGS: &str = "qScvdNrkp";
const WGET_VALUES: &str = "OTtPU";
const WGET_LONG_FLAGS: &[&str] = &["quiet", "spider", "server-response", "no-verbose", "no-check-certificate", "content-on-error", "no-clobber", "recursive"];
const WGET_LONG_VALUES: &[&str] =
    &["output-document", "timeout", "tries", "post-data", "post-file", "header", "method", "body-data", "body-file", "user-agent", "directory-prefix"];

/// Whether every curl and wget in `parts`, a line's simple commands, only reaches this machine.
pub(super) fn only_local(parts: &[Vec<String>]) -> bool {
    parts.iter().all(|words| {
        let Some(at) = words.iter().position(|word| is_fetcher(word)) else { return true };
        // xargs adds arguments that aren't on the line, and a proxy takes every request.
        let (before, args) = (&words[..at], &words[at + 1..]);
        let elsewhere = before.iter().any(|word| word.ends_with("xargs") || word.to_lowercase().contains("proxy"));
        !elsewhere && reaches_only_local(words[at].ends_with("curl"), args)
    }) && !parts.iter().flatten().any(|word| word.to_lowercase().contains("_proxy="))
}

/// Whether a word runs curl or wget, wherever it's installed.
pub(super) fn is_fetcher(word: &str) -> bool {
    matches!(word.rsplit('/').next().unwrap_or(word), "curl" | "wget")
}

fn reaches_only_local(curl: bool, args: &[String]) -> bool {
    let (flags, values, long_flags, long_values) =
        if curl { (CURL_FLAGS, CURL_VALUES, CURL_LONG_FLAGS, CURL_LONG_VALUES) } else { (WGET_FLAGS, WGET_VALUES, WGET_LONG_FLAGS, WGET_LONG_VALUES) };
    let mut addresses = 0;
    let mut args = args.iter();
    while let Some(word) = args.next() {
        if word == WRITES_TO {
            args.next();
        } else if let Some(long) = word.strip_prefix("--") {
            let (name, value) = long.split_once('=').map_or((long, None), |(name, value)| (name, Some(value)));
            if long_values.contains(&name) {
                if value.is_none() {
                    args.next();
                }
            } else if !long_flags.contains(&name) {
                return false;
            }
        } else if let Some(letters) = word.strip_prefix('-').filter(|letters| !letters.is_empty()) {
            // wget's own pairs of letters, such as -nv, which only say what it prints and saves.
            if !curl && letters.len() == 2 && letters.strip_prefix('n').is_some_and(|what| "vcdH".contains(what)) {
                continue;
            }
            for (at, letter) in letters.char_indices() {
                if values.contains(letter) {
                    // The rest of the word is its value, or else the next word is.
                    if at + letter.len_utf8() == letters.len() {
                        args.next();
                    }
                    break;
                }
                if !flags.contains(letter) {
                    return false;
                }
            }
        } else if is_local(word) {
            addresses += 1;
        } else {
            return false;
        }
    }
    addresses > 0
}

/// Whether an address is this machine's own, such as localhost:8000 or <https://shop.test/up>.
fn is_local(address: &str) -> bool {
    let address = address.to_lowercase();
    let rest = match address.split_once("://") {
        Some(("http" | "https", rest)) => rest,
        Some(_) => return false,
        None => address.as_str(),
    };
    // Some programs read a backslash as a slash, which ends the host, and others don't.
    if rest.contains('\\') {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = if host.starts_with('[') { host.split_inclusive(']').next().unwrap_or(host) } else { host.split(':').next().unwrap_or(host) };
    let name = |host: &str| !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]") || host.rsplit_once('.').is_some_and(|(before, top)| name(before) && matches!(top, "localhost" | "test"))
}

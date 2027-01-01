//! Runtime context: what each task's app did on each request, so its agent can see the
//! queries, log lines, queued jobs, dumps and outgoing HTTP calls behind a page. While the
//! setting is on, a task's dev server gets a reporter for each runtime (PHP, Node, Python and
//! Ruby, in `reporters/`), each loaded through that runtime's own environment variables, and
//! a token; the reporter posts one report per request to the hub's `/runtime` endpoint on
//! 127.0.0.1, and the hub keeps it here under the task it belongs to. Agents read only their own
//! task's reports, through `request_list` and `request_read`; the user sees every task's in the
//! Requests view. Reports live in memory only, a bounded number per task.
//!
//! Any stack can report the same way: POST a JSON report (see `Report`) to
//! `VIXEN_RUNTIME_URL` with `Authorization: Bearer $VIXEN_RUNTIME_TOKEN`.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub mod findings;

use findings::{Findings, Repeated};

/// The reporter PHP loads before each script.
const PHP_REPORTER: &str = include_str!("reporters/reporter.php");
/// The reporter Node loads into each process.
const NODE_REPORTER: &str = include_str!("reporters/reporter.cjs");
/// The reporter Python loads at start, as its `sitecustomize`.
const PYTHON_REPORTER: &str = include_str!("reporters/sitecustomize.py");
/// The reporter Ruby loads at start.
const RUBY_REPORTER: &str = include_str!("reporters/vixen_runtime.rb");
/// How many reports each task's app keeps; older ones are dropped.
pub const MAX_REPORTS: usize = 100;
/// At most this many queries, log lines, jobs, dumps or HTTP calls of each kind per report.
const MAX_ITEMS: usize = 200;
/// Longer text in a report is cut to this many characters.
const MAX_TEXT: usize = 4000;
/// What one report may hold in text, all its entries together; entries past it are left out.
const MAX_REPORT_TEXT: usize = 256 * 1024;
/// The variables a task's dev server gets: where to report and the token to report with.
pub const URL_KEY: &str = "VIXEN_RUNTIME_URL";
pub const TOKEN_KEY: &str = "VIXEN_RUNTIME_TOKEN";

/// What an app did while answering one request, or while running one job.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    /// Given by Vixen when the report comes in.
    pub id: String,
    pub received_at: String,
    /// `request`, or `job` for one a queue worker ran.
    pub kind: String,
    pub method: String,
    /// The path and query the app was asked for, or the job's name.
    pub url: String,
    pub status: Option<u16>,
    pub duration_ms: Option<f64>,
    /// The route that answered, such as `/orders/{order} (orders.show)`.
    pub route: String,
    pub queries: Vec<Query>,
    pub logs: Vec<LogLine>,
    pub jobs: Vec<Job>,
    pub dumps: Vec<Dump>,
    pub http: Vec<HttpCall>,
    /// Entries the reporter or Vixen left out to keep the report small.
    pub left_out: usize,
    /// What stands out in its queries. Vixen works it out; a reporter can't send it.
    #[serde(skip)]
    pub findings: Findings,
}

impl Report {
    /// Whether something in the request went wrong.
    pub fn failed(&self) -> bool {
        self.status.is_some_and(|status| status >= 400)
            || self.logs.iter().any(|log| matches!(log.level.to_ascii_lowercase().as_str(), "error" | "critical" | "fatal" | "alert" | "emergency"))
            || self.jobs.iter().any(|job| job.status == "failed")
            || self.http.iter().any(|call| !call.error.is_empty() || call.status.is_some_and(|status| status >= 500))
    }

    /// What the Requests view lists of it, as one of task `agent_id`'s.
    fn summary(&self, agent_id: &str) -> RequestSummary {
        RequestSummary {
            id: self.id.clone(),
            agent_id: agent_id.to_string(),
            received_at: self.received_at.clone(),
            kind: self.kind.clone(),
            method: self.method.clone(),
            url: self.url.clone(),
            status: self.status,
            duration_ms: self.duration_ms,
            failed: self.failed(),
            queries: self.queries.len(),
            most_repeated: self.findings.repeated.first().map_or(0, |group| group.queries.len()),
            slow_queries: self.findings.slow.len(),
        }
    }
}

/// What the Requests view lists of one request or job.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RequestSummary {
    pub id: String,
    /// The task whose app it was.
    pub agent_id: String,
    pub received_at: String,
    /// `request`, or `job` for one a queue worker ran.
    pub kind: String,
    pub method: String,
    /// The path and query, or the job's name.
    pub url: String,
    pub status: Option<u16>,
    pub duration_ms: Option<f64>,
    /// Whether its answer, a log line, a job or an HTTP call says something went wrong.
    pub failed: bool,
    pub queries: usize,
    /// How many times its most repeated query ran; 0 when none repeats.
    pub most_repeated: usize,
    pub slow_queries: usize,
}

/// One request or job in full, for the Requests view.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RequestDetail {
    pub summary: RequestSummary,
    /// The route that answered, such as `/orders/{order} (orders.show)`.
    pub route: String,
    pub queries: Vec<Query>,
    pub logs: Vec<LogLine>,
    pub jobs: Vec<Job>,
    pub dumps: Vec<Dump>,
    pub http: Vec<HttpCall>,
    /// Entries left out to keep the report small.
    pub left_out: usize,
    pub repeated: Vec<Repeated>,
    /// The slow queries' places in `queries`, counted from 0.
    pub slow: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct Query {
    pub sql: String,
    pub duration_ms: Option<f64>,
    pub connection: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
// The services' logs have a `LogLine` of their own in the UI.
#[ts(rename = "RequestLogLine")]
pub struct LogLine {
    pub level: String,
    pub message: String,
    /// The log call's context, as JSON.
    pub context: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct Job {
    pub name: String,
    pub queue: String,
    pub connection: String,
    /// `queued`, `ran` or `failed`.
    pub status: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct Dump {
    pub text: String,
    /// The file and line that dumped it.
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct HttpCall {
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub duration_ms: Option<f64>,
    pub error: String,
}

/// Why a report wasn't kept.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// No task's app holds the token it came with.
    Stranger,
    /// It isn't a report Vixen can read.
    Unreadable(String),
}

/// The reports of every task's app, and the tokens their reporters send them with.
#[derive(Default)]
pub struct RuntimeContext {
    /// Reporter tokens, each to the task whose app holds it.
    tokens: Mutex<HashMap<String, String>>,
    /// Each task's reports, oldest first. Only locked while `tokens` is held, never the other
    /// way round: a report is kept under its token's lock, so once a token is forgotten
    /// nothing more arrives with it.
    reports: Mutex<HashMap<String, VecDeque<Report>>>,
    next_id: AtomicU64,
    /// Told after reports come or go, never while a lock here is held.
    changed: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl RuntimeContext {
    /// Call `changed` whenever reports come or go. Set once, when the app starts.
    pub fn on_change(&self, changed: impl Fn() + Send + Sync + 'static) {
        let _ = self.changed.set(Box::new(changed));
    }

    fn tell(&self) {
        if let Some(changed) = self.changed.get() {
            changed();
        }
    }

    /// The token task `agent`'s app reports with: the same one for as long as the task exists.
    pub fn token_for(&self, agent: &str) -> String {
        let mut tokens = self.tokens.lock().unwrap();
        if let Some((token, _)) = tokens.iter().find(|(_, owner)| *owner == agent) {
            return token.clone();
        }
        let token = crate::hub::random_token();
        tokens.insert(token.clone(), agent.to_string());
        token
    }

    /// The task whose app holds `token`.
    #[cfg(test)]
    pub fn agent_for(&self, token: &str) -> Option<String> {
        self.tokens.lock().unwrap().get(token).cloned()
    }

    /// Keep a report an app sent with `token`, under the task that holds it, dropping that
    /// task's oldest past `MAX_REPORTS`. Returns its id.
    pub fn take(&self, token: &str, body: &[u8]) -> Result<String, Refused> {
        let mut report: Report = crate::json::read(body).map_err(|e| Refused::Unreadable(format!("The report isn't JSON Vixen can read: {e}")))?;
        trim(&mut report);
        report.received_at = crate::clock::Stamp::now().to_string();
        if report.kind.is_empty() {
            report.kind = "request".into();
        }
        report.findings = findings::find(&report.queries);
        let id = self.keep_report(token, report)?;
        self.tell();
        Ok(id)
    }

    /// Put `report` under the task that holds `token`, and return the id it got.
    fn keep_report(&self, token: &str, mut report: Report) -> Result<String, Refused> {
        let tokens = self.tokens.lock().unwrap();
        let agent = tokens.get(token).ok_or(Refused::Stranger)?;
        report.id = format!("r{}", self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
        let id = report.id.clone();
        let mut reports = self.reports.lock().unwrap();
        let kept = reports.entry(agent.clone()).or_default();
        kept.push_back(report);
        while kept.len() > MAX_REPORTS {
            kept.pop_front();
        }
        Ok(id)
    }

    /// Task `agent`'s reports, newest first.
    pub fn list(&self, agent: &str) -> Vec<Report> {
        self.reports.lock().unwrap().get(agent).map(|kept| kept.iter().rev().cloned().collect()).unwrap_or_default()
    }

    /// One of task `agent`'s reports. Another task's is never found.
    pub fn read(&self, agent: &str, id: &str) -> Option<Report> {
        self.reports.lock().unwrap().get(agent)?.iter().find(|report| report.id == id).cloned()
    }

    /// Every task's requests, newest first, for the user.
    pub fn summaries(&self) -> Vec<RequestSummary> {
        let mut found: Vec<(u64, RequestSummary)> = {
            let reports = self.reports.lock().unwrap();
            reports.iter().flat_map(|(agent, kept)| kept.iter().map(|report| (number_of(&report.id), report.summary(agent)))).collect()
        };
        found.sort_by_key(|(number, _)| std::cmp::Reverse(*number));
        found.into_iter().map(|(_, summary)| summary).collect()
    }

    /// One request in full, whichever task's it is, for the user.
    pub fn detail(&self, id: &str) -> Result<RequestDetail, String> {
        let found = self.reports.lock().unwrap().iter().find_map(|(agent, kept)| kept.iter().find(|report| report.id == id).map(|report| (agent.clone(), report.clone())));
        let (agent, report) = found.ok_or_else(|| format!("This request is gone. Vixen keeps the newest {MAX_REPORTS} of each task."))?;
        let summary = report.summary(&agent);
        let Report { route, queries, logs, jobs, dumps, http, left_out, findings, .. } = report;
        Ok(RequestDetail { summary, route, queries, logs, jobs, dumps, http, left_out, repeated: findings.repeated, slow: findings.slow })
    }

    /// Drop every report. The apps running now go on reporting.
    pub fn clear(&self) {
        self.reports.lock().unwrap().clear();
        self.tell();
    }

    /// The task is gone: its token stops working and its reports go.
    pub fn forget(&self, agent: &str) {
        {
            let mut tokens = self.tokens.lock().unwrap();
            tokens.retain(|_, owner| owner != agent);
            self.reports.lock().unwrap().remove(agent);
        }
        self.tell();
    }

    /// The setting was turned off: nothing gathered is kept, and no token works any more.
    pub fn forget_all(&self) {
        {
            let mut tokens = self.tokens.lock().unwrap();
            tokens.clear();
            self.reports.lock().unwrap().clear();
        }
        self.tell();
    }
}

/// The number in a report's id, which counts up as they come in.
fn number_of(id: &str) -> u64 {
    id.trim_start_matches('r').parse().unwrap_or_default()
}

/// Cut a report down to `MAX_ITEMS` entries of each kind, `MAX_TEXT` characters per text and
/// `MAX_REPORT_TEXT` in all, whatever the reporter sent. What's left out is counted.
fn trim(report: &mut Report) {
    let mut room = MAX_REPORT_TEXT;
    let mut left_out = report.left_out;
    for text in [&mut report.method, &mut report.url, &mut report.route, &mut report.kind] {
        cut(text, &mut room);
    }
    // Errors and dumps say most about what went wrong, so they get room first.
    keep(&mut report.logs, &mut room, &mut left_out, |log| vec![&mut log.level, &mut log.message, &mut log.context]);
    keep(&mut report.dumps, &mut room, &mut left_out, |dump| vec![&mut dump.text, &mut dump.source]);
    keep(&mut report.http, &mut room, &mut left_out, |call| vec![&mut call.method, &mut call.url, &mut call.error]);
    keep(&mut report.jobs, &mut room, &mut left_out, |job| vec![&mut job.name, &mut job.queue, &mut job.connection, &mut job.status, &mut job.error]);
    keep(&mut report.queries, &mut room, &mut left_out, |query| vec![&mut query.sql, &mut query.connection]);
    report.left_out = left_out;
}

/// Keep the entries that fit: at most `MAX_ITEMS`, each text cut to `MAX_TEXT`, while `room` lasts.
fn keep<T>(entries: &mut Vec<T>, room: &mut usize, left_out: &mut usize, texts: impl Fn(&mut T) -> Vec<&mut String>) {
    let before = entries.len();
    let mut kept = 0;
    for entry in entries.iter_mut() {
        if kept == MAX_ITEMS || *room == 0 {
            break;
        }
        for text in texts(entry) {
            cut(text, room);
        }
        kept += 1;
    }
    entries.truncate(kept);
    *left_out += before - kept;
}

/// Cut `text` to `MAX_TEXT` characters and to what's left of `room`, which it uses up.
fn cut(text: &mut String, room: &mut usize) {
    let limit = MAX_TEXT.min(*room);
    if let Some((at, _)) = text.char_indices().nth(limit) {
        text.truncate(at);
        text.push('…');
    }
    *room = room.saturating_sub(text.len());
}

/// Write the reporters for each runtime into `dir`, and return the variables a task's dev server
/// gets so every process of its app loads the one for its language: the reporter's address and
/// token, and each runtime's own way of loading a file first, added to what the app already
/// set. `env` is the environment it starts from.
pub fn reporter_env(dir: &Path, url: &str, token: &str, env: &[(String, String)]) -> Result<Vec<(String, String)>, String> {
    let folder = dir.display().to_string();
    // A colon would split the lists of folders PHP, Python and Ruby read; quotes, `$` and
    // backslashes would break the ini line or `NODE_OPTIONS`.
    if folder.contains([':', '"', '$', '\'', '\\']) {
        return Err(format!("Vixen can't load the reporter from a folder named “{folder}”."));
    }
    let token_ok = token.chars().all(|c| c.is_ascii_alphanumeric());
    let url_ok = url.chars().all(|c| c.is_ascii_alphanumeric() || ":/.-".contains(c));
    if !token_ok || !url_ok {
        return Err("The reporter's address or token has characters Vixen doesn't expect.".into());
    }
    let write = |path: &Path, text: &str| {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
    };
    let (php, node, python, ruby) = (dir.join("php"), dir.join("node"), dir.join("python"), dir.join("ruby"));
    let start = php.join("start.php");
    write(&php.join("reporter.php"), PHP_REPORTER)?;
    write(
        &start,
        &format!(
            "<?php\n// Written by Vixen for this task's app: where its runtime reporter sends to.\ndefine('{URL_KEY}', '{url}');\ndefine('{TOKEN_KEY}', '{token}');\nif (is_file(__DIR__ . '/reporter.php')) {{\n    require_once __DIR__ . '/reporter.php';\n}}\n"
        ),
    )?;
    write(
        &php.join("vixen-runtime.ini"),
        &format!("; Written by Vixen: loads its runtime reporter before each PHP script of this task's app.\nauto_prepend_file=\"{}\"\n", start.display()),
    )?;
    let node_reporter = node.join("vixen-runtime.cjs");
    write(&node_reporter, NODE_REPORTER)?;
    write(&python.join("sitecustomize.py"), PYTHON_REPORTER)?;
    write(&ruby.join("vixen_runtime.rb"), RUBY_REPORTER)?;

    let get = |key: &str| env.iter().find(|(k, _)| k == key).map(|(_, value)| value.trim()).filter(|value| !value.is_empty());
    let mut out = vec![(URL_KEY.to_string(), url.to_string()), (TOKEN_KEY.to_string(), token.to_string())];
    let php = php.display().to_string();
    // PHP: an empty entry stands for PHP's own folder, so the app's other ini files still load.
    out.push(("PHP_INI_SCAN_DIR".into(), format!("{}:{php}", get("PHP_INI_SCAN_DIR").unwrap_or_default())));
    // Herd's PHP reads its own variable instead, one per PHP version, and `artisan serve` passes it on.
    for (key, value) in env {
        if key.starts_with("HERD_PHP_") && key.ends_with("_INI_SCAN_DIR") {
            out.push((key.clone(), format!("{}:{php}", value.trim_end_matches(':'))));
        }
    }
    // Node: quoted, because Vixen's data folder has a space in its name.
    let require = format!("--require \"{}\"", node_reporter.display());
    out.push(("NODE_OPTIONS".into(), get("NODE_OPTIONS").map_or_else(|| require.clone(), |options| format!("{options} {require}"))));
    // Python: first on the path, so its sitecustomize loads; that one loads the app's own after it.
    let python = python.display().to_string();
    out.push(("PYTHONPATH".into(), get("PYTHONPATH").map_or_else(|| python.clone(), |path| format!("{python}:{path}"))));
    // Ruby: RUBYOPT can't quote a folder with a space, so the folder goes on RUBYLIB.
    let ruby = ruby.display().to_string();
    out.push(("RUBYLIB".into(), get("RUBYLIB").map_or_else(|| ruby.clone(), |path| format!("{ruby}:{path}"))));
    out.push(("RUBYOPT".into(), get("RUBYOPT").map_or_else(|| "-rvixen_runtime".to_string(), |options| format!("{options} -rvixen_runtime"))));
    Ok(out)
}

#[cfg(test)]
mod tests;

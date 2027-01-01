//! The runtime context tools: an agent reads what its own task's app did on each request, as
//! its reporter told Vixen (see `crate::runtime_context`). Only that task's reports, never
//! another's. They only look, so they run without asking, and only while the setting is on.

use super::Hub;
use super::team::Def;
use crate::runtime_context::Report;
use crate::runtime_context::findings::SLOW_FROM_MS;
use serde_json::{Value, json};

/// How many requests a list shows unless asked for more.
const LIST_LIMIT: usize = 20;

pub const DEFS: &[Def] = &[
    Def {
        name: "request_list",
        description: "List the newest requests this worktree's app answered, as Vixen recorded them: method, path, status, time taken, and how many queries, log lines, jobs, dumps and HTTP calls each made. A queue worker's jobs are listed too.",
        schema: || {
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Only requests whose path contains this."},
                "errors": {"type": "boolean", "description": "Only requests that failed (status 400 or higher), logged an error, or had a job or HTTP call fail."},
                "limit": {"type": "integer", "description": "At most this many (default 20)."}
            }})
        },
        read_only: true,
    },
    Def {
        name: "request_read",
        description: "Read what one request to this worktree's app did: its database queries (with their values), log lines, queued jobs, dump() output and outgoing HTTP calls. Leave out id for the newest request.",
        schema: || json!({"type": "object", "properties": {"id": {"type": "string", "description": "The request's id from request_list."}}}),
        read_only: true,
    },
];

/// For the agent's system prompt.
pub const INSTRUCTIONS: &str = "\n- request_list and request_read show what each request to this worktree's app did: its queries, log lines, queued jobs, dump() output and outgoing HTTP calls. Read the request after trying a page to see why it failed or what it ran.";

/// Whether agents get these tools: runtime context is on in Settings.
pub fn offered(hub: &Hub) -> bool {
    hub.agents().is_some_and(|agents| agents.runtime_context_on())
}

pub fn is_request_tool(name: &str) -> bool {
    DEFS.iter().any(|def| def.name == name)
}

pub fn specs() -> Vec<crate::engine::tools::Spec> {
    DEFS.iter().map(|def| crate::engine::tools::Spec { name: def.name.into(), description: def.description.into(), schema: (def.schema)() }).collect()
}

pub fn call(hub: &Hub, agent: &str, name: &str, input: &Value) -> Result<String, String> {
    match name {
        "request_list" => Ok(list(hub, agent, input)),
        "request_read" => read(hub, agent, input["id"].as_str().map(str::trim).filter(|id| !id.is_empty())),
        _ => Err(format!("There is no Vixen tool called {name}.")),
    }
}

/// `3 queries` or `1 query`.
fn count(number: usize, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

fn milliseconds(duration: Option<f64>) -> String {
    duration.map(|ms| if ms < 10.0 { format!("{ms:.2} ms") } else { format!("{ms:.0} ms") }).unwrap_or_default()
}

fn time(report: &Report) -> String {
    report.received_at.get(..19).unwrap_or(&report.received_at).replace('T', " ")
}

fn headline(report: &Report) -> String {
    let status = report.status.map(|status| format!(" → {status}")).unwrap_or_default();
    let took = report.duration_ms.map(|ms| format!(" in {}", milliseconds(Some(ms)))).unwrap_or_default();
    let what = if report.kind == "job" { format!("Job {}", report.url) } else { format!("{} {}", report.method, report.url) };
    format!("{what}{status}{took}")
}

fn line(report: &Report) -> String {
    let mut made = vec![count(report.queries.len(), "query", "queries"), count(report.logs.len(), "log line", "log lines")];
    for (number, one, many) in [(report.jobs.len(), "job", "jobs"), (report.dumps.len(), "dump", "dumps"), (report.http.len(), "HTTP call", "HTTP calls")] {
        if number > 0 {
            made.push(count(number, one, many));
        }
    }
    if let Some(most) = report.findings.repeated.first() {
        made.push(format!("one query {} times", most.queries.len()));
    }
    if !report.findings.slow.is_empty() {
        made.push(count(report.findings.slow.len(), "slow query", "slow queries"));
    }
    format!("{}  {}  {}  ({})", report.id, time(report), headline(report), made.join(", "))
}

fn list(hub: &Hub, agent: &str, input: &Value) -> String {
    let limit = input["limit"].as_u64().and_then(|limit| usize::try_from(limit).ok()).unwrap_or(LIST_LIMIT).clamp(1, crate::runtime_context::MAX_REPORTS);
    let path = input["path"].as_str().filter(|path| !path.is_empty());
    let errors = input["errors"].as_bool().unwrap_or(false);
    let all = hub.runtime.list(agent);
    let found: Vec<&Report> = all.iter().filter(|report| path.is_none_or(|path| report.url.contains(path)) && (!errors || report.failed())).take(limit).collect();
    if found.is_empty() {
        return if all.is_empty() {
            "Vixen has recorded no requests from this worktree's app yet. Start it with dev_server and open a page. If it was already running when runtime context was switched on, stop and start it again. PHP, Node, Python and Ruby apps report by themselves; an app on another stack reports by posting to the address in VIXEN_RUNTIME_URL.".into()
        } else {
            "No recorded request matches.".into()
        };
    }
    let mut out = format!("{} newest first:\n", count(found.len(), "request", "requests"));
    out.push_str(&found.iter().map(|report| line(report)).collect::<Vec<_>>().join("\n"));
    out
}

fn read(hub: &Hub, agent: &str, id: Option<&str>) -> Result<String, String> {
    let report = match id {
        Some(id) => hub.runtime.read(agent, id).ok_or_else(|| format!("This worktree's app has no recorded request {id}. request_list shows those it has."))?,
        None => hub.runtime.list(agent).into_iter().next().ok_or("Vixen has recorded no requests from this worktree's app yet.")?,
    };
    Ok(describe(&report))
}

/// All a report says, for the agent.
fn describe(report: &Report) -> String {
    let mut out = format!("{}\nId: {}\nReceived: {}\n", headline(report), report.id, report.received_at);
    if !report.route.is_empty() {
        out.push_str(&format!("Route: {}\n", report.route));
    }
    if !report.findings.repeated.is_empty() {
        out.push_str("\nRepeated queries (the same but for their values; one query for all may do):\n");
        for group in &report.findings.repeated {
            out.push_str(&format!("- {} times, {} in all: {}\n", group.queries.len(), milliseconds(Some(group.duration_ms)), group.sql));
        }
    }
    if !report.findings.slow.is_empty() {
        let places: Vec<String> = report.findings.slow.iter().map(|place| (place + 1).to_string()).collect();
        out.push_str(&format!("\nSlow queries ({} or more): {}\n", milliseconds(Some(SLOW_FROM_MS)), places.join(", ")));
    }
    if !report.queries.is_empty() {
        let total: f64 = report.queries.iter().filter_map(|query| query.duration_ms).sum();
        out.push_str(&format!("\nQueries ({}, {} in all):\n", report.queries.len(), milliseconds(Some(total))));
        for (number, query) in report.queries.iter().enumerate() {
            let connection = if query.connection.is_empty() { String::new() } else { format!(" {}", query.connection) };
            out.push_str(&format!("{}. [{}{connection}] {}\n", number + 1, milliseconds(query.duration_ms), query.sql));
        }
    }
    if !report.logs.is_empty() {
        out.push_str(&format!("\nLog ({}):\n", report.logs.len()));
        for log in &report.logs {
            let context = if log.context.is_empty() { String::new() } else { format!("  {}", log.context) };
            out.push_str(&format!("- {}: {}{context}\n", log.level, log.message));
        }
    }
    if !report.jobs.is_empty() {
        out.push_str(&format!("\nJobs ({}):\n", report.jobs.len()));
        for job in &report.jobs {
            let place = [job.connection.as_str(), job.queue.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("/");
            let place = if place.is_empty() { String::new() } else { format!(" on {place}") };
            let error = if job.error.is_empty() { String::new() } else { format!(": {}", job.error) };
            out.push_str(&format!("- {} {}{place}{error}\n", job.name, job.status));
        }
    }
    if !report.dumps.is_empty() {
        out.push_str(&format!("\nDumps ({}):\n", report.dumps.len()));
        for dump in &report.dumps {
            let source = if dump.source.is_empty() { String::new() } else { format!(" at {}", dump.source) };
            out.push_str(&format!("-{source}\n{}\n", dump.text));
        }
    }
    if !report.http.is_empty() {
        out.push_str(&format!("\nHTTP calls ({}):\n", report.http.len()));
        for call in &report.http {
            let answer = match (call.status, call.error.is_empty()) {
                (_, false) => format!(" failed: {}", call.error),
                (Some(status), true) => format!(" → {status}"),
                (None, true) => String::new(),
            };
            let took = call.duration_ms.map(|ms| format!(" in {}", milliseconds(Some(ms)))).unwrap_or_default();
            out.push_str(&format!("- {} {}{answer}{took}\n", call.method, call.url));
        }
    }
    if report.queries.is_empty() && report.logs.is_empty() && report.jobs.is_empty() && report.dumps.is_empty() && report.http.is_empty() {
        out.push_str("\nNo queries, log lines, jobs, dumps or HTTP calls.\n");
    }
    if report.left_out > 0 {
        out.push_str(&format!("\n{} left out to keep the report small.\n", count(report.left_out, "entry was", "entries were")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_context::{HttpCall, Job, LogLine, Query};

    #[test]
    fn a_failed_request_shows_its_queries_log_jobs_and_calls() {
        let report = Report {
            id: "r3".into(),
            received_at: "2026-12-21T12:00:01.123+01:00".into(),
            kind: "request".into(),
            method: "POST".into(),
            url: "/checkout".into(),
            status: Some(500),
            duration_ms: Some(87.4),
            route: "/checkout (checkout.pay)".into(),
            queries: vec![Query { sql: "select 1".into(), duration_ms: Some(1.5), connection: "mysql".into() }],
            logs: vec![LogLine { level: "error".into(), message: "Payment failed".into(), context: "{\"order\":42}".into() }],
            jobs: vec![Job { name: "App\\Jobs\\SendReceipt".into(), queue: "mails".into(), connection: "redis".into(), status: "queued".into(), error: String::new() }],
            dumps: Vec::new(),
            http: vec![HttpCall { method: "POST".into(), url: "https://api.example.com".into(), status: None, duration_ms: None, error: "timed out".into() }],
            left_out: 2,
            ..Report::default()
        };
        assert!(report.failed());
        assert_eq!(line(&report), "r3  2026-12-21 12:00:01  POST /checkout → 500 in 87 ms  (1 query, 1 log line, 1 job, 1 HTTP call)");
        assert!(!Report { status: Some(200), ..Report::default() }.failed());
        // Ruby's name for the worst.
        let logged = |level: &str| Report { status: Some(200), logs: vec![LogLine { level: level.into(), ..LogLine::default() }], ..Report::default() };
        assert!(logged("fatal").failed() && !logged("warn").failed());
    }

    #[test]
    fn repeated_and_slow_queries_are_pointed_out() {
        let queries: Vec<Query> =
            (1..=3).map(|id| Query { sql: format!("select * from users where id = {id}"), duration_ms: Some(50.0 * f64::from(id)), connection: String::new() }).collect();
        let report = Report { id: "r1".into(), method: "GET".into(), url: "/".into(), findings: crate::runtime_context::findings::find(&queries), queries, ..Report::default() };
        assert!(line(&report).ends_with("(3 queries, 0 log lines, one query 3 times, 2 slow queries)"), "{}", line(&report));
        let text = describe(&report);
        assert!(text.contains("- 3 times, 300 ms in all: select * from users where id = ?\n"), "{text}");
        assert!(text.contains("Slow queries (100 ms or more): 2, 3\n"), "{text}");
    }
}

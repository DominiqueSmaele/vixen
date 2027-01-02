//! Watching an agent's pull request: Vixen asks GitHub's `gh` now and then, and tells the
//! agent about checks that failed and comments it hasn't seen, so it can work on them. What the
//! screen shows of it, and the buttons that have the agent fix it, are in `pull_request_status.rs`.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::pull_request_status::{self, Answer, CheckOutcome, PullRequestStatus, check_key, check_name, conclusion};
use super::{AgentManager, AgentStatus, Entry, Launch, new_token, shell_env};

/// How often open pull requests are looked at. One that just changed is looked at sooner (`pull_request_follow.rs`).
pub const INTERVAL: Duration = Duration::from_mins(2);
/// How long `gh` gets to answer a question, so one that hangs doesn't keep a pull request from being read again.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// How long it gets to merge one.
const MERGE_TIMEOUT: Duration = Duration::from_secs(60);
/// How often Vixen looks whether `gh` is done, and how long it waits for its last output once it is.
const ANSWER_POLL: Duration = Duration::from_millis(10);
const LAST_OUTPUT: Duration = Duration::from_millis(500);
/// The most bytes of an answer that are kept: a job's log can be larger than is good for the memory.
const MAX_ANSWER: usize = 32 * 1024 * 1024;
/// What `gh api` wants to be told before it gives an answer with colours in it.
const ESCAPES: &str = "--allow-escape-sequences";
/// Messages to the agent start with this; the conversation shows them as GitHub's.
pub const PREFIX: &str = "[GitHub] ";
const MAX_ITEMS: usize = 20;
const MAX_TEXT: usize = 1_500;
/// The most characters of a pull request's description an agent that starts on it reads.
const MAX_BODY: usize = 8_000;

/// What the conversation and a notification say once a task's pull request was merged.
const MERGED_NOTE: &str = "Its pull request was merged. Archive the task once you're done with it.";
/// What they say instead when Vixen archives the task by itself.
const MERGED_ARCHIVES_NOTE: &str = "Its pull request was merged. Vixen archives the task once it's idle, unless you send it a message.";
/// What the conversation says once it was closed without being merged.
const CLOSED_NOTE: &str = "Its pull request was closed without being merged. Reopen it on GitHub to push to it again, or archive the task.";
/// Why Vixen won't push to a merged pull request.
const MERGED_REFUSAL: &str = "Its pull request was merged already, so Vixen doesn't push to it. Start a new task for further changes.";
/// Why Vixen won't push to a closed pull request.
pub(super) const CLOSED_REFUSAL: &str = "Its pull request was closed without being merged. Reopen it on GitHub, then push again.";

/// What Vixen knows of an agent's pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "separate facts, each saved under its own name")]
pub struct Watch {
    /// OPEN, MERGED or CLOSED, as GitHub said last; empty before Vixen looked.
    pub state: String,
    /// The checks and comments the agent was told about, so it hears of each once.
    pub seen: Vec<String>,
    /// It was merged on GitHub, and the task goes into the archive by itself once it's idle.
    /// Tasks saved before there was this setting stay.
    #[ts(skip)]
    pub archive: bool,
    /// What GitHub said of it last. None before Vixen looked, since a push, and in older files.
    pub status: Option<PullRequestStatus>,
    /// Why the last look failed, which makes `status` old. None when it didn't.
    pub error: Option<String>,
    /// The agent was asked to fix it, and GitHub wasn't read since it was done.
    pub fix_sent: bool,
    /// GitHub was asked to merge it and does so later, as with a merge queue: it isn't asked again
    /// until its branch changed or the user looked again.
    pub merge_sent: bool,
    /// Those of `seen` the watcher couldn't pass on after all: the user can still have them fixed.
    pub missed: Vec<String>,
    /// The number of the look that counts, higher for later ones. Answers of earlier looks are dropped.
    #[serde(skip)]
    pub(super) order: u64,
    /// Only a look numbered higher than this shows how the pull request is since the agent was asked to fix it.
    #[serde(skip)]
    pub(super) fix_order: u64,
    /// The agent works on a fix it was asked for.
    #[serde(skip)]
    pub(super) fixing: bool,
    /// Which time it was asked that is, and the checks that told it about.
    #[serde(skip)]
    pub(super) fix: u64,
    #[serde(skip)]
    pub(super) fix_keys: Vec<String>,
}

/// One thing on the pull request the agent should hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
struct News {
    key: String,
    line: String,
}

/// The pull request as `gh pr view --json state,headRefOid,statusCheckRollup,reviews,comments`
/// and `gh api …/pulls/N/comments` (comments on lines) describe it.
fn read(view: &Value, inline: &Value) -> Vec<News> {
    let text = |value: &Value| clip(value.as_str().unwrap_or_default().trim());
    let login = |value: &Value| value["login"].as_str().unwrap_or("Someone").to_string();
    let head = view["headRefOid"].as_str().unwrap_or_default();
    let mut news = Vec::new();

    for check in &pull_request_status::checks_of(view) {
        let name = check_name(check).unwrap_or("A check");
        if pull_request_status::outcome(conclusion(check)) == CheckOutcome::Failed {
            news.push(News { key: check_key(head, name), line: format!("The check “{name}” failed.") });
        }
    }
    for review in view["reviews"].as_array().into_iter().flatten() {
        let body = text(&review["body"]);
        let changes = review["state"] == "CHANGES_REQUESTED";
        if body.is_empty() && !changes {
            continue;
        }
        let verb = if changes { "asked for changes" } else { "reviewed it" };
        let said = if body.is_empty() { String::new() } else { format!(": “{body}”") };
        news.push(News { key: format!("review:{}", review["id"].as_str().unwrap_or_default()), line: format!("{} {verb}{said}", login(&review["author"])) });
    }
    for comment in view["comments"].as_array().into_iter().flatten() {
        let body = text(&comment["body"]);
        if !body.is_empty() {
            news.push(News { key: format!("comment:{}", comment["id"].as_str().unwrap_or_default()), line: format!("{} commented: “{body}”", login(&comment["author"])) });
        }
    }
    for comment in inline.as_array().into_iter().flatten() {
        let body = text(&comment["body"]);
        if body.is_empty() {
            continue;
        }
        let path = comment["path"].as_str().unwrap_or("a file");
        let place = match comment["line"].as_u64().or_else(|| comment["original_line"].as_u64()) {
            Some(line) => format!("{path} line {line}"),
            None => path.to_string(),
        };
        news.push(News { key: format!("inline:{}", comment["id"]), line: format!("{} commented on {place}: “{body}”", login(&comment["user"])) });
    }
    news
}

/// What to tell the agent about the news it hasn't heard yet, marking it heard; None if nothing's new.
fn tell(url: &str, news: Vec<News>, watch: &mut Watch) -> Option<String> {
    let fresh: Vec<News> = news.into_iter().filter(|item| !watch.seen.contains(&item.key)).collect();
    if fresh.is_empty() {
        return None;
    }
    watch.seen.extend(fresh.iter().map(|item| item.key.clone()));
    let lines: Vec<String> = fresh.iter().take(MAX_ITEMS).map(|item| format!("- {}", item.line)).collect();
    let more = fresh.len().saturating_sub(MAX_ITEMS);
    let more = if more > 0 { format!("\n- …and {more} more: read them with github_read, or `gh pr view {url} --comments`.") } else { String::new() };
    Some(format!(
        "{PREFIX}News on your pull request {url}:\n{}{more}\n\nWork on what needs it: github_read with the pull request's or a check's address shows why a check failed, or else `gh pr checks` and `gh run view --log-failed`. Then say what you changed; the user pushes it to the pull request from Vixen.",
        lines.join("\n")
    ))
}

/// What an agent that starts on the pull request at `url` is told about it: what it's for, and
/// the checks and comments so far, marked heard. They come from look number `order`.
pub(super) fn introduce(order: u64, url: &str, view: &Value, inline: &Value, watch: &mut Watch) -> String {
    let news = read(view, inline);
    watch.take(order, url, view["state"].as_str().unwrap_or_default(), view);
    watch.seen.extend(news.iter().map(|item| item.key.clone()));
    let title = view["title"].as_str().unwrap_or_default().trim();
    let mut text = format!("You're working on the branch of the open pull request {url}, “{title}”. The user pushes your changes to it from Vixen.");
    let body: String = view["body"].as_str().unwrap_or_default().trim().chars().take(MAX_BODY).collect();
    if !body.is_empty() {
        text.push_str(&format!("\n\nIts description:\n{body}"));
    }
    if !news.is_empty() {
        let lines: Vec<String> = news.iter().take(MAX_ITEMS).map(|item| format!("- {}", item.line)).collect();
        text.push_str(&format!("\n\nIts failed checks and comments so far, some of which may be dealt with already:\n{}", lines.join("\n")));
        if news.len() > MAX_ITEMS {
            text.push_str(&format!("\n- …and {} more: read them with github_read, or `gh pr view {url} --comments`.", news.len() - MAX_ITEMS));
        }
    }
    text
}

fn clip(text: &str) -> String {
    if text.chars().count() > MAX_TEXT { format!("{}…", text.chars().take(MAX_TEXT).collect::<String>()) } else { text.to_string() }
}

/// GitHub's `gh` tool, where the login shell or Homebrew has it.
pub fn gh(launch: &Launch) -> Result<PathBuf, String> {
    let fallbacks = [PathBuf::from("/opt/homebrew/bin/gh"), PathBuf::from("/usr/local/bin/gh")];
    // Tests only ever run the fake one on their PATH, also once a test is over and its files are gone.
    let fallbacks = if cfg!(test) { &[][..] } else { &fallbacks[..] };
    shell_env::find_executable("gh", &launch.env, fallbacks)
        .ok_or_else(|| "Pull requests need GitHub's gh tool. Install it with `brew install gh`, then sign in with `gh auth login`.".to_string())
}

/// The ways to merge a pull request Settings offers.
pub const MERGE_METHODS: &[&str] = &["automatic", "merge", "squash", "rebase"];

/// How a pull request is merged on GitHub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMethod {
    /// A merge commit, or squashed or rebased where the repository only allows those.
    Automatic,
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    /// One of `MERGE_METHODS`; None for anything else, which is never taken for another.
    fn from_setting(setting: &str) -> Option<Self> {
        match setting {
            "automatic" => Some(Self::Automatic),
            "merge" => Some(Self::Merge),
            "squash" => Some(Self::Squash),
            "rebase" => Some(Self::Rebase),
            _ => None,
        }
    }

    /// The ways `gh` may try, in order: a picked one only ever by itself.
    fn flags(self) -> &'static [&'static str] {
        match self {
            Self::Automatic => &["--merge", "--squash", "--rebase"],
            Self::Merge => &["--merge"],
            Self::Squash => &["--squash"],
            Self::Rebase => &["--rebase"],
        }
    }

    /// Why GitHub didn't merge, from what it said when it `refused`. When it was the method
    /// picked in `place`, this says what to do about it before the user can do `again`, as Vixen
    /// doesn't try another.
    pub(super) fn explain(self, refused: &str, place: &str, again: &str) -> String {
        let how = match self {
            Self::Automatic => return refused.to_string(),
            Self::Merge => "with a merge commit",
            Self::Squash => "by squashing",
            Self::Rebase => "by rebasing",
        };
        let said = refused.to_lowercase();
        let method_refused = ["not allowed", "can't be rebased", "cannot be rebased", "not be rebased"].iter().any(|words| said.contains(words));
        if !method_refused {
            return refused.to_string();
        }
        format!(
            "GitHub doesn't let it merge {how}, the way picked in {place}. It says: “{refused}” Pick another way there or allow this one in the \
             repository's settings on GitHub, then {again}."
        )
    }
}

/// Merge the pull request at `url` on GitHub the way `method` says. Its branch stays: deleting
/// it would touch the worktree's checkout. Only while its head is still `head`, the commit its
/// checks ran on. True when its commits went in as they are, false when they were squashed or
/// rebased.
fn merge(launch: &Launch, url: &str, head: &str, method: MergeMethod) -> Result<bool, String> {
    let gh = gh(launch)?;
    let mut refused = String::new();
    for method in method.flags() {
        // Only the head whose checks passed: GitHub refuses if anything was pushed since.
        match run(&gh, launch, &["pr", "merge", url, method, "--match-head-commit", head], MERGE_TIMEOUT) {
            Ok(_) => return Ok(*method == "--merge"),
            Err(error) => refused = error,
        }
        // Only a method the repository doesn't allow is worth another try.
        if !refused.to_lowercase().contains("not allowed") {
            break;
        }
    }
    Err(refused)
}

/// What came of asking GitHub to merge a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Merging {
    /// It's merged; `kept` as `merge` says.
    Done { kept: bool },
    /// GitHub took it and merges it later, as with a merge queue, or couldn't say yet.
    Sent,
}

/// `merge`, and then whether GitHub says it's merged: `gh` is as content when it only joined a queue.
pub(super) fn merge_and_look(launch: &Launch, url: &str, head: &str, method: MergeMethod) -> Result<Merging, String> {
    let kept = merge(launch, url, head, method)?;
    let merged = state_of(launch, url).is_ok_and(|(state, _)| state == "MERGED");
    Ok(if merged { Merging::Done { kept } } else { Merging::Sent })
}

/// What `gh` answers to `args`, as JSON.
fn answer(gh: &Path, launch: &Launch, args: &[&str], patience: Duration) -> Result<Value, String> {
    serde_json::from_slice(&run(gh, launch, args, patience)?).map_err(|e| format!("gh answered in a way Vixen can't read: {e}"))
}

/// What `gh` prints for `args`, or why it failed. It's stopped, with whatever it started, once it takes longer than `patience`.
fn run(gh: &Path, launch: &Launch, args: &[&str], patience: Duration) -> Result<Vec<u8>, String> {
    run_command(Command::new(gh).args(args), launch, patience, Long::Refuse)
}

/// `run`, in `folder`: `gh` finds the repository from there.
pub(super) fn run_in(folder: &Path, launch: &Launch, args: &[&str], patience: Duration) -> Result<Vec<u8>, String> {
    run_command(Command::new(gh(launch)?).args(args).current_dir(folder), launch, patience, Long::Refuse)
}

/// `run`, in `folder` if `gh` has to find the repository from there, with what to do when the answer is very long.
pub(super) fn run_long(folder: Option<&Path>, launch: &Launch, args: &[&str], patience: Duration, long: Long) -> Result<Vec<u8>, String> {
    let gh = gh(launch)?;
    let until = Instant::now() + patience;
    let ask = |more: &[&str]| {
        let mut command = Command::new(&gh);
        if let Some(folder) = folder {
            command.current_dir(folder);
        }
        run_command(command.args(args).args(more), launch, until.saturating_duration_since(Instant::now()), long)
    };
    match ask(&[]) {
        // A log with colours, which newer versions of gh only give when told to. Older ones don't know the option.
        Err(error) if error.contains(ESCAPES) => ask(&[ESCAPES]),
        answered => answered,
    }
}

/// What becomes of an answer of more than `MAX_ANSWER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Long {
    /// It's an error: half an answer would pass for all of it.
    Refuse,
    /// Its end is kept, as of a log.
    KeepEnd,
}

fn run_command(command: &mut Command, launch: &Launch, patience: Duration, long: Long) -> Result<Vec<u8>, String> {
    let failed = |e: std::io::Error| format!("Couldn't run gh: {e}");
    let mut child = command.env_clear().envs(launch.env.clone()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).spawn().map_err(failed)?;
    // Read on threads of their own: an answer longer than a pipe holds would keep gh from ending.
    let (stdout, stderr) = (collect(child.stdout.take(), MAX_ANSWER), collect(child.stderr.take(), MAX_ANSWER));
    let deadline = Instant::now() + patience;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(ANSWER_POLL),
            Ok(None) => {
                crate::process::signal_group(child.id(), libc::SIGKILL);
                let _ = child.wait();
                return Err("GitHub took too long to answer.".into());
            }
            Err(error) => return Err(failed(error)),
        }
    };
    let text = |output: mpsc::Receiver<(Vec<u8>, bool)>| output.recv_timeout(LAST_OUTPUT).unwrap_or_default();
    if !status.success() {
        return Err(String::from_utf8_lossy(&text(stderr).0).trim().to_string());
    }
    match text(stdout) {
        (_, true) if long == Long::Refuse => Err("GitHub's answer is too long for Vixen to read.".into()),
        (bytes, _) => Ok(bytes),
    }
}

/// The last `most` bytes `output` gives until it ends, read on a thread of its own, and whether
/// there were more.
fn collect(output: Option<impl Read + Send + 'static>, most: usize) -> mpsc::Receiver<(Vec<u8>, bool)> {
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut bytes, mut cut) = (Vec::new(), false);
        let mut keep_last = |bytes: &mut Vec<u8>| {
            if bytes.len() > most {
                bytes.drain(..bytes.len() - most);
                cut = true;
            }
        };
        if let Some(mut output) = output {
            let mut piece = vec![0; 64 * 1024];
            loop {
                match output.read(&mut piece) {
                    Ok(0) => break,
                    Ok(read) => bytes.extend_from_slice(&piece[..read]),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
                // Only now and then, as it moves everything that's kept.
                if bytes.len() > most.saturating_mul(2) {
                    keep_last(&mut bytes);
                }
            }
        }
        keep_last(&mut bytes);
        let _ = done.send((bytes, cut));
    });
    result
}

/// Whether the pull request `gh` describes in `view` is OPEN, MERGED or CLOSED.
pub(super) fn state_in(view: &Value) -> Result<String, String> {
    view["state"]
        .as_str()
        .filter(|state| matches!(*state, "OPEN" | "MERGED" | "CLOSED"))
        .map(str::to_string)
        .ok_or_else(|| "gh didn't say whether the pull request is open.".into())
}

/// Only the state of the pull request at `url`, and its head commit.
pub(super) fn state_of(launch: &Launch, url: &str) -> Result<(String, String), String> {
    let view = answer(&gh(launch)?, launch, &["pr", "view", url, "--json", "state,headRefOid"], ANSWER_TIMEOUT)?;
    Ok((state_in(&view)?, view["headRefOid"].as_str().unwrap_or_default().to_string()))
}

/// Everything Vixen wants to know of the pull request at `url` in one question, as `gh` gives it.
pub(super) fn view(launch: &Launch, url: &str) -> Result<Value, String> {
    let fields = "state,isDraft,headRefOid,baseRefName,mergeable,mergeStateStatus,statusCheckRollup,reviews,comments,reviewDecision,title,body";
    answer(&gh(launch)?, launch, &["pr", "view", url, "--json", fields], ANSWER_TIMEOUT)
}

/// The items of every page `gh api --paginate` printed. Each page is a list of its own, unless gh joined them.
pub(super) fn joined(pages: &[u8]) -> Result<Vec<Value>, String> {
    let mut found = Vec::new();
    for page in serde_json::Deserializer::from_slice(pages).into_iter::<Value>() {
        match page.map_err(|e| format!("gh answered in a way Vixen can't read: {e}"))? {
            Value::Array(items) => found.extend(items),
            other => found.push(other),
        }
    }
    Ok(found)
}

/// The comments on lines of the pull request at `url`. Null when GitHub doesn't give them.
pub(super) fn inline_comments(launch: &Launch, url: &str) -> Value {
    // https://github.com/OWNER/REPO/pull/N → repos/OWNER/REPO/pulls/N/comments
    let parts: Vec<&str> = url.trim_end_matches('/').rsplit('/').take(4).collect();
    let [number, "pull", repo, owner] = parts.as_slice() else { return Value::Null };
    // GitHub gives the oldest first, a page at a time: the new ones are on the last.
    let path = format!("repos/{owner}/{repo}/pulls/{number}/comments?per_page=100");
    gh(launch).and_then(|gh| run(&gh, launch, &["api", &path, "--paginate"], ANSWER_TIMEOUT)).and_then(|pages| joined(&pages)).map_or(Value::Null, Value::Array)
}

/// Ask `gh` about the pull request at `url` and the comments on its lines, as JSON.
pub(super) fn ask(launch: &Launch, url: &str) -> Result<(Value, Value), String> {
    Ok((view(launch, url)?, inline_comments(launch, url)))
}

impl AgentManager {
    /// How pull requests of project `id` merge now, as one of `MERGE_METHODS`.
    pub(super) fn merge_setting(&self, id: &str) -> Result<String, String> {
        let own = self.project(id)?.settings.merge_method;
        Ok(if own.is_empty() { self.options.lock().unwrap().merge_method.clone() } else { own })
    }

    /// How pull requests of project `id` merge now, and where that was picked: in the project's
    /// settings, or else on the Settings page.
    pub(super) fn merge_method(&self, id: &str) -> Result<(MergeMethod, String), String> {
        let project = self.project(id)?;
        let (setting, place) = match project.settings.merge_method.as_str() {
            "" => (self.options.lock().unwrap().merge_method.clone(), "Settings, under Git".to_string()),
            own => (own.to_string(), format!("the settings of {}", project.name)),
        };
        let method = MergeMethod::from_setting(&setting).ok_or_else(|| format!("This Vixen doesn't know the way to merge picked in {place}. Pick one there."))?;
        Ok((method, place))
    }

    /// Look at every pull request of an agent that isn't merged once, and tell agents what's new on the open ones.
    /// Then archive the tasks whose pull request was merged, if the user chose that.
    pub async fn check_pull_requests(self: &std::sync::Arc<Self>) {
        let watched: Vec<(String, String)> = self
            .agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.archived.is_none() && !matches!(saved.agent.status, AgentStatus::Queued | AgentStatus::Preparing))
            // A closed one too: it may be reopened, or even merged, on GitHub.
            .filter(|saved| saved.agent.pull_request_watch.state != "MERGED")
            .filter_map(|saved| saved.agent.pull_request.clone().map(|url| (saved.agent.id.clone(), url)))
            .collect();
        for (id, url) in watched {
            self.check_pull_request(&id, &url).await;
        }
        self.archive_merged_on_github().await;
    }

    /// Look at the pull request of task `id` at `url`, tell its agent what's new, and merge it when
    /// it merges on its own and is ready.
    pub(super) async fn check_pull_request(self: &std::sync::Arc<Self>, id: &str, url: &str) {
        let _checking = self.pull_request_check.lock().await;
        // Merged, archived or given another pull request while this waited its turn.
        if self.open_pull_request_of(id).as_deref() != Some(url) {
            return;
        }
        // A look that failed shows on the status, and the next one tries again.
        let Ok(Some(Answer { view, inline, state })) = self.look_at_pull_request(id, url, true, None).await else { return };
        let news = read(&view, &inline);
        let Ok((message, told)) = self.note_quietly(id, |saved| {
            let watch = &mut saved.agent.pull_request_watch;
            let before = watch.seen.len();
            let message = tell(url, news, watch);
            (message, watch.seen[before..].to_vec())
        }) else {
            return;
        };
        // Closed, it's only watched for being reopened: the agent can't push to it meanwhile.
        if state != "OPEN" || Box::pin(self.merge_if_green(id, url, &view)).await {
            return;
        }
        let Some(message) = message else { return };
        if let Err(error) = self.send_or_hold_back(id, &message) {
            // It can't take a message now (a spending limit, say): the user hears instead.
            let notice = format!("GitHub has news on the pull request, but Vixen couldn't pass it on: {error}");
            if let Ok(index) = self.update(id, |saved| {
                saved.agent.pull_request_watch.missed(told);
                saved.transcript.push(Entry::Notice { text: notice, is_error: true })
            }) {
                self.emit_entry(id, index);
            }
            self.needs_a_look(id);
        }
    }

    /// The pull request of task `id`, unless it was merged or the task is archived. A closed one counts: it may be reopened.
    pub(super) fn open_pull_request_of(&self, id: &str) -> Option<String> {
        self.with_agent(id, |saved| saved.agent.pull_request.clone().filter(|_| saved.agent.archived.is_none() && saved.agent.pull_request_watch.state != "MERGED")).ok().flatten()
    }

    /// Note that GitHub says task `id`'s pull request is in `state` now, as look number
    /// `order` found. True when that's news: only the one who saw it change acts on it, so a merge
    /// is acted on once.
    fn pull_request_state(&self, id: &str, order: u64, state: &str) -> bool {
        let changed = self.update(id, |saved| saved.agent.pull_request_watch.take_state(order, state)).ok().flatten().unwrap_or(false);
        if changed {
            self.emit_agent(id);
        }
        changed
    }

    /// Task `id`'s pull request just went to `state`, its head at `head`. Merged: the task it
    /// built on takes it in, the tasks built on it build on its base branch, and the tasks that
    /// waited for it start. Merged or closed: merging on its own stops, and the user hears.
    pub(super) async fn pull_request_ended(&self, id: &str, state: &str, head: &str) {
        let Ok(agent) = self.agent(id) else { return };
        match state {
            "MERGED" => {
                // Squashed or rebased by hand on GitHub: the tasks built on it drop its own
                // commits, as its base has them in another form.
                let squashed = if self.built_on(id).is_empty() { None } else { self.squashed_onto(&agent, head).await };
                let _ = self.update(id, |saved| {
                    saved.agent.merged = true;
                    saved.agent.merge_when_ready.on = false;
                });
                self.base_moved(&agent);
                self.landed(&agent);
                match squashed {
                    Some(onto) => self.ended_as(&agent, &super::stack::Left::Squashed { onto }),
                    None => self.ended(&agent, true),
                }
                self.followers_go(id);
                let note = if agent.pull_request_watch.archive { MERGED_ARCHIVES_NOTE } else { MERGED_NOTE };
                let _ = self.note(id, note.into(), false);
                self.needs_a_look(id);
                self.host.notify(super::Alert::MergedOnGitHub, &agent.title, note);
            }
            "CLOSED" => {
                self.followers_held(id, "had its pull request closed without being merged");
                if agent.merge_when_ready.on {
                    self.give_up(id, CLOSED_NOTE);
                } else {
                    let _ = self.note(id, CLOSED_NOTE.into(), true);
                }
                self.needs_a_look(id);
            }
            _ => {}
        }
        self.emit_agent(id);
    }

    /// Before pushing to task `id`'s pull request at `url`: refused once GitHub merged or closed
    /// it, as commits pushed there would go nowhere. Asks GitHub, as the watcher may not have
    /// looked lately or at all; if it can't tell, what the watcher saw last counts.
    pub(super) async fn pull_request_takes_pushes(&self, id: &str, url: &str) -> Result<(), String> {
        let saved = self.with_agent(id, |saved| saved.agent.pull_request_watch.state.clone())?;
        let state = if saved == "MERGED" {
            saved
        } else {
            let launch = self.launch.clone();
            let lookup = url.to_string();
            let order = new_token();
            let asked = tokio::task::spawn_blocking(move || state_of(launch.wait(), &lookup)).await.ok().and_then(Result::ok);
            match asked {
                Some((state, head)) => {
                    if self.pull_request_state(id, order, &state) {
                        self.pull_request_ended(id, &state, &head).await;
                    }
                    state
                }
                None => saved,
            }
        };
        match state.as_str() {
            "MERGED" => Err(MERGED_REFUSAL.into()),
            "CLOSED" => Err(CLOSED_REFUSAL.into()),
            _ => Ok(()),
        }
    }

    /// Watch pull requests for as long as Vixen runs.
    pub fn watch_pull_requests(self: &std::sync::Arc<Self>) {
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(INTERVAL).await;
                if manager.options.lock().unwrap().watch_pull_requests {
                    manager.check_pull_requests().await;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view() -> Value {
        json!({
            "state": "OPEN",
            "headRefOid": "abc",
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "tests", "status": "COMPLETED", "conclusion": "FAILURE"},
                {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS"},
                {"__typename": "StatusContext", "context": "ci/legacy", "state": "ERROR"}
            ],
            "reviews": [
                {"id": "R1", "author": {"login": "ann"}, "state": "CHANGES_REQUESTED", "body": ""},
                {"id": "R2", "author": {"login": "bob"}, "state": "APPROVED", "body": ""}
            ],
            "comments": [{"id": "C1", "author": {"login": "bob"}, "body": "Can this have a test?"}]
        })
    }

    #[test]
    fn failed_checks_and_comments_become_news_once_each() {
        let inline = json!([{"id": 9, "user": {"login": "ann"}, "path": "src/app.rs", "line": 12, "body": "Use a constant here."}]);
        let news = read(&view(), &inline);
        let mut watch = Watch::default();
        let message = tell("https://github.com/acme/app/pull/7", news.clone(), &mut watch).unwrap();
        assert!(message.starts_with("[GitHub] News on your pull request https://github.com/acme/app/pull/7:"), "{message}");
        for line in [
            "The check “tests” failed.",
            "The check “ci/legacy” failed.",
            "ann asked for changes",
            "bob commented: “Can this have a test?”",
            "ann commented on src/app.rs line 12: “Use a constant here.”",
        ] {
            assert!(message.contains(line), "{line} in {message}");
        }
        assert!(!message.contains("lint") && !message.contains("bob reviewed"), "passing checks and bare approvals aren't news");
        assert_eq!(tell("u", news, &mut watch), None, "nothing new the second time");
    }

    #[test]
    fn a_gh_that_hangs_is_stopped_with_what_it_started() {
        let launch = Launch { claude: PathBuf::new(), env: vec![("PATH".into(), "/usr/bin:/bin".into())] };
        let started = Instant::now();
        let error = answer(Path::new("/bin/sh"), &launch, &["-c", "sleep 600 & sleep 600"], Duration::from_millis(100)).unwrap_err();
        assert!(error.contains("took too long") && started.elapsed() < Duration::from_secs(60), "{error}");
        // More than a pipe holds.
        let long = answer(Path::new("/bin/sh"), &launch, &["-c", "printf '\"'; head -c 300000 /dev/zero | tr '\\0' x; printf '\"'"], Duration::from_secs(60)).unwrap();
        assert_eq!(long.as_str().unwrap().len(), 300_000);
    }

    #[test]
    fn of_a_very_long_answer_only_the_end_is_kept_and_that_it_was_cut_is_known() {
        let text = |text: &str, most: usize| collect(Some(std::io::Cursor::new(text.to_string().into_bytes())), most).recv().unwrap();
        assert_eq!(text("0123456789", 4), (b"6789".to_vec(), true));
        assert_eq!(text("0123", 4), (b"0123".to_vec(), false));
        let long = format!("{}end", "x".repeat(300_000));
        assert_eq!(text(&long, 5), (b"xxend".to_vec(), true));
    }

    #[test]
    fn a_log_with_colours_is_asked_for_again_the_way_newer_versions_of_gh_want() {
        use std::os::unix::fs::PermissionsExt;
        let bin = std::env::temp_dir().join(format!("vixen-gh-colours-{}", std::process::id()));
        std::fs::create_dir_all(&bin).unwrap();
        let script = "#!/bin/sh\nif [ \"$2\" = --allow-escape-sequences ]; then echo red; exit; fi\necho 'the response contains terminal escape sequences; pass --allow-escape-sequences to output it anyway' >&2\nexit 1\n";
        std::fs::write(bin.join("gh"), script).unwrap();
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let launch = Launch { claude: PathBuf::new(), env: vec![("PATH".into(), format!("{}:/usr/bin:/bin", bin.display()))] };
        assert_eq!(run_long(None, &launch, &["log"], Duration::from_secs(60), Long::KeepEnd), Ok(b"red\n".to_vec()));
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[test]
    fn a_picked_way_to_merge_is_tried_alone_and_only_automatic_falls_back() {
        let methods: Vec<MergeMethod> = MERGE_METHODS.iter().filter_map(|setting| MergeMethod::from_setting(setting)).collect();
        let flags: Vec<&[&str]> = methods.iter().map(|method| method.flags()).collect();
        assert_eq!(flags, [&["--merge", "--squash", "--rebase"][..], &["--merge"], &["--squash"], &["--rebase"]]);
        assert_eq!(MergeMethod::from_setting("octopus"), None);
    }

    #[test]
    fn a_refused_way_to_merge_says_why_and_what_to_do_and_other_refusals_stay_as_they_are() {
        let refused = "GraphQL: Squash merges are not allowed on this repository. (mergePullRequest)";
        let why = MergeMethod::Squash.explain(refused, "Settings, under Git", "turn on Merge When Ready again");
        for said in [refused, "by squashing", "picked in Settings, under Git", "Pick another way", "turn on Merge When Ready again."] {
            assert!(why.contains(said), "{said}: {why}");
        }
        assert!(MergeMethod::Rebase.explain("This branch can't be rebased", "Settings", "merge again").contains("by rebasing"));
        let network = "error connecting to api.github.com";
        assert_eq!(MergeMethod::Squash.explain(network, "Settings", "merge again"), network, "not about the method");
        assert_eq!(MergeMethod::Automatic.explain(refused, "Settings", "merge again"), refused, "as before there was a choice");
    }

    #[test]
    fn a_check_that_fails_again_on_a_new_commit_is_news_again() {
        let mut watch = Watch::default();
        tell("u", read(&view(), &Value::Null), &mut watch).unwrap();
        let mut pushed = view();
        pushed["headRefOid"] = json!("def");
        let message = tell("u", read(&pushed, &Value::Null), &mut watch).unwrap();
        assert!(message.contains("“tests” failed") && !message.contains("Can this have a test?"), "{message}");
    }

    #[test]
    fn comments_on_every_page_are_read_whether_or_not_gh_joined_the_pages() {
        let ids = |pages: &str| joined(pages.as_bytes()).unwrap().iter().filter_map(|item| item["id"].as_i64()).collect::<Vec<_>>();
        assert_eq!(ids(r#"[{"id":1},{"id":2}][{"id":3}]"#), [1, 2, 3]);
        assert_eq!(ids("[{\"id\":1}]\n[{\"id\":2}]\n"), [1, 2]);
        assert_eq!(ids(r#"[{"id":1},{"id":2}]"#), [1, 2]);
        assert!(ids("[]").is_empty() && ids("").is_empty());
        assert!(joined(br#"[{"id":1}][{"id""#).is_err(), "a page cut short isn't taken for all there is");
    }
}

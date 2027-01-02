//! What the screen shows of a task's pull request, and the buttons that have the agent fix it.
//! The watcher (`pull_request.rs`, and `pull_request_follow.rs` soon after a change) reads it as it looks for news; the user opening the task or
//! asking for it reads it too, also when the watcher is off. Reading tells the agent nothing.
//!
//! What always holds:
//! - A status belongs to the pull request and head commit it was read for. A push drops it, along
//!   with any answer on its way, as those are about the commits before. Nor does an answer count
//!   that GitHub gives for an older commit than was pushed from here, by Vixen or the agent.
//! - An older answer never replaces a newer one: looks are numbered as they start.
//! - A look that fails keeps the last status, and says why it's old.
//! - What GitHub is still working out is unknown, never "no conflicts".
//! - A fix is asked once: only of an agent that isn't working, and not again until GitHub was
//!   read after that turn. It's looked at and marked under the `agents` lock as the message is
//!   taken, so of two at once one is refused. One that's refused marks nothing.
//! - No fix starts during a git step of Vixen's: that step marks itself before it looks whether the
//!   agent works, and a message looks for the mark as it sets the agent working.
//! - The agent hears of a failed check on a commit once, from the watcher or from the button: both
//!   note it in `Watch::seen` as they tell it. Only what the watcher couldn't pass on is offered again.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::attachments::Along;
use super::pull_request::{self, PREFIX, Watch};
use super::{Agent, AgentManager, AgentStatus, Saved, Sender, git, new_token};
use crate::clock::Stamp;

/// Opening a task looks at its pull request at most this often.
const OPENED_EVERY: Duration = Duration::from_secs(30);
/// ... and the refresh button this often: what it shows is as good as new until then.
const PRESSED_EVERY: Duration = Duration::from_secs(3);
/// Why an answer about a commit from before a push doesn't count.
const NOT_CAUGHT_UP: &str = "GitHub still shows an older commit than was pushed. Refresh it in a moment.";
/// How long a pull request has no checks before it counts as having none.
const QUIET_MS: i64 = 20_000;
/// The most characters kept of why a look failed.
const MAX_ERROR: usize = 300;

/// Why a fix can't start while the agent does something else.
const BUSY: &str = "The agent is working. Try again once it's done.";
/// Why a fix isn't asked twice.
const ASKED: &str = "The agent was asked already. Refresh the pull request before you ask again.";
/// Why a fix has nothing to go by.
const NOT_READ: &str = "Vixen hasn't checked this pull request yet. Refresh it, then try again.";
/// What was to be sent isn't what GitHub said last.
const MOVED_ON: &str = "The pull request changed just now. Look at it again, then try again.";
/// What starts the part of a fix's message that Vixen found out itself, after what GitHub said.
const FOUND: &str = "\n\nVixen fetched";
/// The most conflicting files, and conflicts in each, that a fix's message lists.
const MAX_CONFLICTS: usize = 30;

/// How a check on the pull request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Passed,
    Failed,
    Running,
    /// Cancelled or out of date: the agent can't fix it, but it didn't pass.
    Cancelled,
}

/// Whether GitHub still wants a review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

/// One check on the pull request's head commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct PullRequestCheck {
    pub name: String,
    pub outcome: CheckOutcome,
    /// Its page, when GitHub gives a web address.
    #[serde(default)]
    pub url: Option<String>,
}

/// An agent's pull request as GitHub described it last. Whether it's open is in `Watch::state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct PullRequestStatus {
    /// The pull request this is about.
    pub url: String,
    /// The head commit it was read for.
    pub head: String,
    /// The branch it merges into; empty when GitHub didn't say.
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub checks: Vec<PullRequestCheck>,
    /// None when its repository asks for no review.
    #[serde(default)]
    pub review: Option<ReviewDecision>,
    /// Whether it conflicts with its base branch. None while GitHub works that out.
    #[serde(default)]
    pub conflicts: Option<bool>,
    /// Its checks are known: it has some, or had none for a while, as GitHub takes a moment to
    /// start them after a push. False in files from before Vixen noted it.
    #[serde(default)]
    pub settled: bool,
    /// Since when it was seen without any checks, at this head.
    #[serde(default)]
    #[ts(skip)]
    pub quiet_since: Option<Stamp>,
    pub read_at: Stamp,
}

/// How a check in `statusCheckRollup` ended, in GitHub's word: empty while it runs.
pub(super) fn conclusion(check: &Value) -> &str {
    check["conclusion"].as_str().filter(|value| !value.is_empty()).or_else(|| check["state"].as_str()).unwrap_or_default()
}

/// The checks on the pull request `view` describes, as GitHub gives them. A run that was cancelled
/// for a newer one of the same check, as a workflow with `cancel-in-progress` does, is left out.
/// Any other older run stays: the newer one may be for another event.
pub(super) fn checks_of(view: &Value) -> Vec<Value> {
    let all = view["statusCheckRollup"].as_array().map_or(&[][..], Vec::as_slice);
    let started = |check: &Value| check["startedAt"].as_str().unwrap_or_default().to_string();
    let replaced = |check: &Value| {
        conclusion(check) == "CANCELLED"
            && check["name"].is_string()
            && all.iter().any(|other| other["name"] == check["name"] && other["workflowName"] == check["workflowName"] && started(other) > started(check))
    };
    all.iter().filter(|check| !replaced(check)).cloned().collect()
}

/// A check's name, or None when GitHub gives none.
pub(super) fn check_name(check: &Value) -> Option<&str> {
    check["name"].as_str().or_else(|| check["context"].as_str())
}

/// How a check that ended in GitHub's word `conclusion` stands.
pub(super) fn outcome(conclusion: &str) -> CheckOutcome {
    match conclusion {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => CheckOutcome::Passed,
        "FAILURE" | "ERROR" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED" => CheckOutcome::Failed,
        "CANCELLED" | "STALE" => CheckOutcome::Cancelled,
        _ => CheckOutcome::Running,
    }
}

/// The name a failed check on a commit is noted by in `Watch::seen`. The screen builds it too, in
/// `pull-request-logic.ts`.
pub(super) fn check_key(head: &str, name: &str) -> String {
    format!("check:{head}:{name}")
}

impl PullRequestStatus {
    /// What `gh pr view --json …` says of the pull request at `url`.
    pub(super) fn read(url: &str, view: &Value) -> Self {
        let text = |key: &str| view[key].as_str().unwrap_or_default().to_string();
        let mut checks: Vec<PullRequestCheck> = checks_of(view)
            .iter()
            .map(|check| PullRequestCheck {
                name: check_name(check).unwrap_or("A check").to_string(),
                outcome: outcome(conclusion(check)),
                url: check["detailsUrl"]
                    .as_str()
                    .or_else(|| check["targetUrl"].as_str())
                    .filter(|link| link.starts_with("https://") || link.starts_with("http://"))
                    .map(str::to_string),
            })
            .collect();
        // What needs a look first.
        checks.sort_by_key(|check| match check.outcome {
            CheckOutcome::Failed => 0,
            CheckOutcome::Cancelled => 1,
            CheckOutcome::Running => 2,
            CheckOutcome::Passed => 3,
        });
        Self {
            url: url.to_string(),
            head: text("headRefOid"),
            base: text("baseRefName"),
            draft: view["isDraft"].as_bool().unwrap_or(false),
            checks,
            review: match view["reviewDecision"].as_str() {
                Some("APPROVED") => Some(ReviewDecision::Approved),
                Some("CHANGES_REQUESTED") => Some(ReviewDecision::ChangesRequested),
                Some("REVIEW_REQUIRED") => Some(ReviewDecision::ReviewRequired),
                _ => None,
            },
            // Only when both agree: one may be worked out before the other.
            conflicts: match (view["mergeable"].as_str(), view["mergeStateStatus"].as_str()) {
                (Some("CONFLICTING"), _) => Some(true),
                (Some("MERGEABLE"), Some(state)) if !matches!(state, "DIRTY" | "UNKNOWN") => Some(false),
                _ => None,
            },
            settled: false,
            quiet_since: None,
            read_at: Stamp::now(),
        }
    }

    /// How long it was seen without any checks at this head; None when it has some.
    pub(super) fn quiet_for(&self) -> Option<Duration> {
        let since = self.quiet_since.filter(|_| self.checks.is_empty())?;
        Some(Duration::from_millis(u64::try_from(self.read_at.millis() - since.millis()).unwrap_or(0)))
    }

    /// Note whether its checks are known, going by what was known `before`.
    fn settle(&mut self, before: Option<&Self>) {
        if !self.checks.is_empty() {
            self.settled = true;
            return;
        }
        let since = before.filter(|before| before.url == self.url && before.head == self.head).and_then(|before| before.quiet_since).unwrap_or(self.read_at);
        self.quiet_since = Some(since);
        self.settled = self.read_at.millis() - since.millis() >= QUIET_MS;
    }
}

/// What the user can have the agent fix on its pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    Conflicts,
    Checks,
}

impl Watch {
    /// Take what GitHub answered look number `order` about the pull request at `url`. Whether its
    /// state changed; None when something newer is known already.
    pub(super) fn take(&mut self, order: u64, url: &str, state: &str, view: &Value) -> Option<bool> {
        let changed = self.take_state(order, state)?;
        let mut status = PullRequestStatus::read(url, view);
        status.settle(self.status.as_ref());
        self.status = Some(status);
        self.error = None;
        // Read after the agent was last asked, or was done with it: it may be asked again.
        if order > self.fix_order {
            self.fix_sent = false;
        }
        Some(changed)
    }

    /// `take`, of only whether it's open.
    pub(super) fn take_state(&mut self, order: u64, state: &str) -> Option<bool> {
        if order <= self.order {
            return None;
        }
        self.order = order;
        let changed = self.state != state;
        self.state = state.to_string();
        self.merge_sent &= !changed;
        Some(changed)
    }

    /// Look number `order` failed: what was known stays, marked as old. False when something newer is known.
    fn look_failed(&mut self, order: u64, error: &str) -> bool {
        if order <= self.order {
            return false;
        }
        self.order = order;
        self.error = Some(error.chars().take(MAX_ERROR).collect());
        true
    }

    /// Its head or base changed: what's known, and what's being read now, is about how it was.
    pub(super) fn moved(&mut self) {
        self.order = new_token();
        self.status = None;
        self.error = None;
        self.fix_sent = false;
        self.merge_sent = false;
        self.missed.clear();
    }

    /// Vixen merged it: no answer from before that opens it again.
    pub(super) fn merged_here(&mut self) {
        self.order = new_token();
        self.state = "MERGED".into();
        self.merge_sent = false;
    }

    /// The message that has the agent fix `problem`, with the checks it names as noted in `seen`.
    /// Refused when there's nothing to fix, or the agent knows of it.
    fn fix(&self, url: Option<&str>, problem: Problem) -> Result<(String, Vec<String>), &'static str> {
        let status = self.status.as_ref().filter(|status| Some(status.url.as_str()) == url).ok_or(NOT_READ)?;
        if self.state != "OPEN" {
            return Err("The pull request isn't open any more.");
        }
        if self.fix_sent {
            return Err(ASKED);
        }
        let (url, at) = (&status.url, status.head.chars().take(7).collect::<String>());
        match problem {
            Problem::Conflicts => {
                if status.conflicts != Some(true) {
                    return Err("GitHub reports no conflicts on this pull request now. Refresh it to look again.");
                }
                let base = if status.base.is_empty() { "its base branch".to_string() } else { format!("its base branch “{}”", status.base) };
                Ok((
                    format!(
                        "{PREFIX}Your pull request {url} conflicts with {base}, as of commit {at}. Commit your work, fetch that branch from GitHub and merge its \
                         latest commit into yours; don't rebase. Resolve the conflicts keeping what both sides meant, and run the tests. Then push your branch to \
                         the pull request, without forcing it, and say what you resolved."
                    ),
                    Vec::new(),
                ))
            }
            Problem::Checks => {
                let failed: Vec<&PullRequestCheck> = status.checks.iter().filter(|check| check.outcome == CheckOutcome::Failed).collect();
                if failed.is_empty() {
                    return Err("No checks fail on this pull request now. Refresh it to look again.");
                }
                let untold: Vec<(&PullRequestCheck, String)> = failed
                    .into_iter()
                    .map(|check| (check, check_key(&status.head, &check.name)))
                    .filter(|(_, key)| !self.seen.contains(key) || self.missed.contains(key))
                    .collect();
                if untold.is_empty() {
                    return Err("The agent was told about these failed checks already.");
                }
                let lines: Vec<String> = untold
                    .iter()
                    .map(|(check, _)| format!("- The check “{}” failed{}", check.name, check.url.as_ref().map_or_else(|| ".".into(), |link| format!(": {link}"))))
                    .collect();
                Ok((
                    format!(
                        "{PREFIX}Checks failed on your pull request {url}, at commit {at}:\n{}\n\ngithub_read with a check's address shows why, or else `gh pr checks` and `gh run view --log-failed`. Fix what \
                         they report and run the tests. Then commit, push your branch to the pull request without forcing it, and say what you changed.",
                        lines.join("\n")
                    ),
                    untold.into_iter().map(|(_, key)| key).collect(),
                ))
            }
        }
    }

    /// The news noted as `keys` didn't reach the agent after all.
    pub(super) fn missed(&mut self, keys: Vec<String>) {
        for key in keys {
            if !self.missed.contains(&key) {
                self.missed.push(key);
            }
        }
    }
}

/// Note that agent `saved` is asked to fix `problem` with `message`, as it takes that message.
/// Refused, noting nothing, when it's busy, was asked already, or GitHub says otherwise by now.
/// After what follows from GitHub's answer, `message` may tell what Vixen found out itself.
/// `ask` tells this time it's asked from every other.
pub(super) fn take_fix(saved: &mut Saved, problem: Problem, ask: u64, message: &str) -> Result<(), &'static str> {
    if !matches!(saved.agent.status, AgentStatus::Idle | AgentStatus::Failed) {
        return Err(BUSY);
    }
    let watch = &mut saved.agent.pull_request_watch;
    let (now, keys) = watch.fix(saved.agent.pull_request.as_deref(), problem)?;
    if message != now && !message.strip_prefix(&now).is_some_and(|found| found.starts_with(FOUND)) {
        return Err(MOVED_ON);
    }
    watch.missed.retain(|key| !keys.contains(key));
    for key in &keys {
        if !watch.seen.contains(key) {
            watch.seen.push(key.clone());
        }
    }
    watch.fix_keys = keys;
    watch.fix = ask;
    watch.fix_sent = true;
    watch.fixing = true;
    watch.fix_order = new_token();
    Ok(())
}

/// Why Vixen looks at a pull request outside its rounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Why {
    Opened,
    Pressed,
    /// It just changed, or may have: looked at whatever else is under way.
    Changed,
}

/// Looks at each task's pull request, by the task's id: when the last one started, and how many are under way.
#[derive(Default)]
pub(super) struct Looks(HashMap<String, (Instant, usize)>);

impl Looks {
    /// Whether a look may start at `now`, which notes that it does.
    fn start(&mut self, id: &str, why: Option<Why>, now: Instant) -> bool {
        let every = match why {
            Some(Why::Opened) => OPENED_EVERY,
            Some(Why::Pressed) => PRESSED_EVERY,
            Some(Why::Changed) | None => Duration::ZERO,
        };
        let (last, under_way) = self.0.get(id).copied().unzip();
        let under_way = under_way.unwrap_or(0);
        if !every.is_zero() && (under_way > 0 || last.is_some_and(|last| now.saturating_duration_since(last) < every)) {
            return false;
        }
        self.0.insert(id.to_string(), (now, under_way + 1));
        true
    }

    fn end(&mut self, id: &str) {
        if let Some((_, under_way)) = self.0.get_mut(id) {
            *under_way = under_way.saturating_sub(1);
        }
    }

    pub(super) fn forget(&mut self, id: &str) {
        self.0.remove(id);
    }
}

/// Marks a look as under way until dropped.
struct Looking<'a> {
    manager: &'a AgentManager,
    id: &'a str,
}

impl Drop for Looking<'_> {
    fn drop(&mut self) {
        self.manager.pull_request_looks.lock().unwrap().end(self.id);
    }
}

/// What a look found, once it's noted.
pub(super) struct Answer {
    pub view: Value,
    pub inline: Value,
    pub state: String,
}

impl AgentManager {
    /// Ask GitHub about task `id`'s pull request at `url` and note what it says; with `comments`,
    /// also about the comments on its lines. None when it isn't time for a look, or something newer
    /// is known by now. What follows from it being merged or closed is done here.
    pub(super) async fn look_at_pull_request(&self, id: &str, url: &str, comments: bool, why: Option<Why>) -> Result<Option<Answer>, String> {
        if !self.pull_request_looks.lock().unwrap().start(id, why, Instant::now()) {
            return Ok(None);
        }
        let _looking = Looking { manager: self, id };
        let order = new_token();
        let (launch, lookup) = (self.launch.clone(), url.to_string());
        let (worktree, branch) = self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.branch.clone()))?;
        let asked = tokio::task::spawn_blocking(move || {
            let launch = launch.wait();
            let view = pull_request::view(launch, &lookup)?;
            let state = pull_request::state_in(&view)?;
            if state == "OPEN" && git::is_before_push(&worktree, &branch, view["headRefOid"].as_str().unwrap_or_default()) {
                return Err(NOT_CAUGHT_UP.to_string());
            }
            Ok((state, if comments { pull_request::inline_comments(launch, &lookup) } else { Value::Null }, view))
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|asked| asked);
        let is_its = |saved: &Saved| saved.agent.pull_request.as_deref() == Some(url) && saved.agent.archived.is_none();
        let (state, inline, view) = match asked {
            Ok(answer) => answer,
            Err(error) => {
                if self.note_quietly(id, |saved| is_its(saved) && saved.agent.pull_request_watch.look_failed(order, &error))? {
                    self.emit_agent(id);
                }
                return Err(error);
            }
        };
        let archives = {
            let options = self.options.lock().unwrap();
            // Only the watcher's rounds archive, so with it off nothing would.
            options.archive_merged_on_github && (why.is_none() || options.watch_pull_requests)
        };
        let taken = self.note_quietly(id, |saved| {
            if !is_its(saved) {
                return None;
            }
            let watch = &mut saved.agent.pull_request_watch;
            let changed = watch.take(order, url, &state, &view)?;
            if why == Some(Why::Pressed) {
                watch.merge_sent = false;
            }
            if changed {
                watch.archive = state == "MERGED" && archives;
            }
            Some(changed)
        })?;
        let Some(changed) = taken else { return Ok(None) };
        self.emit_agent(id);
        if changed {
            self.pull_request_ended(id, &state, view["headRefOid"].as_str().unwrap_or_default()).await;
        }
        Ok(Some(Answer { view, inline, state }))
    }

    /// Change what's known of a task's pull request and save it, without counting it as activity:
    /// the task stays where it is in the list.
    pub(super) fn note_quietly<T>(&self, id: &str, change: impl FnOnce(&mut Saved) -> T) -> Result<T, String> {
        let result = self.change(id, false, change)?;
        self.save_quietly(id);
        Ok(result)
    }

    fn save_quietly(&self, id: &str) {
        // Written once `agents` is free, as `change` does.
        let pending = self.agents.lock().unwrap().get(id).and_then(Self::serialize);
        if let Some(pending) = pending {
            self.write_saved(pending);
        }
    }

    /// Read a task's pull request again, as the user asks. Says why it couldn't be.
    pub async fn refresh_pull_request(&self, id: &str) -> Result<(), String> {
        self.look_again(id, Why::Pressed).await
    }

    pub(super) async fn look_again(&self, id: &str, why: Why) -> Result<(), String> {
        let (url, state) =
            self.with_agent(id, |saved| (saved.agent.pull_request.clone().filter(|_| saved.agent.archived.is_none()), saved.agent.pull_request_watch.state.clone()))?;
        // Merged is for good: there's nothing left to change.
        let Some(url) = url.filter(|_| state != "MERGED") else { return Ok(()) };
        self.look_at_pull_request(id, &url, false, Some(why)).await.map(|_| ()).map_err(|error| format!("Vixen couldn't check the pull request. {error}"))
    }

    /// `look_again` in the background. A failure shows on the status.
    fn look_again_soon(&self, id: &str, why: Why) {
        let Some(this) = self.this.upgrade() else { return };
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            let _ = this.look_again(&id, why).await;
        });
    }

    /// The user opened the task: its pull request is read again, unless that was just done.
    pub fn pull_request_opened(&self, id: &str) {
        self.look_again_soon(id, Why::Opened);
    }

    /// The user pushed the task's branch: its pull request is read again.
    pub fn pull_request_pushed(&self, id: &str) {
        self.look_again_soon(id, Why::Changed);
    }

    /// The agent's turn is over. When it was asked to fix its pull request, that's read again, and
    /// until then the agent isn't asked again: what's known is from before it was done.
    pub(super) fn fix_over(&self, id: &str) {
        let fixed = self.change(id, false, |saved| {
            // Back at work already, on the fix itself when that took the task off hold.
            if matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou) {
                return false;
            }
            let watch = &mut saved.agent.pull_request_watch;
            let fixing = std::mem::take(&mut watch.fixing);
            if fixing {
                watch.fix_sent = true;
                watch.fix_order = new_token();
            }
            fixing
        });
        if fixed.unwrap_or(false) {
            self.save_quietly(id);
            self.emit_agent(id);
            self.look_again_soon(id, Why::Changed);
            self.follow_pull_request(id);
        }
    }

    /// `fix_prepared`, without looking for the conflicts first.
    #[cfg(test)]
    pub fn fix_pull_request(self: &Arc<Self>, id: &str, problem: Problem) -> Result<(), String> {
        self.fix_with(id, problem, None)
    }

    /// Have the agent fix what's wrong with its pull request, and push it. For conflicts, Vixen
    /// first fetches the base branch and finds where the two conflict, so the agent starts on those
    /// lines. Without a connection, say, the agent finds that out itself.
    pub async fn fix_prepared(self: &Arc<Self>, id: &str, problem: Problem) -> Result<(), String> {
        let (agent, asked) = self.with_agent(id, |saved| {
            let asked = saved.agent.pull_request_watch.fix(saved.agent.pull_request.as_deref(), problem);
            (saved.agent.clone(), asked)
        })?;
        // Refused below anyway, without a wait for GitHub first.
        let refused = asked.is_err() || !matches!(agent.status, AgentStatus::Idle | AgentStatus::Failed) || self.finishing.lock().unwrap().contains_key(id);
        let found = if refused || problem != Problem::Conflicts { None } else { tokio::task::spawn_blocking(move || find_conflicts(&agent)).await.ok().flatten() };
        self.fix_with(id, problem, found)
    }

    fn fix_with(self: &Arc<Self>, id: &str, problem: Problem, found: Option<String>) -> Result<(), String> {
        let (idle, message) = self.with_agent(id, |saved| {
            let message = saved.agent.pull_request_watch.fix(saved.agent.pull_request.as_deref(), problem);
            (matches!(saved.agent.status, AgentStatus::Idle | AgentStatus::Failed), message)
        })?;
        // Before the message is sent, which would stop a check that runs.
        if !idle {
            return Err(BUSY.into());
        }
        let (message, _) = message?;
        let message = message + found.as_deref().unwrap_or_default();
        let ask = new_token();
        self.send_message(id, &message, Along::default(), Sender::Fix { problem, ask }).inspect_err(|_| {
            // It took the message, but its agent didn't start: it never heard, so it can be asked again.
            let undone = self.note_quietly(id, |saved| {
                let watch = &mut saved.agent.pull_request_watch;
                let ours = watch.fix == ask;
                if ours {
                    let keys = std::mem::take(&mut watch.fix_keys);
                    watch.missed(keys);
                    watch.fix_sent = false;
                    watch.fixing = false;
                }
                ours
            });
            if undone.unwrap_or(false) {
                self.emit_agent(id);
            }
        })
    }
}

/// Fetch the base branch of `agent`'s pull request and tell where the work conflicts with it, to go
/// after the message that asks to resolve that. None when it can't be fetched or git finds nothing.
fn find_conflicts(agent: &Agent) -> Option<String> {
    let base = agent.pull_request_watch.status.as_ref().map(|status| status.base.as_str()).filter(|base| !base.is_empty())?;
    let base = format!("{}/{base}", git::push_remote(&agent.worktree, &agent.branch)?);
    if !git::fetch_branch(&agent.worktree, &base) {
        return None;
    }
    let commit = git::run(&agent.worktree, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{base}^{{commit}}")]).ok()?.trim().to_string();
    let conflicts = git::conflicting_lines(&agent.worktree, &git::snapshot(&agent.worktree).ok()?, &commit).ok()?;
    if conflicts.is_empty() {
        return None;
    }
    let listed: Vec<String> = conflicts.iter().take(MAX_CONFLICTS).map(conflict_line).collect();
    let more = conflicts.len().saturating_sub(MAX_CONFLICTS);
    let more = if more == 0 { String::new() } else { format!("\n- And {more} more, which `git status` lists after the merge.") };
    Some(format!(
        "{FOUND} {base} already, at {commit}, so once your work is committed run `git merge {commit}`. These conflict, with the lines each conflict is on after that merge:\n{}{more}",
        listed.join("\n")
    ))
}

/// One file that conflicts, as the agent reads it.
fn conflict_line(conflict: &git::Conflict) -> String {
    let lines: Vec<String> = conflict.lines.iter().take(MAX_CONFLICTS).map(|(first, last)| format!("{first}–{last}")).collect();
    match conflict.lines.len() {
        0 => format!("- `{}`: git marks no lines, as when one side deleted it", conflict.file),
        all if all > lines.len() => format!("- `{}`: {}, and {} more", conflict.file, lines.join(", "), all - lines.len()),
        _ => format!("- `{}`: {}", conflict.file, lines.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const URL: &str = "https://github.com/acme/app/pull/7";

    #[test]
    fn a_pull_request_is_read_with_its_checks_review_and_conflicts() {
        let status = PullRequestStatus::read(
            URL,
            &json!({
                "isDraft": true, "headRefOid": "abc", "baseRefName": "main", "mergeable": "CONFLICTING", "mergeStateStatus": "DIRTY", "reviewDecision": "CHANGES_REQUESTED",
                "statusCheckRollup": [
                    {"name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS", "detailsUrl": "https://github.com/1"},
                    {"name": "build", "status": "IN_PROGRESS", "conclusion": ""},
                    {"name": "old", "status": "COMPLETED", "conclusion": "CANCELLED"},
                    {"context": "ci/legacy", "state": "ERROR", "targetUrl": "https://ci.example.com/2"},
                    {"context": "ci/odd", "state": "PENDING", "targetUrl": "javascript:alert(1)"}
                ]
            }),
        );
        let checks: Vec<_> = status.checks.iter().map(|check| (check.name.as_str(), check.outcome, check.url.as_deref())).collect();
        assert_eq!(
            checks,
            [
                ("ci/legacy", CheckOutcome::Failed, Some("https://ci.example.com/2")),
                ("old", CheckOutcome::Cancelled, None),
                ("build", CheckOutcome::Running, None),
                ("ci/odd", CheckOutcome::Running, None),
                ("lint", CheckOutcome::Passed, Some("https://github.com/1")),
            ]
        );
        assert_eq!((status.draft, status.base.as_str(), status.review, status.conflicts), (true, "main", Some(ReviewDecision::ChangesRequested), Some(true)));
    }

    #[test]
    fn conflicts_are_unknown_until_github_is_sure() {
        let conflicts = |mergeable: Value, state: Value| PullRequestStatus::read(URL, &json!({"mergeable": mergeable, "mergeStateStatus": state})).conflicts;
        assert_eq!(conflicts(json!("MERGEABLE"), json!("BLOCKED")), Some(false));
        for (mergeable, state) in [("UNKNOWN", "UNKNOWN"), ("UNKNOWN", "CLEAN"), ("MERGEABLE", "UNKNOWN"), ("MERGEABLE", "DIRTY")] {
            assert_eq!(conflicts(json!(mergeable), json!(state)), None, "{mergeable} {state}");
        }
        assert_eq!(conflicts(Value::Null, Value::Null), None);
    }

    #[test]
    fn once_merged_here_an_answer_from_before_doesnt_open_it_again() {
        let mut watch = Watch::default();
        let before = new_token();
        watch.merged_here();
        assert_eq!(watch.take(before, URL, "OPEN", &json!({})), None);
        assert!(!watch.look_failed(before, "offline"));
        assert_eq!((watch.state.as_str(), &watch.error), ("MERGED", &None));
    }

    #[test]
    fn looks_are_spaced_by_why_and_one_under_way_is_enough() {
        let (mut looks, now) = (Looks::default(), Instant::now());
        let after = |seconds| now + Duration::from_secs(seconds);
        assert!(looks.start("a", Some(Why::Opened), now));
        assert!(!looks.start("a", Some(Why::Pressed), after(60)), "one is under way");
        assert!(looks.start("a", Some(Why::Changed), after(1)), "it changed since that one started");
        looks.end("a");
        looks.end("a");
        assert!(!looks.start("a", Some(Why::Pressed), after(2)));
        assert!(!looks.start("a", Some(Why::Opened), after(20)));
        assert!(looks.start("a", Some(Why::Pressed), after(20)));
        assert!(looks.start("b", Some(Why::Opened), after(20)), "each task has its own");
    }

    #[test]
    fn a_watch_saved_before_there_was_a_status_loads_without_one() {
        let watch: Watch = serde_json::from_str(r#"{"state": "OPEN", "seen": ["check:abc:tests"], "archive": false}"#).unwrap();
        assert_eq!((watch.state.as_str(), watch.seen.len(), &watch.status, &watch.error, watch.fix_sent), ("OPEN", 1, &None, &None, false));
    }
}

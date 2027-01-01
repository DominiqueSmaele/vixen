//! Merge when ready: a task the user trusts is merged once its turn ends well, its project's
//! check passes and, if asked, a reviewer agent approves. A project with a remote gets a pull
//! request, merged once GitHub's checks are green; one without is merged into its base branch.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::pull_request::Merging;
use super::{Agent, AgentManager, AgentStatus, Alert, Entry, Role, Sender, git, hold, pull_request, pull_request_status};

/// How many reviews may ask for changes before Vixen leaves the merge to the user, unless
/// Settings says otherwise.
pub const DEFAULT_ROUNDS: u32 = 3;

/// What merging when ready says while a lead's workers are still open.
const WAITS_FOR_WORKERS: &str = "Vixen merges this task once its workers are merged or discarded.";

/// A task's wish to be merged once ready, and how far it got.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct MergeWhenReady {
    pub on: bool,
    /// A reviewer agent approves the changes first.
    pub review: bool,
    /// Reviews that asked for changes since it was switched on.
    pub rounds: u32,
    /// The reviewer looking now.
    pub reviewer: Option<String>,
    /// The files a reviewer approved (`git::fingerprint`).
    #[ts(skip)]
    pub approved: Option<String>,
    /// The files the reviewer looking now was given: what its approval covers.
    #[ts(skip)]
    pub reviewing: Option<String>,
    /// The files last pushed to its pull request.
    #[ts(skip)]
    pub pushed: Option<String>,
    /// Its pull request's head commit, seen once without any checks: seen so again after a while, there are none to wait for.
    #[ts(skip)]
    pub quiet_head: Option<String>,
    /// What GitHub waits for that only a person can give, as said in the conversation once.
    #[ts(skip)]
    pub blocked: Option<String>,
    /// Its last turn hasn't ended well: it still runs, or was stopped or failed part way. Merging
    /// waits for one that does, or for the user to switch this on again.
    #[ts(skip)]
    pub unfinished: bool,
}

/// What a reviewer concluded, from the verdict line its instructions ask it to end with. Only
/// exactly "ready to merge" approves: "almost ready to merge" or "isn't ready to merge" don't.
pub fn verdict(review: &str) -> Option<bool> {
    let markup = |c: char| matches!(c, '*' | '_' | '`');
    let line = review.lines().rev().map(|line| line.trim().trim_matches(markup).trim()).find(|line| !line.is_empty())?;
    let said = line.to_lowercase();
    let said = said.strip_prefix("verdict")?.trim_start_matches(|c: char| c == ':' || c == ' ' || markup(c));
    Some(said.trim_end_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace()) == "ready to merge")
}

/// Whether a pull request may be merged now, as `gh pr view` describes it. Without checks, only
/// once its head is `quiet_head`: the commit known to have none.
#[derive(Debug, PartialEq, Eq)]
pub enum Checks {
    /// Every check passed, or there are none.
    Green,
    /// Checks still run or failed, or someone asked for changes: the agent hears of failures.
    Wait,
    /// No checks yet on this head commit: maybe none, maybe not started. Looked at again later.
    NoneYet(String),
    /// Waiting on something only a person can do on GitHub, which this says.
    Blocked(String),
}

pub fn checks(view: &Value, quiet_head: Option<&str>) -> Checks {
    let outcome = |check: &Value| check["conclusion"].as_str().filter(|value| !value.is_empty()).or_else(|| check["state"].as_str()).unwrap_or_default().to_string();
    let rollup = pull_request_status::checks_of(view);
    let name = |check: &Value| check["name"].as_str().or_else(|| check["context"].as_str()).unwrap_or("a check").to_string();
    // Nobody runs a cancelled check again on their own, and the agent can't.
    if let Some(check) = rollup.iter().find(|check| matches!(outcome(check).as_str(), "CANCELLED" | "ACTION_REQUIRED")) {
        return Checks::Blocked(format!("The check “{}” needs someone on GitHub, as it was cancelled or waits for approval. Vixen merges once it passes.", name(check)));
    }
    match view["reviewDecision"].as_str() {
        Some("REVIEW_REQUIRED") => return Checks::Blocked("GitHub needs someone to approve the pull request before Vixen can merge it.".into()),
        Some("CHANGES_REQUESTED") => return Checks::Wait,
        _ => {}
    }
    if rollup.is_empty() {
        let head = view["headRefOid"].as_str().unwrap_or_default().to_string();
        return if quiet_head == Some(head.as_str()) { Checks::Green } else { Checks::NoneYet(head) };
    }
    let passed = rollup.iter().all(|check| matches!(outcome(check).as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED"));
    if passed { Checks::Green } else { Checks::Wait }
}

impl AgentManager {
    /// Switch merging when ready on or off for a task the user started, with or without a review first.
    pub fn set_merge_when_ready(self: &Arc<Self>, id: &str, on: bool, review: bool) -> Result<(), String> {
        let agent = self.agent(id)?;
        if !matches!(agent.role, Role::Solo | Role::Lead) {
            return Err("Only a task you started can merge on its own: its lead merges a worker.".into());
        }
        if agent.archived.is_some() {
            return Err(super::ARCHIVED.into());
        }
        if on && (agent.merged || agent.pull_request_watch.state == "MERGED") {
            return Err("Its work was merged already.".into());
        }
        self.update(id, |saved| {
            let busy = matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou);
            let wish = &mut saved.agent.merge_when_ready;
            if on {
                // The user takes what a stopped turn left as it is, but its check never saw that.
                if wish.unfinished && !busy {
                    wish.unfinished = false;
                    saved.agent.check.edited = true;
                }
                // Switched on again: a reviewer looking or a pull request pushed still counts.
                wish.on = true;
                wish.review = review;
                wish.rounds = 0;
            } else {
                *wish = MergeWhenReady { review, unfinished: wish.unfinished, ..MergeWhenReady::default() };
            }
        })?;
        self.emit_agent(id);
        if on {
            self.ready(id);
        }
        Ok(())
    }

    /// A turn ended well and its check, if any, passed: what it left may be merged.
    pub(super) fn ended_well(&self, id: &str) {
        let _ = self.change(id, true, |saved| saved.agent.merge_when_ready.unfinished = false);
        self.ready(id);
    }

    /// Move a task that merges when ready on, or take a reviewer's verdict on one.
    pub(super) fn ready(&self, id: &str) {
        let Some(this) = self.this.upgrade() else { return };
        let Ok(agent) = self.agent(id) else { return };
        let id = id.to_string();
        if agent.role == Role::Reviewer {
            tauri::async_runtime::spawn(async move { this.reviewed(&id).await });
        } else if agent.merge_when_ready.on || !agent.restack.is_empty() {
            tauri::async_runtime::spawn(async move {
                // Its stack changed while it worked: its branch changes first.
                this.settle_when_idle(&id).await;
                this.advance(&id).await;
            });
        }
    }

    /// The next step to a merge: a review, a push to the pull request, or the merge itself.
    pub(super) async fn advance(self: &Arc<Self>, id: &str) {
        // One step at a time: a second would start another reviewer, or merge twice. One asked
        // for meanwhile isn't lost, though: the step under way may have looked before a turn
        // ended, so it looks again once it's done.
        {
            let mut advancing = self.advancing.lock().unwrap();
            if let Some(again) = advancing.get_mut(id) {
                *again = true;
                return;
            }
            advancing.insert(id.to_string(), false);
        }
        loop {
            Box::pin(self.advance_once(id)).await;
            let mut advancing = self.advancing.lock().unwrap();
            if advancing.get(id) == Some(&true) {
                advancing.insert(id.to_string(), false);
            } else {
                advancing.remove(id);
                break;
            }
        }
    }

    /// `advance`, in the background.
    pub(super) fn advance_soon(&self, id: &str) {
        let Some(this) = self.this.upgrade() else { return };
        let id = id.to_string();
        tauri::async_runtime::spawn(async move { this.advance(&id).await });
    }

    async fn advance_once(self: &Arc<Self>, id: &str) {
        // Its branch is changing for its stack: that settle moves merging along when it's done.
        if self.is_settling(id) {
            return;
        }
        let Ok(agent) = self.agent(id) else { return };
        let wish = agent.merge_when_ready.clone();
        if !wish.on
            || wish.unfinished
            || agent.status != AgentStatus::Idle
            || agent.limit_wait.is_some()
            || agent.archived.is_some()
            || agent.looking
            || agent.base_commit.is_empty()
            || agent.check.failures > 0
        {
            return;
        }
        // On hold, it takes this step once it's back.
        if self.leaves_step(id) {
            return;
        }
        // Its stack changes its branch first, which said what got in the way if it couldn't.
        if !agent.restack.is_empty() || self.waits_for_workers(&agent) {
            return;
        }
        let Ok(project) = self.project(&agent.project_id) else { return };
        let (worktree, base) = (agent.worktree.clone(), agent.base_commit.clone());
        let Ok(Some((files, base_files))) = tokio::task::spawn_blocking(move || {
            let files = git::fingerprint(&worktree).ok()?;
            Some((files, git::run(&worktree, &["rev-parse", &format!("{base}^{{tree}}")]).ok()?.trim().to_string()))
        })
        .await
        else {
            return;
        };
        // Nothing to merge yet: it answered without changing anything.
        if files == base_files {
            return;
        }

        // The check passed before the user's last edit, if at all: it looks at the files again, and
        // moves merging on when it passes.
        if agent.check.edited
            && let Some(command) = self.check_command(id)
        {
            let Some(_finishing) = self.start_finishing(id) else { return };
            let starts = |saved: &mut super::Saved| {
                let starts = saved.agent.status == AgentStatus::Idle && saved.agent.limit_wait.is_none() && saved.agent.merge_when_ready.on;
                if starts {
                    saved.agent.status = AgentStatus::Working;
                }
                starts
            };
            if self.change(id, false, starts).unwrap_or(false) {
                self.check_after_turn(id, command);
                self.emit_agent(id);
                self.host.attention_changed();
            }
            return;
        }

        if wish.review && wish.approved.as_ref() != Some(&files) {
            let looking = wish
                .reviewer
                .as_deref()
                .and_then(|reviewer| self.agent(reviewer).ok())
                // Waiting for room to start, or on a question, it's still looking; done, until
                // `reviewed` took its verdict, which forgets it.
                .is_some_and(|reviewer| reviewer.status != AgentStatus::Failed);
            // A review the user started is still running, and only one runs at a time: when it
            // ends, `review_over` moves merging on.
            if looking || self.is_being_reviewed(id) {
                return;
            }
            match self.start_review(id) {
                Ok(reviewer) => {
                    let reviewer = reviewer.agent.id;
                    let _ = self.update(id, |saved| {
                        let wish = &mut saved.agent.merge_when_ready;
                        wish.reviewer = Some(reviewer.clone());
                        wish.reviewing = Some(files);
                    });
                    // One that couldn't start failed before the task knew it was its reviewer:
                    // looked at after noting it, so a failure is seen here or by `review_failed`.
                    if self.agent(&reviewer).is_ok_and(|reviewer| reviewer.status == AgentStatus::Failed) {
                        self.review_failed(&reviewer);
                        return;
                    }
                    self.say(id, "A reviewer looks at the changes before Vixen merges them.", false);
                }
                // The user started one since the check above: wait for it as above.
                Err(_) if self.is_being_reviewed(id) || self.leaves_step(id) => {}
                Err(error) => self.give_up(id, &format!("Vixen couldn't start a reviewer: {error}")),
            }
            return;
        }

        // Rewritten since, as when the task below it was squashed, the same files are in new commits
        // the pull request doesn't have yet.
        if git::has_remote(&project.path) && wish.pushed.as_ref() == Some(&files) && agent.restack.replaces.is_none() {
            return;
        }
        // From here on nothing starts the task, and it's looked at again: a message may have
        // started a turn, or the user edited a file, while the fingerprint was taken. Such an edit
        // asks for this step again itself, or does so once the user switches merging back on.
        let Some(_finishing) = self.start_finishing(id) else { return };
        let unchecked = |now: &Agent| now.check.edited && self.check_command(id).is_some();
        let still = self
            .agent(id)
            .is_ok_and(|now| now.status == AgentStatus::Idle && now.limit_wait.is_none() && now.merge_when_ready.on && !now.merge_when_ready.unfinished && !unchecked(&now));
        let worktree = agent.worktree.clone();
        let now = tokio::task::spawn_blocking(move || git::fingerprint(&worktree).ok()).await.ok().flatten();
        if !still || now.as_ref() != Some(&files) || self.leaves_step(id) {
            return;
        }

        if git::has_remote(&project.path) {
            if !self.options.lock().unwrap().watch_pull_requests {
                self.give_up(id, "Vixen merges a pull request once it watches it. Turn on watching pull requests in Settings.");
                return;
            }
            match Box::pin(self.open_pull_request_held(id, "")).await {
                Ok(_) => {
                    // The project's commit hooks may have changed the files, as a formatter does: what counts is what was pushed.
                    let worktree = agent.worktree.clone();
                    let tree = tokio::task::spawn_blocking(move || git::run(&worktree, &["rev-parse", "HEAD^{tree}"]).ok()).await.ok().flatten();
                    let pushed = tree.map_or_else(|| files.clone(), |tree| tree.trim().to_string());
                    let reviewed_again = wish.review && pushed != files;
                    let _ = self.update(id, |saved| {
                        saved.agent.merge_when_ready.pushed = Some(pushed);
                        saved.agent.merge_when_ready.quiet_head = None;
                    });
                    if reviewed_again {
                        self.say(id, "A commit hook changed the files after their review, so a reviewer looks at them again.", false);
                        self.advance_soon(id);
                        return;
                    }
                    self.say(id, "Vixen merges the pull request once its checks pass.", false);
                }
                // Stopped already, as its pull request was found merged or closed meanwhile.
                Err(_) if !self.agent(id).is_ok_and(|agent| agent.merge_when_ready.on) => {}
                Err(error) => self.give_up(id, &format!("Vixen couldn't push to a pull request: {error}")),
            }
            return;
        }

        let title = agent.title.clone();
        // Only the files checked and reviewed above, also once the message is written.
        match Box::pin(self.merge_finishing(id, "", Some(files))).await {
            Ok(summary) => self.host.notify(Alert::Finished, &title, &format!("Merged on its own. {summary}")),
            Err(error) => self.give_up(id, &format!("Vixen couldn't merge it: {error}")),
        }
    }

    /// A reviewer that merging when ready started finished: approve, or send its review back.
    async fn reviewed(self: &Arc<Self>, reviewer: &str) {
        let Ok(review) = self.agent(reviewer) else { return };
        let Some(author) = review.parent_id.clone() else { return };
        let Ok(task) = self.agent(&author) else { return };
        // Its verdict is taken once the task is back from hold.
        if self.leaves_step(&author) {
            return;
        }
        if task.merge_when_ready.reviewer.as_deref() != Some(reviewer) || !task.merge_when_ready.on {
            self.review_over(&author, reviewer);
            return;
        }
        let said = self.last_message(reviewer).unwrap_or_default();
        if verdict(&said) == Some(true) {
            // Only what it was given: changes made while it looked need a review of their own.
            let _ = self.update(&author, |saved| {
                let wish = &mut saved.agent.merge_when_ready;
                wish.approved = wish.reviewing.take();
                wish.reviewer = None;
            });
            self.say(&author, "The reviewer approved the changes.", false);
            self.advance(&author).await;
            return;
        }
        let most = self.options.lock().unwrap().review_rounds;
        let rounds = self
            .update(&author, |saved| {
                let wish = &mut saved.agent.merge_when_ready;
                wish.rounds += 1;
                wish.reviewer = None;
                wish.reviewing = None;
                wish.rounds
            })
            .unwrap_or(most);
        if rounds >= most {
            let times = if rounds == 1 { "once".to_string() } else { format!("{rounds} times") };
            self.give_up(&author, &format!("The reviewer asked for changes {times}. Merging is over to you."));
            return;
        }
        if let Err(error) = self.pass_review(reviewer, Sender::ByItself) {
            // Put on hold just now: the verdict is taken again once it's back.
            if error == hold::HELD {
                let _ = self.update(&author, |saved| {
                    let wish = &mut saved.agent.merge_when_ready;
                    wish.rounds = wish.rounds.saturating_sub(1);
                    wish.reviewer = Some(reviewer.to_string());
                });
                // Back already: nothing else would take it.
                if !self.leaves_step(&author) {
                    self.ready(reviewer);
                }
                return;
            }
            self.give_up(&author, &format!("Vixen couldn't pass the review on: {error}"));
        }
    }

    /// A reviewer's turn ended with an error, or it stopped: a task waiting on it to merge
    /// would wait for ever, so merging is left to the user.
    pub(super) fn review_failed(&self, reviewer: &str) {
        let Ok(review) = self.agent(reviewer) else { return };
        let Some(author) = review.parent_id.as_deref().filter(|_| review.role == Role::Reviewer) else { return };
        let waiting = self.with_agent(author, |saved| saved.agent.merge_when_ready.on && saved.agent.merge_when_ready.reviewer.as_deref() == Some(reviewer)).unwrap_or(false);
        if waiting {
            let _ = self.update(author, |saved| {
                saved.agent.merge_when_ready.reviewer = None;
                saved.agent.merge_when_ready.reviewing = None;
            });
            self.give_up(author, "The reviewer stopped with an error. Merging is over to you.");
        } else {
            self.review_over(author, reviewer);
        }
    }

    /// A review that merging when ready didn't start has ended. Merging waited for it, since
    /// an agent has one running reviewer at most, and can start its own review now.
    fn review_over(&self, author: &str, reviewer: &str) {
        let waiting = self.with_agent(author, |saved| saved.agent.merge_when_ready.on && saved.agent.merge_when_ready.reviewer.as_deref() != Some(reviewer)).unwrap_or(false);
        if waiting {
            self.advance_soon(author);
        }
    }

    /// A pull request of a task that merges when ready, as the watcher just saw it: merge it
    /// once its checks are green and it holds what the task has now. True when it was merged.
    pub(super) async fn merge_if_green(self: &Arc<Self>, id: &str, url: &str, view: &Value) -> bool {
        // Nothing starts the task while it's checked, merged and archived.
        let Some(finishing) = self.start_finishing(id) else { return false };
        let Ok(agent) = self.agent(id) else { return false };
        let wish = agent.merge_when_ready.clone();
        if !wish.on || agent.status != AgentStatus::Idle || agent.limit_wait.is_some() || self.is_on_hold(id) || wish.pushed.is_none() || view["state"] != "OPEN" {
            return false;
        }
        // Until its branch changed as its stack asks, the pull request may still hold a
        // discarded or squashed task's commits.
        if !agent.restack.is_empty() || self.is_settling(id) || self.waits_for_workers(&agent) {
            return false;
        }
        // Vixen rewrote its branch and hasn't pushed that yet: the old commits there aren't someone else's.
        if agent.restack.replaces.is_some() {
            drop(finishing);
            self.advance_soon(id);
            return false;
        }
        // GitHub took the merge already, and does it later: the watcher sees it merged.
        if agent.pull_request_watch.merge_sent {
            return false;
        }
        // Right after a push or another merge, GitHub hasn't worked out yet whether it conflicts.
        if view["mergeable"] == "UNKNOWN" {
            return false;
        }
        let quiet_head = wish.quiet_head.as_deref().filter(|_| self.has_no_checks(&agent));
        let verdict = checks(view, quiet_head);
        if wish.blocked.is_some() && !matches!(verdict, Checks::Blocked(_)) {
            let _ = self.change(id, true, |saved| saved.agent.merge_when_ready.blocked = None);
        }
        match verdict {
            Checks::Wait => return false,
            Checks::NoneYet(head) => {
                let _ = self.change(id, true, |saved| saved.agent.merge_when_ready.quiet_head = Some(head));
                return false;
            }
            Checks::Blocked(why) => {
                // Said once: it may take a person a while.
                if wish.blocked.as_ref() != Some(&why) {
                    let _ = self.change(id, true, |saved| saved.agent.merge_when_ready.blocked = Some(why.clone()));
                    self.say(id, &why, false);
                    self.host.notify(Alert::Stopped, &agent.title, &why);
                }
                return false;
            }
            Checks::Green => {}
        }
        // Only what was pushed: the agent may have changed more since.
        let worktree = agent.worktree.clone();
        let files = tokio::task::spawn_blocking(move || git::fingerprint(&worktree).ok()).await.ok().flatten();
        if files != wish.pushed || (wish.review && wish.approved != wish.pushed) {
            return false;
        }
        // Only what Vixen pushed: commits from elsewhere, such as GitHub's Update branch, weren't
        // reviewed or checked here.
        let head = view["headRefOid"].as_str().unwrap_or_default().to_string();
        let worktree = agent.worktree.clone();
        let ours = tokio::task::spawn_blocking(move || git::run(&worktree, &["rev-parse", "HEAD"]).ok()).await.ok().flatten();
        if head.is_empty() || ours.as_deref().map(str::trim) != Some(head.as_str()) {
            self.give_up(id, "The pull request has commits Vixen didn't push, so it stopped merging it on its own. Look at it on GitHub, and merge it there.");
            return false;
        }
        let (method, place) = match self.merge_method(&agent.project_id) {
            Ok(picked) => picked,
            Err(error) => {
                self.give_up(id, &format!("Vixen couldn't merge the pull request: {error}"));
                return false;
            }
        };
        let launch = self.launch.clone();
        let target = url.to_string();
        let merged =
            tokio::task::spawn_blocking(move || pull_request::merge_and_look(launch.wait(), &target, &head, method)).await.map_err(|e| e.to_string()).and_then(|merged| merged);
        match merged {
            // Queued, or GitHub can't tell yet: the task stays as it is until it's really merged.
            Ok(Merging::Sent) => {
                let _ = self.note_quietly(id, |saved| saved.agent.pull_request_watch.merge_sent = true);
                self.follow_pull_request(id);
                self.say(id, "GitHub took the merge, and does it once it's the pull request's turn. If it doesn't, refresh the pull request to have Vixen ask again.", false);
                false
            }
            Ok(Merging::Done { kept }) => {
                self.merged_here(&agent, kept, format!("Merged the pull request on its own: {url}"));
                self.host.notify(Alert::Finished, &agent.title, "Its pull request was merged on its own.");
                // Its work is in: the worktree, app and database go, and the conversation stays
                // in the archive unless the user doesn't keep merged tasks.
                let archive = self.options.lock().unwrap().archive_merged;
                let left = if archive {
                    Box::pin(self.archive_held(id)).await
                } else {
                    // The merge has nothing of what's only in a repository inside the worktree.
                    let (worktree, base) = (agent.worktree.clone(), agent.base_commit.clone());
                    match tokio::task::spawn_blocking(move || git::check_submodules(&worktree, &base)).await.map_err(|e| e.to_string()).and_then(|checked| checked) {
                        Ok(()) => Box::pin(self.discard_with_children(id)).await,
                        Err(error) => Err(error),
                    }
                };
                if let Err(error) = left {
                    self.say(id, &format!("The pull request was merged, but Vixen couldn't put the task away: {error}"), true);
                }
                true
            }
            // It or its base was pushed to since it was looked at: the next look sees what changed.
            Err(error) if ["head branch was modified", "base branch was modified"].iter().any(|moved| error.to_lowercase().contains(moved)) => false,
            Err(error) => {
                self.give_up(id, &format!("Vixen couldn't merge the pull request: {}", method.explain(&error, &place, "turn on Merge When Ready again")));
                false
            }
        }
    }

    /// A lead's workers' work isn't in its branch yet: merging it waits until they're merged or
    /// discarded, which is said once.
    fn waits_for_workers(&self, lead: &Agent) -> bool {
        let waits = self.children(&lead.id).iter().any(|child| child.role == Role::Worker);
        let said = lead.merge_when_ready.blocked.as_deref() == Some(WAITS_FOR_WORKERS);
        if waits && !said {
            let _ = self.change(&lead.id, true, |saved| saved.agent.merge_when_ready.blocked = Some(WAITS_FOR_WORKERS.into()));
            self.say(&lead.id, WAITS_FOR_WORKERS, false);
        } else if !waits && said {
            let _ = self.change(&lead.id, true, |saved| saved.agent.merge_when_ready.blocked = None);
        }
        waits
    }

    /// A worker of `lead` was discarded: a lead that only waited on its workers merges now.
    pub(super) fn worker_left(&self, lead: &str) {
        let waiting = self.agent(lead).is_ok_and(|lead| lead.merge_when_ready.on && lead.merge_when_ready.blocked.as_deref() == Some(WAITS_FOR_WORKERS));
        if waiting && !self.children(lead).iter().any(|child| child.role == Role::Worker) {
            self.ready(lead);
        }
    }

    /// Stop merging on its own, and say why in the conversation and a notification.
    pub(super) fn give_up(&self, id: &str, why: &str) {
        // In one go: whoever sees it stopped sees why.
        if let Ok(index) = self.update(id, |saved| {
            saved.agent.merge_when_ready.on = false;
            saved.transcript.push(Entry::Notice { text: why.to_string(), is_error: true })
        }) {
            self.emit_entry(id, index);
        }
        if let Ok(title) = self.with_agent(id, |saved| saved.agent.title.clone()) {
            self.host.notify(Alert::Stopped, &title, why);
        }
        self.needs_a_look(id);
        self.emit_agent(id);
    }

    /// Say in the conversation how merging goes, and show the task as it is now.
    fn say(&self, id: &str, text: &str, is_error: bool) {
        if let Ok(index) = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: text.to_string(), is_error })) {
            self.emit_entry(id, index);
        }
        self.emit_agent(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reviews_last_line_says_whether_it_is_ready_to_merge() {
        assert_eq!(verdict("Looks good.\n\nVerdict: ready to merge"), Some(true));
        assert_eq!(verdict("1. A bug.\n\n**Verdict: needs changes**"), Some(false));
        assert_eq!(verdict("Verdict: not ready to merge\n"), Some(false));
        assert_eq!(verdict("It's ready to merge."), None, "only the verdict line counts");
        assert_eq!(verdict("**Verdict:** Ready to merge."), Some(true));
        assert_eq!(verdict("Verdict: isn't ready to merge"), Some(false));
        assert_eq!(verdict("Verdict: almost ready to merge"), Some(false));
        assert_eq!(verdict("Verdict: ready to merge after one fix"), Some(false));
        assert_eq!(verdict(""), None);
    }

    #[test]
    fn a_pull_request_is_green_once_every_check_passed_and_nobody_asked_for_changes() {
        let view = |rollup: Value, decision: &str| json!({ "state": "OPEN", "headRefOid": "abc", "statusCheckRollup": rollup, "reviewDecision": decision });
        let passed =
            json!([{"name": "tests", "status": "COMPLETED", "conclusion": "SUCCESS"}, {"context": "ci/legacy", "state": "SUCCESS"}, {"name": "docs", "conclusion": "SKIPPED"}]);
        assert_eq!(checks(&view(passed.clone(), ""), None), Checks::Green);
        assert_eq!(checks(&view(passed.clone(), "CHANGES_REQUESTED"), None), Checks::Wait);
        assert!(matches!(checks(&view(passed, "REVIEW_REQUIRED"), None), Checks::Blocked(why) if why.contains("approve the pull request")));
        let cancelled = checks(&view(json!([{"name": "tests", "status": "COMPLETED", "conclusion": "CANCELLED"}]), "APPROVED"), None);
        assert!(matches!(&cancelled, Checks::Blocked(why) if why.contains("“tests”")), "{cancelled:?}");
        assert_eq!(checks(&view(json!([{"name": "tests", "status": "IN_PROGRESS", "conclusion": ""}]), "APPROVED"), None), Checks::Wait, "still running");
        assert_eq!(checks(&view(json!([{"name": "tests", "conclusion": "FAILURE"}]), ""), None), Checks::Wait);

        // Cancelled for a newer run of the same check: only that one counts. A failed one always does.
        let twice = |old: &str, new: &str, workflow: &str| {
            json!([
                {"name": "tests", "workflowName": "CI", "conclusion": old, "startedAt": "2026-12-26T10:00:00Z"},
                {"name": "tests", "workflowName": workflow, "conclusion": new, "startedAt": "2026-12-26T10:01:00Z"},
            ])
        };
        assert_eq!(checks(&view(twice("CANCELLED", "SUCCESS", "CI"), ""), None), Checks::Green);
        assert_eq!(checks(&view(twice("CANCELLED", "", "CI"), ""), None), Checks::Wait);
        assert_eq!(checks(&view(twice("FAILURE", "SUCCESS", "CI"), ""), None), Checks::Wait);
        assert!(matches!(checks(&view(twice("SUCCESS", "CANCELLED", "CI"), ""), None), Checks::Blocked(_)));
        assert!(matches!(checks(&view(twice("CANCELLED", "SUCCESS", "Nightly"), ""), None), Checks::Blocked(_)), "another workflow's");

        // No checks: maybe none start, maybe they haven't yet. Seen twice on one commit, there are none.
        assert_eq!(checks(&view(json!([]), ""), None), Checks::NoneYet("abc".into()));
        assert_eq!(checks(&view(json!([]), ""), Some("abc")), Checks::Green);
        assert_eq!(checks(&view(json!([]), ""), Some("older")), Checks::NoneYet("abc".into()));
    }

    #[test]
    fn tasks_saved_before_merging_when_ready_load_with_it_off() {
        let wish: MergeWhenReady = serde_json::from_str("{}").unwrap();
        assert!(!wish.on && !wish.review && wish.rounds == 0);
    }
}

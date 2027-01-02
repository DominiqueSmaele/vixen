//! Agents that work together. A lead splits its task among workers, each in a worktree
//! branched from the lead's branch, and merges their work into its own. A reviewer reads
//! another agent's changes in that agent's worktree. Finished workers are reported to their
//! lead as a message, so a lead that ended its turn wakes up to hear of them.
//!
//! At most one running reviewer per agent: no reviewer starts while another of the same agent
//! is being set up, at work, queued or waiting for the user. Once that one is done, failed,
//! discarded or archived, the next round may start.

use super::{
    Agent, AgentEnv, AgentManager, AgentStatus, AgentView, Arc, Entry, Input, ModelChoice, Picks, Project, Role, RunState, Saved, Sender, Serialize, Stamp, Tokens, Transcript,
    cli, git, handoff, hold, json, new_id, review,
};

/// How much of a worker's final message a report quotes.
const REPORT_CHARS: usize = 4_000;

/// Why a second review of an agent doesn't start.
const REVIEW_RUNNING: &str = "A review of these changes is still running. Wait for it to finish, or discard it, then review again.";

/// Whether `agent` reviews `author` and isn't done yet: it's being set up, at work, waiting
/// for room to start, for the user, or for the Claude or spending limit to let it go on. A finished, failed or archived reviewer doesn't count.
fn reviews_now(agent: &Agent, author: &str) -> bool {
    agent.role == Role::Reviewer
        && agent.parent_id.as_deref() == Some(author)
        && agent.archived.is_none()
        && (agent.limit_wait.is_some() || matches!(agent.status, AgentStatus::Preparing | AgentStatus::Working | AgentStatus::Queued | AgentStatus::NeedsYou))
}

/// What a lead hears about one of its agents.
#[derive(Debug, Clone, Serialize)]
pub struct ChildView {
    pub id: String,
    pub title: String,
    pub role: Role,
    pub branch: String,
    pub status: AgentStatus,
    /// The Claude limit or the user's spending limit holds it: it goes on by itself after.
    pub waits_for_limit: bool,
    pub error: Option<String>,
    /// Its last message: for a finished turn, its report.
    pub last_message: Option<String>,
}

impl AgentManager {
    /// The agents this one started, oldest first.
    pub fn children(&self, id: &str) -> Vec<Agent> {
        let mut children: Vec<Agent> = self.agents.lock().unwrap().values().filter(|saved| saved.agent.parent_id.as_deref() == Some(id)).map(|saved| saved.agent.clone()).collect();
        children.sort_by_key(|agent| agent.created_at);
        children
    }

    /// One of `parent`'s agents, as a lead sees it. Errors for an agent that isn't its own.
    pub fn child(&self, parent: &str, id: &str) -> Result<ChildView, String> {
        let agent = self.agent(id).map_err(|_| format!("There's no agent {id}."))?;
        if agent.parent_id.as_deref() != Some(parent) {
            return Err(format!("Agent {id} isn't one you started."));
        }
        Ok(ChildView {
            last_message: self.last_message(id),
            id: agent.id,
            title: agent.title,
            role: agent.role,
            branch: agent.branch,
            status: agent.status,
            waits_for_limit: agent.limit_wait.is_some(),
            error: agent.error,
        })
    }

    /// Whether one of the agent's reviewers is still running.
    pub(super) fn is_being_reviewed(&self, id: &str) -> bool {
        self.agents.lock().unwrap().values().any(|saved| reviews_now(&saved.agent, id))
    }

    /// The agent's last message, which after a finished turn is its report.
    pub fn last_message(&self, id: &str) -> Option<String> {
        self.with_agent(id, |saved| {
            saved.transcript.entries.iter().rev().find_map(|entry| match entry {
                Entry::Assistant { text, .. } if !text.trim().is_empty() => Some(text.trim().to_string()),
                _ => None,
            })
        })
        .ok()
        .flatten()
    }

    /// The lead has heard about these agents' latest turns.
    pub fn mark_reported(&self, ids: &[String]) {
        for id in ids {
            let _ = self.change(id, true, |saved| saved.agent.unreported = false);
        }
    }

    /// The models a lead may start its agents on, by the names it picks them by: those switched
    /// on in Settings, without a coding CLI that isn't installed. None when the user has
    /// subagents run on their agent's own model.
    pub fn offered_models(&self) -> Vec<(String, ModelChoice)> {
        let models: Vec<(String, ModelChoice)> = {
            let options = self.options.lock().unwrap();
            if !options.subagents_pick_model {
                return Vec::new();
            }
            // An added provider's id means nothing to a lead; its name is what the user calls it.
            let provider =
                |id: &str| options.endpoints.get(id).map(|endpoint| endpoint.name.as_str()).or_else(|| crate::providers::kind(id).map(|kind| kind.name)).unwrap_or(id).to_string();
            options.models.iter().map(|choice| (format!("{}/{}", provider(&choice.provider), choice.model), choice.clone())).collect()
        };
        let missing: Vec<&str> = [(crate::providers::CODEX, cli::CODEX), (crate::providers::GEMINI_CLI, cli::GEMINI)]
            .into_iter()
            .filter(|(_, cli)| self.cli_path(cli.program).is_none())
            .map(|(id, _)| id)
            .collect();
        let shared = |name: &str| models.iter().filter(|(other, _)| other == name).count() > 1;
        models
            .iter()
            .filter(|(_, choice)| !missing.contains(&choice.provider.as_str()))
            // Two providers of one name, such as two accounts: only their ids tell them apart.
            .map(|(name, choice)| (if shared(name) { format!("{}/{}", choice.provider, choice.model) } else { name.clone() }, choice.clone()))
            .collect()
    }

    /// The model a lead named for one of its agents.
    fn offered_model(&self, name: &str) -> Result<ModelChoice, String> {
        let offered = self.offered_models();
        if offered.is_empty() {
            return Err("The user has your agents run on your own model. Leave model out.".into());
        }
        let names: Vec<String> = offered.iter().map(|(name, _)| name.clone()).collect();
        offered
            .into_iter()
            .find(|(offered, _)| offered == name)
            .map(|(_, choice)| choice)
            .ok_or_else(|| format!("There's no model “{name}” to start an agent on. Pick one of: {}.", names.join(", ")))
    }

    /// The model and effort an agent started by `parent` runs on: `picked`, else its parent's.
    /// An effort picked for one model may not suit another, which gets the default, as a new
    /// task does. A pick that can't run is refused, never swapped for another model.
    fn child_model(&self, parent: &Agent, picked: Option<ModelChoice>) -> Result<(Option<ModelChoice>, Option<String>), String> {
        let options = self.options_for(&parent.project_id);
        if let Some(picked) = &picked {
            options.check(picked)?;
        }
        let runs_on = |choice: Option<&ModelChoice>| (options.provider_of(choice), options.resolve(choice).1);
        Ok(match picked {
            Some(picked) if runs_on(Some(&picked)) != runs_on(parent.choice.as_ref()) => (Some(picked), None),
            _ => (parent.choice.clone(), parent.effort.clone()),
        })
    }

    /// The model picked in Settings for reviewers, if one is.
    fn reviewer_model(&self) -> Option<ModelChoice> {
        self.options.lock().unwrap().reviewer.clone()
    }

    /// Start a worker, or a reviewer of `parent`'s changes, on `task`, on the `model` its lead
    /// named or else the usual one. For leads, through their tools.
    pub fn spawn(self: &Arc<Self>, parent: &str, task: &str, reviewer: bool, model: Option<&str>) -> Result<AgentView, String> {
        let lead = self.agent(parent)?;
        if matches!(lead.role, Role::Worker | Role::Reviewer) {
            return Err("Only an agent the user started can start agents of its own.".into());
        }
        if lead.base_commit.is_empty() {
            return Err("Your worktree isn't set up yet.".into());
        }
        let picked = match model {
            Some(name) => Some(self.offered_model(name)?),
            None if reviewer => self.reviewer_model(),
            None => None,
        };
        let (choice, effort) = self.child_model(&lead, picked)?;
        let picks = Picks {
            choice,
            effort,
            permission_mode: lead.permission_mode.clone(),
            base_branch: Some(lead.branch.clone()),
            lead: false,
            after: None,
            stacked_on: None,
            images: Vec::new(),
            files: Vec::new(),
            own_words: None,
            started_by: None,
            existing: None,
            reads_issue: super::tickets::Reading::default(),
            issue: None,
        };
        let role = if reviewer { Role::Reviewer } else { Role::Worker };
        self.create_agent(&lead.project_id, task, picks, Some(&lead), role, true)
    }

    /// Start a task of its own for part of what the user asked `from`, an agent the user
    /// started: in the same project, from the same base branch, on the same model and mode.
    pub fn start_task(self: &Arc<Self>, from: &str, prompt: &str) -> Result<AgentView, String> {
        let agent = self.agent(from)?;
        if !matches!(agent.role, Role::Solo | Role::Lead) {
            return Err("Only an agent the user started can start tasks.".into());
        }
        if agent.archived.is_some() {
            return Err(super::ARCHIVED.into());
        }
        let picks = Picks {
            choice: agent.choice.clone(),
            effort: agent.effort.clone(),
            permission_mode: agent.permission_mode.clone(),
            base_branch: Some(agent.base_branch.clone()),
            started_by: Some(agent.id.clone()),
            ..Picks::default()
        };
        self.create_picked(&agent.project_id, prompt, picks)
    }

    /// Have another agent review this one's changes. Its review is for the user, who can pass it on.
    /// A task on hold comes back for it.
    pub fn review(self: &Arc<Self>, id: &str) -> Result<AgentView, String> {
        self.take_off_hold(id)?;
        self.start_review(id)
    }

    /// `review`, for merging when ready too: refused while the task is on hold.
    pub(super) fn start_review(self: &Arc<Self>, id: &str) -> Result<AgentView, String> {
        let author = self.agent(id)?;
        if author.role == Role::Reviewer {
            return Err("That's a reviewer already.".into());
        }
        if author.archived.is_some() {
            return Err(super::ARCHIVED.into());
        }
        if author.base_commit.is_empty() {
            return Err("The agent is still being set up.".into());
        }
        if matches!(author.status, AgentStatus::Working | AgentStatus::NeedsYou) {
            return Err("The agent is still working. Review it once it's done.".into());
        }
        // Before the snapshot below; `create_reviewer` checks again, where it counts.
        if self.is_being_reviewed(id) {
            return Err(REVIEW_RUNNING.into());
        }
        let (choice, effort) = self.child_model(&author, self.reviewer_model())?;
        let picks = Picks { choice, effort, ..Picks::default() };
        let rounds = self.with_agent(id, |saved| review::rounds(&saved.transcript, &saved.agent.checkpoints))?;
        // Only needed to point a later round at what changed since the last one.
        let now = if rounds.is_empty() { None } else { self.snapshot(id) };
        self.create_agent(&author.project_id, &review::task(&rounds, now.as_deref()), picks, Some(&author), Role::Reviewer, false)
    }

    /// Hand a reviewer's review to the agent it reviewed, to act on.
    pub fn send_review(self: &Arc<Self>, id: &str) -> Result<(), String> {
        self.pass_review(id, Sender::Vixen)
    }

    pub(super) fn pass_review(self: &Arc<Self>, id: &str, sender: Sender) -> Result<(), String> {
        let reviewer = self.agent(id)?;
        let author = reviewer.parent_id.filter(|_| reviewer.role == Role::Reviewer).ok_or("That agent isn't a reviewer.")?;
        let review = self.last_message(id).ok_or("The reviewer hasn't written a review yet.")?;
        self.send_message(&author, &review::handoff(&review), super::attachments::Along::default(), sender)
    }

    /// A reviewer works in its author's worktree, on its branch, from the same base.
    pub(super) fn create_reviewer(
        self: &Arc<Self>,
        project: &Project,
        prompt: &str,
        author: &Agent,
        choice: Option<ModelChoice>,
        effort: Option<String>,
        reports: bool,
    ) -> Result<AgentView, String> {
        let now = Stamp::now();
        let agent = Agent {
            id: new_id(),
            side_of: None,
            started_by: None,
            parent_id: Some(author.id.clone()),
            forked_from: None,
            session_fork: None,
            last_message: None,
            role: Role::Reviewer,
            reports,
            unreported: false,
            after: None,
            project_id: project.id.clone(),
            title: format!("Review: {}", author.title),
            named_by_user: false,
            pinned: false,
            on_hold: None,
            branch: author.branch.clone(),
            worktree: author.worktree.clone(),
            base_branch: author.base_branch.clone(),
            start_from: None,
            existing_branch: false,
            base_commit: author.base_commit.clone(),
            session_id: None,
            status: AgentStatus::Working,
            error: None,
            cost_usd: 0.0,
            tokens: Tokens::default(),
            context: None,
            code_map_saved: super::spending::CodeMapSaved::default(),
            unseen: false,
            archived: None,
            restoring: None,
            choice,
            model: None,
            session_runtime: None,
            effort,
            permission_mode: author.permission_mode.clone(),
            pull_request: None,
            env: AgentEnv::default(),
            changed_files: Vec::new(),
            behind: 0,
            base_files: Vec::new(),
            snapshot: String::new(),
            base_conflicts: None,
            newest_base: String::new(),
            conflicts: std::collections::BTreeMap::new(),
            told_conflicts: std::collections::BTreeMap::new(),
            checkpoints: Vec::new(),
            ratings: Vec::new(),
            writers: Vec::new(),
            instruction_offer: None,
            note: None,
            interrupted: false,
            continuing: None,
            limit_wait: None,
            claude_account: author.claude_account.clone(),
            account_move: None,
            looking: false,
            // A reviewer spends too, on every round merging when ready starts: it keeps to the limit other agents get.
            budget_usd: self.options_for(&project.id).budget_usd,
            pull_request_watch: super::pull_request::Watch::default(),
            merged: false,
            closes: None,
            reads_issue: super::tickets::Reading::default(),
            issue: None,
            check: super::check::CheckState::default(),
            merge_when_ready: super::auto_merge::MergeWhenReady::default(),
            stacked_on: None,
            restack: super::stack::Owed::default(),
            created_at: now,
            updated_at: now,
        };
        let id = agent.id.clone();
        let mut transcript = Transcript::default();
        transcript.push(Entry::User { text: prompt.to_string(), images: Vec::new(), files: Vec::new(), typed_by_user: Some(false) });
        let saved = Saved {
            agent,
            transcript,
            savings: super::savings::Savings::default(),
            claude_total: None,
            background: None,
            held_back: super::total_limit::HeldBack::default(),
            viewed: std::collections::BTreeMap::new(),
            subagents: Vec::new(),
            own_words: std::collections::BTreeMap::new(),
            follow_ups: 0,
        };
        let created = self.view(&saved, RunState::default());
        {
            // Checked and added under one lock, so two quick requests can't both start a reviewer.
            let mut agents = self.agents.lock().unwrap();
            if agents.values().any(|other| reviews_now(&other.agent, &author.id)) {
                return Err(REVIEW_RUNNING.into());
            }
            if hold::is_held(&agents, &author.id) {
                return Err(hold::HELD.into());
            }
            // Saved under the lock too, as `change` saves: a change made right after it is added
            // is then never overwritten on disk by this first version.
            self.persist(&saved);
            agents.insert(id.clone(), saved);
        }
        self.host.emit("agent-changed", json!(created));
        if !self.hold_first(&id, prompt) {
            let (reviewer, first, start) = (id.clone(), prompt.to_string(), super::new_token());
            // Until it has them, in case it doesn't start: it still hears what to review once it does.
            let unheard = super::total_limit::Unheard { start, text: first.clone(), images: Vec::new(), files: Vec::new() };
            let _ = self.change(&id, false, |saved| saved.held_back.unheard = vec![unheard]);
            let give = move |manager: &Arc<Self>| {
                manager.heard(&reviewer, start);
                manager.emit_agent(&reviewer);
                manager.write(&reviewer, Input::User(first.into()));
            };
            if let Err(error) = self.start_then(&id, Box::new(give)) {
                self.fail(&id, error);
            }
        }
        self.agent(&id).map(|agent| AgentView { agent, ..created })
    }

    /// A lead can't be merged while its workers still have work it hasn't taken.
    pub(super) async fn clear_children_for_merge(&self, id: &str) -> Result<(), String> {
        let children = self.children(id);
        if let Some(worker) = children.iter().find(|child| child.role == Role::Worker) {
            if worker.archived.is_some() {
                return Err(format!("Its worker “{}” is in the archive. Restore and merge it, or delete it, first.", worker.title));
            }
            return Err(format!("“{}” is still open. Merge or discard its workers first.", worker.title));
        }
        for reviewer in children {
            self.discard(&reviewer.id).await?;
        }
        Ok(())
    }

    /// Commit a worker's work and merge its branch into its lead's, in the lead's worktree.
    pub(super) async fn merge_into_parent(&self, id: &str, message: &str, reviewed: Option<String>) -> Result<String, String> {
        let worker = self.agent(id)?;
        let lead = self.agent(worker.parent_id.as_deref().ok_or("This worker has no lead.")?).map_err(|_| "Its lead is gone.".to_string())?;
        self.merge_into(id, &lead, message, reviewed).await
    }

    /// Commit an agent's work and merge its branch into another agent's, in that agent's worktree:
    /// a worker's into its lead's, a stacked task's into the one it builds on. With `reviewed`,
    /// only while its files are still those (`git::fingerprint`).
    pub(super) async fn merge_into(&self, id: &str, lead: &Agent, message: &str, reviewed: Option<String>) -> Result<String, String> {
        let worker = self.agent(id)?;
        let project = self.project(&worker.project_id)?;
        self.clear_children_for_merge(id).await?;
        self.kill(id);
        self.stop_dev_server(id);
        self.close_terminal(id);
        self.stop_actions(id).await;
        self.dev_server_gone(id).await;
        let message = message.to_string();
        let (repo, from, into, branch, lead_branch) = (project.path.clone(), worker.worktree.clone(), lead.worktree.clone(), worker.branch.clone(), lead.branch.clone());
        let (worktree, base_commit) = (from.clone(), worker.base_commit.clone());
        let conflict = if worker.parent_id.as_deref() == Some(lead.id.as_str()) {
            "Its branch conflicts with yours, so nothing was merged. Ask it to merge your branch into its own and resolve the conflicts, then try again.".to_string()
        } else {
            format!("This task conflicts with “{}”, which it builds on, so nothing was merged. Update it from {}, or ask its agent to, then try again.", lead.title, lead.branch)
        };
        // Another worker merged into the same lead at once waits: both merge in its worktree.
        let checkout = self.merging_into(&lead.worktree).await;
        let merged = tokio::task::spawn_blocking(move || -> Result<(), String> {
            git::check_worktree(&from, &branch)?;
            git::check_submodules(&from, &base_commit)?;
            git::check_worktree(&into, &lead_branch)?;
            let committed = git::commit_reviewed(&from, &message, reviewed.as_deref())?;
            let tip = git::run(&from, &["rev-parse", "HEAD"])?.trim().to_string();
            if let Err(error) = git::take_in(&into, &branch) {
                let _ = git::run(&into, &["merge", "--abort"]);
                // Not merged: the commit made for it goes again, so the work is as it was.
                let kept = committed.then(|| git::uncommit(&from, &tip, &branch)).flatten();
                return Err(kept.map_or_else(|| format!("{conflict}\n\n{error}"), |kept| format!("{conflict} {kept}\n\n{error}")));
            }
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?;
        drop(checkout);
        let outcome = match merged {
            Ok(()) => {
                let teardown = self.run_teardown_scripts(id).await;
                let branch = worker.branch.clone();
                let leaving = worker.id.clone();
                let removed = tokio::task::spawn_blocking(move || {
                    git::drop_checkpoints(&repo, &leaving);
                    git::remove_worktree(&repo, &worktree, &branch)
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|removed| removed);
                // The work is merged already: a folder left behind is only a warning.
                let left = removed.err().map(|error| super::worktree_left(&worker.worktree, &error));
                let warnings: Vec<String> = teardown.into_iter().chain(left).collect();
                Ok((!warnings.is_empty()).then(|| warnings.join(" ")))
            }
            Err(error) => Err(error),
        };

        match outcome {
            Ok(teardown) => {
                let merged = format!("Merged “{}” into {}.", worker.title, lead.branch);
                let summary = match teardown {
                    Some(warning) => format!("{merged} {warning}"),
                    None => merged,
                };
                let index = self.update(&lead.id, |saved| saved.transcript.push(Entry::Notice { text: summary.clone(), is_error: false }))?;
                self.emit_entry(&lead.id, index);
                self.release(id).await;
                self.followers_go(id);
                self.ended(&worker, true);
                self.leave_merged(id);
                self.refresh_project(&project.id);
                Ok(summary)
            }
            Err(error) => {
                let index = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: format!("Merge failed: {error}"), is_error: true }))?;
                self.emit_entry(id, index);
                Err(error)
            }
        }
    }

    /// After an agent's turn: tell its lead if the lead is free to hear it, and tell the agent
    /// itself what its own agents finished while it was busy.
    pub(super) fn report_after_turn(&self, id: &str) {
        self.fix_over(id);
        let Ok(agent) = self.agent(id) else { return };
        if let Some(parent) = agent.parent_id.as_deref().filter(|_| agent.unreported) {
            self.report_to(parent);
        }
        self.report_to(id);
    }

    /// `report_to`, in the background: what kept a lead from hearing of its agents is over.
    pub(super) fn report_soon(&self, lead: &str) {
        let Some(this) = self.this.upgrade() else { return };
        let lead = lead.to_string();
        tauri::async_runtime::spawn(async move { this.report_to(&lead) });
    }

    fn report_to(&self, parent: &str) {
        let Ok(lead) = self.agent(parent) else { return };
        if lead.status != AgentStatus::Idle || lead.limit_wait.is_some() || self.is_on_hold(parent) || self.is_settling(parent) || self.git_work_on(parent).is_some() {
            // Busy, on hold, changed with git, or stopped at a limit: it hears of them when that's over, unless it looks itself first.
            return;
        }
        // It spent its own limit: it hears of them once the user allows it more.
        let spent = || self.allowance(parent).is_some_and(|(budget, spent)| spent >= budget);
        if spent() {
            return;
        }
        // Each is claimed as it's looked at: of two that look at once, one tells the lead.
        let claim = |child: &Agent| self.change(&child.id, true, |saved| std::mem::take(&mut saved.agent.unreported)).unwrap_or(false);
        let finished: Vec<Agent> = self.children(parent).into_iter().filter(|child| child.unreported && claim(child)).collect();
        if finished.is_empty() {
            return;
        }
        let reports: Vec<String> = finished.iter().map(|child| self.report(child)).collect();
        let Some(this) = self.this.upgrade() else { return };
        // Put on hold just now, a git step began, or it spent its limit: it hears of them once that's over.
        if this
            .send_message(parent, &reports.join("\n\n---\n\n"), super::attachments::Along::default(), Sender::ByItself)
            .is_err_and(|error| super::waits_for_vixen(&error) || spent())
        {
            for child in &finished {
                let _ = self.change(&child.id, true, |saved| saved.agent.unreported = true);
            }
            // Over already, before they counted as unheard again: nothing else would tell it. One
            // that isn't leaves again at once, and hears when it's over.
            self.report_soon(parent);
        }
    }

    fn report(&self, child: &Agent) -> String {
        let kind = if child.role == Role::Reviewer { "Your reviewer" } else { "Your worker" };
        let head = match child.status {
            AgentStatus::Failed => format!("{kind} “{}” (id {}) failed: {}", child.title, child.id, child.error.as_deref().unwrap_or("no reason given")),
            AgentStatus::NeedsYou => format!("{kind} “{}” (id {}) is waiting for the user to allow something.", child.title, child.id),
            _ => format!("{kind} “{}” (id {}) finished its turn.", child.title, child.id),
        };
        let said = self.last_message(&child.id).unwrap_or_default();
        let mut message = clip(&said, REPORT_CHARS);
        if message.len() < said.len() {
            message.push_str("\n\n(Cut short: agent_read gives all of it.)");
        }
        // From git and the check, not from what the worker says about them.
        let handoff = self.handoff(&child.id, handoff::REPORT_FILES);
        let next = if child.role == Role::Reviewer {
            format!("{} Fix what blocks merging yourself or hand it to workers; of the follow-ups, fix what's quick and safe.", review::FIXING)
        } else {
            "Check its changes (agent_read gives its worktree, where its files are), then agent_merge it into your branch, send it follow-ups with agent_send, or agent_discard it."
                .to_string()
        };
        let mut parts = vec![if message.is_empty() { format!("[Vixen] {head}") } else { format!("[Vixen] {head} Its last message:\n\n{message}") }, handoff, next];
        parts.retain(|part| !part.is_empty());
        parts.join("\n\n")
    }

    /// What an agent should know about the team it's part of.
    pub(super) fn team_prompt(&self, agent: &Agent) -> String {
        let parent = agent.parent_id.as_deref().and_then(|id| self.agent(id).ok());
        match agent.role {
            Role::Solo => String::new(),
            Role::Lead => format!("\n\n{LEAD_PROMPT}"),
            Role::Worker => format!(
                "\n\nYou are a worker agent. Your lead, the agent “{}” on branch `{}`, gave you this task and merges your branch into its own when you're done. \
                 Do the whole task in this worktree. When you finish, end with a short report for the lead: what you did and why, how you checked it, and anything left open or worth knowing. Vixen adds the files you changed and the result of the project's check. \
                 Don't merge, rebase onto other branches or push unless your lead asks you to.",
                parent.as_ref().map(|lead| lead.title.as_str()).unwrap_or("?"),
                parent.as_ref().map(|lead| lead.branch.as_str()).unwrap_or(&agent.base_branch),
            ),
            Role::Reviewer => format!(
                "\n\nYou are a code reviewer, working in the worktree of the agent “{}”. Review its changes: everything that differs from commit {} (see `git diff {}` and `git status` for new files). \
                 You can't edit files, and must not change anything another way either (no git commits, no formatting runs): the author works here too. You may run tests and read code. \
                 Report problems ranked by how much they matter, each with file and line, why it's a problem and a concrete fix. Look for bugs, missed cases, security holes, missing tests and code that doesn't fit the project's style. \
                 When you find a problem, name the rule it breaks and look for other places that break it too. Skip nitpicks unless asked. \
                 {} Problems that were there before this branch are follow-ups too. \
                 List the blocking findings first, then the follow-ups. \
                 End with a last line of its own: `Verdict: ready to merge` when nothing blocks, or `Verdict: needs changes`.",
                parent.as_ref().map(|author| author.title.as_str()).unwrap_or("?"),
                agent.base_commit,
                agent.base_commit,
                review::BLOCKING,
            ),
        }
    }
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max { text.to_string() } else { format!("{}…", text.chars().take(max).collect::<String>()) }
}

const LEAD_PROMPT: &str = "You lead a team of agents. Split your task into pieces other agents can do side by side, and start a worker for each with agent_spawn: \
each gets its own worktree, branched from your branch's last commit (commit first if they need your uncommitted changes), its own app port and database. \
Give each worker a complete, self-contained task: what to change, where, how to check it, and what to leave alone. Pieces that touch different files merge without conflicts, and a piece that builds on another starts once that one is merged. \
Small or tightly coupled work is quicker done yourself. \
You're told when a worker finishes, as a message starting with [Vixen]; you can also check with agent_list and agent_wait. Read its report and check its changes, then merge it into your branch with agent_merge, \
send it follow-ups with agent_send, or throw its work away with agent_discard. When the work is merged, run the tests, and consider a reviewer (agent_spawn with reviewer set) for a second look. \
Then report to the user what was done. The user reviews and merges your branch.";

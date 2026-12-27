//! The archive: tasks put away without throwing their work away. Archiving stops the agent
//! and its app, runs the teardown, drops its database and removes its worktree folder, but
//! keeps its branch and conversation. Restoring makes a fresh worktree on the branch, sets it
//! up as for a new task, and the agent carries on with the same conversation.
//!
//! What a task hadn't committed is kept as a snapshot in git, and only the task's file says which
//! one. So that file always holds it from before the worktree goes until its files are back, and
//! says how far Vixen got (`Step`, `Restoring`) in case it closes in between.
//!
//! A task whose restore failed counts as archived from then on: the user wanted it back, so
//! clean-up (`clean_up.rs`) mustn't delete it for having been archived long ago.

use super::{Agent, AgentEnv, AgentManager, AgentStatus, AgentView, Arc, Entry, HashMap, Project, Role, RunState, Saved, Stamp, git, json, worktree_left};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// How much of an archived task's conversation the archive's search looks through.
const SEARCH_CHARS: usize = 50_000;

/// When a task was archived, and what of its work wasn't committed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
pub struct Archived {
    pub at: Stamp,
    /// A snapshot of the files it changed but hadn't committed, put back when it's restored.
    #[serde(default)]
    pub work: Option<String>,
    /// How far putting it away got. Files from before Vixen kept this say nothing: `Done`.
    #[serde(default)]
    #[ts(skip)]
    pub step: Step,
}

impl Archived {
    fn now(step: Step) -> Self {
        Self { at: Stamp::now(), work: None, step }
    }
}

/// How far putting a task in the archive got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// It's put away: a folder where its worktree was isn't Vixen's.
    #[default]
    Done,
    /// It's being stopped and its work saved. Its worktree is whole, and may hold the only copy.
    Saving,
    /// Its work is saved, so a folder where its worktree goes is a leftover: of taking the
    /// worktree away, or of a restore Vixen closed during.
    Clearing,
}

/// A task on its way out of the archive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Restoring {
    /// How it was archived, to put it back so when its worktree can't be made.
    pub archived: Archived,
    /// Its files are in its worktree again: from here on that holds its work.
    #[serde(default)]
    pub files_back: bool,
}

/// An archived task as the archive list shows it. Also the "agent-archived" event.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ArchivedTask {
    #[serde(flatten)]
    pub agent: super::Agent,
    /// What was said in its conversation, the user's messages and the agent's replies, to search.
    pub text: String,
    /// Its branch is still there, so it can have a worktree again.
    pub branch_exists: bool,
    /// A worker or reviewer that comes back with the archived task it belongs to, so the archive
    /// doesn't list it. One whose task isn't archived is listed, and restored, by itself.
    pub with_its_task: bool,
}

/// Whether `agent` is a worker or reviewer in the archive together with the task it belongs to.
pub(super) fn is_with_its_task(agents: &HashMap<String, Saved>, agent: &Agent) -> bool {
    agent.archived.is_some() && agent.parent_id.as_ref().and_then(|parent| agents.get(parent)).is_some_and(|parent| parent.agent.archived.is_some())
}

/// Whether `agent` goes into the archive by itself, as its pull request was merged on GitHub.
fn waits_to_be_archived(agent: &Agent) -> bool {
    agent.pull_request_watch.archive && agent.merged && agent.archived.is_none()
}

/// Whether archiving `agent` now would stop its work: it's busy, or goes on once the Claude limit resets.
fn has_work_going(agent: &Agent) -> bool {
    super::stack::busy(agent) || agent.limit_wait.is_some()
}

/// Put right a task Vixen closed during archiving or restoring it, as its file is read.
pub(super) fn settle_after_closing(saved: &mut Saved) {
    let (text, is_error) = if let Some(Restoring { mut archived, files_back }) = saved.agent.restoring.take() {
        saved.agent.status = AgentStatus::Idle;
        if files_back {
            ("Vixen was closed while it set this task up again. Its files are back, but its app may not be ready to run.", true)
        } else {
            if needs_worktree(&saved.agent) {
                archived.step = Step::Clearing;
            }
            archived.at = Stamp::now();
            saved.agent.archived = Some(archived);
            ("Vixen was closed before this task was restored, so it's still in the archive with all its work. Restore it again.", true)
        }
    } else if saved.agent.archived.as_ref().is_some_and(|archived| archived.step == Step::Saving) {
        saved.agent.archived = None;
        ("Vixen was closed before this task was archived, so it's still in the task list.", false)
    } else {
        return;
    };
    saved.transcript.push(Entry::Notice { text: text.into(), is_error });
}

impl AgentManager {
    /// Whether the agent is in the archive.
    pub(crate) fn is_archived(&self, id: &str) -> bool {
        self.with_agent(id, |saved| saved.agent.archived.is_some()).unwrap_or(false)
    }

    /// The archived tasks, most recently archived first. Their workers and reviewers are left
    /// out: they come back with them.
    pub fn archived(&self) -> Vec<ArchivedTask> {
        let ids: Vec<String> = {
            let agents = self.agents.lock().unwrap();
            agents.values().filter(|saved| saved.agent.archived.is_some() && !is_with_its_task(&agents, &saved.agent)).map(|saved| saved.agent.id.clone()).collect()
        };
        let mut tasks: Vec<ArchivedTask> = ids.iter().filter_map(|id| self.archived_task(id)).collect();
        tasks.sort_by(|a, b| b.agent.archived.as_ref().map(|archived| archived.at).cmp(&a.agent.archived.as_ref().map(|archived| archived.at)));
        tasks
    }

    fn archived_task(&self, id: &str) -> Option<ArchivedTask> {
        let (agent, text) = self
            .with_agent(id, |saved| {
                let mut text = String::new();
                for entry in &saved.transcript.entries {
                    if let Entry::User { text: said, .. } | Entry::Assistant { text: said, .. } = entry {
                        text.push_str(said);
                        text.push('\n');
                    }
                    if text.len() >= SEARCH_CHARS {
                        break;
                    }
                }
                (saved.agent.clone(), text.chars().take(SEARCH_CHARS).collect())
            })
            .ok()?;
        let repo = self.project(&agent.project_id).map(|project| project.path).ok();
        let branch_exists = repo.is_some_and(|repo| git::has_branch(&repo, &agent.branch));
        let with_its_task = is_with_its_task(&self.agents.lock().unwrap(), &agent);
        Some(ArchivedTask { agent, text, branch_exists, with_its_task })
    }

    /// Put a task away: stop it and its app, close its terminal, run its teardown, drop its
    /// database and remove its worktree folder. Its branch and conversation stay. Its workers
    /// and reviewers go with it. Returns a sentence to show when a teardown script failed.
    pub async fn archive(&self, id: &str) -> Result<Option<String>, String> {
        let _archiving = self.start_git_work(id, super::ARCHIVING).await?;
        self.archive_held(id).await
    }

    /// `archive`, for a caller that marked the task as having its worktree changed already.
    pub(super) async fn archive_held(&self, id: &str) -> Result<Option<String>, String> {
        let agent = self.agent(id)?;
        if agent.archived.is_some() {
            return Err("This task is archived already.".into());
        }
        match agent.role {
            Role::Reviewer => return Err("A review goes into the archive with the task it reviews. Discard it instead.".into()),
            Role::Worker => return Err("A worker goes into the archive with its lead. Merge or discard it instead.".into()),
            Role::Solo | Role::Lead => {}
        }
        // Its branch would go from under them, and they'd no longer move on when it's merged.
        if let Some(above) = self.above(id).first().and_then(|above| self.agent(above).ok()) {
            return Err(format!("“{}” builds on this task, so it can't be archived yet. Merge or discard “{}” first.", above.title, above.title));
        }
        // One in the archive already stays as it is there, with the snapshot of its work.
        let (already, children): (Vec<Agent>, Vec<Agent>) = self.children(id).into_iter().partition(|child| child.archived.is_some());
        if let Some(busy) = std::iter::once(&agent).chain(&children).find(|agent| agent.status == AgentStatus::Preparing) {
            return Err(format!("“{}” is still being set up. Archive the task once it's ready.", busy.title));
        }
        // Its workers' worktrees go too, so nothing else may change them meanwhile.
        let mut children_marked = Vec::new();
        for child in &children {
            children_marked.push(self.start_git_work(&child.id, super::ARCHIVING).await?);
        }
        let mut warnings = Vec::new();
        let mut put_away = Vec::new();
        // The lead last: until it's archived, it can still stay in the task list with its workers.
        for agent in children.iter().map(|child| child.id.as_str()).chain(std::iter::once(id)) {
            match self.put_away(agent, agent != id).await {
                Ok(warning) => {
                    warnings.extend(warning);
                    put_away.push(agent.to_string());
                }
                Err(error) => {
                    // The archive only lists a lead, and a worker only comes back with it: the
                    // ones archived already go back to the task list, where the lead stays.
                    self.bring_back(&put_away);
                    self.host.attention_changed();
                    return Err(error);
                }
            }
        }
        // Listed by themselves until now; from here on they come back with it.
        for child in &already {
            self.emit_archived(&child.id, true);
        }
        // Merged, the tasks waiting for it started already; otherwise they'd wait for ever.
        self.followers_held(id, "was archived");
        self.host.attention_changed();
        self.start_queued();
        Ok((!warnings.is_empty()).then(|| warnings.join(" ")))
    }

    /// Task `id`'s work was merged here, and its worktree, branch and database are gone: it
    /// goes into the archive with its conversation, or away for good, as the user chose. A
    /// worker is part of its lead's task, so it goes away.
    pub(super) fn leave_merged(&self, id: &str) {
        let keep = self.options.lock().unwrap().archive_merged && self.with_agent(id, |saved| saved.agent.parent_id.is_none()).unwrap_or(false);
        if !keep {
            self.forget(id);
            return;
        }
        let Ok(index) = self.update(id, |saved| {
            saved.transcript.expire_permissions();
            saved.agent.status = AgentStatus::Idle;
            saved.agent.merged = true;
            saved.agent.merge_when_ready.on = false;
            saved.agent.limit_wait = None;
            saved.held_back.let_go();
            saved.agent.continuing = None;
            saved.agent.on_hold = None;
            saved.agent.archived = Some(Archived::now(Step::Done));
            saved.agent.env = AgentEnv::default();
            saved.transcript.push(Entry::Notice { text: "Merged and archived. This conversation is kept.".into(), is_error: false })
        }) else {
            return;
        };
        self.let_go_of_sides(id, "merged");
        self.emit_entry(id, index);
        self.emit_archived(id, false);
        self.host.attention_changed();
        self.start_queued();
    }

    /// Archive the tasks whose pull request was merged on GitHub, as the user chose in Settings.
    /// One that can't go yet is looked at again next time.
    pub(super) async fn archive_merged_on_github(&self) {
        if !self.options.lock().unwrap().archive_merged_on_github {
            return;
        }
        let waiting: Vec<String> = self.agents.lock().unwrap().values().filter(|saved| waits_to_be_archived(&saved.agent)).map(|saved| saved.agent.id.clone()).collect();
        for id in waiting {
            self.archive_once_idle(&id).await;
        }
    }

    /// Archive task `id`, merged on GitHub, unless it or a worker or reviewer of it is busy, or
    /// another task builds on it.
    async fn archive_once_idle(&self, id: &str) {
        if self.cant_leave_yet(id) {
            return;
        }
        let Ok(_archiving) = self.start_git_work(id, super::ARCHIVING).await else { return };
        // Looked at again now that no message can start a turn: one may have come in between.
        if self.cant_leave_yet(id) {
            return;
        }
        // Taken off in one go with the last look, so it's tried once: what gets in the way from
        // here on is said, not said again every few minutes.
        let goes = self
            .update(id, |saved| {
                let goes = waits_to_be_archived(&saved.agent) && !has_work_going(&saved.agent);
                if goes {
                    saved.agent.pull_request_watch.archive = false;
                }
                goes
            })
            .unwrap_or(false);
        if !goes {
            return;
        }
        let said = match self.archive_held(id).await {
            Ok(warning) => warning,
            Err(error) => Some(format!("Vixen couldn't archive this task by itself, so archive it yourself. {error}")),
        };
        if let Some(said) = said {
            let _ = self.note(id, said, true);
        }
    }

    /// Whether archiving task `id` now would stop someone's work, or be refused, or take away one on hold.
    fn cant_leave_yet(&self, id: &str) -> bool {
        let Ok(agent) = self.agent(id) else { return true };
        let team: Vec<Agent> = self.children(id).into_iter().filter(|child| child.archived.is_none()).collect();
        let changing = {
            let finishing = self.finishing.lock().unwrap();
            team.iter().any(|child| finishing.contains_key(&child.id))
        };
        changing || self.is_on_hold(id) || std::iter::once(&agent).chain(&team).any(has_work_going) || !self.above(id).is_empty()
    }

    /// The user goes on with task `id` after its pull request was merged: it isn't archived by itself.
    pub(super) fn keep_out_of_archive(&self, id: &str) {
        if self.with_agent(id, |saved| saved.agent.pull_request_watch.archive).unwrap_or(false) {
            let _ = self.update(id, |saved| saved.agent.pull_request_watch.archive = false);
        }
    }

    /// Take the workers and reviewers `ids` back out of the archive after their lead couldn't
    /// go in, and give the workers their worktrees again in the background.
    fn bring_back(&self, ids: &[String]) {
        let mut waiting = Vec::new();
        let mut project_id = String::new();
        for id in ids {
            let Ok(agent) = self.agent(id) else { continue };
            // A reviewer works in its author's worktree, which is still there.
            let waits = needs_worktree(&agent);
            if self.take_out(&agent, waits) && waits {
                project_id.clone_from(&agent.project_id);
                waiting.push(agent.id);
            }
        }
        self.restore_worktrees_soon(waiting, None, project_id);
    }

    /// Archive one agent; with `with_its_task`, the task it belongs to goes in after it. When its
    /// work can't be saved it's back in the task list, as it was.
    async fn put_away(&self, id: &str, with_its_task: bool) -> Result<Option<String>, String> {
        // Marked first, so what the stopping agent still says can't set it working again.
        let agent = self.update(id, |saved| {
            saved.transcript.expire_permissions();
            if matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou) {
                saved.agent.status = AgentStatus::Idle;
            }
            saved.agent.limit_wait = None;
            saved.held_back.let_go();
            saved.agent.continuing = None;
            saved.agent.account_move = None;
            // A reviewer has no files of its own to save: the worktree is its author's.
            saved.agent.archived = Some(Archived::now(if saved.agent.role == Role::Reviewer { Step::Done } else { Step::Saving }));
            saved.agent.restoring = None;
            // Restored later, it stays until the user archives it again.
            saved.agent.pull_request_watch.archive = false;
            saved.agent.clone()
        })?;
        self.kill(id);
        self.let_go_of_sides(id, "archived");
        self.stop_dev_server(id);
        self.close_terminal(id);
        self.stop_actions(id).await;
        self.dev_server_gone(id).await;
        if agent.role == Role::Reviewer {
            self.emit_archived(id, with_its_task);
            return Ok(None);
        }

        let mut warnings = Vec::new();
        let mut step = Step::Done;
        let had_worktree = needs_worktree(&agent) && agent.worktree.is_dir();
        if had_worktree {
            self.save_work(&agent).await.map_err(|error| self.unarchive_after(id, &error))?;
            warnings.extend(self.run_teardown_scripts(id).await);
            // Its work is safe, so a folder that won't go doesn't keep the task out of the archive.
            if let Err(error) = self.remove_folder(&agent).await {
                warnings.push(worktree_left(&agent.worktree, &error));
                step = Step::Clearing;
            }
        } else if agent.looking {
            // The empty folder it read the project from; restoring makes it again.
            let _ = std::fs::remove_dir(&agent.worktree);
        }
        self.release(id).await;

        let kept = if had_worktree { format!("Archived. The branch {} and this conversation are kept.", agent.branch) } else { "Archived. This conversation is kept.".to_string() };
        let index = self.update(id, |saved| {
            saved.agent.env = AgentEnv::default();
            // Only now: one that couldn't be archived is on hold still.
            saved.agent.on_hold = None;
            if let Some(archived) = &mut saved.agent.archived {
                archived.step = step;
            }
            saved.transcript.push(Entry::Notice { text: kept, is_error: false })
        })?;
        self.emit_entry(id, index);
        self.emit_archived(id, with_its_task);
        Ok((!warnings.is_empty()).then(|| warnings.join(" ")))
    }

    /// Snapshot what `agent` hasn't committed, from before teardown touches anything, and save
    /// which snapshot that is. Only once this went through may its worktree go.
    async fn save_work(&self, agent: &Agent) -> Result<(), String> {
        let (worktree, agent_id, base, branch) = (agent.worktree.clone(), agent.id.clone(), agent.base_commit.clone(), agent.branch.clone());
        let work = tokio::task::spawn_blocking(move || {
            // Commits made off its branch, as on a detached HEAD, would go with the worktree too.
            let head = git::run(&worktree, &["rev-parse", "HEAD"])?;
            let off_branch = !git::run(&worktree, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok_and(|tip| tip == head);
            let changed = git::has_uncommitted_changes(&worktree)? || off_branch;
            // A snapshot has only which commit a submodule is at, not what's in it.
            git::check_submodules(&worktree, &base)?;
            if changed { git::checkpoint(&worktree, &agent_id).map(Some) } else { Ok(None) }
        })
        .await
        .map_err(|e| e.to_string())??;
        self.update_on_disk(&agent.id, |saved| {
            if let Some(archived) = &mut saved.agent.archived {
                archived.work = work;
                archived.step = Step::Clearing;
            }
        })
    }

    async fn remove_folder(&self, agent: &Agent) -> Result<(), String> {
        let repo = self.project(&agent.project_id)?.path;
        let worktree = agent.worktree.clone();
        tokio::task::spawn_blocking(move || git::remove_worktree_folder(&repo, &worktree)).await.map_err(|e| e.to_string())?
    }

    /// Tell the screen the agent left the task list for the archive. `with_its_task` when the
    /// task it belongs to goes there too, now or in a moment.
    fn emit_archived(&self, id: &str, with_its_task: bool) {
        if let Some(mut task) = self.archived_task(id) {
            task.with_its_task |= with_its_task;
            self.host.emit("agent-archived", json!(task));
        }
    }

    /// Archiving stopped part-way: the agent is back in the task list, idle, with its worktree.
    fn unarchive_after(&self, id: &str, error: &str) -> String {
        let _ = self.update(id, |saved| saved.agent.archived = None);
        self.emit_agent(id);
        format!("Couldn't archive the task, so it stays in the task list: {error}")
    }

    /// Bring an archived task back: a fresh worktree on its branch, set up as for a new task,
    /// with what it hadn't committed put back. Its workers and reviewers come back with it. Returns
    /// at once; the worktree is set up in the background, after which the agent carries on its
    /// conversation with the next message.
    ///
    /// A task whose worktree can't be made goes back into the archive as it was, to try again.
    pub fn restore(self: &Arc<Self>, id: &str) -> Result<AgentView, String> {
        // Held while they're taken out: nothing archives, deletes or restores them meanwhile.
        let team: Vec<String> = std::iter::once(id.to_string()).chain(self.agent(id)?.parent_id).chain(self.children(id).into_iter().map(|child| child.id)).collect();
        let held = team.iter().map(|member| self.start_git_work_now(member, super::RESTORING)).collect::<Result<Vec<_>, _>>()?;
        let agent = self.agent(id)?;
        if agent.archived.is_none() {
            return Err("This task isn't archived.".into());
        }
        if is_with_its_task(&self.agents.lock().unwrap(), &agent) {
            return Err("It comes back with the task it belongs to. Restore that one instead.".into());
        }
        let project = self.project(&agent.project_id).map_err(|_| "This task's project is no longer in Vixen, so it can't be restored.".to_string())?;
        // The lead first: its workers branch from its branch.
        let mut agents = vec![agent];
        agents.extend(self.children(id).into_iter().filter(|child| child.archived.is_some()));
        for agent in agents.iter().filter(|agent| needs_worktree(agent)) {
            if !git::has_branch(&project.path, &agent.branch) {
                return Err(format!(
                    "The branch {} of “{}” is gone, so it can't have a worktree again. Its conversation is still here: delete the task once you no longer need it.",
                    agent.branch, agent.title
                ));
            }
            if agent.worktree.exists() && !has_leftover(agent) {
                return Err(in_the_way(&agent.worktree));
            }
        }

        let lead_waits = needs_worktree(&agents[0]);
        let mut waiting = Vec::new();
        for agent in &agents {
            // A reviewer works in its author's worktree, so it's back once that is.
            let waits = needs_worktree(agent) || (agent.role == Role::Reviewer && agent.id != id && lead_waits);
            if self.take_out(agent, waits) && waits {
                waiting.push(agent.id.clone());
            }
        }
        drop(held);
        self.restore_worktrees_soon(waiting, Some(id.to_string()), project.id);
        self.start_queued();
        self.host.attention_changed();
        let live = RunState::of(self.running.lock().unwrap().get(id));
        self.with_agent(id, |saved| self.view(saved, live))
    }

    /// Take one agent out of the archive. With `waits`, it isn't there yet: it's being restored
    /// until its worktree is back. False if it wasn't archived any more.
    fn take_out(&self, agent: &Agent, waits: bool) -> bool {
        let id = agent.id.as_str();
        let taken = self.update(id, |saved| {
            let archived = saved.agent.archived.take()?;
            saved.agent.unseen = false;
            saved.agent.on_hold = None;
            if waits {
                saved.agent.restoring = Some(Restoring { archived, files_back: false });
                saved.agent.status = AgentStatus::Preparing;
                saved.agent.error = None;
            } else if saved.agent.status != AgentStatus::Queued {
                saved.agent.status = AgentStatus::Idle;
                saved.agent.error = None;
            }
            Some(saved.transcript.push(Entry::Notice { text: "Restored from the archive.".into(), is_error: false }))
        });
        let Ok(Some(index)) = taken else { return false };
        self.emit_entry(id, index);
        if agent.looking {
            // The empty folder it reads the project from, by which Claude Code keeps its conversation.
            let _ = std::fs::create_dir_all(&agent.worktree);
        }
        self.emit_agent(id);
        true
    }

    /// Give the agents `ids`, taken out of the archive, their worktrees again, one after another
    /// in the background. When that fails for `lead`, those after it stay in the archive with it.
    fn restore_worktrees_soon(&self, ids: Vec<String>, lead: Option<String>, project_id: String) {
        let Some(manager) = self.this.upgrade().filter(|_| !ids.is_empty()) else { return };
        tauri::async_runtime::spawn(async move {
            let mut lead_failed = false;
            for id in &ids {
                if lead_failed {
                    manager.back_to_archive(id, "The task it belongs to couldn't be restored.");
                    continue;
                }
                let restored = match manager.project(&project_id) {
                    Ok(project) => manager.restore_worktree(id, &project).await,
                    Err(_) => Err("Its project is no longer in Vixen.".to_string()),
                };
                if let Err(error) = restored {
                    manager.back_to_archive(id, &error);
                    if let Ok(title) = manager.with_agent(id, |saved| saved.agent.title.clone()) {
                        manager.host.notify(crate::config::Alert::Stopped, &title, "The task couldn't be restored.");
                    }
                    lead_failed = lead.as_ref() == Some(id);
                }
            }
            manager.host.attention_changed();
            manager.start_queued();
        });
    }

    /// Make a restored agent's worktree again on its branch, with its uncommitted work, and set
    /// it up. An error means its files aren't back.
    async fn restore_worktree(&self, id: &str, project: &Project) -> Result<(), String> {
        // Deleted meanwhile: there's nothing left to restore.
        let Ok(agent) = self.agent(id) else { return Ok(()) };
        let Some(Restoring { archived, .. }) = agent.restoring.clone() else { return Ok(()) };
        if needs_worktree(&agent) {
            if agent.existing_branch {
                super::existing_branch::check_free(&self.agents.lock().unwrap(), &agent.project_id, &agent.branch, Some(id))?;
            }
            let branch = Branch::Existing { work: archived.work, leftover: archived.step == Step::Clearing };
            if let Err(error) = self.prepare_worktree(id, project, branch, None).await {
                let files_back = self.update(id, |saved| saved.agent.restoring.take_if(|restoring| restoring.files_back).is_some()).unwrap_or(false);
                if !files_back {
                    return Err(error);
                }
                self.fail(id, format!("The task's files are back, but Vixen couldn't finish setting it up: {error}"));
                return Ok(());
            }
        }
        let _ = self.update(id, |saved| {
            saved.agent.restoring = None;
            saved.agent.status = AgentStatus::Idle;
        });
        self.emit_agent(id);
        if agent.role != Role::Reviewer {
            self.refresh_standing(id);
            // Its stack may have changed while it was archived.
            self.settle_soon(id);
        }
        Ok(())
    }

    /// Its worktree couldn't be made: the agent is archived again, from now, with the snapshot of
    /// its work.
    fn back_to_archive(&self, id: &str, error: &str) {
        let Ok(folder_there) = self.with_agent(id, |saved| saved.agent.worktree.clone()).map(|worktree| worktree.exists()) else { return };
        let index = self.update(id, |saved| {
            let Restoring { mut archived, .. } = saved.agent.restoring.take()?;
            // What a failed try made is gone again, so what turns up there later isn't Vixen's.
            if !folder_there {
                archived.step = Step::Done;
            }
            archived.at = Stamp::now();
            saved.agent.archived = Some(archived);
            saved.agent.status = AgentStatus::Idle;
            let text = format!("Couldn't restore the task, so it's still in the archive with all its work. {error}");
            Some(saved.transcript.push(Entry::Notice { text, is_error: true }))
        });
        if let Ok(Some(index)) = index {
            self.emit_entry(id, index);
            self.emit_archived(id, false);
        }
    }
}

/// Where a worktree's branch comes from.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Branch {
    /// A new branch, from the base branch.
    New,
    /// The branch it had before it was archived, with a snapshot of what it hadn't committed.
    /// With `leftover`, a folder in the worktree's place is what Vixen left there when it closed.
    Existing { work: Option<String>, leftover: bool },
}

/// Make an archived task's worktree again on `branch`, with the uncommitted work of its
/// snapshot `work`. All or nothing: when it fails, nothing it made stays. Returns the commit the
/// worktree is at, and what to say about the uncommitted work.
pub(super) fn bring_back_files(repo: &Path, worktree: &Path, branch: &str, agent: &str, work: Option<&str>, leftover: bool) -> Result<(String, Option<Entry>), String> {
    if leftover {
        // The snapshot has the task's work, but someone may have worked in here since: that's
        // kept beside it. No longer a worktree, the folder is only what git couldn't delete.
        if is_worktree(worktree) {
            git::checkpoint(worktree, agent).map_err(|error| format!("{} {error}", in_the_way(worktree)))?;
        }
        // Also when the folder is gone: git may still know the worktree, which keeps its branch taken.
        git::remove_worktree_folder(repo, worktree)?;
    } else if worktree.exists() {
        return Err(in_the_way(worktree));
    }
    // Git takes away what it made itself when this fails, and never touches a folder that turned up since.
    let commit = git::add_worktree(repo, worktree, branch)?;
    match work.map(|work| put_back_work(worktree, work)).transpose() {
        Ok(notice) => Ok((commit, notice)),
        Err(error) => {
            let _ = git::remove_worktree_folder(repo, worktree);
            Err(error)
        }
    }
}

/// Whether git still knows the folder as a worktree. Taking one away, git forgets it even when
/// some of its files won't go, and those may include the `.git` that says where it was known.
fn is_worktree(folder: &Path) -> bool {
    let link = std::fs::read_to_string(folder.join(".git")).unwrap_or_default();
    link.strip_prefix("gitdir:").is_some_and(|known| folder.join(known.trim()).exists())
}

fn in_the_way(worktree: &Path) -> String {
    format!("Something is in the way at {}. Move it away, then restore the task again.", worktree.display())
}

/// Put back what an agent hadn't committed when it was archived, unless its branch moved on
/// since: then the snapshot stays in git, and the notice says where. Returns the notice, or an
/// error when the files may be only partly back.
fn put_back_work(worktree: &Path, snapshot: &str) -> Result<Entry, String> {
    let Ok(parent) = git::run(worktree, &["rev-parse", "--verify", "--quiet", &format!("{snapshot}^")]) else {
        let text = format!("The changes it hadn't committed couldn't be put back: their snapshot, commit {snapshot}, is no longer in the repository.");
        return Ok(Entry::Notice { text, is_error: true });
    };
    if git::run(worktree, &["rev-parse", "HEAD"])?.trim() != parent.trim() {
        let text = format!("Its branch isn't where the worktree was when it was archived, so that work wasn't put back. It's in commit {snapshot}.");
        return Ok(Entry::Notice { text, is_error: true });
    }
    git::restore(worktree, snapshot)?;
    Ok(Entry::Notice { text: "Put back the changes it hadn't committed.".into(), is_error: false })
}

/// Whether the agent had a worktree of its own, which restoring makes again.
fn needs_worktree(agent: &Agent) -> bool {
    agent.role != Role::Reviewer && !agent.base_commit.is_empty() && !agent.looking
}

/// Whether a folder in the place of an archived agent's worktree is one Vixen left there.
fn has_leftover(agent: &Agent) -> bool {
    agent.archived.as_ref().is_some_and(|archived| archived.step == Step::Clearing)
}

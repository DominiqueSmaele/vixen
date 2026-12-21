//! The archive: tasks put away without throwing their work away. Archiving stops the agent
//! and its app, runs the teardown, drops its database and removes its worktree folder, but
//! keeps its branch and conversation. Restoring makes a fresh worktree on the branch, sets it
//! up as for a new task, and the agent carries on with the same conversation.

use super::{AgentEnv, AgentManager, AgentStatus, AgentView, Arc, Entry, Project, Role, Stamp, git, json};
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
}

impl AgentManager {
    /// Whether the agent is in the archive.
    pub(super) fn is_archived(&self, id: &str) -> bool {
        self.with_agent(id, |saved| saved.agent.archived.is_some()).unwrap_or(false)
    }

    /// The archived tasks, most recently archived first. Their workers and reviewers are left
    /// out: they come back with them.
    pub fn archived(&self) -> Vec<ArchivedTask> {
        let ids: Vec<String> =
            self.agents.lock().unwrap().values().filter(|saved| saved.agent.archived.is_some() && saved.agent.parent_id.is_none()).map(|saved| saved.agent.id.clone()).collect();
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
        Some(ArchivedTask { agent, text, branch_exists })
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
        let children = self.children(id);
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
        // The lead last: once it's archived, the archive lists its workers with it.
        for agent in children.iter().map(|child| child.id.as_str()).chain(std::iter::once(id)) {
            match self.put_away(agent).await {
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
            saved.agent.archived = Some(Archived { at: Stamp::now(), work: None });
            saved.agent.env = AgentEnv::default();
            saved.transcript.push(Entry::Notice { text: "Merged and archived. This conversation is kept.".into(), is_error: false })
        }) else {
            return;
        };
        self.emit_entry(id, index);
        self.emit_archived(id);
        self.host.attention_changed();
        self.start_queued();
    }

    /// Take the workers and reviewers `ids` back out of the archive after their lead couldn't
    /// go in, and give the workers their worktrees again in the background.
    fn bring_back(&self, ids: &[String]) {
        let mut setting_up = Vec::new();
        for id in ids {
            let Ok(agent) = self.agent(id) else { continue };
            if self.take_out(&agent) {
                setting_up.push((agent.id.clone(), agent.project_id.clone(), agent.archived.as_ref().and_then(|archived| archived.work.clone())));
            }
        }
        if setting_up.is_empty() {
            return;
        }
        let Some(manager) = self.this.upgrade() else { return };
        tauri::async_runtime::spawn(async move {
            for (id, project_id, work) in setting_up {
                match manager.project(&project_id) {
                    Ok(project) => manager.set_up_again(&id, &project, work).await,
                    Err(_) => manager.fail(&id, "Its project is no longer in Vixen, so its worktree couldn't be made again.".into()),
                }
            }
        });
    }

    /// Archive one agent. When that fails, it's back in the task list, as it was.
    async fn put_away(&self, id: &str) -> Result<Option<String>, String> {
        // Marked first, so what the stopping agent still says can't set it working again.
        let agent = self.update(id, |saved| {
            saved.transcript.expire_permissions();
            if matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou) {
                saved.agent.status = AgentStatus::Idle;
            }
            saved.agent.archived = Some(Archived { at: Stamp::now(), work: None });
            saved.agent.clone()
        })?;
        self.kill(id);
        self.stop_dev_server(id);
        self.close_terminal(id);
        if agent.role == Role::Reviewer {
            // The worktree is its author's.
            self.emit_archived(id);
            return Ok(None);
        }

        let mut warning = None;
        let mut work = None;
        let had_worktree = !agent.base_commit.is_empty() && !agent.looking && agent.worktree.is_dir();
        if had_worktree {
            (work, warning) = self.remove_worktree(&agent).await.map_err(|error| self.unarchive_after(id, &error))?;
        } else if agent.looking {
            // The empty folder it read the project from; restoring makes it again.
            let _ = std::fs::remove_dir(&agent.worktree);
        }
        self.release(id).await;

        let kept = if had_worktree { format!("Archived. The branch {} and this conversation are kept.", agent.branch) } else { "Archived. This conversation is kept.".to_string() };
        let index = self.update(id, |saved| {
            saved.agent.env = AgentEnv::default();
            if let Some(archived) = &mut saved.agent.archived {
                archived.work = work;
            }
            saved.transcript.push(Entry::Notice { text: kept, is_error: false })
        })?;
        self.emit_entry(id, index);
        self.emit_archived(id);
        Ok(warning)
    }

    /// Snapshot what `agent` hasn't committed, run its teardown and remove its worktree folder.
    /// Returns the snapshot, and a sentence to show when a teardown script failed.
    async fn remove_worktree(&self, agent: &super::Agent) -> Result<(Option<String>, Option<String>), String> {
        let repo = self.project(&agent.project_id)?.path;
        let (worktree, agent_id) = (agent.worktree.clone(), agent.id.clone());
        // What isn't committed is kept as a snapshot, from before teardown touches anything.
        let work = tokio::task::spawn_blocking(move || if git::has_uncommitted_changes(&worktree)? { git::checkpoint(&worktree, &agent_id).map(Some) } else { Ok(None) })
            .await
            .map_err(|e| e.to_string())??;
        let warning = self.run_teardown_scripts(&agent.id).await;
        let worktree = agent.worktree.clone();
        tokio::task::spawn_blocking(move || git::remove_worktree_folder(&repo, &worktree)).await.map_err(|e| e.to_string())??;
        Ok((work, warning))
    }

    /// Tell the screen the agent left the task list for the archive.
    fn emit_archived(&self, id: &str) {
        if let Some(task) = self.archived_task(id) {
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
    pub fn restore(self: &Arc<Self>, id: &str) -> Result<AgentView, String> {
        let agent = self.agent(id)?;
        if agent.archived.is_none() {
            return Err("This task isn't archived.".into());
        }
        if agent.parent_id.is_some() {
            return Err("It comes back with the task it belongs to. Restore that one instead.".into());
        }
        let project = self.project(&agent.project_id).map_err(|_| "This task's project is no longer in Vixen, so it can't be restored.".to_string())?;
        let children = self.children(id);
        for agent in std::iter::once(&agent).chain(children.iter().filter(|child| child.role == Role::Worker)) {
            if !needs_worktree(agent) {
                continue;
            }
            if !git::has_branch(&project.path, &agent.branch) {
                return Err(format!(
                    "The branch {} of “{}” is gone, so it can't have a worktree again. Its conversation is still here: delete the task once you no longer need it.",
                    agent.branch, agent.title
                ));
            }
            if agent.worktree.exists() {
                return Err(format!("Something is in the way at {}. Move it away, then restore the task again.", agent.worktree.display()));
            }
        }

        // One after another, the lead first: its workers branch from its branch.
        let mut setting_up = Vec::new();
        for agent in std::iter::once(&agent).chain(&children) {
            if self.take_out(agent) {
                setting_up.push((agent.id.clone(), agent.archived.as_ref().and_then(|archived| archived.work.clone())));
            }
        }
        if !setting_up.is_empty() {
            let manager = self.clone();
            tauri::async_runtime::spawn(async move {
                for (id, work) in setting_up {
                    manager.set_up_again(&id, &project, work).await;
                }
            });
        }
        self.start_queued();
        self.host.attention_changed();
        let running = self.running.lock().unwrap().contains_key(id);
        self.with_agent(id, |saved| self.view(saved, running))
    }

    /// Take one agent out of the archive. True if it had a worktree, which it now waits for.
    fn take_out(&self, agent: &super::Agent) -> bool {
        let id = agent.id.as_str();
        let worktree = needs_worktree(agent);
        let index = self.update(id, |saved| {
            saved.agent.archived = None;
            saved.agent.unseen = false;
            if worktree {
                saved.agent.status = AgentStatus::Preparing;
                saved.agent.error = None;
            } else if saved.agent.status != AgentStatus::Queued {
                saved.agent.status = AgentStatus::Idle;
                saved.agent.error = None;
            }
            saved.transcript.push(Entry::Notice { text: "Restored from the archive.".into(), is_error: false })
        });
        if let Ok(index) = index {
            self.emit_entry(id, index);
        }
        if agent.looking {
            // The empty folder it reads the project from, by which Claude Code keeps its conversation.
            let _ = std::fs::create_dir_all(&agent.worktree);
        }
        self.emit_agent(id);
        worktree
    }

    /// Make a restored agent's worktree again on its branch, with its uncommitted work, and set it up.
    async fn set_up_again(&self, id: &str, project: &Project, work: Option<String>) {
        if let Err(error) = self.prepare_worktree(id, project, Branch::Existing { work }, None).await {
            self.fail(id, format!("Couldn't restore the task's worktree: {error}"));
            return;
        }
        let _ = self.update(id, |saved| saved.agent.status = AgentStatus::Idle);
        self.emit_agent(id);
        self.refresh_standing(id);
        // Its stack may have changed while it was archived.
        self.settle_soon(id);
    }
}

/// Where a worktree's branch comes from.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Branch {
    /// A new branch, from the base branch.
    New,
    /// The branch it had before it was archived, with a snapshot of what it hadn't committed.
    Existing { work: Option<String> },
}

/// Put back what an agent hadn't committed when it was archived, unless its branch moved on
/// since: then the snapshot stays in git, and the notice says where. Returns the notice.
pub(super) fn put_back_work(worktree: &Path, snapshot: &str) -> Entry {
    let put_back = (|| -> Result<(), String> {
        let head = git::run(worktree, &["rev-parse", "HEAD"])?;
        let parent = git::run(worktree, &["rev-parse", &format!("{snapshot}^")])?;
        if head.trim() != parent.trim() {
            return Err(format!("Its branch moved on while it was archived, so the changes it hadn't committed weren't put back. They're in commit {snapshot}."));
        }
        git::restore(worktree, snapshot)
    })();
    match put_back {
        Ok(()) => Entry::Notice { text: "Put back the changes it hadn't committed.".into(), is_error: false },
        Err(error) => Entry::Notice { text: error, is_error: true },
    }
}

/// Whether the agent had a worktree of its own, which restoring makes again.
fn needs_worktree(agent: &super::Agent) -> bool {
    agent.role != Role::Reviewer && !agent.base_commit.is_empty() && !agent.looking
}

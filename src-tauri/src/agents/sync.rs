//! How agents stand against each other and their base branch: the files each changed, so
//! the screen can warn when two touch the same ones, and how far the base branch moved on,
//! with a way to bring an agent's work up to date with it.

use super::{AgentManager, AgentStatus, Entry, Role, git};

impl AgentManager {
    /// Look again at what the agent changed and how far its base branch moved, in the background.
    pub(super) fn refresh_standing(&self, id: &str) {
        let Some(this) = self.this.upgrade() else { return };
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            let _ = this.measure(&id).await;
        });
    }

    /// The base branch moved (something was merged into it): look at every agent of the project again.
    pub(super) fn refresh_project(&self, project_id: &str) {
        let ids: Vec<String> = self.agents.lock().unwrap().values().filter(|saved| saved.agent.project_id == project_id).map(|saved| saved.agent.id.clone()).collect();
        for id in ids {
            self.refresh_standing(&id);
        }
    }

    /// Look at every agent, as Vixen starts: branches may have moved while it was closed.
    pub fn refresh_all(&self) {
        let ids: Vec<String> = self.agents.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.refresh_standing(&id);
        }
    }

    pub(super) async fn measure(&self, id: &str) -> Result<(), String> {
        let this = self.this.upgrade().ok_or("Vixen is closing.")?;
        let id = id.to_string();
        tokio::task::spawn_blocking(move || this.measure_now(&id)).await.map_err(|e| e.to_string())?
    }

    /// `measure`, waiting for git on this thread.
    pub(super) fn measure_now(&self, id: &str) -> Result<(), String> {
        let agent = self.agent(id)?;
        if agent.base_commit.is_empty() || agent.role == Role::Reviewer || agent.archived.is_some() {
            return Ok(());
        }
        let (worktree, base_commit, base_branch) = (agent.worktree, agent.base_commit, agent.base_branch);
        let standing = git::standing(&worktree, &base_commit, &base_branch)?;
        let files = git::changed_files(&worktree, &standing.merge_base)?;
        let snapshot = git::snapshot(&worktree).unwrap_or_default();
        // Only files both changed can conflict; git can't tell without a snapshot.
        let base_conflicts = if !standing.base_files.iter().any(|file| files.contains(file)) {
            Some(Vec::new())
        } else if snapshot.is_empty() {
            None
        } else {
            git::conflicts(&worktree, &snapshot, &base_branch).ok()
        };

        // Not a change the user made: saved without counting as activity.
        let changed = self.change(id, false, |saved| {
            let agent = &mut saved.agent;
            // Its branch was rewritten meanwhile, as for its stack: what was measured is old, and
            // whatever rewrote it measures again.
            if agent.base_commit != base_commit {
                return false;
            }
            let state = |agent: &super::Agent| {
                (agent.base_commit.clone(), agent.changed_files.clone(), agent.behind, agent.base_files.clone(), agent.snapshot.clone(), agent.base_conflicts.clone())
            };
            let before = state(agent);
            // It took in its base branch itself (a rebase or merge): its changes count from there.
            agent.base_commit.clone_from(&standing.merge_base);
            agent.changed_files = files;
            agent.behind = standing.behind;
            agent.base_files = standing.base_files;
            agent.snapshot = snapshot;
            agent.base_conflicts = base_conflicts;
            let changed = before != state(agent);
            if changed {
                self.persist(saved);
            }
            changed
        })?;
        if changed {
            self.emit_agent(id);
        }
        self.find_conflicts(id)
    }

    /// Merge the agent's work in memory with that of every other agent of its project that changed
    /// some of the same files, and keep on both which files really conflict.
    ///
    /// Each pair is written only while both agents' snapshots are still the ones merged, checked
    /// under one lock. Every measure saves its own snapshot before it reads the others', so of two
    /// agents measured at once, at least one merges both latest snapshots and writes the pair.
    fn find_conflicts(&self, id: &str) -> Result<(), String> {
        let (worktree, mine, others) = {
            let agents = self.agents.lock().unwrap();
            let me = &agents.get(id).ok_or_else(|| "That agent no longer exists.".to_string())?.agent;
            let others: Vec<(String, String, bool)> = agents
                .values()
                .map(|saved| &saved.agent)
                .filter(|other| other.id != me.id && other.project_id == me.project_id && other.role != Role::Reviewer && other.archived.is_none() && other.worktree != me.worktree)
                .map(|other| (other.id.clone(), other.snapshot.clone(), other.changed_files.iter().any(|file| me.changed_files.contains(file))))
                .collect();
            (me.worktree.clone(), me.snapshot.clone(), others)
        };
        // None for an agent that shares no files, or when git can't tell: the screen then goes by
        // the files both changed.
        let found: Vec<(String, String, Option<Vec<String>>)> = others
            .into_iter()
            .map(|(other, theirs, overlaps)| {
                let conflicts = (overlaps && !mine.is_empty() && !theirs.is_empty()).then(|| git::conflicts(&worktree, &mine, &theirs).ok()).flatten();
                (other, theirs, conflicts)
            })
            .collect();

        let mut changed = std::collections::BTreeSet::new();
        {
            let mut agents = self.agents.lock().unwrap();
            for (other, theirs, conflicts) in found {
                let current =
                    |agents: &std::collections::HashMap<String, super::Saved>, id: &str, snapshot: &str| agents.get(id).is_some_and(|saved| saved.agent.snapshot == snapshot);
                if !current(&agents, id, &mine) || !current(&agents, &other, &theirs) {
                    continue;
                }
                for (one, two) in [(id, other.as_str()), (other.as_str(), id)] {
                    let Some(saved) = agents.get_mut(one) else { continue };
                    let before = saved.agent.conflicts.get(two).cloned();
                    match &conflicts {
                        Some(files) => saved.agent.conflicts.insert(two.to_string(), files.clone()),
                        None => saved.agent.conflicts.remove(two),
                    };
                    if saved.agent.conflicts.get(two) != before.as_ref() {
                        self.persist(saved);
                        changed.insert(one.to_string());
                    }
                }
            }
        }
        for one in changed {
            self.emit_agent(&one);
        }
        Ok(())
    }

    /// Put the agent's work on top of its base branch's latest commit. Refuses, changing
    /// nothing, when they conflict: then the agent can be asked to do it and resolve them.
    pub async fn update_from_base(&self, id: &str) -> Result<String, String> {
        let updating = self.start_git_work(id, super::UPDATING).await?;
        let agent = self.agent(id)?;
        match agent.role {
            Role::Reviewer => return Err("A reviewer works in its author's worktree. Update the author instead.".into()),
            _ if agent.archived.is_some() => return Err(super::ARCHIVED.into()),
            _ if agent.base_commit.is_empty() => return Err("The agent is still being set up.".into()),
            _ if matches!(agent.status, AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Preparing) => {
                return Err("The agent is working. Update it once it's done, so its files don't change under it.".into());
            }
            _ => {}
        }
        // Rebased first, a discarded task's commits would come along as new ones.
        self.settle_before_finishing(&agent).await?;
        let agent = self.agent(id)?;
        let (worktree, branch, base, existing) = (agent.worktree.clone(), agent.branch.clone(), agent.base_branch.clone(), agent.existing_branch);
        let outcome = tokio::task::spawn_blocking(move || -> Result<Result<(String, Option<String>), String>, String> {
            // A worktree off its branch isn't a conflict to resolve: that's said as it is.
            git::check_worktree(&worktree, &branch)?;
            if !existing {
                // What was pushed of this branch, whose commits the rebase makes again as new ones. Commits
                // someone else pushed aren't on it, and are never replaced.
                let on_branch = |tip: &String| git::run(&worktree, &["merge-base", "--is-ancestor", tip, "HEAD"]).is_ok();
                let pushed = git::remote_tip(&worktree, &branch).filter(on_branch);
                return Ok(git::rebase_onto(&worktree, &branch, &base).map(|commit| (commit, pushed.filter(|tip| !on_branch(tip)))));
            }
            // Others may have its commits, so it isn't rebased; a merge could mix with work that isn't committed.
            if git::has_uncommitted_changes(&worktree)? {
                return Err(format!("This branch was there before the task, so {base} is merged into it. Commit its changes first, then update."));
            }
            Ok(git::merge_base_in(&worktree, &base).map(|commit| (commit, None)))
        })
        .await
        .map_err(|e| e.to_string())??;
        let (new_base, replaced) = match outcome {
            Ok(updated) => updated,
            Err(error) => return Err(format!("{error} Nothing was changed. Ask the agent to update and resolve the conflicts.")),
        };
        let text = if existing {
            format!("Merged the latest {} into this branch.", agent.base_branch)
        } else {
            format!("Updated from {}: this work now sits on top of its latest commit.", agent.base_branch)
        };
        let index = self.update(id, |saved| {
            saved.agent.base_commit = new_base;
            // The oldest is what origin still has, if it was rewritten twice before a push.
            if saved.agent.restack.replaces.is_none() {
                saved.agent.restack.replaces = replaced;
            }
            saved.agent.behind = 0;
            saved.agent.base_files.clear();
            // The check passed without what came from the base branch.
            saved.agent.check.edited |= saved.agent.merge_when_ready.on;
            saved.transcript.push(Entry::Notice { text: text.clone(), is_error: false })
        })?;
        self.emit_entry(id, index);
        self.emit_agent(id);
        self.measure(id).await?;
        // What was pushed to its pull request isn't what it has now: merging when ready goes on from here.
        drop(updating);
        self.advance_soon(id);
        Ok(text)
    }
}

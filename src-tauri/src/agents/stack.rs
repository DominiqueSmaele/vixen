//! Stacked tasks: a task that builds on another task's work before that work is merged. It
//! starts from the other task's branch, merges into it while it's open, opens its pull request
//! against it, and moves onto that task's base branch once the task below is merged.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Agent, AgentManager, AgentStatus, Entry, Launch, Role, git, pull_request};

/// How a task's branch has to change since its stack changed. Its worktree is only changed
/// while it isn't working, so this waits for its turn to end, or for it to be merged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Owed {
    /// A task built on this one whose pull request was merged into this branch on GitHub:
    /// the worktree takes that in.
    pub pull: Option<String>,
    /// The task this one built on was thrown away, or squashed on GitHub: its commits come off
    /// this branch.
    pub drop: Option<Dropped>,
    /// The user heard why it couldn't be done yet.
    pub told: bool,
    /// What origin's copy of the branch held before Vixen rewrote the branch, for its stack or
    /// to update it from its base branch: its next push replaces that, as a plain push would be refused.
    pub replaces: Option<String>,
}

impl Owed {
    /// Nothing to change in the worktree.
    pub fn is_empty(&self) -> bool {
        self.pull.is_none() && self.drop.is_none()
    }

    /// The branch was rewritten here, leaving `pushed` behind on the remote (`git::left_behind`).
    /// Rewritten twice before a push, that's the same commit again; with a push from outside Vixen
    /// in between, such as the agent's, the newer one is what the remote has now.
    pub(super) fn replaced(&mut self, pushed: Option<String>) {
        if pushed.is_some() {
            self.replaces = pushed;
        }
    }
}

/// A discarded or squashed task's work, still on the branch of a task built on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dropped {
    pub title: String,
    /// Its last commit this branch has: everything up to it comes off.
    pub upto: String,
    /// What the rest goes on top of: the base branch, or for a squashed task origin's copy of
    /// it, which has the squashed commit.
    #[serde(default)]
    pub onto: Option<String>,
}

/// How a task below left its stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Left {
    Merged,
    /// Merged on GitHub as one new commit, on `onto` (such as origin/main): its own commits aren't there.
    Squashed {
        onto: String,
    },
    /// Merged here after a rebase onto a base branch that had moved on: its commits went in
    /// as new ones.
    Rebased,
    Discarded,
}

/// A task whose worktree mustn't change under it now.
pub(super) fn busy(agent: &Agent) -> bool {
    matches!(agent.status, AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Preparing | AgentStatus::Queued)
}

/// Marks a task whose branch Vixen is changing for its stack, until dropped.
struct Settling<'a> {
    manager: &'a AgentManager,
    id: String,
}

impl Drop for Settling<'_> {
    fn drop(&mut self) {
        self.manager.settling.lock().unwrap().remove(&self.id);
        // What its workers finished meanwhile waited for this.
        self.manager.report_soon(&self.id);
    }
}

/// What a message to a task hears while Vixen changes its branch.
pub(super) const SETTLING: &str = "Vixen is updating this task's branch because a task in its stack changed. Send your message again in a moment.";

impl AgentManager {
    /// The task a new one stacks on, if one may build on it now.
    pub(super) fn stack_base(&self, below: &str, project_id: &str) -> Result<Agent, String> {
        let agent = self.agent(below).map_err(|_| "The task to build on no longer exists.".to_string())?;
        if agent.project_id != project_id || !matches!(agent.role, Role::Solo | Role::Lead) {
            return Err("A task can only build on another task of the same project.".into());
        }
        if agent.archived.is_some() {
            return Err(super::ARCHIVED.into());
        }
        if agent.looking || agent.base_commit.is_empty() {
            return Err(format!("“{}” hasn't changed anything yet, so there's nothing to build on.", agent.title));
        }
        if busy(&agent) {
            return Err(format!("“{}” is still working. Build on it once its turn is over.", agent.title));
        }
        Ok(agent)
    }

    /// Commit the work so far of the task a new one stacks on, so the new task starts from all of it.
    pub(super) fn commit_below(&self, below: &Agent) -> Result<(), String> {
        git::check_worktree(&below.worktree, &below.branch)?;
        let committed = git::park_all(&below.worktree, &format!("Work so far on “{}”", below.title)).map_err(|error| format!("Couldn't commit the work to build on: {error}"))?;
        if committed {
            let _ = self.note(&below.id, "Vixen committed the work so far, so another task can build on it.".into(), false);
        }
        Ok(())
    }

    /// The open task `agent` builds on, if it still does.
    pub(super) fn below(&self, agent: &Agent) -> Option<Agent> {
        let below = self.agent(agent.stacked_on.as_deref()?).ok()?;
        (below.archived.is_none() && below.branch == agent.base_branch).then_some(below)
    }

    /// The task `agent` builds on, which merging or pushing it changes: refused while it works.
    pub(super) fn idle_below(&self, agent: &Agent) -> Result<Option<Agent>, String> {
        match self.below(agent) {
            Some(below) if busy(&below) => Err(format!("“{}”, which this task builds on, is working. Try again once its turn is over.", below.title)),
            below => Ok(below),
        }
    }

    /// Every task built on task `id`, archived ones too: their branches change with the stack
    /// as well, once they're restored.
    pub(super) fn built_on(&self, id: &str) -> Vec<Agent> {
        self.agents.lock().unwrap().values().filter(|saved| saved.agent.stacked_on.as_deref() == Some(id)).map(|saved| saved.agent.clone()).collect()
    }

    /// The open tasks built on task `id`.
    pub(super) fn above(&self, id: &str) -> Vec<String> {
        self.agents
            .lock()
            .unwrap()
            .values()
            .filter(|saved| saved.agent.stacked_on.as_deref() == Some(id) && saved.agent.archived.is_none())
            .map(|saved| saved.agent.id.clone())
            .collect()
    }

    /// `below` left: merged into its base branch, squashed into it on GitHub, or thrown away.
    /// The tasks that built on it build on that base branch now, and their pull requests are
    /// aimed at it. Squashed or thrown away, its commits come off their branches.
    pub(super) fn restack(&self, below: &Agent, left: &Left) {
        // In a stack of three, the top task builds on the bottom one now.
        let under = self.below(below).map(|under| under.id);
        let above = self.built_on(&below.id);
        let base = &below.base_branch;
        for agent in above {
            let dropping = *left != Left::Merged && !agent.base_commit.is_empty();
            let text = match left {
                Left::Merged => format!("“{}” was merged, so this task builds on {base} now.", below.title),
                Left::Squashed { .. } => {
                    format!("“{}” was squashed into {base} on GitHub, so this task builds on {base} now. Vixen takes its original commits off this branch.", below.title)
                }
                Left::Rebased => {
                    format!("“{}” was merged into {base} as new commits, so this task builds on {base} now. Vixen takes its old commits off this branch.", below.title)
                }
                Left::Discarded => format!("“{}” was discarded, so this task builds on {base} now. Vixen takes that task's commits off this branch.", below.title),
            };
            let onto = match left {
                Left::Squashed { onto } => Some(onto.clone()),
                _ => None,
            };
            let moved = self.update(&agent.id, |saved| {
                saved.agent.stacked_on.clone_from(&under);
                saved.agent.base_branch.clone_from(base);
                if dropping {
                    saved.agent.restack.drop = Some(Dropped { title: below.title.clone(), upto: saved.agent.base_commit.clone(), onto });
                    saved.agent.restack.told = false;
                }
                saved.transcript.push(Entry::Notice { text, is_error: false })
            });
            if let Ok(index) = moved {
                self.emit_entry(&agent.id, index);
                self.emit_agent(&agent.id);
            }
            // A pull request merged or closed already has nothing to aim.
            let open = !matches!(agent.pull_request_watch.state.as_str(), "MERGED" | "CLOSED");
            if let (Some(url), Some(this)) = (agent.pull_request.clone().filter(|_| open), self.this.upgrade()) {
                let (launch, base, id) = (self.launch.clone(), base.clone(), agent.id.clone());
                std::thread::spawn(move || {
                    let aimed = retarget(launch.wait(), &url, &base);
                    if aimed.is_ok() {
                        // Whether it conflicted was with its old base.
                        let _ = this.note_quietly(&id, |saved| saved.agent.pull_request_watch.moved());
                        this.emit_agent(&id);
                        this.follow_pull_request(&id);
                    }
                    if let Err(error) = aimed {
                        let _ = this.note(&id, format!("Vixen couldn't aim its pull request at {base}, so it still shows the old base. Change its base on GitHub. {error}"), true);
                        this.emit_agent(&id);
                    }
                });
            }
            // An archived one has no worktree: its branch changes once it's restored.
            if agent.archived.is_none() {
                self.settle_soon(&agent.id);
            }
        }
    }

    /// Whether `agent`'s pull request, merged on GitHub, went in squashed or rebased: then its
    /// commits aren't in origin's copy of its base branch, which that names.
    pub(super) async fn squashed_onto(&self, agent: &Agent, head: &str) -> Option<String> {
        let repo = self.project(&agent.project_id).ok()?.path;
        let (base, head) = (git::copy_on_remote(&repo, &agent.base_branch), if head.is_empty() { agent.branch.clone() } else { head.to_string() });
        tokio::task::spawn_blocking(move || {
            // An old copy of the base can't tell a merge from a squash: left as it is.
            if !git::fetch_branch(&repo, &base) {
                return None;
            }
            git::run(&repo, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{base}")]).ok()?;
            // A head Vixen doesn't have can't be told apart: left as it is.
            git::run(&repo, &["cat-file", "-e", &format!("{head}^{{commit}}")]).ok()?;
            git::run(&repo, &["merge-base", "--is-ancestor", &head, &base]).is_err().then_some(base)
        })
        .await
        .ok()
        .flatten()
    }

    /// `agent`'s pull request was merged on GitHub, into the branch of the task it builds on:
    /// that task's worktree takes the work in, or else merging it would leave it out.
    pub(super) fn landed(&self, agent: &Agent) {
        let Some(below) = self.below(agent) else { return };
        let _ = self.update(&below.id, |saved| {
            saved.agent.restack.pull = Some(agent.title.clone());
            saved.agent.restack.told = false;
        });
        self.settle_soon(&below.id);
    }

    /// Change a task's branch as its stack asks, in the background, unless it's working.
    pub(super) fn settle_soon(&self, id: &str) {
        let Some(this) = self.this.upgrade() else { return };
        let id = id.to_string();
        tauri::async_runtime::spawn(async move { this.settle_when_idle(&id).await });
    }

    /// Change a task's branch as its stack asks, unless it's working. What gets in the way is
    /// said once in its conversation.
    pub(super) async fn settle_when_idle(&self, id: &str) {
        let Ok(agent) = self.agent(id) else { return };
        // An archived task has no worktree to change: restoring it settles it. So does bringing
        // back one on hold, whose files stay as they are.
        if agent.restack.is_empty() || busy(&agent) || agent.archived.is_some() || self.is_on_hold(id) {
            self.refresh_standing(id);
            return;
        }
        if let Err(error) = self.settle_stack(id, false).await {
            let first = self.update(id, |saved| !std::mem::replace(&mut saved.agent.restack.told, true)).unwrap_or(false);
            if first {
                let _ = self.note(id, error, true);
                self.emit_agent(id);
            }
        }
    }

    /// Before a task is merged or pushed: its branch changed as its stack asks, so it neither
    /// leaves out work merged into it on GitHub nor brings in a discarded task's.
    pub(super) async fn settle_before_finishing(&self, agent: &Agent) -> Result<(), String> {
        // A settle under way, as one in the background, is waited for, and what it left is done
        // after it: five seconds at most.
        for _ in 0..100 {
            let now = self.agent(&agent.id)?;
            if now.restack.is_empty() {
                // Asked after what's owed: a settle that just took care of that still has to tell
                // the tasks built on this one, and is under way until it did.
                if !self.is_settling(&agent.id) {
                    return Ok(());
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                continue;
            }
            if busy(&now) {
                return Err("A task in its stack changed, so its branch has to change first. Try again once its turn is over.".into());
            }
            self.settle_stack(&agent.id, true).await?;
            if self.is_settling(&agent.id) {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        Err("A task in its stack changed, so Vixen is updating its branch. Try again in a moment.".into())
    }

    /// Mark task `id` as having its branch changed, unless that's under way already.
    fn start_settling(&self, id: &str) -> Option<Settling<'_>> {
        self.settling.lock().unwrap().insert(id.to_string()).then(|| Settling { manager: self, id: id.to_string() })
    }

    /// Take in what was merged into the task's branch on GitHub, and take a discarded or
    /// squashed task's commits off it. Leaves it for later when the task is working or this is
    /// under way already; the caller looks at what's still owed. Also, unless `for_finishing`
    /// says the caller is the merge or push that marked the task, while Vixen changes its
    /// worktree with git otherwise: that step's end makes the change (`Finishing`).
    async fn settle_stack(&self, id: &str, for_finishing: bool) -> Result<(), String> {
        let agent = self.agent(id)?;
        if agent.base_commit.is_empty() {
            // Not started yet: it starts from its base branch as it is then.
            let _ = self.update(id, |saved| saved.agent.restack = Owed::default());
            return Ok(());
        }
        // Fetching first: it may take a while, and changes nothing in the worktree.
        let own = git::copy_on_remote(&agent.worktree, &agent.branch);
        let wanted: Vec<String> = agent
            .restack
            .pull
            .as_ref()
            .map(|_| own.clone())
            .into_iter()
            // Another task's branch, as the one below in a stack of three, is here already: that's a commit.
            .chain(agent.restack.drop.as_ref().and_then(|dropped| dropped.onto.clone()).filter(|onto| onto.contains('/')))
            .collect();
        if !wanted.is_empty() {
            let worktree = agent.worktree.clone();
            let fetched = tokio::task::spawn_blocking(move || wanted.iter().map(|remote| (remote.clone(), git::fetch_branch(&worktree, remote))).collect::<Vec<_>>())
                .await
                .unwrap_or_default();
            // Without the fresh copy, taking in what GitHub merged would take in nothing.
            if let Some(title) = &agent.restack.pull
                && !fetched.iter().any(|(remote, done)| *remote == own && *done)
            {
                return Err(format!(
                    "Vixen couldn't fetch {} from GitHub, so it can't take in “{title}” yet. Check this Mac's connection; Vixen tries again after the next turn.",
                    agent.branch
                ));
            }
        }
        let settling = self.start_settling(id);
        if settling.is_none() {
            // One under way already looks again when it's done.
            return Ok(());
        }
        let settled = Box::pin(self.settle_marked(id, for_finishing)).await?;
        drop(settling);
        if !settled {
            return Ok(());
        }
        // A change to its stack that came meanwhile waited for this one, and so did merging it.
        match self.agent(id) {
            Ok(agent) if !agent.restack.is_empty() => self.settle_soon(id),
            Ok(agent) if agent.merge_when_ready.on => self.advance_soon(id),
            _ => {}
        }
        Ok(())
    }

    /// `settle_stack`, once the task is marked as having its branch changed. False when it was
    /// left alone, as another git step of Vixen's runs in its worktree.
    async fn settle_marked(&self, id: &str, for_finishing: bool) -> Result<bool, String> {
        // Checked after marking, while a git step marks before it checks: of the two, one waits.
        if !for_finishing && let Some(work) = self.finishing.lock().unwrap().get_mut(id) {
            work.settle_after = true;
            return Ok(false);
        }
        // Marked, nothing can start it working now; it might have started meanwhile.
        let agent = self.agent(id)?;
        if busy(&agent) || (!for_finishing && self.is_on_hold(id)) {
            return Ok(true);
        }
        if let Some(dropped) = agent.restack.drop.clone() {
            let (worktree, base, branch) = (agent.worktree.clone(), agent.base_branch.clone(), agent.branch.clone());
            let title = dropped.title.clone();
            let handled = dropped.clone();
            let known = agent.restack.replaces.clone();
            let (commit, replaced, tip) = tokio::task::spawn_blocking(move || -> Result<(String, Option<String>, String), String> {
                let pushed = git::pushed_work(&worktree, &branch, known.as_deref());
                let commit = drop_discarded(&worktree, &branch, &base, &dropped)?;
                let replaced = git::left_behind(&worktree, pushed);
                let tip = git::run(&worktree, &["rev-parse", "HEAD"])?.trim().to_string();
                Ok((commit, replaced, tip))
            })
            .await
            .map_err(|e| e.to_string())??;
            let _ = self.update(id, |saved| {
                match &mut saved.agent.restack.drop {
                    Some(owed) if *owed == handled => saved.agent.restack.drop = None,
                    // Another change came while this one was made. Where its own work starts
                    // moved with this rebase, so what comes off moves with it.
                    Some(owed) if owed.upto == saved.agent.base_commit => owed.upto.clone_from(&commit),
                    _ => {}
                }
                saved.agent.base_commit = commit;
                saved.agent.restack.told = false;
                saved.agent.restack.replaced(replaced);
            });
            let _ = self.note(id, format!("Took the commits of “{title}” off this branch."), false);
            self.rewritten(&agent, &title, &tip);
        }
        if let Some(title) = agent.restack.pull.clone() {
            let (worktree, branch, own) = (agent.worktree.clone(), agent.branch.clone(), agent.title.clone());
            let shown = title.clone();
            // As it is now: taking commits off just before may have set it.
            let replaces = self.agent(id)?.restack.replaces;
            let replaces = tokio::task::spawn_blocking(move || take_merged(&worktree, &branch, &own, &shown, replaces)).await.map_err(|e| e.to_string())??;
            let _ = self.update(id, |saved| {
                saved.agent.restack.replaces = replaces;
                // Only what was taken in: another merge on GitHub meanwhile is fetched next time.
                if saved.agent.restack.pull.as_ref() == Some(&title) {
                    saved.agent.restack.pull = None;
                }
                saved.agent.restack.told = false;
            });
            let _ = self.note(id, format!("Took in “{title}”, which was merged into this branch on GitHub."), false);
        }
        self.emit_agent(id);
        self.measure(id).await?;
        Ok(true)
    }

    /// Task `below`'s branch was rewritten without the commits of “`title`”, to `tip`: the tasks
    /// built on it still have them, and its old copies of its own. They go on top of `tip`,
    /// which stays there should that task's branch go meanwhile.
    fn rewritten(&self, below: &Agent, title: &str, tip: &str) {
        for above in self.built_on(&below.id) {
            let id = above.id;
            let marked = self.update(&id, |saved| {
                if saved.agent.base_commit.is_empty() {
                    return None;
                }
                saved.agent.restack.drop = Some(Dropped { title: title.to_string(), upto: saved.agent.base_commit.clone(), onto: Some(tip.to_string()) });
                saved.agent.restack.told = false;
                let text = format!("“{}”, which this task builds on, lost the commits of “{title}”. Vixen takes them off this branch too.", below.title);
                Some(saved.transcript.push(Entry::Notice { text, is_error: false }))
            });
            if let Ok(Some(index)) = marked {
                self.emit_entry(&id, index);
                if above.archived.is_none() {
                    self.settle_soon(&id);
                }
            }
        }
    }

    /// Whether Vixen is changing task `id`'s branch for its stack right now.
    pub(super) fn is_settling(&self, id: &str) -> bool {
        self.settling.lock().unwrap().contains(id)
    }

    /// A task's branch was pushed: what it replaced on origin is gone now, and what's known of its
    /// pull request is about the commits before.
    pub(super) fn pushed(&self, id: &str) {
        let _ = self.update(id, |saved| {
            saved.agent.restack.replaces = None;
            saved.agent.pull_request_watch.moved();
        });
        self.follow_pull_request(id);
    }
}

/// Take a discarded or squashed task's commits, up to `dropped.upto`, off the worktree's branch,
/// keeping what came after on top of its base. The commit it then starts from.
fn drop_discarded(worktree: &Path, branch: &str, base: &str, dropped: &Dropped) -> Result<String, String> {
    let onto = dropped.onto.as_deref().unwrap_or(base);
    let upto = if git::run(worktree, &["merge-base", "--is-ancestor", &dropped.upto, "HEAD"]).is_ok() {
        dropped.upto.clone()
    } else if let Some(copy) = rebased_copies(worktree, onto, dropped)? {
        copy
    } else {
        // Gone already, such as by the agent's own rebase: its changes count from where it
        // meets its base now.
        return git::run(worktree, &["merge-base", "HEAD", onto]).map(|commit| commit.trim().to_string());
    };
    git::rebase_without(worktree, branch, onto, &upto).map_err(|error| {
        let short: String = upto.chars().take(10).collect();
        format!(
            "Vixen couldn't take the commits of “{}” off this branch. {error} Ask the agent to run `git rebase --onto {onto} {short}` and resolve the conflicts.",
            dropped.title
        )
    })
}

/// The last of the dropped task's commits on the worktree's branch when a plain rebase, such as the
/// agent's, made them again as new ones; None when the branch has none. A rebase keeps who wrote a
/// commit, when, and its subject, also when it changes what's in it.
fn rebased_copies(worktree: &Path, onto: &str, dropped: &Dropped) -> Result<Option<String>, String> {
    let listed = |range: &str| git::run(worktree, &["log", "--no-merges", "--topo-order", "--format=%H %at %ae %s", range]);
    // Commits that git cleaned up since can't be told apart from none.
    let Ok(old) = listed(&format!("{onto}..{}", dropped.upto)) else { return Ok(None) };
    let old: std::collections::HashSet<&str> = old.lines().filter_map(|line| line.split_once(' ')).map(|(_, same)| same).collect();
    let now = listed(&format!("{onto}..HEAD"))?;
    // The newest first: from the last copy on, only copies may follow, or what's between is the task's own.
    let mut left = now.lines().filter_map(|line| line.split_once(' ')).skip_while(|(_, same)| !old.contains(same));
    let Some((last, _)) = left.next() else { return Ok(None) };
    if left.any(|(_, same)| !old.contains(same)) {
        return Err(format!(
            "The commits of “{}” are still on this branch, between its own. Ask the agent to take them off with `git rebase --interactive {onto}`.",
            dropped.title
        ));
    }
    Ok(Some(last.to_string()))
}

/// Take what's on the remote's copy of `branch`, fetched already, into the worktree: a task built
/// on it was merged there. When the branch was rewritten since it was pushed, that copy still has
/// what it was at then (`replaces`), a discarded task's commits among them: only what came after
/// goes on top. Returns what the next push replaces.
fn take_merged(worktree: &Path, branch: &str, own: &str, merged: &str, replaces: Option<String>) -> Result<Option<String>, String> {
    let remote = git::copy_on_remote(worktree, branch);
    let Some(tip) = git::remote_tip(worktree, branch) else { return Ok(replaces) };
    git::check_worktree(worktree, branch)?;
    git::park_all(worktree, &format!("Work so far on “{own}”"))?;
    let old = replaces.filter(|old| !git::is_ancestor(worktree, old, "HEAD") && git::is_ancestor(worktree, old, &tip));
    let taken = match &old {
        Some(old) => take_since(worktree, old, &tip, merged),
        None => git::take_in(worktree, &remote).inspect_err(|_| {
            let _ = git::run(worktree, &["merge", "--abort"]);
        }),
    };
    if let Err(error) = taken {
        return Err(format!(
            "“{merged}” was merged into {branch} on GitHub, but it conflicts with the work here, so Vixen didn't take it in. Ask the agent to take in what {remote} has of it and resolve the conflicts.\n\n{error}"
        ));
    }
    Ok(old.map(|_| tip))
}

/// Put what changed from `old` to `tip` on top of the worktree's branch, as one commit.
fn take_since(worktree: &Path, old: &str, tip: &str, merged: &str) -> Result<(), String> {
    let commit = git::run(worktree, &["commit-tree", &format!("{tip}^{{tree}}"), "-p", old, "-m", &format!("Take in “{merged}”")])?;
    // Kept when it's empty, as when the branch has these changes already: that's no reason to stop.
    git::run(worktree, &["cherry-pick", "--allow-empty", "--keep-redundant-commits", commit.trim()]).map(|_| ()).inspect_err(|_| {
        let _ = git::run(worktree, &["cherry-pick", "--abort"]);
    })
}

/// Before a stacked task's pull request opens: the branch of the task below on GitHub too, as its base.
pub(super) fn push_below(below: &Agent) -> Result<(), String> {
    git::check_worktree(&below.worktree, &below.branch)?;
    git::park_all(&below.worktree, &format!("Work so far on “{}”", below.title))?;
    git::push_branch_over(&below.worktree, &below.branch, below.restack.replaces.as_deref())
        .map(|_| ())
        .map_err(|error| format!("Couldn't push “{}”, which this task builds on: {error}", below.title))
}

/// Aim a pull request at another base branch.
fn retarget(launch: &Launch, url: &str, base: &str) -> Result<(), String> {
    let gh = pull_request::gh(launch)?;
    let output = std::process::Command::new(gh)
        .args(["pr", "edit", url, "--base", base])
        .env_clear()
        .envs(launch.env.clone())
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run gh: {e}"))?;
    if output.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&output.stderr).trim().to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_saved_before_stacks_could_change_owe_nothing() {
        let owed: Owed = serde_json::from_str("{}").unwrap();
        assert!(owed.is_empty() && !owed.told);
    }
}

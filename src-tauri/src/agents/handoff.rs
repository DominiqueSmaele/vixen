//! What Vixen itself tells agents about each other's work, besides their own words: what a
//! worker really changed, how the project's check stands and which files conflict, for its lead;
//! and for any agent, that its changes conflict with another task's.
//!
//! This only informs. It goes along with a message that is sent anyway, and never starts a
//! turn, stops an agent or changes a file. An agent hears of a conflict once, and again only
//! when more files conflict or one comes back.

use std::collections::BTreeMap;

use super::{Agent, AgentManager, Entry, Role, git};

/// How many changed files a report to a lead lists; `agent_read` lists them all.
pub const REPORT_FILES: usize = 30;

/// How many conflicting files are named for each task.
const CONFLICT_FILES: usize = 10;

/// Another agent whose unmerged work conflicts with one's own, and in which files.
struct Clash {
    id: String,
    title: String,
    parent_id: Option<String>,
    files: Vec<String>,
}

impl AgentManager {
    /// The agents whose work really conflicts with agent `id`'s, as of their last turns. Not
    /// ones only changing the same files, nor ones merged, archived or gone since. None when
    /// the user switched telling agents off.
    fn clashes(&self, id: &str) -> Vec<Clash> {
        if !self.options.lock().unwrap().tell_conflicts {
            return Vec::new();
        }
        let agents = self.agents.lock().unwrap();
        let Some(me) = agents.get(id) else { return Vec::new() };
        me.agent
            .conflicts
            .iter()
            .filter(|(_, files)| !files.is_empty())
            .filter_map(|(other, files)| {
                let other = &agents.get(other)?.agent;
                (other.archived.is_none() && !other.merged).then(|| Clash {
                    id: other.id.clone(),
                    title: other.title.clone(),
                    parent_id: other.parent_id.clone(),
                    files: files.clone(),
                })
            })
            .collect()
    }

    /// What to tell agent `id`, with a message on its way to it, about conflicts it hasn't
    /// heard of. They count as told from here on, and the conversation says so.
    pub(super) fn conflict_note(&self, id: &str) -> Option<String> {
        if !self.options.lock().unwrap().tell_conflicts {
            return None;
        }
        // A lead hears about its own workers in their reports.
        let clashes: Vec<Clash> = self.clashes(id).into_iter().filter(|clash| clash.parent_id.as_deref() != Some(id)).collect();
        let now: BTreeMap<String, Vec<String>> = clashes.iter().map(|clash| (clash.id.clone(), clash.files.clone())).collect();
        // Compared and set under one lock, so two messages at once don't both tell it.
        let (fresh, index) = self
            .change(id, false, |saved| {
                if saved.agent.told_conflicts == now {
                    return (Vec::new(), None);
                }
                let told = std::mem::replace(&mut saved.agent.told_conflicts, now);
                let fresh: Vec<Clash> = clashes.into_iter().filter(|clash| clash.files.iter().any(|file| !told.get(&clash.id).is_some_and(|told| told.contains(file)))).collect();
                let index = (!fresh.is_empty()).then(|| {
                    let with: Vec<String> = fresh.iter().map(|clash| format!("“{}” in {}", clash.title, file_list(&clash.files))).collect();
                    saved.transcript.push(Entry::Notice { text: format!("Told the agent that its changes conflict with {}.", with.join(", and with ")), is_error: false })
                });
                self.persist(saved);
                (fresh, index)
            })
            .ok()?;
        self.emit_entry(id, index?);
        let lines: Vec<String> = fresh.iter().map(|clash| format!("- “{}”: {}", clash.title, file_list(&clash.files))).collect();
        Some(format!(
            "[Vixen] Your changes conflict with other work on this project that isn't merged yet, as of each agent's last turn:\n{}\n\
             This is only for you to know: carry on with your own task, and leave the other's work to it. Where you have a choice, keep your changes to these files small, and mention the conflict when you report.",
            lines.join("\n")
        ))
    }

    /// The conflicts of worker `id`, for its lead, as of the agents' last turns. Empty without any.
    pub fn worker_conflicts(&self, id: &str) -> String {
        let clashes = self.clashes(id);
        if clashes.is_empty() {
            return String::new();
        }
        let lead = self.agent(id).ok().and_then(|agent| agent.parent_id);
        let mut out = "Conflicts with work that isn't merged yet:".to_string();
        let mut in_team = false;
        for clash in &clashes {
            let whose = if lead.as_deref() == Some(clash.id.as_str()) {
                in_team = true;
                "your own work".to_string()
            } else if lead.is_some() && clash.parent_id == lead {
                in_team = true;
                format!("your worker “{}” (id {})", clash.title, clash.id)
            } else {
                format!("another task, “{}”", clash.title)
            };
            out.push_str(&format!("\n- {whose}: {}", file_list(&clash.files)));
        }
        if in_team {
            out.push_str("\nMerge one side first and commit it; then have the other worker merge your branch into its own and resolve the conflict, before you merge that one.");
        }
        out
    }

    /// What worker `id` changed, how the project's check stands on those files, and what they
    /// conflict with, all as of now. Lists `most` files. Empty for a reviewer, which changes
    /// nothing, and for a worker that isn't set up yet. Runs git, so it takes a moment.
    pub(super) fn handoff(&self, id: &str, most: usize) -> String {
        // The turn that just ended may not be measured yet: its conflicts would be the last turn's.
        let _ = self.measure_now(id);
        let Ok(agent) = self.agent(id) else { return String::new() };
        if agent.role != Role::Worker || agent.base_commit.is_empty() {
            return String::new();
        }
        let mut parts = self.work_of(&agent, most, ", which agent_read lists");
        parts.push(self.worker_conflicts(id));
        parts.retain(|part| !part.is_empty());
        parts.join("\n")
    }

    /// The files `agent` changed in its worktree, at most `most`, and how the project's check stands
    /// on them. `rest` says where to find those left out.
    pub(super) fn work_of(&self, agent: &Agent, most: usize, rest: &str) -> Vec<String> {
        let changes = git::fingerprint(&agent.worktree)
            .and_then(|tree| git::diff_trees(&agent.worktree, &["--numstat", "--no-renames"], &agent.base_commit, &tree).map(|numstat| (tree, numstat)));
        match changes {
            Err(error) => vec![format!("Changed files: Vixen couldn't tell. {error}")],
            Ok((_, numstat)) if numstat.trim().is_empty() => vec!["Changed files: none.".to_string()],
            Ok((tree, numstat)) => {
                vec![changed_files(&numstat, most, rest), check_line(self.check_command(&agent.id).is_some(), agent.check.passed.as_ref() == Some(&tree), agent.check.failures)]
            }
        }
    }

    /// `handoff` without holding up other work, for a lead that asks through its tools.
    pub async fn handoff_now(&self, id: &str, most: usize) -> String {
        let Some(this) = self.this.upgrade() else { return String::new() };
        let id = id.to_string();
        tokio::task::spawn_blocking(move || this.handoff(&id, most)).await.unwrap_or_default()
    }
}

/// "a.rs, b.rs and 3 more", in full paths.
fn file_list(files: &[String]) -> String {
    let shown = files.iter().take(CONFLICT_FILES).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > CONFLICT_FILES { format!("{shown} and {} more", files.len() - CONFLICT_FILES) } else { shown }
}

/// The changed files with the lines each gained and lost, from `git diff --numstat`.
fn changed_files(numstat: &str, most: usize, rest: &str) -> String {
    let files: Vec<String> = numstat
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let (added, removed, path) = (fields.next()?, fields.next()?, fields.next()?);
            // Git counts no lines in a file that isn't text.
            Some(if added == "-" { format!("- {path} (not text)") } else { format!("- {path} (+{added} -{removed})") })
        })
        .collect();
    let mut out = format!("Changed files ({}):\n{}", files.len(), files.iter().take(most).cloned().collect::<Vec<_>>().join("\n"));
    if files.len() > most {
        out.push_str(&format!("\n- and {} more{rest}", files.len() - most));
    }
    out
}

/// How the project's check stands on a worker's files. Only a pass on exactly these files counts as one.
fn check_line(has_check: bool, passed_on_these: bool, failures: u32) -> String {
    match (has_check, passed_on_these, failures) {
        (false, ..) => "Check: this project has none set up.".into(),
        (true, true, _) => "Check: the project's check passes on these files.".into(),
        (true, false, 0) => "Check: the project's check hasn't passed on these files yet; it didn't run to its end.".into(),
        (true, false, 1) => "Check: the project's check failed the last time it ran.".into(),
        (true, false, failures) => format!("Check: the project's check failed the last {failures} times it ran."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_files_come_with_their_lines_and_a_long_list_is_cut() {
        assert_eq!(changed_files("3\t1\tsrc/a b.rs\n-\t-\tlogo.png\n", 5, ", which agent_read lists"), "Changed files (2):\n- src/a b.rs (+3 -1)\n- logo.png (not text)");
        assert_eq!(changed_files("1\t0\ta\n1\t0\tb\n1\t0\tc\n", 1, ", which agent_read lists"), "Changed files (3):\n- a (+1 -0)\n- and 2 more, which agent_read lists");
    }

    #[test]
    fn a_check_only_counts_as_passed_on_the_files_it_passed_on() {
        assert!(check_line(true, true, 0).contains("passes on these files"));
        assert!(check_line(true, false, 0).contains("hasn't passed on these files yet"));
        assert!(check_line(true, false, 3).contains("failed the last 3 times"));
        assert!(check_line(false, false, 0).contains("none set up"));
    }

    #[test]
    fn a_long_list_of_conflicts_is_cut() {
        let files: Vec<String> = (0..12).map(|n| format!("f{n}")).collect();
        assert!(file_list(&files).ends_with("f9 and 2 more"));
        assert_eq!(file_list(&files[..2]), "f0, f1");
    }
}

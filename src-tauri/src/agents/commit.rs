//! Committing an agent's work for the user. A small model writes the commit message from the
//! task, what the agent said and its changes, so finishing never waits on the user to write
//! one: its first line also titles a pull request, and the rest describes it. Commit and
//! Commit & Push keep the worktree, so the agent can go on working; merging and pull requests
//! (in `mod.rs`) take the same message when none is given.

use super::{Agent, AgentManager, Entry, Role, git};

/// The most of the patch a message is written from: enough to see what changed, without
/// making the question slow or costly. The list of changed files always goes in whole.
const MESSAGE_DIFF_LIMIT: usize = 12_000;
/// The most of the user's messages, and of the agent's last reply, that is quoted.
const MESSAGE_TEXT_LIMIT: usize = 3_000;
/// How long writing a message may take before the task's title stands in for it.
const MESSAGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);
/// The longest first line kept: git and GitHub cut longer ones short.
const SUBJECT_LIMIT: usize = 72;

pub(crate) const COMMIT_SYSTEM: &str = "You write git commit messages for the work of a coding agent. Reply with the commit message only.";

impl AgentManager {
    /// A commit message for the agent's work: what committing now would add, or with
    /// `whole_branch` everything on its branch, as a pull request's title and description.
    pub async fn write_commit_message(&self, id: &str, whole_branch: bool) -> Result<String, String> {
        let (agent, _) = self.finishable(id)?;
        Ok(self.written_message(&agent, whole_branch).await)
    }

    /// `message`, or one written for the agent's work when it's empty.
    pub(super) async fn message_or_written(&self, agent: &Agent, message: &str, whole_branch: bool) -> String {
        match message.trim() {
            "" => self.written_message(agent, whole_branch).await,
            given => given.to_string(),
        }
    }

    /// A message a small model writes; the task's title when there's nothing to describe or
    /// the model couldn't answer, so committing never fails for want of one.
    async fn written_message(&self, agent: &Agent, whole_branch: bool) -> String {
        let (worktree, from) = (agent.worktree.clone(), if whole_branch { agent.base_commit.clone() } else { "HEAD".to_string() });
        let changes = tokio::task::spawn_blocking(move || git::described_changes(&worktree, &from)).await.ok().and_then(Result::ok);
        let Some((files, patch)) = changes.filter(|(files, _)| !files.trim().is_empty()) else {
            return agent.title.clone();
        };
        let entries = self.transcript(&agent.id).unwrap_or_default();
        let question = commit_question(&agent.title, &entries, &files, &patch);
        let answer = tokio::time::timeout(MESSAGE_TIMEOUT, self.ask_small_model(&agent.id, COMMIT_SYSTEM, &question)).await.ok().flatten();
        answer.as_deref().and_then(clean_commit_message).unwrap_or_else(|| agent.title.clone())
    }

    /// Commit everything the agent changed on its own branch. The worktree and the agent
    /// stay. Returns a sentence to show.
    pub async fn commit(&self, id: &str, message: &str) -> Result<String, String> {
        let (agent, _) = self.finishable(id)?;
        if agent.role == Role::Reviewer {
            return Err("A reviewer changes nothing, so there's nothing to commit.".into());
        }
        let message = self.message_or_written(&agent, message, false).await;
        let (worktree, committing) = (agent.worktree.clone(), message.clone());
        let committed = tokio::task::spawn_blocking(move || git::commit_all(&worktree, &committing)).await.map_err(|e| e.to_string())??;
        if !committed {
            return Err("There's nothing new to commit: everything the agent changed is committed already.".into());
        }
        let text = format!("Committed “{}” on {}.", subject_of(&message), agent.branch);
        self.note(id, text.clone(), false)?;
        Ok(text)
    }

    /// Commit everything and push the agent's branch to origin, without a pull request.
    /// The worktree and the agent stay. Returns a sentence to show.
    pub async fn push(&self, id: &str, message: &str) -> Result<String, String> {
        let (agent, project) = self.finishable(id)?;
        match agent.role {
            Role::Reviewer => return Err("A reviewer changes nothing, so there's nothing to push.".into()),
            Role::Worker => return Err("A worker's branch goes into its lead's branch. Merge it instead.".into()),
            _ => {}
        }
        if !git::has_remote(&project.path) {
            return Err("This project has no remote called origin to push to.".into());
        }
        // Its stack changed: the branch changes first, so a discarded task's commits aren't pushed.
        self.settle_before_finishing(&agent).await?;
        let agent = self.agent(id)?;
        let message = self.message_or_written(&agent, message, false).await;
        let (pushing, committing) = (agent.clone(), message.clone());
        let pushed = tokio::task::spawn_blocking(move || -> Result<bool, String> {
            let committed = git::commit_all(&pushing.worktree, &committing)?;
            if git::commits_ahead(&pushing.worktree, &pushing.base_branch, &pushing.branch)? == 0 {
                return Err(format!("There's nothing on this branch that {} doesn't have yet.", pushing.base_branch));
            }
            git::push_branch_over(&pushing.worktree, &pushing.branch, pushing.restack.replaces.as_deref())?;
            Ok(committed)
        })
        .await
        .map_err(|e| e.to_string())?;
        if pushed.is_ok() {
            self.pushed(id);
        }
        match pushed {
            Ok(committed) => {
                let text = if committed {
                    format!("Committed “{}” and pushed {} to origin.", subject_of(&message), agent.branch)
                } else {
                    format!("Pushed {} to origin.", agent.branch)
                };
                self.note(id, text.clone(), false)?;
                Ok(text)
            }
            Err(error) => {
                self.note(id, format!("Couldn't push: {error}"), true)?;
                Err(error)
            }
        }
    }

    /// Add a line from Vixen to the conversation, which only the user sees.
    pub(super) fn note(&self, id: &str, text: String, is_error: bool) -> Result<(), String> {
        let index = self.update(id, |saved| saved.transcript.push(Entry::Notice { text, is_error }))?;
        self.emit_entry(id, index);
        Ok(())
    }
}

/// What the model is asked: the task in the user's words, the agent's account of it, and the
/// changes, the patch cut short when it's long.
fn commit_question(title: &str, entries: &[Entry], files: &str, patch: &str) -> String {
    let asked: Vec<&str> = entries.iter().filter_map(|entry| if let Entry::User { text, .. } = entry { Some(text.as_str()) } else { None }).collect();
    let asked: String = asked.join("\n---\n").chars().take(MESSAGE_TEXT_LIMIT).collect();
    let reply = entries.iter().rev().find_map(|entry| if let Entry::Assistant { text, .. } = entry { Some(text.as_str()) } else { None }).unwrap_or("");
    let reply: String = reply.chars().take(MESSAGE_TEXT_LIMIT).collect();
    let cut = patch.chars().count() > MESSAGE_DIFF_LIMIT;
    let patch: String = patch.chars().take(MESSAGE_DIFF_LIMIT).collect();
    format!(
        "Write the git commit message for the changes below. The first line sums them up in the imperative mood, in at most \
         {SUBJECT_LIMIT} characters and without a full stop, like \"Add a confirmation page after signing up\". After a blank line \
         comes a short body that says what changed and why, in a few sentences or hyphenated points, for a reviewer who hasn't \
         seen the task. Write in the language the task is written in. Don't say who or what wrote the change, and don't put the \
         message in quotes or a code block.\n\n\
         <task title=\"{title}\">\n{asked}\n</task>\n\n\
         <agent_said_last>\n{reply}\n</agent_said_last>\n\n\
         <files_changed>\n{files}\n</files_changed>\n\n\
         <patch{}>\n{patch}\n</patch>",
        if cut { " cut_short=\"true\"" } else { "" }
    )
}

/// The message in a model's answer: without a code block around it or a label before it, the
/// first line without quotes or a full stop and at most `SUBJECT_LIMIT` characters long. None
/// when there's no first line.
fn clean_commit_message(answer: &str) -> Option<String> {
    let lines: Vec<&str> = answer.lines().map(str::trim_end).filter(|line| !line.trim_start().starts_with("```")).collect();
    let start = lines.iter().position(|line| !line.trim().is_empty())?;
    let first = lines[start].trim();
    let first = ["Commit message:", "commit message:", "Subject:", "subject:"].iter().find_map(|label| first.strip_prefix(label)).unwrap_or(first);
    let first = first.trim().trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '*' | '#' | '“' | '”') || c.is_whitespace());
    let first = first.trim_end_matches('.').split_whitespace().collect::<Vec<_>>().join(" ");
    if first.is_empty() {
        return None;
    }
    let subject = if first.chars().count() <= SUBJECT_LIMIT {
        first
    } else {
        let cut: String = first.chars().take(SUBJECT_LIMIT).collect();
        cut.rsplit_once(' ').map_or(cut.clone(), |(head, _)| head.to_string()).trim_end_matches([',', ';', ':']).to_string()
    };
    let body = lines[start + 1..].join("\n");
    let body = body.trim_matches('\n').trim();
    Some(if body.is_empty() { subject } else { format!("{subject}\n\n{body}") })
}

/// A commit message's first line.
fn subject_of(message: &str) -> &str {
    message.lines().next().unwrap_or(message).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_the_commit_messages_models_write() {
        assert_eq!(clean_commit_message("Add made.txt\n\nThe task needed it."), Some("Add made.txt\n\nThe task needed it.".into()));
        assert_eq!(clean_commit_message("```\nCommit message: \"Add made.txt.\"\n\n- Write the file\n```\n"), Some("Add made.txt\n\n- Write the file".into()));
        assert_eq!(clean_commit_message("Fix the login loop"), Some("Fix the login loop".into()));
        assert_eq!(clean_commit_message(" \n```\n```"), None);
        let long = clean_commit_message(&"word ".repeat(30)).unwrap();
        assert!(long.chars().count() <= SUBJECT_LIMIT && long.ends_with("word"), "{long}");
    }

    #[test]
    fn asks_about_the_task_the_agents_last_reply_and_the_changes() {
        let entries = [
            Entry::User { text: "Make the file".into(), images: Vec::new() },
            Entry::Assistant { text: "Working on it".into(), live: false },
            Entry::Assistant { text: "Wrote made.txt".into(), live: false },
        ];
        let question = commit_question("Make a file", &entries, "made.txt | 1 +", &"+made\n".repeat(5_000));
        assert!(question.contains("<task title=\"Make a file\">\nMake the file\n</task>"), "{question}");
        assert!(question.contains("Wrote made.txt") && !question.contains("Working on it"), "only the last reply");
        assert!(question.contains("made.txt | 1 +"));
        assert!(question.contains("cut_short=\"true\""), "a long patch is cut and says so");
        assert!(question.len() < MESSAGE_DIFF_LIMIT + 2 * MESSAGE_TEXT_LIMIT + 2_000);
    }
}

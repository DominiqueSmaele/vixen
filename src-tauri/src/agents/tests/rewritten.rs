//! Branches Vixen rewrites after they were pushed, and work that isn't on a task's branch: none of
//! it is lost, and nobody else's commits are replaced.

use super::*;

/// A task that wrote `made.txt`, idle.
async fn wrote(fixture: &Fixture) -> Agent {
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await.agent
}

/// An idle task on top of `below`, with `file` in its worktree.
async fn on_top_of(fixture: &Fixture, below: &str, file: &str) -> Agent {
    let id = fixture.manager.create_picked(&fixture.project.id, "Look around", stacked_on(below)).unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    std::fs::write(agent.worktree.join(file), format!("{file}\n")).unwrap();
    agent
}

/// Push `file` to `branch` on `remote` from a clone, as a colleague would, and have the project fetch it.
fn colleague_pushes(fixture: &Fixture, remote: &std::path::Path, branch: &str, file: &str) {
    let other = fixture.test.root.join("colleague");
    git::run(&fixture.test.root, &["clone", "--quiet", "--branch", branch, remote.to_str().unwrap(), other.to_str().unwrap()]).unwrap();
    commit_file(&other, file);
    git::run(&other, &["push", "--quiet", "origin", branch]).unwrap();
    git::run(&fixture.test.repo, &["fetch", "--quiet", "--all"]).unwrap();
}

async fn settled(fixture: &Fixture, id: &str) {
    fixture.wait_until(|| fixture.manager.agent(id).is_ok_and(|agent| agent.restack.is_empty()) && !fixture.manager.is_settling(id)).await;
}

#[tokio::test]
async fn a_stack_change_never_replaces_a_colleagues_commit_that_was_fetched() {
    let fixture = Fixture::new("rewritten-colleague");
    let remote = with_remote(&fixture);
    let below = wrote(&fixture).await;
    let above = on_top_of(&fixture, &below.id, "mine.txt").await;
    fixture.manager.push(&above.id, "Add mine").await.unwrap();
    colleague_pushes(&fixture, &remote, &above.branch, "theirs.txt");

    fixture.manager.discard(&below.id).await.unwrap();
    settled(&fixture, &above.id).await;
    assert!(fixture.manager.push(&above.id, "").await.is_err(), "a push that would drop their commit is refused");
    assert!(git::run(&remote, &["cat-file", "-e", &format!("{}:theirs.txt", above.branch)]).is_ok());
}

#[tokio::test]
async fn work_merged_on_github_into_a_branch_rewritten_since_comes_in_without_the_discarded_commits() {
    let fixture = Fixture::new("rewritten-landed");
    let remote = with_remote(&fixture);
    let below = wrote(&fixture).await;
    let middle = on_top_of(&fixture, &below.id, "middle.txt").await;
    fixture.manager.push(&middle.id, "Add middle").await.unwrap();
    let top = on_top_of(&fixture, &middle.id, "top.txt").await;
    fixture.manager.discard(&below.id).await.unwrap();
    settled(&fixture, &middle.id).await;
    settled(&fixture, &top.id).await;

    // GitHub still has the middle branch with the discarded work, and merges the top one into that.
    colleague_pushes(&fixture, &remote, &middle.branch, "top.txt");
    fixture.manager.landed(&fixture.manager.agent(&top.id).unwrap());
    settled(&fixture, &middle.id).await;
    let files = git::run(&middle.worktree, &["ls-tree", "--name-only", "HEAD"]).unwrap();
    assert!(files.contains("top.txt") && files.contains("middle.txt") && !files.contains("made.txt"), "{files}");

    fixture.manager.push(&middle.id, "").await.unwrap();
    let pushed = git::run(&remote, &["ls-tree", "--name-only", &middle.branch]).unwrap();
    assert_eq!(pushed, files, "and the push replaces what GitHub had");
    assert!(fixture.manager.agent(&middle.id).unwrap().restack.replaces.is_none());
}

#[tokio::test]
async fn a_pushed_branch_can_be_pushed_again_after_its_files_were_restored() {
    let fixture = Fixture::new("rewritten-restored");
    let remote = with_remote(&fixture);
    let agent = wrote(&fixture).await;
    fixture.manager.push(&agent.id, "Add made.txt").await.unwrap();
    fixture.manager.restore_checkpoint(&agent.id, agent.checkpoints[0].entry).unwrap();
    std::fs::write(agent.worktree.join("instead.txt"), "instead\n").unwrap();

    fixture.manager.push(&agent.id, "Add instead.txt").await.unwrap();
    let pushed = git::run(&remote, &["ls-tree", "--name-only", &agent.branch]).unwrap();
    assert!(pushed.contains("instead.txt") && !pushed.contains("made.txt"), "{pushed}");
}

#[tokio::test]
async fn a_pushed_branch_can_be_pushed_again_after_a_merge_that_failed_once_it_was_rebased() {
    let fixture = Fixture::new("rewritten-merge-failed");
    let remote = with_remote(&fixture);
    let agent = wrote(&fixture).await;
    fixture.manager.push(&agent.id, "Add made.txt").await.unwrap();
    commit_file(&fixture.test.repo, "other.txt");
    // In the way in the project's own checkout, so git won't move it.
    std::fs::write(fixture.test.repo.join("made.txt"), "the user's\n").unwrap();
    fixture.manager.merge(&agent.id, "").await.unwrap_err();

    fixture.manager.push(&agent.id, "").await.unwrap();
    let pushed = git::run(&remote, &["ls-tree", "--name-only", &agent.branch]).unwrap();
    assert!(pushed.contains("other.txt") && pushed.contains("made.txt"), "{pushed}");
}

#[tokio::test]
async fn a_stack_follows_a_remote_that_isnt_called_origin() {
    let fixture = Fixture::new("rewritten-remote-name");
    let remote = with_remote(&fixture);
    git::run(&fixture.test.repo, &["remote", "rename", "origin", "github"]).unwrap();
    let below = wrote(&fixture).await;
    fixture.manager.push(&below.id, "Add made.txt").await.unwrap();
    let above = on_top_of(&fixture, &below.id, "top.txt").await;
    colleague_pushes(&fixture, &remote, &below.branch, "top.txt");
    fixture.manager.landed(&above);
    settled(&fixture, &below.id).await;
    assert!(below.worktree.join("top.txt").exists());
}

#[tokio::test]
async fn commits_made_off_the_tasks_branch_are_kept_when_it_is_archived() {
    let fixture = Fixture::new("rewritten-detached");
    let agent = wrote(&fixture).await;
    fixture.manager.push(&agent.id, "Add made.txt").await.unwrap_err();
    git::run(&agent.worktree, &["checkout", "--quiet", "--detach"]).unwrap();
    commit_file(&agent.worktree, "detached.txt");
    let commit = git::run(&agent.worktree, &["rev-parse", "HEAD"]).unwrap().trim().to_string();

    fixture.manager.archive(&agent.id).await.unwrap();
    assert!(!git::run(&fixture.test.repo, &["for-each-ref", "--contains", &commit]).unwrap().is_empty(), "a ref keeps git from cleaning it up");
    fixture.manager.restore(&agent.id).unwrap();
    fixture.wait_for(&agent.id, AgentStatus::Idle).await;
    let said = entry_texts(&fixture.manager.transcript(&agent.id).unwrap());
    assert!(said.contains("isn't where the worktree was") && said.contains("It's in commit"), "{said}");
}

#[tokio::test]
async fn a_repository_the_agent_made_in_its_worktree_keeps_the_task_until_its_work_is_pushed() {
    let fixture = Fixture::new("rewritten-nested");
    let agent = wrote(&fixture).await;
    let tool = agent.worktree.join("tools/x");
    std::fs::create_dir_all(&tool).unwrap();
    git::run(&tool, &["init", "--quiet", "--initial-branch=main"]).unwrap();
    commit_file(&tool, "tool.txt");

    for error in [fixture.manager.archive(&agent.id).await.unwrap_err(), fixture.manager.merge(&agent.id, "Add a tool").await.unwrap_err()] {
        assert!(error.contains("“tools/x” is a git repository of its own"), "{error}");
    }
    assert!(tool.join("tool.txt").exists());
    std::fs::rename(&tool, fixture.test.root.join("x")).unwrap();
    fixture.manager.archive(&agent.id).await.unwrap();
}

#[tokio::test]
async fn a_push_from_outside_vixen_between_two_updates_is_what_the_next_push_replaces() {
    let fixture = Fixture::new("rewritten-outside");
    let remote = with_remote(&fixture);
    let agent = wrote(&fixture).await;
    let main_moves = |file: &str| commit_file(&fixture.test.repo, file);
    fixture.manager.push(&agent.id, "Add made.txt").await.unwrap();
    main_moves("one.txt");
    fixture.manager.update_from_base(&agent.id).await.unwrap();
    git::run(&agent.worktree, &["push", "--quiet", "--force-with-lease", "origin", &agent.branch]).unwrap();
    main_moves("two.txt");
    fixture.manager.update_from_base(&agent.id).await.unwrap();

    fixture.manager.push(&agent.id, "").await.unwrap();
    assert_eq!(tip_of(&remote, &agent.branch), tip_of(&agent.worktree, "HEAD"));
}

#[tokio::test]
async fn a_branch_rewritten_twice_before_a_push_still_replaces_what_was_pushed() {
    let fixture = Fixture::new("rewritten-twice");
    let remote = with_remote(&fixture);
    let agent = wrote(&fixture).await;
    fixture.manager.push(&agent.id, "Add made.txt").await.unwrap();
    for file in ["one.txt", "two.txt"] {
        commit_file(&fixture.test.repo, file);
        fixture.manager.update_from_base(&agent.id).await.unwrap();
    }
    fixture.manager.push(&agent.id, "").await.unwrap();
    assert_eq!(tip_of(&remote, &agent.branch), tip_of(&agent.worktree, "HEAD"));
}

#[tokio::test]
async fn merging_when_ready_pushes_the_same_files_again_when_they_are_in_new_commits() {
    let fixture = Fixture::new("rewritten-same-files");
    fixture.manager.set_options(AgentOptions { watch_pull_requests: true, archive_merged: true, ..AgentOptions::default() });
    let (root, id, head) = green_pull_request(&fixture).await;
    let agent = fixture.manager.agent(&id).unwrap();
    // As when the task below it was squashed into main: the same files, in other commits.
    git::run(&agent.worktree, &["commit", "--quiet", "--amend", "-m", "The same again"]).unwrap();
    fixture.manager.update(&id, |saved| saved.agent.restack.replaces = Some(head.clone())).unwrap();

    // GitHub still has the old commits: they aren't someone else's.
    fixture.manager.check_pull_requests().await;
    let remote = fixture.test.root.join("remote.git");
    fixture.wait_until(|| tip_of(&remote, &agent.branch) == tip_of(&agent.worktree, "HEAD")).await;
    fixture.wait_until(|| fixture.manager.agent(&id).unwrap().restack.replaces.is_none() && !fixture.manager.finishing.lock().unwrap().contains_key(&id)).await;
    assert!(fixture.manager.agent(&id).unwrap().merge_when_ready.on);
    assert!(merges_asked(&root).is_empty());

    let now = std::fs::read_to_string(root.join("pr.json")).unwrap().replace(&head, &tip_of(&agent.worktree, "HEAD"));
    std::fs::write(root.join("pr.json"), now).unwrap();
    fixture.manager.check_pull_requests().await;
    assert_eq!(merges_asked(&root).len(), 1);
}

fn tip_of(repo: &std::path::Path, name: &str) -> String {
    git::run(repo, &["rev-parse", name]).unwrap().trim().to_string()
}

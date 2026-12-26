//! Looking again soon after a pull request changed or its base branch moved: that it ends, that one
//! follow replaces another, and that what merges on its own does so once, on what GitHub knows.

use super::*;

const URL: &str = "https://github.com/acme/app/pull/7";

/// A `gh` with a file `pr-N.json` for each pull request, which it merges one at a time: it notes in
/// `overlapped` when it's asked to merge one while it still merges another.
fn github(fixture: &Fixture) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let (bin, root) = (fixture.test.root.join("bin"), fixture.test.root.clone());
    std::fs::create_dir_all(&bin).unwrap();
    let script = r#"#!/bin/sh
cd 'ROOT'
echo "$*" >> gh.log
case "$1 $2" in
  'pr view') cat "pr-${3##*/}.json" ;;
  'pr merge')
    mkdir merging 2>/dev/null || touch overlapped
    sleep 0.1
    if [ -f moved ]; then rm moved; rmdir merging; echo 'Base branch was modified. Review and try the merge again.' >&2; exit 1; fi
    sed 's/"OPEN"/"MERGED"/' "pr-${3##*/}.json" > pr.new && mv pr.new "pr-${3##*/}.json"
    rmdir merging ;;
  api*) echo '[]' ;;
esac
"#;
    std::fs::write(bin.join("gh"), script.replace("ROOT", root.to_str().unwrap())).unwrap();
    std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    root
}

fn says(root: &Path, number: u32, head: &str, mergeable: &str) {
    let state = if mergeable == "MERGEABLE" { "CLEAN" } else { mergeable };
    let view = json!({"state": "OPEN", "isDraft": false, "headRefOid": head, "baseRefName": "main", "mergeable": mergeable, "mergeStateStatus": state,
        "reviews": [], "comments": [], "reviewDecision": "", "statusCheckRollup": []});
    std::fs::write(root.join(format!("pr-{number}.json")), view.to_string()).unwrap();
}

/// An idle task with its work pushed, in pull request `number` that GitHub says can merge.
async fn task(fixture: &Fixture, root: &Path, number: u32) -> String {
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    let worktree = fixture.wait_for(&id, AgentStatus::Idle).await.agent.worktree;
    fixture.manager.push(&id, "Write it").await.unwrap();
    says(root, number, git::run(&worktree, &["rev-parse", "HEAD"]).unwrap().trim(), "MERGEABLE");
    fixture.manager.update(&id, |saved| saved.agent.pull_request = Some(URL.replace("/7", &format!("/{number}")))).unwrap();
    id
}

/// Have the task merge on its own, its work pushed already.
fn merges_when_ready(fixture: &Fixture, id: &str) {
    let worktree = fixture.manager.agent(id).unwrap().worktree;
    let files = git::fingerprint(&worktree).unwrap();
    fixture
        .manager
        .update(id, |saved| {
            saved.agent.merge_when_ready.on = true;
            saved.agent.merge_when_ready.pushed = Some(files);
        })
        .unwrap();
}

fn look_after(fixture: &Fixture, milliseconds: &[u64]) {
    fixture.manager.pull_request_follows.lock().unwrap().looks = milliseconds.iter().map(|after| Duration::from_millis(*after)).collect();
}

fn is_following(fixture: &Fixture, id: &str) -> bool {
    fixture.manager.pull_request_follows.lock().unwrap().is_following(id)
}

fn asked(root: &Path, what: &str) -> usize {
    std::fs::read_to_string(root.join("gh.log")).unwrap_or_default().lines().filter(|line| line.starts_with(what)).count()
}

fn conflicts(fixture: &Fixture, id: &str) -> Option<bool> {
    fixture.manager.agent(id).unwrap().pull_request_watch.status.and_then(|status| status.conflicts)
}

#[tokio::test]
async fn a_change_is_looked_at_until_github_worked_it_out_and_tells_nothing_with_watching_off() {
    let fixture = Fixture::new("follow-known");
    with_remote(&fixture);
    let root = github(&fixture);
    let id = task(&fixture, &root, 7).await;
    let head = fixture.manager.agent(&id).unwrap().worktree;
    let head = git::run(&head, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
    says(&root, 7, &head, "UNKNOWN");
    merges_when_ready(&fixture, &id);
    look_after(&fixture, &[1; 500]);
    fixture.manager.follow_pull_request(&id);
    fixture.wait_until(|| asked(&root, "pr view") >= 3).await;
    assert!(is_following(&fixture, &id) && conflicts(&fixture, &id).is_none(), "GitHub is still working it out");

    let mut known: Value = serde_json::from_str(&std::fs::read_to_string(root.join("pr-7.json")).unwrap()).unwrap();
    known["mergeable"] = json!("CONFLICTING");
    known["statusCheckRollup"] = json!([{"name": "tests", "status": "COMPLETED", "conclusion": "SUCCESS"}]);
    std::fs::write(root.join("pr-7.new"), known.to_string()).unwrap();
    std::fs::rename(root.join("pr-7.new"), root.join("pr-7.json")).unwrap();
    fixture.wait_until(|| !is_following(&fixture, &id)).await;
    assert_eq!(conflicts(&fixture, &id), Some(true));
    assert_eq!(asked(&root, "pr merge"), 0, "with watching off nothing is merged");
}

#[tokio::test]
async fn a_newer_follow_replaces_the_one_before_and_an_archived_task_has_none() {
    let fixture = Fixture::new("follow-replaced");
    with_remote(&fixture);
    let root = github(&fixture);
    let id = task(&fixture, &root, 7).await;
    look_after(&fixture, &[300]);
    for _ in 0..5 {
        fixture.manager.follow_pull_request(&id);
    }
    fixture.wait_until(|| !is_following(&fixture, &id)).await;
    assert_eq!(asked(&root, "pr view"), 1, "only the last one looked");

    fixture.manager.follow_pull_request(&id);
    fixture.manager.archive(&id).await.unwrap();
    fixture.wait_until(|| !is_following(&fixture, &id)).await;
    assert_eq!(asked(&root, "pr view"), 1);
    fixture.manager.follow_pull_request(&id);
    assert!(!is_following(&fixture, &id));
}

#[tokio::test]
async fn pull_requests_that_merge_on_their_own_follow_each_other_one_at_a_time() {
    let fixture = Fixture::new("follow-merges");
    with_remote(&fixture);
    let root = github(&fixture);
    fixture.manager.set_options(AgentOptions { watch_pull_requests: true, archive_merged: true, ..AgentOptions::default() });
    let mut ids = Vec::new();
    for number in [7, 8, 9] {
        ids.push(task(&fixture, &root, number).await);
        merges_when_ready(&fixture, &ids[ids.len() - 1]);
    }
    // GitHub refuses the first merge as another just went in: that's no reason to give up.
    std::fs::write(root.join("moved"), "").unwrap();
    look_after(&fixture, &[5, 10, 200, 500, 1_000, 2_000]);
    for id in &ids {
        fixture.manager.follow_pull_request(id);
    }
    tokio::join!(fixture.manager.check_pull_requests(), fixture.manager.check_pull_requests());
    fixture.wait_until(|| ids.iter().all(|id| fixture.manager.is_archived(id))).await;
    assert_eq!(asked(&root, "pr merge"), 4, "each once, and the refused one again");
    assert!(!root.join("overlapped").exists(), "never two at once");
}

#[tokio::test]
async fn nothing_merges_on_its_own_before_github_knows_of_conflicts_or_its_workflows_had_time_to_start() {
    let fixture = Fixture::new("follow-early");
    with_remote(&fixture);
    let root = github(&fixture);
    let id = task(&fixture, &root, 7).await;
    fixture.manager.set_options(AgentOptions { watch_pull_requests: true, ..AgentOptions::default() });
    let worktree = fixture.manager.agent(&id).unwrap().worktree;
    std::fs::create_dir_all(worktree.join(".github/workflows")).unwrap();
    std::fs::write(worktree.join(".github/workflows/tests.yml"), "on: push\n").unwrap();
    fixture.manager.push(&id, "Test it").await.unwrap();
    let head = git::run(&worktree, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
    merges_when_ready(&fixture, &id);

    says(&root, 7, &head, "UNKNOWN");
    fixture.manager.check_pull_requests().await;
    fixture.manager.check_pull_requests().await;
    assert_eq!(asked(&root, "pr merge"), 0, "it may conflict");

    says(&root, 7, &head, "MERGEABLE");
    fixture.manager.pull_request_follows.lock().unwrap().quiet_with_workflows = Duration::from_hours(1);
    fixture.manager.check_pull_requests().await;
    fixture.manager.check_pull_requests().await;
    assert_eq!(asked(&root, "pr merge"), 0, "its checks may still be on their way");
    assert!(fixture.manager.agent(&id).unwrap().merge_when_ready.on);

    fixture.manager.pull_request_follows.lock().unwrap().quiet_with_workflows = Duration::ZERO;
    fixture.manager.check_pull_requests().await;
    assert_eq!(asked(&root, "pr merge"), 1);
}

#[tokio::test]
async fn a_merge_on_github_shows_the_other_tasks_what_conflicts_and_updating_takes_it_in() {
    let fixture = Fixture::new("base-moved");
    with_remote(&fixture);
    let root = github(&fixture);
    let merging = task(&fixture, &root, 7).await;
    let (clashing, other) = (task(&fixture, &root, 8).await, task(&fixture, &root, 9).await);
    let (clash_tree, other_tree) = (fixture.manager.agent(&clashing).unwrap().worktree, fixture.manager.agent(&other).unwrap().worktree);
    std::fs::write(clash_tree.join("readme.md"), "mine\n").unwrap();
    std::fs::write(other_tree.join("other.txt"), "other\n").unwrap();
    // What GitHub does as it merges: the task's commits are in main, and so is someone else's.
    let merging_tree = fixture.manager.agent(&merging).unwrap().worktree;
    git::run(&merging_tree, &["push", "--quiet", "origin", "HEAD:main"]).unwrap();
    push_to_main(&fixture, "readme.md", "theirs\n");
    let main = git::run(&fixture.test.repo, &["rev-parse", "main"]).unwrap();
    look_after(&fixture, &[1, 2]);

    let head = git::run(&merging_tree, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
    // GitHub says its checks are done with.
    let done = std::fs::read_to_string(root.join("pr-7.json"))
        .unwrap()
        .replace(r#""statusCheckRollup":[]"#, r#""statusCheckRollup":[{"name":"tests","status":"COMPLETED","conclusion":"SUCCESS"}]"#);
    std::fs::write(root.join("pr-7.json"), done).unwrap();
    fixture.manager.merge_pull_request(&merging, &head).await.unwrap();

    fixture.wait_until(|| fixture.manager.agent(&clashing).unwrap().base_conflicts == Some(vec!["readme.md".into()])).await;
    fixture.wait_until(|| fixture.manager.agent(&other).unwrap().behind == 2).await;
    let agent = fixture.manager.agent(&other).unwrap();
    assert_eq!((agent.newest_base.as_str(), agent.base_conflicts), ("origin/main", Some(vec![])));
    fixture.wait_until(|| conflicts(&fixture, &clashing).is_some() && conflicts(&fixture, &other).is_some()).await;

    let shown: Vec<String> = fixture.manager.diff(&merging).await.unwrap().files.into_iter().map(|file| file.path).collect();
    assert_eq!(shown, ["made.txt"], "the merged task still shows what it changed");

    let said = fixture.manager.update_from_base(&other).await.unwrap();
    assert!(said.contains("origin/main"), "{said}");
    assert_eq!(std::fs::read_to_string(other_tree.join("readme.md")).unwrap(), "theirs\n");
    assert_eq!(std::fs::read_to_string(other_tree.join("other.txt")).unwrap(), "other\n");
    let agent = fixture.manager.agent(&other).unwrap();
    assert!(agent.behind == 0 && !agent.changed_files.contains(&"readme.md".into()), "{:?}", agent.changed_files);
    assert_eq!(git::run(&fixture.test.repo, &["rev-parse", "main"]).unwrap(), main, "the user's own main stays as it was");
    let refused = fixture.manager.update_from_base(&clashing).await.unwrap_err();
    assert!(refused.contains("readme.md") && std::fs::read_to_string(clash_tree.join("readme.md")).unwrap() == "mine\n", "{refused}");
    assert!(fixture.manager.moving_bases.lock().unwrap().is_empty());
}

#[tokio::test]
async fn merges_at_the_same_moment_all_reach_the_other_tasks() {
    let fixture = Fixture::new("base-moved-twice");
    with_remote(&fixture);
    let root = github(&fixture);
    let (merged, other) = (task(&fixture, &root, 7).await, task(&fixture, &root, 8).await);
    let merged = fixture.manager.agent(&merged).unwrap();
    for number in 1..=5 {
        push_to_main(&fixture, &format!("{number}.txt"), "merged\n");
        fixture.manager.base_moved(&merged);
    }
    fixture.wait_until(|| fixture.manager.agent(&other).unwrap().behind == 5).await;
    fixture.wait_until(|| fixture.manager.moving_bases.lock().unwrap().is_empty()).await;
}

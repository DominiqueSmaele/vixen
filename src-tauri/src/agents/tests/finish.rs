//! Finishing a task from its bar: that only the commit shown is merged, once, by one git step at a
//! time, and that what a failed or queued merge leaves is how it really is.

use super::super::pull_request_status::Why;
use super::*;

const URL: &str = "https://github.com/acme/app/pull/7";

/// A `gh` that describes pull request #7 as `pr.json` says, and merges it unless told otherwise by
/// a file next to it: `refuse` fails, `lost` merges but fails to say so, `queue` only takes it.
/// `hold-view` and `hold-merge` keep it waiting until they're gone.
fn github(fixture: &Fixture) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let (bin, root) = (fixture.test.root.join("bin"), fixture.test.root.clone());
    std::fs::create_dir_all(&bin).unwrap();
    let script = r#"#!/bin/sh
cd 'ROOT'
echo "$*" >> gh.log
merged() { sed 's/"OPEN"/"MERGED"/' pr.json > pr.new && mv pr.new pr.json; }
case "$1 $2" in
  'pr view') while [ -f hold-view ]; do sleep 0.02; done; cat pr.json ;;
  'pr merge')
    while [ -f hold-merge ]; do sleep 0.02; done
    if [ -f refuse ]; then echo 'Base branch was modified' >&2; exit 1; fi
    if [ -f lost ]; then merged; echo 'connection reset by peer' >&2; exit 1; fi
    if [ ! -f queue ]; then merged; fi ;;
  api*) echo '[]' ;;
esac
"#;
    std::fs::write(bin.join("gh"), script.replace("ROOT", root.to_str().unwrap())).unwrap();
    std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    root
}

fn green(head: &str) -> Value {
    json!({"state": "OPEN", "isDraft": false, "headRefOid": head, "baseRefName": "main", "mergeable": "MERGEABLE", "mergeStateStatus": "CLEAN",
        "reviews": [], "comments": [], "reviewDecision": "", "statusCheckRollup": [{"name": "tests", "status": "COMPLETED", "conclusion": "SUCCESS"}]})
}

fn says(root: &Path, view: &Value) {
    std::fs::write(root.join("pr.json"), view.to_string()).unwrap();
}

/// An idle task whose work is pushed to the green pull request #7: the fake GitHub's folder, the task and its head.
async fn ready(fixture: &Fixture) -> (PathBuf, String, String) {
    with_remote(fixture);
    let root = github(fixture);
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.push(&id, "Write it").await.unwrap();
    let head = head_of(fixture, &id);
    says(&root, &green(&head));
    fixture.manager.update(&id, |saved| saved.agent.pull_request = Some(URL.into())).unwrap();
    (root, id, head)
}

fn head_of(fixture: &Fixture, id: &str) -> String {
    git::run(&fixture.manager.agent(id).unwrap().worktree, &["rev-parse", "HEAD"]).unwrap().trim().to_string()
}

fn merges(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("gh.log")).unwrap_or_default().lines().filter(|line| line.starts_with("pr merge")).map(str::to_string).collect()
}

fn watch(fixture: &Fixture, id: &str) -> pull_request::Watch {
    fixture.manager.agent(id).unwrap().pull_request_watch
}

#[tokio::test]
async fn the_bar_counts_what_is_left_to_commit_and_push() {
    let fixture = Fixture::new("finish-counts");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let local = fixture.manager.branch_state(&id).await.unwrap();
    assert_eq!((local.to_commit, local.to_push, local.ahead, local.pull_requests), (1, None, 0, false), "no remote, so no pull request");
    fixture.manager.commit(&id, "Write it").await.unwrap();
    assert_eq!(fixture.manager.branch_state(&id).await.unwrap().ahead, 1);

    with_remote(&fixture);
    let pushable = fixture.manager.branch_state(&id).await.unwrap();
    assert_eq!((pushable.to_commit, pushable.to_push, pushable.busy), (0, Some(1), false));
    let pushing = fixture.manager.start_git_work(&id, PUSHING).await.unwrap();
    assert!(fixture.manager.branch_state(&id).await.unwrap().busy);
    drop(pushing);

    // A pull request needs a remote that can have one, and gh.
    git::run(&fixture.test.repo, &["remote", "set-url", "origin", "git@github.com:acme/app.git"]).unwrap();
    assert!(!fixture.manager.branch_state(&id).await.unwrap().pull_requests, "no gh");
    github(&fixture);
    assert!(fixture.manager.branch_state(&id).await.unwrap().pull_requests);
}

#[tokio::test]
async fn merging_from_the_bar_merges_the_shown_commit_the_projects_way_and_keeps_the_task() {
    let fixture = Fixture::new("finish-merge");
    let (root, id, head) = ready(&fixture).await;
    let settings = setup::ProjectSettings { merge_method: "squash".into(), ..setup::ProjectSettings::default() };
    fixture.manager.save_project_settings(&fixture.project.id, settings).unwrap();
    assert_eq!(fixture.manager.branch_state(&id).await.unwrap().merge_method, "squash");

    assert_eq!(fixture.manager.merge_pull_request(&id, &head).await.unwrap(), "Merged the pull request into main.");
    assert_eq!(merges(&root), [format!("pr merge {URL} --squash --match-head-commit {head}")]);
    let agent = fixture.manager.agent(&id).unwrap();
    assert!(agent.merged && agent.pull_request_watch.state == "MERGED" && agent.archived.is_none() && agent.worktree.exists());

    assert!(fixture.manager.merge_pull_request(&id, &head).await.unwrap().contains("already"));
    assert_eq!(merges(&root).len(), 1);
}

#[tokio::test]
async fn nothing_but_the_shown_commit_is_merged() {
    let fixture = Fixture::new("finish-shown");
    let (root, id, head) = ready(&fixture).await;
    let worktree = fixture.manager.agent(&id).unwrap().worktree;
    let merge = |head: String| {
        let (manager, id) = (fixture.manager.clone(), id.clone());
        async move { manager.merge_pull_request(&id, &head).await.unwrap_err() }
    };
    assert!(merge("abc".into()).await.contains("changed since you looked"));
    assert!(merge(String::new()).await.contains("changed since you looked"));

    std::fs::write(worktree.join("later.txt"), "later\n").unwrap();
    assert!(merge(head.clone()).await.contains("Commit and push them first"));

    // Committed but not pushed: neither the old commit, nor the new one GitHub doesn't have.
    git::commit_all(&worktree, "Later").unwrap();
    let later = head_of(&fixture, &id);
    assert!(merge(head.clone()).await.contains("changed since you looked"));
    assert!(merge(later.clone()).await.contains("changed since you looked"));

    // Pushed to by someone else.
    says(&root, &green("0123456789012345678901234567890123456789"));
    assert!(merge(later).await.contains("changed since you looked"));
    assert_eq!(merges(&root), Vec::<String>::new());
}

#[tokio::test]
async fn a_file_edited_while_github_answers_stops_the_merge() {
    let fixture = Fixture::new("finish-edited");
    let (root, id, head) = ready(&fixture).await;
    std::fs::write(root.join("hold-view"), "").unwrap();
    let asked = || std::fs::read_to_string(root.join("gh.log")).unwrap_or_default().contains("pr view");
    let (manager, task) = (fixture.manager.clone(), id.clone());
    let merging = tokio::spawn(async move { manager.merge_pull_request(&task, &head).await });
    fixture.wait_until(asked).await;
    std::fs::write(fixture.manager.agent(&id).unwrap().worktree.join("later.txt"), "later\n").unwrap();
    std::fs::remove_file(root.join("hold-view")).unwrap();
    assert!(merging.await.unwrap().unwrap_err().contains("Commit and push them first"));
    assert!(merges(&root).is_empty());
}

#[tokio::test]
async fn a_pull_request_that_isnt_ready_is_never_merged_whatever_was_shown() {
    let fixture = Fixture::new("finish-not-ready");
    let (root, id, head) = ready(&fixture).await;
    // Shown as ready, by a look from before.
    fixture.manager.look_at_pull_request(&id, URL, false, Some(Why::Changed)).await.unwrap();
    let check = |status: &str, conclusion: &str| json!([{"name": "tests", "status": status, "conclusion": conclusion}]);
    for (field, value, why) in [
        ("isDraft", json!(true), "draft"),
        ("mergeable", json!("CONFLICTING"), "conflicts"),
        ("mergeable", json!("UNKNOWN"), "still working out"),
        ("statusCheckRollup", check("IN_PROGRESS", ""), "aren't done yet"),
        ("statusCheckRollup", check("COMPLETED", "FAILURE"), "Not every check"),
        ("statusCheckRollup", check("COMPLETED", "CANCELLED"), "Not every check"),
        ("statusCheckRollup", json!([]), "aren't done yet"),
        ("reviewDecision", json!("CHANGES_REQUESTED"), "asked for changes"),
        ("reviewDecision", json!("REVIEW_REQUIRED"), "needs a review"),
        ("state", json!("CLOSED"), "closed without being merged"),
    ] {
        let mut view = green(&head);
        view[field] = value;
        says(&root, &view);
        let refused = fixture.manager.merge_pull_request(&id, &head).await.unwrap_err();
        assert!(refused.contains(why), "{field}: {refused}");
    }
    // GitHub can't be asked: what was known before doesn't count.
    std::fs::write(root.join("pr.json"), "").unwrap();
    assert!(fixture.manager.merge_pull_request(&id, &head).await.unwrap_err().contains("couldn't check"));
    assert!(merges(&root).is_empty());
}

#[tokio::test]
async fn a_pull_request_without_checks_is_ready_once_none_started_for_a_while() {
    let fixture = Fixture::new("finish-no-checks");
    let (root, id, head) = ready(&fixture).await;
    let mut bare = green(&head);
    bare["statusCheckRollup"] = json!([]);
    says(&root, &bare);
    let look = || fixture.manager.look_at_pull_request(&id, URL, false, Some(Why::Changed));
    look().await.unwrap();
    assert!(!watch(&fixture, &id).status.unwrap().settled, "they may start any moment");
    let earlier = crate::clock::Stamp::from_millis(crate::clock::Stamp::now().millis() - 60_000);
    let a_minute_ago = || fixture.manager.update(&id, |saved| saved.agent.pull_request_watch.status.as_mut().unwrap().quiet_since = earlier).unwrap();
    a_minute_ago();

    // Another commit starts over.
    let mut pushed = bare.clone();
    pushed["headRefOid"] = json!("0123456789012345678901234567890123456789");
    says(&root, &pushed);
    look().await.unwrap();
    assert!(!watch(&fixture, &id).status.unwrap().settled);

    says(&root, &bare);
    look().await.unwrap();
    a_minute_ago();
    look().await.unwrap();
    assert!(watch(&fixture, &id).status.unwrap().settled);
    fixture.manager.merge_pull_request(&id, &head).await.unwrap();
}

#[tokio::test]
async fn of_several_merges_at_once_one_goes_through_and_no_message_starts_a_turn_meanwhile() {
    let fixture = Fixture::new("finish-twice");
    let (root, id, head) = ready(&fixture).await;
    let pushing = fixture.manager.start_git_work(&id, PUSHING).await.unwrap();
    assert_eq!(fixture.manager.merge_pull_request(&id, &head).await.unwrap_err(), PUSHING);
    drop(pushing);

    std::fs::write(root.join("hold-merge"), "").unwrap();
    let clicks: Vec<_> = (0..4)
        .map(|_| {
            let (manager, id, head) = (fixture.manager.clone(), id.clone(), head.clone());
            tokio::spawn(async move { manager.merge_pull_request(&id, &head).await })
        })
        .collect();
    fixture.wait_until(|| !merges(&root).is_empty()).await;
    assert!(fixture.manager.send(&id, "One more thing").is_err());
    assert!(fixture.manager.push(&id, "").await.is_err());
    assert!(fixture.manager.branch_state(&id).await.unwrap().busy);
    // Merging when ready looks at the same moment.
    fixture.manager.update(&id, |saved| saved.agent.merge_when_ready.on = true).unwrap();
    fixture.manager.check_pull_requests().await;
    std::fs::remove_file(root.join("hold-merge")).unwrap();
    let mut merged = 0;
    for click in clicks {
        merged += usize::from(click.await.unwrap().is_ok());
    }
    assert_eq!((merged, merges(&root).len()), (1, 1));
    assert!(!fixture.manager.agent(&id).unwrap().merge_when_ready.on);
}

#[tokio::test]
async fn a_merge_github_refuses_leaves_it_open_says_why_and_can_be_tried_again() {
    let fixture = Fixture::new("finish-refused");
    let (root, id, head) = ready(&fixture).await;
    std::fs::write(root.join("refuse"), "").unwrap();
    assert_eq!(fixture.manager.merge_pull_request(&id, &head).await.unwrap_err(), "Base branch was modified");
    let agent = fixture.manager.agent(&id).unwrap();
    assert!(!agent.merged && agent.pull_request_watch.state == "OPEN" && !fixture.manager.branch_state(&id).await.unwrap().busy);
    assert!(entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("couldn't merge the pull request: Base branch was modified"));

    std::fs::remove_file(root.join("refuse")).unwrap();
    fixture.manager.merge_pull_request(&id, &head).await.unwrap();
    assert!(fixture.manager.agent(&id).unwrap().merged);
}

#[tokio::test]
async fn a_merge_that_went_through_but_seemed_to_fail_counts_once() {
    let fixture = Fixture::new("finish-lost");
    let (root, id, head) = ready(&fixture).await;
    std::fs::write(root.join("lost"), "").unwrap();
    assert!(fixture.manager.merge_pull_request(&id, &head).await.unwrap().contains("merged already"));
    let agent = fixture.manager.agent(&id).unwrap();
    assert!(agent.merged && agent.pull_request_watch.state == "MERGED");
    fixture.manager.check_pull_requests().await;
    assert_eq!(entry_texts(&fixture.manager.transcript(&id).unwrap()).matches("Its pull request was merged").count(), 1);
    assert_eq!(merges(&root).len(), 1);
}

#[tokio::test]
async fn what_follows_from_a_merge_is_done_once_when_a_look_saw_it_first() {
    let fixture = Fixture::new("finish-seen-first");
    let (root, id, head) = ready(&fixture).await;
    let below = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent;
    fixture.wait_for(&below.id, AgentStatus::Idle).await;
    let branch = fixture.manager.agent(&below.id).unwrap().branch;
    fixture
        .manager
        .update(&id, |saved| {
            saved.agent.stacked_on = Some(below.id.clone());
            saved.agent.base_branch = branch;
        })
        .unwrap();
    let agent = fixture.manager.agent(&id).unwrap();
    let mut merged = green(&head);
    merged["state"] = json!("MERGED");
    says(&root, &merged);
    fixture.manager.look_at_pull_request(&id, URL, false, Some(Why::Changed)).await.unwrap();
    assert!(fixture.manager.agent(&below.id).unwrap().restack.pull.is_some(), "the task below takes it in");

    fixture.manager.update(&below.id, |saved| saved.agent.restack.pull = None).unwrap();
    fixture.manager.merged_here(&agent, true, "Merged the pull request.".into());
    assert!(fixture.manager.agent(&below.id).unwrap().restack.pull.is_none(), "but not a second time");
}

#[tokio::test]
async fn a_merge_github_only_queued_isnt_shown_as_merged_nor_asked_again() {
    let fixture = Fixture::new("finish-queued");
    let (root, id, head) = ready(&fixture).await;
    std::fs::write(root.join("queue"), "").unwrap();
    assert!(fixture.manager.merge_pull_request(&id, &head).await.unwrap().contains("turn"));
    let known = watch(&fixture, &id);
    assert!(known.merge_sent && known.state == "OPEN" && !fixture.manager.agent(&id).unwrap().merged);
    assert!(fixture.manager.merge_pull_request(&id, &head).await.unwrap_err().contains("already"));
    assert_eq!(merges(&root).len(), 1);

    // Out of the queue again: the user looks, and may ask anew.
    fixture.manager.look_at_pull_request(&id, URL, false, Some(Why::Changed)).await.unwrap();
    assert!(watch(&fixture, &id).merge_sent, "a look by itself doesn't offer it again");
    fixture.manager.pull_request_looks.lock().unwrap().forget(&id);
    fixture.manager.refresh_pull_request(&id).await.unwrap();
    assert!(!watch(&fixture, &id).merge_sent);
}

#[tokio::test]
async fn work_that_isnt_done_or_belongs_elsewhere_isnt_merged() {
    let fixture = Fixture::new("finish-not-done");
    let (root, id, head) = ready(&fixture).await;
    // Merged here, its checks would count for nothing.
    let files = fixture.manager.diff(&id).await.unwrap().fingerprint;
    assert!(fixture.manager.merge_reviewed(&id, "", &files).await.unwrap_err().contains("open pull request"));

    fixture.manager.update(&id, |saved| saved.agent.restack.pull = Some("Below".into())).unwrap();
    assert!(fixture.manager.merge_pull_request(&id, &head).await.unwrap_err().contains("stack changed"));
    fixture.manager.update(&id, |saved| saved.agent.restack.pull = None).unwrap();

    fixture.manager.update(&id, |saved| saved.agent.role = Role::Worker).unwrap();
    assert!(fixture.manager.merge_pull_request(&id, &head).await.unwrap_err().contains("Only a task you started"));
    fixture.manager.update(&id, |saved| saved.agent.role = Role::Lead).unwrap();
    let worker = fixture.manager.spawn(&id, "Tidy the readme", false, None).unwrap().agent.id;
    fixture.wait_for(&worker, AgentStatus::Idle).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let refused = fixture.manager.merge_pull_request(&id, &head).await.unwrap_err();
    assert!(refused.contains("is still open") || refused.contains("still working"), "{refused}");
    assert!(merges(&root).is_empty());
}

#[test]
fn a_pull_request_saved_before_the_bar_isnt_ready_until_it_is_read_again() {
    let saved = r#"{"state": "OPEN", "seen": [], "status": {"url": "u", "head": "abc", "base": "main", "draft": false, "checks": [], "review": null,
        "conflicts": false, "read_at": "2026-12-25T10:00:00+01:00"}, "error": null, "fix_sent": false, "missed": []}"#;
    let watch: pull_request::Watch = serde_json::from_str(saved).unwrap();
    assert!(!watch.merge_sent && !watch.status.unwrap().settled);
}

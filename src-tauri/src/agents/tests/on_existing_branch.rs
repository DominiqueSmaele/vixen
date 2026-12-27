//! Tasks that work on a branch that was there before them, or on a pull request's: the branch
//! stays the user's, has one task at a time, and a refusal leaves nothing behind.

use super::*;
use crate::agents::existing_branch::WorkOn;

/// The address the fake `gh` describes pull request #7 at.
const PULL_REQUEST: &str = "https://github.com/acme/app/pull/7";

fn commit(folder: &Path, file: &str) {
    std::fs::write(folder.join(file), format!("{file}\n")).unwrap();
    git::commit_all(folder, &format!("Add {file}")).unwrap();
}

fn tip(folder: &Path, branch: &str) -> String {
    git::run(folder, &["rev-parse", branch]).unwrap().trim().to_string()
}

fn contains(folder: &Path, commit: &str, branch: &str) -> bool {
    git::run(folder, &["merge-base", "--is-ancestor", commit, branch]).is_ok()
}

/// The user's branch `feature` with a commit of its own, while the project is on main.
fn with_feature(fixture: &Fixture) -> String {
    let repo = &fixture.test.repo;
    git::run(repo, &["checkout", "--quiet", "-b", "feature"]).unwrap();
    commit(repo, "feature.txt");
    git::run(repo, &["checkout", "--quiet", "main"]).unwrap();
    tip(repo, "feature")
}

/// An origin that goes by a GitHub address, and a `gh` that knows pull request #7 of `feature`.
/// Returns the bare repository behind it.
fn with_pull_request(fixture: &Fixture) -> PathBuf {
    let remote = with_remote(fixture);
    let repo = &fixture.test.repo;
    git::run(repo, &["config", &format!("url.{}.insteadOf", remote.display()), "https://github.com/acme/app.git"]).unwrap();
    git::run(repo, &["remote", "set-url", "origin", "https://github.com/acme/app.git"]).unwrap();
    with_feature(fixture);
    git::run(repo, &["push", "--quiet", "origin", "feature"]).unwrap();
    git::run(repo, &["branch", "--quiet", "-D", "feature"]).unwrap();
    watching_gh(fixture);
    describe(fixture, &json!({}));
    remote
}

/// Pull request #7 as `gh` describes it, with `changes` to an open one.
fn describe(fixture: &Fixture, changes: &Value) {
    let mut pr = json!({
        "state": "OPEN", "headRefOid": "abc", "headRefName": "feature", "baseRefName": "main", "isCrossRepository": false,
        "title": "Add the feature", "body": "It adds a file.", "reviews": [], "statusCheckRollup": [],
        "comments": [{"id": "C1", "author": {"login": "bob"}, "body": "Can this have a test?"}],
    });
    for (key, value) in changes.as_object().unwrap() {
        pr[key] = value.clone();
    }
    std::fs::write(fixture.test.root.join("pr.json"), pr.to_string()).unwrap();
    std::fs::write(fixture.test.root.join("inline.json"), "[]").unwrap();
}

async fn start(fixture: &Fixture, prompt: &str, on: WorkOn) -> Result<Agent, String> {
    let id = fixture.manager.create_on(&fixture.project.id, prompt, Picks::default(), on).await?.agent.id;
    Ok(fixture.wait_for(&id, AgentStatus::Idle).await.agent)
}

fn on_feature() -> WorkOn {
    WorkOn::Branch("feature".into())
}

#[tokio::test]
async fn a_task_works_on_an_existing_branch_and_discarding_it_keeps_the_branch() {
    let fixture = Fixture::new("existing-discard");
    let before = with_feature(&fixture);
    let agent = start(&fixture, "please-write a file", on_feature()).await.unwrap();
    assert_eq!((agent.branch.as_str(), agent.base_branch.as_str(), agent.existing_branch), ("feature", "main", true));
    assert_eq!(git::current_branch(&agent.worktree).unwrap(), "feature");
    assert_eq!(git::current_branch(&fixture.test.repo).unwrap(), "main", "the project's checkout stays where it was");
    let shown: Vec<String> = fixture.manager.diff(&agent.id).await.unwrap().files.into_iter().map(|file| file.path).collect();
    assert!(shown.iter().any(|path| path == "feature.txt"), "what was on the branch already shows too: {shown:?}");
    assert!(fixture.manager.branches(&fixture.project.id).unwrap().branches.contains(&"feature".to_string()), "it's still the user's to pick");

    commit(&agent.worktree, "by-the-task.txt");
    let after = tip(&fixture.test.repo, "feature");
    fixture.manager.discard(&agent.id).await.unwrap();
    assert!(!agent.worktree.exists());
    assert_eq!(tip(&fixture.test.repo, "feature"), after, "the branch and its commits stay");
    assert!(contains(&fixture.test.repo, &before, "feature"));
}

#[tokio::test]
async fn an_archived_task_on_an_existing_branch_comes_back_to_it_and_deleting_it_keeps_the_branch() {
    let fixture = Fixture::new("existing-archive");
    with_feature(&fixture);
    let first = start(&fixture, "Look around", on_feature()).await.unwrap();
    fixture.manager.archive(&first.id).await.unwrap();
    fixture.manager.restore(&first.id).unwrap();
    fixture.wait_until(|| fixture.agent(&first.id).agent.status == AgentStatus::Idle && first.worktree.join("feature.txt").is_file()).await;
    fixture.manager.archive(&first.id).await.unwrap();

    // Archived, it let go of the branch: another task may take it, and keeps it when the first goes.
    let second = start(&fixture, "Look again", on_feature()).await.unwrap();
    fixture.manager.restore(&first.id).unwrap();
    fixture.wait_until(|| fixture.manager.agent(&first.id).unwrap().archived.is_some()).await;
    let said = entry_texts(&fixture.manager.transcript(&first.id).unwrap());
    assert!(said.contains("“Look again” is already working on “feature”"), "{said}");
    fixture.manager.discard(&first.id).await.unwrap();
    assert_eq!(git::current_branch(&second.worktree).unwrap(), "feature");
    assert!(second.worktree.join("feature.txt").is_file());
}

#[tokio::test]
async fn merging_and_updating_an_existing_branch_never_rewrites_its_commits() {
    let fixture = Fixture::new("existing-merge");
    let before = with_feature(&fixture);
    let agent = start(&fixture, "Look around", on_feature()).await.unwrap();
    let repo = &fixture.test.repo;
    commit(repo, "main-moved.txt");

    std::fs::write(agent.worktree.join("loose.txt"), "not committed\n").unwrap();
    let error = fixture.manager.update_from_base(&agent.id).await.unwrap_err();
    assert!(error.contains("Commit its changes first"), "{error}");
    assert_eq!(tip(repo, "feature"), before, "nothing changed");
    commit(&agent.worktree, "loose.txt");
    let said = fixture.manager.update_from_base(&agent.id).await.unwrap();
    assert_eq!(said, "Merged the latest main into this branch.");
    assert!(agent.worktree.join("main-moved.txt").is_file());
    assert!(contains(repo, &before, "feature"), "not rebased");

    commit(repo, "main-moved-again.txt");
    fixture.manager.merge(&agent.id, "Finish the feature").await.unwrap();
    assert!(contains(repo, &before, "main"), "its commits go in as they are");
    assert!(git::has_branch(repo, "feature"), "and the branch stays");
    assert!(!agent.worktree.exists());
}

#[tokio::test]
async fn an_update_that_conflicts_leaves_an_existing_branch_as_it_was() {
    let fixture = Fixture::new("existing-conflict");
    let before = with_feature(&fixture);
    let agent = start(&fixture, "Look around", on_feature()).await.unwrap();
    std::fs::write(fixture.test.repo.join("feature.txt"), "something else\n").unwrap();
    git::commit_all(&fixture.test.repo, "The same file on main").unwrap();
    let error = fixture.manager.update_from_base(&agent.id).await.unwrap_err();
    assert!(error.contains("conflicts with main in feature.txt") && error.contains("Nothing was changed"), "{error}");
    assert_eq!(tip(&fixture.test.repo, "feature"), before);
    assert_eq!(git::check_worktree(&agent.worktree, "feature"), Ok(()), "no merge is left under way");
    assert!(!git::has_uncommitted_changes(&agent.worktree).unwrap());
}

#[tokio::test]
async fn a_task_on_a_pull_request_knows_it_and_pushes_to_its_branch() {
    let fixture = Fixture::new("existing-pull-request");
    let remote = with_pull_request(&fixture);
    let before = tip(&remote, "feature");
    let agent = start(&fixture, "Finish this", WorkOn::PullRequest(format!("{PULL_REQUEST}/files"))).await.unwrap();
    assert_eq!((agent.branch.as_str(), agent.pull_request.as_deref(), agent.title.as_str()), ("feature", Some(PULL_REQUEST), "Add the feature"));
    assert!(agent.worktree.join("feature.txt").is_file());
    let told = || std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap();
    for said in ["Finish this", "It adds a file.", "bob commented: “Can this have a test?”"] {
        assert!(told().contains(said), "{said}: {}", told());
    }
    fixture.manager.check_pull_requests().await;
    assert!(!told().contains("[GitHub] News"), "what it was told at the start isn't news");

    std::fs::write(agent.worktree.join("test.txt"), "a test\n").unwrap();
    assert_eq!(fixture.manager.open_pull_request(&agent.id, "Add a test").await.unwrap(), PULL_REQUEST);
    assert_ne!(tip(&remote, "feature"), before);
    assert!(contains(&remote, &before, "feature"), "on top of what was there");
}

#[tokio::test]
async fn pull_requests_vixen_cant_work_on_are_refused_before_there_is_a_task() {
    let fixture = Fixture::new("existing-refused-pull-request");
    with_pull_request(&fixture);
    for (changes, why) in [
        (json!({"isCrossRepository": true}), "comes from a fork"),
        (json!({"state": "MERGED"}), "was merged already"),
        (json!({"state": "CLOSED"}), "isn't open"),
        (json!({"headRefName": ""}), "didn't say which branches"),
    ] {
        describe(&fixture, &changes);
        let error = start(&fixture, "Finish this", WorkOn::PullRequest(PULL_REQUEST.into())).await.unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    let error = start(&fixture, "Finish this", WorkOn::PullRequest("https://github.com/acme/other/pull/7".into())).await.unwrap_err();
    assert!(error.contains("acme/other, which isn't a remote"), "{error}");
    assert!(fixture.manager.views().is_empty());
    assert!(!git::has_branch(&fixture.test.repo, "feature"), "no branch was made either");
}

#[tokio::test]
async fn branches_that_arent_free_are_refused_before_there_is_a_task() {
    let fixture = Fixture::new("existing-refused");
    let before = with_feature(&fixture);
    let repo = fixture.test.repo.clone();
    let refused = async |on: WorkOn, why: &str| {
        let error = start(&fixture, "Look around", on).await.unwrap_err();
        assert!(error.contains(why), "{error}");
    };
    refused(WorkOn::Branch("nope".into()), "no branch “nope”").await;
    refused(WorkOn::Branch("main".into()), "The project's folder is on “main” now").await;
    git::run(&repo, &["checkout", "--quiet", "feature"]).unwrap();
    refused(on_feature(), "The project's folder is on “feature” now").await;
    refused(WorkOn::Branch("main".into()), "New work goes into “main”").await;
    git::run(&repo, &["checkout", "--quiet", "main"]).unwrap();
    let elsewhere = fixture.test.root.join("elsewhere");
    git::run(&repo, &["worktree", "add", "--quiet", elsewhere.to_str().unwrap(), "feature"]).unwrap();
    refused(on_feature(), "is checked out in").await;
    git::run(&repo, &["worktree", "remove", elsewhere.to_str().unwrap()]).unwrap();
    assert!(fixture.manager.views().is_empty());

    let below = start(&fixture, "please-write a file", on_feature()).await.unwrap();
    refused(on_feature(), "is already working on “feature”").await;
    let picks = Picks { stacked_on: Some(below.id.clone()), ..Picks::default() };
    let error = fixture.manager.create_on(&fixture.project.id, "Both", picks, on_feature()).await.unwrap_err();
    assert!(error.contains("Pick one of the two"), "{error}");
    assert_eq!(fixture.manager.views().len(), 1);
    assert_eq!(tip(&repo, "feature"), before);
}

#[tokio::test]
async fn a_branch_that_lags_behind_its_remote_catches_up_and_one_that_parted_is_refused() {
    let fixture = Fixture::new("existing-remote");
    with_remote(&fixture);
    let old = with_feature(&fixture);
    let repo = fixture.test.repo.clone();
    git::run(&repo, &["checkout", "--quiet", "feature"]).unwrap();
    commit(&repo, "pushed-by-ann.txt");
    let pushed = tip(&repo, "feature");
    git::run(&repo, &["push", "--quiet", "--set-upstream", "origin", "feature"]).unwrap();
    git::run(&repo, &["reset", "--quiet", "--hard", &old]).unwrap();
    commit(&repo, "only-here.txt");
    let parted = tip(&repo, "feature");
    git::run(&repo, &["checkout", "--quiet", "main"]).unwrap();
    let error = start(&fixture, "Look around", on_feature()).await.unwrap_err();
    assert!(error.contains("each have commits the other doesn't"), "{error}");
    assert_eq!(tip(&repo, "feature"), parted, "nothing is overwritten");
    assert!(fixture.manager.views().is_empty());

    git::run(&repo, &["branch", "--quiet", "--force", "feature", &old]).unwrap();
    let agent = start(&fixture, "Look around", WorkOn::Branch("origin/feature".into())).await.unwrap();
    assert_eq!((agent.branch.as_str(), tip(&repo, "feature")), ("feature", pushed));
    assert!(agent.worktree.join("pushed-by-ann.txt").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_tasks_started_at_once_on_one_branch_leave_one() {
    let fixture = Fixture::new("existing-race");
    let before = with_feature(&fixture);
    let start = || fixture.manager.create_on(&fixture.project.id, "Look around", Picks::default(), on_feature());
    let (one, two) = tokio::join!(start(), start());
    let (started, refused) = match (one, two) {
        (Ok(view), Err(error)) | (Err(error), Ok(view)) => (view.agent.id, error),
        (one, two) => panic!("one of them, not {:?} and {:?}", one.map(|view| view.agent.id), two.map(|view| view.agent.id)),
    };
    assert!(refused.contains("already working on “feature”"), "{refused}");
    fixture.wait_for(&started, AgentStatus::Idle).await;
    assert_eq!(fixture.manager.views().len(), 1);
    assert_eq!(tip(&fixture.test.repo, "feature"), before);
}

#[tokio::test]
async fn a_task_whose_setup_fails_keeps_the_existing_branch_when_its_discarded() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("existing-setup-fails");
    let before = with_feature(&fixture);
    // The worktree is there by the time a file can't be copied into it.
    let secret = fixture.test.repo.join("unreadable.env");
    std::fs::write(&secret, "KEY=1\n").unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000)).unwrap();
    let mut settings = fixture.project.settings.clone();
    settings.copy_files = vec!["unreadable.env".into()];
    fixture.manager.save_project_settings(&fixture.project.id, settings).unwrap();
    let id = fixture.manager.create_on(&fixture.project.id, "Look around", Picks::default(), on_feature()).await.unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Failed).await.agent;
    fixture.manager.discard(&id).await.unwrap();
    assert!(!agent.worktree.exists());
    assert_eq!(tip(&fixture.test.repo, "feature"), before);
    fixture.manager.save_project_settings(&fixture.project.id, fixture.project.settings.clone()).unwrap();
    start(&fixture, "Try again", on_feature()).await.unwrap();
}

#[tokio::test]
async fn a_task_discarded_while_its_set_up_keeps_the_existing_branch() {
    let fixture = Fixture::new("existing-setup-discarded");
    let before = with_feature(&fixture);
    let id = fixture.manager.create_on(&fixture.project.id, "Look around", Picks::default(), on_feature()).await.unwrap().agent.id;
    // Before git makes the worktree, or right after: either way the branch is safe.
    fixture.manager.discard(&id).await.unwrap();
    fixture.wait_until(|| git::checked_out_at(&fixture.test.repo, "feature").unwrap().is_none()).await;
    assert_eq!(tip(&fixture.test.repo, "feature"), before);
    assert!(fixture.manager.views().is_empty());
}

#[tokio::test]
async fn a_leads_workers_start_from_and_merge_into_the_existing_branch() {
    let fixture = Fixture::new("existing-lead");
    let before = with_feature(&fixture);
    let lead = fixture.manager.create_on(&fixture.project.id, "Lead the work", Picks { lead: true, ..Picks::default() }, on_feature()).await.unwrap().agent.id;
    fixture.wait_for(&lead, AgentStatus::Idle).await;
    let worker = fixture.manager.spawn(&lead, "please-write a file", false, None).unwrap().agent.id;
    let worker = fixture.wait_for(&worker, AgentStatus::Idle).await.agent;
    assert_eq!((worker.base_branch.as_str(), worker.existing_branch), ("feature", false));
    assert!(worker.worktree.join("feature.txt").is_file());
    fixture.wait_for(&lead, AgentStatus::Idle).await;
    fixture.manager.merge(&worker.id, "The worker's part").await.unwrap();
    assert!(!git::has_branch(&fixture.test.repo, &worker.branch), "the worker's own branch goes");
    assert!(contains(&fixture.test.repo, &before, "feature"));
    assert_ne!(tip(&fixture.test.repo, "feature"), before);
}

#[tokio::test]
async fn tasks_saved_before_they_could_work_on_an_existing_branch_made_their_own() {
    let fixture = Fixture::new("existing-old-file");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    let mut saved = serde_json::to_value(&agent).unwrap();
    assert_eq!(saved.as_object_mut().unwrap().remove("existing_branch"), Some(json!(false)));
    let old: Agent = serde_json::from_value(saved).unwrap();
    assert!(!old.existing_branch && branches::made_its_branch(&old));
}

#[test]
fn tasks_on_branches_that_end_in_the_same_name_have_their_own_mail_and_cache() {
    let fixture = Fixture::new("existing-own-name");
    let mut agent = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent;
    agent.branch = "feature/login".into();
    assert_eq!(branches::own_name(&agent), "login", "a branch Vixen names is never like another task's");
    agent.existing_branch = true;
    let other = Agent { id: format!("{}x", agent.id), branch: "bugfix/login".into(), ..agent.clone() };
    assert!(branches::own_name(&agent).starts_with("login-"));
    assert_ne!(branches::own_name(&agent), branches::own_name(&other));
}

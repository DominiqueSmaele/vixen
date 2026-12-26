//! What the screen shows of a task's pull request, and the buttons that have the agent fix it: whose
//! answer counts, what a failing `gh` leaves, and that the agent hears of each problem once.

use super::super::pull_request_status::{Problem, Why};
use super::*;

const URL: &str = "https://github.com/acme/app/pull/7";

/// A `gh` whose `pr view` reads `pr.json` as it's asked and answers once `hold-view` is gone. It
/// fails like a Mac that is offline while `offline` is there.
fn slow_gh(fixture: &Fixture) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let (bin, root) = (fixture.test.root.join("bin"), fixture.test.root.clone());
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\nroot='{}'\ncase \"$1 $2\" in\n  'pr view')\n    said=$(cat \"$root/pr.json\")\n    echo \"$*\" >> \"$root/gh.log\"\n    if [ -f \"$root/offline\" ]; then echo 'error connecting to api.github.com' >&2; exit 1; fi\n    while [ -f \"$root/hold-view\" ]; do sleep 0.02; done\n    printf '%s' \"$said\" ;;\n  api*) if [ -f \"$root/no-comments\" ]; then exit 1; fi; echo '[]' ;;\nesac\n",
        root.display()
    );
    std::fs::write(bin.join("gh"), script).unwrap();
    std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    root
}

fn pr(head: &str, mergeable: &str, checks: Value) -> Value {
    let state = if mergeable == "CONFLICTING" { "DIRTY" } else { "CLEAN" };
    json!({"state": "OPEN", "isDraft": false, "headRefOid": head, "baseRefName": "main", "mergeable": mergeable, "mergeStateStatus": state,
        "reviews": [], "comments": [], "reviewDecision": "", "statusCheckRollup": checks})
}

fn failed(names: &[&str]) -> Value {
    names.iter().map(|name| json!({"name": name, "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "https://github.com/acme/app/runs/1"})).collect()
}

fn github_says(root: &Path, view: &Value) {
    std::fs::write(root.join("pr.json"), view.to_string()).unwrap();
}

/// An idle task with pull request #7, as `view` describes it. Vixen hasn't looked at it yet.
async fn task(fixture: &Fixture, view: &Value) -> (PathBuf, String) {
    let root = slow_gh(fixture);
    github_says(&root, view);
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.update(&id, |saved| saved.agent.pull_request = Some(URL.into())).unwrap();
    (root, id)
}

/// Read the pull request now, however recently that was done.
async fn look(fixture: &Fixture, id: &str) -> Result<bool, String> {
    fixture.manager.look_at_pull_request(id, URL, false, Some(Why::Changed)).await.map(|answer| answer.is_some())
}

fn watch(fixture: &Fixture, id: &str) -> pull_request::Watch {
    fixture.manager.agent(id).unwrap().pull_request_watch
}

fn conflicts(fixture: &Fixture, id: &str) -> Option<bool> {
    watch(fixture, id).status.and_then(|status| status.conflicts)
}

/// The messages from GitHub in the task's conversation.
fn from_github(fixture: &Fixture, id: &str) -> Vec<String> {
    user_texts(&fixture.manager.transcript(id).unwrap()).into_iter().filter(|text| text.starts_with(pull_request::PREFIX)).collect()
}

fn asked(root: &Path) -> usize {
    std::fs::read_to_string(root.join("gh.log")).unwrap_or_default().lines().count()
}

#[tokio::test]
async fn the_status_shows_with_watching_off_and_reading_it_tells_the_agent_nothing() {
    let fixture = Fixture::new("pr-status-unwatched");
    let (root, id) = task(&fixture, &pr("abc", "CONFLICTING", failed(&["tests"]))).await;
    fixture.manager.refresh_pull_request(&id).await.unwrap();

    let known = watch(&fixture, &id);
    let status = known.status.unwrap();
    assert_eq!((known.state.as_str(), status.url.as_str(), status.head.as_str(), status.conflicts), ("OPEN", URL, "abc", Some(true)));
    assert_eq!(status.checks[0].name, "tests");
    assert!(known.seen.is_empty(), "the agent didn't hear, so nothing counts as heard");
    assert!(from_github(&fixture, &id).is_empty());
    let log = std::fs::read_to_string(root.join("gh.log")).unwrap();
    assert!(log.contains("mergeable,mergeStateStatus") && log.contains("isDraft"), "{log}");
    assert_eq!(log.lines().count(), 1, "in one question");

    // Looking isn't activity. What still follows from its first turn is, so that may take another try.
    let deadline = std::time::Instant::now() + WAIT_LIMIT;
    loop {
        let before = fixture.manager.agent(&id).unwrap().updated_at;
        assert!(look(&fixture, &id).await.unwrap());
        if fixture.manager.agent(&id).unwrap().updated_at == before {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "looking moves the task up in the list");
    }

    // It's there after a restart too.
    let again = Fixture::manager(&fixture.test, fixture.host.clone());
    assert_eq!(again.agent(&id).unwrap().pull_request_watch.status.unwrap().head, "abc");
}

#[tokio::test]
async fn a_look_that_fails_keeps_what_was_known_and_says_why_it_is_old() {
    let fixture = Fixture::new("pr-status-offline");
    let (root, id) = task(&fixture, &pr("abc", "MERGEABLE", json!([]))).await;
    look(&fixture, &id).await.unwrap();
    let known = watch(&fixture, &id).status;
    assert!(known.is_some());

    std::fs::write(root.join("offline"), "").unwrap();
    assert!(look(&fixture, &id).await.unwrap_err().contains("error connecting"));
    assert_eq!((watch(&fixture, &id).status, watch(&fixture, &id).error.as_deref()), (known.clone(), Some("error connecting to api.github.com")));
    std::fs::remove_file(root.join("offline")).unwrap();

    // Cut off halfway, or without a state: neither is an answer.
    for broken in [r#"{"state": "OPEN", "headRefOid": "de"#, "{}"] {
        std::fs::write(root.join("pr.json"), broken).unwrap();
        assert!(look(&fixture, &id).await.is_err());
        assert_eq!((watch(&fixture, &id).status, watch(&fixture, &id).state.as_str()), (known.clone(), "OPEN"));
    }

    // Only the comments fail: what the pull request itself says still counts.
    github_says(&root, &pr("def", "MERGEABLE", json!([])));
    std::fs::write(root.join("no-comments"), "").unwrap();
    fixture.manager.check_pull_requests().await;
    let now = watch(&fixture, &id);
    assert_eq!((now.status.unwrap().head.as_str(), now.error), ("def", None), "and it's no longer old");
}

#[tokio::test]
async fn an_older_answer_never_replaces_a_newer_one() {
    let fixture = Fixture::new("pr-status-order");
    let (root, id) = task(&fixture, &pr("old", "CONFLICTING", json!([]))).await;
    std::fs::write(root.join("hold-view"), "").unwrap();
    let (manager, slow) = (fixture.manager.clone(), id.clone());
    let slow = tokio::spawn(async move { manager.look_at_pull_request(&slow, URL, false, Some(Why::Changed)).await.map(|answer| answer.is_some()) });
    fixture.wait_until(|| asked(&root) == 1).await;

    // A push while GitHub is still answering: that answer is about the commits before.
    github_says(&root, &pr("new", "MERGEABLE", json!([])));
    fixture.manager.pushed(&id);
    assert_eq!(watch(&fixture, &id).status, None);
    let (manager, newer) = (fixture.manager.clone(), id.clone());
    let newer = tokio::spawn(async move { manager.look_at_pull_request(&newer, URL, false, Some(Why::Changed)).await.map(|answer| answer.is_some()) });
    fixture.wait_until(|| asked(&root) == 2).await;
    std::fs::remove_file(root.join("hold-view")).unwrap();

    assert_eq!((slow.await.unwrap(), newer.await.unwrap()), (Ok(false), Ok(true)));
    assert_eq!(watch(&fixture, &id).status.unwrap().head, "new");
}

#[tokio::test]
async fn an_answer_about_a_commit_from_before_a_push_doesnt_count() {
    let fixture = Fixture::new("pr-status-lag");
    let remote = with_remote(&fixture);
    let (root, id) = task(&fixture, &pr("", "CONFLICTING", json!([]))).await;
    let agent = fixture.manager.agent(&id).unwrap();
    let push = |file: &str| {
        std::fs::write(agent.worktree.join(file), "x\n").unwrap();
        git::commit_all(&agent.worktree, file).unwrap();
        git::push(&agent.worktree, &agent.branch).unwrap();
        git::run(&remote, &["rev-parse", &agent.branch]).unwrap().trim().to_string()
    };
    let first = push("one.txt");
    github_says(&root, &pr(&first, "CONFLICTING", json!([])));
    look(&fixture, &id).await.unwrap();
    assert_eq!(conflicts(&fixture, &id), Some(true));

    // The agent resolves it and pushes by itself, and GitHub answers about the commit before.
    std::fs::write(root.join("hold-view"), "").unwrap();
    fixture.manager.fix_pull_request(&id, Problem::Conflicts).unwrap();
    let second = push("two.txt");
    std::fs::remove_file(root.join("hold-view")).unwrap();
    fixture.wait_until(|| watch(&fixture, &id).error.is_some_and(|error| error.contains("older commit"))).await;
    assert!(fixture.manager.fix_pull_request(&id, Problem::Conflicts).is_err(), "what's known is from before the fix");

    github_says(&root, &pr(&second, "MERGEABLE", json!([])));
    assert!(look(&fixture, &id).await.unwrap());
    assert_eq!((conflicts(&fixture, &id), watch(&fixture, &id).error), (Some(false), None));
}

#[tokio::test]
async fn a_status_is_only_ever_of_the_tasks_own_pull_request() {
    let fixture = Fixture::new("pr-status-other");
    let (_root, id) = task(&fixture, &pr("abc", "CONFLICTING", json!([]))).await;
    let other = fixture.manager.look_at_pull_request(&id, "https://github.com/acme/app/pull/8", false, Some(Why::Changed)).await.unwrap();
    assert!(other.is_none() && watch(&fixture, &id).status.is_none());

    look(&fixture, &id).await.unwrap();
    fixture.manager.update(&id, |saved| saved.agent.pull_request = Some("https://github.com/acme/app/pull/9".into())).unwrap();
    assert!(fixture.manager.fix_pull_request(&id, Problem::Conflicts).unwrap_err().contains("hasn't checked"));
}

#[tokio::test]
async fn opening_a_task_reads_its_pull_request_but_not_every_time() {
    let fixture = Fixture::new("pr-status-opened");
    let (root, id) = task(&fixture, &pr("abc", "MERGEABLE", json!([]))).await;
    fixture.manager.pull_request_opened(&id);
    fixture.wait_until(|| watch(&fixture, &id).status.is_some()).await;
    for _ in 0..3 {
        fixture.manager.look_again(&id, Why::Opened).await.unwrap();
        fixture.manager.refresh_pull_request(&id).await.unwrap();
    }
    assert_eq!(asked(&root), 1);
}

#[tokio::test]
async fn a_pull_request_found_merged_by_opening_the_task_is_archived_only_while_vixen_watches() {
    for watched in [true, false] {
        let fixture = Fixture::new(&format!("pr-status-merged-{watched}"));
        fixture.manager.set_options(AgentOptions { watch_pull_requests: watched, archive_merged_on_github: true, ..AgentOptions::default() });
        let (root, id) = task(&fixture, &pr("abc", "MERGEABLE", json!([]))).await;
        look(&fixture, &id).await.unwrap();
        let mut merged = pr("abc", "UNKNOWN", json!([]));
        merged["state"] = json!("MERGED");
        github_says(&root, &merged);
        look(&fixture, &id).await.unwrap();
        let agent = fixture.manager.agent(&id).unwrap();
        assert_eq!((agent.merged, agent.pull_request_watch.archive), (true, watched));
        assert!(from_github(&fixture, &id).is_empty());
    }
}

#[tokio::test]
async fn two_clicks_at_once_ask_for_a_fix_once_and_again_only_after_a_new_look() {
    let fixture = Fixture::new("pr-fix-twice");
    let (root, id) = task(&fixture, &pr("abc", "CONFLICTING", json!([]))).await;
    assert!(fixture.manager.fix_pull_request(&id, Problem::Conflicts).unwrap_err().contains("hasn't checked"));
    look(&fixture, &id).await.unwrap();

    // The look after the agent's turn waits, so what's known stays from before it.
    std::fs::write(root.join("hold-view"), "").unwrap();
    let clicks: Vec<_> = (0..4)
        .map(|_| {
            let (manager, id) = (fixture.manager.clone(), id.clone());
            tokio::task::spawn_blocking(move || manager.fix_pull_request(&id, Problem::Conflicts))
        })
        .collect();
    let mut sent = 0;
    for click in clicks {
        sent += usize::from(click.await.unwrap().is_ok());
    }
    assert_eq!(sent, 1);
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.wait_until(|| asked(&root) == 2).await;
    assert!(fixture.manager.fix_pull_request(&id, Problem::Conflicts).unwrap_err().contains("asked already"));
    let told = from_github(&fixture, &id);
    assert_eq!(told.len(), 1);
    for said in [URL, "“main”", "as of commit abc", "run the tests", "push your branch", "without forcing"] {
        assert!(told[0].contains(said), "{said}: {}", told[0]);
    }

    // It still conflicts after the turn: the user may ask again.
    std::fs::remove_file(root.join("hold-view")).unwrap();
    fixture.wait_until(|| !watch(&fixture, &id).fix_sent).await;
    fixture.manager.fix_pull_request(&id, Problem::Conflicts).unwrap();
    assert_eq!(from_github(&fixture, &id).len(), 2);
}

#[tokio::test]
async fn a_look_from_during_the_fix_doesnt_offer_it_again() {
    let fixture = Fixture::new("pr-fix-during");
    let (root, id) = task(&fixture, &pr("abc", "CONFLICTING", json!([]))).await;
    look(&fixture, &id).await.unwrap();
    fixture.manager.fix_pull_request(&id, Problem::Conflicts).unwrap();
    // As though its turn went on: the watcher looks meanwhile, and then the turn ends offline.
    fixture.wait_until(|| asked(&root) == 2 && !watch(&fixture, &id).fix_sent).await;
    fixture.manager.update(&id, |saved| saved.agent.pull_request_watch.fixing = true).unwrap();
    std::fs::write(root.join("offline"), "").unwrap();
    fixture.manager.fix_over(&id);
    fixture.wait_until(|| watch(&fixture, &id).error.is_some()).await;
    assert!(fixture.manager.fix_pull_request(&id, Problem::Conflicts).unwrap_err().contains("asked already"));
}

#[tokio::test]
async fn the_agent_hears_of_a_failed_check_once_from_the_watcher_or_the_button() {
    let fixture = Fixture::new("pr-fix-once");
    let (root, id) = task(&fixture, &pr("abc", "MERGEABLE", failed(&["tests"]))).await;
    look(&fixture, &id).await.unwrap();
    fixture.manager.fix_pull_request(&id, Problem::Checks).unwrap();
    fixture.wait_until(|| asked(&root) == 2 && !watch(&fixture, &id).fix_sent).await;
    fixture.manager.check_pull_requests().await;
    let told = from_github(&fixture, &id);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("“tests” failed: https://github.com/acme/app/runs/1"), "{}", told[0]);

    // The other way around: the watcher tells of another, and the button has nothing left to say.
    github_says(&root, &pr("abc", "MERGEABLE", failed(&["tests", "lint"])));
    fixture.manager.check_pull_requests().await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let told = from_github(&fixture, &id);
    assert!(told.len() == 2 && told[1].contains("“lint”") && !told[1].contains("“tests”"), "{told:?}");
    assert!(fixture.manager.fix_pull_request(&id, Problem::Checks).unwrap_err().contains("told about these"));

    // Failing on a new commit is new.
    github_says(&root, &pr("def", "MERGEABLE", failed(&["tests"])));
    look(&fixture, &id).await.unwrap();
    fixture.manager.fix_pull_request(&id, Problem::Checks).unwrap();
}

#[tokio::test]
async fn the_watcher_and_the_button_at_once_tell_the_agent_once() {
    let fixture = Fixture::new("pr-fix-race");
    let (_root, id) = task(&fixture, &pr("abc", "MERGEABLE", failed(&["tests"]))).await;
    look(&fixture, &id).await.unwrap();
    let (manager, clicked) = (fixture.manager.clone(), id.clone());
    let click = tokio::task::spawn_blocking(move || {
        // Clicked over and over while the watcher looks and tells.
        for _ in 0..200 {
            let _ = manager.fix_pull_request(&clicked, Problem::Checks);
        }
    });
    fixture.manager.check_pull_requests().await;
    click.await.unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(from_github(&fixture, &id).len(), 1);
}

#[tokio::test]
async fn what_the_watcher_couldnt_pass_on_can_still_be_fixed() {
    let fixture = Fixture::new("pr-fix-missed");
    let (_root, id) = task(&fixture, &pr("abc", "MERGEABLE", failed(&["tests"]))).await;
    let committing = fixture.manager.start_git_work(&id, COMMITTING).await.unwrap();
    fixture.manager.check_pull_requests().await;
    drop(committing);
    assert!(from_github(&fixture, &id).is_empty());
    fixture.manager.fix_pull_request(&id, Problem::Checks).unwrap();
    assert_eq!(from_github(&fixture, &id).len(), 1);
    assert!(watch(&fixture, &id).missed.is_empty());
}

#[tokio::test]
async fn no_fix_starts_during_a_git_step_and_a_refused_one_can_be_asked_after() {
    let fixture = Fixture::new("pr-fix-git");
    let (_root, id) = task(&fixture, &pr("abc", "CONFLICTING", failed(&["tests"]))).await;
    look(&fixture, &id).await.unwrap();
    let pushing = fixture.manager.start_git_work(&id, PUSHING).await.unwrap();
    for problem in [Problem::Conflicts, Problem::Checks] {
        assert_eq!(fixture.manager.fix_pull_request(&id, problem).unwrap_err(), PUSHING);
    }
    let known = watch(&fixture, &id);
    assert!(!known.fix_sent && known.seen.is_empty() && from_github(&fixture, &id).is_empty(), "nothing was noted");
    drop(pushing);

    // Both at the same moment, again and again: never a git step that saw the agent idle, and a fix, together.
    for _ in 0..15 {
        fixture.wait_for(&id, AgentStatus::Idle).await;
        look(&fixture, &id).await.unwrap();
        let (manager, clicked) = (fixture.manager.clone(), id.clone());
        let click = std::thread::spawn(move || manager.fix_pull_request(&clicked, Problem::Conflicts).is_ok());
        let step = fixture.manager.start_finishing(&id);
        let saw_idle = step.is_some() && fixture.manager.finishable(&id).is_ok();
        let sent = click.join().unwrap();
        assert!(!(saw_idle && sent), "a fix started during a git step");
        drop(step);
    }
}

#[tokio::test]
async fn a_fix_waits_until_the_agent_is_done() {
    let fixture = Fixture::new("pr-fix-busy");
    let (_root, id) = task(&fixture, &pr("abc", "CONFLICTING", json!([]))).await;
    look(&fixture, &id).await.unwrap();
    fixture.manager.send_from_user(&id, "please-ask first", &[]).unwrap();
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    assert!(fixture.manager.fix_pull_request(&id, Problem::Conflicts).unwrap_err().contains("is working"));
    assert!(from_github(&fixture, &id).is_empty());
}

#[tokio::test]
async fn a_fix_whose_agent_didnt_start_can_be_asked_again() {
    let fixture = Fixture::new("pr-fix-unstarted");
    let (root, id) = task(&fixture, &pr("abc", "MERGEABLE", failed(&["tests"]))).await;
    look(&fixture, &id).await.unwrap();
    fixture.manager.kill(&id);
    let (claude, away) = (root.join("fake-claude"), root.join("away"));
    std::fs::rename(&claude, &away).unwrap();
    assert!(fixture.manager.fix_pull_request(&id, Problem::Checks).is_err());
    std::fs::rename(&away, &claude).unwrap();
    fixture.manager.fix_pull_request(&id, Problem::Checks).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
}

#[tokio::test]
async fn unknown_and_no_conflicts_offer_no_fix() {
    let fixture = Fixture::new("pr-fix-unknown");
    let (root, id) = task(&fixture, &pr("abc", "CONFLICTING", json!([]))).await;
    look(&fixture, &id).await.unwrap();
    for (mergeable, known) in [("UNKNOWN", None), ("MERGEABLE", Some(false))] {
        github_says(&root, &pr("abc", mergeable, json!([])));
        look(&fixture, &id).await.unwrap();
        assert_eq!(conflicts(&fixture, &id), known);
        assert!(fixture.manager.fix_pull_request(&id, Problem::Conflicts).is_err());
    }
    assert!(from_github(&fixture, &id).is_empty());
}

#[tokio::test]
async fn a_conflict_fix_starts_from_the_fetched_base_and_the_lines_that_conflict() {
    let fixture = Fixture::new("pr-fix-prepared");
    with_remote(&fixture);
    let (_root, id) = task(&fixture, &pr("abc", "CONFLICTING", json!([]))).await;
    look(&fixture, &id).await.unwrap();
    let worktree = fixture.manager.agent(&id).unwrap().worktree;
    std::fs::write(worktree.join("readme.md"), "mine\n").unwrap();
    let merged = push_to_main(&fixture, "readme.md", "theirs\n");

    fixture.manager.fix_prepared(&id, Problem::Conflicts).await.unwrap();
    let told = from_github(&fixture, &id);
    assert_eq!(told.len(), 1);
    for said in ["don't rebase", &format!("run `git merge {merged}`"), "- `readme.md`: 1–5"] {
        assert!(told[0].contains(said), "{said}: {}", told[0]);
    }
    assert!(git::run(&worktree, &["status", "--porcelain"]).unwrap().contains("readme.md"), "the work is left as it was");
}

#[tokio::test]
async fn a_conflict_fix_is_asked_without_the_lines_when_the_base_cant_be_fetched() {
    let fixture = Fixture::new("pr-fix-unfetched");
    let remote = with_remote(&fixture);
    let (_root, id) = task(&fixture, &pr("abc", "CONFLICTING", json!([]))).await;
    look(&fixture, &id).await.unwrap();
    std::fs::rename(&remote, remote.with_extension("away")).unwrap();
    fixture.manager.fix_prepared(&id, Problem::Conflicts).await.unwrap();
    let told = from_github(&fixture, &id);
    assert!(told.len() == 1 && told[0].contains("fetch that branch") && !told[0].contains("Vixen fetched"), "{told:?}");
}

#[tokio::test]
async fn two_prepared_fixes_at_once_are_sent_once_and_not_after_github_changed_its_answer() {
    let fixture = Fixture::new("pr-fix-prepared-twice");
    with_remote(&fixture);
    let (root, id) = task(&fixture, &pr("abc", "CONFLICTING", json!([]))).await;
    look(&fixture, &id).await.unwrap();
    std::fs::write(root.join("hold-view"), "").unwrap();
    let (one, two) = tokio::join!(fixture.manager.fix_prepared(&id, Problem::Conflicts), fixture.manager.fix_prepared(&id, Problem::Conflicts));
    assert_eq!(usize::from(one.is_ok()) + usize::from(two.is_ok()), 1);
    assert_eq!(from_github(&fixture, &id).len(), 1);
    fixture.wait_for(&id, AgentStatus::Idle).await;
    std::fs::remove_file(root.join("hold-view")).unwrap();
    fixture.wait_until(|| !watch(&fixture, &id).fix_sent).await;

    // Worked out for one commit, never sent about another.
    let sent = fixture.manager.change(&id, false, |saved| super::super::pull_request_status::take_fix(saved, Problem::Conflicts, 1, "[GitHub] Something else")).unwrap();
    assert!(sent.unwrap_err().contains("changed just now"));
}

//! Old archived tasks deleted by themselves: which go, which stay and why, and what happens
//! when a task is restored, deleted or fails meanwhile.

use super::*;
use crate::agents::clean_up::{CleanUp, For, KeptTask, Moment, Rhythm};

const DAY: i64 = 86_400_000;

fn days_ago(days: i64) -> Stamp {
    Stamp::from_millis(Stamp::now().millis() - days * DAY).unwrap()
}

/// The time now, with the Mac on for `hours`.
fn moment(hours: u64) -> Moment {
    Moment { clock: Stamp::now(), since_boot: Duration::from_hours(hours) }
}

fn delete_after(fixture: &Fixture, days: Option<u32>) {
    fixture.manager.set_options(AgentOptions { delete_archived_after: days, ..AgentOptions::default() });
}

/// What Vixen does shortly after it starts, with tasks deleted after 30 days.
async fn clean_up(fixture: &Fixture) {
    delete_after(fixture, Some(30));
    fixture.manager.clean_up_if_time(&mut Rhythm::new(None), moment(1)).await;
}

/// Archived `days` days ago, and made a day before that.
fn age(fixture: &Fixture, id: &str, days: i64) {
    fixture
        .manager
        .update(id, |saved| {
            saved.agent.created_at = days_ago(days + 1);
            saved.agent.archived.as_mut().expect("archived").at = days_ago(days);
        })
        .unwrap();
}

/// A task with `file` committed on its branch.
async fn with_commit(fixture: &Fixture, picks: Picks, file: &str) -> Agent {
    let id = fixture.manager.create_picked(&fixture.project.id, &format!("Look at {file}"), picks).unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    std::fs::write(agent.worktree.join(file), format!("{file}\n")).unwrap();
    git::commit_all(&agent.worktree, &format!("Add {file}")).unwrap();
    agent
}

fn merge_to_main(fixture: &Fixture, agent: &Agent) {
    git::run(&fixture.test.repo, &["merge", "--quiet", "--no-edit", &agent.branch]).unwrap();
}

/// A task whose work is in main, archived 40 days ago.
async fn old_and_merged(fixture: &Fixture, file: &str) -> Agent {
    let agent = with_commit(fixture, Picks::default(), file).await;
    merge_to_main(fixture, &agent);
    fixture.manager.archive(&agent.id).await.unwrap();
    age(fixture, &agent.id, 40);
    agent
}

fn there(fixture: &Fixture, id: &str) -> bool {
    fixture.manager.agent(id).is_ok()
}

async fn why_kept(fixture: &Fixture, id: &str) -> String {
    let kept: Vec<KeptTask> = fixture.manager.clean_up_preview(30).await.kept;
    kept.into_iter().find(|task| task.id == id).map(|task| task.why).unwrap_or_default()
}

#[tokio::test]
async fn nothing_is_deleted_while_the_setting_is_never() {
    let fixture = Fixture::new("clean-up-never");
    let task = old_and_merged(&fixture, "a.txt").await;
    age(&fixture, &task.id, 4000);
    delete_after(&fixture, None);
    let mut rhythm = Rhythm::new(None);
    for day in 0..5 {
        fixture.manager.clean_up_if_time(&mut rhythm, moment(day * 25)).await;
    }
    assert!(there(&fixture, &task.id) && fixture.host.notifications.lock().unwrap().iter().all(|(title, _)| !title.starts_with("Deleted")));
}

#[tokio::test]
async fn only_tasks_archived_long_enough_ago_go_and_vixen_says_once_how_many() {
    let fixture = Fixture::new("clean-up-age");
    let old = old_and_merged(&fixture, "old.txt").await;
    let recent = old_and_merged(&fixture, "recent.txt").await;
    age(&fixture, &recent.id, 29);
    let future = old_and_merged(&fixture, "future.txt").await;
    age(&fixture, &future.id, -400);
    // The clock was years behind when it was archived.
    let wrong = old_and_merged(&fixture, "wrong.txt").await;
    fixture.manager.update(&wrong.id, |saved| saved.agent.created_at = days_ago(1)).unwrap();
    let open = with_commit(&fixture, Picks::default(), "open.txt").await;
    merge_to_main(&fixture, &open);
    fixture.manager.update(&open.id, |saved| saved.agent.created_at = days_ago(400)).unwrap();
    assert_eq!(fixture.manager.clean_up_preview(30).await.deletes, 1);

    clean_up(&fixture).await;

    assert!(!there(&fixture, &old.id) && !git::has_branch(&fixture.test.repo, &old.branch));
    for kept in [&recent, &future, &wrong, &open] {
        assert!(there(&fixture, &kept.id) && git::has_branch(&fixture.test.repo, &kept.branch), "{} stays", kept.title);
    }
    clean_up(&fixture).await;
    let told: Vec<(Alert, String)> = fixture.host.alerts.lock().unwrap().iter().filter(|(alert, _)| *alert == Alert::CleanedUp).cloned().collect();
    assert_eq!(told, [(Alert::CleanedUp, "Archived more than 30 days ago.".to_string())], "nothing is said when nothing went");
    let events: Vec<Value> = fixture.host.events.lock().unwrap().iter().filter(|(event, _)| event == "archive-cleaned-up").map(|(_, payload)| payload.clone()).collect();
    assert_eq!(events, [json!({ "removed": 1, "warning": null })]);
}

#[tokio::test]
async fn a_task_whose_archive_date_is_missing_or_unreadable_keeps_its_file_and_branch() {
    let fixture = Fixture::new("clean-up-no-date");
    let mut files = Vec::new();
    for (file, date) in [("missing.txt", None), ("unreadable.txt", Some("last spring"))] {
        let task = old_and_merged(&fixture, file).await;
        let path = fixture.manager.agent_file(&task.id);
        let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let archived = saved["agent"]["archived"].as_object_mut().unwrap();
        match date {
            Some(date) => archived.insert("at".into(), date.into()),
            None => archived.remove("at"),
        };
        files.push((path, saved, task.branch));
    }
    fixture.manager.stop_all();
    for (path, saved, _) in &files {
        std::fs::write(path, saved.to_string()).unwrap();
    }

    let host = Arc::new(RecordingHost::default());
    let reopened = Fixture::manager(&fixture.test, host);
    reopened.set_options(AgentOptions { delete_archived_after: Some(7), ..AgentOptions::default() });
    reopened.clean_up_if_time(&mut Rhythm::new(None), moment(1)).await;

    for (path, _, branch) in &files {
        assert!(path.exists() && git::has_branch(&fixture.test.repo, branch));
    }
    reopened.stop_all();
}

#[tokio::test]
async fn a_task_with_work_that_is_nowhere_else_stays_and_storage_says_why() {
    let fixture = Fixture::new("clean-up-work");
    let committed = with_commit(&fixture, Picks::default(), "committed.txt").await;
    let uncommitted = with_commit(&fixture, Picks::default(), "uncommitted.txt").await;
    merge_to_main(&fixture, &uncommitted);
    std::fs::write(uncommitted.worktree.join("more.txt"), "more\n").unwrap();
    for task in [&committed, &uncommitted] {
        fixture.manager.archive(&task.id).await.unwrap();
        age(&fixture, &task.id, 40);
    }
    let files = old_and_merged(&fixture, "files.txt").await;
    std::fs::create_dir_all(&files.worktree).unwrap();
    std::fs::write(files.worktree.join("mine.txt"), "mine\n").unwrap();

    clean_up(&fixture).await;

    assert!(git::has_branch(&fixture.test.repo, &committed.branch));
    assert_eq!(why_kept(&fixture, &committed.id).await, "Its commits aren’t in main or on the remote.");
    assert_eq!(why_kept(&fixture, &uncommitted.id).await, "It has changes that were never committed.");
    assert!(why_kept(&fixture, &files.id).await.starts_with("There are still files in "));
    assert!(files.worktree.join("mine.txt").exists());

    // The user can still delete them, knowing their work goes too.
    assert_eq!(fixture.manager.clean_up_archived(30).await, CleanUp { removed: 3, warning: None });
}

#[tokio::test]
async fn a_task_git_cant_check_stays() {
    let fixture = Fixture::new("clean-up-no-git");
    let task = old_and_merged(&fixture, "a.txt").await;
    // As on a disk that isn't connected.
    let elsewhere = fixture.test.root.join("elsewhere");
    std::fs::rename(&fixture.test.repo, &elsewhere).unwrap();
    clean_up(&fixture).await;
    assert!(there(&fixture, &task.id));
    assert_eq!(why_kept(&fixture, &task.id).await, "Vixen couldn't check its work with git.");
    std::fs::rename(&elsewhere, &fixture.test.repo).unwrap();
    clean_up(&fixture).await;
    assert!(!there(&fixture, &task.id));
}

#[tokio::test]
async fn pushed_work_counts_as_safe_only_while_the_remote_has_it() {
    let fixture = Fixture::new("clean-up-pushed");
    let remote = with_remote(&fixture);
    let pushed = with_commit(&fixture, Picks::default(), "pushed.txt").await;
    let taken_down = with_commit(&fixture, Picks::default(), "taken-down.txt").await;
    let moved_on = with_commit(&fixture, Picks::default(), "moved-on.txt").await;
    for task in [&pushed, &taken_down, &moved_on] {
        git::push_branch_over(&fixture.test.repo, &task.branch, None).unwrap();
    }
    std::fs::write(moved_on.worktree.join("later.txt"), "later\n").unwrap();
    git::commit_all(&moved_on.worktree, "Not pushed").unwrap();
    for task in [&pushed, &taken_down, &moved_on] {
        fixture.manager.archive(&task.id).await.unwrap();
        age(&fixture, &task.id, 40);
    }
    // Deleted on GitHub, which this repository hasn't heard yet.
    git::run(&remote, &["branch", "-D", &taken_down.branch]).unwrap();

    clean_up(&fixture).await;

    assert!(!there(&fixture, &pushed.id), "it's on the remote");
    assert!(there(&fixture, &taken_down.id) && there(&fixture, &moved_on.id));
}

#[tokio::test]
async fn work_squashed_on_github_counts_as_merged_only_as_far_as_the_base_has_it() {
    let fixture = Fixture::new("clean-up-squashed");
    let squashed = with_commit(&fixture, Picks::default(), "squashed.txt").await;
    let more = with_commit(&fixture, Picks::default(), "more.txt").await;
    for task in [&squashed, &more] {
        git::run(&fixture.test.repo, &["merge", "--quiet", "--squash", &task.branch]).unwrap();
        git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Squashed"]).unwrap();
    }
    std::fs::write(more.worktree.join("later.txt"), "later\n").unwrap();
    git::commit_all(&more.worktree, "After the merge").unwrap();
    for task in [&squashed, &more] {
        fixture.manager.archive(&task.id).await.unwrap();
        age(&fixture, &task.id, 40);
    }
    clean_up(&fixture).await;
    assert!(there(&fixture, &squashed.id), "not known to be merged, its own commits are nowhere else");
    for task in [&squashed, &more] {
        fixture.manager.update(&task.id, |saved| saved.agent.merged = true).unwrap();
    }

    clean_up(&fixture).await;

    assert!(!there(&fixture, &squashed.id));
    assert!(there(&fixture, &more.id), "it went on after it was merged");
}

#[tokio::test]
async fn a_task_another_one_builds_on_stays_until_that_one_is_gone() {
    let fixture = Fixture::new("clean-up-stack");
    let below = with_commit(&fixture, Picks::default(), "below.txt").await;
    let above = with_commit(&fixture, stacked_on(&below.id), "above.txt").await;
    fixture.manager.archive(&above.id).await.unwrap();
    fixture.manager.archive(&below.id).await.unwrap();
    merge_to_main(&fixture, &below);
    age(&fixture, &below.id, 40);
    age(&fixture, &above.id, 10);

    clean_up(&fixture).await;
    assert!(there(&fixture, &below.id));
    assert_eq!(why_kept(&fixture, &below.id).await, format!("“{}” still needs it.", above.title));
    let asked = fixture.manager.clean_up_archived(30).await;
    assert!(asked.removed == 0 && asked.warning.unwrap().contains("still needs it"), "nor when the user asks");
    assert_eq!(fixture.manager.agent(&above.id).unwrap().stacked_on.as_deref(), Some(below.id.as_str()), "and nothing changed for the one above");

    // Both old and merged, they go together, the one above first.
    merge_to_main(&fixture, &above);
    age(&fixture, &above.id, 40);
    assert_eq!(fixture.manager.clean_up_preview(30).await.deletes, 2);
    clean_up(&fixture).await;
    assert!(!there(&fixture, &below.id) && !there(&fixture, &above.id));
}

#[tokio::test]
async fn a_lead_goes_with_its_workers_only_when_none_is_open_or_has_work_left() {
    let fixture = Fixture::new("clean-up-lead");
    let (lead, worker) = lead_with_worker(&fixture).await;
    let worktree = fixture.agent(&worker).agent.worktree;
    std::fs::write(worktree.join("worker.txt"), "worker\n").unwrap();
    git::commit_all(&worktree, "Worker's work").unwrap();
    let branch = fixture.agent(&worker).agent.branch;
    fixture.manager.archive(&lead).await.unwrap();
    age(&fixture, &lead, 40);

    clean_up(&fixture).await;
    assert!(there(&fixture, &lead) && why_kept(&fixture, &lead).await.starts_with("Its commits aren’t in"), "its worker's work was never taken in");

    git::run(&fixture.test.repo, &["branch", "--force", &fixture.manager.agent(&lead).unwrap().branch, &branch]).unwrap();
    git::run(&fixture.test.repo, &["merge", "--quiet", &branch]).unwrap();
    // As after a restore that brought back only the worker.
    let archived = fixture.manager.update(&worker, |saved| saved.agent.archived.take()).unwrap();
    clean_up(&fixture).await;
    assert!(there(&fixture, &lead) && why_kept(&fixture, &lead).await.contains("still needs it"));

    fixture.manager.update(&worker, |saved| saved.agent.archived = archived).unwrap();
    clean_up(&fixture).await;
    assert!(!there(&fixture, &lead) && !there(&fixture, &worker));
}

#[tokio::test]
async fn a_task_restored_or_turned_off_after_it_was_picked_stays() {
    let fixture = Fixture::new("clean-up-restored-first");
    let task = old_and_merged(&fixture, "a.txt").await;
    let other = old_and_merged(&fixture, "b.txt").await;
    delete_after(&fixture, Some(30));

    // Marked by a restore, or a deletion, that began first.
    let marked = fixture.manager.start_git_work_now(&task.id, super::super::DISCARDING).unwrap();
    assert_eq!(fixture.manager.delete_if_still_due(&task.id, Stamp::now(), 30, For::Vixen).await, Ok(None));
    drop(marked);
    fixture.manager.restore(&task.id).unwrap();
    assert_eq!(fixture.manager.delete_if_still_due(&task.id, Stamp::now(), 30, For::Vixen).await, Ok(None));
    assert_eq!(fixture.manager.delete_if_still_due(&task.id, Stamp::now(), 30, For::User).await, Ok(None));
    fixture.wait_for(&task.id, AgentStatus::Idle).await;
    assert!(task.worktree.join("a.txt").exists());

    for days in [None, Some(60)] {
        delete_after(&fixture, days);
        assert_eq!(fixture.manager.delete_if_still_due(&other.id, Stamp::now(), 30, For::Vixen).await, Ok(None));
    }
    assert!(there(&fixture, &other.id));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_that_began_while_clean_up_runs_never_loses_the_task() {
    let fixture = Fixture::new("clean-up-restore-race");
    let mut tasks = Vec::new();
    for index in 0..4 {
        tasks.push(old_and_merged(&fixture, &format!("{index}.txt")).await);
    }
    delete_after(&fixture, Some(30));
    let manager = fixture.manager.clone();
    let cleaning = tokio::spawn(async move { manager.clean_up_if_time(&mut Rhythm::new(None), moment(1)).await });
    let mut restored = Vec::new();
    for task in tasks.iter().rev() {
        if fixture.manager.restore(&task.id).is_ok() {
            restored.push(task);
        }
        tokio::task::yield_now().await;
    }
    cleaning.await.unwrap();

    for task in &tasks {
        if restored.iter().any(|kept| kept.id == task.id) {
            fixture.wait_for(&task.id, AgentStatus::Idle).await;
            assert!(task.worktree.join("readme.md").exists() && git::has_branch(&fixture.test.repo, &task.branch));
        } else {
            assert!(!there(&fixture, &task.id), "turned away only because it was being deleted");
        }
    }
}

#[tokio::test]
async fn a_task_whose_restore_failed_counts_as_archived_from_then_on() {
    let fixture = Fixture::new("clean-up-failed-restore");
    let task = old_and_merged(&fixture, "a.txt").await;
    // Its worktree can't be made while its branch is checked out elsewhere.
    let taken = fixture.test.root.join("taken");
    git::add_worktree(&fixture.test.repo, &taken, &task.branch).unwrap();
    fixture.manager.restore(&task.id).unwrap();
    fixture.wait_until(|| fixture.manager.archived().iter().any(|archived| archived.agent.id == task.id)).await;
    git::remove_worktree_folder(&fixture.test.repo, &taken).unwrap();

    clean_up(&fixture).await;
    assert!(there(&fixture, &task.id), "the user wanted it back");
}

#[tokio::test]
async fn one_task_that_fails_doesnt_stop_the_others_and_is_tried_again_only_a_day_later() {
    let fixture = Fixture::new("clean-up-fails");
    let (lead, worker) = lead_with_worker(&fixture).await;
    fixture.manager.archive(&lead).await.unwrap();
    age(&fixture, &lead, 40);
    let other = old_and_merged(&fixture, "a.txt").await;
    delete_after(&fixture, Some(30));
    let mut rhythm = Rhythm::new(None);

    // Something else has its worker, so the lead can't go.
    let marked = fixture.manager.start_git_work_now(&worker, "Its worker is busy.").unwrap();
    fixture.manager.clean_up_if_time(&mut rhythm, moment(1)).await;
    assert!(there(&fixture, &lead) && !there(&fixture, &other.id));
    assert_eq!(why_kept(&fixture, &lead).await, "Vixen couldn't delete it: Its worker is busy.");
    drop(marked);

    fixture.manager.clean_up_if_time(&mut rhythm, moment(1)).await;
    assert!(there(&fixture, &lead), "not tried again right away");
    // A day later by the clock and by the time that passed.
    let tomorrow = Moment { clock: days_ago(-1), since_boot: Duration::from_hours(25) };
    fixture.manager.clean_up_if_time(&mut rhythm, tomorrow).await;
    assert!(!there(&fixture, &lead) && !there(&fixture, &worker));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_user_and_vixen_cleaning_up_at_once_delete_each_task_once() {
    let fixture = Fixture::new("clean-up-twice");
    for file in ["a.txt", "b.txt", "c.txt"] {
        old_and_merged(&fixture, file).await;
    }
    delete_after(&fixture, Some(30));
    let mut rhythm = Rhythm::new(None);
    let ((), asked) = tokio::join!(fixture.manager.clean_up_if_time(&mut rhythm, moment(1)), fixture.manager.clean_up_archived(30));
    let by_itself: usize = fixture
        .host
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|(event, _)| event == "archive-cleaned-up")
        .map(|(_, payload)| usize::try_from(payload["removed"].as_u64().unwrap()).unwrap())
        .sum();
    assert_eq!((asked.removed + by_itself, asked.warning), (3, None));
    assert!(fixture.manager.archived().is_empty());
}

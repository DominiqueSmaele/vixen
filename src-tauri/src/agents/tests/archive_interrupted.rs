//! Archiving and restoring that fail or that Vixen closes during: what a task hadn't committed
//! has to come back all the same.

use super::*;

/// A Vixen that closed now, opened again: a second manager on a copy of the data folder as it
/// is at this moment, with the same repository, worktrees and database server.
fn reopened(fixture: &Fixture) -> Fixture {
    open_on(fixture, &copy_data(fixture))
}

/// Copy the data folder as it is now. Returns the copy's name.
fn copy_data(fixture: &Fixture) -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let data = format!("reopened-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let copied = std::process::Command::new("/bin/cp").arg("-R").arg(fixture.test.root.join("data")).arg(fixture.test.root.join(&data)).status().unwrap();
    assert!(copied.success());
    data
}

fn open_on(fixture: &Fixture, data: &str) -> Fixture {
    let host = Arc::new(RecordingHost { server: fixture.host.server.clone(), databases: fixture.host.databases.clone(), ..RecordingHost::default() });
    let manager = Fixture::manager_on(&fixture.test, host.clone(), data);
    // The first fixture removes the folders once it's dropped.
    let test = TestRepo { root: fixture.test.root.clone(), repo: fixture.test.repo.clone() };
    Fixture { test, host, manager, project: fixture.project.clone() }
}

/// A file that holds up whatever waits for it until it's removed.
fn hold(fixture: &Fixture, name: &str) -> PathBuf {
    let file = fixture.test.root.join(name);
    std::fs::write(&file, "").unwrap();
    file
}

/// Hold `git worktree add` once the branch's files are there, before anything is put back.
/// The file returned lets it go on, and the other appears once it waits.
fn hold_worktree_add(fixture: &Fixture) -> (PathBuf, PathBuf) {
    let (held, waits) = (hold(fixture, "hold-checkout"), fixture.test.root.join("checkout-waits"));
    let hook = fixture.test.repo.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n[ -f '{0}' ] || exit 0\ntouch '{1}'\nwhile [ -f '{0}' ]; do sleep 0.05; done\n", held.display(), waits.display())).unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    (held, waits)
}

/// A task with a new file it hasn't committed. Returns it as it is.
async fn with_uncommitted_file(fixture: &Fixture) -> Agent {
    let id = fixture.manager.create(&fixture.project.id, "please-write the checkout page").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await.agent
}

fn made(worktree: &Path) -> String {
    std::fs::read_to_string(worktree.join("made.txt")).unwrap_or_default()
}

fn in_archive(fixture: &Fixture, id: &str) -> bool {
    fixture.manager.archived().iter().any(|task| task.agent.id == id)
}

#[tokio::test]
async fn a_restore_that_fails_keeps_the_task_archived_and_a_second_try_brings_its_work_back() {
    let fixture = Fixture::new("restore-fails");
    let agent = with_uncommitted_file(&fixture).await;
    fixture.manager.archive(&agent.id).await.unwrap();
    // Git makes no worktree on a branch that's checked out somewhere already.
    git::run(&fixture.test.repo, &["checkout", "--quiet", &agent.branch]).unwrap();

    fixture.manager.restore(&agent.id).unwrap();
    fixture.wait_until(|| in_archive(&fixture, &agent.id)).await;

    let said = entry_texts(&fixture.manager.transcript(&agent.id).unwrap());
    assert!(said.contains("Couldn't restore the task") && said.contains("still in the archive"), "{said}");
    assert!(fixture.manager.views().is_empty(), "it isn't in the task list");

    git::run(&fixture.test.repo, &["checkout", "--quiet", "main"]).unwrap();
    fixture.manager.restore(&agent.id).unwrap();
    let back = fixture.wait_for(&agent.id, AgentStatus::Idle).await.agent;
    assert_eq!(made(&back.worktree), "made\n");
    assert!(git::has_uncommitted_changes(&back.worktree).unwrap(), "still uncommitted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_vixen_closed_while_restoring_is_archived_again_with_its_work() {
    let fixture = Fixture::new("restore-closed");
    let agent = with_uncommitted_file(&fixture).await;
    fixture.manager.archive(&agent.id).await.unwrap();
    let (held, waits) = hold_worktree_add(&fixture);
    fixture.manager.restore(&agent.id).unwrap();
    fixture.wait_until(|| waits.exists()).await;

    let after = reopened(&fixture);
    std::fs::remove_file(held).unwrap();
    fixture.wait_for(&agent.id, AgentStatus::Idle).await;
    fixture.manager.stop_all();
    // As a git that was killed leaves it: half made, and locked.
    std::fs::remove_file(agent.worktree.join("made.txt")).unwrap();
    git::run(&fixture.test.repo, &["worktree", "lock", &agent.worktree.to_string_lossy()]).unwrap();

    assert!(in_archive(&after, &agent.id), "{:?}", after.manager.agent(&agent.id).unwrap());
    after.manager.restore(&agent.id).unwrap();
    let back = after.wait_for(&agent.id, AgentStatus::Idle).await.agent;
    assert_eq!(made(&back.worktree), "made\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_vixen_closed_while_archiving_after_its_snapshot_comes_back_with_its_work() {
    let fixture = Fixture::new("archive-closed");
    with_shop_database(&fixture);
    let (held, waits) = (hold(&fixture, "hold-teardown"), fixture.test.root.join("teardown-waits"));
    let teardown_script = format!("[ -f '{0}' ] || exit 0; rm made.txt; touch '{1}'; while [ -f '{0}' ]; do sleep 0.05; done", held.display(), waits.display());
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { teardown_script, ..setup::ProjectSettings::default() }).unwrap();
    let agent = with_uncommitted_file(&fixture).await;
    let (manager, id) = (fixture.manager.clone(), agent.id.clone());
    let archiving = tokio::spawn(async move { manager.archive(&id).await });
    fixture.wait_until(|| waits.exists()).await;

    let after = reopened(&fixture);
    archiving.abort();
    std::fs::remove_file(held).unwrap();

    assert!(in_archive(&after, &agent.id), "{:?}", after.manager.agent(&agent.id).unwrap());
    after.manager.restore(&agent.id).unwrap();
    let back = after.wait_for(&agent.id, AgentStatus::Idle).await.agent;
    assert_eq!(made(&back.worktree), "made\n");
    assert_eq!(*fixture.host.server.lock().unwrap(), std::collections::HashSet::from([database_in_use(&back)]), "the database it had doesn't stay behind");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_vixen_closed_during_its_setup_after_its_files_were_back_stays_in_the_list_with_them() {
    let fixture = Fixture::new("restore-closed-setup");
    let agent = with_uncommitted_file(&fixture).await;
    fixture.manager.archive(&agent.id).await.unwrap();
    let (held, waits) = (hold(&fixture, "hold-setup"), fixture.test.root.join("setup-waits"));
    let setup_script = format!("touch '{}'; while [ -f '{}' ]; do sleep 0.05; done", waits.display(), held.display());
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { setup_script, ..setup::ProjectSettings::default() }).unwrap();
    fixture.manager.restore(&agent.id).unwrap();
    fixture.wait_until(|| waits.exists()).await;

    let after = reopened(&fixture);
    std::fs::remove_file(held).unwrap();
    fixture.wait_for(&agent.id, AgentStatus::Idle).await;
    fixture.manager.stop_all();

    let back = after.agent(&agent.id).agent;
    assert_eq!((back.status, back.restoring), (AgentStatus::Idle, None), "it isn't said to be lost");
    assert_eq!(made(&back.worktree), "made\n");
    let said = entry_texts(&after.manager.transcript(&agent.id).unwrap());
    assert!(said.contains("Its files are back") && !said.contains("Discard"), "{said}");
    after.manager.send(&agent.id, "Carry on").unwrap();
    after.wait_for(&agent.id, AgentStatus::Idle).await;
}

#[tokio::test]
async fn what_was_made_in_a_folder_an_interrupted_restore_left_is_kept_before_it_is_cleared() {
    let fixture = Fixture::new("restore-leftover");
    let agent = with_uncommitted_file(&fixture).await;
    fixture.manager.archive(&agent.id).await.unwrap();
    fixture.manager.update(&agent.id, |saved| saved.agent.archived.as_mut().unwrap().step = archive::Step::Clearing).unwrap();
    git::add_worktree(&fixture.test.repo, &agent.worktree, &agent.branch).unwrap();
    std::fs::write(agent.worktree.join("since.txt"), "since\n").unwrap();

    fixture.manager.restore(&agent.id).unwrap();
    let back = fixture.wait_for(&agent.id, AgentStatus::Idle).await.agent;

    assert_eq!(made(&back.worktree), "made\n");
    assert!(!back.worktree.join("since.txt").exists(), "the task is as it was archived");
    let snapshots = git::run(&fixture.test.repo, &["for-each-ref", "--format=%(refname)", &format!("refs/vixen/checkpoints/{}/", agent.id)]).unwrap();
    assert!(snapshots.lines().any(|name| git::run(&fixture.test.repo, &["show", &format!("{name}:since.txt")]).is_ok_and(|text| text == "since\n")), "{snapshots}");
}

#[tokio::test]
async fn a_folder_that_isnt_vixens_is_never_cleared_for_a_restore() {
    let fixture = Fixture::new("restore-in-the-way");
    let agent = with_uncommitted_file(&fixture).await;
    fixture.manager.archive(&agent.id).await.unwrap();
    std::fs::create_dir_all(&agent.worktree).unwrap();
    std::fs::write(agent.worktree.join("mine.txt"), "mine\n").unwrap();

    assert!(fixture.manager.restore(&agent.id).unwrap_err().contains("Something is in the way"));
    // Even when it turns up only after Vixen looked.
    let late = archive::bring_back_files(&fixture.test.repo, &agent.worktree, &agent.branch, &agent.id, None, false);
    assert!(late.unwrap_err().contains("Something is in the way"));
    assert_eq!(std::fs::read_to_string(agent.worktree.join("mine.txt")).unwrap(), "mine\n");
    assert!(in_archive(&fixture, &agent.id));
}

#[tokio::test]
async fn a_task_whose_snapshot_cant_be_saved_keeps_its_worktree() {
    let fixture = Fixture::new("archive-unsaved");
    let agent = with_uncommitted_file(&fixture).await;
    let tasks = fixture.test.root.join("data/agents");
    std::fs::set_permissions(&tasks, std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();

    let error = fixture.manager.archive(&agent.id).await.unwrap_err();
    std::fs::set_permissions(&tasks, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    assert!(error.contains("stays in the task list") && error.contains("couldn't save"), "{error}");
    assert_eq!(made(&agent.worktree), "made\n");
    assert!(fixture.agent(&agent.id).agent.archived.is_none());
    fixture.manager.archive(&agent.id).await.unwrap();
    assert!(reopened(&fixture).manager.agent(&agent.id).unwrap().archived.unwrap().work.is_some(), "saved once it can be");
}

#[tokio::test]
async fn a_worktree_that_wont_go_leaves_the_task_archived_and_restorable_with_its_work() {
    let fixture = Fixture::new("archive-stuck");
    let agent = with_uncommitted_file(&fixture).await;
    let stuck = agent.worktree.join("stuck");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("file.txt"), "stuck\n").unwrap();
    let writable = |mode| std::fs::set_permissions(&stuck, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    writable(0o555);

    let warning = fixture.manager.archive(&agent.id).await.unwrap().expect("a warning");
    assert!(warning.contains("couldn't remove its worktree"), "{warning}");
    assert!(in_archive(&fixture, &agent.id));

    fixture.manager.restore(&agent.id).unwrap();
    fixture.wait_until(|| in_archive(&fixture, &agent.id)).await;
    writable(0o755);
    fixture.manager.restore(&agent.id).unwrap();
    let back = fixture.wait_for(&agent.id, AgentStatus::Idle).await.agent;
    assert_eq!(made(&back.worktree), "made\n");
    assert_eq!(std::fs::read_to_string(back.worktree.join("stuck/file.txt")).unwrap(), "stuck\n");
}

/// A lead with a worker that has an uncommitted file, and a reviewer of the lead. Their ids.
async fn team(fixture: &Fixture) -> (String, Agent, String) {
    let lead = fixture.manager.create_picked(&fixture.project.id, "Lead the work", Picks { lead: true, ..Picks::default() }).unwrap().agent.id;
    fixture.wait_for(&lead, AgentStatus::Idle).await;
    let worker = fixture.manager.spawn(&lead, "please-write a file", false, None).unwrap().agent.id;
    fixture.wait_for(&worker, AgentStatus::Idle).await;
    fixture.wait_until(|| user_texts(&fixture.manager.transcript(&lead).unwrap()).len() == 2).await;
    fixture.wait_for(&lead, AgentStatus::Idle).await;
    let reviewer = fixture.manager.review(&lead).unwrap().agent.id;
    fixture.wait_for(&reviewer, AgentStatus::Idle).await;
    fixture.wait_for(&lead, AgentStatus::Idle).await;
    (lead, fixture.agent(&worker).agent, reviewer)
}

#[tokio::test]
async fn a_lead_that_cant_be_restored_keeps_its_workers_and_reviewers_in_the_archive_with_it() {
    let fixture = Fixture::new("restore-team-fails");
    let (lead, worker, reviewer) = team(&fixture).await;
    let branch = fixture.agent(&lead).agent.branch;
    fixture.manager.archive(&lead).await.unwrap();
    git::run(&fixture.test.repo, &["checkout", "--quiet", &branch]).unwrap();

    fixture.manager.restore(&lead).unwrap();
    fixture.wait_until(|| [&lead, &worker.id, &reviewer].iter().all(|id| fixture.manager.is_archived(id))).await;
    assert_eq!(fixture.manager.archived().iter().map(|task| task.agent.id.clone()).collect::<Vec<_>>(), std::slice::from_ref(&lead), "listed as one task");

    git::run(&fixture.test.repo, &["checkout", "--quiet", "main"]).unwrap();
    fixture.manager.restore(&lead).unwrap();
    for id in [&lead, &worker.id, &reviewer] {
        fixture.wait_for(id, AgentStatus::Idle).await;
    }
    assert_eq!(made(&worker.worktree), "made\n");
}

#[tokio::test]
async fn a_worker_that_cant_be_restored_with_its_lead_waits_in_the_archive_by_itself() {
    let fixture = Fixture::new("restore-worker-fails");
    let (lead, worker, reviewer) = team(&fixture).await;
    fixture.manager.archive(&lead).await.unwrap();
    git::run(&fixture.test.repo, &["checkout", "--quiet", &worker.branch]).unwrap();

    fixture.manager.restore(&lead).unwrap();
    fixture.wait_until(|| in_archive(&fixture, &worker.id)).await;
    fixture.wait_for(&lead, AgentStatus::Idle).await;
    fixture.wait_for(&reviewer, AgentStatus::Idle).await;
    let refused = fixture.manager.merge(&lead, "Merge").await.unwrap_err();
    assert!(refused.contains("is in the archive"), "{refused}");

    // Archived again with its lead, it keeps the snapshot of its work.
    fixture.manager.archive(&lead).await.unwrap();
    assert!(!in_archive(&fixture, &worker.id) && fixture.manager.is_archived(&worker.id), "it's part of its lead's task again");
    fixture.manager.restore(&lead).unwrap();
    fixture.wait_until(|| in_archive(&fixture, &worker.id)).await;

    git::run(&fixture.test.repo, &["checkout", "--quiet", "main"]).unwrap();
    fixture.manager.restore(&worker.id).unwrap();
    let back = fixture.wait_for(&worker.id, AgentStatus::Idle).await.agent;
    assert_eq!((made(&back.worktree).as_str(), back.parent_id.as_deref()), ("made\n", Some(lead.as_str())));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_team_vixen_closed_while_restoring_is_archived_again_as_one_task() {
    let fixture = Fixture::new("restore-team-closed");
    let (lead, worker, reviewer) = team(&fixture).await;
    fixture.manager.archive(&lead).await.unwrap();
    let (held, waits) = hold_worktree_add(&fixture);
    fixture.manager.restore(&lead).unwrap();
    fixture.wait_until(|| waits.exists()).await;
    assert!(fixture.manager.send(&reviewer, "Look again").is_err(), "a reviewer waits for its author's worktree");

    let after = reopened(&fixture);
    std::fs::remove_file(held).unwrap();
    for id in [&lead, &worker.id, &reviewer] {
        fixture.wait_for(id, AgentStatus::Idle).await;
    }
    fixture.manager.stop_all();

    assert!(after.manager.views().is_empty());
    assert_eq!(after.manager.archived().iter().map(|task| task.agent.id.clone()).collect::<Vec<_>>(), std::slice::from_ref(&lead));
    after.manager.restore(&lead).unwrap();
    for id in [&lead, &worker.id, &reviewer] {
        after.wait_for(id, AgentStatus::Idle).await;
    }
    assert_eq!(made(&worker.worktree), "made\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_archived_before_vixen_closed_on_its_lead_can_be_restored_by_itself() {
    let fixture = Fixture::new("archive-team-closed");
    let (lead, worker, _) = team(&fixture).await;
    let (held, waits) = (hold(&fixture, "hold-teardown"), fixture.test.root.join("teardown-waits"));
    let lead_folder = fixture.agent(&lead).agent.worktree;
    // Only the lead's teardown waits: its worker is in the archive by then.
    let teardown_script = format!("[ \"$PWD\" = '{}' ] || exit 0; touch '{}'; while [ -f '{}' ]; do sleep 0.05; done", lead_folder.display(), waits.display(), held.display());
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { teardown_script, ..setup::ProjectSettings::default() }).unwrap();
    let (manager, id) = (fixture.manager.clone(), lead.clone());
    let archiving = tokio::spawn(async move { manager.archive(&id).await });
    fixture.wait_until(|| waits.exists()).await;
    let after = reopened(&fixture);
    archiving.abort();
    std::fs::remove_file(held).unwrap();
    // Had it closed a moment earlier, before the lead's work was saved, the lead would stay in the list.
    let data = copy_data(&fixture);
    let file = fixture.test.root.join(&data).join("agents").join(format!("{lead}.json"));
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains(r#""step":"clearing""#), "{saved}");
    std::fs::write(&file, saved.replace(r#""step":"clearing""#, r#""step":"saving""#)).unwrap();
    let earlier = open_on(&fixture, &data);

    assert_eq!(after.manager.archived().iter().map(|task| task.agent.id.clone()).collect::<Vec<_>>(), std::slice::from_ref(&lead), "all of it is archived");
    assert!(earlier.agent(&lead).agent.archived.is_none(), "still in the list, with its worktree");
    assert!(in_archive(&earlier, &worker.id), "and its worker can be reached");
    earlier.manager.restore(&worker.id).unwrap();
    earlier.wait_for(&worker.id, AgentStatus::Idle).await;
    assert_eq!(made(&worker.worktree), "made\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_restored_once_and_never_while_it_is_being_archived() {
    let fixture = Fixture::new("restore-once");
    let (held, waits) = (hold(&fixture, "hold-teardown"), fixture.test.root.join("teardown-waits"));
    let teardown_script = format!("touch '{}'; while [ -f '{}' ]; do sleep 0.05; done", waits.display(), held.display());
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { teardown_script, ..setup::ProjectSettings::default() }).unwrap();
    let agent = with_uncommitted_file(&fixture).await;
    let (manager, id) = (fixture.manager.clone(), agent.id.clone());
    let archiving = tokio::spawn(async move { manager.archive(&id).await });
    fixture.wait_until(|| waits.exists()).await;
    assert_eq!(fixture.manager.restore(&agent.id).unwrap_err(), ARCHIVING);
    std::fs::remove_file(held).unwrap();
    archiving.await.unwrap().unwrap();

    let restored = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| fixture.manager.restore(&agent.id).map(|_| restored.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        }
    });
    assert_eq!(restored.into_inner(), 1);
    let back = fixture.wait_for(&agent.id, AgentStatus::Idle).await.agent;
    assert_eq!(made(&back.worktree), "made\n");
}

#[test]
fn a_task_archived_by_an_earlier_version_loads_as_put_away_with_its_snapshot() {
    let saved = r#"{"agent":{"id":"a1","project_id":"p1","title":"Old","branch":"vixen/old","worktree":"/tmp/old","base_branch":"main","base_commit":"abc","session_id":null,"status":"idle","error":null,"cost_usd":0.0,"unseen":false,"archived":{"at":"2026-01-02T00:00:00Z","work":"c0ffee"},"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"},"transcript":{"entries":[]}}"#;
    let mut saved: Saved = serde_json::from_str(saved).unwrap();
    archive::settle_after_closing(&mut saved);
    let archived = saved.agent.archived.unwrap();
    assert_eq!((archived.work.as_deref(), archived.step), (Some("c0ffee"), archive::Step::Done));
    assert_eq!(saved.agent.restoring, None);
    assert!(saved.transcript.entries.is_empty(), "nothing to say about it");
}

#[tokio::test]
async fn a_restore_that_fails_while_putting_the_work_back_starts_clean_the_next_time() {
    let fixture = Fixture::new("restore-halfway");
    let agent = with_uncommitted_file(&fixture).await;
    fixture.manager.archive(&agent.id).await.unwrap();
    // Git makes the worktree, then can't write the file that wasn't committed.
    let attributes = fixture.test.repo.join(".git/info/attributes");
    std::fs::create_dir_all(attributes.parent().unwrap()).unwrap();
    std::fs::write(&attributes, "made.txt filter=broken\n").unwrap();
    git::run(&fixture.test.repo, &["config", "filter.broken.smudge", "false"]).unwrap();
    git::run(&fixture.test.repo, &["config", "filter.broken.required", "true"]).unwrap();

    fixture.manager.restore(&agent.id).unwrap();
    fixture.wait_until(|| in_archive(&fixture, &agent.id)).await;
    assert!(!agent.worktree.exists(), "the half-made worktree is gone");

    std::fs::remove_file(attributes).unwrap();
    fixture.manager.restore(&agent.id).unwrap();
    let back = fixture.wait_for(&agent.id, AgentStatus::Idle).await.agent;
    assert_eq!(made(&back.worktree), "made\n");
}

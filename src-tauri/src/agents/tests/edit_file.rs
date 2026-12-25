//! The user editing a task's files, and what the agent, its check, merging and the diff make of it.

use super::*;
use crate::agents::edit_file::FileSave;

/// An agent that wrote `made.txt`, and has ended its turn.
async fn made_a_file(fixture: &Fixture) -> String {
    let id = fixture.manager.create(&fixture.project.id, "please-write").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    id
}

async fn save(fixture: &Fixture, id: &str, text: &str, expected: &str) -> Result<FileSave, String> {
    fixture.manager.save_file(id, "made.txt".into(), text.into(), expected.into()).await
}

fn made(fixture: &Fixture, id: &str) -> String {
    std::fs::read_to_string(fixture.agent(id).agent.worktree.join("made.txt")).unwrap()
}

/// Whether the work was merged, and the task went with it.
fn merged(fixture: &Fixture, id: &str) -> bool {
    fixture.manager.agent(id).is_err() || fixture.manager.agent(id).unwrap().merged
}

#[tokio::test]
async fn an_edit_shows_in_the_diff_the_changed_files_and_the_code_map() {
    let fixture = Fixture::new("edit-shows");
    std::fs::write(fixture.test.repo.join("pay.js"), "function pay() {}\n").unwrap();
    git::run(&fixture.test.repo, &["add", "."]).unwrap();
    git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Add pay"]).unwrap();
    let id = made_a_file(&fixture).await;
    let names = async || -> Vec<String> {
        let snapshot = fixture.manager.code_snapshot(&id).await.unwrap();
        snapshot.files.iter().flat_map(|file| file.symbols.symbols.iter().map(|symbol| symbol.name.clone())).collect()
    };
    assert_eq!(names().await, ["pay"]);
    let before = fixture.manager.diff(&id).await.unwrap();

    let saved = fixture.manager.save_file(&id, "pay.js".into(), "function refund() {}\n".into(), "function pay() {}\n".into()).await.unwrap();
    assert!(saved.saved);
    let diff = fixture.manager.diff(&id).await.unwrap();
    assert!(diff.files.iter().any(|file| file.path == "pay.js" && file.additions == 1) && diff.fingerprint != before.fingerprint);
    fixture.wait_until(|| fixture.agent(&id).agent.changed_files.contains(&"pay.js".to_string())).await;
    assert_eq!(names().await, ["refund"]);
}

#[tokio::test]
async fn the_agent_hears_of_an_edit_once_with_the_next_message() {
    let fixture = Fixture::new("edit-note");
    let id = made_a_file(&fixture).await;
    save(&fixture, &id, "mine\n", "made\n").await.unwrap();
    save(&fixture, &id, "mine too\n", "mine\n").await.unwrap();
    let fork = fixture.manager.fork(&id, None).unwrap().agent.id;
    assert!(fixture.manager.agent(&fork).unwrap().note.unwrap().contains("`made.txt`"), "a fork has the edited files too");

    // Saving what's there already is no edit.
    fixture.manager.update(&id, |saved| saved.agent.note = None).unwrap();
    assert!(save(&fixture, &id, "mine too\n", "mine too\n").await.unwrap().saved);
    assert_eq!(fixture.manager.agent(&id).unwrap().note, None);

    save(&fixture, &id, "mine\n", "mine too\n").await.unwrap();
    for message in ["Go on", "And on"] {
        fixture.manager.send(&id, message).unwrap();
        fixture.wait_for(&id, AgentStatus::Idle).await;
    }
    let sent = std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap();
    assert_eq!(sent.matches("The user edited these files themselves: `made.txt`").count(), 1, "{sent}");
}

#[tokio::test]
async fn a_save_is_refused_while_vixen_changes_the_worktree_and_those_steps_wait_for_a_save() {
    let fixture = Fixture::new("edit-git-step");
    let id = made_a_file(&fixture).await;
    for doing in [COMMITTING, FINISHING, ARCHIVING, RESTORING] {
        let step = fixture.manager.start_git_work_now(&id, doing).unwrap();
        assert_eq!(save(&fixture, &id, "mine\n", "made\n").await.unwrap_err(), doing);
        drop(step);
    }
    fixture.manager.settling.lock().unwrap().insert(id.clone());
    assert_eq!(save(&fixture, &id, "mine\n", "made\n").await.unwrap_err(), stack::SETTLING);
    fixture.manager.settling.lock().unwrap().remove(&id);
    // Another task is merged in its worktree.
    let checkout = fixture.manager.merging_into(&fixture.agent(&id).agent.worktree).await;
    assert!(save(&fixture, &id, "mine\n", "made\n").await.unwrap_err().contains("merging another task"));
    drop(checkout);
    assert_eq!(made(&fixture, &id), "made\n");

    // The other way round: a save under way.
    let saving = fixture.manager.start_git_work_now(&id, EDITING).unwrap();
    assert_eq!(fixture.manager.merge(&id, "Merge").await.unwrap_err(), EDITING);
    assert_eq!(fixture.manager.archive(&id).await.unwrap_err(), EDITING);
    assert_eq!(fixture.manager.restore_checkpoint(&id, 0).unwrap_err(), EDITING);
    fixture.manager.send(&id, "A message doesn't wait").unwrap();
    drop(saving);
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(save(&fixture, &id, "mine\n", "made\n").await.unwrap().saved, "nothing stays marked");
    assert!(fixture.manager.finishing.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_a_task_with_a_worktree_of_its_own_can_be_edited() {
    let fixture = Fixture::new("edit-refused");
    let id = made_a_file(&fixture).await;
    let refused = async |change: &dyn Fn(&mut Agent), why: &str| {
        let was = fixture.manager.agent(&id).unwrap();
        fixture.manager.update(&id, |saved| change(&mut saved.agent)).unwrap();
        let error = save(&fixture, &id, "mine\n", "made\n").await.unwrap_err();
        assert!(error.contains(why), "{error}");
        fixture.manager.update(&id, |saved| saved.agent = was).unwrap();
    };
    refused(&|agent| agent.looking = true, "no worktree yet").await;
    refused(&|agent| agent.base_commit.clear(), "no worktree yet").await;
    refused(&|agent| agent.status = AgentStatus::Preparing, "being set up").await;
    refused(&|agent| agent.role = Role::Reviewer, "from that task").await;
    assert_eq!(made(&fixture, &id), "made\n");

    fixture.manager.archive(&id).await.unwrap();
    assert_eq!(save(&fixture, &id, "mine\n", "made\n").await.unwrap_err(), ARCHIVED);
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_saves_at_once_one_lands_and_the_other_hears_what_it_saved() {
    let fixture = Fixture::new("edit-twice");
    let id = made_a_file(&fixture).await;
    let (one, two) = tokio::join!(save(&fixture, &id, "one\n", "made\n"), save(&fixture, &id, "two\n", "made\n"));
    let (one, two) = (one.unwrap(), two.unwrap());
    assert_ne!(one.saved, two.saved);
    assert_eq!(one.file, two.file, "the one refused hears what the other saved");
    assert_eq!(Some(made(&fixture, &id)), one.file.text);
}

#[tokio::test]
async fn an_edit_made_after_the_review_is_not_merged_with_it() {
    let fixture = Fixture::new("edit-reviewed");
    let id = made_a_file(&fixture).await;
    let reviewed = fixture.manager.diff(&id).await.unwrap().fingerprint;
    save(&fixture, &id, "mine\n", "made\n").await.unwrap();
    assert!(fixture.manager.merge_reviewed(&id, "Merge", &reviewed).await.is_err());
    assert_eq!(made(&fixture, &id), "mine\n");
    assert!(!fixture.test.repo.join("made.txt").exists());

    let reviewed = fixture.manager.diff(&id).await.unwrap().fingerprint;
    fixture.manager.merge_reviewed(&id, "Merge", &reviewed).await.unwrap();
    assert_eq!(std::fs::read_to_string(fixture.test.repo.join("made.txt")).unwrap(), "mine\n");
}

#[tokio::test]
async fn an_edit_is_in_the_snapshot_before_the_next_message() {
    let fixture = Fixture::new("edit-checkpoint");
    let id = made_a_file(&fixture).await;
    save(&fixture, &id, "mine\n", "made\n").await.unwrap();
    fixture.manager.send(&id, "please-write").unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(made(&fixture, &id), "made\n");
    let last = fixture.manager.agent(&id).unwrap().checkpoints.last().unwrap().entry;
    fixture.manager.restore_checkpoint(&id, last).unwrap();
    assert_eq!(made(&fixture, &id), "mine\n");
}

#[tokio::test]
async fn an_edit_stops_a_waiting_merge_and_is_checked_before_a_later_one() {
    let fixture = Fixture::new("edit-merge-ready");
    let check = format!("echo run >> '{}'; ! grep -q broken made.txt", fixture.test.root.join("checks").display());
    with_check(&fixture, &check, 1);
    let id = made_a_file(&fixture).await;
    let checks = || std::fs::read_to_string(fixture.test.root.join("checks")).unwrap().lines().count();
    assert_eq!(checks(), 1);
    // On, and waiting, as for a pull request's checks.
    fixture.manager.update(&id, |saved| saved.agent.merge_when_ready.on = true).unwrap();

    save(&fixture, &id, "broken\n", "made\n").await.unwrap();
    assert!(!fixture.manager.agent(&id).unwrap().merge_when_ready.on);
    assert!(entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("You edited “made.txt”, so Vixen won't merge this task on its own."));

    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();
    fixture.wait_until(|| fixture.manager.agent(&id).unwrap().check.failures == 1).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(checks(), 2, "it ran on the edit");
    assert!(!fixture.test.repo.join("made.txt").exists(), "what fails isn't merged");

    save(&fixture, &id, "mended\n", "broken\n").await.unwrap();
    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();
    fixture.wait_until(|| merged(&fixture, &id)).await;
    assert_eq!(std::fs::read_to_string(fixture.test.repo.join("made.txt")).unwrap(), "mended\n");
    assert_eq!(checks(), 3);
}

#[tokio::test]
async fn an_edit_while_the_check_runs_is_checked_too_before_it_merges() {
    let fixture = Fixture::new("edit-during-check");
    let root = fixture.test.root.clone();
    std::fs::write(root.join("hold-check"), "").unwrap();
    let check = format!("cat made.txt >> '{0}/checked'; while [ -f '{0}/hold-check' ]; do sleep 0.05; done", root.display());
    with_check(&fixture, &check, 3);
    let id = fixture.manager.create(&fixture.project.id, "please-write").unwrap().agent.id;
    fixture.wait_until(|| root.join("checked").exists()).await;
    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();

    save(&fixture, &id, "mine\n", "made\n").await.unwrap();
    assert!(fixture.manager.agent(&id).unwrap().merge_when_ready.on, "its turn goes on, and so does merging");
    std::fs::remove_file(root.join("hold-check")).unwrap();
    fixture.wait_until(|| merged(&fixture, &id)).await;
    assert_eq!(std::fs::read_to_string(root.join("checked")).unwrap(), "made\nmine\n");
    assert_eq!(std::fs::read_to_string(fixture.test.repo.join("made.txt")).unwrap(), "mine\n");
}

#[tokio::test]
async fn a_turn_that_changes_nothing_still_has_the_users_edit_checked() {
    let fixture = Fixture::new("edit-next-turn");
    let check = format!("cat made.txt >> '{}'", fixture.test.root.join("checked").display());
    with_check(&fixture, &check, 3);
    let id = made_a_file(&fixture).await;
    save(&fixture, &id, "mine\n", "made\n").await.unwrap();
    fixture.manager.send(&id, "Have a look").unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(std::fs::read_to_string(fixture.test.root.join("checked")).unwrap(), "made\nmine\n");
    assert!(!fixture.manager.agent(&id).unwrap().check.edited);
}

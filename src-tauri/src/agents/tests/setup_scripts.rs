//! Setup scripts end with their task and with Vixen, and tests get a database of their own.

use super::*;

/// Start a task whose setup script never ends by itself, once that runs: the task, and the
/// process it started. `teardown` runs when it's discarded.
async fn in_long_setup(fixture: &Fixture, teardown: &str) -> (Agent, u32) {
    let pid_file = fixture.test.root.join("setup-pid");
    let setup_script = format!("sleep 300 & echo $! > '{0}.new'; mv '{0}.new' '{0}'; wait", pid_file.display());
    fixture
        .manager
        .save_project_settings(&fixture.project.id, setup::ProjectSettings { setup_script, teardown_script: teardown.into(), ..setup::ProjectSettings::default() })
        .unwrap();
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    fixture.wait_until(|| pid_file.exists()).await;
    let pid = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    (fixture.manager.agent(&id).unwrap(), pid)
}

fn runs(pid: u32) -> bool {
    std::process::Command::new("/bin/kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().unwrap().success()
}

#[tokio::test]
async fn discarding_a_task_ends_its_setup_before_the_teardown_runs_and_leaves_nothing_behind() {
    let fixture = Fixture::new("discard-in-script");
    let torn_down = fixture.test.root.join("torn-down");
    let pid_file = fixture.test.root.join("setup-pid");
    let teardown = format!("kill -0 $(cat '{}') 2>/dev/null && echo overlaps > '{1}' || echo alone > '{1}'", pid_file.display(), torn_down.display());
    let (agent, pid) = in_long_setup(&fixture, &teardown).await;

    fixture.manager.discard(&agent.id).await.unwrap();

    assert!(!runs(pid));
    assert_eq!(std::fs::read_to_string(torn_down).unwrap().trim(), "alone");
    assert!(!agent.worktree.exists() && fixture.manager.agent(&agent.id).is_err());
    assert!(!branches(&fixture).contains("vixen/"));
    assert!(fixture.manager.setups.lock().unwrap().is_empty());
    assert!(!fixture.log().contains("Look around"), "and the agent never starts");
    assert!(fixture.host.notifications.lock().unwrap().is_empty(), "a discard is no failure");
}

#[tokio::test]
async fn quitting_ends_setup_scripts_and_the_task_isnt_said_to_have_failed() {
    let fixture = Fixture::new("quit-in-script");
    let (agent, pid) = in_long_setup(&fixture, "").await;
    fixture.manager.stop_all();
    fixture.wait_until(|| !runs(pid)).await;
    assert_eq!(fixture.manager.agent(&agent.id).unwrap().status, AgentStatus::Preparing);
}

const SHOP: &str = "DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_DATABASE=shop\n";
const SHOP_TEST: &str = "APP_URL=http://shop.test\nDB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_DATABASE=shop_test\n";

#[tokio::test]
async fn the_tests_of_each_task_get_a_database_of_their_own_that_goes_with_the_task() {
    let fixture = Fixture::new("test-database");
    std::fs::write(fixture.test.repo.join(".env"), SHOP).unwrap();
    std::fs::write(fixture.test.repo.join(".env.testing"), SHOP_TEST).unwrap();
    std::fs::write(fixture.test.repo.join(".gitignore"), ".env*\n").unwrap();
    let mut names = std::collections::HashSet::new();
    let mut ids = Vec::new();
    for _ in 0..2 {
        let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
        let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
        let (own, tests) = (agent.env.database.unwrap().name, agent.env.test_database.unwrap().name);
        let written = std::fs::read_to_string(agent.worktree.join(".env.testing")).unwrap();
        assert!(written.contains(&format!("DB_DATABASE={tests}")) && written.contains("APP_URL=http://shop.test"), "{written}");
        assert!(std::fs::read_to_string(agent.worktree.join(".env")).unwrap().contains(&format!("DB_DATABASE={own}")));
        names.extend([own, tests]);
        ids.push(id);
    }
    assert_eq!(names.len(), 4);
    assert_eq!(*fixture.host.server.lock().unwrap(), names);
    assert!(fixture.log().contains("so migrations and tests can't disturb"));
    for id in ids {
        fixture.manager.discard(&id).await.unwrap();
    }
    assert!(fixture.host.server.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_agent_whose_tests_share_a_database_named_in_git_is_told_so() {
    let fixture = Fixture::new("test-database-shared");
    std::fs::write(fixture.test.repo.join(".env"), SHOP).unwrap();
    std::fs::write(fixture.test.repo.join(".env.testing"), SHOP_TEST).unwrap();
    git::run(&fixture.test.repo, &["add", ".env.testing"]).unwrap();
    git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Test settings"]).unwrap();
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    assert_eq!(std::fs::read_to_string(agent.worktree.join(".env.testing")).unwrap(), SHOP_TEST);
    assert_eq!((agent.env.test_database, agent.env.shared_test_database.as_deref()), (None, Some("shop_test")));
    let told = fixture.log();
    assert!(told.contains("so migrations can't disturb") && told.contains("Its tests use the database `shop_test`"), "{told}");
}

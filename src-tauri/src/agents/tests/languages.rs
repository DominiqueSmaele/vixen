//! Projects with their own versions of languages: everything Vixen runs for one gets them, its
//! coding CLIs keep the Node they have, and a version that's gone stops things clearly.

use super::cli_agents::{FAKE_CODEX, codex, install};
use super::*;
use crate::agents::actions::ProjectAction;
use crate::languages::Language;
use crate::languages::tests::{Mac, picks};

/// A Mac with Node 22 and 20 from Homebrew, whose login shell has neither.
fn with_node(fixture: &Fixture, name: &str) -> Mac {
    let mac = Mac::new(name);
    mac.brew("node@22", "22.1.0", Language::Node);
    mac.brew("node@20", "20.9.0", Language::Node);
    fixture.manager.set_languages(Arc::new(mac.languages()));
    mac
}

/// The fixture's project picks `pick` as its Node, with these settings besides.
fn pick_node(fixture: &Fixture, pick: &str, settings: setup::ProjectSettings) {
    let languages = picks(&[("node", pick)]);
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { languages, ..settings }).unwrap();
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default().trim().to_string()
}

#[tokio::test]
async fn setup_the_app_checks_actions_the_terminal_and_teardown_all_run_on_the_projects_version() {
    let fixture = Fixture::new("lang-all");
    let _mac = with_node(&fixture, "all");
    let said = |what: &str| fixture.test.root.join(format!("{what}.txt"));
    let say = |what: &str| format!("node > '{}'", said(what).display());
    let settings = setup::ProjectSettings {
        setup_script: say("setup"),
        teardown_script: say("teardown"),
        check_command: say("check"),
        dev_command: format!("{}; exec python3 -m http.server $PORT --bind 127.0.0.1", say("app")),
        actions: vec![ProjectAction { id: "it".into(), name: "It".into(), command: say("action"), shortcut: String::new() }],
        ..setup::ProjectSettings::default()
    };
    pick_node(&fixture, "homebrew:20", settings);

    let id = fixture.manager.create(&fixture.project.id, "please-write").unwrap().agent.id;
    fixture.wait_until(|| !checks(&fixture.manager.transcript(&id).unwrap()).is_empty()).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.preview(&id).await.unwrap();
    fixture.manager.stop_dev_server(&id);
    fixture.manager.run_action(&id, "it").unwrap();
    fixture.wait_until(|| !read(&said("action")).is_empty()).await;
    fixture.manager.open_terminal(&id, 80, 24).unwrap();
    fixture.manager.write_terminal(&id, &format!("{}\n", say("terminal"))).unwrap();
    fixture.wait_until(|| !read(&said("terminal")).is_empty()).await;
    fixture.manager.discard(&id).await.unwrap();

    for what in ["setup", "check", "app", "action", "terminal", "teardown"] {
        assert_eq!(read(&said(what)), "node@20 20.9.0", "{what}");
    }
}

#[tokio::test]
async fn a_task_follows_what_its_own_worktree_asks_for() {
    let fixture = Fixture::new("lang-asked");
    let _mac = with_node(&fixture, "asked-task");
    std::fs::write(fixture.test.repo.join(".nvmrc"), "20\n").unwrap();
    git::run(&fixture.test.repo, &["add", ".nvmrc"]).unwrap();
    git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Pin Node"]).unwrap();
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    let worktree = fixture.wait_for(&id, AgentStatus::Idle).await.agent.worktree;
    let node = || {
        let env = fixture.manager.script_env(&id).unwrap();
        let output = std::process::Command::new("/bin/bash").args(["-c", "node"]).env_clear().envs(env).output().unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    assert_eq!(node(), "node@20 20.9.0");
    std::fs::write(worktree.join(".nvmrc"), "22\n").unwrap();
    assert_eq!(node(), "node@22 22.1.0", "the task moves to another version, not the project");
}

#[tokio::test]
async fn a_project_without_versions_gives_its_tasks_the_login_shells_environment() {
    let fixture = Fixture::new("lang-none");
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let before = fixture.manager.script_env(&id).unwrap();
    let _mac = with_node(&fixture, "none");
    assert_eq!(fixture.manager.script_env(&id).unwrap(), before);
    fixture.manager.open_terminal(&id, 80, 24).unwrap();
}

#[tokio::test]
async fn a_picked_version_that_is_gone_stops_a_task_before_anything_is_made_for_it() {
    let fixture = Fixture::new("lang-gone");
    let mac = with_node(&fixture, "gone-task");
    let check = setup::ProjectSettings { check_command: "node".into(), dev_command: "node".into(), ..setup::ProjectSettings::default() };
    pick_node(&fixture, "homebrew:22", check.clone());
    let id = fixture.manager.create(&fixture.project.id, "please-write").unwrap().agent.id;
    fixture.wait_until(|| !checks(&fixture.manager.transcript(&id).unwrap()).is_empty()).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    std::fs::remove_file(mac.folder.path().join("brew/opt/node@22")).unwrap();
    let gone = "Node 22 from Homebrew, which isn't installed any more";
    assert!(fixture.manager.open_terminal(&id, 80, 24).unwrap_err().contains(gone));
    assert!(fixture.manager.preview(&id).await.unwrap_err().contains(gone));

    // The agent can't do anything about it, so the check isn't sent back to it as failed.
    std::fs::write(fixture.manager.agent(&id).unwrap().worktree.join("by-hand.txt"), "x\n").unwrap();
    fixture.manager.check_after_turn(&id, "node".into());
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("The check didn't run. This project uses Node 22")).await;
    assert!(!entry_texts(&fixture.manager.transcript(&id).unwrap()).contains(check::PREFIX));

    let next = fixture.manager.create(&fixture.project.id, "Another").unwrap().agent.id;
    let failed = fixture.wait_for(&next, AgentStatus::Failed).await;
    assert!(failed.agent.error.as_deref().is_some_and(|error| error.contains(gone)), "{:?}", failed.agent.error);
    assert!(!failed.agent.worktree.join(".git").exists(), "no worktree is left half made");
}

#[tokio::test]
async fn asking_for_a_version_that_isnt_here_is_told_once_in_the_task() {
    let fixture = Fixture::new("lang-missing");
    let _mac = with_node(&fixture, "missing-task");
    std::fs::write(fixture.test.repo.join(".nvmrc"), "18\n").unwrap();
    git::run(&fixture.test.repo, &["add", ".nvmrc"]).unwrap();
    git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Pin Node"]).unwrap();
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let said = entry_texts(&fixture.manager.transcript(&id).unwrap());
    assert_eq!(said.matches("asks for Node 18 in .nvmrc, which isn't installed").count(), 1, "{said}");
}

#[tokio::test]
async fn a_coding_cli_keeps_its_own_node_and_what_it_starts_gets_the_projects() {
    let fixture = Fixture::new("lang-cli");
    let _mac = with_node(&fixture, "cli-task");
    pick_node(&fixture, "homebrew:20", setup::ProjectSettings::default());
    let ran = fixture.test.root.join("own-node.txt");
    // The login shell's Node, which runs the script it's given; Codex is such a script.
    install(&fixture, "node", &format!("#!/bin/sh\necho \"$1\" >> '{}'\nexec /bin/sh \"$@\"\n", ran.display()));
    let inside = fixture.test.root.join("inside.txt");
    let script = FAKE_CODEX.replacen("#!/bin/sh\n", &format!("#!/usr/bin/env node\nnode > '{}'\n", inside.display()), 1);
    install(&fixture, "codex", &script);

    let id = fixture.manager.create_with(&fixture.project.id, "please-run the listing", Some(codex("gpt-6.2-sol")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(read(&ran).ends_with("bin/codex"), "its own Node runs it: {}", read(&ran));
    assert_eq!(read(&inside), "node@20 20.9.0", "the commands it starts get the project's");
}

#[tokio::test]
async fn an_agents_commands_stop_when_their_version_is_removed_under_it() {
    let fixture = Fixture::new("lang-removed");
    let mac = with_node(&fixture, "removed");
    pick_node(&fixture, "homebrew:22", setup::ProjectSettings::default());
    let env = fixture.manager.language_env(&fixture.project_now(), &fixture.test.repo, mac.env()).unwrap();
    let toolbox = Toolbox::new(fixture.test.repo.clone(), env, None);
    let node = json!({ "command": "node" });
    let run = || engine::tools::run("Bash", &node, &toolbox);
    assert!(run().await.output.contains("node@22 22.1.0"));
    std::fs::remove_file(mac.folder.path().join("brew/opt/node@22")).unwrap();
    let outcome = run().await;
    assert!(outcome.is_error && outcome.output.contains("own version of a language was removed"), "{}", outcome.output);
}

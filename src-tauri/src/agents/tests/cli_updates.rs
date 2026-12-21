//! Keeping coding CLIs up to date, end to end: a fake CLI installed the way `npm install
//! --global` installs one, beside a fake `npm` that notes what it's asked and installs by
//! rewriting the CLI's version. Each test's CLI has its own name, so the processes of other
//! tests running at once never count as using it.

use super::*;
use crate::agents::cli::{CLAUDE, Cli};
use crate::agents::cli_updates::{CHANGED_EVENT, ToolStanding};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;

/// A coding CLI at version 1.0.0 under a pretend npm prefix, and the newest version npm knows.
struct FakeTool {
    cli: Cli,
    /// Where it's found on the login shell's PATH: a link into the npm prefix.
    path: PathBuf,
    /// The npm prefix, as `npm install --prefix` gets it.
    prefix: PathBuf,
    /// The CLI's own folder under the prefix.
    package: PathBuf,
    /// Every command the fake npm ran, and `start` and `end` around each install.
    log: PathBuf,
}

fn write_program(path: &Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The fake CLI and npm for test `name`; npm offers 2.0.0 until the test says otherwise.
fn npm_tool(fixture: &Fixture, name: &str) -> FakeTool {
    let program: &'static str = Box::leak(format!("vixen-fake-{name}").into_boxed_str());
    let package_name: &'static str = Box::leak(format!("@vixen-test/{program}").into_boxed_str());
    let cli = Cli { name: "Fake Tool", program, install: "npm install -g @vixen-test/fake", package: package_name };
    let root = fixture.test.root.clone();
    let prefix = root.join("npm");
    let package = prefix.join("lib/node_modules").join(package_name);
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("version"), "1.0.0").unwrap();
    std::fs::write(root.join("latest"), "2.0.0\n").unwrap();
    let log = root.join("npm.log");
    write_program(
        &package.join("cli.sh"),
        &format!("#!/bin/sh\ncase \"$1\" in\n  --version) echo \"fake-tool $(cat '{version}')\" ;;\n  --wait) sleep 30 ;;\nesac\n", version = package.join("version").display()),
    );
    let path = root.join("bin").join(program);
    std::fs::create_dir_all(root.join("bin")).unwrap();
    std::os::unix::fs::symlink(package.join("cli.sh"), &path).unwrap();
    write_program(
        &prefix.join("bin/npm"),
        &format!(
            "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$1\" in\n  view) cat '{latest}' ;;\n  install)\n    echo start >> '{log}'\n    if [ -f '{fails}' ]; then echo 'npm ERR! code E500' >&2; echo end >> '{log}'; exit 1; fi\n    sleep 0.3\n    cp '{latest}' '{version}'\n    echo end >> '{log}' ;;\nesac\n",
            log = log.display(),
            latest = root.join("latest").display(),
            fails = root.join("npm-fails").display(),
            version = package.join("version").display(),
        ),
    );
    let prefix = std::fs::canonicalize(&prefix).unwrap();
    FakeTool { cli, path, prefix, package, log }
}

impl FakeTool {
    fn npm_log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn installs(&self) -> usize {
        self.npm_log().lines().filter(|line| *line == "start").count()
    }

    fn installed_version(&self) -> String {
        std::fs::read_to_string(self.package.join("version")).unwrap().trim().to_string()
    }
}

fn switch(fixture: &Fixture, on: bool) {
    fixture.manager.set_options(AgentOptions { update_coding_tools: on, ..AgentOptions::default() });
}

async fn ready(fixture: &Fixture, name: &str) -> FakeTool {
    let tool = npm_tool(fixture, name);
    switch(fixture, true);
    fixture.manager.launch_ready().await.unwrap();
    tool
}

#[tokio::test]
async fn an_npm_install_updates_with_npm_into_its_own_prefix_and_settings_shows_the_new_version() {
    let fixture = Fixture::new("tools-npm");
    let tool = ready(&fixture, "npm-updates").await;
    fixture.manager.update_coding_tool(tool.cli, true).await;

    let view = fixture.manager.coding_tool(tool.cli);
    assert_eq!((view.version.as_deref(), view.status.as_str(), view.standing), (Some("2.0.0"), "Updated to 2.0.0.", ToolStanding::Ready));
    assert!(view.checked_at.is_some());
    let log = tool.npm_log();
    assert!(log.contains(&format!("view {} version", tool.cli.package)), "{log}");
    assert!(log.contains(&format!("install --global --prefix {} {}@2.0.0", tool.prefix.display(), tool.cli.package)), "{log}");
    assert_eq!(tool.installed_version(), "2.0.0");
    let told = fixture.host.events.lock().unwrap().iter().filter(|(event, _)| event == CHANGED_EVENT).count();
    assert!(told >= 2, "Settings hears it start and end");
}

#[tokio::test]
async fn an_up_to_date_cli_isnt_installed_again() {
    let fixture = Fixture::new("tools-current");
    let tool = ready(&fixture, "npm-current").await;
    std::fs::write(fixture.test.root.join("latest"), "1.0.0\n").unwrap();
    fixture.manager.update_coding_tool(tool.cli, true).await;
    let view = fixture.manager.coding_tool(tool.cli);
    assert_eq!((view.version.as_deref(), view.status.as_str()), (Some("1.0.0"), "Up to date."));
    assert_eq!(tool.installs(), 0);
}

#[tokio::test]
async fn a_failed_update_keeps_the_old_cli_working_says_why_and_isnt_tried_again_for_hours() {
    let fixture = Fixture::new("tools-fails");
    let tool = ready(&fixture, "npm-fails").await;
    std::fs::write(fixture.test.root.join("npm-fails"), "").unwrap();
    fixture.manager.update_coding_tool(tool.cli, false).await;

    let view = fixture.manager.coding_tool(tool.cli);
    assert_eq!(view.standing, ToolStanding::Failed);
    assert!(view.status.starts_with("The update failed, so 1.0.0 stays."), "{}", view.status);
    assert!(view.status.contains("npm ERR! code E500"), "it says what npm said: {}", view.status);
    let still = std::process::Command::new(&tool.path).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&still.stdout).trim(), "fake-tool 1.0.0", "the old one still runs");

    fixture.manager.update_coding_tools_due(&[tool.cli]).await;
    fixture.manager.update_coding_tool(tool.cli, false).await;
    assert_eq!(tool.installs(), 1, "the background loop doesn't try again at its next wakes");
    std::fs::remove_file(fixture.test.root.join("npm-fails")).unwrap();
    fixture.manager.update_coding_tool(tool.cli, true).await;
    assert_eq!(fixture.manager.coding_tool(tool.cli).status, "Updated to 2.0.0.", "Update Now tries at once");
}

#[tokio::test]
async fn switched_off_nothing_is_asked_in_the_background_nor_with_update_now() {
    let fixture = Fixture::new("tools-off");
    let tool = ready(&fixture, "npm-off").await;
    switch(&fixture, false);
    fixture.manager.update_coding_tools_due(&[tool.cli]).await;
    let refused = fixture.manager.update_coding_tool_now(CLAUDE.program).await.unwrap_err();
    assert_eq!(refused, "Switch on “Keep coding tools up to date” first.");
    assert_eq!(tool.npm_log(), "", "npm was never asked");

    switch(&fixture, true);
    fixture.manager.update_coding_tools_due(&[tool.cli]).await;
    assert_eq!(tool.installs(), 1, "switched on, the next wake updates it");
}

#[tokio::test]
async fn never_updates_while_vixen_runs_the_cli_and_then_does_once_it_stops() {
    let fixture = Fixture::new("tools-leased");
    let tool = ready(&fixture, "npm-leased").await;
    let lease = fixture.manager.coding_tools.try_use(tool.cli.program).unwrap();
    fixture.manager.update_coding_tool(tool.cli, true).await;
    let view = fixture.manager.coding_tool(tool.cli);
    assert_eq!((view.status.as_str(), view.version.as_deref()), ("Updates once nothing is using it.", Some("1.0.0")));
    assert_eq!(tool.npm_log(), "", "not even asked: it couldn't install now anyway");

    drop(lease);
    fixture.manager.update_coding_tools_due(&[tool.cli]).await;
    assert_eq!(tool.installed_version(), "2.0.0", "in use isn't a look, so the next wake tries again");
}

#[tokio::test]
async fn never_updates_while_any_process_on_the_mac_runs_the_cli() {
    let fixture = Fixture::new("tools-running");
    let tool = ready(&fixture, "npm-running").await;
    // As if typed in the built-in terminal, or run by a check: Vixen holds no lease for it.
    let mut running = std::process::Command::new(&tool.path).arg("--wait").process_group(0).spawn().unwrap();
    fixture.manager.update_coding_tool(tool.cli, true).await;
    assert_eq!(fixture.manager.coding_tool(tool.cli).status, "Updates once nothing is using it.");
    assert_eq!(tool.installs(), 0);

    crate::process::signal_group(running.id(), libc::SIGKILL);
    running.wait().unwrap();
    fixture.manager.update_coding_tool(tool.cli, true).await;
    assert_eq!(tool.installed_version(), "2.0.0");
}

#[tokio::test]
async fn two_looks_at_one_cli_at_once_install_it_once_even_from_two_vixens() {
    let fixture = Fixture::new("tools-twice");
    let tool = ready(&fixture, "npm-twice").await;
    let other = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    other.set_options(AgentOptions { update_coding_tools: true, ..AgentOptions::default() });
    other.launch_ready().await.unwrap();

    tokio::join!(fixture.manager.update_coding_tool(tool.cli, true), fixture.manager.update_coding_tool(tool.cli, true), other.update_coding_tool(tool.cli, true));
    assert_eq!(tool.installs(), 1, "{}", tool.npm_log());
    assert_eq!(tool.installed_version(), "2.0.0");
    other.stop_all();
}

#[tokio::test]
async fn a_cli_installed_some_other_way_is_left_to_the_user() {
    let fixture = Fixture::new("tools-manual");
    let program: &'static str = "vixen-fake-copied-by-hand";
    write_program(&fixture.test.root.join("bin").join(program), "#!/bin/sh\necho 'copied 3.1.0'\n");
    let cli = Cli { name: "Copied", program, install: "npm install -g @vixen-test/copied", package: "@vixen-test/copied" };
    switch(&fixture, true);
    fixture.manager.launch_ready().await.unwrap();
    fixture.manager.update_coding_tool(cli, true).await;
    let view = fixture.manager.coding_tool(cli);
    assert_eq!(view.standing, ToolStanding::Manual);
    assert_eq!(view.version.as_deref(), Some("3.1.0"), "its version still shows");
    assert_eq!(view.status, "Installed in a way Vixen can't update.");
    assert_eq!(view.checked_at, None, "nothing was asked");
}

#[tokio::test]
async fn a_claude_code_agent_started_mid_update_waits_for_it_then_starts_with_its_message() {
    let fixture = Fixture::new("tools-claude-waits");
    fixture.manager.launch_ready().await.unwrap();
    let updating = fixture.manager.coding_tools.try_update(CLAUDE.program).unwrap();
    let id = fixture.manager.create(&fixture.project.id, "Hello there").unwrap().agent.id;
    fixture
        .wait_until(|| {
            fixture
                .manager
                .transcript(&id)
                .unwrap()
                .iter()
                .any(|entry| matches!(entry, Entry::Notice { text, .. } if text == "Claude Code is updating. The agent starts once it's done."))
        })
        .await;
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Working, "it shows as working meanwhile");
    assert!(!fixture.agent(&id).running);
    assert!(fixture.log().is_empty(), "Claude Code never ran mid-update: {}", fixture.log());

    drop(updating);
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let sent = std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap_or_default();
    assert!(sent.contains("Hello there"), "its first message went once it ran: {sent}");
    assert!(fixture.manager.coding_tools.try_update(CLAUDE.program).is_none(), "and no update runs while its process does");
}

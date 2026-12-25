//! Files of any kind attached to a message, by the rules at the top of `agents/attachments.rs`:
//! where they're kept, what the agent hears of them and may do with them, and when they go.

use super::*;

/// Attach a file as the composer does, a piece at a time; its id, for the message.
pub(super) fn attach(fixture: &Fixture, name: &str, content: &[u8]) -> String {
    let file = fixture.manager.start_attachment(name, u64::try_from(content.len()).unwrap()).unwrap();
    for piece in content.chunks(5) {
        fixture.manager.add_to_attachment(&file, piece).unwrap();
    }
    file
}

/// The files of every message in the conversation, in order.
pub(super) fn files_of(fixture: &Fixture, id: &str) -> Vec<AttachedFile> {
    fixture.manager.transcript(id).unwrap().into_iter().filter_map(|entry| if let Entry::User { files, .. } = entry { Some(files) } else { None }).flatten().collect()
}

fn folder(fixture: &Fixture, id: &str) -> PathBuf {
    fixture.manager.attachments_dir(id)
}

fn count(folder: &Path) -> usize {
    std::fs::read_dir(folder).map(Iterator::count).unwrap_or(0)
}

/// How many files wait for a message.
fn waiting(fixture: &Fixture) -> usize {
    count(&folder(fixture, ".waiting"))
}

/// The user messages Vixen wrote to the fake Claude Code.
fn told(fixture: &Fixture) -> Vec<String> {
    let log = std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap_or_default();
    let lines = log.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|line| line["type"] == "user");
    lines.map(|line| line["message"]["content"].as_str().map_or_else(|| line["message"]["content"].to_string(), str::to_string)).collect()
}

async fn idle_task(fixture: &Fixture) -> String {
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    id
}

#[tokio::test]
async fn a_file_is_kept_with_the_task_and_claude_code_hears_where_it_may_read_it() {
    let fixture = Fixture::new("files-claude");
    let picks = Picks { files: vec![attach(&fixture, "sales 2026.csv", b"month,total\njan,3\n")], images: vec![png()], ..Picks::default() };
    let id = fixture.manager.create_picked(&fixture.project.id, "What's in this?", picks).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let files = files_of(&fixture, &id);
    let [file] = files.as_slice() else { panic!("{files:?}") };
    assert_eq!((file.name.as_str(), file.size, file.path.clone()), ("sales 2026.csv", 18, folder(&fixture, &id).join("sales 2026.csv")));
    assert_eq!(std::fs::read_to_string(&file.path).unwrap(), "month,total\njan,3\n");
    assert_eq!(waiting(&fixture), 0, "it moved to the task");
    let first = &told(&fixture)[0];
    assert!(first.contains("What's in this?") && first.contains("sales 2026.csv") && first.contains("(18 bytes)") && first.contains(&file.path.display().to_string()), "{first}");
    assert!(first.contains("image/png"), "the image goes along as before: {first}");
    let started = last_start(&fixture.log());
    let attached = format!("(/{}/**)", folder(&fixture, &id).display());
    assert!(started.contains(&format!("Read{attached}")) && started.contains(&format!("Edit{attached}")), "{started}");
    let (allowed, denied) = started.split_once("--disallowedTools").unwrap();
    assert!(allowed.contains(&format!("Read{attached}")) && denied.contains(&format!("Edit{attached}")), "read, never changed: {started}");

    fixture.manager.discard(&id).await.unwrap();
    assert!(!folder(&fixture, &id).exists(), "it goes with the task");
}

#[tokio::test]
async fn files_sent_while_the_agent_works_and_ones_that_share_a_name_are_all_kept() {
    let fixture = Fixture::new("files-busy");
    let id = idle_task(&fixture).await;
    fixture.manager.send_from_user(&id, "please-hang on", &[]).unwrap();
    fixture.wait_for(&id, AgentStatus::Working).await;
    let files = [attach(&fixture, "app.log", b"one"), attach(&fixture, "app.log", b"two"), attach(&fixture, "../../agents/evil.json", b"{}")];
    fixture.manager.send_with_files(&id, "", &[], &files).unwrap();

    let kept = files_of(&fixture, &id);
    let names: Vec<_> = kept.iter().map(|file| file.path.strip_prefix(folder(&fixture, &id)).unwrap().display().to_string()).collect();
    assert_eq!(names, ["app.log", "app-2.log", ".._.._agents_evil.json"]);
    assert_eq!(std::fs::read_to_string(&kept[0].path).unwrap(), "one");
    assert_eq!(std::fs::read_to_string(&kept[1].path).unwrap(), "two");
    assert!(!fixture.test.root.join("data/agents/evil.json").exists());
    fixture.wait_until(|| told(&fixture).iter().any(|message| message.contains("Look at the attached files.") && message.contains("app-2.log"))).await;
    assert_eq!(typed_by_user(&fixture.manager.transcript(&id).unwrap()).last(), Some(&Some(false)), "the words are Vixen's, so the arrow keys don't bring them back");
}

#[tokio::test]
async fn a_refused_message_leaves_nothing_behind_and_its_files_can_go_again() {
    let fixture = Fixture::new("files-refused");
    let id = idle_task(&fixture).await;
    let file = attach(&fixture, "notes.txt", b"keep me");

    // Refused as the message is taken, after its files were saved.
    let along = Along { files: std::slice::from_ref(&file), ..Along::default() };
    assert!(fixture.manager.send_message(&id, "Look", along, Sender::AfterLimit).is_err());
    assert!(!folder(&fixture, &id).exists());
    // The second of two files is gone: the first isn't left behind.
    assert!(fixture.manager.send_with_files(&id, "Look", &[png()], &[file.clone(), "nothing".into()]).unwrap_err().contains("attach it again"));
    assert!(!folder(&fixture, &id).exists());
    // A new task that can't start.
    let picks = Picks { files: vec![file.clone()], base_branch: Some("no-such-branch".into()), ..Picks::default() };
    assert!(fixture.manager.create_picked(&fixture.project.id, "Look", picks).is_err());
    assert_eq!((waiting(&fixture), count(&fixture.test.root.join("data/attachments"))), (1, 1), "only the waiting file is there");

    fixture.manager.send_with_files(&id, "Look", &[], &[file]).unwrap();
    assert_eq!(std::fs::read_to_string(&files_of(&fixture, &id)[0].path).unwrap(), "keep me");
    assert_eq!(waiting(&fixture), 0);
}

#[tokio::test]
async fn only_whole_files_go_and_only_so_many_of_so_much() {
    let fixture = Fixture::new("files-limits");
    let id = idle_task(&fixture).await;
    let half = fixture.manager.start_attachment("big.log", 10).unwrap();
    fixture.manager.add_to_attachment(&half, b"12345").unwrap();
    assert!(fixture.manager.send_with_files(&id, "Look", &[], std::slice::from_ref(&half)).unwrap_err().contains("still being attached"));
    assert!(fixture.manager.add_to_attachment(&half, b"678901").unwrap_err().contains("changed"), "more than it said it was");
    assert_eq!(waiting(&fixture), 0, "nothing of it stays");

    assert!(fixture.manager.start_attachment("film.mov", 101 * 1024 * 1024).unwrap_err().contains("larger than 100 MB"));
    let many: Vec<String> = (0..11).map(|n| attach(&fixture, &format!("{n}.txt"), b"x")).collect();
    assert!(fixture.manager.send_with_files(&id, "Look", &[], &many).unwrap_err().contains("up to 10 files"));
    fixture.manager.discard_attachment("../../projects.json");
    assert!(fixture.test.root.join("data/projects.json").exists(), "only files that wait can be let go");
    for file in &many {
        fixture.manager.discard_attachment(file);
    }
    assert_eq!(waiting(&fixture), 0);
    let empty = attach(&fixture, "empty.txt", b"");
    fixture.manager.send_with_files(&id, "Look", &[], &[empty]).unwrap();
    assert_eq!(files_of(&fixture, &id)[0].size, 0);
}

#[tokio::test]
async fn files_that_waited_for_a_message_when_vixen_closed_are_cleared() {
    let fixture = Fixture::new("files-restart");
    let id = idle_task(&fixture).await;
    let sent = attach(&fixture, "sent.txt", b"sent");
    fixture.manager.send_with_files(&id, "Look", &[], &[sent]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    attach(&fixture, "waiting.txt", b"never sent");
    assert_eq!(waiting(&fixture), 1);
    let _reopened = Fixture::manager(&fixture.test, fixture.host.clone());
    assert_eq!(waiting(&fixture), 0);
    assert!(files_of(&fixture, &id)[0].path.exists(), "what was sent stays");
}

#[tokio::test]
async fn an_engine_agent_reads_its_own_files_but_no_other_tasks_and_changes_none() {
    let first = MockApi::start(vec![(200, text_reply("Ready.")), (200, text_reply("Ready."))]).await;
    let fixture = Fixture::new("files-engine");
    fixture.manager.set_options(first.options());
    let task = |files: Vec<String>| Picks { choice: Some(on_test("m")), files, ..Picks::default() };
    let other = fixture.manager.create_picked(&fixture.project.id, "Other task", task(vec![attach(&fixture, "secret.txt", b"theirs")])).unwrap().agent.id;
    fixture.wait_for(&other, AgentStatus::Idle).await;
    let id = fixture.manager.create_picked(&fixture.project.id, "Read it", task(vec![attach(&fixture, "app.log", b"started\nfailed at 12:03\n")])).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let own = files_of(&fixture, &id)[0].path.display().to_string();
    let theirs = files_of(&fixture, &other)[0].path.display().to_string();
    assert!(first.request(1)["messages"].to_string().contains(&own), "{}", first.request(1));

    // Now that the paths are known: a model that tries them all.
    let calls = [
        ("Read", json!({ "file_path": own })),
        ("Grep", json!({ "pattern": "failed", "path": own })),
        ("Read", json!({ "file_path": theirs })),
        ("Read", json!({ "file_path": fixture.test.root.join("data/projects.json") })),
        ("Write", json!({ "file_path": own, "content": "mine" })),
        ("Edit", json!({ "file_path": own, "old_string": "failed", "new_string": "fine" })),
    ];
    let replies = calls.iter().map(|(name, input)| (200, tool_reply("", name, input.clone()))).chain([(200, text_reply("Done."))]).collect();
    let api = MockApi::start(replies).await;
    fixture.manager.kill(&id);
    fixture.manager.set_options(api.options());
    fixture.manager.send(&id, "Try them").unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let entries = fixture.manager.transcript(&id).unwrap();
    let results: Vec<(String, bool)> =
        entries.into_iter().filter_map(|entry| if let Entry::Tool { output, is_error, .. } = entry { Some((output.unwrap_or_default(), is_error)) } else { None }).collect();
    assert_eq!(results.len(), calls.len(), "{results:?}");
    assert!(!results[0].1 && results[0].0.contains("failed at 12:03"), "{results:?}");
    assert!(!results[1].1 && results[1].0.contains("app.log:2:failed at 12:03"), "{results:?}");
    assert!(results[2..].iter().all(|(output, failed)| *failed && output.contains("outside the project")), "{results:?}");
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "started\nfailed at 12:03\n");
}

#[tokio::test]
async fn only_a_real_file_in_the_tasks_own_folder_counts_as_its_attachment() {
    let fixture = Fixture::new("files-inside");
    let id = idle_task(&fixture).await;
    let file = attach(&fixture, "a.txt", b"a");
    fixture.manager.send_with_files(&id, "Look", &[], &[file]).unwrap();
    let own = folder(&fixture, &id);
    let path = |path: PathBuf| path.display().to_string();
    std::os::unix::fs::symlink(fixture.test.repo.join("README.md"), own.join("link")).unwrap();
    let counts = |path: String| fixture.manager.are_attachments(&id, &[&path]);
    assert!(counts(path(own.join("a.txt"))));
    for other in [path(own.join("link")), path(own.join("../other/a.txt")), path(fixture.test.root.join("data/projects.json")), "a.txt".into()] {
        assert!(!counts(other.clone()), "{other}");
    }
}

#[tokio::test]
async fn a_fork_has_the_files_too_and_keeps_them_when_the_source_is_gone() {
    let fixture = Fixture::new("files-fork");
    let id = fixture.manager.create(&fixture.project.id, "Look around").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let file = attach(&fixture, "app.log", b"kept");
    fixture.manager.send_with_files(&id, "Read this", &[], &[file]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let fork = fixture.manager.fork(&id, None).unwrap().agent.id;
    fixture.wait_for(&fork, AgentStatus::Idle).await;
    fixture.manager.discard(&id).await.unwrap();
    let files = files_of(&fixture, &fork);
    assert_eq!(files[0].path, folder(&fixture, &fork).join("app.log"));
    assert_eq!(std::fs::read_to_string(&files[0].path).unwrap(), "kept");
    fixture.manager.send(&fork, "Carry on").unwrap();
    fixture.wait_for(&fork, AgentStatus::Idle).await;
    let last = told(&fixture).pop().unwrap();
    assert!(last.contains(&folder(&fixture, &fork).display().to_string()) && last.ends_with("Carry on"), "its conversation names the old folder: {last}");
}

#[tokio::test]
async fn a_fork_of_an_engine_task_is_cut_before_a_message_with_files_and_names_its_own_folder() {
    let replies = vec![(200, text_reply("One.")), (200, text_reply("Two.")), (200, text_reply("Three.")), (200, text_reply("Four."))];
    let api = MockApi::start(replies).await;
    let fixture = Fixture::new("files-fork-engine");
    fixture.manager.set_options(api.options());
    let picks = Picks { choice: Some(on_test("m")), files: vec![attach(&fixture, "first.log", b"1")], ..Picks::default() };
    let id = fixture.manager.create_picked(&fixture.project.id, "First task", picks).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let second = attach(&fixture, "second.log", b"2");
    fixture.manager.send_with_files(&id, "Second message", &[], &[second]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;

    // A fork of the fork too: what the first one's history says matches its own conversation.
    let mut source = id;
    for request in [2, 3] {
        let entry = *user_entries(&fixture, &source).get(1).unwrap();
        let fork = fixture.manager.fork(&source, Some(entry)).unwrap().agent.id;
        fixture.wait_for(&fork, AgentStatus::Idle).await;
        let again = attach(&fixture, "again.log", b"3");
        fixture.manager.send_with_files(&fork, "Another way", &[], &[again]).unwrap();
        fixture.wait_for(&fork, AgentStatus::Idle).await;
        let sent = api.request(request)["messages"].to_string();
        assert!(sent.contains("First task") && sent.contains("One.") && !sent.contains("Second message") && !sent.contains("is a fork of"), "{sent}");
        assert!(sent.contains(&folder(&fixture, &fork).join("first.log").display().to_string()), "{sent}");
        assert!(!sent.contains(&folder(&fixture, &source).display().to_string()), "nothing leads to the source's folder: {sent}");
        assert_eq!(count(&folder(&fixture, &fork)), 2, "only the files of the messages it has");
        source = fork;
    }
}

#[tokio::test]
async fn a_redo_tells_of_the_same_files_without_saving_them_again() {
    let fixture = Fixture::new("files-redo");
    let id = idle_task(&fixture).await;
    let file = attach(&fixture, "app.log", b"x");
    fixture.manager.send_with_files(&id, "Read this", &[], &[file]).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let reply = fixture.manager.transcript(&id).unwrap().iter().rposition(|entry| matches!(entry, Entry::Assistant { .. })).unwrap();
    fixture.manager.redo_reply(&id, reply).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let files = files_of(&fixture, &id);
    assert_eq!((files.len(), &files[0]), (2, &files[1]));
    assert_eq!(count(&folder(&fixture, &id)), 1);
    assert!(told(&fixture).pop().unwrap().contains(&files[0].path.display().to_string()));
}

#[test]
fn a_conversation_from_before_any_file_could_be_attached_loads_and_saves_as_it_was() {
    let old = r#"{"kind":"user","text":"Like this","images":["/data/attachments/a1/1.png"]}"#;
    let entry: Entry = serde_json::from_str(old).unwrap();
    assert_eq!(entry, Entry::User { text: "Like this".into(), images: vec!["/data/attachments/a1/1.png".into()], files: Vec::new(), typed_by_user: None });
    assert_eq!(serde_json::to_string(&entry).unwrap(), old);
    let older: Entry = serde_json::from_str(r#"{"kind":"user","text":"Hi"}"#).unwrap();
    assert_eq!(older, Entry::User { text: "Hi".into(), images: Vec::new(), files: Vec::new(), typed_by_user: None });
}

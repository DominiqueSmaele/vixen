//! End-to-end tests for the agent manager against a real git repository and a
//! fake `claude` that speaks the same stream-json protocol.

use super::git::tests::TestRepo;
use super::*;
use std::time::Duration;

const FAKE_CLAUDE: &str = r#"#!/bin/sh
echo "$@" >> "$FAKE_CLAUDE_LOG"
echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
while IFS= read -r line; do
  echo "$line" >> "$FAKE_CLAUDE_LOG.stdin"
  case "$line" in
    *control_response*)
      case "$line" in
        *'"allow"'*) answer=allowed ;;
        *) answer=denied ;;
      esac
      echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"'$answer'"}]},"parent_tool_use_id":null}'
      echo '{"type":"result","subtype":"success","is_error":false,"duration_ms":5,"total_cost_usd":0.01,"result":"done"}'
      ;;
    *interrupt*)
      echo '{"type":"result","subtype":"error_during_execution","is_error":true,"duration_ms":1,"total_cost_usd":0,"result":""}'
      ;;
    *please-ask*)
      echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"touch x"}}]},"parent_tool_use_id":null}'
      echo '{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch x"}}}'
      ;;
    *please-write*)
      echo made > made.txt
      echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Wrote made.txt"}]},"parent_tool_use_id":null}'
      echo '{"type":"result","subtype":"success","is_error":false,"duration_ms":5,"total_cost_usd":0.02,"result":"done"}'
      ;;
    *please-crash*)
      echo "something broke" >&2
      exit 3
      ;;
    *)
      echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Got it"}]},"parent_tool_use_id":null}'
      echo '{"type":"result","subtype":"success","is_error":false,"duration_ms":5,"total_cost_usd":0.01,"result":"done"}'
      ;;
  esac
done
"#;

#[derive(Default)]
struct RecordingHost {
    events: Mutex<Vec<(String, Value)>>,
    notifications: Mutex<Vec<(String, String)>>,
}

impl Host for RecordingHost {
    fn emit(&self, event: &str, payload: Value) {
        self.events.lock().unwrap().push((event.to_string(), payload));
    }
    fn notify(&self, title: &str, body: &str) {
        self.notifications.lock().unwrap().push((title.to_string(), body.to_string()));
    }
    fn attention_changed(&self) {}
}

struct Fixture {
    test: TestRepo,
    host: Arc<RecordingHost>,
    manager: Arc<AgentManager>,
    project: Project,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let test = TestRepo::new(&format!("agents-{name}"));
        std::fs::write(test.repo.join(".env"), "APP_ENV=local\n").unwrap();
        std::fs::write(test.repo.join(".gitignore"), ".env\n").unwrap();
        git::run(&test.repo, &["add", "."]).unwrap();
        git::run(&test.repo, &["commit", "--quiet", "-m", "Ignore env"]).unwrap();

        let claude = test.root.join("fake-claude");
        std::fs::write(&claude, FAKE_CLAUDE).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();

        let host = Arc::new(RecordingHost::default());
        let manager = Self::manager(&test, host.clone());
        let project = manager.add_project(&test.repo).unwrap();
        Self { test, host, manager, project }
    }

    fn manager(test: &TestRepo, host: Arc<RecordingHost>) -> Arc<AgentManager> {
        let env = vec![
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
            ("FAKE_CLAUDE_LOG".to_string(), test.root.join("claude.log").display().to_string()),
        ];
        let claude = test.root.join("fake-claude");
        AgentManager::new(host, test.root.join("data"), test.root.join("worktrees"), move || Launch { claude, env })
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.test.root.join("claude.log")).unwrap_or_default()
    }

    fn agent(&self, id: &str) -> AgentView {
        self.manager.views().into_iter().find(|view| view.agent.id == id).expect("agent exists")
    }

    async fn wait_for(&self, id: &str, status: AgentStatus) -> AgentView {
        for _ in 0..200 {
            let view = self.agent(id);
            if view.agent.status == status {
                return view;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("agent never became {status:?}; it is {:?}: {:?}", self.agent(id).agent.status, self.manager.transcript(id));
    }

    async fn wait_until(&self, mut condition: impl FnMut() -> bool) {
        for _ in 0..200 {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("condition never became true");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.manager.stop_all();
    }
}

fn kinds(entries: &[Entry]) -> Vec<&'static str> {
    entries
        .iter()
        .map(|entry| match entry {
            Entry::User { .. } => "user",
            Entry::Assistant { .. } => "assistant",
            Entry::Tool { .. } => "tool",
            Entry::Permission { .. } => "permission",
            Entry::TurnEnded { .. } => "turn_ended",
            Entry::Notice { .. } => "notice",
        })
        .collect()
}

#[test]
fn titles_come_from_the_first_line_cut_at_a_word() {
    assert_eq!(title_from("Fix the mail filter\nIt shows nothing"), "Fix the mail filter");
    assert_eq!(title_from("\n\n  Trim me  "), "Trim me");
    let title = title_from("Make the select all checkbox only select mails that can actually be sent from the outbox");
    assert!(title.ends_with('…'), "{title}");
    assert!(title.chars().count() <= 61, "{title}");
    assert!(!title.contains("outbox"), "{title}");
}

#[tokio::test]
async fn adds_projects_once_and_rejects_folders_without_git() {
    let fixture = Fixture::new("projects");
    assert_eq!(fixture.project.name, "project");
    assert_eq!(fixture.project.base_branch, "main");

    let again = fixture.manager.add_project(&fixture.test.repo).unwrap();
    assert_eq!(again.id, fixture.project.id);
    assert_eq!(fixture.manager.projects().len(), 1);

    let plain = fixture.test.root.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(fixture.manager.add_project(&plain).unwrap_err().contains("isn't a git repository"));
}

#[tokio::test]
async fn creates_an_agent_in_its_own_prepared_worktree_and_runs_the_prompt() {
    let fixture = Fixture::new("create");
    let created = fixture.manager.create(&fixture.project.id, "Fix the mail filter").unwrap();
    assert_eq!(created.agent.status, AgentStatus::Preparing);
    assert_eq!(created.agent.branch, "vixen/fix-the-mail-filter");

    let view = fixture.wait_for(&created.agent.id, AgentStatus::Idle).await;

    assert!(view.running, "the process stays up for follow-ups");
    assert!(view.agent.unseen);
    assert_eq!(view.agent.session_id.as_deref(), Some("sess-1"));
    assert!((view.agent.cost_usd - 0.01).abs() < 1e-9);
    assert_eq!(git::current_branch(&view.agent.worktree).unwrap(), "vixen/fix-the-mail-filter");
    assert_eq!(view.agent.worktree, std::fs::canonicalize(&view.agent.worktree).unwrap(), "stored resolved");
    assert_eq!(std::fs::read_to_string(view.agent.worktree.join(".env")).unwrap(), "APP_ENV=local\n");

    let transcript = fixture.manager.transcript(&created.agent.id).unwrap();
    assert_eq!(kinds(&transcript), vec!["user", "notice", "assistant", "turn_ended"]);

    let log = fixture.log();
    assert!(log.contains("--permission-mode auto"), "{log}");
    assert!(log.contains("--permission-prompt-tool stdio"), "{log}");
    assert!(!log.contains("--resume"), "{log}");

    assert_eq!(fixture.manager.attention_count(), 1);
    fixture.manager.mark_seen(&created.agent.id).unwrap();
    assert_eq!(fixture.manager.attention_count(), 0);

    let notifications = fixture.host.notifications.lock().unwrap();
    assert_eq!(notifications.last().unwrap(), &("Fix the mail filter".to_string(), "Finished. Ready for review.".to_string()));
}

#[tokio::test]
async fn starts_claude_with_the_chosen_model_permission_mode_and_instructions() {
    let fixture = Fixture::new("options");
    fixture.manager.set_options(AgentOptions {
        model: Some("haiku".into()),
        permission_mode: "acceptEdits".into(),
        instructions: "Always run Pint before finishing.".into(),
    });
    let created = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap();
    fixture.wait_for(&created.agent.id, AgentStatus::Idle).await;

    let log = fixture.log();
    assert!(log.contains("--model haiku"), "{log}");
    assert!(log.contains("--permission-mode acceptEdits"), "{log}");
    assert!(!log.contains("--permission-mode auto"), "{log}");
    assert!(log.contains("Always run Pint before finishing."), "{log}");
}

#[tokio::test]
async fn leaves_the_model_to_claude_code_by_default() {
    let fixture = Fixture::new("default-options");
    let created = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap();
    fixture.wait_for(&created.agent.id, AgentStatus::Idle).await;
    assert!(!fixture.log().contains("--model"), "{}", fixture.log());
    assert!(!fixture.log().contains("own instructions"), "{}", fixture.log());
}

#[tokio::test]
async fn gives_agents_with_the_same_task_their_own_branch() {
    let fixture = Fixture::new("branches");
    let first = fixture.manager.create(&fixture.project.id, "Same task").unwrap();
    let second = fixture.manager.create(&fixture.project.id, "Same task").unwrap();

    assert_eq!(first.agent.branch, "vixen/same-task");
    assert_eq!(second.agent.branch, "vixen/same-task-2");
    assert_ne!(first.agent.worktree, second.agent.worktree);

    fixture.wait_for(&first.agent.id, AgentStatus::Idle).await;
    fixture.wait_for(&second.agent.id, AgentStatus::Idle).await;
}

#[tokio::test]
async fn sends_follow_ups_to_the_running_process() {
    let fixture = Fixture::new("follow-up");
    let id = fixture.manager.create(&fixture.project.id, "First task").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    fixture.manager.send(&id, "And one more thing").unwrap();
    fixture.wait_until(|| fixture.manager.transcript(&id).unwrap().len() == 7).await;

    let transcript = fixture.manager.transcript(&id).unwrap();
    assert_eq!(kinds(&transcript)[4..], ["user", "assistant", "turn_ended"]);
    assert_eq!(fixture.log().lines().filter(|line| line.contains("--verbose")).count(), 1, "no second process");
}

#[tokio::test]
async fn waits_for_permission_and_continues_after_allowing() {
    let fixture = Fixture::new("permission");
    let id = fixture.manager.create(&fixture.project.id, "please-ask before touching").unwrap().agent.id;

    let view = fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    assert_eq!(view.pending_permissions, 1);
    assert_eq!(fixture.manager.attention_count(), 1);
    assert!(fixture.host.notifications.lock().unwrap().iter().any(|(_, body)| body == "Allow Bash?"));
    assert!(fixture.manager.merge(&id, "Too early").await.unwrap_err().contains("still working"));

    fixture.manager.answer_permission(&id, "req-1", true).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(matches!(&transcript[3], Entry::Permission { decision: Some(true), .. }));
    assert!(matches!(&transcript[2], Entry::Tool { output: Some(output), .. } if output == "allowed"));
    assert!(fixture.manager.answer_permission(&id, "req-1", true).is_err(), "can't answer twice");
}

#[tokio::test]
async fn denying_a_permission_tells_the_agent() {
    let fixture = Fixture::new("deny");
    let id = fixture.manager.create(&fixture.project.id, "please-ask first").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;

    fixture.manager.answer_permission(&id, "req-1", false).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(matches!(&transcript[2], Entry::Tool { output: Some(output), .. } if output == "denied"));
}

#[tokio::test]
async fn stop_interrupts_the_turn_but_keeps_the_agent() {
    let fixture = Fixture::new("stop");
    let id = fixture.manager.create(&fixture.project.id, "Do something").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    fixture.manager.stop(&id).unwrap();
    fixture.wait_until(|| fixture.manager.transcript(&id).unwrap().len() == 5).await;

    assert!(matches!(fixture.manager.transcript(&id).unwrap()[4], Entry::TurnEnded { is_error: true, .. }));
    assert!(fixture.agent(&id).running);
    assert!(std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap().contains("\"interrupt\""));
}

#[tokio::test]
async fn shows_the_agents_changes_as_a_diff() {
    let fixture = Fixture::new("diff");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let files = fixture.manager.diff(&id).await.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "made.txt");
    assert_eq!(files[0].status, diff::FileStatus::Added);
}

#[tokio::test]
async fn merging_commits_lands_on_main_and_cleans_up() {
    let fixture = Fixture::new("merge");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;

    let summary = fixture.manager.merge(&id, "Add the made file").await.unwrap();

    assert_eq!(summary, "Merged into main. There's no remote to push to.");
    assert_eq!(std::fs::read_to_string(fixture.test.repo.join("made.txt")).unwrap(), "made\n");
    assert_eq!(git::run(&fixture.test.repo, &["log", "-1", "--format=%s"]).unwrap().trim(), "Add the made file");
    assert!(!view.agent.worktree.exists());
    assert!(fixture.manager.views().is_empty());
    assert!(!fixture.test.root.join("data/agents").join(format!("{id}.json")).exists());
    assert!(fixture.host.events.lock().unwrap().iter().any(|(event, payload)| event == "agent-removed" && payload["id"] == id));
}

#[tokio::test]
async fn merging_pushes_when_there_is_a_remote() {
    let fixture = Fixture::new("merge-push");
    let remote = fixture.test.root.join("remote.git");
    git::run(&fixture.test.root, &["init", "--quiet", "--bare", remote.to_str().unwrap()]).unwrap();
    git::run(&fixture.test.repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();

    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    assert_eq!(fixture.manager.merge(&id, "Pushed change").await.unwrap(), "Merged into main and pushed.");
    assert_eq!(git::run(&remote, &["log", "-1", "--format=%s", "main"]).unwrap().trim(), "Pushed change");
}

#[tokio::test]
async fn a_failed_merge_keeps_the_agent_and_explains_why() {
    let fixture = Fixture::new("merge-fail");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    git::run(&fixture.test.repo, &["checkout", "--quiet", "-b", "elsewhere"]).unwrap();

    let error = fixture.manager.merge(&id, "Won't land").await.unwrap_err();

    assert!(error.contains("'elsewhere'"), "{error}");
    assert_eq!(fixture.manager.views().len(), 1);
    assert!(matches!(fixture.manager.transcript(&id).unwrap().last(), Some(Entry::Notice { is_error: true, .. })));
}

#[tokio::test]
async fn discarding_removes_the_worktree_branch_and_agent() {
    let fixture = Fixture::new("discard");
    let id = fixture.manager.create(&fixture.project.id, "please-write a file").unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;

    fixture.manager.discard(&id).await.unwrap();

    assert!(!view.agent.worktree.exists());
    assert!(git::run(&fixture.test.repo, &["rev-parse", "--verify", "--quiet", &view.agent.branch]).is_err());
    assert!(!fixture.test.repo.join("made.txt").exists());
    assert!(fixture.manager.views().is_empty());
    assert!(fixture.manager.remove_project(&fixture.project.id).is_ok());
}

#[tokio::test]
async fn projects_with_agents_cannot_be_removed() {
    let fixture = Fixture::new("remove-project");
    let id = fixture.manager.create(&fixture.project.id, "Something").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    assert!(fixture.manager.remove_project(&fixture.project.id).is_err());
}

#[tokio::test]
async fn a_crashing_agent_is_marked_failed_with_its_error_output() {
    let fixture = Fixture::new("crash");
    let id = fixture.manager.create(&fixture.project.id, "please-crash now").unwrap().agent.id;

    let view = fixture.wait_for(&id, AgentStatus::Failed).await;

    let error = view.agent.error.unwrap();
    assert!(error.contains("exited unexpectedly"), "{error}");
    assert!(error.contains("something broke"), "{error}");
    assert!(!view.running);
}

#[tokio::test]
async fn resumes_the_conversation_after_vixen_restarts() {
    let fixture = Fixture::new("restart");
    let id = fixture.manager.create(&fixture.project.id, "First session").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.stop_all();

    let restarted = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    let views = restarted.views();
    assert_eq!(views.len(), 1);
    assert!(!views[0].running);
    assert_eq!(restarted.projects(), vec![fixture.project.clone()]);
    assert_eq!(restarted.transcript(&id).unwrap().len(), 4);

    restarted.send(&id, "Carry on").unwrap();
    for _ in 0..200 {
        if restarted.views()[0].agent.status == AgentStatus::Idle && restarted.transcript(&id).unwrap().len() == 7 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(fixture.log().contains("--resume sess-1"), "{}", fixture.log());
    assert_eq!(restarted.transcript(&id).unwrap().len(), 7);
    restarted.stop_all();
}

#[test]
fn agents_that_were_busy_when_vixen_quit_come_back_idle_or_failed() {
    let test = TestRepo::new("agents-reload");
    let data = test.root.join("data");
    std::fs::create_dir_all(data.join("agents")).unwrap();

    let saved = |id: &str, status: AgentStatus| {
        let now = Local::now();
        let mut transcript = Transcript::default();
        transcript.push(Entry::Permission {
            request_id: "r".into(),
            tool_name: "Bash".into(),
            summary: "ls".into(),
            input: json!({}),
            decision: None,
        });
        let saved = Saved {
            agent: Agent {
                id: id.into(),
                project_id: "p".into(),
                title: id.into(),
                branch: format!("vixen/{id}"),
                worktree: test.root.join(id),
                base_branch: "main".into(),
                base_commit: "abc".into(),
                session_id: Some("s".into()),
                status,
                error: None,
                cost_usd: 0.0,
                unseen: false,
                created_at: now,
                updated_at: now,
            },
            transcript,
        };
        std::fs::write(data.join("agents").join(format!("{id}.json")), serde_json::to_string(&saved).unwrap()).unwrap();
    };
    saved("working", AgentStatus::Working);
    saved("preparing", AgentStatus::Preparing);

    let manager = AgentManager::new(Arc::new(RecordingHost::default()), data, test.root.join("w"), || Launch { claude: PathBuf::from("/bin/false"), env: Vec::new() });
    let status = |id: &str| manager.views().into_iter().find(|view| view.agent.id == id).unwrap();

    assert_eq!(status("working").agent.status, AgentStatus::Idle);
    assert_eq!(status("working").pending_permissions, 0, "old permission cards can't be answered");
    assert!(matches!(manager.transcript("working").unwrap().last(), Some(Entry::Notice { .. })));
    assert_eq!(status("preparing").agent.status, AgentStatus::Failed);
}

/// Runs a real Claude Code agent end to end on Haiku; costs a cent or two.
/// `cargo test real_claude -- --ignored --nocapture`
///
/// With `VIXEN_E2E_DATA` (a Vixen data folder) and `VIXEN_E2E_PROJECT` (a git repo
/// with `greet.py`) set, the agent is left in place so the app can show it.
#[tokio::test]
#[ignore]
async fn real_claude_round_trip() {
    let mut env = shell_env::login_environment();
    env.push(("ANTHROPIC_MODEL".into(), "haiku".into()));
    let home = PathBuf::from(env.iter().find(|(key, _)| key == "HOME").expect("HOME").1.clone());
    let claude = shell_env::find_executable("claude", &env, &[home.join(".local/bin/claude")]).expect("claude is installed");

    let test = TestRepo::new("real-claude");
    let keep = std::env::var("VIXEN_E2E_DATA").ok().map(PathBuf::from);
    let repo = match std::env::var("VIXEN_E2E_PROJECT") {
        Ok(path) => PathBuf::from(path),
        Err(_) => {
            std::fs::write(test.repo.join("greet.py"), "def greet(name):\n    return \"Hello \" + name\n").unwrap();
            git::run(&test.repo, &["add", "."]).unwrap();
            git::run(&test.repo, &["commit", "--quiet", "-m", "Add greet"]).unwrap();
            test.repo.clone()
        }
    };
    let data = keep.clone().unwrap_or_else(|| test.root.join("data"));
    let worktrees = if keep.is_some() { home.join(".vixen/worktrees") } else { test.root.join("worktrees") };

    let host = Arc::new(RecordingHost::default());
    let manager = AgentManager::new(host.clone(), data, worktrees, move || Launch { claude, env });
    let project = manager.add_project(&repo).unwrap();

    let prompt = "Add a function shout(name) to greet.py that returns the greeting from greet() in upper case. \
                  Then check it with: python3 -c 'import greet; print(greet.shout(\"vixen\"))'. Reply in one short sentence.";
    let id = manager.create(&project.id, prompt).unwrap().agent.id;

    let wait_for_turns = |turns: usize| {
        let manager = manager.clone();
        let id = id.clone();
        async move {
            for _ in 0..1200 {
                let entries = manager.transcript(&id).unwrap();
                // Auto mode still asks about some things; this test says yes.
                for entry in &entries {
                    if let Entry::Permission { request_id, decision: None, .. } = entry {
                        manager.answer_permission(&id, request_id, true).unwrap();
                    }
                }
                let ended = entries.iter().filter(|entry| matches!(entry, Entry::TurnEnded { .. })).count();
                let status = manager.views().into_iter().find(|view| view.agent.id == id).unwrap().agent.status;
                if ended >= turns && status == AgentStatus::Idle {
                    return entries;
                }
                assert_ne!(status, AgentStatus::Failed, "{entries:#?}");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            panic!("the agent didn't finish in time: {:#?}", manager.transcript(&id));
        }
    };

    let entries = wait_for_turns(1).await;
    for entry in &entries {
        println!("{entry:?}");
    }
    assert!(entries.iter().any(|entry| matches!(entry, Entry::Tool { .. })), "the agent used tools");
    assert!(
        entries.iter().any(|entry| matches!(entry, Entry::Tool { name, summary, .. } if name == "Edit" && summary == "greet.py")),
        "tool summaries use paths relative to the worktree"
    );
    assert!(entries.iter().any(|entry| matches!(entry, Entry::Assistant { .. })), "the agent replied");
    assert!(matches!(entries.last(), Some(Entry::TurnEnded { is_error: false, .. })));

    let files = manager.diff(&id).await.unwrap();
    assert!(files.iter().any(|file| file.path == "greet.py" && file.additions > 0), "{files:#?}");

    manager.send(&id, "Which file did you change? Answer with just the file name.").unwrap();
    let entries = wait_for_turns(2).await;
    let last_reply = entries.iter().rev().find_map(|entry| match entry {
        Entry::Assistant { text } => Some(text.clone()),
        _ => None,
    });
    assert!(last_reply.unwrap_or_default().contains("greet.py"));

    if keep.is_some() {
        manager.stop_all();
        return;
    }
    manager.merge(&id, "Add shout()").await.unwrap();
    assert!(std::fs::read_to_string(repo.join("greet.py")).unwrap().contains("def shout"));
    assert!(manager.views().is_empty());
}

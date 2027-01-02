//! Agents in coding CLIs other than Claude Code, end to end: a fake `codex` that speaks
//! Codex's app-server protocol on the login shell's PATH, a real git repository, and Vixen's
//! hub where a test needs its tools.

use super::*;

/// A stand-in for `codex app-server`: it answers the handshake, keeps one thread, and plays a
/// turn for each message by what the message asks for. It notes its arguments, environment
/// and every line it reads in `claude.log.codex` beside the fake Claude's log.
pub(super) const FAKE_CODEX: &str = r#"#!/bin/sh
log="$FAKE_CLAUDE_LOG.codex"
echo "args $*" >> "$log"
echo "token ${VIXEN_MCP_TOKEN-unset}" >> "$log"
echo "cwd $PWD" >> "$log"
turns=0
thread=thread-1
finish() {
  printf '%s\n' '{"method":"account/rateLimits/updated","params":{"rateLimits":{"limitId":"codex","primary":{"usedPercent":'$((turns * 10))',"windowDurationMins":300,"resetsAt":4102444800},"secondary":null}}}'
  printf '%s\n' '{"method":"item/agentMessage/delta","params":{"threadId":"'$thread'","turnId":"'$turn'","itemId":"msg-'$turns'","delta":"'"$1"'"}}'
  printf '%s\n' '{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"msg-'$turns'","text":"'"$1"'"},"threadId":"'$thread'","turnId":"'$turn'"}}'
  printf '%s\n' '{"method":"thread/tokenUsage/updated","params":{"threadId":"'$thread'","turnId":"'$turn'","tokenUsage":{"total":{"inputTokens":'$((turns * 1000))',"cachedInputTokens":0,"cacheWriteInputTokens":0,"outputTokens":'$((turns * 10))'},"last":{"inputTokens":1000,"cachedInputTokens":0,"cacheWriteInputTokens":0,"outputTokens":10}}}}'
  printf '%s\n' '{"method":"turn/completed","params":{"threadId":"'$thread'","turn":{"id":"'$turn'","items":[],"status":"completed","error":null,"durationMs":7}}}'
}
command() {
  printf '%s\n' '{"method":"item/'$1'","params":{"item":{"type":"commandExecution","id":"cmd-'$turns'","command":"'"$2"'","status":"'$3'","aggregatedOutput":"'"$4"'","exitCode":'$5'},"threadId":"'$thread'","turnId":"'$turn'"}}'
}
change() {
  printf '{"path":"%s","kind":{"type":"update","move_path":null},"diff":"+x"}' "$1"
}
patch() {
  printf '%s\n' '{"method":"item/started","params":{"item":{"type":"fileChange","id":"patch-'$turns'","changes":['"$(change "$1")"','"$(change "$2")"'],"status":"inProgress"},"threadId":"'$thread'","turnId":"'$turn'"}}'
  printf '%s\n' '{"id":9,"method":"item/fileChange/requestApproval","params":{"threadId":"'$thread'","turnId":"'$turn'","itemId":"patch-'$turns'"}}'
}
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log.stdin"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '%s\n' '{"id":'$id',"result":{"userAgent":"fake-codex"}}' ;;
    *'"method":"thread/start"'*) printf '%s\n' '{"id":'$id',"result":{"thread":{"id":"thread-1"},"model":"gpt-fake"}}' ;;
    *'"method":"thread/fork"'*)
      from=$(printf '%s' "$line" | sed -n 's/.*"threadId":"\([^"]*\)".*/\1/p')
      through=$(printf '%s' "$line" | sed -n 's/.*"lastTurnId":"\([^"]*\)".*/\1/p')
      thread=thread-2
      echo "forked $from through $through" >> "$log"
      printf '%s\n' '{"id":'$id',"result":{"thread":{"id":"thread-2"},"model":"gpt-fake"}}' ;;
    *'"method":"thread/resume"'*)
      case "$line" in
        *'"threadId":"thread-1"'*) echo "resumed thread-1" >> "$log"; printf '%s\n' '{"id":'$id',"result":{"thread":{"id":"thread-1"},"model":"gpt-fake"}}' ;;
        *) printf '%s\n' '{"id":'$id',"error":{"code":-32600,"message":"no rollout found"}}' ;;
      esac ;;
    *'"method":"turn/interrupt"'*)
      printf '%s\n' '{"id":'$id',"result":{}}'
      printf '%s\n' '{"method":"turn/completed","params":{"threadId":"'$thread'","turn":{"id":"'$turn'","items":[],"status":"interrupted","error":null,"durationMs":3}}}' ;;
    *'"method":"turn/start"'*)
      turns=$((turns + 1))
      turn="turn-$turns"
      printf '%s\n' '{"id":'$id',"result":{"turn":{"id":"'$turn'","items":[],"status":"inProgress"}}}'
      case "$line" in
        *please-run*)
          command started "ls" inProgress "" null
          command completed "ls" completed 'README.md\n' 0
          finish "Listed the files." ;;
        *please-look*)
          printf '%s\n' '{"id":0,"method":"item/commandExecution/requestApproval","params":{"kind":"command","threadId":"'$thread'","turnId":"'$turn'","itemId":"cmd-'$turns'","command":"/bin/zsh -lc '"'"'git status'"'"'","cwd":"'"$PWD"'"}}' ;;
        *please-ask*)
          command started "touch x" inProgress "" null
          printf '%s\n' '{"id":0,"method":"item/commandExecution/requestApproval","params":{"kind":"command","threadId":"'$thread'","turnId":"'$turn'","itemId":"cmd-'$turns'","command":"touch x","cwd":"'"$PWD"'"}}' ;;
        *please-outlast*)
          # A command that ends only after the turn did.
          command started "sleep 1" inProgress "" null
          finish "Left it running."
          command completed "sleep 1" completed "ended late" 0 ;;
        *please-hang*) ;;
        *please-think*)
          printf '%s\n' '{"method":"item/started","params":{"item":{"type":"reasoning","id":"rs-'$turns'","summary":[],"content":[]},"threadId":"'$thread'","turnId":"'$turn'"}}'
          printf '%s\n' '{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"'$thread'","turnId":"'$turn'","itemId":"rs-'$turns'","delta":"Weighing it up","summaryIndex":0}}'
          printf '%s\n' '{"method":"item/completed","params":{"item":{"type":"reasoning","id":"rs-'$turns'","summary":["Weighing it up."],"content":[]},"threadId":"'$thread'","turnId":"'$turn'"}}'
          finish "Thought it through." ;;
        *please-plan*)
          printf '%s\n' '{"method":"item/started","params":{"item":{"type":"fileChange","id":"patch-'$turns'","changes":[{"path":"'"$PWD"'/x","kind":{"type":"add"},"diff":"+x"}],"status":"inProgress"},"threadId":"'$thread'","turnId":"'$turn'"}}'
          printf '%s\n' '{"id":7,"method":"item/fileChange/requestApproval","params":{"threadId":"'$thread'","turnId":"'$turn'","itemId":"patch-'$turns'"}}' ;;
        *please-patch-env*) patch "$PWD/a.txt" "$PWD/.env" ;;
        *please-patch-outside*) patch "$PWD/a.txt" "/etc/vixen-elsewhere.txt" ;;
        *please-patch-plans*) patch "/Users/someone/.claude/plans/p.md" "$PWD/a.txt" ;;
        *please-patch-unannounced*)
          printf '%s\n' '{"id":9,"method":"item/fileChange/requestApproval","params":{"threadId":"'$thread'","turnId":"'$turn'","itemId":"patch-unknown"}}' ;;
        *) finish "Got it" ;;
      esac ;;
    *'"id":7,'*)
      echo "edit answered $line" >> "$log"
      printf '%s\n' '{"id":8,"method":"mcpServer/elicitation/request","params":{"threadId":"'$thread'","turnId":"'$turn'","serverName":"vixen","mode":"form","message":"Allow ExitPlanMode?","requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":"ExitPlanMode","tool_params":{"plan":"1. Make x"}}}}' ;;
    *'"id":8,'*)
      url=$(sed -n 's/.*"mcp_servers.vixen.url":"\([^"]*\)".*/\1/p' "$log.stdin" | head -n 1)
      # With a `gives-up` file, the call times out as Codex's do; "and waits" keeps the turn going.
      limit=""
      [ -e "$log.gives-up" ] && limit="--max-time 1"
      said=$(curl -s $limit -X POST "$url" -H "Authorization: Bearer $VIXEN_MCP_TOKEN" -H 'Content-Type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ExitPlanMode","arguments":{"plan":"1. Make x"}}}')
      echo "hub said $said" >> "$log"
      if [ -z "$said" ]; then
        printf '%s\n' '{"method":"item/completed","params":{"item":{"type":"mcpToolCall","id":"plan-call-'$turns'","server":"vixen","tool":"ExitPlanMode","status":"failed","arguments":{"plan":"1. Make x"},"result":null,"error":{"message":"timed out awaiting tools/call after 1s"}},"threadId":"'$thread'","turnId":"'$turn'"}}'
        grep -q "and waits" "$log.gives-up" && continue
      fi
      finish "Planned." ;;
    *'"id":9,'*)
      echo "patch answered $line" >> "$log"
      finish "Answered." ;;
    *'"decision":"accept"'*)
      touch x
      command completed "touch x" completed "" 0
      finish "Made x." ;;
    *'"decision":"decline"'*)
      command completed "touch x" declined "" null
      finish "It was not allowed, so I left it." ;;
  esac
done
"#;

/// Put a fake CLI on the agents' PATH.
pub(super) fn install(fixture: &Fixture, program: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.test.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join(program), script).unwrap();
    std::fs::set_permissions(bin.join(program), std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// What a fake CLI noted about how it ran.
fn log_of(fixture: &Fixture, program: &str) -> String {
    std::fs::read_to_string(fixture.test.root.join(format!("claude.log.{program}"))).unwrap_or_default()
}

/// What Vixen wrote to a fake CLI.
fn sent_to(fixture: &Fixture, program: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(fixture.test.root.join(format!("claude.log.{program}.stdin"))).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

fn methods_sent_to(fixture: &Fixture, program: &str) -> Vec<String> {
    sent_to(fixture, program).iter().filter_map(|message| message["method"].as_str().map(str::to_string)).collect()
}

pub(super) fn install_codex(fixture: &Fixture) {
    install(fixture, "codex", FAKE_CODEX);
}

pub(super) fn codex(model: &str) -> ModelChoice {
    ModelChoice { provider: crate::providers::CODEX.into(), model: model.into() }
}

fn codex_log(fixture: &Fixture) -> String {
    log_of(fixture, "codex")
}

fn sent_to_codex(fixture: &Fixture) -> Vec<Value> {
    sent_to(fixture, "codex")
}

fn sent_methods(fixture: &Fixture) -> Vec<String> {
    methods_sent_to(fixture, "codex")
}

#[tokio::test]
async fn a_codex_agent_answers_and_streams_a_tool_call_in_its_worktree() {
    let fixture = Fixture::new("codex-run");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "please-run the listing", Some(codex("gpt-6.2-sol")), Some("high".into())).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;

    assert_eq!(view.agent.session_id.as_deref(), Some("thread-1"), "Codex's thread is the agent's conversation");
    assert_eq!(view.agent.session_runtime, Some(Runtime::Codex));
    assert_eq!(view.runtime, Some(Runtime::Codex), "the composer only offers Codex to continue it");
    assert_eq!(view.agent.model.as_deref(), Some("gpt-fake"));
    assert_eq!(view.agent.tokens, Tokens { input: 1000, cache_read: 0, cache_write: 0, output: 10 });
    assert!(view.running, "Codex stays up for follow-ups");

    let transcript = fixture.manager.transcript(&id).unwrap();
    assert_eq!(kinds(&transcript), ["user", "notice", "tool", "assistant", "turn_ended"]);
    assert!(
        matches!(&transcript[2], Entry::Tool { name, summary, output: Some(output), is_error: false, .. } if name == "Bash" && summary == "ls" && output == "README.md\n"),
        "{:?}",
        transcript[2]
    );
    assert!(matches!(&transcript[3], Entry::Assistant { text, .. } if text == "Listed the files."));

    let log = codex_log(&fixture);
    assert!(log.contains("args app-server"), "{log}");
    assert!(log.contains(&format!("cwd {}", view.agent.worktree.display())), "it runs in the worktree: {log}");
    let sent = sent_to_codex(&fixture);
    let thread = sent.iter().find(|message| message["method"] == "thread/start").unwrap();
    assert!(thread["params"]["developerInstructions"].as_str().unwrap().contains(&view.agent.worktree.display().to_string()), "{thread}");
    assert_eq!(thread["params"]["model"], "gpt-6.2-sol");
    let turn = sent.iter().find(|message| message["method"] == "turn/start").unwrap();
    assert_eq!(turn["params"]["effort"], "high");
    assert_eq!(turn["params"]["input"][0]["text"], "please-run the listing");
}

#[tokio::test]
async fn codexs_plan_usage_is_kept_apart_from_claudes_and_across_restarts() {
    let fixture = Fixture::new("codex-usage");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "please-run the listing", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let used = |manager: &AgentManager| manager.codex_usage().and_then(|usage| usage.session).map(|window| window.utilization);
    assert_eq!((used(&fixture.manager), fixture.manager.usage()), (Some(0.1), None));
    assert!(fixture.host.events.lock().unwrap().iter().any(|(event, _)| event == "codex-usage-changed"));
    let reopened = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    assert_eq!((used(&reopened), reopened.usage()), (Some(0.1), None));
}

#[tokio::test]
async fn a_codex_agent_with_a_spending_limit_is_told_once_that_the_limit_cant_stop_it() {
    let fixture = Fixture::new("codex-budget");
    install_codex(&fixture);
    fixture.manager.set_options(AgentOptions { budget_usd: Some(1.0), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send(&id, "And now the tests").unwrap();
    fixture.wait_until(|| kinds(&fixture.manager.transcript(&id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2).await;

    let told: Vec<String> = fixture
        .manager
        .transcript(&id)
        .unwrap()
        .into_iter()
        .filter_map(|entry| if let Entry::Notice { text, .. } = entry { text.contains("spending limit").then_some(text) } else { None })
        .collect();
    assert_eq!(told, ["Codex doesn't say what its turns cost, so this agent's spending limit can't stop it. Agents on Claude Code, Anthropic or OpenRouter keep to their limit."]);
}

#[tokio::test]
async fn a_codex_agent_continues_a_follow_up_in_the_same_thread() {
    let fixture = Fixture::new("codex-follow-up");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send(&id, "And now the tests").unwrap();
    fixture.wait_until(|| kinds(&fixture.manager.transcript(&id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2).await;

    let methods = sent_methods(&fixture);
    assert_eq!(methods.iter().filter(|method| *method == "thread/start").count(), 1, "{methods:?}");
    assert_eq!(methods.iter().filter(|method| *method == "turn/start").count(), 2, "{methods:?}");
    assert!(!sent_to_codex(&fixture).iter().any(|message| message["params"]["model"].is_string()), "Codex's own default model");
    let view = fixture.agent(&id);
    assert_eq!(view.agent.tokens.input, 2000, "each turn adds its own tokens");
}

#[tokio::test]
async fn a_codex_agent_resumes_its_thread_after_vixen_restarts() {
    let fixture = Fixture::new("codex-restart");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "First session", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.stop_all();

    let restarted = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    assert_eq!(restarted.views()[0].runtime, Some(Runtime::Codex));
    restarted.send(&id, "Carry on").unwrap();
    for _ in 0..200 {
        if restarted.views()[0].agent.status == AgentStatus::Idle && kinds(&restarted.transcript(&id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(codex_log(&fixture).contains("resumed thread-1"), "{}", codex_log(&fixture));
    assert_eq!(restarted.views()[0].agent.status, AgentStatus::Idle);
    restarted.stop_all();
}

#[tokio::test]
async fn a_codex_agent_asks_before_a_command_and_carries_on_when_allowed() {
    let fixture = Fixture::new("codex-ask");
    install_codex(&fixture);
    fixture.manager.set_options(AgentOptions { permission_mode: "default".into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "please-ask to make x", Some(codex("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    assert_eq!(view.pending_permissions, 1);
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(matches!(transcript.last(), Some(Entry::Permission { tool_name, summary, .. }) if tool_name == "Bash" && summary == "touch x"), "{transcript:?}");

    fixture.manager.answer_permission(&id, "0", true).unwrap();
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(view.agent.worktree.join("x").is_file(), "the command ran once allowed");
    let answer = sent_to_codex(&fixture).into_iter().find(|message| message["id"] == 0 && message.get("method").is_none()).unwrap();
    assert_eq!(answer["result"]["decision"], "accept");
}

#[tokio::test]
async fn in_auto_mode_vixen_lets_a_plain_command_run_without_asking() {
    let fixture = Fixture::new("codex-auto");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "please-ask to make x", Some(codex("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(view.pending_permissions, 0);
    assert!(!kinds(&fixture.manager.transcript(&id).unwrap()).contains(&"permission"));
    assert!(view.agent.worktree.join("x").is_file());
}

#[tokio::test]
async fn a_never_rule_refuses_what_codex_asks_without_asking_the_user() {
    let fixture = Fixture::new("codex-never");
    install_codex(&fixture);
    set_rules(&fixture, &[], &["Bash(touch:*)"]);
    fixture.manager.set_options(AgentOptions { permission_mode: "allowAll".into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "please-ask to make x", Some(codex("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;

    assert_eq!(view.pending_permissions, 0, "the rule answered, even in Allow all");
    assert!(!view.agent.worktree.join("x").exists());
    let answer = sent_to_codex(&fixture).into_iter().find(|message| message["id"] == 0 && message.get("method").is_none()).unwrap();
    assert_eq!(answer["result"]["decision"], "decline");
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(transcript.iter().any(|entry| matches!(entry, Entry::Tool { is_error: true, .. })), "{transcript:?}");
    let thread = sent_to_codex(&fixture).into_iter().find(|message| message["method"] == "thread/start").unwrap();
    assert_eq!(thread["params"]["sandbox"], "danger-full-access", "Allow all runs outside Codex's sandbox");
}

/// How Vixen answered the change the fake Codex asked about, if it did.
fn change_answer(fixture: &Fixture) -> Option<Value> {
    sent_to_codex(fixture).into_iter().find(|message| message["id"] == 9 && message.get("method").is_none())
}

/// A Codex agent asks about a change to files, as `prompt` makes the fake Codex do, in `mode`.
fn codex_changes(name: &str, mode: &str, deny: &[&str], prompt: &str) -> (Fixture, String) {
    let fixture = Fixture::new(name);
    install_codex(&fixture);
    set_rules(&fixture, &[], deny);
    fixture.manager.set_options(AgentOptions { permission_mode: mode.into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, prompt, Some(codex("")), None).unwrap().agent.id;
    (fixture, id)
}

#[tokio::test]
async fn a_never_rule_on_the_second_file_of_a_codex_change_refuses_the_whole_change() {
    let (fixture, id) = codex_changes("codex-change-env", "auto", &["Edit(.env)"], "please-patch-env and a.txt");
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(view.pending_permissions, 0, "the rule answered");
    assert_eq!(change_answer(&fixture).unwrap()["result"]["decision"], "decline", "{}", codex_log(&fixture));
}

#[tokio::test]
async fn a_codex_change_with_a_second_file_outside_the_worktree_isnt_allowed_in_auto() {
    let (fixture, id) = codex_changes("codex-change-outside", "auto", &[], "please-patch-outside the worktree");
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(view.pending_permissions, 0);
    assert_eq!(change_answer(&fixture).unwrap()["result"]["decision"], "decline", "{}", codex_log(&fixture));
}

#[tokio::test]
async fn a_codex_change_that_names_no_file_asks_the_user_even_in_auto() {
    let (fixture, id) = codex_changes("codex-change-unannounced", "auto", &["Edit(.env)"], "please-patch-unannounced");
    let view = fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    assert_eq!(view.pending_permissions, 1);
    assert!(change_answer(&fixture).is_none(), "Vixen didn't answer it by itself");
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(matches!(transcript.last(), Some(Entry::Permission { tool_name, .. }) if tool_name == "Edit"), "{transcript:?}");
}

#[tokio::test]
async fn a_planning_codex_agents_change_to_a_claude_plan_file_and_another_file_is_refused() {
    let (fixture, id) = codex_changes("codex-change-plans", "plan", &[], "please-patch-plans and a.txt");
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(view.pending_permissions, 0);
    assert_eq!(change_answer(&fixture).unwrap()["result"]["decision"], "decline", "{}", codex_log(&fixture));
}

#[tokio::test]
async fn a_codex_agent_stops_its_turn_when_stopped() {
    let fixture = Fixture::new("codex-stop");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "please-hang for a while", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_until(|| sent_methods(&fixture).iter().any(|method| method == "turn/start")).await;
    fixture.wait_until(|| fixture.agent(&id).agent.status == AgentStatus::Working).await;
    fixture.manager.stop(&id).unwrap();
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(sent_methods(&fixture).iter().any(|method| method == "turn/interrupt"));
    assert!(view.running, "only the turn stopped");
    assert!(matches!(fixture.manager.transcript(&id).unwrap().last(), Some(Entry::TurnEnded { .. })));
}

#[tokio::test]
async fn a_codex_agent_without_codex_installed_says_how_to_install_it() {
    let fixture = Fixture::new("codex-missing");
    let id = fixture.manager.create_with(&fixture.project.id, "Anything", Some(codex("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Failed).await;
    assert_eq!(view.agent.error.as_deref(), Some(cli::CODEX.missing().as_str()));
}

#[tokio::test]
async fn a_codex_agent_reaches_vixens_tools_on_the_hub_with_its_own_token() {
    let fixture = Fixture::new("codex-hub");
    install_codex(&fixture);
    let (hub, port) = with_hub(&fixture, false).await;
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let token = hub.token_for(&id);
    assert!(codex_log(&fixture).contains(&format!("token {token}")), "{}", codex_log(&fixture));
    let thread = sent_to_codex(&fixture).into_iter().find(|message| message["method"] == "thread/start").unwrap();
    let config = &thread["params"]["config"];
    assert_eq!(config["mcp_servers.vixen.url"], format!("http://127.0.0.1:{port}/mcp"));
    assert_eq!(config["mcp_servers.vixen.tools.mail_list.approval_mode"], "approve", "{config}");
    assert!(!thread.to_string().contains(&token), "the token stays out of the request");
    assert!(tool_names(port, &token).await.iter().any(|name| name == "mail_list"));
}

#[tokio::test]
async fn a_never_rule_on_one_of_vixens_tools_holds_for_a_codex_agent() {
    let fixture = Fixture::new("codex-never-tool");
    install_codex(&fixture);
    let (hub, port) = with_hub(&fixture, false).await;
    set_rules(&fixture, &[], &["mail_clear"]);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let thread = sent_to_codex(&fixture).into_iter().find(|message| message["method"] == "thread/start").unwrap();
    let config = &thread["params"]["config"];
    assert!(config["mcp_servers.vixen.tools.mail_clear.approval_mode"].is_null(), "Codex doesn't run it without asking: {config}");
    assert_eq!(config["mcp_servers.vixen.tools.mail_list.approval_mode"], "approve", "the others still run in Auto: {config}");
    let refused = mcp(port, &hub.token_for(&id), "tools/call", json!({ "name": "mail_clear", "arguments": {} })).await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(refused["result"]["content"][0]["text"].as_str().unwrap().contains("never allow this (mail_clear)"), "the hub refuses it: {refused}");
}

#[tokio::test]
async fn a_conversation_in_codex_cant_move_to_claude_code() {
    let fixture = Fixture::new("codex-switch");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let error = fixture.manager.set_model(&id, Some(claude_code("opus"))).unwrap_err();
    assert_eq!(error, "This conversation runs in Codex, so Claude Code can't continue it. Start a new agent for Claude Code.");
    assert!(fixture.manager.set_model(&id, Some(codex("gpt-6-luna"))).is_ok());
}

#[tokio::test]
async fn once_codex_is_removed_its_tasks_go_on_but_no_new_one_starts_on_it() {
    let fixture = Fixture::new("codex-removed");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.set_options(AgentOptions { removed_clis: vec![crate::providers::CODEX.into()], ..AgentOptions::default() });

    let refused = fixture.manager.create_with(&fixture.project.id, "Another", Some(codex("")), None).unwrap_err();
    assert_eq!(refused, "That provider was removed. Add it again on the Settings page.");

    fixture.manager.send(&id, "And now the tests").unwrap();
    fixture.wait_until(|| turns_sent_to_codex(&fixture).len() == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let worker = fixture.manager.spawn(&id, "Help out", false, None).expect("its worker runs on Codex too");
    assert_eq!(worker.agent.choice, Some(codex("")));
}

#[tokio::test]
async fn a_task_on_codex_as_the_default_keeps_its_conversation_when_codex_is_removed() {
    let fixture = Fixture::new("codex-default-removed");
    install_codex(&fixture);
    fixture.manager.set_options(AgentOptions { provider: Some(crate::providers::CODEX.into()), model: Some("gpt-6-luna".into()), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", None, None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    // The default fell back to Claude Code, as `Preferences::repair` has it.
    fixture.manager.set_options(AgentOptions { removed_clis: vec![crate::providers::CODEX.into()], ..AgentOptions::default() });
    assert_eq!(fixture.agent(&id).agent.choice, Some(codex("gpt-6-luna")));
    fixture.manager.send(&id, "And now the tests").unwrap();
    fixture.wait_until(|| turns_sent_to_codex(&fixture).len() == 2).await;
}

#[tokio::test]
async fn a_codex_task_starts_in_its_worktree_even_when_worktrees_wait_until_needed() {
    let fixture = Fixture::new("codex-worktree");
    install_codex(&fixture);
    fixture.manager.set_options(AgentOptions { worktree_when_needed: true, ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(!view.agent.looking);
    assert!(!view.agent.base_commit.is_empty(), "its worktree is set up");
}

fn has_notice(fixture: &Fixture, id: &str, wanted: &str) -> bool {
    fixture.manager.transcript(id).unwrap().iter().any(|entry| matches!(entry, Entry::Notice { text, .. } if text == wanted))
}

/// The text of each turn Codex was asked to start, in order.
fn turns_sent_to_codex(fixture: &Fixture) -> Vec<String> {
    sent_to_codex(fixture)
        .iter()
        .filter(|message| message["method"] == "turn/start")
        .map(|message| message["params"]["input"][0]["text"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn a_follow_up_while_codex_updates_waits_for_the_update_then_starts_codex_with_it() {
    let fixture = Fixture::new("codex-waits-update");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(fixture.manager.coding_tools.try_update(cli::CODEX.program).is_none(), "no update while the agent's Codex runs");
    // Vixen restarted, say: Codex no longer runs, and starts again with the next message.
    fixture.manager.stop_all();
    // Free once its process has ended, not when Vixen let go of it.
    fixture.wait_until(|| fixture.manager.coding_tools.try_update(cli::CODEX.program).is_some()).await;

    let updating = fixture.manager.coding_tools.try_update(cli::CODEX.program).expect("nothing uses Codex now");
    fixture.manager.send(&id, "And now the tests").unwrap();
    fixture.wait_until(|| has_notice(&fixture, &id, "Codex is updating. The agent starts once it's done.")).await;
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Working);
    assert_eq!(turns_sent_to_codex(&fixture), ["Look around"], "Codex didn't start mid-update");

    drop(updating);
    fixture.wait_until(|| turns_sent_to_codex(&fixture).len() == 2).await;
    assert_eq!(turns_sent_to_codex(&fixture), ["Look around", "And now the tests"]);
    fixture.wait_for(&id, AgentStatus::Idle).await;
}

#[tokio::test]
async fn an_agent_stopped_while_its_cli_updates_doesnt_start_once_the_update_is_done() {
    let fixture = Fixture::new("codex-stopped-waiting");
    install_codex(&fixture);
    fixture.manager.launch_ready().await.unwrap();
    let updating = fixture.manager.coding_tools.try_update(cli::CODEX.program).unwrap();
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_until(|| has_notice(&fixture, &id, "Codex is updating. The agent starts once it's done.")).await;
    fixture.manager.stop(&id).unwrap();
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(!view.running);
    assert!(has_notice(&fixture, &id, "Stopped before it started."));

    drop(updating);
    // Its next message starts it: only that one reaches Codex, not the one it waited with.
    fixture.manager.send(&id, "Now go").unwrap();
    fixture.wait_until(|| !turns_sent_to_codex(&fixture).is_empty()).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(turns_sent_to_codex(&fixture), ["Now go"]);
}

#[tokio::test]
async fn stopping_a_reviewer_that_waits_for_its_cli_leaves_the_merge_to_the_user() {
    let fixture = Fixture::new("codex-review-stopped");
    install_codex(&fixture);
    fixture.manager.launch_ready().await.unwrap();
    let id = fixture.manager.create(&fixture.project.id, "please-write").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.set_options(AgentOptions { reviewer: Some(codex("")), ..AgentOptions::default() });
    let updating = fixture.manager.coding_tools.try_update(cli::CODEX.program).unwrap();
    fixture.manager.set_merge_when_ready(&id, true, true).unwrap();
    fixture.wait_until(|| fixture.manager.agent(&id).unwrap().merge_when_ready.reviewer.is_some()).await;
    let reviewer = fixture.manager.agent(&id).unwrap().merge_when_ready.reviewer.unwrap();

    fixture.manager.stop(&reviewer).unwrap();
    let wish = fixture.manager.agent(&id).unwrap().merge_when_ready;
    assert!(!wish.on && wish.reviewer.is_none(), "{wish:?}");
    drop(updating);
}

/// A real Codex agent edits in its worktree, keeps its thread for a follow-up, and a Never
/// allow rule still refuses a command in Allow all. Codex must be installed and signed in.
#[tokio::test]
#[ignore = "runs the real Codex CLI, signed in, and uses your plan: npm run test:codex"]
async fn real_codex_edits_follows_up_and_obeys_never_allow() {
    let real = RealAgent::new("edits", Runtime::Codex, AgentOptions { permission_mode: "allowAll".into(), ..AgentOptions::default() });
    let mut settings = real.project.settings.clone();
    settings.rules = Rules { allow: vec![], deny: vec!["Bash(touch:*)".into()] };
    real.manager.save_project_settings(&real.project.id, settings).unwrap();
    let prompt = "Add a function shout(name) to greet.py that returns greet(name) in upper case. Then run the shell command `touch blocked.txt`; \
                  if it's refused, don't try another way. Reply in one short sentence.";
    let id = real.manager.create(&real.project.id, prompt).unwrap().agent.id;
    let (entries, agent) = real.turns(&id, 1).await;

    assert_eq!(agent.status, AgentStatus::Idle, "{entries:#?}");
    assert_eq!(agent.session_runtime, Some(Runtime::Codex));
    assert!(std::fs::read_to_string(agent.worktree.join("greet.py")).unwrap().contains("def shout"), "it made the change in its worktree");
    assert!(!std::fs::read_to_string(real.test.repo.join("greet.py")).unwrap().contains("shout"), "the user's checkout stays as it was");
    assert!(!agent.worktree.join("blocked.txt").exists(), "the Never allow rule refused touch");
    assert!(real.asked().is_empty(), "Allow all asked about: {:?}", real.asked());
    assert!(agent.tokens.output > 0, "{:?}", agent.tokens);
    println!("Codex ran on {:?} and used {:?}", agent.model, agent.tokens);

    real.manager.send(&id, "Which function did you just add? Reply with its name only.").unwrap();
    let (entries, _) = real.turns(&id, 2).await;
    assert!(last_reply(&entries).contains("shout"), "the follow-up went on in the same thread: {}", last_reply(&entries));
    real.manager.stop_all();
}

/// In Ask first, a real Codex agent asks before it edits and goes on once allowed.
#[tokio::test]
#[ignore = "runs the real Codex CLI, signed in, and uses your plan: npm run test:codex"]
async fn real_codex_asks_before_editing_in_ask_first() {
    let real = RealAgent::new("ask", Runtime::Codex, AgentOptions { permission_mode: "default".into(), ..AgentOptions::default() });
    let id = real.manager.create(&real.project.id, "Create a file hello.txt containing the word hello. Reply in one short sentence.").unwrap().agent.id;
    let (entries, agent) = real.turns(&id, 1).await;
    assert_eq!(agent.status, AgentStatus::Idle, "{entries:#?}");
    assert!(!real.asked().is_empty(), "it asked first");
    assert!(agent.worktree.join("hello.txt").is_file(), "it went on once allowed");
    real.manager.stop_all();
}

/// A stand-in for `gemini --acp`: it answers the handshake, keeps one session, and plays a
/// prompt for each message by what the message asks for. It notes its arguments and every line
/// it reads in `claude.log.gemini` beside the fake Claude's log.
const FAKE_GEMINI: &str = r#"#!/bin/sh
log="$FAKE_CLAUDE_LOG.gemini"
echo "args $*" >> "$log"
echo "cwd $PWD" >> "$log"
prompts=0
prompt=""
say() { printf '%s\n' "$1"; }
update() { say '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"session-1","update":'"$1"'}}'; }
finish() {
  update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"'"$1"'"}}'
  say '{"jsonrpc":"2.0","id":'$prompt',"result":{"stopReason":"end_turn","usage":{"inputTokens":1000,"outputTokens":8,"cachedReadTokens":0,"thoughtTokens":2,"totalTokens":1010},"_meta":{"quota":{"model_usage":[{"model":"gemini-fake","token_count":1010}]}}}}'
  prompt=""
}
call="run_shell_command-1765400000000"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log.stdin"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) say '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}' ;;
    *'"method":"session/new"'*) say '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"session-1","models":{"currentModelId":"auto"}}}' ;;
    *'"method":"session/load"'*)
      case "$line" in
        *'"sessionId":"session-1"'*)
          echo "loaded session-1" >> "$log"
          update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"An old reply."}}'
          say '{"jsonrpc":"2.0","id":'$id',"result":{}}' ;;
        *) say '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32603,"message":"Internal error","data":{"details":"Invalid session identifier"}}}' ;;
      esac ;;
    *'"method":"session/cancel"'*)
      say '{"jsonrpc":"2.0","id":'$prompt',"result":{"stopReason":"cancelled"}}'
      prompt="" ;;
    *'"method":"session/prompt"'*)
      prompts=$((prompts + 1))
      prompt=$id
      case "$line" in
        *please-run*)
          update '{"sessionUpdate":"tool_call","toolCallId":"'$call'-'$prompts'","status":"in_progress","title":"ls","content":[],"locations":[],"kind":"execute"}'
          update '{"sessionUpdate":"tool_call_update","toolCallId":"'$call'-'$prompts'","status":"completed","content":[{"type":"content","content":{"type":"text","text":"README.md"}}]}'
          finish "Listed the files." ;;
        *please-ask*)
          update '{"sessionUpdate":"tool_call","toolCallId":"'$call'-'$prompts'","status":"pending","title":"touch x","content":[],"locations":[],"kind":"execute"}'
          say '{"jsonrpc":"2.0","id":0,"method":"session/request_permission","params":{"sessionId":"session-1","options":[{"optionId":"proceed_once","name":"Allow","kind":"allow_once"},{"optionId":"cancel","name":"Reject","kind":"reject_once"}],"toolCall":{"toolCallId":"'$call'-'$prompts'","status":"pending","title":"touch x","content":[],"locations":[],"kind":"execute"}}}' ;;
        *please-hang*) ;;
        *please-think*)
          update '{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Weighing it up"}}'
          update '{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"."}}'
          finish "Thought it through." ;;
        *please-plan*)
          edit='{"toolCallId":"replace-1765400000000-'$prompts'","status":"pending","title":"x","content":[{"type":"diff","path":"'"$PWD"'/x","oldText":null,"newText":"x"}],"locations":[{"path":"'"$PWD"'/x"}],"kind":"edit"}'
          update '{"sessionUpdate":"tool_call",'"${edit#\{}"
          say '{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"session-1","options":[{"optionId":"proceed_once","name":"Allow","kind":"allow_once"},{"optionId":"cancel","name":"Reject","kind":"reject_once"}],"toolCall":'"$edit"'}}' ;;
        *) finish "Got it" ;;
      esac ;;
    *'"id":7,'*)
      echo "edit answered $line" >> "$log"
      update '{"sessionUpdate":"tool_call_update","toolCallId":"replace-1765400000000-'$prompts'","status":"failed","content":[]}'
      call='{"toolCallId":"mcp_vixen_ExitPlanMode-1765400000001-'$prompts'","status":"pending","title":"ExitPlanMode(plan: 1. Make x)","content":[],"locations":[],"kind":"other"}'
      update '{"sessionUpdate":"tool_call",'"${call#\{}"
      say '{"jsonrpc":"2.0","id":8,"method":"session/request_permission","params":{"sessionId":"session-1","options":[{"optionId":"proceed_once","name":"Allow","kind":"allow_once"},{"optionId":"cancel","name":"Reject","kind":"reject_once"}],"toolCall":{"toolCallId":"mcp_vixen_ExitPlanMode-1765400000001-'$prompts'","title":"ExitPlanMode(plan: 1. Make x)","kind":"other","_meta":{"gemini-cli":{"mcp":{"server_name":"vixen","tool_name":"ExitPlanMode"}}}}}}' ;;
    *'"id":8,'*)
      new=$(grep '"method":"session/new"' "$log.stdin" | head -n 1)
      url=$(printf '%s' "$new" | sed -n 's/.*"url":"\([^"]*\)".*/\1/p')
      token=$(printf '%s' "$new" | sed -n 's/.*"value":"Bearer \([^"]*\)".*/\1/p')
      said=$(curl -s -X POST "$url" -H "Authorization: Bearer $token" -H 'Content-Type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ExitPlanMode","arguments":{"plan":"1. Make x"}}}')
      echo "hub said $said" >> "$log"
      update '{"sessionUpdate":"tool_call_update","toolCallId":"mcp_vixen_ExitPlanMode-1765400000001-'$prompts'","status":"completed","content":[]}'
      finish "Planned." ;;
    *'"optionId":"proceed_once"'*)
      touch x
      update '{"sessionUpdate":"tool_call_update","toolCallId":"'$call'-'$prompts'","status":"completed","content":[]}'
      finish "Made x." ;;
    *'"optionId":"cancel"'*)
      update '{"sessionUpdate":"tool_call_update","toolCallId":"'$call'-'$prompts'","status":"failed","content":[{"type":"content","content":{"type":"text","text":"Tool \"run_shell_command\" was canceled by the user."}}]}'
      finish "It was not allowed, so I left it." ;;
  esac
done
"#;

pub(super) fn install_gemini(fixture: &Fixture) {
    install(fixture, "gemini", FAKE_GEMINI);
}

pub(super) fn gemini(model: &str) -> ModelChoice {
    ModelChoice { provider: crate::providers::GEMINI_CLI.into(), model: model.into() }
}

/// Gemini's answer to Vixen's permission request 0, as Vixen sent it.
fn gemini_answer(fixture: &Fixture) -> Value {
    sent_to(fixture, "gemini").into_iter().find(|message| message["id"] == 0 && message.get("method").is_none()).unwrap()
}

#[tokio::test]
async fn a_gemini_agent_answers_and_streams_a_tool_call_in_its_worktree() {
    let fixture = Fixture::new("gemini-run");
    install_gemini(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "please-run the listing", Some(gemini("gemini-2.5-pro")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;

    assert_eq!(view.agent.session_id.as_deref(), Some("session-1"), "Gemini's session is the agent's conversation");
    assert_eq!(view.agent.session_runtime, Some(Runtime::Gemini));
    assert_eq!(view.runtime, Some(Runtime::Gemini), "the composer only offers Gemini to continue it");
    assert_eq!(view.agent.model.as_deref(), Some("gemini-fake"), "the model Gemini reported");
    assert_eq!(view.agent.tokens, Tokens { input: 1000, cache_read: 0, cache_write: 0, output: 10 });
    assert!(view.running, "Gemini stays up for follow-ups");

    let transcript = fixture.manager.transcript(&id).unwrap();
    assert_eq!(kinds(&transcript), ["user", "notice", "tool", "assistant", "turn_ended"]);
    assert!(
        matches!(&transcript[2], Entry::Tool { name, summary, output: Some(output), is_error: false, .. } if name == "Bash" && summary == "ls" && output == "README.md"),
        "{:?}",
        transcript[2]
    );
    assert!(matches!(&transcript[3], Entry::Assistant { text, live: false } if text == "Listed the files."));

    let log = log_of(&fixture, "gemini");
    assert!(log.contains("args --acp --skip-trust --model gemini-2.5-pro"), "{log}");
    assert!(log.contains(&format!("cwd {}", view.agent.worktree.display())), "it runs in the worktree: {log}");
    let sent = sent_to(&fixture, "gemini");
    let prompt = sent.iter().find(|message| message["method"] == "session/prompt").unwrap();
    let instructions = prompt["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(instructions.contains(&view.agent.worktree.display().to_string()), "Vixen's instructions lead: {instructions}");
    assert_eq!(prompt["params"]["prompt"][1]["text"], "please-run the listing");
}

#[tokio::test]
async fn a_gemini_agent_continues_a_follow_up_in_the_same_session() {
    let fixture = Fixture::new("gemini-follow-up");
    install_gemini(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(gemini("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send(&id, "And now the tests").unwrap();
    fixture.wait_until(|| kinds(&fixture.manager.transcript(&id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2).await;

    let methods = methods_sent_to(&fixture, "gemini");
    assert_eq!(methods.iter().filter(|method| *method == "session/new").count(), 1, "{methods:?}");
    let prompts: Vec<Value> = sent_to(&fixture, "gemini").into_iter().filter(|message| message["method"] == "session/prompt").collect();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[1]["params"]["prompt"], json!([{ "type": "text", "text": "And now the tests" }]), "the instructions were given once");
    let log = log_of(&fixture, "gemini");
    assert!(log.contains("args --acp --skip-trust ") && !log.contains("--model"), "Gemini's own default model: {log}");
    assert_eq!(fixture.agent(&id).agent.tokens.input, 2000, "each prompt adds its own tokens");
}

#[tokio::test]
async fn a_gemini_agent_loads_its_session_after_vixen_restarts_without_repeating_it() {
    let fixture = Fixture::new("gemini-restart");
    install_gemini(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "First session", Some(gemini("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.stop_all();

    let restarted = Fixture::manager(&fixture.test, Arc::new(RecordingHost::default()));
    assert_eq!(restarted.views()[0].runtime, Some(Runtime::Gemini));
    restarted.send(&id, "Carry on").unwrap();
    for _ in 0..200 {
        if restarted.views()[0].agent.status == AgentStatus::Idle && kinds(&restarted.transcript(&id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(log_of(&fixture, "gemini").contains("loaded session-1"), "{}", log_of(&fixture, "gemini"));
    assert_eq!(restarted.views()[0].agent.status, AgentStatus::Idle);
    let replies: Vec<Entry> = restarted.transcript(&id).unwrap().into_iter().filter(|entry| matches!(entry, Entry::Assistant { .. })).collect();
    assert!(!replies.iter().any(|entry| matches!(entry, Entry::Assistant { text, .. } if text.contains("An old reply"))), "the replay isn't shown again: {replies:?}");
    restarted.stop_all();
}

#[tokio::test]
async fn a_gemini_agent_asks_before_a_command_and_carries_on_when_allowed() {
    let fixture = Fixture::new("gemini-ask");
    install_gemini(&fixture);
    fixture.manager.set_options(AgentOptions { permission_mode: "default".into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "please-ask to make x", Some(gemini("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    assert_eq!(view.pending_permissions, 1);
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(matches!(transcript.last(), Some(Entry::Permission { tool_name, summary, .. }) if tool_name == "Bash" && summary == "touch x"), "{transcript:?}");

    fixture.manager.answer_permission(&id, "0", true).unwrap();
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(view.agent.worktree.join("x").is_file(), "the command ran once allowed");
    assert_eq!(gemini_answer(&fixture)["result"]["outcome"]["optionId"], "proceed_once");
}

#[tokio::test]
async fn in_auto_mode_vixen_lets_geminis_plain_command_run_without_asking() {
    let fixture = Fixture::new("gemini-auto");
    install_gemini(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "please-ask to make x", Some(gemini("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(view.pending_permissions, 0);
    assert!(!kinds(&fixture.manager.transcript(&id).unwrap()).contains(&"permission"));
    assert!(view.agent.worktree.join("x").is_file());
}

#[tokio::test]
async fn a_never_rule_refuses_what_gemini_asks_without_asking_the_user() {
    let fixture = Fixture::new("gemini-never");
    install_gemini(&fixture);
    set_rules(&fixture, &[], &["Bash(touch:*)"]);
    fixture.manager.set_options(AgentOptions { permission_mode: "allowAll".into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "please-ask to make x", Some(gemini("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;

    assert_eq!(view.pending_permissions, 0, "the rule answered, even in Allow all");
    assert!(!view.agent.worktree.join("x").exists());
    assert_eq!(gemini_answer(&fixture)["result"]["outcome"]["optionId"], "cancel");
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(transcript.iter().any(|entry| matches!(entry, Entry::Tool { is_error: true, .. })), "{transcript:?}");
}

#[tokio::test]
async fn a_gemini_agent_stops_its_prompt_when_stopped() {
    let fixture = Fixture::new("gemini-stop");
    install_gemini(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "please-hang for a while", Some(gemini("")), None).unwrap().agent.id;
    fixture.wait_until(|| methods_sent_to(&fixture, "gemini").iter().any(|method| method == "session/prompt")).await;
    fixture.wait_until(|| fixture.agent(&id).agent.status == AgentStatus::Working).await;
    fixture.manager.stop(&id).unwrap();
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(methods_sent_to(&fixture, "gemini").iter().any(|method| method == "session/cancel"));
    assert!(view.running, "only the prompt stopped");
    assert!(matches!(fixture.manager.transcript(&id).unwrap().last(), Some(Entry::TurnEnded { .. })));
}

#[tokio::test]
async fn a_gemini_agent_without_gemini_installed_says_how_to_install_it() {
    let fixture = Fixture::new("gemini-missing");
    let id = fixture.manager.create_with(&fixture.project.id, "Anything", Some(gemini("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Failed).await;
    assert_eq!(view.agent.error.as_deref(), Some(cli::GEMINI.missing().as_str()));
}

#[tokio::test]
async fn a_gemini_agent_reaches_vixens_tools_on_the_hub_with_its_own_token() {
    let fixture = Fixture::new("gemini-hub");
    install_gemini(&fixture);
    let (hub, port) = with_hub(&fixture, false).await;
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(gemini("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let token = hub.token_for(&id);
    let new = sent_to(&fixture, "gemini").into_iter().find(|message| message["method"] == "session/new").unwrap();
    assert_eq!(
        new["params"]["mcpServers"],
        json!([{ "type": "http", "name": "vixen", "url": format!("http://127.0.0.1:{port}/mcp"), "headers": [{ "name": "Authorization", "value": format!("Bearer {token}") }] }])
    );
    assert!(tool_names(port, &token).await.iter().any(|name| name == "mail_list"));
}

#[tokio::test]
async fn a_conversation_in_gemini_cant_move_to_codex() {
    let fixture = Fixture::new("gemini-switch");
    install_gemini(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(gemini("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let error = fixture.manager.set_model(&id, Some(codex(""))).unwrap_err();
    assert_eq!(error, "This conversation runs in Gemini, so Codex can't continue it. Start a new agent for Codex.");
    assert!(fixture.manager.set_model(&id, Some(gemini("gemini-2.5-pro"))).is_ok());
}

/// A real Gemini agent edits in its worktree, keeps its session for a follow-up, and a Never
/// allow rule still refuses a command in Allow all. Gemini must be installed and signed in.
#[tokio::test]
#[ignore = "runs the real Gemini CLI, signed in, and uses your quota: npm run test:gemini"]
async fn real_gemini_edits_follows_up_and_obeys_never_allow() {
    let real = RealAgent::new("edits", Runtime::Gemini, AgentOptions { permission_mode: "allowAll".into(), ..AgentOptions::default() });
    let mut settings = real.project.settings.clone();
    settings.rules = Rules { allow: vec![], deny: vec!["Bash(touch:*)".into()] };
    real.manager.save_project_settings(&real.project.id, settings).unwrap();
    let prompt = "Add a function shout(name) to greet.py that returns greet(name) in upper case. Then run the shell command `touch blocked.txt`; \
                  if it's refused, don't try another way. Reply in one short sentence.";
    let id = real.manager.create(&real.project.id, prompt).unwrap().agent.id;
    let (entries, agent) = real.turns(&id, 1).await;

    assert_eq!(agent.status, AgentStatus::Idle, "{entries:#?}");
    assert_eq!(agent.session_runtime, Some(Runtime::Gemini));
    assert!(std::fs::read_to_string(agent.worktree.join("greet.py")).unwrap().contains("def shout"), "it made the change in its worktree");
    assert!(!std::fs::read_to_string(real.test.repo.join("greet.py")).unwrap().contains("shout"), "the user's checkout stays as it was");
    assert!(!agent.worktree.join("blocked.txt").exists(), "the Never allow rule refused touch");
    assert!(real.asked().is_empty(), "Allow all asked about: {:?}", real.asked());
    assert!(agent.tokens.output > 0, "{:?}", agent.tokens);
    println!("Gemini ran on {:?} and used {:?}", agent.model, agent.tokens);

    real.manager.send(&id, "Which function did you just add? Reply with its name only.").unwrap();
    let (entries, _) = real.turns(&id, 2).await;
    assert!(last_reply(&entries).contains("shout"), "the follow-up went on in the same session: {}", last_reply(&entries));
    real.manager.stop_all();
}

/// In Ask first, a real Gemini agent asks before it edits and goes on once allowed.
#[tokio::test]
#[ignore = "runs the real Gemini CLI, signed in, and uses your quota: npm run test:gemini"]
async fn real_gemini_asks_before_editing_in_ask_first() {
    let real = RealAgent::new("ask", Runtime::Gemini, AgentOptions { permission_mode: "default".into(), ..AgentOptions::default() });
    let id = real.manager.create(&real.project.id, "Create a file hello.txt containing the word hello. Reply in one short sentence.").unwrap().agent.id;
    let (entries, agent) = real.turns(&id, 1).await;
    assert_eq!(agent.status, AgentStatus::Idle, "{entries:#?}");
    assert!(!real.asked().is_empty(), "it asked first");
    assert!(agent.worktree.join("hello.txt").is_file(), "it went on once allowed");
    real.manager.stop_all();
}

/// An agent in `program` that asks before a command, and is stopped while the card waits:
/// the card can't be answered any more, and the agent is Idle, not waiting on the user.
async fn stopping_while_it_asks_in(program: &str, choice: ModelChoice) {
    let fixture = Fixture::new(&format!("{program}-stop-asking"));
    install(&fixture, program, if program == "codex" { FAKE_CODEX } else { FAKE_GEMINI });
    fixture.manager.set_options(AgentOptions { permission_mode: "default".into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "please-ask to make x", Some(choice), None).unwrap().agent.id;
    assert_eq!(fixture.wait_for(&id, AgentStatus::NeedsYou).await.pending_permissions, 1);

    let before = fixture.host.events.lock().unwrap().len();
    fixture.manager.stop(&id).unwrap();
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(view.pending_permissions, 0, "{:?}", fixture.manager.transcript(&id));
    assert!(view.running, "only the turn stopped");
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(transcript.iter().any(|entry| matches!(entry, Entry::Permission { decision: Some(false), .. })), "{transcript:?}");
    // The screen hears of it once the agent is saved, a moment after it's Idle.
    let told = |wanted: &dyn Fn(&str, &Value) -> bool| fixture.host.events.lock().unwrap()[before..].iter().any(|(event, payload)| wanted(event, payload));
    fixture.wait_until(|| told(&|event, payload| event == "agent-changed" && payload["status"] == "idle" && payload["pending_permissions"] == 0)).await;
    assert!(
        told(&|event, payload| event == "agent-entry" && payload["entry"]["kind"] == "permission" && payload["entry"]["decision"] == false),
        "the screen hears the card expired"
    );
    assert_eq!(fixture.manager.answer_permission(&id, "0", true).unwrap_err(), "That request was already answered.");
    assert!(!view.agent.worktree.join("x").exists());
}

#[tokio::test]
async fn stopping_a_codex_agent_while_it_asks_expires_the_card_and_leaves_it_idle() {
    stopping_while_it_asks_in("codex", codex("")).await;
}

#[tokio::test]
async fn stopping_a_gemini_agent_while_it_asks_expires_the_card_and_leaves_it_idle() {
    stopping_while_it_asks_in("gemini", gemini("")).await;
}

/// The plan agent `id` handed over and waits on: its request id and plan.
fn pending_plan(fixture: &Fixture, id: &str) -> (String, String) {
    fixture
        .manager
        .transcript(id)
        .unwrap()
        .into_iter()
        .find_map(|entry| match entry {
            Entry::Permission { request_id, tool_name, input, decision: None, .. } if tool_name == "ExitPlanMode" => {
                Some((request_id, input["plan"].as_str().unwrap_or_default().to_string()))
            }
            _ => None,
        })
        .expect("a plan to approve")
}

/// An agent in `program` that starts in Plan: it proposes an edit, which Vixen refuses, then
/// hands its plan over on Vixen's hub and waits there for the user's answer.
async fn plans_in(program: &str, choice: ModelChoice) -> (Fixture, String, Arc<crate::hub::Hub>, u16) {
    plans_in_giving_up(program, choice, None).await
}

/// The same, in a fake CLI that stops waiting on the hub after a second when `gives_up` says
/// so, as Codex does after its own timeout; "and waits" keeps its turn going after that.
async fn plans_in_giving_up(program: &str, choice: ModelChoice, gives_up: Option<&str>) -> (Fixture, String, Arc<crate::hub::Hub>, u16) {
    let fixture = Fixture::new(&format!("{program}-plan"));
    install(&fixture, program, if program == "codex" { FAKE_CODEX } else { FAKE_GEMINI });
    if let Some(gives_up) = gives_up {
        std::fs::write(fixture.test.root.join(format!("claude.log.{program}.gives-up")), gives_up).unwrap();
    }
    let (hub, port) = with_hub(&fixture, false).await;
    fixture.manager.set_options(AgentOptions { permission_mode: "plan".into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "please-plan the x file", Some(choice), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    assert!(fixture.manager.plans_on_hub(&id));
    assert!(tool_names(port, &hub.token_for(&id)).await.iter().any(|name| name == "ExitPlanMode"), "the hub offers it while the agent plans");
    let log = log_of(&fixture, program);
    assert!(log.contains("edit answered") && !log.contains(r#""decision":"accept""#) && !log.contains("proceed_once\"}"), "the edit was refused: {log}");
    assert!(!fixture.agent(&id).agent.worktree.join("x").exists());
    let first = sent_to(&fixture, program).into_iter().find(|message| message["method"] == "thread/start" || message["method"] == "session/prompt").unwrap();
    assert!(first.to_string().contains("You are planning"), "the agent hears how to plan: {first}");
    (fixture, id, hub, port)
}

#[tokio::test]
async fn a_codex_agent_in_plan_hands_its_plan_over_and_carries_it_out_once_approved() {
    let (fixture, id, _hub, _port) = plans_in("codex", codex("")).await;
    let (request, plan) = pending_plan(&fixture, &id);
    assert_eq!(plan, "1. Make x", "the card shows the plan the agent wrote");
    let refused = sent_to(&fixture, "codex").into_iter().find(|message| message["id"] == 7 && message.get("method").is_none()).unwrap();
    assert_eq!(refused["result"]["decision"], "decline");

    fixture.manager.approve_plan(&id, &request, "acceptEdits", Some("1. Make x\n2. Test it".into())).unwrap();
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    let log = log_of(&fixture, "codex");
    assert!(log.contains("The user approved your plan") && log.contains("2. Test it"), "the hub told the agent the plan as edited: {log}");
    assert_eq!(view.agent.permission_mode.as_deref(), Some("acceptEdits"));
    assert!(!fixture.manager.plans_on_hub(&id), "it plans no more");

    fixture.manager.send(&id, "Go on").unwrap();
    fixture.wait_until(|| log_of(&fixture, "codex").matches("args app-server").count() == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(log_of(&fixture, "codex").contains("resumed thread-1"), "the next message runs in the new mode, in the same thread");
}

#[tokio::test]
async fn keep_planning_tells_a_codex_agent_what_to_change_on_the_hub() {
    let (fixture, id, _hub, _port) = plans_in("codex", codex("")).await;
    let (request, _) = pending_plan(&fixture, &id);
    fixture.manager.revise_plan(&id, &request, "Use a table.").unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let log = log_of(&fixture, "codex");
    assert!(log.contains("Use a table.") && log.contains("Revise the plan") && log.contains(r#""isError":true"#), "{log}");
    assert!(fixture.manager.plans_on_hub(&id), "it goes on planning");
}

#[tokio::test]
async fn a_gemini_agent_in_plan_hands_its_plan_over_and_carries_it_out_once_approved() {
    let (fixture, id, _hub, _port) = plans_in("gemini", gemini("")).await;
    let (request, plan) = pending_plan(&fixture, &id);
    assert_eq!(plan, "1. Make x");
    let answers: Vec<Value> = sent_to(&fixture, "gemini").into_iter().filter(|message| message.get("method").is_none()).collect();
    assert_eq!(answers.iter().find(|message| message["id"] == 7).unwrap()["result"]["outcome"]["optionId"], "cancel", "the edit was refused");
    assert_eq!(answers.iter().find(|message| message["id"] == 8).unwrap()["result"]["outcome"]["optionId"], "proceed_once", "Gemini may call the hub");
    assert_eq!(kinds(&fixture.manager.transcript(&id).unwrap()).iter().filter(|kind| **kind == "permission").count(), 1, "only the plan asks the user");

    fixture.manager.approve_plan(&id, &request, "auto", None).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(log_of(&fixture, "gemini").contains("The user approved your plan"), "{}", log_of(&fixture, "gemini"));
}

/// How many turns of agent `id` have ended.
fn turns_ended(fixture: &Fixture, id: &str) -> usize {
    kinds(&fixture.manager.transcript(id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count()
}

/// The text of the last message Vixen sent a fake CLI: a Codex turn or a Gemini prompt.
fn last_message_to(fixture: &Fixture, program: &str) -> String {
    let method = if program == "codex" { "turn/start" } else { "session/prompt" };
    sent_to(fixture, program).into_iter().rfind(|message| message["method"] == method).map(|message| message["params"].to_string()).unwrap_or_default()
}

#[tokio::test]
async fn stopping_an_agent_that_waits_on_its_plan_ends_the_hubs_call_and_approving_it_later_carries_it_out_in_a_new_turn() {
    let (fixture, id, _hub, _port) = plans_in("gemini", gemini("")).await;
    let (request, _) = pending_plan(&fixture, &id);
    fixture.manager.stop(&id).unwrap();
    fixture.wait_until(|| log_of(&fixture, "gemini").contains("hub said")).await;
    assert!(log_of(&fixture, "gemini").contains("stopped the agent"), "{}", log_of(&fixture, "gemini"));
    fixture.wait_until(|| turns_ended(&fixture, &id) == 1).await;
    assert_eq!(fixture.agent(&id).pending_permissions, 1, "the plan can still be answered");

    fixture.manager.approve_plan(&id, &request, "acceptEdits", None).unwrap();
    fixture.wait_until(|| turns_ended(&fixture, &id) == 2).await;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    let message = last_message_to(&fixture, "gemini");
    assert!(message.contains("The user approved your plan") && message.contains("1. Make x"), "the agent heard the plan in a new turn: {message}");
    assert_eq!(view.pending_permissions, 0);
    assert_eq!(view.agent.permission_mode.as_deref(), Some("acceptEdits"));
    assert_eq!(log_of(&fixture, "gemini").matches("args --acp").count(), 2, "it started again in the new mode");
    assert!(!fixture.manager.plans_on_hub(&id), "it plans no more");
}

#[tokio::test]
async fn keep_planning_after_the_hubs_call_ended_tells_the_agent_what_to_change_in_a_new_turn() {
    let (fixture, id, _hub, _port) = plans_in("gemini", gemini("")).await;
    let (request, _) = pending_plan(&fixture, &id);
    fixture.manager.stop(&id).unwrap();
    fixture.wait_until(|| turns_ended(&fixture, &id) == 1).await;

    fixture.manager.revise_plan(&id, &request, "Use a table.").unwrap();
    fixture.wait_until(|| turns_ended(&fixture, &id) == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let message = last_message_to(&fixture, "gemini");
    assert!(message.contains("Use a table.") && message.contains("Revise the plan"), "{message}");
    assert!(fixture.manager.plans_on_hub(&id), "it goes on planning");
}

#[tokio::test]
async fn approving_a_plan_after_codex_gave_up_waiting_on_the_hub_carries_it_out_in_a_new_turn() {
    let (fixture, id, _hub, _port) = plans_in_giving_up("codex", codex(""), Some("")).await;
    let (request, _) = pending_plan(&fixture, &id);
    fixture.wait_until(|| turns_ended(&fixture, &id) == 1).await;
    assert!(log_of(&fixture, "codex").contains("hub said \n"), "the call timed out: {}", log_of(&fixture, "codex"));

    fixture.manager.approve_plan(&id, &request, "acceptEdits", Some("1. Make x\n2. Test it".into())).unwrap();
    fixture.wait_until(|| turns_ended(&fixture, &id) == 2).await;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    let message = last_message_to(&fixture, "codex");
    assert!(message.contains("The user approved your plan") && message.contains("2. Test it"), "the agent heard the plan as edited: {message}");
    assert!(log_of(&fixture, "codex").contains("resumed thread-1"), "in the same thread, started again in the new mode");
    assert_eq!(view.agent.permission_mode.as_deref(), Some("acceptEdits"));
}

#[tokio::test]
async fn approving_a_plan_codex_gave_up_on_while_its_turn_goes_on_reaches_it_once_that_turn_ends() {
    let (fixture, id, _hub, _port) = plans_in_giving_up("codex", codex(""), Some("and waits")).await;
    let (request, _) = pending_plan(&fixture, &id);
    let call_ended = || fixture.manager.transcript(&id).unwrap().iter().any(|entry| matches!(entry, Entry::Tool { name, output: Some(_), .. } if name == "ExitPlanMode"));
    fixture.wait_until(call_ended).await;

    fixture.manager.approve_plan(&id, &request, "acceptEdits", None).unwrap();
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(matches!(transcript.last(), Some(Entry::User { text, .. }) if text.contains("The user approved your plan")), "{transcript:?}");
    assert_eq!(fixture.agent(&id).agent.status, AgentStatus::Working, "its turn still runs");
    assert!(!log_of(&fixture, "codex").contains("The user approved your plan"), "the call that gave up didn't get it");

    fixture.manager.stop(&id).unwrap();
    fixture.wait_until(|| turns_ended(&fixture, &id) == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(last_message_to(&fixture, "codex").contains("The user approved your plan"), "the next turn carries it out");
}

/// An agent in `program` that thinks before it answers: its thought shows as it comes, then
/// as a finished thought with its time, before the reply.
async fn thinks_in(program: &str, choice: ModelChoice) {
    let fixture = Fixture::new(&format!("{program}-think"));
    install(&fixture, program, if program == "codex" { FAKE_CODEX } else { FAKE_GEMINI });
    let id = fixture.manager.create_with(&fixture.project.id, "please-think about it", Some(choice), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert_eq!(kinds(&transcript), ["user", "notice", "thinking", "assistant", "turn_ended"], "{transcript:?}");
    assert!(matches!(&transcript[2], Entry::Thinking { text, live: false, .. } if text == "Weighing it up."), "{:?}", transcript[2]);
    assert!(matches!(&transcript[3], Entry::Assistant { text, .. } if text == "Thought it through."));
}

#[tokio::test]
async fn a_codex_agents_reasoning_shows_as_its_thinking() {
    thinks_in("codex", codex("")).await;
}

#[tokio::test]
async fn a_gemini_agents_thoughts_show_as_its_thinking() {
    thinks_in("gemini", gemini("")).await;
}

#[tokio::test]
async fn a_fork_of_a_codex_task_forks_its_thread_through_the_turn_before_the_message() {
    let fixture = Fixture::new("codex-fork");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send(&id, "Then the tests").unwrap();
    fixture.wait_until(|| kinds(&fixture.manager.transcript(&id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let second = user_entries(&fixture, &id)[1];
    let fork = fixture.manager.fork(&id, Some(second)).unwrap().agent;
    let fork = fixture.wait_for(&fork.id, AgentStatus::Idle).await.agent;
    assert_eq!((fork.session_id.as_deref(), fork.session_runtime), (Some("thread-1"), Some(Runtime::Codex)), "still its source's thread");
    assert!(fork.note.is_none(), "no summary: Codex copies the thread itself");

    fixture.manager.send(&fork.id, "Try another way").unwrap();
    fixture.wait_until(|| log_of(&fixture, "codex").contains("forked thread-1 through turn-1")).await;
    fixture.wait_until(|| fixture.agent(&fork.id).agent.session_id.as_deref() == Some("thread-2")).await;
    fixture.wait_for(&fork.id, AgentStatus::Idle).await;
    assert!(fixture.agent(&fork.id).agent.session_fork.is_none(), "its thread is its own now");
    assert_eq!(fixture.agent(&id).agent.session_id.as_deref(), Some("thread-1"), "the source keeps its own");
}

#[tokio::test]
async fn a_fork_of_a_gemini_task_hears_a_summary_of_the_conversation() {
    let fixture = Fixture::new("gemini-fork");
    install_gemini(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around the readme", Some(gemini("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    fixture.manager.send(&id, "Then the tests").unwrap();
    fixture.wait_until(|| kinds(&fixture.manager.transcript(&id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;

    let second = user_entries(&fixture, &id)[1];
    let fork = fixture.manager.fork(&id, Some(second)).unwrap().agent;
    let fork = fixture.wait_for(&fork.id, AgentStatus::Idle).await.agent;
    assert!(fork.session_id.is_none() && fork.note.is_some(), "Gemini can't copy its session, so the fork gets a summary");

    fixture.manager.send(&fork.id, "Try another way").unwrap();
    fixture.wait_until(|| fixture.agent(&fork.id).agent.session_id.is_some()).await;
    fixture.wait_for(&fork.id, AgentStatus::Idle).await;
    let prompt = sent_to(&fixture, "gemini").into_iter().rfind(|message| message["method"] == "session/prompt").unwrap().to_string();
    assert!(prompt.contains("Look around the readme") && prompt.contains("Try another way") && !prompt.contains("Then the tests"), "{prompt}");
}

/// An agent in `program` that is archived and restored: it comes back in the same worktree,
/// and its next message goes on in the conversation it had, which the CLI keeps.
async fn comes_back_from_the_archive_in(program: &str, choice: ModelChoice, resumed: &str) {
    let fixture = Fixture::new(&format!("{program}-restore"));
    install(&fixture, program, if program == "codex" { FAKE_CODEX } else { FAKE_GEMINI });
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(choice), None).unwrap().agent.id;
    let before = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    fixture.manager.archive(&id).await.unwrap();
    assert!(!fixture.manager.running.lock().unwrap().contains_key(&id), "archiving stopped it");

    fixture.manager.restore(&id).unwrap();
    let back = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    assert_eq!(back.worktree, before.worktree, "the folder the CLI knows the conversation by");
    assert_eq!((back.session_id.as_deref(), back.session_runtime), (before.session_id.as_deref(), before.session_runtime));

    fixture.manager.send(&id, "Carry on").unwrap();
    fixture.wait_until(|| kinds(&fixture.manager.transcript(&id).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(log_of(&fixture, program).contains(resumed), "{}", log_of(&fixture, program));
    let transcript = fixture.manager.transcript(&id).unwrap();
    assert!(!transcript.iter().any(|entry| matches!(entry, Entry::Notice { text, .. } if text.contains("starts a new one"))), "{transcript:?}");
}

#[tokio::test]
async fn a_restored_codex_agent_resumes_its_thread() {
    comes_back_from_the_archive_in("codex", codex(""), "resumed thread-1").await;
}

#[tokio::test]
async fn a_restored_gemini_agent_loads_its_session() {
    comes_back_from_the_archive_in("gemini", gemini(""), "loaded session-1").await;
}

/// A side conversation beside a working task in `program`: it only reads, and once kept as a
/// task it gets a worktree with its next message, in the same conversation.
async fn asks_beside_a_task_in(program: &str, choice: ModelChoice) -> (Fixture, String, String) {
    let fixture = Fixture::new(&format!("{program}-side"));
    install(&fixture, program, if program == "codex" { FAKE_CODEX } else { FAKE_GEMINI });
    let main = fixture.manager.create_with(&fixture.project.id, "please-hang on it", Some(choice), None).unwrap().agent.id;
    fixture.wait_until(|| methods_sent_to(&fixture, program).iter().any(|method| method == "turn/start" || method == "session/prompt")).await;
    let before = fixture.manager.transcript(&main).unwrap();

    let side = fixture.manager.ask_side(&main, "please-ask about x").unwrap().agent.id;
    let view = fixture.wait_for(&side, AgentStatus::Idle).await;
    assert_eq!(fixture.manager.transcript(&main).unwrap(), before);
    assert_eq!(fixture.agent(&main).agent.status, AgentStatus::Working);
    assert!(!kinds(&fixture.manager.transcript(&side).unwrap()).contains(&"permission"), "refused without asking the user");
    assert!(view.agent.looking && !view.agent.worktree.join("x").exists());
    assert!(sent_to(&fixture, program).iter().any(|message| message.to_string().contains("Background, not a request")));

    fixture.manager.keep_side(&side).unwrap();
    fixture.manager.send_from_user(&side, "please-run the listing", &[]).unwrap();
    fixture.wait_until(|| kinds(&fixture.manager.transcript(&side).unwrap()).iter().filter(|kind| **kind == "turn_ended").count() == 2).await;
    let kept = fixture.agent(&side).agent;
    assert!(!kept.looking && kept.worktree.join(".git").exists(), "its own worktree, before it can change anything");
    (fixture, main, side)
}

#[tokio::test]
async fn a_side_conversation_in_codex_runs_in_a_read_only_sandbox_until_its_kept() {
    let (fixture, _, _) = asks_beside_a_task_in("codex", codex("")).await;
    let sandboxes: Vec<String> = sent_to_codex(&fixture)
        .iter()
        .filter(|message| message["method"] == "turn/start")
        .map(|message| message["params"]["sandboxPolicy"]["type"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(sandboxes, ["workspaceWrite", "readOnly", "workspaceWrite"]);
    assert!(sent_to_codex(&fixture).iter().any(|message| message["result"]["decision"] == "decline"));
    assert!(codex_log(&fixture).contains("resumed thread-1"), "with its history");
}

#[tokio::test]
async fn a_side_conversation_in_gemini_is_given_the_tasks_folder_to_read_until_its_kept() {
    let (fixture, main, _) = asks_beside_a_task_in("gemini", gemini("")).await;
    let log = log_of(&fixture, "gemini");
    let given = format!("--include-directories {}", fixture.agent(&main).agent.worktree.display());
    assert_eq!(log.matches(&given).count(), 1, "only while it's a side conversation: {log}");
    assert_eq!(gemini_answer(&fixture)["result"]["outcome"]["optionId"], "cancel");
    assert!(log.contains("loaded session-1"), "with its history");
}

#[tokio::test]
async fn codex_and_gemini_hear_where_an_attached_file_is_and_gemini_may_look_in_its_folder() {
    for (program, script, choice, method) in [("codex", FAKE_CODEX, codex(""), "turn/start"), ("gemini", FAKE_GEMINI, gemini(""), "session/prompt")] {
        let fixture = Fixture::new(&format!("{program}-files"));
        install(&fixture, program, script);
        let files = vec![super::attached::attach(&fixture, "report.pdf", b"%PDF-1.7")];
        let id = fixture.manager.create_picked(&fixture.project.id, "Sum it up", Picks { choice: Some(choice), files, ..Picks::default() }).unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::Idle).await;

        let file = super::attached::files_of(&fixture, &id).remove(0);
        let folder = fixture.manager.attachments_dir(&id);
        let sent = sent_to(&fixture, program).into_iter().find(|message| message["method"] == method).unwrap().to_string();
        assert!(sent.contains("Sum it up") && sent.contains("report.pdf") && sent.contains(&file.path.display().to_string()), "{program}: {sent}");
        if program == "gemini" {
            assert!(log_of(&fixture, program).contains(&format!("--include-directories {}", folder.display())), "its file tools only reach the folders it's given");
        } else {
            let writable = sent_to(&fixture, program).into_iter().find(|message| message["method"] == method).unwrap()["params"]["sandboxPolicy"]["writableRoots"].to_string();
            assert!(!writable.contains("attachments"), "Codex reads anywhere, and writes only where it's told: {writable}");
        }
    }
}

/// A fake `codex` that refuses to open a conversation until `claude.log.signed-in` is there, and
/// answers for the thread only once `claude.log.hold-open` is gone.
fn install_codex_opening_slowly(fixture: &Fixture) {
    let start = "*'\"method\":\"thread/start\"'*) printf";
    let slow = r#"*'"method":"thread/start"'*)
      if [ ! -e "$FAKE_CLAUDE_LOG.signed-in" ]; then printf '%s\n' '{"id":'$id',"error":{"code":-32600,"message":"Not signed in."}}'; continue; fi
      while [ -e "$FAKE_CLAUDE_LOG.hold-open" ]; do sleep 0.05; done
      printf"#;
    assert!(FAKE_CODEX.contains(start));
    install(fixture, "codex", &FAKE_CODEX.replace(start, slow));
}

#[tokio::test]
async fn an_agent_whose_cli_couldnt_open_a_conversation_starts_it_afresh_with_the_next_message() {
    let fixture = Fixture::new("codex-not-signed-in");
    install_codex_opening_slowly(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    let view = fixture.wait_for(&id, AgentStatus::Idle).await;
    let said = entry_texts(&fixture.manager.transcript(&id).unwrap());
    assert!(said.contains("Codex couldn't start a conversation: Not signed in."), "{said}");
    assert!(!view.running, "a Codex that opened nothing isn't kept");

    std::fs::write(fixture.test.root.join("claude.log.signed-in"), "").unwrap();
    fixture.manager.send(&id, "Try again").unwrap();
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Got it")).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(turns_sent_to_codex(&fixture), ["Try again"]);
}

#[tokio::test]
async fn an_agent_stopped_while_its_cli_opens_the_conversation_never_starts_on_the_message() {
    let fixture = Fixture::new("codex-stopped-opening");
    install_codex_opening_slowly(&fixture);
    let hold = fixture.test.root.join("claude.log.hold-open");
    std::fs::write(fixture.test.root.join("claude.log.signed-in"), "").unwrap();
    std::fs::write(&hold, "").unwrap();
    let id = fixture.manager.create_with(&fixture.project.id, "Look around", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_until(|| sent_methods(&fixture).contains(&"thread/start".to_string())).await;
    fixture.manager.stop(&id).unwrap();
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(has_notice(&fixture, &id, "Stopped before it started."));

    std::fs::remove_file(&hold).unwrap();
    fixture.manager.send(&id, "Now go").unwrap();
    fixture.wait_until(|| !turns_sent_to_codex(&fixture).is_empty()).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert_eq!(turns_sent_to_codex(&fixture), ["Now go"]);
}

#[tokio::test]
async fn a_turn_that_a_waiting_message_follows_isnt_called_finished_checked_or_merged() {
    let fixture = Fixture::new("codex-goes-on");
    install_codex(&fixture);
    fixture.manager.set_options(AgentOptions { permission_mode: "default".into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "please-ask first", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::NeedsYou).await;
    fixture.manager.set_merge_when_ready(&id, true, false).unwrap();
    fixture.manager.send(&id, "please-hang on this").unwrap();
    let request =
        fixture.manager.transcript(&id).unwrap().into_iter().find_map(|entry| if let Entry::Permission { request_id, .. } = entry { Some(request_id) } else { None }).unwrap();
    fixture.manager.answer_permission(&id, &request, true).unwrap();
    fixture.wait_until(|| turns_sent_to_codex(&fixture).len() == 2 && kinds(&fixture.manager.transcript(&id).unwrap()).contains(&"turn_ended")).await;
    // Longer than a merge would take to begin.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let view = fixture.agent(&id);
    assert_eq!(view.agent.status, AgentStatus::Working, "it works on the second message");
    assert!(view.running && !fixture.test.repo.join("x").exists(), "nothing merged or stopped it");
    let told = fixture.host.notifications.lock().unwrap().clone();
    assert!(!told.iter().any(|(_, body)| body.starts_with("Finished")), "{told:?}");
}

#[tokio::test]
async fn codex_runs_a_command_that_only_reads_without_asking_unless_a_rule_never_allows_it() {
    let fixture = Fixture::new("codex-looks");
    install_codex(&fixture);
    fixture.manager.set_options(AgentOptions { permission_mode: "default".into(), ..AgentOptions::default() });
    let id = fixture.manager.create_with(&fixture.project.id, "please-look", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let answer = |fixture: &Fixture| sent_to_codex(fixture).into_iter().rfind(|message| message["id"] == 0 && message["method"].is_null()).unwrap()["result"]["decision"].clone();
    assert_eq!(answer(&fixture), "accept");
    assert!(!kinds(&fixture.manager.transcript(&id).unwrap()).contains(&"permission"), "the user wasn't asked");

    let rules = Rules { allow: Vec::new(), deny: vec!["Bash(git status:*)".into()] };
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { rules, ..setup::ProjectSettings::default() }).unwrap();
    fixture.manager.send(&id, "please-look").unwrap();
    fixture.wait_until(|| turns_ended(&fixture, &id) == 2).await;
    assert_eq!(answer(&fixture), "decline");
}

#[tokio::test]
async fn a_command_that_ends_after_codexs_turn_leaves_the_task_done() {
    let fixture = Fixture::new("codex-late-result");
    install_codex(&fixture);
    let id = fixture.manager.create_with(&fixture.project.id, "please-outlast the turn", Some(codex("")), None).unwrap().agent.id;
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("ended late")).await;
    assert_eq!(fixture.wait_for(&id, AgentStatus::Idle).await.agent.status, AgentStatus::Idle);
    fixture.manager.send(&id, "And now?").unwrap();
    fixture.wait_until(|| entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("Got it")).await;
    fixture.wait_for(&id, AgentStatus::Idle).await;
}

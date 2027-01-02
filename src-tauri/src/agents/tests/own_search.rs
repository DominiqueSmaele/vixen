//! Claude Code's own web search, which agents on Vixen's tools get while no search service is set
//! up: one search tool at most, and every search decided by Vixen as its own tools are.

use super::*;

/// Settings for agents on Vixen's tools in permission mode `mode`.
fn options(mode: &str) -> AgentOptions {
    AgentOptions { vixen_tools: true, permission_mode: mode.into(), ..AgentOptions::default() }
}

/// A search service with its key.
fn brave() -> engine::Search {
    engine::Search { service: "brave".into(), key: "k".into() }
}

/// What Vixen answered the fake Claude Code.
fn answers(fixture: &Fixture) -> String {
    std::fs::read_to_string(fixture.test.root.join("claude.log.stdin")).unwrap_or_default()
}

/// How the newest research session was started, and the tools it reached on the hub.
async fn research(fixture: &Fixture, port: u16, token: &str) -> (String, String) {
    let answered = mcp(port, token, "tools/call", json!({"name": "Task", "arguments": {"description": "Look", "prompt": "What is new in Rust?"}})).await;
    assert_eq!(answered["result"]["isError"], false, "{answered}");
    let log = std::fs::read_to_string(fixture.test.root.join("claude.log.research")).unwrap();
    let start = log.lines().rfind(|line| line.contains("--tools")).unwrap().to_string();
    (start, answered["result"]["content"][0]["text"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn an_agent_gets_claude_codes_search_or_vixens_and_never_both() {
    for (name, search, own) in [("none", None, true), ("brave", Some(brave()), false)] {
        let fixture = Fixture::new(&format!("own-search-{name}"));
        let (hub, port) = with_hub(&fixture, true).await;
        fixture.manager.set_options(AgentOptions { search, ..options("auto") });
        let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::Idle).await;
        let token = hub.token_for(&id);

        let start = last_start(&fixture.log());
        assert_eq!(start.contains("--tools WebSearch --settings"), own, "{name}: {start}");
        assert_eq!(start.contains("--tools  --strict-mcp-config"), !own, "{name}: {start}");
        assert_eq!(tool_names(port, &token).await.contains(&"WebSearch".to_string()), !own, "{name}");
        assert_eq!(fixture.log().contains("WebSearch is the one exception: it's Claude Code's own"), own, "{name}: the prompt says whose it is");

        let (start, reached) = research(&fixture, port, &token).await;
        assert_eq!(start.contains("--tools WebSearch --strict-mcp-config"), own, "{name}: {start}");
        assert_eq!(start.contains(",WebSearch"), own, "{name}: it runs without asking: {start}");
        assert_eq!(start.contains("mcp__vixen__WebSearch"), !own, "{name}: {start}");
        assert_eq!(reached.contains("name:WebSearch"), !own, "{name}: {reached}");
    }
}

#[tokio::test]
async fn the_projects_rules_and_the_mode_decide_about_claude_codes_own_search() {
    /// Who answers the search.
    #[derive(Debug, PartialEq)]
    enum Answer {
        Runs,
        Refused,
        AsksTheUser,
    }
    for (name, mode, allow, deny, expected) in [
        ("auto", "auto", None, None, Answer::Runs),
        ("edits", "acceptEdits", None, None, Answer::Runs),
        ("plan", "plan", None, None, Answer::Runs),
        ("asks", "default", None, None, Answer::AsksTheUser),
        ("allowed", "default", Some("WebSearch"), None, Answer::Runs),
        ("denied", "allowAll", None, Some("WebSearch"), Answer::Refused),
        ("pattern", "auto", None, Some("WebSearch(*secret*)"), Answer::Refused),
        ("both", "auto", Some("WebSearch"), Some("WebSearch(*secret*)"), Answer::Refused),
        ("other", "auto", None, Some("WebSearch(*password*)"), Answer::Runs),
    ] {
        let fixture = Fixture::new(&format!("own-search-rules-{name}"));
        with_hub(&fixture, true).await;
        fixture.manager.set_options(options(mode));
        set_rules(&fixture, allow.as_slice(), deny.as_slice());
        let id = fixture.manager.create(&fixture.project.id, "please-search-the-web").unwrap().agent.id;
        let status = if expected == Answer::AsksTheUser { AgentStatus::NeedsYou } else { AgentStatus::Idle };
        fixture.wait_for(&id, status).await;
        let said = answers(&fixture);
        let answer = if said.contains(r#""behavior":"allow""#) {
            Answer::Runs
        } else if said.contains("never allow this (WebSearch") {
            Answer::Refused
        } else {
            Answer::AsksTheUser
        };
        assert_eq!(answer, expected, "{name}: {said}");
    }
}

#[tokio::test]
async fn a_rule_added_while_the_agent_runs_refuses_its_next_search() {
    let fixture = Fixture::new("own-search-new-rule");
    with_hub(&fixture, true).await;
    fixture.manager.set_options(options("auto"));
    let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    set_rules(&fixture, &[], &["WebSearch"]);
    fixture.manager.send(&id, "please-search-the-web").unwrap();
    fixture.wait_until(|| answers(&fixture).contains("never allow this (WebSearch)")).await;
    assert!(!answers(&fixture).contains(r#""behavior":"allow""#), "{}", answers(&fixture));
}

#[tokio::test]
async fn a_research_session_cant_search_where_a_mode_or_rule_has_a_say_in_it() {
    for (name, mode, deny) in [("asks", "default", None), ("denied", "auto", Some("WebSearch")), ("pattern", "auto", Some("WebSearch(*secret*)"))] {
        let fixture = Fixture::new(&format!("own-search-research-{name}"));
        let (hub, port) = with_hub(&fixture, true).await;
        fixture.manager.set_options(options(mode));
        set_rules(&fixture, &[], deny.as_slice());
        let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::Idle).await;
        let (start, _) = research(&fixture, port, &hub.token_for(&id)).await;
        assert!(start.contains("--tools  --strict-mcp-config") && !start.contains("WebSearch"), "{name}: {start}");
    }
}

#[tokio::test]
async fn side_conversations_and_reviewers_search_too_and_follow_the_rules() {
    for (name, deny) in [("free", None), ("denied", Some("WebSearch"))] {
        let fixture = Fixture::new(&format!("own-search-side-{name}"));
        with_hub(&fixture, true).await;
        fixture.manager.set_options(options("auto"));
        set_rules(&fixture, &[], deny.as_slice());
        let main = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
        let worktree = fixture.wait_for(&main, AgentStatus::Idle).await.agent.worktree;
        std::fs::write(worktree.join("made.txt"), "something to review\n").unwrap();

        let side = fixture.manager.ask_side(&main, "please-search-the-web").unwrap().agent.id;
        fixture.wait_for(&side, AgentStatus::Idle).await;
        let start = last_start(&fixture.log());
        assert!(start.contains("--tools WebSearch --settings") && start.contains("--setting-sources"), "{name}: {start}");
        let (expected, never) = if deny.is_some() { ("never allow this (WebSearch)", r#""behavior":"allow""#) } else { (r#""behavior":"allow""#, r#""behavior":"deny""#) };
        assert!(answers(&fixture).contains(expected) && !answers(&fixture).contains(never), "{name}: {}", answers(&fixture));

        let reviewer = fixture.manager.review(&main).unwrap().agent.id;
        fixture.wait_for(&reviewer, AgentStatus::Idle).await;
        assert!(last_start(&fixture.log()).contains("--tools WebSearch --settings"), "{name}: {}", last_start(&fixture.log()));
        fixture.manager.send(&reviewer, "please-search-the-web").unwrap();
        fixture.wait_until(|| answers(&fixture).matches(expected).count() == 2).await;
        assert!(!answers(&fixture).contains(never), "{name}: {}", answers(&fixture));
    }
}

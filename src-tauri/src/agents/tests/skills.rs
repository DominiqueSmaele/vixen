//! The skills agents find and read themselves, end to end: who is offered the tools, what each
//! is told, and that they read the skills of the folder the agent works in.

use super::cli_agents::{codex, gemini, install_codex, install_gemini};
use super::*;

const TOOLS: [&str; 2] = ["skills_search", "skills_read"];

/// A project with the skill `house-style`, committed so every worktree has it.
fn with_skill(name: &str) -> Fixture {
    let fixture = Fixture::new(name);
    let folder = fixture.test.repo.join(".claude/skills/house-style");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("SKILL.md"), "---\ndescription: How code is written here\n---\nUse tabs.").unwrap();
    git::run(&fixture.test.repo, &["add", "."]).unwrap();
    git::run(&fixture.test.repo, &["commit", "--quiet", "-m", "Add a skill"]).unwrap();
    fixture
}

async fn offered(port: u16, token: &str) -> bool {
    let names = tool_names(port, token).await;
    let found = TOOLS.map(|tool| names.iter().any(|name| name == tool));
    assert_eq!(found[0], found[1], "both or neither: {names:?}");
    found[0]
}

#[tokio::test]
async fn claude_code_on_vixens_tools_is_told_of_skills_and_reads_its_own_worktrees() {
    let fixture = with_skill("skills-claude");
    let (hub, port) = with_hub(&fixture, true).await;
    let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
    let worktree = fixture.wait_for(&id, AgentStatus::Idle).await.agent.worktree;
    let token = hub.token_for(&id);
    assert!(offered(port, &token).await);
    assert!(fixture.log().contains("- house-style (the project's): How code is written here"), "{}", fixture.log());

    std::fs::write(worktree.join(".claude/skills/house-style/SKILL.md"), "Use spaces.").unwrap();
    let read = tool_text(port, &token, "skills_read", json!({ "name": "house-style" })).await;
    assert!(read.contains("Use spaces.") && !read.contains("Use tabs."), "{read}");
    assert!(tool_text(port, &token, "skills_search", json!({ "query": "spaces" })).await.contains("- house-style"));
    let escaped = mcp(port, &token, "tools/call", json!({ "name": "skills_read", "arguments": { "name": "house-style", "file": "../../../README.md" } })).await;
    assert_eq!(escaped["result"]["isError"], true, "{escaped}");
    for mode in ["default", "plan", "acceptEdits"] {
        for tool in TOOLS {
            assert_eq!(crate::hub::HubTools(hub.clone()).decide(&id, mode, tool, &json!({})), Decision::Allow, "{tool} in {mode}");
        }
    }
}

#[tokio::test]
async fn a_runtime_with_skills_of_its_own_is_not_offered_vixens() {
    let fixture = with_skill("skills-own");
    install_codex(&fixture);
    install_gemini(&fixture);
    let (hub, port) = with_hub(&fixture, false).await;
    for choice in [None, Some(codex("")), Some(gemini(""))] {
        let id = fixture.manager.create_with(&fixture.project.id, "Look around", choice.clone(), None).unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::Idle).await;
        let token = hub.token_for(&id);
        assert!(!offered(port, &token).await, "{choice:?}");
        let refused = mcp(port, &token, "tools/call", json!({ "name": "skills_read", "arguments": { "name": "house-style" } })).await;
        assert_eq!(refused["result"]["isError"], true, "{choice:?}: {refused}");
        assert!(!crate::hub::HubTools(hub.clone()).instructions(&id).contains("skills_search"), "{choice:?}");
    }
}

#[tokio::test]
async fn an_agent_in_vixens_engine_reads_a_skill_also_while_it_plans() {
    for mode in ["default", "plan"] {
        let api = MockApi::start(vec![(200, tool_reply("", "skills_read", json!({ "name": "house-style" }))), (200, text_reply("Tabs it is."))]).await;
        let fixture = with_skill(&format!("skills-engine-{mode}"));
        with_hub(&fixture, false).await;
        fixture.manager.set_options(AgentOptions { permission_mode: mode.into(), ..api.options() });
        let choice = ModelChoice { provider: "test".into(), model: "m".into() };
        let id = fixture.manager.create_with(&fixture.project.id, "Tidy up", Some(choice), None).unwrap().agent.id;
        fixture.wait_for(&id, AgentStatus::Idle).await;

        let first = api.request(0);
        for tool in TOOLS {
            assert!(first["tools"].to_string().contains(&format!(r#""name":"{tool}""#)), "{tool} in {mode}");
        }
        assert!(first["messages"][0].to_string().contains("- house-style (the project's)"), "{first}");
        assert!(api.request(1)["messages"].to_string().contains("Use tabs."), "{mode}");
        let entries = fixture.manager.transcript(&id).unwrap();
        assert!(entries.iter().any(|entry| matches!(entry, Entry::Tool { name, summary, .. } if name == "skills_read" && summary == "house-style")), "{entries:?}");
        assert!(!entries.iter().any(|entry| matches!(entry, Entry::Permission { .. })), "without asking");
    }
}

#[tokio::test]
async fn a_side_conversation_reads_the_skills_of_the_task_it_is_beside() {
    for vixen_tools in [false, true] {
        let fixture = with_skill(&format!("skills-side-{vixen_tools}"));
        let (hub, port) = with_hub(&fixture, vixen_tools).await;
        let main = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
        let worktree = fixture.wait_for(&main, AgentStatus::Idle).await.agent.worktree;
        std::fs::write(worktree.join(".claude/skills/house-style/SKILL.md"), "Use spaces.").unwrap();
        let side = fixture.manager.ask_side(&main, "Which style?").unwrap().agent.id;
        fixture.wait_for(&side, AgentStatus::Idle).await;
        let token = hub.token_for(&side);
        assert_eq!(offered(port, &token).await, vixen_tools);
        let told = crate::hub::HubTools(hub.clone()).instructions(&side);
        assert_eq!(told.contains("- house-style (the project's)"), vixen_tools, "{told}");
        if vixen_tools {
            assert!(tool_text(port, &token, "skills_read", json!({ "name": "house-style" })).await.contains("Use spaces."));
        }
    }
}

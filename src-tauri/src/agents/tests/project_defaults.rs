//! What a project picks for its own agents, from the start of a task to its later messages.

use super::*;
use crate::agents::project_defaults::ProjectDefaults;

fn save(fixture: &Fixture, defaults: ProjectDefaults) -> Result<Project, String> {
    fixture.manager.save_project_settings(&fixture.project.id, setup::ProjectSettings { defaults, ..setup::ProjectSettings::default() })
}

/// Another project beside the fixture's, which picks nothing itself.
fn other_project(fixture: &Fixture) -> Project {
    let folder = fixture.test.root.join("other");
    git::run(&fixture.test.root, &["clone", "--quiet", fixture.test.repo.to_str().unwrap(), folder.to_str().unwrap()]).unwrap();
    fixture.manager.add_project(&folder).unwrap()
}

#[tokio::test]
async fn a_projects_agents_start_as_it_picks_and_those_of_other_projects_as_settings_says() {
    let fixture = Fixture::new("project-defaults");
    fixture.manager.set_options(AgentOptions {
        model: Some("sonnet".into()),
        effort: Some("high".into()),
        permission_mode: "auto".into(),
        budget_usd: Some(20.0),
        instructions: "Answer in haiku.".into(),
        ..AgentOptions::default()
    });
    let picks = ProjectDefaults {
        model: Some(claude_code("opus")),
        effort: Some("low".into()),
        permission_mode: Some("acceptEdits".into()),
        agent_budget: Some("5".into()),
        instructions: "Always use pnpm.".into(),
        branch_prefix: Some("shop/".into()),
    };
    save(&fixture, picks).unwrap();

    let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    let log = fixture.log();
    for part in ["--model opus", "--effort low", "--permission-mode acceptEdits", "Answer in haiku.", "Always use pnpm."] {
        assert!(log.contains(part), "{part}: {log}");
    }
    assert_eq!((agent.budget_usd, agent.branch.as_str()), (Some(5.0), "shop/tidy-up"));
    assert_eq!((agent.choice, agent.effort, agent.permission_mode), (None, None, None), "it follows its project, rather than having picked these itself");

    let other = other_project(&fixture);
    let before = fixture.log().len();
    let id = fixture.manager.create(&other.id, "Look around").unwrap().agent.id;
    let agent = fixture.wait_for(&id, AgentStatus::Idle).await.agent;
    let log = fixture.log()[before..].to_string();
    assert!(log.contains("--model sonnet") && log.contains("--effort high") && !log.contains("pnpm"), "{log}");
    assert_eq!((agent.budget_usd, agent.branch.as_str()), (Some(20.0), "vixen/look-around"));
}

#[tokio::test]
async fn an_agents_own_pick_goes_before_its_projects() {
    let fixture = Fixture::new("project-defaults-own");
    save(&fixture, ProjectDefaults { model: Some(claude_code("opus")), effort: Some("low".into()), ..ProjectDefaults::default() }).unwrap();
    let id = fixture.manager.create_with(&fixture.project.id, "Tidy up", Some(claude_code("sonnet")), Some("max".into())).unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    let start = last_start(&fixture.log());
    assert!(start.contains("--model sonnet") && start.contains("--effort max"), "{start}");
}

#[tokio::test]
async fn a_project_whose_provider_went_away_runs_on_the_settings_default_and_says_so() {
    let api = MockApi::start(Vec::new()).await;
    let fixture = Fixture::new("project-defaults-gone");
    let picks = ProjectDefaults { model: Some(ModelChoice { provider: "test".into(), model: "m".into() }), ..ProjectDefaults::default() };
    assert!(save(&fixture, picks.clone()).unwrap_err().contains("isn't available"), "a provider that isn't there can't be picked");
    fixture.manager.set_options(api.options());
    save(&fixture, picks.clone()).unwrap();

    fixture.manager.set_options(AgentOptions { model: Some("sonnet".into()), ..AgentOptions::default() });
    let id = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap().agent.id;
    fixture.wait_for(&id, AgentStatus::Idle).await;
    assert!(last_start(&fixture.log()).contains("--model sonnet"));
    assert!(entry_texts(&fixture.manager.transcript(&id).unwrap()).contains("The model picked in this project's settings is gone"));

    // The rest of the project's settings can still be saved, with the pick as it was.
    let saved = save(&fixture, ProjectDefaults { effort: Some("low".into()), ..picks.clone() }).unwrap();
    assert_eq!(saved.settings.defaults.model, picks.model);
}

#[tokio::test]
async fn a_projects_branch_prefix_git_cant_use_there_is_told_with_where_to_change_it() {
    let fixture = Fixture::new("project-defaults-prefix");
    git::run(&fixture.test.repo, &["branch", "shop"]).unwrap();
    save(&fixture, ProjectDefaults { branch_prefix: Some("shop/".into()), ..ProjectDefaults::default() }).unwrap();
    let error = fixture.manager.create(&fixture.project.id, "Tidy up").unwrap_err();
    assert!(error.contains("in the project's settings"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_a_project_while_its_agents_are_listed_and_the_queue_moves_never_locks_up() {
    let fixture = Fixture::new("project-defaults-locks");
    fixture.manager.set_options(AgentOptions { max_agents: Some(1), ..AgentOptions::default() });
    let busy = fixture.manager.create(&fixture.project.id, "please-ask first").unwrap().agent.id;
    fixture.wait_for(&busy, AgentStatus::NeedsYou).await;
    let waiting = fixture.manager.create(&fixture.project.id, "Second task").unwrap().agent.id;
    std::thread::scope(|scope| {
        for effort in ["low", "high"] {
            let (fixture, manager) = (&fixture, &fixture.manager);
            scope.spawn(move || (0..50).for_each(|_| drop(save(fixture, ProjectDefaults { effort: Some(effort.into()), ..ProjectDefaults::default() }).unwrap())));
            scope.spawn(move || (0..50).for_each(|_| drop(manager.views())));
            scope.spawn(move || (0..50).for_each(|_| manager.start_queued()));
        }
    });
    assert_eq!(fixture.agent(&waiting).agent.status, AgentStatus::Queued, "there's still no room");
}

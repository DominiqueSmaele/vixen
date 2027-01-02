//! What a project picks for its own agents instead of the Settings page: their model, effort,
//! permission mode, spending limit and branch prefix, and instructions on top of the user's.
//!
//! An agent's own pick goes before its project's, and its project's before the Settings page's.
//! Whatever reads one of these for an agent takes it from `AgentManager::options_for`, never
//! from the Settings options, so no place can forget the project.

use super::{AgentManager, AgentOptions, ModelChoice, branches, check_effort, check_permission_mode};
use crate::config::{BUDGETS, MAX_INSTRUCTIONS};
use serde::{Deserialize, Serialize};

/// A project's own defaults. What is `None`, as everything is in older settings, follows the
/// Settings page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(default)]
pub struct ProjectDefaults {
    /// What its agents run on.
    pub model: Option<ModelChoice>,
    /// How hard its agents think: one of `config::EFFORTS`, where empty leaves it to the model.
    pub effort: Option<String>,
    /// What its agents may do without asking: one of `config::PERMISSION_MODES`.
    pub permission_mode: Option<String>,
    /// What each new agent may spend: one of `config::BUDGETS`, where empty is no limit.
    pub agent_budget: Option<String>,
    /// Added to its agents' instructions, after the user's own from the Settings page.
    pub instructions: String,
    /// What its new tasks' branches start with, which may be nothing.
    pub branch_prefix: Option<String>,
}

impl ProjectDefaults {
    /// Reject what the project's settings can't offer. Whether the model's provider is there
    /// is for `AgentOptions::check`.
    pub fn validate(&self) -> Result<(), String> {
        check_effort(self.effort.as_deref())?;
        check_permission_mode(self.permission_mode.as_deref())?;
        if self.agent_budget.as_deref().is_some_and(|budget| !BUDGETS.contains(&budget)) {
            return Err("Pick the project's spending limit from the list.".into());
        }
        if self.instructions.len() > MAX_INSTRUCTIONS {
            return Err("Keep the project's instructions under 10,000 characters.".into());
        }
        self.branch_prefix.as_deref().map_or(Ok(()), branches::check_prefix)
    }

    /// The project's own branch prefix, if it has one git takes.
    pub(super) fn own_prefix(&self) -> Option<&str> {
        self.branch_prefix.as_deref().filter(|prefix| branches::check_prefix(prefix).is_ok())
    }

    /// `options` from the Settings page, with what the project picks for itself. A value this
    /// Vixen doesn't know, such as one a newer Vixen saved, follows the Settings page.
    fn over(&self, mut options: AgentOptions) -> AgentOptions {
        if let Some(choice) = &self.model {
            if options.check(choice).is_ok() {
                options.provider = Some(choice.provider.clone()).filter(|id| !crate::providers::is_claude_code(id));
                options.model = Some(choice.model.clone()).filter(|model| !model.is_empty());
            } else {
                options.project_model_gone = true;
            }
        }
        if let Some(effort) = self.effort.as_ref().filter(|effort| check_effort(Some(effort)).is_ok()) {
            options.effort = Some(effort.clone()).filter(|effort| !effort.is_empty());
        }
        if let Some(mode) = self.permission_mode.as_ref().filter(|mode| check_permission_mode(Some(mode)).is_ok()) {
            options.permission_mode.clone_from(mode);
        }
        if let Some(budget) = self.agent_budget.as_deref().filter(|budget| BUDGETS.contains(budget)) {
            options.budget_usd = budget.parse().ok();
        }
        if let Some(prefix) = self.own_prefix() {
            options.branch_prefix = prefix.to_string();
        }
        let own = self.instructions.trim();
        if !own.is_empty() {
            let users = options.instructions.trim();
            options.instructions = if users.is_empty() { own.to_string() } else { format!("{users}\n\nFor this project:\n{own}") };
        }
        options
    }
}

impl AgentManager {
    /// How agents of project `id` start: as the Settings page says, but for what the project
    /// picks itself. Takes the `projects` and `options` locks one after the other, so it may be
    /// called while holding `agents`.
    pub(super) fn options_for(&self, id: &str) -> AgentOptions {
        let defaults = self.projects.lock().unwrap().iter().find(|project| project.id == id).map(|project| project.settings.defaults.clone());
        let options = self.options.lock().unwrap().clone();
        match defaults {
            Some(defaults) => defaults.over(options),
            None => options,
        }
    }

    /// `options_for` the project of agent `id`. Never called while holding `agents`.
    pub(super) fn options_of(&self, id: &str) -> AgentOptions {
        self.options_for(&self.with_agent(id, |saved| saved.agent.project_id.clone()).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> AgentOptions {
        AgentOptions {
            model: Some("sonnet".into()),
            effort: Some("high".into()),
            permission_mode: "auto".into(),
            budget_usd: Some(20.0),
            instructions: "Be brief.".into(),
            branch_prefix: "ann/".into(),
            ..AgentOptions::default()
        }
    }

    #[test]
    fn a_project_that_picks_nothing_follows_the_settings_page() {
        assert_eq!(ProjectDefaults::default().over(settings()), settings());
    }

    #[test]
    fn a_projects_picks_go_before_the_settings_page_also_when_they_are_empty() {
        let opus = ModelChoice { provider: "claude_code".into(), model: "opus".into() };
        let picks = ProjectDefaults {
            model: Some(opus),
            effort: Some("low".into()),
            permission_mode: Some("plan".into()),
            agent_budget: Some("5".into()),
            instructions: "Use pnpm.".into(),
            branch_prefix: Some("shop/".into()),
        };
        picks.validate().unwrap();
        let options = picks.over(settings());
        assert_eq!((options.provider, options.model.as_deref(), options.effort.as_deref()), (None, Some("opus"), Some("low")));
        assert_eq!((options.permission_mode.as_str(), options.budget_usd, options.branch_prefix.as_str()), ("plan", Some(5.0), "shop/"));
        assert_eq!(options.instructions, "Be brief.\n\nFor this project:\nUse pnpm.");

        let none = ProjectDefaults {
            model: Some(ModelChoice { provider: "codex".into(), model: String::new() }),
            effort: Some(String::new()),
            agent_budget: Some(String::new()),
            branch_prefix: Some(String::new()),
            ..ProjectDefaults::default()
        };
        none.validate().unwrap();
        let options = none.over(settings());
        assert_eq!((options.provider.as_deref(), options.model, options.effort), (Some("codex"), None, None));
        assert_eq!((options.budget_usd, options.branch_prefix.as_str()), (None, ""));
    }

    #[test]
    fn picks_this_vixen_cant_use_follow_the_settings_page() {
        let picks = ProjectDefaults {
            model: Some(ModelChoice { provider: "gone".into(), model: "gpt-5".into() }),
            effort: Some("hyper".into()),
            permission_mode: Some("--yolo".into()),
            agent_budget: Some("-1".into()),
            instructions: String::new(),
            branch_prefix: Some("../".into()),
        };
        assert_eq!(picks.over(settings()), AgentOptions { project_model_gone: true, ..settings() });
    }

    #[test]
    fn a_project_on_a_cli_that_was_removed_follows_the_settings_page() {
        let picks = ProjectDefaults { model: Some(ModelChoice { provider: "codex".into(), model: String::new() }), ..ProjectDefaults::default() };
        let removed = || AgentOptions { removed_clis: vec!["codex".into()], ..settings() };
        assert_eq!(picks.over(removed()), AgentOptions { project_model_gone: true, ..removed() });
    }

    #[test]
    fn values_the_project_settings_cant_offer_are_refused() {
        let refused = [
            ProjectDefaults { effort: Some("hyper".into()), ..ProjectDefaults::default() },
            ProjectDefaults { permission_mode: Some("--yolo".into()), ..ProjectDefaults::default() },
            ProjectDefaults { agent_budget: Some("inf".into()), ..ProjectDefaults::default() },
            ProjectDefaults { instructions: "x".repeat(MAX_INSTRUCTIONS + 1), ..ProjectDefaults::default() },
            ProjectDefaults { branch_prefix: Some("-x/".into()), ..ProjectDefaults::default() },
        ];
        for picks in refused {
            assert!(picks.validate().is_err(), "{picks:?}");
        }
    }

    #[test]
    fn projects_saved_before_they_had_defaults_follow_the_settings_page() {
        let old = r#"{"id":"p1","name":"shop","path":"/code/shop","base_branch":"main","settings":{"copy_files":[".env"],"merge_method":"squash"}}"#;
        let old: super::super::Project = serde_json::from_str(old).unwrap();
        assert_eq!(old.settings.defaults, ProjectDefaults::default());
        assert_eq!(old.settings.merge_method, "squash");
        assert!(old.settings.languages.is_empty(), "and every language is as it was");
        old.settings.validate().unwrap();
        let some: ProjectDefaults = serde_json::from_str(r#"{"effort":"low"}"#).unwrap();
        assert_eq!(some, ProjectDefaults { effort: Some("low".into()), ..ProjectDefaults::default() });
    }
}

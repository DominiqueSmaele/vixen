//! Making an agent's worktree ready: created on its branch, files copied in, an environment of its
//! own and the project's setup scripts run; and the teardown scripts before it goes away.

use std::path::Path;

use super::environment::{AgentEnv, Created};
use super::setup::ProjectSettings;
use super::stream::{Entry, Event};
use super::{AgentManager, AgentStatus, DATABASE_TRIES, Project, archive, branches, environment, existing_branch, fork, git, new_token, setup, starting_point};
use serde_json::json;

impl AgentManager {
    pub(super) async fn prepare(&self, id: &str, project: &Project) -> Result<(), String> {
        self.prepare_worktree(id, project, archive::Branch::New, None).await
    }

    /// A fork's worktree: on a new branch, with the files of its source's snapshot.
    pub(super) async fn prepare_from(&self, id: &str, project: &Project, fork: Option<fork::Start>) -> Result<(), String> {
        self.prepare_worktree(id, project, archive::Branch::New, fork).await
    }

    /// Make the agent's worktree, on a new branch or on the branch it has already, and set it
    /// up: files copied, its own environment, the setup scripts. A fork's new branch starts
    /// with the files of its source's snapshot.
    pub(super) async fn prepare_worktree(&self, id: &str, project: &Project, branch_from: archive::Branch, fork: Option<fork::Start>) -> Result<(), String> {
        let on_its_branch = branch_from != archive::Branch::New;
        let (worktree, branch, base, start_from, existing) = self.with_agent(id, |saved| {
            let agent = &saved.agent;
            (agent.worktree.clone(), agent.branch.clone(), agent.base_branch.clone(), agent.start_from.clone(), agent.existing_branch)
        })?;
        let repo = project.path.clone();
        let settings = project.settings.clone();
        let target = worktree.clone();
        let own_branch = (!existing).then(|| branch.clone());
        let agent_id = id.to_string();
        let pull_base = self.options.lock().unwrap().pull_base;
        // A worker's base is its lead's branch, also when that was there before the lead.
        let base_is_vixens = branches::is_vixens(&base, &self.task_branches(&project.id)) || self.with_agent(id, |saved| saved.agent.parent_id.is_some())?;
        let (commit, copied, notice) = tokio::task::spawn_blocking(move || -> Result<_, String> {
            let (commit, notice) = match (branch_from, fork) {
                (archive::Branch::Existing { work, leftover }, _) => archive::bring_back_files(&repo, &target, &branch, &agent_id, work.as_deref(), leftover)?,
                (archive::Branch::New, Some(fork)) => {
                    fork::create_worktree(&repo, &target, &branch, &fork.snapshot)?;
                    (fork.base_commit, None)
                }
                (archive::Branch::New, None) if existing => (existing_branch::create_worktree(&repo, &target, &branch, &base, start_from.as_deref(), pull_base)?, None),
                // A lead's branch is Vixen's own: its team starts from it as it is.
                (archive::Branch::New, None) if start_from.is_none() && base_is_vixens => (git::create_worktree(&repo, &target, &branch, &base)?, None),
                (archive::Branch::New, None) => {
                    let (start, text) = starting_point(&repo, &base, start_from.as_deref(), pull_base);
                    let note = text.map(|text| Entry::Notice { text, is_error: false });
                    (git::create_worktree(&repo, &target, &branch, &start)?, note)
                }
            };
            Ok((commit, setup::copy(&repo, &target, &settings), notice))
        })
        .await
        .map_err(|e| e.to_string())??;
        if on_its_branch {
            // From here on its worktree holds its work, whatever happens to the rest of the setup.
            let _ = self.update(id, |saved| {
                if let Some(restoring) = &mut saved.agent.restoring {
                    restoring.files_back = true;
                }
            });
        }
        if let Some(notice) = notice
            && let Ok(index) = self.update(id, |saved| saved.transcript.push(notice))
        {
            self.emit_entry(id, index);
        }
        if self.agent(id).is_err() {
            return Err(self.undo_discarded_setup(&project.path, &worktree, own_branch.as_deref(), None).await);
        }
        let copied = copied?;

        // One from a setup that stopped part-way: a new one takes its place.
        self.release(id).await;
        let (env, problems) = self.give_environment(id, &worktree, &project.settings).await;
        let index = self.update(id, |saved| {
            // The agent reports resolved paths (/private/var, not /var); match them in summaries.
            if let Ok(resolved) = std::fs::canonicalize(&saved.agent.worktree) {
                saved.agent.worktree = resolved;
            }
            // On its own branch, its work still counts from where it branched off.
            if !on_its_branch || saved.agent.base_commit.is_empty() {
                saved.agent.base_commit = commit;
            }
            saved.agent.env = env.clone();
            let copied = if copied.is_empty() { String::new() } else { format!(" Copied {} from the project.", copied.join(", ")) };
            let mut given = Vec::new();
            if let Some(url) = env.url() {
                given.push(format!("the address {url} for its app"));
            }
            if let Some(database) = &env.database {
                given.push(format!("its own database {}", database.name));
            }
            let given = if given.is_empty() { String::new() } else { format!(" It gets {}.", given.join(" and ")) };
            saved.transcript.push(Entry::Notice { text: format!("Working on branch {} in its own worktree.{copied}{given}", saved.agent.branch), is_error: false })
        });
        // Discarded while its database was made: the discard couldn't see it yet.
        let Ok(index) = index else {
            return Err(self.undo_discarded_setup(&project.path, &worktree, own_branch.as_deref(), env.database).await);
        };
        self.emit_entry(id, index);
        for problem in problems {
            let index = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: problem, is_error: true }))?;
            self.emit_entry(id, index);
        }

        self.run_setup_scripts(id, &worktree, project).await?;
        // An agent that was only looking is set up in the middle of its turn, and keeps its status.
        self.update(id, |saved| {
            if saved.agent.status == AgentStatus::Preparing {
                saved.agent.status = AgentStatus::Working;
            }
        })?;
        if let Some(manager) = self.this.upgrade() {
            manager.auto_start_dev_server(id);
        }
        Ok(())
    }

    /// The task was discarded while its worktree was being set up, so the discard couldn't
    /// remove what setup made after it: remove it now, with `branch` when it was made for the
    /// task. Returns why setup stopped.
    pub(super) async fn undo_discarded_setup(&self, repo: &Path, worktree: &Path, branch: Option<&str>, database: Option<environment::Database>) -> String {
        if let Some(database) = database {
            let _ = self.host.drop_database(&database).await;
        }
        let (repo, worktree, branch) = (repo.to_path_buf(), worktree.to_path_buf(), branch.map(str::to_string));
        let _ = tokio::task::spawn_blocking(move || match branch {
            Some(branch) => git::remove_worktree(&repo, &worktree, &branch),
            None => git::remove_worktree_folder(&repo, &worktree),
        })
        .await;
        "That agent no longer exists.".into()
    }

    /// Give the agent's app a port, its own database and mail username, in the worktree's `.env`.
    /// Returns what it was given, and what went wrong on the way (the agent starts anyway).
    pub(super) async fn give_environment(&self, id: &str, worktree: &Path, settings: &ProjectSettings) -> (AgentEnv, Vec<String>) {
        let slug = self.with_agent(id, |saved| branches::slug(&saved.agent.branch).to_string()).unwrap_or_default();
        // Chosen and held on the agent under one lock, before anything waits: agents set up at
        // the same time would otherwise all find the same port and Redis database free.
        let (port, redis_db) = {
            let mut agents = self.agents.lock().unwrap();
            let others = || agents.iter().filter(|(other, _)| other.as_str() != id).map(|(_, saved)| &saved.agent.env);
            let taken: Vec<u16> = others().filter_map(|env| env.port).collect();
            let redis_taken: Vec<u8> = others().filter_map(|env| env.redis_db).collect();
            let port = environment::free_port(&taken);
            // Redis has databases 0 to 15; 0 stays the main checkout's.
            let redis_db = (1..=15).find(|number| !redis_taken.contains(number));
            if let Some(saved) = agents.get_mut(id) {
                saved.agent.env.port = port;
                saved.agent.env.redis_db = redis_db;
            }
            (port, redis_db)
        };
        let mut env = AgentEnv { port, ..AgentEnv::default() };
        let mut problems = Vec::new();
        let env_file = worktree.join(".env");
        let Ok(text) = std::fs::read_to_string(&env_file) else { return (env, problems) };

        let smtp_port = self.host.smtp_port();
        let plan_with = |database_try| {
            environment::plan(&environment::Inputs {
                env: &text,
                slug: &slug,
                port: env.port.unwrap_or(environment::FIRST_PORT),
                smtp_port,
                own_database: settings.own_database,
                database_try,
                redis_db,
            })
        };
        // The plan that names the database it got, so every key in the `.env` agrees with it.
        let mut plan = plan_with(1);
        let mut database_try = 1;
        while let Some(database) = plan.database.take() {
            let error = match self.host.create_database(&database).await {
                Ok(Created::Made) => {
                    env.database = Some(database);
                    break;
                }
                Ok(Created::Taken) if database_try < DATABASE_TRIES => {
                    database_try += 1;
                    plan = plan_with(database_try);
                    continue;
                }
                Ok(Created::Taken) => format!("“{}” and the names before it are taken. Delete the databases you no longer need in Services.", database.name),
                Err(error) => error,
            };
            plan.changes.retain(|(_, value)| !value.contains(&database.name));
            problems.push(format!("Couldn't give this agent its own database, so it shares the project's: {error}"));
        }
        if env.port.is_none() {
            // Without a port of its own the app keeps its usual address.
            let address_keys: Vec<String> =
                plan.changes.iter().filter(|(_, value)| value.starts_with("http://127.0.0.1:") || value.parse::<u16>().is_ok()).map(|(key, _)| key.clone()).collect();
            plan.changes.retain(|(key, _)| !address_keys.contains(key));
        }
        // Apps that take webhooks read their address from here; Vixen keeps it up to date while
        // the tunnel is on. The .env copied from the project's checkout may hold the project's
        // own address, which would send the agent's webhooks to the user's app: it's emptied.
        let webhook_url = env.port.and_then(|_| self.host.webhook_url(id));
        let inherited = environment::parse(&text).into_iter().any(|(key, value)| key == crate::webhooks::ENV_KEY && !value.is_empty());
        if webhook_url.is_some() || inherited {
            plan.changes.push((crate::webhooks::ENV_KEY.to_string(), webhook_url.unwrap_or_default()));
        }
        env.mail_user = plan.mail_user;
        env.redis_db = plan.redis_db;
        let folder = worktree.to_path_buf();
        env.env_in_git = tokio::task::spawn_blocking(move || git::run(&folder, &["ls-files", "--error-unmatch", "--", ".env"]).is_ok()).await.unwrap_or(false);
        if env.env_in_git {
            env.changed = plan.changes.into_iter().filter(|(key, _)| key != crate::webhooks::ENV_KEY).collect();
        } else if !plan.changes.is_empty() {
            if let Err(error) = std::fs::write(&env_file, environment::apply(&text, &plan.changes)) {
                problems.push(format!("Couldn't change the worktree's .env: {error}"));
            } else {
                // The webhook address changes with every tunnel start, so it isn't recorded
                // as something set once: the environment tool shows the current one.
                env.changed = plan.changes.into_iter().filter(|(key, _)| key != crate::webhooks::ENV_KEY).collect();
            }
        }
        (env, problems)
    }

    /// Run the project's setup steps, then the project's own `.vixen/setup.sh`, in the worktree.
    pub(super) async fn run_setup_scripts(&self, id: &str, worktree: &Path, project: &Project) -> Result<(), String> {
        let scripts = setup::scripts("Project setup", &project.settings.setup_script, &project.path, setup::REPO_SCRIPT);
        if scripts.is_empty() {
            return Ok(());
        }
        let variables = self.script_env(id)?;
        for (n, (name, script, file)) in scripts.into_iter().enumerate() {
            let timeout = self.options.lock().unwrap().script_timeout;
            let call = format!("setup-{n}");
            self.handle_event(id, Event::ToolUse { id: call.clone(), name: "Setup".into(), input: json!({ "name": name, "command": script }) });
            let run = setup::run_script(&script, file, worktree, &variables, timeout).await;
            self.handle_event(id, Event::ToolResult { tool_use_id: call, output: run.output, is_error: !run.ok });
            if !run.ok {
                let index = self
                    .update(id, |saved| saved.transcript.push(Entry::Notice { text: format!("{name} failed. The agent starts anyway; it can look into it."), is_error: true }))?;
                self.emit_entry(id, index);
            }
        }
        Ok(())
    }

    /// Run the project's teardown steps, then the project's own `.vixen/teardown.sh`, in the
    /// agent's worktree before it goes away, with the environment setup had. Their output shows
    /// in the conversation. One that fails doesn't stop the cleanup: the sentence returned says so.
    pub(super) async fn run_teardown_scripts(&self, id: &str) -> Option<String> {
        let (worktree, base_commit, looking, project_id) =
            self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.base_commit.clone(), saved.agent.looking, saved.agent.project_id.clone())).ok()?;
        if base_commit.is_empty() || looking || !worktree.is_dir() {
            return None;
        }
        let project = self.project(&project_id).ok()?;
        let scripts = setup::scripts("Project teardown", &project.settings.teardown_script, &project.path, setup::REPO_TEARDOWN);
        if scripts.is_empty() {
            return None;
        }
        let variables = match self.script_env(id) {
            Ok(variables) => variables,
            Err(error) => return Some(format!("The teardown didn't run: {error}")),
        };
        let mut failed = Vec::new();
        for (n, (name, script, file)) in scripts.into_iter().enumerate() {
            let call = format!("teardown-{n}-{}", new_token());
            self.log_event(id, &Event::ToolUse { id: call.clone(), name: "Teardown".into(), input: json!({ "name": name, "command": script }) });
            let run = setup::run_script(&script, file, &worktree, &variables, setup::TEARDOWN_TIMEOUT).await;
            self.log_event(id, &Event::ToolResult { tool_use_id: call, output: run.output.clone(), is_error: !run.ok });
            if !run.ok {
                // What it said last says more than its exit code, which `run_script` adds at the end.
                let said = run.output.lines().map(str::trim).rev().find(|line| !line.is_empty() && !line.starts_with("Exit code "));
                failed.push(match said {
                    Some(said) => format!("{name} failed: “{said}”."),
                    None => format!("{name} failed."),
                });
            }
        }
        if failed.is_empty() {
            return None;
        }
        let warning = format!("{} The worktree was cleaned up anyway.", failed.join(" "));
        if let Ok(index) = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: warning.clone(), is_error: true })) {
            self.emit_entry(id, index);
        }
        Some(warning)
    }
}

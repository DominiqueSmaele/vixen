//! An agent's run: starting its process or engine, keeping its conversation and status up with
//! what it says, and what follows when its turn or process ends.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use super::stream::{Entry, Event, Tokens};
use super::unanswered::Unanswered;
use super::{
    ASK_ABOUT_SEARCHES, AgentManager, AgentStatus, CAREFUL_PROMPT, COMPACT_RESERVE, COMPACT_VARIABLE, MCP_IDLE_MS, MCP_IDLE_VARIABLE, MCP_TIMEOUT_MS, MCP_TIMEOUT_VARIABLE,
    ModelChoice, OWN_SEARCH, OWN_SEARCH_PROMPT, Role, Running, Runtime, STDERR_LINES, VIXEN_TOOLS_PROMPT, VixenTools, changes_unknown_files, claude_costs, cli, cli_updates,
    commands, environment_prompt, existing_branch, forget_process, looking_prompt, mcp_file, new_id, new_token, plan, projects, remember_process, side, stream, system_prompt,
    total_limit,
};
use crate::config::Alert;
use crate::engine;
use crate::engine::Input;
use crate::engine::rules::{Rules, Ruling};
use crate::engine::tools::{Decision, Toolbox};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

impl AgentManager {
    /// Start the agent's process, unless it runs already: two callers at once (the user's message
    /// and a worker's report, say) start it once, and the second waits for the first. While
    /// its CLI updates, it doesn't start: use `start_then`, which starts it after.
    pub(super) fn start(self: &Arc<Self>, id: &str) -> Result<cli_updates::Started, String> {
        let gate = self.start_gates.lock().unwrap().entry(id.to_string()).or_default().clone();
        let _starting = gate.lock().unwrap();
        if self.running.lock().unwrap().contains_key(id) {
            return Ok(cli_updates::Started::Now);
        }
        self.start_run(id)
    }

    /// Start the agent on its model: in Claude Code, or in the engine for any other provider.
    pub(super) fn start_run(self: &Arc<Self>, id: &str) -> Result<cli_updates::Started, String> {
        // Tauri runs plain commands, such as a review or a follow-up, on its main thread,
        // outside the async runtime; the process and its readers need to be inside it.
        let runtime = tauri::async_runtime::handle();
        let _inside = tokio::runtime::Handle::try_current().is_err().then(|| runtime.inner().enter());
        let agent_now = self.agent(id)?;
        let role = agent_now.role;
        let (worktree, session_id, session_runtime, branch, base, choice, own_effort, own_mode, env) = self.with_agent(id, |saved| {
            let agent = &saved.agent;
            (
                agent.worktree.clone(),
                agent.session_id.clone(),
                agent.session_runtime,
                agent.branch.clone(),
                agent.base_branch.clone(),
                agent.choice.clone(),
                agent.effort.clone(),
                agent.permission_mode.clone(),
                agent.env.clone(),
            )
        })?;

        let options = self.options_for(&agent_now.project_id);
        // Its approval may merge the task, so it only counts from the model picked for it.
        if role == Role::Reviewer && options.resolve(choice.as_ref()).2 {
            return Err("The provider this reviewer was started on is gone or switched off. Check it on the Settings page, then review again.".into());
        }
        // Before anything else, so an agent that waits for its CLI's update starts afresh after.
        let cli = cli_updates::cli_of(options.runtime(choice.as_ref()));
        let lease = match cli {
            Some(cli) => match self.coding_tools.try_use(cli.program) {
                Some(lease) => Some(lease),
                None => return Ok(cli_updates::Started::AfterUpdate(cli)),
            },
            None => None,
        };
        let (endpoint, model, fell_back) = options.resolve(choice.as_ref());
        if fell_back {
            let text = if options.project_model_gone {
                "The model picked in this project's settings is gone or switched off, so the agent runs on your default model from Settings."
            } else {
                "The provider this agent was started on is gone or switched off, so it continues on your default model."
            };
            let index = self.update(id, |saved| saved.transcript.push(Entry::Notice { text: text.into(), is_error: false }))?;
            self.emit_entry(id, index);
        }
        let effort = match own_effort {
            Some(effort) => (!effort.is_empty()).then_some(effort),
            None => options.effort.clone(),
        };
        let permission_mode = own_mode.unwrap_or_else(|| options.permission_mode.clone());
        // A side conversation reads its task's files where they are, and has no plan to make.
        let side = self.side_folder(&agent_now);
        let permission_mode = if side.is_some() { plan::mode_after_plan(&permission_mode).to_string() } else { permission_mode };
        let tools = self.tools.get().cloned();
        // An agent that is only looking reads the project in place, from the empty folder its
        // worktree will be in; Claude Code keeps its conversation by that folder.
        let looking = agent_now.looking;
        let project = self.project(&agent_now.project_id)?;
        let root = side.clone().unwrap_or_else(|| if looking { project.path.clone() } else { worktree.clone() });
        if looking {
            std::fs::create_dir_all(&worktree).map_err(|e| format!("Couldn't make the folder for the agent's worktree, {}: {e}", worktree.display()))?;
        }
        let mut instructions = match (project.scratch, looking) {
            _ if side.is_some() => side::prompt(&root, &options.instructions),
            (true, _) => projects::scratch_prompt(&worktree, looking, &options.instructions),
            (false, true) => looking_prompt(&project.path, &worktree, &base, &options.instructions),
            (false, false) => system_prompt(&worktree, &branch, &base, &options.instructions),
        };
        instructions.push_str(&environment_prompt(&env, &worktree));
        if role != Role::Reviewer && side.is_none() {
            instructions.push_str(CAREFUL_PROMPT);
        }
        if agent_now.existing_branch {
            instructions.push_str(existing_branch::PROMPT);
        }
        instructions.push_str(&self.team_prompt(&agent_now));
        if let Some(tools) = &tools {
            instructions.push_str(&tools.instructions(id));
        }
        let runtime = if endpoint.is_some() { Runtime::Engine } else { options.cli(choice.as_ref()) };
        // Read once, so the whole run is on one account.
        let account = agent_now.claude_account.clone().filter(|_| runtime == Runtime::ClaudeCode);
        let launch = self.launch_on(account.as_deref())?;
        // A conversation another CLI kept can't go on in this one: it starts afresh.
        let session_id = session_id.filter(|_| session_runtime.unwrap_or(Runtime::ClaudeCode) == runtime);
        if matches!(runtime, Runtime::Codex | Runtime::Gemini) {
            if permission_mode == engine::plan::PLAN {
                instructions.push_str(engine::plan::PLAN_PROMPT);
            }
            let read_only = role == Role::Reviewer || side.is_some();
            let writable = cli::git_folder(&worktree).into_iter().collect();
            let mcp = tools.as_ref().and_then(|tools| tools.mcp(id, &permission_mode));
            let fork = agent_now.session_fork.clone().filter(|_| session_id.is_some());
            let setup = cli::Setup {
                session: session_id,
                cwd: worktree,
                model,
                effort,
                instructions,
                permission_mode,
                read_only,
                writable,
                mcp,
                fork,
                compact_at: options.compact_at,
                side,
                attachments: self.attachments_dir(id),
            };
            let lease = lease.expect("an agent in a CLI took a lease on it above");
            if runtime == Runtime::Codex { self.start_codex(id, setup, lease) } else { self.start_gemini(id, setup, lease) }?;
            return Ok(cli_updates::Started::Now);
        }
        if runtime == Runtime::ClaudeCode {
            self.update(id, |saved| {
                saved.agent.session_runtime = Some(Runtime::ClaudeCode);
                // A new conversation: what an earlier one cost can't be in its totals.
                if session_id.is_none() {
                    saved.claude_total = Some(claude_costs::SessionTotal::default());
                }
            })?;
        }
        // Only Claude Code agents choose; the engine always runs Vixen's tools itself.
        let mut env = side::environment(&launch.env, side.is_some());
        for (key, value) in self.env_beside_git(id) {
            env.retain(|(known, _)| *known != key);
            env.push((key, value));
        }
        for (key, value) in self.certificate_variables(id, &env) {
            env.retain(|(known, _)| *known != key);
            env.push((key, value));
        }
        let env = self.language_env(&project, &root, env)?;
        let vixen = (endpoint.is_none() && options.vixen_tools && tools.is_some()).then(|| {
            Arc::new(VixenTools {
                toolbox: Toolbox::new(root.clone(), env.clone(), options.search.clone())
                    .with_browser(tools.as_ref().and_then(|tools| tools.browser()))
                    .with_attachments(self.attachments_dir(id))
                    .sandboxed(options.sandbox),
                permission_mode: permission_mode.clone(),
                read_only: role == Role::Reviewer || side.is_some(),
                model: model.clone(),
                subagent_models: if options.subagents_pick_model { crate::hub::research_models() } else { Vec::new() },
                looking,
            })
        });
        let own_search = vixen.as_ref().is_some_and(|vixen| vixen.searches_with_claude_code());
        if vixen.is_some() {
            instructions.push_str(VIXEN_TOOLS_PROMPT);
        }
        if own_search {
            instructions.push_str(OWN_SEARCH_PROMPT);
        }
        if permission_mode == engine::plan::PLAN {
            instructions.push_str(engine::plan::PLAN_PROMPT);
        }

        if let Some(endpoint) = endpoint {
            let setup = engine::Setup {
                endpoint: endpoint.clone(),
                model: model.ok_or("Pick a model for this agent on the Settings page.")?,
                effort,
                permission_mode: permission_mode.clone(),
                instructions,
                root,
                env,
                search: options.search.clone(),
                history_file: self.history_file(id),
                attachments: self.attachments_dir(id),
                subagent_models: if options.subagents_pick_model { endpoint.models.clone() } else { Vec::new() },
                extras: tools.as_ref().and_then(|tools| tools.extras(id)),
                browser: tools.as_ref().and_then(|tools| tools.browser()),
                read_only: role == Role::Reviewer || side.is_some(),
                side: side.is_some(),
                sandbox: options.sandbox,
                rules: self.rules_source(id),
                budget_left: self.budget_source(id),
                over_limit: self.total_source(),
                compact_at: options.compact_at,
                set_up: looking.then(|| self.set_up_source(id)),
            };
            self.start_engine(id, setup, side, choice);
            return Ok(cli_updates::Started::Now);
        }

        let mut command = super::languages::cli_command(&launch.claude, &launch.env, &env);
        // On Vixen's tools, Claude Code asks Vixen about every call and Vixen applies the agent's
        // mode. So it does on Claude Code's own tools while the agent is only looking, so that
        // Vixen hears of its first change, and in Allow all, which Vixen answers itself rather
        // than leave the project's Never allow rules to Claude Code's bypass mode.
        let mode_by_vixen = ((looking || permission_mode == engine::tools::ALLOW_ALL) && vixen.is_none()).then(|| permission_mode.clone());
        let claude_mode = plan::claude_code_mode(&permission_mode, vixen.is_some(), mode_by_vixen.is_some());
        let planning = plan::Planner::for_claude_code(&permission_mode, vixen.is_some());
        // Partial messages show the text and thinking as they're written.
        command.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]).args([
            "--permission-mode",
            claude_mode,
            "--permission-prompt-tool",
            "stdio",
        ]);
        if let Some(model) = &model {
            command.args(["--model", model]);
        }
        if let Some(effort) = &effort {
            command.args(["--effort", effort]);
        }
        if let Some(session_id) = &session_id {
            command.args(["--resume", session_id]);
            // A fork resumes its source's conversation as a new one, cut where it was forked.
            if let Some(fork) = &agent_now.session_fork {
                command.arg("--fork-session");
                if let Some(message) = &fork.after {
                    command.args(["--resume-session-at", message]);
                }
            }
        }
        if let Some(left) = (self.budget_source(id))() {
            command.args(["--max-budget-usd", &format!("{:.2}", left.max(0.01))]);
        }
        // On its own tools, Claude Code applies the project's rules itself, as well as Vixen
        // applying them to what it asks about. While the agent is only looking, it asks first;
        // so it does while planning, for Vixen to refuse its changes before the rules allow them.
        let rules = if vixen.is_none() { self.rules_for(id).map(|(rules, _)| rules).unwrap_or_default() } else { Rules::default() };
        let mut allowed_tools = if mode_by_vixen.is_some() || planning.is_some() { Vec::new() } else { Rules::for_claude_code(&rules.allow) };
        let mut denied_tools = Rules::for_claude_code(&rules.deny);
        let mut mcp_file = None;
        if let Some((config, allowed)) = tools.as_ref().and_then(|tools| tools.claude_code(id, &permission_mode)) {
            if vixen.is_some() {
                // None of Claude Code's own tools, but for its web search when Vixen has none, and
                // no MCP servers but Vixen's.
                if own_search {
                    command.args(["--tools", OWN_SEARCH, "--settings", ASK_ABOUT_SEARCHES]);
                } else {
                    command.args(["--tools", ""]);
                }
                command.arg("--strict-mcp-config");
            } else {
                allowed_tools.extend(allowed);
            }
            // A file, not the JSON: it holds the agent's token, and every process sees arguments.
            let file = mcp_file::McpConfigFile::write(&self.data_dir, id, &config)?;
            command.arg("--mcp-config").arg(file.path());
            mcp_file = Some(file);
        }
        if side.is_some() {
            // The user's settings may allow commands, run hooks or start MCP servers, which Vixen
            // would never hear of.
            command.args(["--setting-sources", ""]);
            if vixen.is_none() {
                command.arg("--strict-mcp-config");
            }
        }
        if (role == Role::Reviewer || side.is_some()) && vixen.is_none() {
            // It shares the author's worktree: it looks and runs things, but doesn't edit.
            denied_tools.extend(["Edit", "Write", "NotebookEdit", "MultiEdit"].map(String::from));
        }
        if vixen.is_none() {
            // Its own tools ask about every file outside its folder. What the user attached it
            // may read, also while it only looks or plans, and never change.
            let attached = format!("(/{}/**)", self.attachments_dir(id).display());
            allowed_tools.push(format!("Read{attached}"));
            denied_tools.push(format!("Edit{attached}"));
        }
        if !allowed_tools.is_empty() {
            command.arg(format!("--allowedTools={}", allowed_tools.join(",")));
        }
        if !denied_tools.is_empty() {
            command.arg(format!("--disallowedTools={}", denied_tools.join(",")));
        }
        // Last: it runs over several lines.
        command.args(["--append-system-prompt", &instructions]);
        let mut child = command
            .current_dir(&worktree)
            .env_clear()
            .envs(env)
            .env(MCP_TIMEOUT_VARIABLE, MCP_TIMEOUT_MS)
            .env(MCP_IDLE_VARIABLE, MCP_IDLE_MS)
            .env(COMPACT_VARIABLE, (options.compact_at + COMPACT_RESERVE).to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Couldn't start Claude Code ({}): {e}", launch.claude.display()))?;

        let pid = child.id().unwrap_or_default();
        remember_process(&self.data_dir, id, pid);
        let mut stdin = child.stdin.take().ok_or("No stdin")?;
        let stdout = child.stdout.take().ok_or("No stdout")?;
        let stderr = child.stderr.take().ok_or("No stderr")?;

        let (input, mut queue) = mpsc::unbounded_channel::<Input>();
        // Woken when the conversation was summarized: how full it is then, no reply may say.
        let summarized = Arc::new(tokio::sync::Notify::new());
        let ask_context = summarized.clone();
        let unanswered = Arc::new(Mutex::new(Unanswered::default()));
        let (sending, manager, agent) = (unanswered.clone(), Arc::downgrade(self), id.to_string());
        tauri::async_runtime::spawn(async move {
            loop {
                let input = tokio::select! {
                    input = queue.recv() => match input {
                        Some(input) => Some(input),
                        None => break,
                    },
                    () = ask_context.notified() => None,
                };
                let line = match input {
                    None => stream::context_request(&new_id()),
                    // Asked after the message, which must never wait for it.
                    Some(Input::User(message)) => format!("{}\n{}", stream::user_message(&message, &sending.lock().unwrap().sent()), stream::context_request(&new_id())),
                    Some(Input::Permission { request_id, allow, input }) => stream::permission_response(&request_id, allow, &input),
                    Some(Input::Refuse { request_id, message }) => stream::refusal_response(&request_id, &message),
                    // Also switched over the control protocol, for versions that go back to the
                    // mode from before planning when a plan is approved.
                    Some(Input::ApprovePlan { request_id, input, mode }) => {
                        format!("{}\n{}", stream::plan_approval(&request_id, &input, &mode), stream::permission_mode_request(&new_id(), &mode))
                    }
                    // Asked after it as after a message: the chat is emptier once it's done.
                    Some(Input::Compact { instructions }) => {
                        let message = format!("/{} {instructions}", commands::COMPACT).into();
                        format!("{}\n{}", stream::user_message(&message, &sending.lock().unwrap().sent()), stream::context_request(&new_id()))
                    }
                    // Stopped by the user, it doesn't start on a message that still waits either.
                    Some(Input::Interrupt) => stream::interrupt_request(&new_id(), manager.upgrade().is_some_and(|manager| manager.is_stopped_by_user(&agent))),
                };
                if stdin.write_all(format!("{line}\n").as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
        let tail = stderr_tail.clone();
        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut tail = tail.lock().unwrap();
                tail.push_back(line);
                if tail.len() > STDERR_LINES {
                    tail.pop_front();
                }
            }
        });

        let token = new_token();
        self.running
            .lock()
            .unwrap()
            .insert(id.to_string(), Running { input, pid, token, abort: None, stale: false, vixen, mode_by_vixen, planning, side, choice, summarizing: false });

        let manager = self.clone();
        let id = id.to_string();
        let mut spent = claude_costs::ProcessTotal::new(token, session_id.is_some());
        let mut meter = claude_costs::Meter::default();
        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                manager.charge(&id, meter.read(&line), true);
                let mut turn_cost = 0.0;
                for mut event in stream::parse_line(&line) {
                    match &mut event {
                        // Told here, where it's sure which account this process runs on.
                        Event::Usage(usage) => {
                            manager.take_account_usage(account.as_deref(), usage.clone());
                            continue;
                        }
                        Event::PlanLimit(None) => manager.set_account_limited(account.as_deref(), None),
                        Event::Init { session_id, .. } => spent.in_session(session_id),
                        Event::RunningTotal { session_id, total_usd } => {
                            spent.in_session(session_id);
                            turn_cost = manager.turn_cost(&id, &mut spent, *total_usd);
                            continue;
                        }
                        Event::TurnEnded { cost_usd, is_error, goes_on, .. } => {
                            *cost_usd = turn_cost;
                            let result = serde_json::from_str(&line).unwrap_or_default();
                            *goes_on = unanswered.lock().unwrap().goes_on_after(&result) && !*is_error;
                        }
                        Event::Compacted => summarized.notify_one(),
                        _ => {}
                    }
                    manager.handle_event(&id, event);
                }
            }
            let status = child.wait().await.ok();
            // Claude Code may update again now its process has ended.
            drop(lease);
            forget_process(&manager.data_dir, &id, pid);
            drop(mcp_file);
            // The stderr reader may still be draining.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let tail: Vec<String> = stderr_tail.lock().unwrap().iter().cloned().collect();
            manager.on_exit(&id, token, status.map(|status| status.success()).unwrap_or(false), tail);
        });

        Ok(cli_updates::Started::Now)
    }

    /// Run the agent in Vixen's engine, on a provider's API.
    pub(super) fn start_engine(self: &Arc<Self>, id: &str, setup: engine::Setup, side: Option<PathBuf>, choice: Option<ModelChoice>) {
        let mode = setup.permission_mode.clone();
        let (input, inbox) = mpsc::unbounded_channel::<Input>();
        let token = new_token();
        let manager = self.clone();
        let agent = id.to_string();
        let emit: engine::Emit = Arc::new(move |event| manager.handle_event(&agent, event));
        let task = tauri::async_runtime::spawn(engine::run(setup, inbox, emit));
        let abort = Some(task.inner().abort_handle());
        let planning = plan::Planner::for_engine(&mode);
        self.running
            .lock()
            .unwrap()
            .insert(id.to_string(), Running { input, pid: 0, token, abort, stale: false, vixen: None, mode_by_vixen: None, planning, side, choice, summarizing: false });

        // Watch the task, so a crash marks the agent failed instead of leaving it "working".
        let manager = self.clone();
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            let crashed = task.await.is_err();
            manager.on_exit(&id, token, !crashed, if crashed { vec!["Vixen's agent engine crashed.".into()] } else { Vec::new() });
        });
    }

    pub(super) fn handle_event(&self, id: &str, event: Event) {
        if let Event::Usage(usage) = event {
            self.take_usage(usage);
            return;
        }
        if let Event::CodexUsage(usage) = event {
            self.take_codex_usage(usage);
            return;
        }
        // Also of an agent that's archived or on hold by now: it's spent.
        if let Event::Spent(cost_usd) = event {
            self.charge(id, cost_usd, false);
            return;
        }
        if let Event::Subagent(subagent) = event {
            self.note_subagent(id, subagent);
            return;
        }
        if event == Event::OverLimit {
            self.stopping.lock().unwrap().entry(id.to_string()).or_insert(total_limit::StoppedBy::Limit);
            return;
        }
        // What an agent still says while it's stopped for the archive, or for being on hold, is left out.
        if self.is_archived(id) || self.is_on_hold(id) {
            return;
        }
        if let Event::Context(context) = event {
            self.take_context(id, context);
            return;
        }
        self.note_summarizing(id, &event);
        if matches!(event, Event::Compacting(_)) {
            return;
        }
        if self.settle_move(id, &event) {
            return;
        }
        if event == Event::Requested {
            self.note_request(id);
            return;
        }
        if self.hear_limits(id, &event) {
            return;
        }
        if let Event::PermissionRequest { request_id, tool_name, input } = &event {
            let ruling = self.rules_for(id).and_then(|(rules, worktree)| rules.decide(tool_name, input, &worktree));
            if let Some(Ruling::Deny(rule)) = ruling {
                self.write(id, Input::Refuse { request_id: request_id.clone(), message: Rules::refusal(&rule) });
                return;
            }
            // Before all else that could set up a worktree or allow a change.
            if self.answer_side(id, request_id, tool_name, input) {
                return;
            }
            // The card the call itself puts up is the only thing to answer.
            if tool_name.strip_prefix("mcp__vixen__").unwrap_or(tool_name) == super::question::ASK_USER {
                self.write(id, Input::Permission { request_id: request_id.clone(), allow: true, input: input.clone() });
                return;
            }
            // Before looking: an agent that plans changes nothing, so it sets up no worktree.
            if self.answer_while_planning(id, request_id, tool_name, input) {
                return;
            }
            if self.answer_while_looking(id, request_id, tool_name, input) {
                return;
            }
            let unknown = changes_unknown_files(tool_name, input);
            // A rule never lets a command out of the sandbox: only the user does (see `decide_in`).
            let ruled = ruling == Some(Ruling::Allow) && !engine::tools::leaves_sandbox(tool_name, input);
            if !unknown && (ruled || self.only_reads_in_codex(id, tool_name, input) || self.decide_for_vixen_tools(id, tool_name, input) == Some(Decision::Allow)) {
                self.write(id, Input::Permission { request_id: request_id.clone(), allow: true, input: input.clone() });
                return;
            }
        }
        self.record_event(id, event);
    }

    /// Whether this is a command of Codex's that plainly only reads. Codex asks about every command,
    /// also `ls`, which would leave the user answering all day.
    fn only_reads_in_codex(&self, id: &str, tool_name: &str, input: &serde_json::Value) -> bool {
        // With a reason it asks for more than to run it, such as to leave its sandbox.
        tool_name == "Bash" && input["reason"].is_null() && self.runs_in(id) == Ok(Runtime::Codex) && engine::tools::only_looks(input["command"].as_str().unwrap_or_default())
    }

    /// Keep up whether the agent is summarizing its conversation. Going on with its work or ending
    /// the turn ends that too, should its program not say so.
    pub(super) fn note_summarizing(&self, id: &str, event: &Event) {
        let summarizing = match event {
            Event::Compacting(summarizing) => *summarizing,
            Event::Compacted | Event::Text(_) | Event::ToolUse { .. } | Event::TurnEnded { .. } => false,
            _ => return,
        };
        let changed = self.running.lock().unwrap().get_mut(id).is_some_and(|process| std::mem::replace(&mut process.summarizing, summarizing) != summarizing);
        if changed {
            self.emit_agent(id);
        }
    }

    /// Show what happened in the agent's conversation and status, without answering it: a
    /// permission request recorded here waits for the user.
    pub(super) fn record_event(&self, id: &str, event: Event) {
        let mut notification = None;
        let mut spent = None;
        let mut turn = None;
        let mut expired = Vec::new();
        if let Event::ToolUse { id: call, name, input } = &event
            && let tool @ ("Read" | "Bash") = name.strip_prefix("mcp__vixen__").unwrap_or(name)
        {
            self.note_read(id, call, tool, input);
        }
        if let Event::ToolResult { tool_use_id, output, is_error } = &event {
            self.note_answer(id, tool_use_id, output, *is_error);
        }
        // Text still being written changes many times a second; only the finished text is saved.
        // So is a message's id: the events that come with it save it.
        let save = !matches!(event, Event::TextDelta(_) | Event::TextRestart | Event::ThinkingDelta(_) | Event::Message { .. });
        // A turn that ends well is checked first, if the project has a check: it isn't done till then.
        // One the Claude limit stopped isn't done: it goes on once the limit resets.
        let limit_wait = if let Event::TurnEnded { is_error, .. } = event {
            let over_total = self.take_total_stop(id, is_error);
            self.take_limit_stop(id).or(over_total)
        } else {
            None
        };
        let mut held = false;
        let side = self.with_agent(id, |saved| saved.agent.side_of.is_some()).unwrap_or(false);
        // Nor is one that messages sent during it follow: that turn has started already.
        let goes_on = matches!(event, Event::TurnEnded { goes_on: true, .. });
        let mut check = match &event {
            Event::TurnEnded { is_error: false, .. } if limit_wait.is_none() && !goes_on => self.check_command(id),
            _ => None,
        };
        let outcome = self.change_held(id, save, |saved, on_hold| {
            let before = saved.agent.status;
            // Put on hold since this was looked at: its process is on its way out.
            if on_hold {
                return None;
            }
            let worktree = saved.agent.worktree.to_string_lossy().into_owned();
            let index = saved.transcript.apply(&event, &worktree);
            if matches!(event, Event::Text(_) | Event::TextDelta(_) | Event::ToolUse { .. }) {
                // It answers, so it has the snapshot it was given.
                saved.background = None;
            }
            let settled = saved.transcript.take_settled().filter(|settled| Some(*settled) != index);
            match &event {
                Event::Init { session_id, model } => {
                    // Cleared with /clear, the conversation is a new one: a fork can't be cut
                    // after a message of the old one.
                    if saved.agent.session_fork.is_none() && saved.agent.session_id.as_ref().is_some_and(|before| before != session_id) {
                        saved.agent.last_message = None;
                        saved.savings.start_over();
                    }
                    saved.agent.session_id = Some(session_id.clone());
                    // A fork's conversation is its own from now on.
                    saved.agent.session_fork = None;
                    if model.is_some() {
                        saved.agent.model.clone_from(model);
                    }
                }
                Event::PermissionRequest { tool_name, .. } => {
                    saved.agent.status = AgentStatus::NeedsYou;
                    saved.agent.unseen = true;
                    notification = Some(if tool_name == engine::plan::EXIT_PLAN {
                        (Alert::PlanReady, format!("{} has a plan", saved.agent.title), "Approve it, or say what should change.".to_string())
                    } else {
                        (Alert::NeedsPermission, format!("{} needs you", saved.agent.title), format!("Allow {tool_name}?"))
                    });
                }
                Event::TurnEnded { is_error, cost_usd, tokens, .. } => {
                    saved.agent.cost_usd += cost_usd;
                    saved.agent.tokens += *tokens;
                    spent = Some((saved.agent.project_id.clone(), saved.agent.choice.clone(), *cost_usd));
                    turn = Some((saved.agent.project_id.clone(), saved.settle_savings(!is_error || *tokens != Tokens::default())));
                    // Once its turn ended, the agent no longer waits for what it asked, as when the
                    // user stopped it mid-question: only a plan's answer still reaches it, as a new message.
                    expired = saved.transcript.expire_permissions_but_plans();
                    // In the same step, so none asked meanwhile is left waiting.
                    self.forget_questions(id);
                    if saved.transcript.pending_permissions() > 0 {
                        check = None;
                    }
                    if goes_on {
                        saved.agent.status = if saved.transcript.pending_permissions() > 0 { AgentStatus::NeedsYou } else { AgentStatus::Working };
                        return Some((index, settled, before != saved.agent.status));
                    }
                    if let Some(wait) = limit_wait.filter(|_| saved.transcript.pending_permissions() == 0) {
                        held = true;
                        saved.held_back.stopped |= wait.spending;
                        saved.agent.limit_wait = Some(wait);
                        saved.agent.status = AgentStatus::Idle;
                        // Its lead hears once it's really done.
                        saved.agent.unreported = false;
                        let body = if wait.spending { "Stopped at the spending limit." } else { "Stopped at the Claude limit. It goes on once that resets." };
                        notification = Some((Alert::Stopped, saved.agent.title.clone(), body.to_string()));
                        return Some((index, settled, before != saved.agent.status));
                    }
                    if check.is_some() {
                        saved.agent.status = AgentStatus::Working;
                        return Some((index, settled, before != saved.agent.status));
                    }
                    saved.agent.unreported = saved.agent.reports;
                    saved.agent.unseen = true;
                    saved.agent.status = if saved.transcript.pending_permissions() > 0 { AgentStatus::NeedsYou } else { AgentStatus::Idle };
                    let body = if *is_error { "Stopped with an error." } else { "Finished. Ready for review." };
                    let alert = Alert::for_ended_turn(*is_error, saved.agent.status == AgentStatus::NeedsYou);
                    notification = Some((alert, saved.agent.title.clone(), body.to_string()));
                }
                Event::Compacted => saved.savings.start_over(),
                Event::Message { id } => saved.agent.last_message = Some(id.clone()),
                Event::Usage(_)
                | Event::CodexUsage(_)
                | Event::PlanLimit(_)
                | Event::LimitReached
                | Event::Context(_)
                | Event::Compacting(_)
                | Event::Requested
                | Event::Spent(_)
                | Event::Subagent(_)
                | Event::OverLimit
                | Event::Notice { .. }
                | Event::RunningTotal { .. }
                // A result alone starts no turn: a command Codex left running may end after its turn did.
                | Event::ToolResult { .. } => {}
                Event::Text(_) | Event::TextDelta(_) | Event::TextRestart | Event::ToolUse { .. } | Event::ThinkingDelta(_) | Event::Thinking(_) => {
                    // What a process Vixen just stopped still said doesn't set the agent working.
                    if saved.agent.status == AgentStatus::Idle && self.running.lock().unwrap().contains_key(id) {
                        saved.agent.status = AgentStatus::Working;
                        saved.agent.limit_wait = None;
                    }
                }
            }
            Some((index, settled, before != saved.agent.status))
        });

        let Ok(Some((index, settled, status_changed))) = outcome else { return };
        for expired in expired {
            self.emit_entry(id, expired);
        }
        // A thought that something else ended shows as finished.
        if let Some(settled) = settled {
            self.emit_entry(id, settled);
        }
        if let Some(index) = index {
            self.emit_entry(id, index);
        }
        if status_changed || notification.is_some() {
            self.emit_agent(id);
            self.host.attention_changed();
        }
        // An answer beside a task shows there; only a question for the user is worth a notification.
        let notification = notification.filter(|_| !side || matches!(event, Event::PermissionRequest { .. }));
        if let Some((alert, title, body)) = notification {
            self.host.notify(alert, &title, &body);
        }
        if let Some((project_id, choice, cost)) = spent {
            self.settle_turn(id, &project_id, choice.as_ref(), cost);
        }
        if let Some((project_id, settled)) = turn {
            self.count_savings(id, &project_id, settled);
        }
        if matches!(event, Event::ToolResult { .. }) {
            self.stop_over_limit(id);
        }
        if let Some(command) = check {
            self.refresh_standing(id);
            self.check_after_turn(id, command);
        } else if goes_on {
            self.refresh_standing(id);
        } else if held {
            self.refresh_standing(id);
            if limit_wait.is_some_and(|wait| wait.spending) {
                let _ = self.note(id, "Stopped: the spending limit for all agents is reached.".into(), false);
            }
            self.start_queued();
        } else if matches!(event, Event::TurnEnded { .. }) {
            self.report_after_turn(id);
            self.refresh_standing(id);
            self.start_queued();
            if matches!(event, Event::TurnEnded { is_error: false, .. }) && self.with_agent(id, |saved| saved.agent.status == AgentStatus::Idle).unwrap_or(false) {
                self.ended_well(id);
            } else if matches!(event, Event::TurnEnded { is_error: true, .. }) {
                self.review_failed(id);
            }
        }
    }

    pub(super) fn on_exit(&self, id: &str, token: u64, success: bool, stderr: Vec<String>) {
        let replaced = {
            let mut running = self.running.lock().unwrap();
            match running.get(id).map(|process| process.token) {
                Some(current) if current == token => {
                    running.remove(id);
                    false
                }
                Some(_) => {
                    self.killed.lock().unwrap().remove(&token);
                    true
                }
                // Stopped by Vixen, which may be about to start a new run in its place.
                None => self.killed.lock().unwrap().remove(&token),
            }
        };
        // A newer run already took this one's place, or Vixen stopped it on purpose: the
        // agent's state is not this run's to change.
        if replaced {
            self.emit_agent(id);
            return;
        }
        self.forget_questions(id);
        self.count_unfinished_turn(id);
        self.stopping.lock().unwrap().remove(id);
        let busy = self
            .update(id, |saved| {
                saved.transcript.expire_permissions();
                saved.agent.archived.is_none() && matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou)
            })
            .unwrap_or(false);

        if busy {
            let detail = stderr.join("\n");
            let reason = if success { "The agent stopped before finishing.".to_string() } else { "The agent exited unexpectedly.".to_string() };
            self.fail(id, if detail.trim().is_empty() { reason } else { format!("{reason}\n\n{detail}") });
        } else {
            self.emit_agent(id);
        }
    }

    pub(super) fn fail(&self, id: &str, error: String) {
        if self.give_up_move(id, &error) {
            return;
        }
        let index = self.update(id, |saved| {
            saved.agent.status = AgentStatus::Failed;
            saved.agent.limit_wait = None;
            saved.agent.error = Some(error.clone());
            saved.agent.unseen = true;
            saved.agent.unreported = saved.agent.reports;
            saved.transcript.push(Entry::Notice { text: error.clone(), is_error: true })
        });
        if let Ok(index) = index {
            self.emit_entry(id, index);
            self.emit_agent(id);
            self.host.attention_changed();
            if let Ok(Some(title)) = self.with_agent(id, |saved| saved.agent.side_of.is_none().then(|| saved.agent.title.clone())) {
                self.host.notify(Alert::Stopped, &title, "The agent failed.");
            }
            self.review_failed(id);
            self.report_after_turn(id);
            self.start_queued();
        }
    }
}

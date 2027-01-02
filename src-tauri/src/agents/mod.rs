//! Agents: one per task, each in its own git worktree and branch. They run in the Claude Code
//! CLI (driven headless over stream-json), in another coding CLI such as Codex (`cli.rs`), or
//! in Vixen's own engine on any provider's API; all report the same events, so Vixen draws the
//! conversation itself.

mod account_switch;
pub mod accounts;
pub mod actions;
mod app_address;
mod archive;
mod attachments;
pub mod auto_merge;
pub mod awake;
pub mod branches;
pub mod check;
mod check_slots;
mod checkpoint;
mod claude_costs;
pub mod clean_up;
pub mod cli;
pub mod cli_updates;
mod codex;
pub mod commands;
mod commit;
pub mod comparison;
mod continue_all;
mod corrections;
mod dev_server;
pub mod diff;
pub mod disk;
pub mod edit_file;
pub mod environment;
pub mod events;
pub mod existing_branch;
mod failed_webhooks;
pub mod files;
pub mod finish;
mod fork;
mod gemini;
pub mod git;
mod github;
pub mod handoff;
mod hold;
mod languages;
mod limits;
mod mcp_file;
mod merging;
mod plan;
mod plan_usage;
pub mod project_app;
mod project_defaults;
mod projects;
pub mod pull_request;
mod pull_request_follow;
pub mod pull_request_status;
pub mod question;
mod queue;
mod ratings;
mod redo;
mod review;
mod running;
mod savings;
mod search;
pub mod setup;
pub mod shell_env;
mod side;
mod skills;
pub mod spending;
mod stack;
pub mod started;
pub mod stream;
pub mod subagents;
mod sync;
pub mod team;
pub mod terminal;
pub mod test_runner;
pub mod tickets;
mod title;
mod total_limit;
mod unanswered;
mod viewed;
mod worktree_setup;
pub mod writing;

use crate::clock::Stamp;
use crate::config::Alert;
use crate::engine::rules::{Rules, Ruling};
use crate::engine::tools::{BoxFuture, Decision, Extras, Toolbox};
use crate::engine::{self, Input};
use crate::providers::Endpoint;
pub use archive::ArchivedTask;
use attachments::Along;
pub use attachments::{AttachedFile, Upload};
pub use checkpoint::Checkpoint;
pub use corrections::KeptInstruction;
use environment::{AgentEnv, Created, Database, Progress, StartSnapshot};
pub use fork::{ForkedFrom, SessionFork};
pub use projects::SCRATCH_ID;
pub use ratings::{RatedReply, Writer};
pub use search::ConversationHit;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use setup::ProjectSettings;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use stream::{Context, Entry, Event, Tokens, Transcript};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::mpsc;
use total_limit::Unheard;

const STDERR_LINES: usize = 30;
/// What an agent that failed is told when the user has it try again.
const TRY_AGAIN: &str = "Your last turn stopped with an error. Try again.";
const DEV_LOG_LINES: usize = 500;
/// How long a preview waits for the app to start listening.
const DEV_START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// How many names to try for an agent's database when the first ones are taken.
const DATABASE_TRIES: u32 = 20;
/// How often Vixen lets go of project code maps that no lookup has used for a while.
const CODE_MAP_CHECK: std::time::Duration = std::time::Duration::from_mins(5);
/// How long a Claude Code process left by a Vixen that crashed gets to stop before it's killed.
const LEFTOVER_STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// What the agent manager needs from the app around it; tests use a recorder.
pub trait Host: Send + Sync + 'static {
    fn emit(&self, event: &str, payload: Value);
    fn notify(&self, alert: Alert, title: &str, body: &str);
    fn attention_changed(&self);
    /// The port Vixen's mail catcher listens on.
    fn smtp_port(&self) -> Option<u16> {
        None
    }
    /// Create a database on the local server listening on its port, unless there's one of that
    /// name already: an agent's database is dropped with it, so it's never one from before.
    fn create_database(&self, _database: &Database) -> BoxFuture<'static, Result<Created, String>> {
        Box::pin(async { Err("Vixen's services aren't available.".to_string()) })
    }
    /// `create_database`, holding what `start` does. On an error nothing of it is left. `progress`
    /// is told how far it is.
    fn create_filled_database(&self, _database: &Database, _start: &StartSnapshot, _progress: Progress) -> BoxFuture<'static, Result<Created, String>> {
        Box::pin(async { Err("Vixen's services aren't available.".to_string()) })
    }
    /// The snapshots projects start their tasks with are `wanted` from now on: what's kept to
    /// copy others quickly can go.
    fn start_snapshots_changed(&self, _wanted: Vec<StartSnapshot>) {}
    /// Drop a database Vixen made for an agent.
    fn drop_database(&self, _database: &Database) -> BoxFuture<'static, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    /// The public address webhooks reach the agent's app at, while Vixen's tunnel is on.
    fn webhook_url(&self, _agent_id: &str) -> Option<String> {
        None
    }
    /// The webhooks Vixen caught, for triggers on those an app failed on.
    fn caught_webhooks(&self) -> Option<Arc<crate::webhooks::WebhookStore>> {
        None
    }
}

/// Vixen's own tools (mail, services, other agents), offered to agents of both runtimes.
pub trait AgentTools: Send + Sync + 'static {
    /// The tools for an agent in Vixen's engine.
    fn extras(&self, agent_id: &str) -> Option<Arc<dyn Extras>>;
    /// For a Claude Code agent: the `--mcp-config` JSON that reaches the tools, and those
    /// that may run without asking under this permission mode.
    fn claude_code(&self, agent_id: &str, permission_mode: &str) -> Option<(String, Vec<String>)>;
    /// For an agent in another coding CLI, such as Codex: how it reaches the tools over MCP,
    /// and those that may run without asking under this permission mode.
    fn mcp(&self, _agent_id: &str, _permission_mode: &str) -> Option<cli::McpAccess> {
        None
    }
    /// What the agent should know about the tools, for its system prompt.
    fn instructions(&self, agent_id: &str) -> String;
    /// Whether a call of a tool Vixen serves may run straight away, for a Claude Code agent
    /// on Vixen's tools: Claude Code asks Vixen about every call.
    fn decide(&self, agent_id: &str, permission_mode: &str, name: &str, input: &Value) -> Decision;
    /// The agent stopped: its tool calls still running are cancelled.
    fn stopped(&self, _agent_id: &str) {}
    /// The agent was deleted: whatever was handed out for it stops working.
    fn removed(&self, _agent_id: &str) {}
    /// Vixen's headless browser, which Vixen's WebFetch uses for pages built by their scripts.
    fn browser(&self) -> Option<Arc<crate::browser::Browser>> {
        None
    }
    /// Where the agent's app reports what it did on each request, and the token it reports
    /// with, for runtime context.
    fn runtime_reporter(&self, _agent_id: &str) -> Option<(String, String)> {
        None
    }
    /// Runtime context was turned off: what apps reported goes, and their tokens stop working.
    fn runtime_context_off(&self) {}
}

/// What Vixen's tools need to serve a Claude Code agent that runs on them instead of its own.
pub struct VixenTools {
    /// The worktree, the shell's environment and the web search service.
    pub toolbox: Toolbox,
    /// The agent's permission mode: Vixen decides what asks first, not Claude Code.
    pub permission_mode: String,
    /// A reviewer: it gets no Write or Edit.
    pub read_only: bool,
    /// The agent's own model, which Task's research sessions run on unless it picks another;
    /// None is Claude Code's default.
    pub model: Option<String>,
    /// The models Task's research sessions may be put on; none leaves them on `model`.
    pub subagent_models: Vec<String>,
    /// The agent is only looking: the tools work in the project's own folder, and Vixen sets
    /// up its worktree before the first call that changes something.
    pub looking: bool,
}

impl VixenTools {
    /// Whether the agent searches the web with Claude Code's own WebSearch: Vixen's needs a
    /// search service with a key. An agent never gets both.
    pub fn searches_with_claude_code(&self) -> bool {
        self.toolbox.search.is_none()
    }

    /// The same tools, in the agent's new worktree.
    fn moved_to(&self, worktree: PathBuf) -> Self {
        Self {
            toolbox: self.toolbox.moved_to(worktree),
            permission_mode: self.permission_mode.clone(),
            read_only: self.read_only,
            model: self.model.clone(),
            subagent_models: self.subagent_models.clone(),
            looking: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub base_branch: String,
    /// How its worktrees are set up and its app is run.
    #[serde(default)]
    pub settings: ProjectSettings,
    /// How its own app runs from the checkout.
    #[serde(default)]
    #[ts(skip)]
    pub app: project_app::AppSettings,
    /// The scratch project behind chats started with No project, in Vixen's data folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub scratch: bool,
    /// Instructions Vixen offered from the user's messages that they dismissed, as
    /// `corrections.rs` compares them. Empty in projects saved before there were such offers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(skip)]
    pub dismissed_instructions: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// Waiting to start: for the task it follows to be merged, or for room to work.
    Queued,
    /// Creating the worktree and copying dependencies.
    Preparing,
    /// A turn is in progress.
    Working,
    /// Waiting on a permission decision.
    NeedsYou,
    /// The turn ended; ready for review or a follow-up.
    Idle,
    Failed,
}

/// What an agent is for.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A task on its own.
    #[default]
    Solo,
    /// Splits its task among worker agents it starts, and merges their work into its branch.
    Lead,
    /// Started by another agent for part of its task, in a worktree branched from that agent's branch.
    Worker,
    /// Reviews another agent's changes in that agent's worktree, without changing anything.
    Reviewer,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[expect(clippy::struct_excessive_bools, reason = "independent saved flags (reports, unreported, unseen, pinned, interrupted), not states of one thing")]
pub struct Agent {
    pub id: String,
    /// The agent that started this one: a worker's lead, a reviewer's author.
    #[serde(default)]
    pub parent_id: Option<String>,
    /// For a side conversation, the task it's beside: it answers questions there and only reads.
    /// None once it's kept as a task, and in agents saved before Vixen had them.
    #[serde(default)]
    pub side_of: Option<String>,
    /// The agent that started it for the user with `task_start`, which may follow up on it. It's the
    /// user's task all the same, unlike one with a parent. None for any other task, and in agents
    /// saved before Vixen kept it.
    #[serde(default)]
    #[ts(skip)]
    pub started_by: Option<String>,
    /// The task it was forked from, and from which of its messages.
    #[serde(default)]
    pub forked_from: Option<ForkedFrom>,
    /// A fork's Claude Code conversation, until Claude Code first starts it: `session_id` is
    /// still its source's, to be copied as a session of its own.
    #[serde(default)]
    #[ts(skip)]
    pub session_fork: Option<SessionFork>,
    /// Claude Code's id for the conversation's latest message: where a fork from the user's
    /// next message cuts the conversation.
    #[serde(default)]
    #[ts(skip)]
    pub last_message: Option<String>,
    #[serde(default)]
    pub role: Role,
    /// Its finished turns are reported to its parent, which hears of them as a message.
    #[serde(default)]
    pub reports: bool,
    /// Finished a turn its parent hasn't heard about yet.
    #[serde(default)]
    pub unreported: bool,
    /// The agent whose merge it waits for before it starts.
    #[serde(default)]
    pub after: Option<String>,
    pub project_id: String,
    pub title: String,
    /// The user picked its title, so a model naming it in the background leaves it alone. False
    /// in agents saved before tasks could be renamed.
    #[serde(default)]
    #[ts(skip)]
    pub named_by_user: bool,
    pub branch: String,
    pub worktree: PathBuf,
    pub base_branch: String,
    /// Where the worktree starts when that isn't the tip of `base_branch`: a remote's branch,
    /// such as origin/main, picked to start from what's pushed rather than what's local.
    #[serde(default)]
    pub start_from: Option<String>,
    /// `branch` was there before the task, such as a pull request's: Vixen never deletes,
    /// renames or rebases it. False in agents saved before tasks could work on one.
    #[serde(default)]
    pub existing_branch: bool,
    /// Empty until the worktree exists.
    pub base_commit: String,
    pub session_id: Option<String>,
    pub status: AgentStatus,
    pub error: Option<String>,
    pub cost_usd: f64,
    /// Every token the agent's turns used.
    #[serde(default)]
    pub tokens: Tokens,
    /// How full its conversation is. None until its provider said so.
    #[serde(default)]
    pub context: Option<Context>,
    /// What the code map saved it in all: tokens left out of its requests, counted with each as
    /// `tokens` is, and about what they'd have cost.
    #[serde(default)]
    pub code_map_saved: spending::CodeMapSaved,
    /// Finished or asking for something since the user last looked.
    pub unseen: bool,
    /// Kept on top of the sidebar. False in agents saved before tasks could be pinned.
    #[serde(default)]
    pub pinned: bool,
    /// Put aside by the user, with its workers and reviewers; None on those, which go by the hold of
    /// the task they belong to. None in agents saved before tasks could be put on hold.
    #[serde(default)]
    pub on_hold: Option<hold::OnHold>,
    /// Put away in the archive: its worktree, app and database are gone, its branch and
    /// conversation stay. None while it is in the task list.
    #[serde(default)]
    pub archived: Option<archive::Archived>,
    /// On its way out of the archive: how it was archived, until its worktree is set up again.
    /// None in agents saved before Vixen kept it.
    #[serde(default)]
    #[ts(skip)]
    pub restoring: Option<archive::Restoring>,
    /// The model picked for this agent. None follows the Settings page.
    #[serde(default)]
    pub choice: Option<ModelChoice>,
    /// The model the agent last ran on, as Claude Code named it: what an alias like opus meant then.
    #[serde(default)]
    pub model: Option<String>,
    /// The program `session_id` is a conversation of. None in agents saved before Vixen ran
    /// Codex, whose conversations are all Claude Code's.
    #[serde(default)]
    pub session_runtime: Option<Runtime>,
    /// The effort picked for this agent: None follows the Settings page, empty is Claude Code's default.
    #[serde(default)]
    pub effort: Option<String>,
    /// The permission mode picked for this agent. None follows the Settings page.
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// The pull request opened for its branch, once there is one.
    #[serde(default)]
    pub pull_request: Option<String>,
    /// The port, database and mail username its app was given.
    #[serde(default)]
    pub env: AgentEnv,
    /// The files it changed, as of its last turn: other agents changing them too may conflict.
    #[serde(default)]
    pub changed_files: Vec<String>,
    /// Commits its base branch gained since it branched off, and the files they changed.
    #[serde(default)]
    pub behind: u32,
    #[serde(default)]
    pub base_files: Vec<String>,
    /// Its files as of its last measure, uncommitted ones included, as a commit no ref points at
    /// (`git::snapshot`): what other agents' work is merged with to find real conflicts.
    #[serde(default)]
    #[ts(skip)]
    pub snapshot: String,
    /// The files that really conflict with its base branch, found by merging the two in memory.
    /// None when git couldn't tell, as for files saved before Vixen looked: then the screen
    /// warns about every file both changed.
    #[serde(default)]
    pub base_conflicts: Option<Vec<String>>,
    /// The branch it was last held against, when that isn't the local base branch but the remote's,
    /// such as origin/main, which has commits the local one doesn't yet. Empty for the local one.
    #[serde(default)]
    pub newest_base: String,
    /// For each other agent of the project that changed some of the same files, by id: the files
    /// that really conflict when both are merged. An agent left out wasn't checked, and the screen
    /// then warns about every file both changed.
    #[serde(default)]
    pub conflicts: BTreeMap<String, Vec<String>>,
    /// The conflicts it was last told of, by the other agent's id, so it hears of each once.
    #[serde(default)]
    #[ts(skip)]
    pub told_conflicts: BTreeMap<String, Vec<String>>,
    /// Snapshots of its files from before each turn, to go back to.
    #[serde(default)]
    pub checkpoints: Vec<Checkpoint>,
    /// The replies the user gave a thumbs up or down. None in agents saved before Vixen had them.
    #[serde(default)]
    pub ratings: Vec<RatedReply>,
    /// The models its turns ran on, in order. Empty in agents saved before Vixen noted them.
    #[serde(default)]
    #[ts(skip)]
    pub writers: Vec<Writer>,
    /// A correction of the user's that Vixen offers to keep as an instruction of the project.
    /// None in agents saved before there were such offers.
    #[serde(default)]
    pub instruction_offer: Option<corrections::InstructionOffer>,
    /// What Vixen tells the agent with the user's next message.
    #[serde(default)]
    pub note: Option<String>,
    /// Vixen closed during its last turn, which stopped part-way.
    #[serde(default)]
    pub interrupted: bool,
    /// The user had it continued with all interrupted tasks, and it didn't go on yet. Not saved:
    /// after a restart the user is asked again.
    #[serde(skip)]
    #[ts(skip)]
    continuing: Option<continue_all::Turn>,
    /// The Claude limit stopped its last turn part-way: Vixen has it go on once that resets.
    #[serde(default)]
    pub limit_wait: Option<limits::LimitWait>,
    /// The extra Claude account it runs on. None, as in agents saved before there were any, is
    /// Claude Code's own sign-in.
    #[serde(default)]
    pub claude_account: Option<String>,
    /// On its way to another Claude account, until Claude answers there.
    #[serde(default)]
    #[ts(skip)]
    pub account_move: Option<account_switch::AccountMove>,
    /// Only looking so far: it reads the project in place, from the empty folder its
    /// worktree will be in, and Vixen sets the worktree up the first time it changes something.
    #[serde(default)]
    pub looking: bool,
    /// What it may spend in all, in US dollars; None is no limit.
    #[serde(default)]
    pub budget_usd: Option<f64>,
    /// What Vixen saw on its pull request.
    #[serde(default)]
    pub pull_request_watch: pull_request::Watch,
    /// Its work was merged: here, by merging when ready, or on GitHub.
    #[serde(default)]
    pub merged: bool,
    /// The line that closes the issue it started from, for its pull request's description.
    #[serde(default)]
    pub closes: Option<String>,
    /// How much of an issue its first message links to it reads. Older tasks read all of it.
    #[serde(default)]
    #[ts(skip)]
    pub reads_issue: tickets::Reading,
    /// The issue a trigger started it for. None for any other task, which reads the first issue its message links to.
    #[serde(default)]
    #[ts(skip)]
    pub issue: Option<String>,
    /// How it fares with its project's check.
    #[serde(default)]
    pub check: check::CheckState,
    /// Merged on its own once ready.
    #[serde(default)]
    pub merge_when_ready: auto_merge::MergeWhenReady,
    /// The open task it builds on: it started from that task's branch, which is its base until
    /// that task is merged.
    #[serde(default)]
    pub stacked_on: Option<String>,
    /// How its branch has to change since its stack changed, once it isn't working.
    #[serde(default)]
    #[ts(skip)]
    pub restack: stack::Owed,
    pub created_at: Stamp,
    pub updated_at: Stamp,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
#[expect(clippy::struct_excessive_bools, reason = "each is a separate fact the screen shows, and any mix of them can be true")]
pub struct AgentView {
    #[serde(flatten)]
    pub agent: Agent,
    pub pending_permissions: usize,
    pub running: bool,
    /// Its conversation is being summarized right now, which it goes on after.
    pub summarizing: bool,
    /// Its app is running for a preview.
    pub dev_server: bool,
    /// Where its app is reached; None without one of its own.
    pub app_url: Option<String>,
    /// Its app runs with another address than `app_url`, until it's started again.
    pub app_needs_restart: bool,
    /// Interrupted when Vixen closed, and continued with the others: it goes on once there's room.
    pub waits_to_continue: bool,
    /// Where the agent's conversation lives, so the composer only offers models that can
    /// continue it: Claude Code's session or the engine's history. None before the first reply.
    pub runtime: Option<Runtime>,
}

/// What runs an agent: a coding CLI signed in on its own (Claude Code, Codex, Gemini), or Vixen's
/// engine on a provider's API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    ClaudeCode,
    Engine,
    Codex,
    Gemini,
}

impl Runtime {
    /// What the user calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Engine => "Vixen's engine",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini",
        }
    }

    /// The runtime a built-in provider's id runs on; None for an API provider.
    fn of_provider(id: &str) -> Option<Self> {
        if crate::providers::is_claude_code(id) {
            Some(Self::ClaudeCode)
        } else if id == crate::providers::CODEX {
            Some(Self::Codex)
        } else if id == crate::providers::GEMINI_CLI {
            Some(Self::Gemini)
        } else {
            None
        }
    }
}

/// What the composer picked for a new agent. None follows the Settings page.
#[derive(Debug, Clone, Default)]
pub struct Picks {
    pub choice: Option<ModelChoice>,
    pub effort: Option<String>,
    pub permission_mode: Option<String>,
    /// The branch to start from. None is the branch the project is on.
    pub base_branch: Option<String>,
    /// Lead a team: split the task among worker agents.
    pub lead: bool,
    /// Start only once this agent is merged.
    pub after: Option<String>,
    /// Build on this task's work: start from its branch and merge into it while it's open.
    pub stacked_on: Option<String>,
    /// Images attached to the task.
    pub images: Vec<Upload>,
    /// Files attached to the task, by the ids they wait under (see `attachments.rs`).
    pub files: Vec<String>,
    /// Work on this branch rather than on a new one. `create_on` makes it ready.
    pub existing: Option<existing_branch::Existing>,
    /// How much of an issue the message links to the task reads.
    pub reads_issue: tickets::Reading,
    /// The issue it starts for, when that isn't the first the message links to.
    pub issue: Option<String>,
    /// The user's own words in the message, without what they pasted; None when nobody can tell.
    pub own_words: Option<String>,
    /// The agent that starts it for the user, and wrote its message.
    pub started_by: Option<String>,
}

/// The branches a new agent can start from.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Branches {
    /// Where new agents start unless another branch is picked: what's pushed, such as
    /// origin/main, when the remote has it; else the local main.
    pub default: Option<String>,
    /// The branch the project's checkout is on.
    pub current: Option<String>,
    /// Local branches, most recent first; agents' own branches are left out.
    #[expect(clippy::struct_field_names, reason = "the screen reads it by this name")]
    pub branches: Vec<String>,
    /// The remotes' branches, such as origin/main, most recent first. Starting from one starts
    /// from what's pushed, and merges into the local branch of that name.
    pub remote: Vec<String>,
    /// The GitHub repositories of its remotes, as `owner/name` in lower case: a task can work
    /// on their pull requests.
    pub repositories: Vec<String>,
}

/// What a message to a task hears while Vixen merges it.
const FINISHING: &str = "Vixen is merging this task. Send your message again if the merge doesn't go through.";
/// What a message or another action hears while Vixen commits a task's work.
const COMMITTING: &str = "Vixen is committing this task's work. Try again in a moment.";
/// ... while Vixen pushes a task's branch, with or without a pull request.
const PUSHING: &str = "Vixen is pushing this task's branch. Try again in a moment.";
/// ... while Vixen puts a task's work on top of its base branch.
const UPDATING: &str = "Vixen is updating this task from its base branch. Try again in a moment.";
/// ... while Vixen puts a task's files back as they were before one of the user's messages.
const RESTORING: &str = "Vixen is putting this task's files back as they were. Try again in a moment.";
/// ... while Vixen saves the user's edit of one of a task's files. Over in an instant, and an agent
/// may work meanwhile, so messages don't wait for it.
const EDITING: &str = "Vixen is saving your edit. Try again in a moment.";
/// ... while Vixen archives a task.
const ARCHIVING: &str = "Vixen is archiving this task.";
/// ... while Vixen throws a task's work away.
const DISCARDING: &str = "Vixen is discarding this task.";

/// Whether a message was refused for something of Vixen's that passes, and that says so when it's
/// done: a hold, or a git step in the task's worktree.
fn waits_for_vixen(refused: &str) -> bool {
    [hold::HELD, stack::SETTLING, FINISHING, COMMITTING, PUSHING, UPDATING, RESTORING, ARCHIVING, DISCARDING].contains(&refused)
}

/// How often a git step looks whether a change for the task's stack is done, and how many
/// times: ten seconds in all.
const SETTLE_POLL: std::time::Duration = std::time::Duration::from_millis(50);
const SETTLE_WAITS: u32 = 200;

/// Marks a task whose worktree Vixen is changing with git (merging it, say), until dropped.
pub(super) struct Finishing<'a> {
    manager: &'a AgentManager,
    id: String,
}

impl Drop for Finishing<'_> {
    fn drop(&mut self) {
        let work = self.manager.finishing.lock().unwrap().remove(&self.id);
        // A change its stack asked for meanwhile waited for this: it's made now.
        if work.is_some_and(|work| work.settle_after) {
            self.manager.settle_soon(&self.id);
        }
        // So did what its workers finished meanwhile.
        self.manager.report_soon(&self.id);
    }
}

/// Git work Vixen does in a task's worktree now.
pub(super) struct GitWork {
    /// What a message, or another such step, hears meanwhile.
    doing: &'static str,
    /// A change for the task's stack was left until this is done.
    pub(super) settle_after: bool,
}

/// What a merge that went through says when the task's worktree couldn't be removed after.
pub(super) fn worktree_left(worktree: &Path, error: &str) -> String {
    format!("Vixen couldn't remove its worktree, so delete the folder {} yourself. {error}", worktree.display())
}

/// The model an agent works with: the one its CLI said, else the one it was started on.
fn model_of(agent: &Agent) -> String {
    agent.model.clone().or_else(|| agent.choice.as_ref().map(|choice| choice.model.clone())).unwrap_or_default()
}

/// The images and files of the conversation's first message.
fn first_attached(transcript: &Transcript) -> (Vec<PathBuf>, Vec<AttachedFile>) {
    let first = transcript.entries.iter().find_map(|entry| match entry {
        Entry::User { images, files, .. } => Some((images.clone(), files.clone())),
        _ => None,
    });
    first.unwrap_or_default()
}

#[derive(Serialize, Deserialize)]
struct Saved {
    agent: Agent,
    transcript: Transcript,
    /// What the code map saved it, kept so a restart neither forgets nor repeats credits.
    #[serde(default)]
    savings: savings::Savings,
    /// What its Claude Code conversation cost in all, as Claude Code last reported it: a turn costs
    /// what that went up. None in agents saved before Vixen kept it: `Saved::claude_total` then
    /// finds it in their turns.
    #[serde(default)]
    claude_total: Option<claude_costs::SessionTotal>,
    /// For a side conversation, its task's conversation as it was then, until the agent has
    /// answered once. None for other agents, and in those saved before there were any.
    #[serde(default)]
    background: Option<String>,
    /// What it's still to hear once the daily or weekly spending limit lets it go on. Nothing in
    /// agents saved before there were such limits.
    #[serde(default)]
    held_back: total_limit::HeldBack,
    /// The files the user marked as viewed: by path, the fingerprint of the changes they saw
    /// (`diff::FileDiff::fingerprint`). Empty in agents saved before files could be marked.
    #[serde(default)]
    viewed: BTreeMap<String, String>,
    /// What its Task subagents did. Empty in agents saved before Vixen kept it.
    #[serde(default)]
    subagents: Vec<subagents::Subagent>,
    /// The user's own words in their messages, by transcript entry: what they typed or said, without
    /// what they pasted. A message that isn't here, as in agents saved before Vixen kept them, may
    /// be anyone's words.
    #[serde(default)]
    own_words: BTreeMap<usize, String>,
    /// How many follow-ups it sent to tasks it started since the user last wrote to it. 0 in
    /// agents saved before they could.
    #[serde(default)]
    follow_ups: u32,
}

/// An agent's app, running for a preview.
struct DevServer {
    pid: u32,
    token: u64,
    /// The address it was told when it started.
    url: String,
    logs: VecDeque<String>,
}

/// What the screen shows about an agent's app.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DevServerView {
    pub running: bool,
    pub url: Option<String>,
    /// It runs with the address it had before: it has to start again to use `url`.
    pub needs_restart: bool,
    /// What runs it; None when Vixen can't tell how to run this project.
    pub command: Option<String>,
    pub logs: Vec<String>,
}

/// The "dev-server-log" event: a line an agent's dev server printed.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DevServerLog<'a> {
    pub agent_id: &'a str,
    pub line: &'a str,
}

/// The "agent-removed" event.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct AgentRemoved<'a> {
    pub id: &'a str,
}

/// The "agent-entry" event: a new or changed entry in an agent's conversation.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct AgentEntry<'a> {
    pub agent_id: &'a str,
    pub index: usize,
    pub entry: &'a Entry,
}

/// An agent's file, ready to be written.
struct PendingSave {
    id: String,
    version: u64,
    json: String,
}

/// A running agent: a Claude Code process or an engine task.
struct Running {
    input: mpsc::UnboundedSender<Input>,
    /// Claude Code's process group; 0 for the engine.
    pid: u32,
    /// Tells this run from a newer one of the same agent.
    token: u64,
    /// Stops the engine task; None for Claude Code, which is stopped by its process group.
    abort: Option<tokio::task::AbortHandle>,
    /// The model, effort or permission mode changed while it was busy: start it again
    /// before the next message, so that message runs with the new ones.
    stale: bool,
    /// A Claude Code agent running on Vixen's tools; None for one on its own tools, and for the engine.
    vixen: Option<Arc<VixenTools>>,
    /// A Claude Code agent on its own tools that started while only looking: Claude Code asks
    /// about everything, and Vixen answers by the agent's own permission mode, this one.
    mode_by_vixen: Option<String>,
    /// It plans until the user approves its plan, and goes on from it as its runtime does.
    planning: Option<plan::Planner>,
    /// Started for a side conversation, with the folder it reads: it changes nothing until it
    /// ends. None for every other agent.
    side: Option<PathBuf>,
    /// The model it started on: what it spends counts there, also once the user picked another.
    choice: Option<ModelChoice>,
    /// It's summarizing the conversation. Kept here so it ends with the process, however that ends.
    summarizing: bool,
}

/// What an agent's view says of its process.
#[derive(Debug, Default, Clone, Copy)]
struct RunState {
    running: bool,
    summarizing: bool,
}

impl RunState {
    fn of(process: Option<&Running>) -> Self {
        Self { running: process.is_some(), summarizing: process.is_some_and(|process| process.summarizing) }
    }
}

/// Who a message to an agent comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sender {
    User,
    /// Vixen, or another agent through it.
    Vixen,
    /// The agent that started the task, following up on it: only while the task waits for nothing
    /// (`started::refusal`).
    Task,
    /// Vixen, passing on a report or a review by itself: not to a task on hold.
    ByItself,
    /// Vixen, having a task the Claude limit stopped go on: only while it still waits.
    AfterLimit,
    /// The user, having a task that Vixen closed on go on: only while it's still interrupted.
    Continue,
    /// The same for all such tasks at once: only while its turn is claimed, and not to one on hold.
    ContinueAll,
    /// Vixen, having a task the daily or weekly spending limit held go on: only while it still waits.
    WithinTotal {
        /// How many of the messages held back for it are in its words.
        told: usize,
    },
    /// Vixen, having a task the Claude limit stopped go on on the account the user picked.
    Moved,
    /// The user, asking again what the reply at `reply` answered: only while it is the last.
    Redo {
        reply: usize,
    },
    /// The user, having it fix its pull request: only while GitHub says there's something to
    /// fix that it wasn't told of. `ask` tells one time from another.
    Fix {
        problem: pull_request_status::Problem,
        ask: u64,
    },
}

pub struct AgentManager {
    host: Arc<dyn Host>,
    data_dir: PathBuf,
    worktree_root: PathBuf,
    /// Filled in the background: reading the login shell takes about a second.
    launch: Arc<OnceLock<Launch>>,
    projects: Mutex<Vec<Project>>,
    agents: Mutex<HashMap<String, Saved>>,
    running: Mutex<HashMap<String, Running>>,
    /// One start at a time per agent, so two messages at once can't start it twice. Taken
    /// before any other lock, never while holding one.
    start_gates: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Runs Vixen stopped on purpose, by token, whose exit isn't a failure.
    killed: Mutex<std::collections::HashSet<u64>>,
    /// The version of each agent's file last written; `u64::MAX` once it was removed. Taken
    /// after `agents` or on its own, never before it.
    written: Mutex<HashMap<String, u64>>,
    /// Plans coding CLI agents handed over on Vixen's hub, waiting for the user: the agent
    /// and where its answer goes, by request id.
    plans: Mutex<HashMap<String, (String, tokio::sync::oneshot::Sender<Input>)>>,
    /// Questions agents asked on Vixen's hub, waiting for the user: the agent and where its
    /// answer goes, by request id. Taken after `agents` or on its own, never before it.
    questions: Mutex<HashMap<String, (String, tokio::sync::oneshot::Sender<question::QuestionAnswer>)>>,
    options: Mutex<AgentOptions>,
    /// The Claude plan's session and weekly usage, as last reported by any agent.
    usage: plan_usage::PlanUsage,
    /// The Codex plan's, as `usage`.
    codex_usage: plan_usage::PlanUsage,
    /// The extra Claude accounts, and until when each account is at its limit.
    accounts: accounts::Accounts,
    /// What each agent's Claude Code last said about the plan's limits. Never held while
    /// another lock is taken.
    limits: Mutex<HashMap<String, limits::Heard>>,
    /// What agents spent, by day, project and provider.
    spending: Mutex<spending::Ledger>,
    /// Held while `spending.json` is written, so the last write holds the latest totals. Taken
    /// before `spending`, never after it.
    spending_file: Mutex<()>,
    /// The last save of `spending.json` failed: it's tried again.
    spending_unsaved: AtomicBool,
    /// The day and the limit reached that the screen last heard of.
    told_spending: Mutex<Option<(String, Option<spending::Reached>)>>,
    /// Who had an agent's turn stop, until it ends: the daily or weekly limit, or else the user.
    /// Never held while another lock is taken.
    stopping: Mutex<HashMap<String, total_limit::StoppedBy>>,
    /// Agents' apps running for a preview. Never locked while `agents` is wanted.
    dev: Mutex<HashMap<String, DevServer>>,
    /// What the last run of an app printed, once it ended. Taken while `dev` is held, never before it.
    dev_logs: Mutex<HashMap<String, VecDeque<String>>>,
    /// The process groups of apps that were asked to stop and aren't gone yet. Taken while `dev` is held, never before it.
    dev_ending: Arc<Mutex<HashMap<String, Vec<u32>>>>,
    /// Tasks whose app the user stopped: auto-start leaves them alone until it's started again.
    dev_stopped: Mutex<std::collections::HashSet<String>>,
    /// What tasks' HTTPS addresses need, while those are in use. Never held while another lock is taken.
    https: Mutex<Option<crate::local_https::Address>>,
    /// Held while one task's address changes, in its `.env` and here. Taken before every other lock.
    settling_addresses: Mutex<()>,
    /// How projects' own apps stand, by project. Taken while `dev` is held, never before it.
    app_standings: Mutex<HashMap<String, project_app::Standing>>,
    /// Held while a project's app starts or moves to another address, so that happens one at a time.
    starting_project_app: tokio::sync::Mutex<()>,
    /// Vixen has started far enough for projects' apps to run by themselves.
    keeps_apps_on: AtomicBool,
    /// Vixen quits: no app starts any more.
    quitting: AtomicBool,
    /// Files that wait for the message they were attached to. Never locked while files are written.
    waiting_files: attachments::WaitingFiles,
    /// Agents' shells in the built-in terminal. Never locked while `agents` is wanted.
    terminals: Mutex<HashMap<String, terminal::Terminal>>,
    /// The user's own commands running in tasks. Taken before `agents`, `finishing`, `settling`
    /// and `checkouts`, never while one of them is held.
    actions: Mutex<actions::Runs>,
    /// One setup at a time per agent that is only looking, while its first changes come in.
    setup_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Tasks whose setup scripts run, so they can be stopped. Never held while another lock is taken.
    setups: Mutex<HashMap<String, Arc<worktree_setup::RunningSetup>>>,
    /// Checkouts tasks are merged into, by folder: the project's own, a lead's worktree, the
    /// worktree of the task below. One merge into each at a time, as git's steps there (rebase,
    /// fast-forward, push, merge) would otherwise trip over each other.
    checkouts: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// Checks running after agents' turns, each stopped by sending whether it was superseded,
    /// with its generation, so a finished check never takes a newer one's stop.
    checks: Mutex<HashMap<String, check::RunningCheck>>,
    /// Room for as many checks at a time as Settings allows, across every project, so checks
    /// that end together share the cores instead of fighting over them.
    check_slots: Arc<check_slots::CheckSlots>,
    /// How many times Continue all is under way: meanwhile only it has tasks go on (`continue_all.rs`).
    continuing_all: AtomicUsize,
    /// Tasks that merging when ready is moving on now: one step at a time each. True when it was
    /// asked again meanwhile, so the step is looked at once more after.
    advancing: Mutex<HashMap<String, bool>>,
    /// Tasks whose branch Vixen is changing because their stack changed: nothing starts them meanwhile.
    /// Looked at while `agents` is held, so never held while that's wanted.
    settling: Mutex<std::collections::HashSet<String>>,
    /// Tasks whose worktree Vixen is changing with git (merging, committing, pushing, updating,
    /// restoring, archiving or discarding) or saves the user's edit in, with what a message to
    /// one hears meanwhile. One such step at a time each, and but for an edit nothing starts the
    /// agent meanwhile, so what's merged is what was checked. Looked at while `agents`
    /// is held, so never held while that's wanted.
    finishing: Mutex<HashMap<String, GitWork>>,
    /// When Vixen last looked at each task's pull request. Never held while another lock is taken.
    pull_request_looks: Mutex<pull_request_status::Looks>,
    /// Pull requests looked at again soon after they changed. Never held while another lock is taken.
    pull_request_follows: Mutex<pull_request_follow::Follows>,
    /// Held while one pull request is checked, and merged when it's ready: one at a time, so of two
    /// checks at once neither merges on what GitHub said before the other's merge.
    pull_request_check: tokio::sync::Mutex<()>,
    /// Base branches that are fetched since something was merged into them on GitHub, by checkout
    /// and branch. True when more was merged meanwhile, so it's fetched once more after.
    moving_bases: Mutex<HashMap<(PathBuf, String), bool>>,
    tools: OnceLock<Arc<dyn AgentTools>>,
    /// The languages on this Mac, which projects run with versions of their own of.
    languages: OnceLock<Arc<crate::languages::Languages>>,
    /// Each project's map of its code, which agents look things up in.
    code_maps: crate::code_map::CodeMaps,
    /// The coding CLIs' updates, and the gates that keep them apart from agents using them.
    coding_tools: cli_updates::CodingTools,
    /// Why Vixen couldn't delete each old archived task the last time it tried by itself, by id.
    clean_up_failures: Mutex<HashMap<String, String>>,
    /// Itself, for work it starts from places that only borrow it.
    this: Weak<AgentManager>,
}

/// Which model an agent runs on, and through which provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default, ts_rs::TS)]
pub struct ModelChoice {
    /// A provider id from the Settings page; `claude_code` (or empty, in older agents) is Claude Code's own sign-in.
    #[serde(default)]
    pub provider: String,
    /// Empty is the provider's default (for Claude Code's sign-in: whatever it is set to).
    #[serde(default)]
    pub model: String,
}

/// Settings that apply each time an agent starts.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "each is its own switch on the Settings page")]
pub struct AgentOptions {
    /// None runs Claude Code's own default model.
    pub model: Option<String>,
    /// The default provider; None is Claude Code's own sign-in.
    pub provider: Option<String>,
    pub permission_mode: String,
    /// How hard the model thinks (low to max); None leaves it to the model.
    pub effort: Option<String>,
    /// The user's own instructions, added to the system prompt.
    pub instructions: String,
    /// How many agents may work at once; more wait in the queue. None is no limit.
    pub max_agents: Option<usize>,
    /// How the engine reaches each provider agents can use, by provider id. Claude Code isn't here.
    pub endpoints: HashMap<String, Endpoint>,
    /// The web search service agents on Vixen's tools use, if one is set up with its key.
    pub search: Option<engine::Search>,
    /// Claude Code agents use Vixen's tools instead of their own.
    pub vixen_tools: bool,
    /// Agents' commands run in a sandbox that keeps their writes inside the worktree. Only
    /// for Vixen's own Bash: Claude Code's own tools have their own rules.
    pub sandbox: bool,
    /// A new task on its own starts by only looking: it reads the project in place, and
    /// Vixen sets up its worktree the first time it changes something.
    pub worktree_when_needed: bool,
    /// What a new agent may spend, in US dollars; None is no limit.
    pub budget_usd: Option<f64>,
    /// What all agents together may spend in a day and in a week.
    pub total: spending::Limits,
    /// How many tokens a chat may hold before it is summarized.
    pub compact_at: u64,
    /// How many reviews may ask for changes before merging when ready is left to the user.
    pub review_rounds: u32,
    /// How many checks run at the same time, across every project.
    pub checks_at_once: usize,
    /// How long a setup script or a check may run before it's stopped.
    pub script_timeout: std::time::Duration,
    /// Tell agents about failed checks and comments on their pull requests.
    pub watch_pull_requests: bool,
    /// A merged task goes into the archive with its conversation, rather than away for good.
    pub archive_merged: bool,
    /// A task whose pull request was merged on GitHub goes into the archive once it's idle.
    pub archive_merged_on_github: bool,
    /// Tasks archived more than this many days ago are deleted by themselves; None is never.
    pub delete_archived_after: Option<u32>,
    /// Keep the Mac from going to sleep while a task works.
    pub keep_awake: bool,
    /// Tasks the Claude limit stopped go on once it resets, and waiting ones start then.
    pub continue_after_limit: bool,
    /// An agent picks the model of each Task subagent, and a lead of each worker; otherwise
    /// they run on its own.
    pub subagents_pick_model: bool,
    /// What reviewers run on; None is the model of the agent they review.
    pub reviewer: Option<ModelChoice>,
    /// Every model switched on in Settings, of the providers that can run agents: what a lead
    /// may start a worker on.
    pub models: Vec<ModelChoice>,
    /// Built-in coding CLIs the user removed in Settings. Nothing new starts on them, but tasks
    /// that already run on one go on: their conversation can't move to another.
    pub removed_clis: Vec<String>,
    /// Delete folders no task owns, when nothing in them would be lost.
    pub clear_leftover_folders: bool,
    /// Agents get the code map's tools, and Vixen keeps a map of each project's code.
    pub code_map: bool,
    /// When the local base branch is only behind the remote one, a new task pulls it first,
    /// so the user's own checkout has what the task starts from.
    pub pull_base: bool,
    /// Agents the user started suggest one task per feature when asked for several at once,
    /// and start those tasks once the user agrees.
    pub split_requests: bool,
    /// Agents hear when their changes conflict with another task's, and leads when their workers' do.
    pub tell_conflicts: bool,
    /// Offer to keep the user's corrections as instructions of the project.
    pub offer_instructions: bool,
    /// Start a task's app when its worktree is ready and when it's opened, unless its
    /// project says otherwise.
    pub auto_start_dev_servers: bool,
    /// Linear, to read issues a task links to.
    pub linear: Option<tickets::Linear>,
    /// Sentry, for triggers that start tasks from its errors.
    pub sentry: Option<events::Sentry>,
    /// Agents' apps report what they did on each request, and agents read it.
    pub runtime_context: bool,
    /// Look for newer coding CLIs in the background, and install them while nothing uses them.
    pub update_coding_tools: bool,
    /// How commit messages and pull requests are written.
    pub writing: writing::Writing,
    /// How pull requests merge, one of `pull_request::MERGE_METHODS`, unless their project says otherwise.
    pub merge_method: String,
    /// What new tasks' branches start with.
    pub branch_prefix: String,
    /// The model picked in the project's settings can't run, as its provider is gone or switched
    /// off, so its agents get the Settings default.
    pub project_model_gone: bool,
}

impl Default for AgentOptions {
    fn default() -> Self {
        Self {
            model: None,
            provider: None,
            permission_mode: "auto".into(),
            effort: None,
            instructions: String::new(),
            max_agents: None,
            endpoints: HashMap::new(),
            search: None,
            vixen_tools: false,
            sandbox: false,
            worktree_when_needed: false,
            budget_usd: None,
            total: spending::Limits::default(),
            compact_at: DEFAULT_COMPACT_AT,
            review_rounds: auto_merge::DEFAULT_ROUNDS,
            checks_at_once: test_runner::DEFAULT_CHECKS_AT_ONCE,
            script_timeout: setup::DEFAULT_SCRIPT_TIMEOUT,
            watch_pull_requests: false,
            archive_merged: false,
            archive_merged_on_github: false,
            delete_archived_after: None,
            keep_awake: false,
            continue_after_limit: true,
            subagents_pick_model: true,
            reviewer: None,
            models: Vec::new(),
            removed_clis: Vec::new(),
            clear_leftover_folders: true,
            code_map: true,
            pull_base: false,
            split_requests: false,
            tell_conflicts: true,
            offer_instructions: true,
            auto_start_dev_servers: false,
            linear: None,
            sentry: None,
            runtime_context: false,
            update_coding_tools: false,
            writing: writing::Writing::default(),
            merge_method: "automatic".into(),
            branch_prefix: branches::DEFAULT_PREFIX.into(),
            project_model_gone: false,
        }
    }
}

impl AgentOptions {
    /// The provider and model an agent starts with: its own pick if it made one and that
    /// provider is still there, else the default. No endpoint means a coding CLI
    /// (`cli` says which). The bool says it fell back.
    fn resolve(&self, choice: Option<&ModelChoice>) -> (Option<&Endpoint>, Option<String>, bool) {
        let default = || (self.provider.as_ref().and_then(|id| self.endpoints.get(id)), self.model.clone());
        match choice {
            None => {
                let (route, model) = default();
                (route, model, self.project_model_gone)
            }
            Some(choice) if crate::providers::is_builtin(&choice.provider) => (None, (!choice.model.is_empty()).then(|| choice.model.clone()), false),
            Some(choice) => {
                if let Some(endpoint) = self.endpoints.get(&choice.provider) {
                    (Some(endpoint), (!choice.model.is_empty()).then(|| choice.model.clone()), false)
                } else {
                    let (route, model) = default();
                    (route, model, true)
                }
            }
        }
    }

    /// The provider a pick runs on, as Settings names it: `claude_code` for Claude Code's own
    /// sign-in, also when the pick's provider is gone and the default is Claude Code.
    fn provider_of(&self, choice: Option<&ModelChoice>) -> String {
        let known = |id: &str| crate::providers::is_builtin(id) || self.endpoints.contains_key(id);
        let picked = choice.map(|choice| choice.provider.as_str()).filter(|id| !id.is_empty());
        match picked {
            Some(id) if known(id) => id.to_string(),
            _ => self.provider.clone().filter(|id| known(id)).unwrap_or_else(|| crate::providers::CLAUDE_CODE.to_string()),
        }
    }

    /// Which runtime a pick runs on.
    fn runtime(&self, choice: Option<&ModelChoice>) -> Runtime {
        if self.resolve(choice).0.is_some() { Runtime::Engine } else { self.cli(choice) }
    }

    /// The coding CLI a pick without an endpoint runs in: its own provider's, or the Settings
    /// default's. Claude Code when neither names another.
    fn cli(&self, choice: Option<&ModelChoice>) -> Runtime {
        let provider = match choice {
            Some(choice) if crate::providers::is_builtin(&choice.provider) => Some(choice.provider.as_str()),
            _ => self.provider.as_deref(),
        };
        provider.and_then(Runtime::of_provider).unwrap_or(Runtime::ClaudeCode)
    }

    /// Refuse a pick the composer couldn't have offered.
    pub fn check(&self, choice: &ModelChoice) -> Result<(), String> {
        if self.removed_clis.contains(&choice.provider) {
            return Err("That provider was removed. Add it again on the Settings page.".into());
        }
        self.check_inherited(choice)
    }

    /// `check` for what an agent takes over from its parent: a task on a CLI that was removed
    /// since still gets its workers and reviews on it.
    fn check_inherited(&self, choice: &ModelChoice) -> Result<(), String> {
        if crate::providers::is_builtin(&choice.provider) {
            // Empty is the CLI's own default.
            return if choice.model.is_empty() { Ok(()) } else { crate::providers::validate_model_id(&choice.model) };
        }
        if !self.endpoints.contains_key(&choice.provider) {
            return Err("That provider isn't available to agents. Check it on the Settings page.".into());
        }
        if choice.model.is_empty() {
            return Err("Pick a model for this provider.".into());
        }
        crate::providers::validate_model_id(&choice.model)
    }
}

/// How to start Claude Code: the binary and the environment it runs in.
#[derive(Clone)]
pub struct Launch {
    pub claude: PathBuf,
    pub env: Vec<(String, String)>,
}

impl AgentManager {
    /// Load projects and agents saved in `data_dir`. Agents that were busy when
    /// Vixen quit come back idle: their conversation continues with `--resume`. Claude Code
    /// processes a crashed Vixen left running are stopped.
    pub fn new(host: Arc<dyn Host>, data_dir: PathBuf, worktree_root: PathBuf, launch: impl FnOnce() -> Launch + Send + 'static) -> Arc<Self> {
        let _ = std::fs::create_dir_all(data_dir.join("agents"));
        // Set aside when it doesn't read, so the next save can't overwrite every project.
        let projects: Vec<Project> = crate::config::read_or_set_aside(&data_dir.join(PROJECTS_FILE)).unwrap_or_default();

        let mut agents = HashMap::new();
        for entry in std::fs::read_dir(data_dir.join("agents")).into_iter().flatten().flatten() {
            if !is_task_file(&entry.path()) {
                continue;
            }
            // One that doesn't read stays as it is, for a newer Vixen that wrote it or for
            // recovering by hand: only tasks that loaded are ever saved, so nothing overwrites it.
            let read = std::fs::read(entry.path()).map_err(|e| e.to_string()).and_then(|json| serde_json::from_slice::<Saved>(&json).map_err(|e| e.to_string()));
            let mut saved = match read {
                Ok(saved) => saved,
                Err(error) => {
                    eprintln!("Vixen couldn't read the task in {} ({error}), so it leaves it out.", entry.path().display());
                    continue;
                }
            };
            saved.transcript.expire_permissions();
            archive::settle_after_closing(&mut saved);
            if account_switch::put_back(&mut saved.agent) {
                saved.transcript.push(Entry::Notice { text: "Vixen closed before the task went on on the other account, so it stays on this one.".into(), is_error: false });
            }
            match saved.agent.status {
                AgentStatus::Preparing => {
                    saved.agent.status = AgentStatus::Failed;
                    saved.agent.error = Some("Vixen closed before the worktree was ready. Discard this agent and start again.".into());
                }
                AgentStatus::Working | AgentStatus::NeedsYou => {
                    saved.agent.status = AgentStatus::Idle;
                    saved.agent.interrupted = true;
                    saved.transcript.push(Entry::Notice { text: "Vixen was closed while this agent was working.".into(), is_error: false });
                }
                AgentStatus::Idle | AgentStatus::Failed | AgentStatus::Queued => {}
            }
            agents.insert(saved.agent.id.clone(), saved);
        }
        side::settle_orphans(&mut agents, &projects);

        // Only once the agents are read, so they load as the Vixen that closed left them.
        stop_leftover_processes(&data_dir);
        mcp_file::remove_leftovers(&data_dir);
        attachments::forget_waiting(&data_dir);

        let usage = plan_usage::PlanUsage::load(data_dir.join(plan_usage::CLAUDE_FILE));
        let codex_usage = plan_usage::PlanUsage::load(data_dir.join(plan_usage::CODEX_FILE));
        let mut ledger: spending::Ledger = crate::config::read_or_set_aside(&data_dir.join(SPENDING_FILE)).unwrap_or_default();
        let unfinished = ledger.settle_after_closing(|id| agents.contains_key(id));
        count_unfinished_turns(&data_dir, &ledger, &mut agents, &unfinished);
        let code_maps = crate::code_map::CodeMaps::new(data_dir.join("code_maps"));
        let accounts = accounts::Accounts::load(&data_dir);
        let launch_slot = Arc::new(OnceLock::new());
        let slot = launch_slot.clone();
        std::thread::spawn(move || {
            let _ = slot.set(launch());
        });

        Arc::new_cyclic(|this| Self {
            this: this.clone(),
            host,
            data_dir,
            worktree_root,
            launch: launch_slot,
            projects: Mutex::new(projects),
            agents: Mutex::new(agents),
            running: Mutex::new(HashMap::new()),
            start_gates: Mutex::new(HashMap::new()),
            killed: Mutex::new(std::collections::HashSet::new()),
            written: Mutex::new(HashMap::new()),
            plans: Mutex::new(HashMap::new()),
            questions: Mutex::new(HashMap::new()),
            options: Mutex::new(AgentOptions::default()),
            accounts,
            limits: Mutex::default(),
            usage,
            codex_usage,
            spending: Mutex::new(ledger),
            spending_file: Mutex::new(()),
            spending_unsaved: AtomicBool::new(false),
            told_spending: Mutex::default(),
            stopping: Mutex::default(),
            dev: Mutex::new(HashMap::new()),
            dev_logs: Mutex::default(),
            dev_ending: Arc::default(),
            app_standings: Mutex::default(),
            starting_project_app: tokio::sync::Mutex::default(),
            keeps_apps_on: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            dev_stopped: Mutex::new(std::collections::HashSet::new()),
            https: Mutex::default(),
            settling_addresses: Mutex::default(),
            waiting_files: Mutex::default(),
            terminals: Mutex::new(HashMap::new()),
            actions: Mutex::default(),
            setup_gates: Mutex::new(HashMap::new()),
            setups: Mutex::default(),
            checkouts: Mutex::new(HashMap::new()),
            checks: Mutex::new(HashMap::new()),
            check_slots: check_slots::CheckSlots::new(test_runner::DEFAULT_CHECKS_AT_ONCE),
            continuing_all: AtomicUsize::new(0),
            advancing: Mutex::new(HashMap::new()),
            settling: Mutex::new(std::collections::HashSet::new()),
            finishing: Mutex::new(HashMap::new()),
            pull_request_looks: Mutex::default(),
            pull_request_follows: Mutex::default(),
            pull_request_check: tokio::sync::Mutex::default(),
            moving_bases: Mutex::default(),
            tools: OnceLock::new(),
            languages: OnceLock::new(),
            code_maps,
            coding_tools: cli_updates::CodingTools::default(),
            clean_up_failures: Mutex::new(HashMap::new()),
        })
    }

    /// Give agents Vixen's own tools. Set once, when the app starts.
    pub fn set_tools(&self, tools: Arc<dyn AgentTools>) {
        let _ = self.tools.set(tools);
    }

    /// Tasks without a pick of their own follow the default, which moves away from a CLI that's
    /// removed. Those whose conversation is in one of `removed` get it as their own pick, as
    /// their conversation can't move along. Called before the new options count, so the model
    /// is still the one they ran on.
    fn keep_on_removed_clis(&self, removed: &[String]) {
        if removed.is_empty() {
            return;
        }
        let mut kept = Vec::new();
        {
            let mut agents = self.agents.lock().unwrap();
            for saved in agents.values_mut().filter(|saved| saved.agent.choice.is_none() && saved.agent.session_id.is_some()) {
                let session = saved.agent.session_runtime;
                let Some(provider) = removed.iter().find(|id| session.is_some() && Runtime::of_provider(id) == session) else { continue };
                let options = self.options_for(&saved.agent.project_id);
                let model = options.model.clone().filter(|_| Some(options.runtime(None)) == session).unwrap_or_default();
                saved.agent.choice = Some(ModelChoice { provider: provider.clone(), model });
                self.persist(saved);
                kept.push(saved.agent.id.clone());
            }
        }
        for id in kept {
            self.emit_agent(&id);
        }
    }

    /// Used from the next time an agent's process starts; a running process keeps its settings.
    pub fn set_options(&self, options: AgentOptions) {
        let (turned_off, runtime_off) = (!options.code_map, !options.runtime_context);
        let continues = options.continue_after_limit;
        self.check_slots.set_limit(options.checks_at_once);
        let total = options.total;
        self.keep_on_removed_clis(&options.removed_clis);
        let was = std::mem::replace(&mut *self.options.lock().unwrap(), options);
        if was.total != total {
            self.tell_spending();
        }
        // Turned off, the code map keeps nothing about the projects' code.
        if was.code_map && turned_off {
            self.code_maps.forget_all();
        }
        // Turned off, nothing apps reported is kept, and nothing more is taken.
        if was.runtime_context
            && runtime_off
            && let Some(tools) = self.tools.get()
        {
            tools.runtime_context_off();
        }
        if was.continue_after_limit && !continues {
            self.cancel_limit_waits();
        }
        // A higher limit makes room for waiting tasks.
        self.start_queued();
    }

    /// The last seven days' spending, by project and by provider.
    pub fn spending(&self) -> spending::Spending {
        spending::Spending { reached: self.total_reached(), ..self.spending.lock().unwrap().week(&crate::clock::today()) }
    }

    /// Take a report of how full an agent's conversation is: one that leaves out the limit
    /// keeps the last known one.
    fn take_context(&self, id: &str, report: Context) {
        let known = self.with_agent(id, |saved| saved.agent.context).ok().flatten();
        let context = Context { used: report.used, limit: report.limit.or(known.and_then(|known| known.limit)) };
        // Claude Code repeats it for each part of a reply.
        if known != Some(context) && self.change(id, true, |saved| saved.agent.context = Some(context)).is_ok() {
            self.emit_agent(id);
        }
    }

    /// The spending of the last `days` days and how its tasks ended, for the usage history.
    pub fn usage_history(&self, days: i64) -> spending::History {
        self.spending.lock().unwrap().history(&crate::clock::today(), days)
    }

    /// Date what an agent just spent: on its task, its project and the provider and model it ran on.
    fn record_spending(&self, id: &str, project_id: &str, choice: Option<&ModelChoice>, cost_usd: f64) {
        if cost_usd > 0.0 {
            self.record_as(id, project_id, choice, cost_usd, spending::Ledger::add);
        }
    }

    /// Change the ledger by a cost of agent `id`, as `record` does, and save and show it.
    fn record_as(&self, id: &str, project_id: &str, choice: Option<&ModelChoice>, cost_usd: f64, record: impl FnOnce(&mut spending::Ledger, &str, &spending::Turn)) {
        let provider = self.options_for(project_id).provider_of(choice);
        let model = choice.map(|choice| choice.model.clone()).unwrap_or_default();
        // A worker's or reviewer's spending is its task's.
        let (task_id, title) = self.task_of(id);
        let turn = spending::Turn { project_id, provider: &provider, model: &model, task_id: &task_id, title: &title, cost_usd };
        record(&mut self.spending.lock().unwrap(), &crate::clock::today(), &turn);
        self.save_spending();
        self.tell_spending();
    }

    /// The task an agent works for: its own, or the one at the top of the agents that started
    /// it, such as the lead of a worker whose reviewer this is. Its id and title.
    fn task_of(&self, id: &str) -> (String, String) {
        let Ok(mut top) = self.agent(id) else { return (id.to_string(), String::new()) };
        // A few levels at most; the limit only guards against a loop in saved data.
        for _ in 0..8 {
            match top.parent_id.as_deref().or(top.side_of.as_deref()).and_then(|parent| self.agent(parent).ok()) {
                Some(parent) => top = parent,
                None => break,
            }
        }
        (top.id, top.title)
    }

    /// `agent` left: merged, or thrown away. The usage history counts it, and the tasks built
    /// on it move onto its base branch.
    fn ended(&self, agent: &Agent, merged: bool) {
        self.ended_as(agent, if merged { &stack::Left::Merged } else { &stack::Left::Discarded });
    }

    /// `agent` left as `left` says, squashed on GitHub, say.
    fn ended_as(&self, agent: &Agent, left: &stack::Left) {
        self.record_ending(agent, *left != stack::Left::Discarded);
        self.restack(agent, left);
    }

    /// Note how a task ended, for the usage history: merged, or thrown away. Workers and
    /// reviewers are part of their task, and a task that only looked had nothing to merge.
    fn record_ending(&self, agent: &Agent, merged: bool) {
        if agent.parent_id.is_some() || agent.role == Role::Reviewer || agent.looking {
            return;
        }
        // Merged, then thrown away here or cleared out of the archive: it was merged.
        if !merged && (agent.merged || agent.pull_request_watch.state == "MERGED") {
            return;
        }
        let outcome = if merged { spending::Outcome::Merged } else { spending::Outcome::Discarded };
        self.spending.lock().unwrap().end(&crate::clock::today(), &agent.id, &agent.title, &agent.project_id, outcome);
        self.save_spending();
    }

    /// Date what the code map saved an agent in `project_id`, and tell the usage card.
    fn record_saving(&self, project_id: &str, tokens: i64, cost_usd: f64) {
        self.spending.lock().unwrap().add_saved(&crate::clock::today(), project_id, tokens, cost_usd);
        self.save_spending();
        self.tell_spending();
    }

    fn save_spending(&self) {
        // Two agents finishing at once: whichever writes last writes both their spending,
        // not an older total it read before the other added its own.
        let _writing = self.spending_file.lock().unwrap();
        let json = serde_json::to_string(&*self.spending.lock().unwrap());
        if let Ok(json) = json {
            let saved = write_atomically(&self.data_dir.join(SPENDING_FILE), &json);
            // Kept in memory meanwhile, so the spending limits hold as well.
            self.spending_unsaved.store(saved.is_err(), Ordering::SeqCst);
            if let Err(error) = saved {
                eprintln!("{error}");
            }
        }
    }

    /// The Claude Code binary, once the login shell has been read.
    pub fn claude_path(&self) -> Option<PathBuf> {
        self.launch.get().map(|launch| launch.claude.clone())
    }

    /// How Claude Code starts, once the login shell has been read.
    pub async fn launch_ready(&self) -> Result<Launch, String> {
        let slot = self.launch.clone();
        tokio::task::spawn_blocking(move || slot.wait().clone()).await.map_err(|_| "Your login shell couldn't be read. Restart Vixen and try again.".to_string())
    }

    /// The PATH agents and their commands get, once the login shell has been read.
    pub fn agent_path(&self) -> Option<String> {
        self.launch.get().and_then(|launch| launch.env.iter().find(|(key, _)| key == "PATH").map(|(_, path)| path.clone()))
    }

    /// The login shell's environment, for programs Vixen runs on the user's behalf; Vixen's
    /// own until the shell has been read.
    pub fn login_env(&self) -> Vec<(String, String)> {
        self.launch.get().map_or_else(|| std::env::vars().collect(), |launch| launch.env.clone())
    }

    pub fn worktree_root(&self) -> &Path {
        &self.worktree_root
    }

    // ---- Projects -------------------------------------------------------------

    pub fn projects(&self) -> Vec<Project> {
        self.projects.lock().unwrap().clone()
    }

    pub fn add_project(&self, path: &Path) -> Result<Project, String> {
        if !git::is_repository(path) {
            return Err(format!("{} isn't a git repository.", path.display()));
        }
        let path = PathBuf::from(git::run(path, &["rev-parse", "--show-toplevel"])?.trim());
        let mut projects = self.projects.lock().unwrap();
        if let Some(existing) = projects.iter().find(|project| project.path == path) {
            return Ok(existing.clone());
        }

        let project = Project {
            id: new_id(),
            name: path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into()),
            base_branch: git::current_branch(&path)?,
            path,
            settings: ProjectSettings::default(),
            app: project_app::AppSettings::default(),
            scratch: false,
            dismissed_instructions: Vec::new(),
        };
        projects.push(project.clone());
        self.save_projects(&projects);
        drop(projects);
        self.tell_project_apps();
        Ok(project)
    }

    pub fn remove_project(&self, id: &str) -> Result<(), String> {
        if id == SCRATCH_ID {
            return Err("No project stays in Vixen, for chats about no project in particular.".into());
        }
        if self.agents.lock().unwrap().values().any(|saved| saved.agent.project_id == id) {
            return Err("Merge or discard this project's agents first, and delete its archived tasks.".into());
        }
        let mut projects = self.projects.lock().unwrap();
        projects.retain(|project| project.id != id);
        self.save_projects(&projects);
        drop(projects);
        self.tell_start_snapshots();
        self.forget_project_app(id);
        self.code_maps.forget(id);
        Ok(())
    }

    /// Give a project the name Vixen shows for it. Its folder keeps its name.
    pub fn rename_project(&self, id: &str, name: &str) -> Result<Project, String> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err("Give the project a name.".into());
        }
        if id == SCRATCH_ID {
            return Err("No project keeps its name, for chats about no project in particular.".into());
        }
        let mut projects = self.projects.lock().unwrap();
        // Mail is sorted into inboxes by project name, so two projects can't share one.
        if projects.iter().any(|project| project.id != id && project.name.eq_ignore_ascii_case(&name)) {
            return Err(format!("Another project is called “{name}” already. Choose another name."));
        }
        let project = projects.iter_mut().find(|project| project.id == id).ok_or("That project no longer exists.")?;
        project.name = name;
        let saved = project.clone();
        self.save_projects(&projects);
        drop(projects);
        self.tell_project_apps();
        Ok(saved)
    }

    /// Change how a project's worktrees are set up and its app is run, for agents started from now on.
    pub fn save_project_settings(&self, id: &str, settings: ProjectSettings) -> Result<Project, String> {
        settings.validate()?;
        let known = self.projects.lock().unwrap().iter().find(|project| project.id == id).map(|project| project.settings.defaults.clone());
        // One picked before its provider went away mustn't keep the rest from being saved.
        if let Some(model) = &settings.defaults.model
            && known.is_none_or(|known| known.model.as_ref() != Some(model))
        {
            self.options.lock().unwrap().check(model)?;
        }
        let saved = {
            let mut projects = self.projects.lock().unwrap();
            let project = projects.iter_mut().find(|project| project.id == id).ok_or("That project no longer exists.")?;
            project.settings = settings;
            let saved = project.clone();
            self.save_projects(&projects);
            saved
        };
        self.tell_start_snapshots();
        self.tell_project_apps();
        // On another model, a waiting task may no longer wait for the Claude limit.
        self.start_queued();
        Ok(saved)
    }

    /// Tell the services which snapshots projects start their tasks with: at launch, and when
    /// that may have changed.
    pub fn tell_start_snapshots(&self) {
        let projects = self.projects.lock().unwrap();
        let wanted = projects.iter().filter(|project| project.settings.own_database).filter_map(|project| project.settings.start_snapshot.clone()).collect();
        // Under the lock, so of two changes the last one is also told last.
        self.host.start_snapshots_changed(wanted);
    }

    /// Whether the repository has its own setup script.
    pub fn has_repo_script(&self, id: &str) -> Result<bool, String> {
        Ok(self.project(id)?.path.join(setup::REPO_SCRIPT).is_file())
    }

    /// Whether the repository has its own teardown script.
    pub fn has_repo_teardown(&self, id: &str) -> Result<bool, String> {
        Ok(self.project(id)?.path.join(setup::REPO_TEARDOWN).is_file())
    }

    /// The branches a new agent in this project can start from.
    pub fn branches(&self, project_id: &str) -> Result<Branches, String> {
        let project = self.project(project_id)?;
        git::fetch_in_background(&project.path);
        let of_tasks = self.task_branches(&project.id);
        let branches: Vec<String> = git::local_branches(&project.path)?.into_iter().filter(|branch| !branches::is_vixens(branch, &of_tasks)).collect();
        let remote = remote_bases(&project.path, &of_tasks);
        let current = git::current_branch(&project.path).ok();
        let default = default_start(&project.path, &branches, &remote, current.as_deref(), &project);
        Ok(Branches { default: Some(default), current, branches, remote, repositories: existing_branch::repositories(&project.path) })
    }

    /// A project by its id. The scratch project's repository is made the first time it's needed.
    fn project(&self, id: &str) -> Result<Project, String> {
        if id == SCRATCH_ID {
            return self.scratch_project();
        }
        self.projects.lock().unwrap().iter().find(|project| project.id == id).cloned().ok_or_else(|| "That project no longer exists.".to_string())
    }

    fn save_projects(&self, projects: &[Project]) {
        if let Ok(json) = serde_json::to_string_pretty(projects) {
            write_atomically_or_log(&self.data_dir.join(PROJECTS_FILE), &json);
        }
    }

    // ---- Agents ---------------------------------------------------------------

    pub fn views(&self) -> Vec<AgentView> {
        let agents = self.agents.lock().unwrap();
        let running = self.running.lock().unwrap();
        let mut views: Vec<AgentView> =
            agents.values().filter(|saved| saved.agent.archived.is_none()).map(|saved| self.view(saved, RunState::of(running.get(&saved.agent.id)))).collect();
        views.sort_by_key(|a| a.agent.created_at);
        views
    }

    pub fn transcript(&self, id: &str) -> Result<Vec<Entry>, String> {
        self.with_agent(id, |saved| saved.transcript.entries.clone())
    }

    /// Agents that finished unseen or are waiting on a decision; shown as the menu-bar count.
    pub fn attention_count(&self) -> usize {
        self.agents
            .lock()
            .unwrap()
            .values()
            // A side conversation shows on its task's own screen, not in the list.
            .filter(|saved| saved.agent.archived.is_none() && saved.agent.side_of.is_none())
            .filter(|saved| saved.agent.status == AgentStatus::NeedsYou || (saved.agent.unseen && saved.agent.status != AgentStatus::Working))
            .count()
    }

    /// An agent that follows the Settings page in everything.
    #[cfg(test)]
    pub fn create(self: &Arc<Self>, project_id: &str, prompt: &str) -> Result<AgentView, String> {
        self.create_with(project_id, prompt, None, None)
    }

    /// An agent on a model and effort of its own.
    #[cfg(test)]
    pub fn create_with(self: &Arc<Self>, project_id: &str, prompt: &str, choice: Option<ModelChoice>, effort: Option<String>) -> Result<AgentView, String> {
        self.create_picked(project_id, prompt, Picks { choice, effort, ..Picks::default() })
    }

    /// Start a schedule's task when it's due, and give its id. Unless the schedule lets runs
    /// overlap, skipped while the task its last run started still works, waits for the user or
    /// waits to start, so runs don't pile up.
    pub fn start_scheduled(self: &Arc<Self>, schedule: &crate::schedules::Schedule) -> Result<String, String> {
        let still = schedule.last_agent.as_deref().filter(|_| !schedule.overlap).and_then(|last| self.agent(last).ok()).filter(|last| {
            let busy = matches!(last.status, AgentStatus::Preparing | AgentStatus::Working | AgentStatus::NeedsYou | AgentStatus::Queued);
            last.archived.is_none() && (busy || last.limit_wait.is_some())
        });
        if let Some(last) = still {
            return Err(format!("{} a run, as “{}”, which its last run started, isn't done yet.", crate::schedules::SKIPPED, last.title));
        }
        self.create_picked(&schedule.project_id, &schedule.prompt, Picks::default()).map(|view| view.agent.id)
    }

    /// Start a new agent on `prompt` in its own worktree, with what the composer picked for it.
    /// Returns at once; the worktree is prepared and the agent started in the background.
    pub fn create_picked(self: &Arc<Self>, project_id: &str, prompt: &str, picks: Picks) -> Result<AgentView, String> {
        let role = if picks.lead { Role::Lead } else { Role::Solo };
        self.create_agent(project_id, prompt, picks, None, role, false)
    }

    /// Start an agent. Workers and reviewers come with the agent that started them.
    fn create_agent(self: &Arc<Self>, project_id: &str, prompt: &str, picks: Picks, parent: Option<&Agent>, role: Role, reports: bool) -> Result<AgentView, String> {
        let Picks { choice, effort, permission_mode, base_branch, lead: _, after, stacked_on, images, files, existing, reads_issue, issue, own_words, started_by } = picks;
        // Built on another task: its branch, with its work so far committed, is where this one starts.
        let below = match stacked_on.filter(|id| !id.is_empty()) {
            Some(id) if role == Role::Solo || role == Role::Lead => Some(self.stack_base(&id, project_id)?),
            _ => None,
        };
        let base_branch = below.as_ref().map(|below| below.branch.clone()).or(base_branch);
        let after = match after {
            Some(after) => {
                let first = self.agent(&after).map_err(|_| "The task it should follow no longer exists.".to_string())?;
                if first.project_id != project_id || first.role == Role::Reviewer {
                    return Err("It can only follow another task of the same project.".into());
                }
                follows(&first)?.then_some(after)
            }
            None => None,
        };
        check_effort(effort.as_deref())?;
        check_permission_mode(permission_mode.as_deref())?;
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("Tell the agent what to do.".into());
        }
        if let Some(choice) = &choice {
            let options = self.options.lock().unwrap();
            if parent.is_some_and(|parent| parent.choice.as_ref() == Some(choice)) { options.check_inherited(choice)? } else { options.check(choice)? }
        }
        let project = self.project(project_id)?;
        if role == Role::Reviewer {
            return self.create_reviewer(&project, prompt, parent.ok_or("A reviewer needs an agent to review.")?, choice, effort, reports);
        }
        let local = git::local_branches(&project.path)?;
        let remote = remote_bases(&project.path, &self.task_branches(&project.id));
        // A remote's branch, such as origin/main, starts from what's pushed; the agent merges
        // into the local branch of that name, made to follow the remote's if there isn't one.
        let from_remote = |branch: String| -> Result<(String, Option<String>), String> {
            match git::local_name(&branch) {
                Some(name) if local.iter().any(|own| own == name) => Ok((name.to_string(), Some(branch))),
                _ => Ok((git::track(&project.path, &branch)?, Some(branch))),
            }
        };
        let (base_branch, start_from) = match base_branch.filter(|branch| !branch.is_empty()) {
            Some(branch) if local.contains(&branch) => (branch, None),
            Some(branch) if remote.contains(&branch) => from_remote(branch)?,
            Some(branch) => return Err(format!("There's no branch '{branch}' in {}.", project.name)),
            None => match default_start(&project.path, &local, &remote, git::current_branch(&project.path).ok().as_deref(), &project) {
                start if remote.contains(&start) => from_remote(start)?,
                start => (start, None),
            },
        };
        if existing.as_ref().is_some_and(|existing| existing.branch == base_branch) {
            return Err(format!("New work goes into “{base_branch}”, so a task can't work on it directly. Start from it with a new branch instead."));
        }
        // Only now that nothing else refuses the task: committing changes the task below.
        if let Some(below) = &below {
            self.commit_below(below)?;
        }
        let stacked_on = below.map(|below| below.id);
        let title = title_from(prompt);
        let (branch, worktree) = self.free_branch(&project, &git::slugify(&title), None)?;
        let starts_now = after.is_none() && self.may_start(project_id, choice.as_ref(), parent.and_then(|parent| parent.claude_account.as_deref()));
        let now = Stamp::now();
        let existing_branch = existing.is_some();
        let (branch, pull_request) = existing.map_or((branch, None), |existing| (existing.branch, existing.pull_request));

        let agent = Agent {
            id: new_id(),
            side_of: None,
            started_by,
            parent_id: parent.map(|parent| parent.id.clone()),
            forked_from: None,
            session_fork: None,
            last_message: None,
            role,
            reports,
            unreported: false,
            after,
            project_id: project.id.clone(),
            title,
            branch,
            worktree,
            base_branch,
            start_from,
            existing_branch,
            base_commit: String::new(),
            session_id: None,
            status: if starts_now { AgentStatus::Preparing } else { AgentStatus::Queued },
            error: None,
            cost_usd: 0.0,
            tokens: Tokens::default(),
            context: None,
            code_map_saved: spending::CodeMapSaved::default(),
            unseen: false,
            named_by_user: false,
            pinned: false,
            on_hold: None,
            archived: None,
            restoring: None,
            choice,
            model: None,
            session_runtime: None,
            effort,
            permission_mode,
            pull_request,
            env: AgentEnv::default(),
            changed_files: Vec::new(),
            behind: 0,
            base_files: Vec::new(),
            snapshot: String::new(),
            base_conflicts: None,
            newest_base: String::new(),
            conflicts: BTreeMap::new(),
            told_conflicts: BTreeMap::new(),
            checkpoints: Vec::new(),
            ratings: Vec::new(),
            writers: Vec::new(),
            instruction_offer: None,
            note: None,
            interrupted: false,
            continuing: None,
            limit_wait: None,
            // An agent a task starts is part of it, so it runs on the same account.
            claude_account: parent.and_then(|parent| parent.claude_account.clone()),
            account_move: None,
            looking: false,
            budget_usd: self.options_for(project_id).budget_usd,
            pull_request_watch: pull_request::Watch::default(),
            merged: false,
            closes: None,
            reads_issue,
            issue,
            check: check::CheckState::default(),
            merge_when_ready: auto_merge::MergeWhenReady::default(),
            stacked_on,
            restack: stack::Owed::default(),
            created_at: now,
            updated_at: now,
        };
        let id = agent.id.clone();
        let along = Along { images: &images, files: &files, ..Along::default() };
        let stored = self.store(&id, &along)?;
        // Held until the task is added: another may have taken the branch since it was made ready.
        let mut agents = self.agents.lock().unwrap();
        if existing_branch && let Err(taken) = existing_branch::check_free(&agents, project_id, &agent.branch, None) {
            stored.discard();
            return Err(taken);
        }
        let mut transcript = Transcript::default();
        let typed_by_user = parent.is_none() && agent.started_by.is_none();
        transcript.push(Entry::User { text: prompt.to_string(), images: stored.images, files: stored.files, typed_by_user: Some(typed_by_user) });
        let saved = Saved {
            agent,
            transcript,
            savings: savings::Savings::default(),
            claude_total: None,
            background: None,
            held_back: total_limit::HeldBack::default(),
            viewed: BTreeMap::new(),
            subagents: Vec::new(),
            own_words: own_words.as_deref().filter(|_| parent.is_none()).and_then(corrections::kept_words).map(|words| (0, words)).into_iter().collect(),
            follow_ups: 0,
        };
        self.persist(&saved);
        let created = self.view(&saved, RunState::default());
        agents.insert(id.clone(), saved);
        drop(agents);
        self.sent(&along);
        self.host.emit("agent-changed", json!(created));
        if starts_now {
            self.launch(&id, project, prompt.to_string());
        }
        Ok(created)
    }

    /// Set the agent up and start it on its task, in the background.
    fn launch(self: &Arc<Self>, id: &str, project: Project, prompt: String) {
        let id = id.to_string();
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            // A task from an issue gets the issue, and its name.
            let (prompt, ticket) = manager.read_ticket(&id, prompt).await;
            let (prompt, pull_request) = manager.read_its_pull_request(&id, prompt).await;
            let ticket = pull_request.or(ticket);
            if manager.can_wait_for_worktree(&id) {
                match ticket {
                    Some(title) => manager.retitle(&id, title),
                    None => manager.name_later(&id, &prompt),
                }
                if let Err(error) = manager.start_looking(&id) {
                    manager.fail(&id, error);
                    return;
                }
                manager.start_launched(&id, prompt);
                return;
            }
            if let Some(title) = ticket {
                manager.rename_before_setup(&id, &project, &title);
            } else {
                manager.name_in_time(&id, &project, &prompt).await;
            }

            if let Err(error) = manager.prepare(&id, &project).await {
                manager.fail(&id, error);
                return;
            }
            manager.start_launched(&id, prompt);
        });
    }

    /// A model names the task while setup waits a moment for it. A name that comes in time
    /// names the branch too; a later one only renames the task.
    async fn name_in_time(self: &Arc<Self>, id: &str, project: &Project, prompt: &str) {
        let (named, name) = tokio::sync::oneshot::channel();
        let namer = self.clone();
        let (agent, request) = (id.to_string(), prompt.to_string());
        tauri::async_runtime::spawn(async move {
            let title = tokio::time::timeout(NAMING_LIMIT, namer.name_task(&agent, &request)).await.ok().flatten();
            if let Err(Some(title)) = named.send(title) {
                namer.retitle(&agent, title);
            }
        });
        if let Ok(Ok(Some(title))) = tokio::time::timeout(NAMING_WAIT, name).await {
            self.rename_before_setup(id, project, &title);
        }
    }

    /// Whether a new agent starts by only looking: a task on its own, when the user wants
    /// worktrees only when needed or it starts by planning, which changes nothing until the
    /// plan is approved. A lead's work, and its workers', start in worktrees, and so do agents
    /// in Codex and Gemini, which keep their conversation by the folder they start in.
    fn can_wait_for_worktree(&self, id: &str) -> bool {
        let options = self.options_of(id);
        self.with_agent(id, |saved| {
            let agent = &saved.agent;
            let planning = agent.permission_mode.as_deref().unwrap_or(&options.permission_mode) == engine::plan::PLAN;
            // On an existing branch, the project's own folder doesn't have what it's about.
            agent.role == Role::Solo
                && !agent.existing_branch
                && (options.worktree_when_needed || planning)
                && matches!(options.runtime(agent.choice.as_ref()), Runtime::ClaudeCode | Runtime::Engine)
        })
        .unwrap_or(false)
    }

    /// Name the task when the naming model answers. Its branch takes the name when its
    /// worktree is set up.
    fn name_later(self: &Arc<Self>, id: &str, prompt: &str) {
        let (manager, id, prompt) = (self.clone(), id.to_string(), prompt.to_string());
        tauri::async_runtime::spawn(async move {
            if let Ok(Some(title)) = tokio::time::timeout(NAMING_LIMIT, manager.name_task(&id, &prompt)).await {
                manager.retitle(&id, title);
            }
        });
    }

    /// Start an agent by only looking: in the empty folder its worktree will be in, which
    /// Claude Code keeps its conversation by, reading the project in place.
    fn start_looking(&self, id: &str) -> Result<(), String> {
        let worktree = self.worktree_of(id)?;
        std::fs::create_dir_all(&worktree).map_err(|e| format!("Couldn't make the folder for the agent's worktree, {}: {e}", worktree.display()))?;
        self.update(id, |saved| {
            saved.agent.looking = true;
            saved.agent.status = AgentStatus::Working;
        })
    }

    /// For a task that links to an issue: the first message with the issue added, and the
    /// issue's title to name the task by. As it was, without a title, when there's no issue
    /// or it can't be read; the conversation says which.
    async fn read_ticket(self: &Arc<Self>, id: &str, prompt: String) -> (String, Option<String>) {
        let (reading, issue) = self.with_agent(id, |saved| (saved.agent.reads_issue, saved.agent.issue.clone())).unwrap_or_default();
        let Some(link) = tickets::find(issue.as_deref().unwrap_or(&prompt)).filter(|_| reading != tickets::Reading::Nothing) else { return (prompt, None) };
        let slot = self.launch.clone();
        let Ok(launch) = tokio::task::spawn_blocking(move || slot.wait().clone()).await else { return (prompt, None) };
        let linear = self.options.lock().unwrap().linear.clone();
        let (prompt, title, notice) = match tickets::read(&link, &launch, linear.as_ref(), reading).await {
            Ok(ticket) => {
                let _ = self.update(id, |saved| saved.agent.closes = Some(ticket.closes.clone()));
                let notice = Entry::Notice { text: format!("Read the issue “{}” for the agent.", ticket.title), is_error: false };
                (format!("{prompt}\n\n{}", ticket.text), Some(ticket.title).filter(|title| !title.is_empty()), notice)
            }
            Err(error) => (prompt, None, Entry::Notice { text: format!("Vixen couldn't read the issue, so the agent starts with your message only. {error}"), is_error: true }),
        };
        if let Ok(index) = self.update(id, |saved| saved.transcript.push(notice)) {
            self.emit_entry(id, index);
        }
        (prompt, title)
    }

    /// Start a prepared agent on its first message.
    fn start_launched(self: &Arc<Self>, id: &str, prompt: String) {
        // The limit may have been reached while it was being set up.
        if self.hold_first(id, &prompt) {
            return;
        }
        let agent = id.to_string();
        let start = new_token();
        let (images, files) = self.with_agent(id, |saved| first_attached(&saved.transcript)).unwrap_or_default();
        let unheard = Unheard { start, text: self.told_for(id, &prompt), images, files };
        let _ = self.change(id, false, |saved| saved.held_back.unheard = vec![unheard]);
        let first = move |manager: &Arc<Self>| {
            manager.heard(&agent, start);
            manager.give_first_message(&agent, prompt);
        };
        if let Err(error) = self.start_then(id, Box::new(first)) {
            self.fail(id, error);
        }
    }

    /// The agent that started as `start` is given what waited for that.
    fn heard(&self, id: &str, start: u64) {
        let _ = self.change(id, false, |saved| saved.held_back.unheard.retain(|unheard| unheard.start != start));
    }

    /// Give an agent that just started its first message.
    fn give_first_message(&self, id: &str, prompt: String) {
        // The files as they were before the first turn, to go back to.
        let first = self.with_agent(id, |saved| saved.transcript.entries.iter().position(|entry| matches!(entry, Entry::User { .. }))).ok().flatten();
        if let Some(first) = first {
            // The conversation's first message: nothing comes before it.
            self.keep_checkpoint(id, first, self.snapshot(id), None);
            self.note_writer(id, first);
        }
        // Set up and running: the screen still shows "Setting up" until it hears so.
        self.emit_agent(id);
        let (images, files) = self.with_agent(id, |saved| first_attached(&saved.transcript)).unwrap_or_default();
        let prompt = self.told_for(id, &prompt);
        self.write(id, Input::User(attachments::message(&prompt, &images, &files)));
    }

    /// Send a follow-up. A stopped agent (after a restart, or a crash) is resumed first.
    pub fn send(self: &Arc<Self>, id: &str, text: &str) -> Result<(), String> {
        self.send_message(id, text, Along::default(), Sender::Vixen)
    }

    /// Send what the user wrote, with any images. Only this gives the check its tries again:
    /// a lead, reviewer or pull request telling the agent to fix it doesn't.
    pub fn send_from_user(self: &Arc<Self>, id: &str, text: &str, images: &[Upload]) -> Result<(), String> {
        self.send_with_files(id, text, images, &[])
    }

    /// `send_from_user`, with the waiting files that have the ids `files` too.
    pub fn send_with_files(self: &Arc<Self>, id: &str, text: &str, images: &[Upload], files: &[String]) -> Result<(), String> {
        self.send_typed(id, text, images, files, None)
    }

    /// `send_with_files`, from the message box, which knows the user's `own_words` in `text`:
    /// what they typed, without what they pasted. None when nobody can tell.
    pub fn send_typed(self: &Arc<Self>, id: &str, text: &str, images: &[Upload], files: &[String], own_words: Option<&str>) -> Result<(), String> {
        let along = Along { images, files, own_words, ..Along::default() };
        self.send_message(id, text, along, Sender::User)?;
        self.sent(&along);
        Ok(())
    }

    /// Send a message with what goes `along` with it.
    fn send_message(self: &Arc<Self>, id: &str, text: &str, along: Along, sender: Sender) -> Result<(), String> {
        let by_user = matches!(sender, Sender::User | Sender::Redo { .. } | Sender::Fix { .. });
        let typed_by_user = sender == Sender::User && !text.trim().is_empty();
        let text = match text.trim() {
            "" if along.is_empty() => return Ok(()),
            "" => along.request(),
            text => text,
        };
        // The user goes on with a merged task, so it stays. Before looking whether it's being
        // archived: either this comes first and it isn't, or the message is refused below.
        if by_user {
            self.keep_out_of_archive(id);
        }
        // Only what the user wrote is read as a command.
        let compact = commands::compact_instructions(text).filter(|_| by_user && along.is_empty());
        // Looked at again as the turn starts; here, a refused one leaves no trace in the task.
        if sender == Sender::Task {
            let held = self.is_on_hold(id);
            if let Some(refusal) = self.with_agent(id, |saved| started::refusal(saved, held))? {
                return Err(refusal.into());
            }
        }
        let choice = self.with_agent(id, |saved| saved.agent.choice.clone())?;
        let runtime = self.options_of(id).runtime(choice.as_ref());
        if let Some(refusal) = compact.and_then(|instructions| commands::compact_refusal(runtime, instructions)) {
            return Err(refusal.into());
        }
        if compact.is_some() && matches!(self.with_agent(id, |saved| saved.agent.status)?, AgentStatus::Working | AgentStatus::NeedsYou) {
            return Err(commands::COMPACT_WHILE_BUSY.into());
        }
        if sender != Sender::Moved && self.with_agent(id, |saved| saved.agent.account_move.is_some())? {
            return Err(account_switch::MOVING.into());
        }
        // Gone on already, it may be in its check by now, which this mustn't stop.
        let continues = matches!(sender, Sender::Continue | Sender::ContinueAll);
        if continues && !self.with_agent(id, |saved| continue_all::stopped_part_way(&saved.agent))? {
            return Err(continue_all::NOTHING_TO_CONTINUE.into());
        }
        // Its branch is being changed under it: a turn now would work in a half-done rebase.
        if self.is_settling(id) {
            return Err(stack::SETTLING.into());
        }
        // Being merged, committed or otherwise changed with git: a turn now would have its
        // half-written files merged with the rest, or change them under git.
        if let Some(doing) = self.git_work_on(id) {
            return Err(doing.into());
        }
        // Refused before a check is stopped for it: that check still ends the turn.
        if self.is_archived(id) {
            return Err(ARCHIVED.into());
        }
        if let Some((budget, _)) = self.allowance(id).filter(|(budget, spent)| spent >= budget) {
            if self.only_reads(id) {
                return Err(format!("This task has spent its ${budget:.2} limit. Allow it more to keep asking."));
            }
            return Err(format!("This agent has spent its ${budget:.2} limit. Allow it more to keep going."));
        }
        if self.total_reached().is_some() && sender == Sender::ByItself {
            return self.hold_back(id, text);
        }
        self.within_total()?;
        // A message while the check runs takes the turn over: the check runs again after it. An
        // agent's follow-up doesn't: that turn isn't done.
        if sender != Sender::Task && self.stop_check(id, true) {
            let _ = self.change(id, false, |saved| saved.agent.status = AgentStatus::Idle);
        }
        let status = self.with_agent(id, |saved| saved.agent.status)?;
        if status == AgentStatus::Preparing {
            return Err("The agent is still being set up. Try again in a moment.".into());
        }
        if status == AgentStatus::Queued {
            return Err("This task hasn't started yet. Start it now, or wait for its turn.".into());
        }
        // Setup failed before its worktree was made: there's no folder to run it in.
        if status == AgentStatus::Failed && self.with_agent(id, |saved| saved.agent.base_commit.is_empty() && !saved.agent.looking)? {
            return Err("This agent's worktree was never set up. Discard it and start the task again.".into());
        }
        // Between turns, a run started before a change to its model, effort or permission mode makes way for one with it.
        let stale = self.running.lock().unwrap().get(id).is_some_and(|process| process.stale);
        if stale && matches!(status, AgentStatus::Idle | AgentStatus::Failed) {
            self.kill(id);
        }

        // A message that starts a turn gets a snapshot of the files from before it; one sent
        // while the agent works joins that turn.
        let snapshot = if matches!(status, AgentStatus::Idle | AgentStatus::Failed) {
            // A Stop that found nothing to stop isn't about this turn.
            self.stopping.lock().unwrap().remove(id);
            self.snapshot(id)
        } else {
            None
        };
        let stored = self.store(id, &along)?;
        let images = [along.kept_images, &stored.images].concat();
        let files = [along.kept_files, &stored.files].concat();
        let started = self.change_held(id, true, |saved, held| {
            // Git work may have begun since the look above. It marks itself first and then looks whether the agent
            // works, while this sets it working under the same lock it looks under. So one waits.
            if self.is_settling(id) {
                return Err(stack::SETTLING);
            }
            if let Some(doing) = self.git_work_on(id) {
                return Err(doing);
            }
            // Claimed for a move since the look above: only that may have it go on now.
            if sender != Sender::Moved && saved.agent.account_move.is_some() {
                return Err(account_switch::MOVING);
            }
            // Only the user, or news for them, brings a task back from hold: the start below does.
            if held && matches!(sender, Sender::AfterLimit | Sender::WithinTotal { .. } | Sender::ByItself | Sender::ContinueAll) {
                return Err(hold::HELD);
            }
            if sender == Sender::Task
                && let Some(refusal) = started::refusal(saved, held)
            {
                return Err(refusal);
            }
            if sender == Sender::Moved && !account_switch::take_off(&mut saved.agent) {
                return Err(limits::NOT_WAITING);
            }
            // Looked at again as it's set: another message may have started a turn meanwhile.
            if compact.is_some() && matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou) {
                return Err(commands::COMPACT_WHILE_BUSY);
            }
            // The same for a task that goes on after the limit: a message sent meanwhile, or
            // the user cancelling it, ended the wait.
            if sender == Sender::AfterLimit && saved.agent.limit_wait.is_none() {
                return Err(limits::NOT_WAITING);
            }
            if matches!(sender, Sender::WithinTotal { .. }) && !saved.agent.limit_wait.is_some_and(|wait| wait.spending) {
                return Err(limits::NOT_WAITING);
            }
            // And for one that Vixen closed on: another click or message had it go on, or a hold
            // took the turn it was given with the others.
            let still = if sender == Sender::ContinueAll { continue_all::is_starting(&saved.agent) } else { continue_all::stopped_part_way(&saved.agent) };
            if continues && !still {
                return Err(continue_all::NOTHING_TO_CONTINUE);
            }
            // And for a reply redone: only once, and not when the task went on meanwhile.
            if let Sender::Redo { reply } = sender
                && !(matches!(saved.agent.status, AgentStatus::Idle | AgentStatus::Failed) && redo::is_last_reply(&saved.transcript.entries, reply))
            {
                return Err(redo::MOVED_ON);
            }
            // Last, as it notes what the agent hears: nothing refuses the message after this.
            if let Sender::Fix { problem, ask } = sender {
                pull_request_status::take_fix(saved, problem, ask, text)?;
            }
            saved.agent.limit_wait = None;
            let before = std::mem::replace(&mut saved.agent.status, AgentStatus::Working);
            saved.agent.error = None;
            saved.agent.unseen = false;
            saved.agent.interrupted = false;
            saved.agent.continuing = None;
            if by_user {
                saved.agent.check.failures = 0;
                saved.follow_ups = 0;
            }
            // At work, it may wait for its CLI's update, which gives it these itself. A command goes by itself.
            let keeps = !matches!(before, AgentStatus::Idle | AgentStatus::Failed) || compact.is_some();
            let mut held_back = std::mem::take(&mut saved.held_back);
            if keeps {
                saved.held_back.unheard = std::mem::take(&mut held_back.unheard);
            }
            let first = held_back.first.map(|first| (first, first_attached(&saved.transcript)));
            // Its own words have them already when that's what it goes on with, but for any that came since.
            let missed = match sender {
                Sender::WithinTotal { told } => held_back.messages.split_off(told.min(held_back.messages.len())),
                _ => held_back.messages,
            };
            let shown: Vec<usize> =
                missed.iter().map(|text| saved.transcript.push(Entry::User { text: text.clone(), images: Vec::new(), files: Vec::new(), typed_by_user: Some(false) })).collect();
            let index = saved.transcript.push(Entry::User { text: text.to_string(), images: images.clone(), files: files.clone(), typed_by_user: Some(typed_by_user) });
            if let Some(words) = along.own_words.filter(|_| typed_by_user).and_then(corrections::kept_words) {
                saved.own_words.insert(index, words);
            }
            Ok((index, saved.agent.last_message.clone(), (held_back.unheard, first), (missed, shown)))
        });
        // Refused after all: nothing in the conversation would lead to what was saved for it.
        let (index, after, (unheard, first), (missed, shown)) = started.and_then(|started| started.map_err(String::from)).inspect_err(|_| stored.discard())?;
        self.keep_checkpoint(id, index, snapshot, after);
        // One sent while the agent works joins a turn whose model is noted already.
        if matches!(status, AgentStatus::Idle | AgentStatus::Failed) {
            self.note_writer(id, index);
        }
        for shown in shown {
            self.emit_entry(id, shown);
        }
        self.emit_entry(id, index);
        // From idle, failed or asking: later events of the turn don't change the status
        // again, so the screen hears now that it works.
        if status != AgentStatus::Working {
            self.emit_agent(id);
            self.host.attention_changed();
        }
        self.look_for_correction(id, index);

        let agent = id.to_string();
        let moved = sender == Sender::Moved;
        let mut text = if by_user { self.told_for(id, text) } else { text.to_string() };
        let itself = text.clone();
        for missed in missed.iter().rev() {
            text = format!("{missed}\n\n---\n\n{text}");
        }
        let start = new_token();
        // Held back by the spending limit, its first message goes along now. So does what an agent
        // that couldn't start never got.
        let first = first.map(|(first, (images, files))| {
            let text = if self.started_by_agent(id) { first } else { self.told_for(id, &first) };
            Unheard { start, text, images, files }
        });
        let before: Vec<Unheard> = first.into_iter().chain(unheard).map(|unheard| Unheard { start, ..unheard }).collect();
        // Until the agent has them, in case it doesn't start. Only having it go on says nothing new.
        let goes_on = matches!(sender, Sender::Continue | Sender::ContinueAll | Sender::AfterLimit | Sender::Moved) || text == TRY_AGAIN || compact.is_some();
        let new = if goes_on { missed.join("\n\n---\n\n") } else { text.clone() };
        let own = (!new.is_empty()).then(|| Unheard { start, text: new, images: images.clone(), files: files.clone() });
        let _ = self.change(id, false, |saved| saved.held_back.unheard.extend(before.iter().cloned().chain(own)));
        text = before.iter().map(|unheard| unheard.text.as_str()).chain([text.as_str()]).collect::<Vec<_>>().join("\n\n");
        let images: Vec<PathBuf> = before.iter().flat_map(|unheard| unheard.images.clone()).chain(images).collect();
        let files: Vec<AttachedFile> = before.into_iter().flat_map(|unheard| unheard.files).chain(files).collect();
        // Claude Code compacts when it's sent the command, as it runs its other ones.
        let by_request = compact.filter(|_| runtime != Runtime::ClaudeCode).map(str::to_string);
        // Once started: starting may leave a note for the agent, such as a fork's summary.
        let give = move |manager: &Arc<Self>| {
            manager.heard(&agent, start);
            let input = if let Some(instructions) = by_request {
                Input::Compact { instructions }
            } else {
                let told = manager.with_note_beside(&agent, text);
                if moved && let Some(along) = told.strip_suffix(&itself).map(str::trim).filter(|along| !along.is_empty()) {
                    let _ = manager.update(&agent, |saved| saved.agent.account_move.as_mut().map(|moving| moving.told = Some(along.to_string())));
                }
                Input::User(attachments::message(&manager.with_background(&agent, told), &images, &files))
            };
            manager.write(&agent, input);
        };
        if self.needs_worktree_first(id) {
            let (manager, id) = (self.clone(), id.to_string());
            tauri::async_runtime::spawn(async move {
                let started = match manager.set_up_now(&id).await {
                    Ok(_) => manager.start_then(&id, Box::new(give)),
                    Err(error) => Err(format!("Vixen couldn't set up this task's worktree. {error}")),
                };
                if let Err(error) = started {
                    manager.fail(&id, error);
                }
            });
            return Ok(());
        }
        if let Err(error) = self.start_then(id, Box::new(give)) {
            self.fail(id, error.clone());
            return Err(error);
        }
        Ok(())
    }

    /// Pick up a turn that stopped part-way, because Vixen closed, the agent failed or the
    /// Claude limit was reached.
    pub fn continue_agent(self: &Arc<Self>, id: &str) -> Result<(), String> {
        if self.with_agent(id, |saved| saved.agent.limit_wait.is_some())? {
            // Asked by the user, so also when it's on hold.
            self.within_total()?;
            self.take_off_hold(id)?;
            if self.with_agent(id, |saved| saved.agent.limit_wait.is_some_and(|wait| wait.spending))? {
                return self.go_on_within_total(id);
            }
            return self.go_on_after_limit(id);
        }
        let (status, interrupted) = self.with_agent(id, |saved| (saved.agent.status, saved.agent.interrupted))?;
        match (status, interrupted) {
            (AgentStatus::Idle, true) => self.send_message(id, continue_all::CARRY_ON, Along::default(), Sender::Continue),
            (AgentStatus::Failed, _) => self.send(id, TRY_AGAIN),
            _ => Err(continue_all::NOTHING_TO_CONTINUE.into()),
        }
    }

    pub fn answer_permission(self: &Arc<Self>, id: &str, request_id: &str, allow: bool) -> Result<(), String> {
        // A plan has answers of its own; allowing it approves it as written.
        if self.is_pending_plan(id, request_id) {
            if !allow {
                return Err("Approve the plan, or say what should change in it.".into());
            }
            return self.approve_plan(id, request_id, &self.default_mode_after_plan(id), None);
        }
        if self.with_agent(id, |saved| saved.transcript.pending_question(request_id).is_some())? {
            return Err("This is a question. Pick an option or write an answer.".into());
        }
        let ((index, input), back_to_work) = self
            .update(id, |saved| {
                let decided = saved.transcript.decide(request_id, allow);
                let back_to_work = decided.is_some() && saved.transcript.pending_permissions() == 0;
                if back_to_work {
                    saved.agent.status = AgentStatus::Working;
                }
                decided.map(|decided| (decided, back_to_work))
            })?
            .ok_or("That request was already answered.")?;

        self.emit_entry(id, index);
        // The screen still shows "Waiting for your approval" until it hears the agent works again.
        if back_to_work {
            self.emit_agent(id);
            self.host.attention_changed();
        }
        self.write(id, Input::Permission { request_id: request_id.to_string(), allow, input });
        Ok(())
    }

    /// Change how hard the agent thinks, from its next message.
    pub fn set_effort(&self, id: &str, effort: Option<String>) -> Result<(), String> {
        check_effort(effort.as_deref())?;
        self.reconfigure(id, |agent| agent.effort = effort)
    }

    /// Change what the agent may do without asking, from its next message.
    pub fn set_permission_mode(&self, id: &str, mode: Option<String>) -> Result<(), String> {
        check_permission_mode(mode.as_deref())?;
        self.reconfigure(id, |agent| agent.permission_mode = mode)
    }

    /// Change the model the agent runs on, from its next message. The conversation goes on
    /// in the same runtime only: Claude Code's session can't move into the engine, nor back.
    pub fn set_model(&self, id: &str, choice: Option<ModelChoice>) -> Result<(), String> {
        let target = {
            let options = self.options_of(id);
            if let Some(choice) = &choice {
                options.check(choice)?;
            }
            options.runtime(choice.as_ref())
        };
        let current = self.with_agent(id, |saved| self.runtime(&saved.agent))?;
        if let Some(current) = current.filter(|current| *current != target) {
            return Err(match (current, target) {
                (Runtime::Engine, _) => format!("This conversation runs on another provider, so {} can't continue it. Start a new agent for {}.", target.name(), target.name()),
                (_, Runtime::Engine) => format!("This conversation runs in {}, so another provider can't continue it. Start a new agent for that provider.", current.name()),
                _ => format!("This conversation runs in {}, so {} can't continue it. Start a new agent for {}.", current.name(), target.name(), target.name()),
            });
        }
        self.reconfigure(id, |agent| agent.choice = choice)
    }

    /// Save a change to how the agent runs. An idle agent is stopped so the next message
    /// starts it again with its conversation and the change; a busy one is restarted before
    /// the next message that finds it idle.
    fn reconfigure(&self, id: &str, change: impl FnOnce(&mut Agent)) -> Result<(), String> {
        self.update(id, |saved| {
            change(&mut saved.agent);
            // In the same step, so a message that comes now has it started again first.
            if let Some(process) = self.running.lock().unwrap().get_mut(id) {
                process.stale = true;
            }
        })?;
        self.stop_if_idle(id);
        self.emit_agent(id);
        Ok(())
    }

    /// Stop the agent's process unless a turn runs in it, or a message just started one.
    fn stop_if_idle(&self, id: &str) {
        let process = {
            // Held throughout: a message sets it working under this lock before it looks for a process.
            let agents = self.agents.lock().unwrap();
            let idle = agents.get(id).is_some_and(|saved| matches!(saved.agent.status, AgentStatus::Idle | AgentStatus::Failed));
            idle.then(|| self.take_process(id)).flatten()
        };
        if let Some(process) = process {
            self.forget_plans(id);
            self.end_process(id, process);
        }
    }

    /// Interrupt the current turn; the agent stays available for follow-ups.
    pub fn stop(&self, id: &str) -> Result<(), String> {
        if self.stop_check(id, false) {
            return Ok(());
        }
        // Waiting for its CLI's update: it doesn't start once that's done.
        if self.coding_tools.stop_waiting(id) {
            if self.give_up_move(id, "You stopped it before it started.") {
                return Ok(());
            }
            let index = self.update(id, |saved| {
                saved.agent.status = AgentStatus::Idle;
                // Called back by the user, so the next message doesn't bring it along.
                saved.held_back.unheard.clear();
                saved.agent.unreported = saved.agent.reports;
                saved.transcript.push(Entry::Notice { text: "Stopped before it started.".into(), is_error: false })
            })?;
            self.emit_entry(id, index);
            self.emit_agent(id);
            self.host.attention_changed();
            // Its turn is over like any other: who waited on it goes on.
            self.review_failed(id);
            self.report_after_turn(id);
            self.start_queued();
            return Ok(());
        }
        if !self.running.lock().unwrap().contains_key(id) {
            return Err("The agent isn't running.".into());
        }
        // Stopped by the user, it doesn't go on by itself: also when the limit is reached as it stops.
        self.stopping.lock().unwrap().insert(id.to_string(), total_limit::StoppedBy::User);
        self.write(id, Input::Interrupt);
        Ok(())
    }

    pub fn mark_seen(&self, id: &str) -> Result<(), String> {
        let changed = self.update(id, |saved| std::mem::replace(&mut saved.agent.unseen, false))?;
        if changed {
            self.host.attention_changed();
        }
        Ok(())
    }

    /// The agent's changes, and the fingerprint of the files they show, which `merge_reviewed` takes.
    pub async fn diff(&self, id: &str) -> Result<diff::AgentDiff, String> {
        let (worktree, base, viewed) = self.with_agent(id, |saved| (saved.agent.worktree.clone(), saved.agent.base_commit.clone(), saved.viewed.clone()))?;
        if base.is_empty() {
            return Ok(diff::AgentDiff { files: Vec::new(), fingerprint: String::new(), viewed });
        }
        let (raw, fingerprint) = tokio::task::spawn_blocking(move || git::diff(&worktree, &base)).await.map_err(|e| e.to_string())??;
        Ok(diff::AgentDiff { files: diff::parse(&raw), fingerprint, viewed })
    }

    // ---- Dev servers ------------------------------------------------------------

    /// One agent, as saved.
    pub fn agent(&self, id: &str) -> Result<Agent, String> {
        self.with_agent(id, |saved| saved.agent.clone())
    }

    /// The project whose inbox gets mail an app sent signed in as `smtp_user`: an agent's app
    /// signs in as the agent, and any other app can sign in with its project's name.
    pub fn inbox_for(&self, smtp_user: &str) -> Option<String> {
        let project_id = self.agents.lock().unwrap().values().find(|saved| saved.agent.env.mail_user.as_deref() == Some(smtp_user)).map(|saved| saved.agent.project_id.clone());
        let projects = self.projects();
        match project_id {
            Some(id) => projects.into_iter().find(|project| project.id == id).map(|project| project.name),
            None => projects.into_iter().find(|project| project.name.eq_ignore_ascii_case(smtp_user)).map(|project| project.name),
        }
    }

    /// The apps webhooks can be sent to: each project's own checkout, at the address its
    /// `.env` gives, and each agent whose worktree has an app of its own.
    pub fn webhook_targets(&self) -> Vec<crate::webhooks::Target> {
        let projects = self.projects();
        let mut targets: Vec<crate::webhooks::Target> = projects
            .iter()
            .filter(|project| !project.scratch)
            .map(|project| {
                let env_file = project.path.join(".env");
                // The app Vixen runs now, or else the one its `.env` says the user runs.
                let app_url = self.running_app_url(project).map_or_else(
                    || {
                        std::fs::read_to_string(&env_file)
                            .map_err(|_| "It has no .env, so Vixen doesn't know where its app answers.".to_string())
                            .and_then(|text| environment::local_app_url(&text))
                    },
                    Ok,
                );
                crate::webhooks::Target {
                    id: format!("project:{}", project.id),
                    label: project.name.clone(),
                    project: project.name.clone(),
                    app_url,
                    env_file: Some(env_file),
                    add_key: false,
                }
            })
            .collect();
        let mut agents: Vec<Agent> = self.agents.lock().unwrap().values().filter(|saved| saved.agent.archived.is_none()).map(|saved| saved.agent.clone()).collect();
        agents.sort_by_key(|agent| agent.created_at);
        for agent in agents {
            // On its port: the HTTPS address is for browsers.
            let Some(url) = agent.env.plain_url() else { continue };
            let project = projects.iter().find(|project| project.id == agent.project_id).map(|project| project.name.clone()).unwrap_or_default();
            targets.push(crate::webhooks::Target {
                id: format!("agent:{}", agent.id),
                label: agent.title,
                project,
                app_url: Ok(url),
                env_file: (!agent.env.env_in_git).then(|| agent.worktree.join(".env")),
                add_key: true,
            });
        }
        targets
    }

    pub fn worktree_of(&self, id: &str) -> Result<PathBuf, String> {
        self.with_agent(id, |saved| saved.agent.worktree.clone())
    }

    /// Stop every agent process; used when Vixen quits.
    pub fn stop_all(&self) {
        self.quitting.store(true, Ordering::SeqCst);
        let ids: Vec<String> = self.running.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.kill(&id);
        }
        let servers: Vec<String> = self.dev.lock().unwrap().keys().cloned().collect();
        let mut apps: Vec<u32> = servers.iter().filter_map(|id| self.take_dev_server(id)).collect();
        apps.extend(self.dev_ending.lock().unwrap().values().flatten());
        let terminals: Vec<String> = self.terminals.lock().unwrap().keys().cloned().collect();
        for id in terminals {
            self.close_terminal(&id);
        }
        let checks: Vec<String> = self.checks.lock().unwrap().keys().cloned().collect();
        for id in checks {
            self.stop_check(&id, true);
        }
        self.quit_setups();
        // Last, as it waits for them to be gone.
        self.stop_all_actions(apps);
    }

    // ---- Internals ------------------------------------------------------------

    fn finishable(&self, id: &str) -> Result<(Agent, Project), String> {
        let agent = self.with_agent(id, |saved| saved.agent.clone())?;
        if agent.archived.is_some() {
            return Err(ARCHIVED.into());
        }
        match agent.status {
            AgentStatus::Queued => Err("This task hasn't started yet.".into()),
            AgentStatus::Preparing => Err("The agent is still being set up.".into()),
            AgentStatus::Working | AgentStatus::NeedsYou => Err("The agent is still working. Wait for it to finish, or stop it first.".into()),
            _ if agent.looking => Err("This task hasn't changed anything, so there's nothing to merge.".into()),
            _ if agent.base_commit.is_empty() => Err("This agent has no worktree to merge.".into()),
            _ => Ok((agent.clone(), self.project(&agent.project_id)?)),
        }
    }

    /// Ask a small, fast model for a short title: Claude Code's Haiku for Claude Code agents,
    /// the agent's own model for the others. None if it couldn't.
    async fn name_task(&self, id: &str, prompt: &str) -> Option<String> {
        let answer = self.ask_small_model(id, NAMING_SYSTEM, &naming_question(prompt)).await?;
        clean_title(&answer)
    }

    /// Ask a small, fast model one question about the agent's work: Claude Code's Haiku for
    /// Claude Code agents, the agent's own model for the others. None if it couldn't answer.
    async fn ask_small_model(&self, id: &str, system: &str, question: &str) -> Option<String> {
        self.ask_small_model_priced(id, system, question).await?.0.text
    }

    /// `ask_small_model`, with what the answer cost and the model that gave it, for the ledger.
    async fn ask_small_model_priced(&self, id: &str, system: &str, question: &str) -> Option<(engine::OneAnswer, Option<ModelChoice>)> {
        let choice = self.with_agent(id, |saved| saved.agent.choice.clone()).ok()?;
        let picked = {
            let options = self.options_of(id);
            let (endpoint, model, _) = options.resolve(choice.as_ref());
            endpoint.cloned().zip(model)
        };
        if let Some((endpoint, model)) = picked {
            engine::ask_once_priced(endpoint, model, system, question, engine::SHORT_ANSWER).await.ok().map(|answer| (answer, choice))
        } else {
            // A quick question doesn't wait for Claude Code to finish updating.
            let _lease = self.coding_tools.try_use(cli::CLAUDE.program)?;
            let launch = self.launch_for(id).await.ok()?;
            let ran_on = ModelChoice { provider: crate::providers::CLAUDE_CODE.into(), model: SMALL_CLAUDE_MODEL.into() };
            ask_claude_once(&launch, &self.data_dir, Some(SMALL_CLAUDE_MODEL), system, question).await.map(|answer| (answer, Some(ran_on)))
        }
    }

    /// Ask the agent's own model one question about its work, outside its conversation, so
    /// the agent and its transcript are left alone: its provider's model in the engine, or a
    /// one-off Claude Code on its model. None when the model couldn't answer in `room`, and
    /// for agents in Codex or Gemini, whose CLIs only take questions inside a session.
    async fn ask_own_model(&self, id: &str, system: &str, question: &str, room: engine::Room) -> Option<String> {
        let choice = self.with_agent(id, |saved| saved.agent.choice.clone()).ok()?;
        let (endpoint, model, runtime) = {
            let options = self.options_of(id);
            let (endpoint, model, _) = options.resolve(choice.as_ref());
            (endpoint.cloned(), model, options.runtime(choice.as_ref()))
        };
        match (runtime, endpoint, model) {
            (Runtime::Engine, Some(endpoint), Some(model)) => engine::ask_once(endpoint, model, system, question, room).await.ok(),
            // Without a model of its own, the agent runs on Claude Code's default, and so does the question.
            (Runtime::ClaudeCode, _, model) => {
                let _lease = self.coding_tools.try_use(cli::CLAUDE.program)?;
                let launch = self.launch_for(id).await.ok()?;
                tokio::time::timeout(room.timeout, ask_claude_once(&launch, &self.data_dir, model.as_deref(), system, question)).await.ok().flatten()?.text
            }
            _ => None,
        }
    }

    /// Whether the agent's small model is its own model, as it is on a provider's API: then
    /// asking the small model after its own one failed would only ask the same model again.
    fn small_model_is_own(&self, id: &str) -> bool {
        let Ok(choice) = self.with_agent(id, |saved| saved.agent.choice.clone()) else { return false };
        let options = self.options_of(id);
        let (endpoint, model, _) = options.resolve(choice.as_ref());
        endpoint.is_some() && model.is_some()
    }

    /// Before the worktree exists: take the model's title, and a branch and folder named after it.
    fn rename_before_setup(&self, id: &str, project: &Project, title: &str) {
        let slug = git::slugify(title);
        // A branch that was there before the task keeps its name.
        if slug.is_empty() || self.with_agent(id, |saved| saved.agent.existing_branch).unwrap_or(false) {
            return self.retitle(id, title.to_string());
        }
        // No branch can have the prefix: making its worktree says why.
        let Ok((branch, worktree)) = self.free_branch(project, &slug, Some(id)) else {
            return self.retitle(id, title.to_string());
        };
        let renamed = self.update(id, |saved| {
            let agent = &mut saved.agent;
            if agent.status != AgentStatus::Preparing || !agent.base_commit.is_empty() || agent.named_by_user {
                return false;
            }
            agent.title = title.to_string();
            agent.branch = branch;
            agent.worktree = worktree;
            true
        });
        if renamed.is_ok() {
            self.emit_agent(id);
        }
    }

    /// Change only what the task is called, unless the user named it; its branch stays.
    fn retitle(&self, id: &str, title: String) {
        let retitled = self.update(id, |saved| {
            if !saved.agent.named_by_user {
                saved.agent.title = title;
            }
        });
        if retitled.is_ok() {
            self.emit_agent(id);
        }
    }

    /// Add what Vixen itself did to the agent's conversation, without changing its status.
    fn log_event(&self, id: &str, event: &Event) {
        let index = self.update(id, |saved| {
            let worktree = saved.agent.worktree.to_string_lossy().into_owned();
            saved.transcript.apply(event, &worktree)
        });
        if let Ok(Some(index)) = index {
            self.emit_entry(id, index);
        }
    }

    /// For a Claude Code agent on Vixen's tools, what Vixen decides about a call Claude Code
    /// asks about; None for other agents, whose requests always go to the user.
    fn decide_for_vixen_tools(&self, id: &str, tool_name: &str, input: &Value) -> Option<Decision> {
        let vixen = self.running.lock().unwrap().get(id).and_then(|process| process.vixen.clone())?;
        let tools = self.tools.get()?;
        Some(tools.decide(id, &vixen.permission_mode, tool_name, input))
    }

    /// The rules of an agent's project, as they are now, and the folder it works in.
    pub fn rules_for(&self, id: &str) -> Option<(Rules, PathBuf)> {
        let (project_id, worktree, looking) =
            self.agents.lock().unwrap().get(id).map(|saved| (saved.agent.project_id.clone(), saved.agent.worktree.clone(), saved.agent.looking))?;
        let project = self.project(&project_id).ok()?;
        if let Some(folder) = self.only_reads_in(id) {
            return Some((project.settings.rules, folder));
        }
        Some((project.settings.rules, if looking { project.path } else { worktree }))
    }

    /// The folder an agent works in: the project's own while it is only looking, then its worktree.
    fn workplace(&self, id: &str) -> Result<PathBuf, String> {
        self.rules_for(id).map(|(_, folder)| folder).ok_or_else(|| "That agent no longer exists.".to_string())
    }

    /// Whether agents get the code map's tools.
    pub fn code_map_on(&self) -> bool {
        self.options.lock().unwrap().code_map
    }

    /// Whether agents' apps report what they did on each request, and agents get the tools to read it.
    pub fn runtime_context_on(&self) -> bool {
        self.options.lock().unwrap().runtime_context
    }

    /// Whether agents the user started may suggest splitting a request into tasks, and start them.
    pub fn split_requests_on(&self) -> bool {
        self.options.lock().unwrap().split_requests
    }

    /// Let go of project maps no lookup has used for a while, for as long as Vixen runs.
    pub fn unload_idle_code_maps(self: &Arc<Self>) {
        let manager = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(CODE_MAP_CHECK).await;
                let Some(manager) = manager.upgrade() else { break };
                let _ = tauri::async_runtime::spawn_blocking(move || manager.code_maps.unload_idle()).await;
            }
        });
    }

    /// A project's code as a graph, from the code map brought up to date with its folder.
    pub async fn code_graph(&self, project_id: &str) -> Result<crate::code_map::graph::CodeGraph, String> {
        if !self.code_map_on() {
            return Err("The code map is off. Turn it on in Settings, under Tasks.".into());
        }
        let folder = self.project(project_id)?.path;
        let snapshot = self.code_maps.snapshot(project_id, &folder).await?;
        tauri::async_runtime::spawn_blocking(move || crate::code_map::graph::graph(&snapshot)).await.map_err(|e| e.to_string())
    }

    /// The code agent `id` works on as Vixen's code map knows it, brought up to date with the
    /// folder it works in. Files the project's rules never let it read or search are left out,
    /// so no lookup shows or quotes what's in them.
    pub async fn code_snapshot(&self, id: &str) -> Result<crate::code_map::Snapshot, String> {
        if !self.code_map_on() {
            return Err("The code map is off. Turn it on in Settings, under Tasks.".into());
        }
        let project_id = self.with_agent(id, |saved| saved.agent.project_id.clone())?;
        let (rules, folder) = self.rules_for(id).ok_or("That agent no longer exists.")?;
        let snapshot = self.code_maps.snapshot(&project_id, &folder).await?;
        Ok(without_denied(snapshot, &rules, &folder))
    }

    /// The code in a project's own checkout as Vixen's code map knows it, for coding agents
    /// outside Vixen: what `code_snapshot` is for an agent.
    pub async fn project_code_snapshot(&self, project: &Project) -> Result<crate::code_map::Snapshot, String> {
        if !self.code_map_on() {
            return Err("The code map is off. Turn it on in Vixen's Settings, under Tasks.".into());
        }
        let snapshot = self.code_maps.snapshot(&project.id, &project.path).await?;
        Ok(without_denied(snapshot, &project.settings.rules, &project.path))
    }

    /// Answer what Claude Code asks about an agent that is only looking, or that started so
    /// on Claude Code's own tools, and what another coding CLI asks: Vixen answers by the
    /// agent's permission mode. True if answered; false leaves it to the usual answers.
    fn answer_while_looking(&self, id: &str, request_id: &str, tool_name: &str, input: &Value) -> bool {
        let Ok((looking, worktree, project_id)) = self.with_agent(id, |saved| (saved.agent.looking, saved.agent.worktree.clone(), saved.agent.project_id.clone())) else {
            return false;
        };
        if looking && engine::tools::needs_worktree(tool_name, input) {
            // Nothing runs yet: Vixen sets up the worktree, and the agent does it again there.
            if let Some(manager) = self.this.upgrade() {
                let (id, request_id) = (id.to_string(), request_id.to_string());
                tauri::async_runtime::spawn(async move {
                    let message = manager.set_up_now(&id).await.unwrap_or_else(|error| format!("Vixen couldn't set up this task's worktree, so nothing ran. {error}"));
                    manager.write(&id, Input::Refuse { request_id, message });
                });
            }
            return true;
        }
        if looking && engine::tools::changes_things(tool_name) && !engine::tools::leaves_sandbox(tool_name, input) {
            // A command that only reads: it may look around the project.
            self.write(id, Input::Permission { request_id: request_id.to_string(), allow: true, input: input.clone() });
            return true;
        }
        let Some(mode) = self.running.lock().unwrap().get(id).and_then(|process| process.mode_by_vixen.clone()) else {
            return false;
        };
        let Ok(project) = self.project(&project_id) else { return false };
        let paths = paths_in(input);
        if engine::tools::changes_things(tool_name) && tool_name != "Bash" && !paths.iter().all(|path| inside(path, &[&worktree])) {
            let message = format!("That's outside this task's worktree. Change files only inside {}; {} is the user's own checkout.", worktree.display(), project.path.display());
            self.write(id, Input::Refuse { request_id: request_id.to_string(), message });
            return true;
        }
        // Outside the project and the worktree, the user decides, unless they allowed all.
        // What they attached is there to be read, and only that: changes were refused above.
        let attached = !engine::tools::changes_things(tool_name) && self.are_attachments(id, &paths);
        let reachable = mode == engine::tools::ALLOW_ALL || attached || paths.iter().all(|path| inside(path, &[&worktree, &project.path]));
        // Vixen's own tools are decided as Vixen decides them for every agent.
        let decision = self.tools.get().map_or_else(|| engine::tools::decide(&mode, tool_name, input), |tools| tools.decide(id, &mode, tool_name, input));
        if reachable && decision == Decision::Allow && !changes_unknown_files(tool_name, input) {
            self.write(id, Input::Permission { request_id: request_id.to_string(), allow: true, input: input.clone() });
            return true;
        }
        false
    }

    /// Whether an agent only looked so far and isn't planning, so running its app sets up its
    /// worktree.
    pub fn may_set_up(&self, id: &str) -> bool {
        let settings_mode = self.options_of(id).permission_mode;
        self.with_agent(id, |saved| saved.agent.looking && saved.agent.side_of.is_none() && saved.agent.permission_mode.as_deref().unwrap_or(&settings_mode) != engine::plan::PLAN)
            .unwrap_or(false)
    }

    /// Set up the worktree of an agent that was only looking, and say so for the agent. It
    /// carries on to the end even if the caller stops waiting.
    pub async fn set_up_now(self: &Arc<Self>, id: &str) -> Result<String, String> {
        let (manager, id) = (self.clone(), id.to_string());
        tauri::async_runtime::spawn(async move { manager.set_up_looking(&id).await }).await.map_err(|e| e.to_string())?
    }

    fn set_up_source(&self, id: &str) -> engine::SetUp {
        let (manager, id) = (self.this.clone(), id.to_string());
        Arc::new(move || {
            let (manager, id) = (manager.clone(), id.clone());
            Box::pin(async move {
                let manager = manager.upgrade().ok_or("Vixen is closing.")?;
                let note = manager.set_up_now(&id).await?;
                Ok((manager.worktree_of(&id)?, note))
            })
        })
    }

    async fn set_up_looking(self: &Arc<Self>, id: &str) -> Result<String, String> {
        // Calls that change things can come at once; the first sets up, the others wait for it.
        let gate = self.setup_gates.lock().unwrap().entry(id.to_string()).or_default().clone();
        let _turn = gate.lock().await;
        // Kept as a task, and between turns: the process that only read makes way.
        let kept = self.agent(id)?;
        if kept.side_of.is_none() && matches!(kept.status, AgentStatus::Idle | AgentStatus::Failed) && self.only_reads(id) {
            self.kill(id);
        }
        if self.only_reads(id) {
            return Err("A side conversation only reads, so it gets no worktree.".into());
        }
        let (looking, project_id, named_by_user, branch, worktree) = self
            .with_agent(id, |saved| (saved.agent.looking, saved.agent.project_id.clone(), saved.agent.named_by_user, saved.agent.branch.clone(), saved.agent.worktree.clone()))?;
        let project = self.project(&project_id)?;
        if looking {
            // A try that Vixen closed during left a worktree half made: it goes.
            if worktree.join(".git").exists() {
                git::remove_worktree(&project.path, &worktree, &branch)?;
                std::fs::create_dir_all(&worktree).map_err(|e| e.to_string())?;
            }
            // A follow-up asked for the change, not the first message: the task, and so its
            // branch, are named after what it is changing, unless the user named it.
            let asked: Vec<String> = self.with_agent(id, |saved| {
                saved.transcript.entries.iter().filter_map(|entry| if let Entry::User { text, .. } = entry { Some(text.clone()) } else { None }).collect()
            })?;
            if !named_by_user
                && let [_, .., latest] = asked.as_slice()
                && let Ok(Some(named)) = tokio::time::timeout(NAMING_LIMIT, self.name_task(id, latest)).await
            {
                self.retitle(id, named);
            }
            // The branch takes the name the task has now.
            let slug = git::slugify(&self.with_agent(id, |saved| saved.agent.title.clone())?);
            if !slug.is_empty() {
                let branch = self.free_branch_name(&project, &slug, id)?;
                self.update(id, |saved| saved.agent.branch = branch)?;
            }
            let aside = setup::clear_folder(&worktree)?;
            let prepared = self.prepare(id, &project).await;
            if let Some(aside) = aside {
                setup::put_back(&aside, &worktree);
            }
            prepared?;
            let entry = self.update(id, |saved| {
                saved.agent.looking = false;
                saved.transcript.entries.iter().rposition(|entry| matches!(entry, Entry::User { .. }))
            })?;
            if let Some(entry) = entry {
                // Taken in the middle of the message's turn: where the conversation stood before it is gone.
                self.keep_checkpoint(id, entry, self.snapshot(id), None);
            }
            let worktree = self.worktree_of(id)?;
            if let Some(process) = self.running.lock().unwrap().get_mut(id) {
                if let Some(vixen) = &process.vixen {
                    process.vixen = Some(Arc::new(vixen.moved_to(worktree)));
                }
                // Its next message starts it again, told about its worktree and app.
                process.stale = true;
            }
            self.emit_agent(id);
        }
        self.with_agent(id, |saved| set_up_note(&saved.agent.worktree, &saved.agent.branch, &saved.agent.base_branch, &project.path, &saved.agent.env))
    }

    /// Why the project's rules refuse this call by the agent; None if they don't.
    pub fn refusal(&self, id: &str, name: &str, input: &Value) -> Option<String> {
        match self.rules_for(id).and_then(|(rules, worktree)| rules.decide(name, input, &worktree)) {
            Some(Ruling::Deny(rule)) => Some(Rules::refusal(&rule)),
            _ => None,
        }
    }

    /// Let the agent spend `more` dollars on top of its limit.
    pub fn raise_budget(&self, id: &str, more: f64) -> Result<(), String> {
        if !(more > 0.0 && more <= crate::config::MAX_BUDGET) {
            return Err("Allow between $0.01 and $1,000 more.".into());
        }
        // A running Claude Code was told what was left when it started: it starts again.
        // What was spent beside it counts too, so there's really that much more.
        let beside = self.allowance(id).map_or(0.0, |(_, spent)| spent);
        self.reconfigure(id, |agent| agent.budget_usd = Some(agent.budget_usd.unwrap_or(agent.cost_usd).max(agent.cost_usd).max(beside) + more))?;
        self.tell_side_of_allowance(id);
        // What waited for it: its workers' reports, and going on after the limit over all agents.
        self.report_soon(id);
        self.start_queued();
        Ok(())
    }

    /// What the agent may still spend, read when asked; None for no limit.
    fn budget_source(&self, id: &str) -> engine::Budget {
        let (manager, id) = (self.this.clone(), id.to_string());
        Arc::new(move || {
            let manager = manager.upgrade()?;
            manager.allowance(&id).map(|(budget, spent)| budget - spent)
        })
    }

    fn rules_source(&self, id: &str) -> engine::rules::Source {
        let (manager, id) = (self.this.clone(), id.to_string());
        Arc::new(move || manager.upgrade().and_then(|manager| manager.rules_for(&id)).map(|(rules, _)| rules).unwrap_or_default())
    }

    /// What Vixen's tools need for an agent running on them; None if it isn't.
    pub fn vixen_tools(&self, id: &str) -> Option<Arc<VixenTools>> {
        self.running.lock().unwrap().get(id).and_then(|process| process.vixen.clone())
    }

    /// Answer a Task call of a Claude Code agent on Vixen's tools: a one-off Claude Code run
    /// in its worktree with only the tools `mcp_config` reaches, and Claude Code's own WebSearch
    /// when `allowed` names it, all of them allowed. What it costs is added to the agent's.
    pub async fn research(&self, id: &str, mcp_config: &str, allowed: &[String], model: Option<&str>, prompt: &str) -> Result<String, String> {
        self.within_total()?;
        let own = self.allowance(id).map(|(budget, spent)| budget - spent);
        if own.is_some_and(|left| left <= 0.0) {
            return Err("This agent has spent its limit, so no subagent starts. Finish with what you know.".into());
        }
        let left = own.into_iter().chain(self.total_left()).reduce(f64::min);
        let launch = self.launch_for(id).await?;
        let worktree = self.workplace(id)?;
        let _lease = self.coding_tools.wait_to_use(cli::CLAUDE.program).await;
        let system = format!(
            "{}\n\nThe project root is {}. Today is {}.",
            engine::task_system(allowed.iter().any(|name| name.ends_with("__code_outline"))),
            worktree.display(),
            crate::clock::today()
        );
        // Kept until the session ends; see `mcp_file`.
        let mcp_file = mcp_file::McpConfigFile::write(&self.data_dir, id, mcp_config)?;
        let own_tools = if allowed.iter().any(|name| name == OWN_SEARCH) { OWN_SEARCH } else { "" };
        let mut command = Command::new(&launch.claude);
        command
            .args(["-p", "--output-format", "json", "--no-session-persistence", "--setting-sources", "", "--tools", own_tools, "--strict-mcp-config", "--mcp-config"])
            .arg(mcp_file.path());
        if !allowed.is_empty() {
            command.arg(format!("--allowedTools={}", allowed.join(",")));
        }
        if let Some(model) = model {
            command.args(["--model", model]);
        }
        if let Some(left) = left {
            command.args(["--max-budget-usd", &format!("{:.2}", left.max(0.01))]);
        }
        let mut child = command
            .args(["--system-prompt", &system])
            .current_dir(&worktree)
            .env_clear()
            .envs(launch.env.clone())
            .env(MCP_TIMEOUT_VARIABLE, MCP_TIMEOUT_MS)
            .env(MCP_IDLE_VARIABLE, MCP_IDLE_MS)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Couldn't start Claude Code for the subagent: {e}"))?;
        // The prompt goes in on stdin, so one that starts with a dash isn't read as an option.
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(prompt.as_bytes()).await.map_err(|e| format!("Couldn't give the subagent its question: {e}"))?;
        }
        let output = tokio::time::timeout(RESEARCH_TIME, child.wait_with_output())
            .await
            .map_err(|_| "The subagent was still busy after an hour, so Vixen stopped it. Ask narrower questions.".to_string())?
            .map_err(|e| format!("The subagent stopped: {e}"))?;
        let answer: Value = serde_json::from_slice(&output.stdout).map_err(|_| "The subagent stopped without answering.".to_string())?;
        let (cost, tokens) = (answer["total_cost_usd"].as_f64().unwrap_or(0.0), Tokens::from_anthropic(&answer["usage"]));
        if let Ok((project_id, choice)) = self.update(id, |saved| {
            saved.agent.cost_usd += cost;
            saved.agent.tokens += tokens;
            (saved.agent.project_id.clone(), saved.agent.choice.clone())
        }) {
            self.emit_agent(id);
            self.record_spending(id, &project_id, choice.as_ref(), cost);
        }
        let text = answer["result"].as_str().unwrap_or_default().trim().to_string();
        if answer["is_error"] == true {
            return Err(if text.is_empty() { "The subagent stopped with an error.".into() } else { format!("The subagent stopped: {text}") });
        }
        Ok(if text.is_empty() { "The subagent found nothing to report.".into() } else { text })
    }

    fn write(&self, id: &str, input: Input) {
        if matches!(input, Input::Interrupt) {
            self.forget_questions(id);
        }
        // A plan handed over on the hub hears its answer there.
        let Err(input) = self.answer_plan(id, input) else { return };
        if let Some(process) = self.running.lock().unwrap().get(id) {
            let _ = process.input.send(input);
        }
    }

    /// `kill`, of the run `token` only: a newer one stays.
    fn kill_run(&self, id: &str, token: u64) {
        let runs = self.running.lock().unwrap().get(id).is_some_and(|process| process.token == token);
        if runs {
            self.kill(id);
        }
    }

    fn kill(&self, id: &str) {
        self.coding_tools.stop_waiting(id);
        self.forget_plans(id);
        self.forget_questions(id);
        self.stop_check(id, true);
        if let Some(process) = self.take_process(id) {
            self.end_process(id, process);
        }
    }

    /// Take the agent's process out of what runs, noted as stopped on purpose, for `end_process`.
    fn take_process(&self, id: &str) -> Option<Running> {
        let process = self.running.lock().unwrap().remove(id)?;
        self.killed.lock().unwrap().insert(process.token);
        Some(process)
    }

    fn end_process(&self, id: &str, process: Running) {
        self.count_unfinished_turn(id);
        self.stopping.lock().unwrap().remove(id);
        if let Some(abort) = process.abort {
            abort.abort();
        }
        crate::process::signal_group(process.pid, libc::SIGTERM);
        if let Some(tools) = self.tools.get() {
            tools.stopped(id);
        }
    }

    fn view(&self, saved: &Saved, live: RunState) -> AgentView {
        let app_url = saved.agent.env.url();
        // The address its app was started with, if it runs.
        let runs_at = self.dev.lock().unwrap().get(&saved.agent.id).map(|server| server.url.clone());
        AgentView {
            agent: saved.agent.clone(),
            pending_permissions: saved.transcript.pending_permissions(),
            running: live.running,
            summarizing: live.summarizing,
            dev_server: runs_at.is_some(),
            app_needs_restart: runs_at.is_some() && runs_at != app_url,
            app_url,
            waits_to_continue: continue_all::waits_to_continue(&saved.agent),
            runtime: self.runtime(&saved.agent),
        }
    }

    fn history_file(&self, id: &str) -> PathBuf {
        self.data_dir.join("agents").join(format!("{id}.engine.json"))
    }

    /// Where the agent's conversation lives. Should both a CLI's session and the engine's
    /// history exist (the default moved it once), the one it runs on now wins.
    fn runtime(&self, agent: &Agent) -> Option<Runtime> {
        let session = agent.session_id.as_ref().map(|_| agent.session_runtime.unwrap_or(Runtime::ClaudeCode));
        let engine = self.history_file(&agent.id).exists();
        let current = self.options_for(&agent.project_id).runtime(agent.choice.as_ref());
        match (session, engine) {
            (Some(_), true) => Some(current),
            (Some(session), false) => Some(session),
            (None, true) => Some(Runtime::Engine),
            (None, false) => None,
        }
    }

    fn forget(&self, id: &str) {
        self.close_terminal(id);
        self.forget_actions(id);
        if let Some(tools) = self.tools.get() {
            tools.removed(id);
        }
        self.start_gates.lock().unwrap().remove(id);
        self.setup_gates.lock().unwrap().remove(id);
        self.dev_stopped.lock().unwrap().remove(id);
        self.dev_logs.lock().unwrap().remove(id);
        self.limits.lock().unwrap().remove(id);
        self.spending.lock().unwrap().open.remove(id);
        self.pull_request_looks.lock().unwrap().forget(id);
        self.pull_request_follows.lock().unwrap().forget(id);
        let left = self.agents.lock().unwrap().remove(id).map(|mut saved| saved.agent.env.take_databases());
        // Its setup may have made these after the discard gave back what it had: nothing else knows of them.
        for database in left.unwrap_or_default() {
            tauri::async_runtime::spawn(self.host.drop_database(&database));
        }
        // After it's gone: a question asked until then is found here, and none can come after.
        self.let_go_of_sides(id, "discarded");
        self.start_queued();
        self.remove_saved(id);
        let _ = std::fs::remove_file(self.history_file(id));
        let _ = std::fs::remove_dir_all(self.runtime_context_dir(id));
        self.forget_attachments(id);
        self.host.emit("agent-removed", json!(AgentRemoved { id }));
        self.host.attention_changed();
    }

    fn with_agent<T>(&self, id: &str, read: impl FnOnce(&Saved) -> T) -> Result<T, String> {
        self.agents.lock().unwrap().get(id).map(read).ok_or_else(|| "That agent no longer exists.".to_string())
    }

    /// Change an agent and save it.
    fn update<T>(&self, id: &str, change: impl FnOnce(&mut Saved) -> T) -> Result<T, String> {
        self.change(id, true, change)
    }

    /// `update`, for a change that has to be on disk before anything goes on: an error when it
    /// couldn't be saved.
    fn update_on_disk<T>(&self, id: &str, change: impl FnOnce(&mut Saved) -> T) -> Result<T, String> {
        let (result, pending) = {
            let mut agents = self.agents.lock().unwrap();
            let saved = agents.get_mut(id).ok_or_else(|| "That agent no longer exists.".to_string())?;
            let result = change(saved);
            saved.agent.updated_at = Stamp::now();
            (result, Self::serialize(saved).ok_or("Vixen couldn't save the task.")?)
        };
        self.try_write_saved(pending)?;
        Ok(result)
    }

    fn change<T>(&self, id: &str, save: bool, change: impl FnOnce(&mut Saved) -> T) -> Result<T, String> {
        self.change_held(id, save, |saved, _| change(saved))
    }

    /// `change`, told whether the agent is on hold. A change that starts a turn or asks for the user
    /// ends that hold in the same step, so an agent on hold is never busy or unread.
    fn change_held<T>(&self, id: &str, save: bool, change: impl FnOnce(&mut Saved, bool) -> T) -> Result<T, String> {
        let mut agents = self.agents.lock().unwrap();
        let held = hold::is_held(&agents, id);
        let saved = agents.get_mut(id).ok_or_else(|| "That agent no longer exists.".to_string())?;
        let busy = |saved: &Saved| matches!(saved.agent.status, AgentStatus::Working | AgentStatus::NeedsYou);
        let was_busy = busy(saved);
        let result = change(saved, held);
        // A turn began, whatever began it: until it ends well, what it leaves isn't merged on its own.
        if !was_busy && busy(saved) {
            saved.agent.merge_when_ready.unfinished = true;
        }
        if save {
            saved.agent.updated_at = Stamp::now();
        }
        let back = if held { hold::end_if_active(&mut agents, id) } else { None };
        // The hold is on the task at the top of a team, which may be another agent.
        let top = back.as_ref().map(|(top, _)| top.as_str());
        let pending: Vec<PendingSave> =
            [Some(id).filter(|id| save && top != Some(*id)), top].into_iter().flatten().filter_map(|id| agents.get(id)).filter_map(Self::serialize).collect();
        // Written once `agents` is free: a long transcript takes a while to write, and every
        // other agent and the screen wait on that lock.
        drop(agents);
        for pending in pending {
            self.write_saved(pending);
        }
        if let Some((top, hold)) = back {
            self.came_back(&top, &hold);
        }
        Ok(result)
    }

    /// Save the agent now, while the caller holds `agents`.
    fn persist(&self, saved: &Saved) {
        if let Some(pending) = Self::serialize(saved) {
            self.write_saved(pending);
        }
    }

    /// The agent as it is now, to be written to disk, numbered in the order of its changes.
    /// Called under `agents`, so the numbers follow the order of the changes.
    fn serialize(saved: &Saved) -> Option<PendingSave> {
        let json = serde_json::to_string(saved).ok()?;
        Some(PendingSave { id: saved.agent.id.clone(), version: new_token(), json })
    }

    /// Write an agent's file, unless a newer version of it was written already, or the agent
    /// was removed meanwhile: a save that waited never brings back an older one, or a deleted agent.
    fn write_saved(&self, pending: PendingSave) {
        if let Err(error) = self.try_write_saved(pending) {
            eprintln!("{error}");
        }
    }

    /// `write_saved`, saying why the file couldn't be written.
    fn try_write_saved(&self, pending: PendingSave) -> Result<(), String> {
        let mut written = self.written.lock().unwrap();
        let last = written.entry(pending.id.clone()).or_default();
        if *last >= pending.version {
            return Ok(());
        }
        write_atomically(&self.agent_file(&pending.id), &pending.json)?;
        // Only now: a newer version that couldn't be written doesn't stand for an older one.
        *last = pending.version;
        Ok(())
    }

    /// Remove the agent's file for good: a save still on its way is dropped.
    fn remove_saved(&self, id: &str) {
        let mut written = self.written.lock().unwrap();
        written.insert(id.to_string(), u64::MAX);
        let _ = std::fs::remove_file(self.agent_file(id));
    }

    fn agent_file(&self, id: &str) -> PathBuf {
        self.data_dir.join("agents").join(format!("{id}.json"))
    }

    fn emit_entry(&self, id: &str, index: usize) {
        if let Ok(Some(entry)) = self.with_agent(id, |saved| saved.transcript.entries.get(index).cloned()) {
            self.host.emit("agent-entry", json!(AgentEntry { agent_id: id, index, entry: &entry }));
        }
    }

    /// Tell the screen how the agent is now. Archived agents are only in the archive list.
    fn emit_agent(&self, id: &str) {
        let live = RunState::of(self.running.lock().unwrap().get(id));
        if let Ok(Some(view)) = self.with_agent(id, |saved| saved.agent.archived.is_none().then(|| self.view(saved, live))) {
            self.host.emit("agent-changed", json!(view));
        }
    }
}

/// Why an archived task can't do what it's asked.
const ARCHIVED: &str = "This task is archived. Restore it to carry on with it.";

/// Told to every agent that changes code: the bugs reviews kept finding were rules nobody
/// wrote down, broken in one place after another, and races nobody tested.
const CAREFUL_PROMPT: &str = "\n\nWhen a change coordinates processes, git, the network or several agents, first write down the rules it must always keep, \
such as \"only the commit that was reviewed is merged\" or \"one git operation per worktree at a time\". \
Test each rule, including two things happening at once and a step that fails halfway. \
Before you say you're done, read your own diff as a reviewer would, looking for places that break those rules.";

/// Told to Claude Code agents on Vixen's tools, whose tool names differ from Claude Code's own.
const VIXEN_TOOLS_PROMPT: &str = "\n\nYour tools for files, search, the web and commands are Vixen's, in the `vixen` MCP server: \
Read, Write, Edit, Glob, Grep, WebFetch, Bash and Task work like Claude Code's tools of the same names. \
Paths are relative to the folder you work in, and the file tools can't reach outside it.";
/// Added to it for an agent that searches the web with Claude Code's own tool.
const OWN_SEARCH_PROMPT: &str = " WebSearch is the one exception: it's Claude Code's own, not in that server. Read the pages it finds with WebFetch.";
/// Claude Code's own web search, by the name its options and permission requests use.
pub const OWN_SEARCH: &str = "WebSearch";
/// Settings that make Claude Code ask Vixen about each search, also when the user's own settings
/// allow it: an ask rule wins over an allow rule. Otherwise Vixen would never hear of it, and the
/// project's rules and the permission mode wouldn't hold.
const ASK_ABOUT_SEARCHES: &str = r#"{"permissions":{"ask":["WebSearch"]}}"#;

fn check_permission_mode(mode: Option<&str>) -> Result<(), String> {
    match mode {
        Some(mode) if !crate::config::PERMISSION_MODES.contains(&mode) => Err(format!("Unknown permission mode: {mode}")),
        _ => Ok(()),
    }
}

/// Whether a new task waits for `first` to be merged: not once it was, and refused when it
/// can't be, as the new task would wait for ever.
fn follows(first: &Agent) -> Result<bool, String> {
    if first.merged || first.pull_request_watch.state == "MERGED" {
        return Ok(false);
    }
    if first.archived.is_some() {
        return Err(format!("“{}” is archived, so it won't be merged. Restore it first, or start this task right away.", first.title));
    }
    if first.pull_request_watch.state == "CLOSED" {
        return Err(format!("“{}” had its pull request closed without being merged. Start this task right away instead.", first.title));
    }
    Ok(true)
}

/// Only Claude Code's own levels reach its command line; empty means its default.
fn check_effort(effort: Option<&str>) -> Result<(), String> {
    match effort {
        Some(effort) if !crate::config::EFFORTS.contains(&effort) => Err(format!("Unknown effort: {effort}")),
        _ => Ok(()),
    }
}

/// Where the spending ledger is kept in the data folder.
const SPENDING_FILE: &str = "spending.json";

/// Whether a file in the data folder's `agents` is a task: `<id>.json`, not its engine's
/// conversation `<id>.engine.json`, nor an unfinished save an older Vixen left as `<id>.tmpN`.
pub(super) fn is_task_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "json") && path.file_stem().is_some_and(|stem| !stem.to_string_lossy().contains('.'))
}

/// Where the projects are kept in the data folder.
const PROJECTS_FILE: &str = "projects.json";

fn system_prompt(worktree: &Path, branch: &str, base: &str, instructions: &str) -> String {
    let mut prompt = format!(
        "You are running inside Vixen, in a dedicated git worktree at {} on branch `{branch}`, branched from `{base}`. \
         The user reviews your diff in Vixen, which then commits, merges into `{base}` and pushes. \
         Don't switch branches, merge into `{base}` or push yourself unless the user explicitly asks.",
        worktree.display()
    );
    if !instructions.trim().is_empty() {
        prompt.push_str("\n\nThe user's own instructions for every task:\n");
        prompt.push_str(instructions.trim());
    }
    prompt
}

/// For an agent that is only looking, in place of `system_prompt`.
fn looking_prompt(project: &Path, folder: &Path, base: &str, instructions: &str) -> String {
    let mut prompt = format!(
        "You are running inside Vixen. For now you only look. Your working directory, {folder}, is empty: \
         the project is the user's own checkout at {project}. Read it there, with absolute paths, and answer from it. \
         When the task needs changes, make them: the first time you write or edit a file, or run a command that does more \
         than read, Vixen turns {folder} into your own git worktree, on a new branch from `{base}`, and asks you to do it \
         again there. From then on, change files and run commands only in your worktree. \
         The user reviews your diff in Vixen, which then commits, merges into `{base}` and pushes. \
         Don't switch branches, merge into `{base}` or push yourself unless the user explicitly asks.",
        project = project.display(),
        folder = folder.display()
    );
    if !instructions.trim().is_empty() {
        prompt.push_str("\n\nThe user's own instructions for every task:\n");
        prompt.push_str(instructions.trim());
    }
    prompt
}

/// What an agent that was only looking hears when its worktree is set up: where to work
/// now, and its app's address, database and mail, which it needs for the rest of this turn.
fn set_up_note(worktree: &Path, branch: &str, base: &str, project: &Path, env: &AgentEnv) -> String {
    format!(
        "{} at {}, on branch `{branch}` from `{base}`. Nothing ran yet: do it again there. \
         From now on, change files and run commands only inside {}; {} is the user's own checkout and stays as it is.{}",
        stream::SET_UP_NOTE,
        worktree.display(),
        worktree.display(),
        project.display(),
        environment_prompt(env, worktree)
    )
}

/// The paths a tool call names: Claude Code's and Vixen's file tools use these keys, and a
/// change to several files (Codex's) lists them all in `paths`.
fn paths_in(input: &Value) -> Vec<&str> {
    let named = ["file_path", "notebook_path", "path"].iter().filter_map(|key| input[*key].as_str());
    named.chain(input["paths"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect()
}

/// Whether a call changes files without saying which, so neither the rules nor the worktree
/// check can judge it: Codex can ask about a change it didn't announce. The user decides.
fn changes_unknown_files(tool_name: &str, input: &Value) -> bool {
    engine::plan::is_edit(tool_name) && paths_in(input).iter().all(|path| path.trim().is_empty())
}

/// Whether `path` is inside one of `folders`. A relative path is, unless it climbs out.
fn inside(path: &str, folders: &[&Path]) -> bool {
    let path = Path::new(path);
    if path.components().any(|part| part == std::path::Component::ParentDir) {
        return false;
    }
    path.is_relative() || folders.iter().any(|folder| path.starts_with(folder) || std::fs::canonicalize(folder).is_ok_and(|real| path.starts_with(real)))
}

/// What the agent should know about its app's corner: where it runs, its database, its mail.
fn environment_prompt(env: &AgentEnv, worktree: &Path) -> String {
    let mut lines = Vec::new();
    if let Some(url) = env.url() {
        lines.push(format!(
            "- The app in this worktree runs at {url} (its dev server port is {}). Use that address, not the project's usual one.{}",
            env.port.unwrap_or_default(),
            app_address::prompt(env, worktree)
        ));
    }
    if let Some(database) = &env.database {
        lines.push(format!(
            "- It has its own {} database, `{}`, so migrations{} can't disturb other agents or the main checkout. Feel free to migrate and seed it.",
            if database.connection == "pgsql" { "PostgreSQL" } else { "MySQL" },
            database.name,
            if env.shared_test_database.is_none() { " and tests" } else { "" }
        ));
        if let Some(from) = &env.filled_from {
            lines.push(format!(
                "- That database started as a copy of a snapshot of `{from}`, so it holds realistic data. Migrations newer than the snapshot may still have to run."
            ));
        }
    }
    if let Some(database) = &env.test_database {
        lines.push(format!("- Its tests have a database of their own too: `{}`, in .env.testing.", database.name));
    }
    if let Some(name) = &env.shared_test_database {
        lines.push(format!(
            "- Its tests use the database `{name}` from .env.testing, which other agents and the main checkout share. A test that fails for no clear reason may have run at the same time as theirs."
        ));
    }
    if let Some(user) = &env.mail_user {
        lines.push(format!("- Mail the app sends is caught by Vixen and tagged with the SMTP username `{user}`."));
    }
    // Also when the tunnel is off now: the user can switch it on later in the turn.
    if env.port.is_some() {
        lines.push(format!(
            "- Webhooks (from Mollie, Stripe and the like) reach this app through Vixen while the user has Vixen's tunnel on: its public address is then in `{}` in the .env, followed by the app's own path, such as `/webhooks/mollie`, and Vixen keeps it up to date. The environment tool says whether the tunnel is on; see what came in with webhook_list and webhook_wait.",
            crate::webhooks::ENV_KEY
        ));
    }
    // The webhook address changes with each tunnel, so it's never one to keep; agents saved
    // before it stopped being recorded may still list it.
    let keys: Vec<&str> = env.changed.iter().map(|(key, _)| key.as_str()).filter(|key| *key != crate::webhooks::ENV_KEY).collect();
    if !keys.is_empty() {
        lines.push(if env.env_in_git {
            format!("- Git tracks this project's .env, so Vixen gives your commands and the app these as environment variables instead, which win from the .env: {}. Leave the .env as it is.", keys.join(", "))
        } else {
            format!("- Vixen set these keys in this worktree's .env for that; keep them: {}.", keys.join(", "))
        });
    }
    if lines.is_empty() {
        return String::new();
    }
    format!("\n\nThis worktree's app:\n{}", lines.join("\n"))
}

/// The remotes' branches a new agent can start from: tasks' own branches, `of_tasks`, are left out.
fn remote_bases(repo: &Path, of_tasks: &HashSet<String>) -> Vec<String> {
    git::remote_branches(repo).unwrap_or_default().into_iter().filter(|branch| git::local_name(branch).is_some_and(|name| !branches::is_vixens(name, of_tasks))).collect()
}

/// Where new agents start unless another branch is picked: main, or master in older
/// repositories, else the branch that's checked out.
fn default_base(branches: &[String], current: Option<&str>, project: &Project) -> String {
    ["main", "master"]
        .into_iter()
        .find(|name| branches.iter().any(|branch| branch == name))
        .map(str::to_string)
        .or_else(|| current.map(str::to_string))
        .unwrap_or_else(|| project.base_branch.clone())
}

/// Where new agents start unless another branch is picked: what's pushed, such as origin/main,
/// whenever the remote has it, so commits that are only local are left out of new tasks.
/// Otherwise the local default branch. `remote` is what `remote_bases` lists.
fn default_start(repo: &Path, local: &[String], remote: &[String], current: Option<&str>, project: &Project) -> String {
    let has_main = |branches: &[String]| ["main", "master"].into_iter().any(|name| branches.iter().any(|branch| branch == name));
    // Without a local main, origin's main still beats whatever happens to be checked out.
    if !has_main(local)
        && let Some(name) = ["origin/main", "origin/master"].into_iter().find(|name| remote.iter().any(|branch| branch == name))
    {
        return name.to_string();
    }
    let base = default_base(local, current, project);
    git::remote_of(repo, &base).filter(|pushed| remote.contains(pushed)).unwrap_or(base)
}

/// The branch tasks of `project` start from, without its remote's name: main for origin/main. Without
/// a main or master it's the project's own, whatever is checked out, so it doesn't move by itself.
fn base_of_tasks(project: &Project, of_tasks: &HashSet<String>) -> Result<String, String> {
    let (local, remote) = (git::local_branches(&project.path)?, remote_bases(&project.path, of_tasks));
    let start = default_start(&project.path, &local, &remote, None, project);
    Ok(git::local_name(&start).filter(|_| remote.contains(&start)).unwrap_or(&start).to_string())
}

/// Where a new task's branch off `base` starts from, and what to tell the user about it.
/// Started from `remote` (origin/main), it's what's pushed: when the local `base` only lags
/// behind, it's pulled first if `pull_base` says so, and commits that are only local are left
/// out. Started from the local `base`, its commits are never left out (see `git::freshest_start`).
fn starting_point(repo: &Path, base: &str, remote: Option<&str>, pull_base: bool) -> (String, Option<String>) {
    let (start, only_behind) = if let Some(remote) = remote {
        git::fetch_branch(repo, remote);
        match git::ahead_behind(repo, base, remote) {
            Some((0, behind)) if behind > 0 => (remote.to_string(), true),
            Some((0, _)) | None => return (remote.to_string(), None),
            Some(_) => {
                let text = format!("Started from {remote}, what's pushed. Your local {base} has commits that aren't there; this task leaves them out.");
                return (remote.to_string(), Some(text));
            }
        }
    } else {
        let start = git::freshest_start(repo, base);
        let only_behind = start != base;
        (start, only_behind)
    };
    if !only_behind {
        return (start, None);
    }
    // Pulled, both start from the same commit; if git refuses, the task still starts from the remote's.
    if pull_base && git::fast_forward(repo, base, &start).is_ok() {
        (base.to_string(), Some(format!("Pulled {start} into your local {base} first.")))
    } else {
        let text = format!("Started from {start}, which has commits your local {base} doesn't have yet. Pull {base} to get them in your own checkout too.");
        (start, Some(text))
    }
}

/// How long Claude Code lets one of Vixen's tools run, in milliseconds. Its own default is a
/// minute, which cut off longer commands, `agent_wait` and `mail_wait` with "The operation timed
/// out." while they carried on unseen. Vixen's tools keep their own limits (Bash 10 minutes
/// at most); this is as long as Codex gets (`codex::TOOL_TIMEOUT_SECONDS`).
const MCP_TIMEOUT_MS: &str = "86400000";
const MCP_TIMEOUT_VARIABLE: &str = "MCP_TOOL_TIMEOUT";
/// How long Claude Code waits for a tool that says nothing meanwhile: 0 is as long as it takes.
/// By itself it gives up after five minutes, and the work of a subagent that needed longer was
/// lost. Vixen's tools only speak once they're done.
const MCP_IDLE_MS: &str = "0";
const MCP_IDLE_VARIABLE: &str = "CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT";
/// The longest a Task subagent of a Claude Code agent may take, so one that hangs doesn't hold
/// its agent up for good.
const RESEARCH_TIME: std::time::Duration = std::time::Duration::from_hours(1);
/// How many tokens a chat may hold before it is summarized, unless Settings says otherwise.
pub const DEFAULT_COMPACT_AT: u64 = 400_000;
/// The window Claude Code summarizes a conversation in. It holds it to the model's own.
const COMPACT_VARIABLE: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";
/// Claude Code summarizes this many tokens before that window is full (as of 2.1.357).
const COMPACT_RESERVE: u64 = 33_000;

/// How long setup waits for a model to name the task, and how long the model may take at all.
const NAMING_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
const NAMING_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) const NAMING_SYSTEM: &str = "You name coding tasks for a task list. Reply with the title only.";

fn naming_question(prompt: &str) -> String {
    let task: String = prompt.chars().take(4000).collect();
    format!(
        "Write a title for the coding task below: at most six words, sentence case, in the language the task is written in, \
         without quotes or a full stop. Name what will be done, like \"Model picker in the chat composer\" or \"Fix the login redirect loop\".\n\n\
         <task>\n{task}\n</task>"
    )
}

/// The model Claude Code answers small one-off questions with, such as naming a task.
const SMALL_CLAUDE_MODEL: &str = "haiku";

/// Ask Claude Code one question, on `model` or else its default. Its own system prompt,
/// tools, settings and MCP servers are left out: they'd make a one-line answer slow and cost
/// a hundred times more.
async fn ask_claude_once(launch: &Launch, cwd: &Path, model: Option<&str>, system: &str, question: &str) -> Option<engine::OneAnswer> {
    use tokio::io::AsyncBufReadExt;
    let mut command = tokio::process::Command::new(&launch.claude);
    command.args(["-p", "--output-format", "json", "--no-session-persistence"]);
    if let Some(model) = model {
        command.args(["--model", model]);
    }
    let mut child = command
        .args(["--tools", "", "--setting-sources", "", "--strict-mcp-config", "--mcp-config", r#"{"mcpServers":{}}"#])
        .args(["--system-prompt", system, question])
        .current_dir(cwd)
        .env_clear()
        .envs(launch.env.clone())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    // The answer is printed a second before Claude Code gets round to exiting; don't wait for that.
    let mut line = String::new();
    tokio::io::BufReader::new(child.stdout.take()?).read_line(&mut line).await.ok()?;
    let value: Value = serde_json::from_str(&line).ok()?;
    // An answer that failed may have cost something all the same.
    let text = if value["is_error"] == true { None } else { value["result"].as_str().map(str::to_string) };
    Some(engine::OneAnswer { text, cost_usd: value["total_cost_usd"].as_f64().unwrap_or(0.0) })
}

/// The title from a model's answer: its first line, without quotes, labels or a full stop.
fn clean_title(answer: &str) -> Option<String> {
    let line = answer.lines().map(str::trim).find(|line| !line.is_empty())?;
    let line = line.strip_prefix("Title:").or_else(|| line.strip_prefix("title:")).unwrap_or(line);
    let line = line.trim().trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '*' | '#' | '“' | '”' | '‘' | '’') || c.is_whitespace());
    let line = line.trim_end_matches('.').trim();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| title_from(&line))
}

/// The first line of a prompt, cut at a word boundary: what the sidebar shows.
pub fn title_from(prompt: &str) -> String {
    const MAX: usize = 60;
    let line = prompt.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("New task");
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    let cut: String = line.chars().take(MAX).collect();
    let cut = cut.rsplit_once(' ').map(|(head, _)| head).filter(|head| head.len() > MAX / 2).unwrap_or(&cut);
    format!("{}…", cut.trim_end_matches([',', '.', ';', ':', ' ']))
}

#[cfg(test)]
#[test]
fn cleans_the_titles_models_write() {
    assert_eq!(clean_title("\"Fix the login loop.\""), Some("Fix the login loop".into()));
    assert_eq!(clean_title("Title: **Model picker**\n\nBecause…"), Some("Model picker".into()));
    assert_eq!(clean_title("  \n "), None);
    assert!(clean_title(&"word ".repeat(40)).unwrap().ends_with('…'));
}

/// Where Vixen notes the Claude Code process each agent runs in: its pid, and when it started.
fn process_file(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("processes").join(id)
}

/// Note the agent's process, so a Vixen that starts after this one crashed can stop it.
fn remember_process(data_dir: &Path, id: &str, pid: u32) {
    let Some(started) = crate::process::started(pid) else { return };
    let _ = std::fs::create_dir_all(data_dir.join("processes"));
    write_atomically_or_log(&process_file(data_dir, id), &format!("{pid} {started}"));
}

/// Forget the agent's process once it has ended, unless a newer one took its place.
fn forget_process(data_dir: &Path, id: &str, pid: u32) {
    let file = process_file(data_dir, id);
    if std::fs::read_to_string(&file).is_ok_and(|noted| noted.split(' ').next() == Some(pid.to_string().as_str())) {
        let _ = std::fs::remove_file(file);
    }
}

/// Stop the Claude Code processes a Vixen that crashed or was killed left behind. They carry
/// on without anyone to watch them, and would work in the same worktree and conversation as
/// the agent continued in this Vixen. A process is only stopped while its pid is still the
/// process that started then, so a pid given to something else since is left alone.
fn stop_leftover_processes(data_dir: &Path) {
    let mut stopping = Vec::new();
    for entry in std::fs::read_dir(data_dir.join("processes")).into_iter().flatten().flatten() {
        let noted = std::fs::read_to_string(entry.path()).unwrap_or_default();
        let _ = std::fs::remove_file(entry.path());
        let Some((Ok(pid), Ok(started))) = noted.trim().split_once(' ').map(|(pid, started)| (pid.parse::<u32>(), started.parse::<u64>())) else { continue };
        if crate::process::started(pid) == Some(started) {
            crate::process::signal_group(pid, libc::SIGTERM);
            stopping.push(pid);
        }
    }
    let deadline = std::time::Instant::now() + LEFTOVER_STOP_TIMEOUT;
    while stopping.iter().any(|pid| crate::process::alive(*pid)) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for pid in stopping.into_iter().filter(|pid| crate::process::alive(*pid)) {
        crate::process::signal_group(pid, libc::SIGKILL);
    }
}

/// Save `contents` as `path` whole or not at all: a crash or a full disk halfway through leaves
/// the old file as it was, never half of the new one. The new file is on disk, not only in the
/// cache, before it takes the old one's place.
/// The snapshot without the files the project's rules never let an agent read or search, so
/// no lookup shows or quotes what's in them.
fn without_denied(mut snapshot: crate::code_map::Snapshot, rules: &Rules, folder: &Path) -> crate::code_map::Snapshot {
    if !rules.deny.is_empty() {
        let denied = |tool: &str, input: Value| matches!(rules.decide(tool, &input, folder), Some(Ruling::Deny(_)));
        snapshot
            .files
            .retain(|file| !denied("Read", json!({ "file_path": file.path })) && !denied("Grep", json!({ "path": file.path })) && !denied("Glob", json!({ "path": file.path })));
    }
    snapshot
}

/// Add to each agent's cost what was counted of the turn it was in when Vixen closed (`unfinished`), and save
/// both. The ledger first: should Vixen stop in between, nothing is ever added twice.
fn count_unfinished_turns(data_dir: &Path, ledger: &spending::Ledger, agents: &mut HashMap<String, Saved>, unfinished: &[(String, f64)]) {
    if unfinished.is_empty() {
        return;
    }
    let ledger = serde_json::to_string(ledger).map_err(|e| e.to_string()).and_then(|json| write_atomically(&data_dir.join(SPENDING_FILE), &json));
    if let Err(error) = &ledger {
        eprintln!("{error}");
    }
    for (id, cost_usd) in unfinished {
        let Some(saved) = agents.get_mut(id) else { continue };
        saved.agent.cost_usd += cost_usd;
        if let (Ok(()), Ok(json)) = (&ledger, serde_json::to_string(saved)) {
            write_atomically_or_log(&data_dir.join("agents").join(format!("{id}.json")), &json);
        }
    }
}

pub(crate) fn write_atomically(path: &Path, contents: &str) -> Result<(), String> {
    use std::io::Write;
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    // Hidden, and not ending in `.json`, so nothing that lists saved files mistakes it for one.
    let temporary = path.with_file_name(format!(".{name}.{}-{}.tmp", std::process::id(), new_token()));
    let written = std::fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(contents.as_bytes())?;
        file.sync_all()
    });
    if let Err(error) = written.and_then(|()| std::fs::rename(&temporary, path)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("Vixen couldn't save {}: {error}. Check that the disk has room.", path.display()));
    }
    // The rename itself is only kept once the folder is on disk too.
    if let Some(folder) = path.parent().and_then(|folder| std::fs::File::open(folder).ok()) {
        let _ = folder.sync_all();
    }
    Ok(())
}

/// `write_atomically` for saves in the background, which have nobody to tell: a failure is
/// logged, and the old file stays as it was.
pub(crate) fn write_atomically_or_log(path: &Path, contents: &str) {
    if let Err(error) = write_atomically(path, contents) {
        eprintln!("{error}");
    }
}

fn new_token() -> u64 {
    static TOKENS: AtomicU64 = AtomicU64::new(1);
    TOKENS.fetch_add(1, Ordering::Relaxed)
}

fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    format!("{nanos:x}{:x}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests;

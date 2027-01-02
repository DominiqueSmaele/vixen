//! Plan mode: an agent started in it works out a plan and changes nothing. It hands the plan
//! over with `ExitPlanMode`, which shows as a card in the conversation; the user approves it,
//! edited or as written, and picks the mode the agent carries it out in, in the same turn, or
//! keeps it planning with what to change. Each runtime plans its own way and goes on from an
//! approved plan its own way: `Planner` says which, and `go_on_from_plan` is the one place
//! where that differs. A new runtime that plans adds itself there. A coding CLI's call on the
//! hub can end before the user answers, when they stop the agent or the CLI stops waiting: the
//! answer then reaches the agent as a new message, and it goes on in a new turn.

use super::stream::PlanReview;
use super::{AgentManager, AgentStatus, Arc, Entry, Input, Runtime, Saved, Value, VixenTools, json};
use crate::engine::plan::{self, EXIT_PLAN, PLAN};
use crate::engine::tools::{ALLOW_ALL, only_looks};

/// The mode an approved plan is carried out in when the Settings page's own mode is Plan.
const AFTER_PLAN: &str = "auto";

/// What a coding CLI agent hears before the user's answer to a plan, when the call that handed
/// it over had already ended.
const GONE_CALL: &str = "[Vixen] Your ExitPlanMode call ended before the user answered it. Here is their answer to that plan.";

/// How a running agent plans, and how it goes on once its plan is approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Planner {
    /// Claude Code on its own tools, in its own plan mode. Approved, it takes the new mode
    /// over its control protocol.
    ClaudeCode,
    /// Claude Code on Vixen's tools. Claude Code stays in its default mode and asks Vixen
    /// about every call; Vixen decides by the mode its tools carry, which approval changes.
    ClaudeCodeOnVixenTools,
    /// Vixen's engine: it refuses changes itself, and takes the new mode with the approval.
    Engine,
    /// A coding CLI on its own tools (Codex, Gemini). It asks Vixen about every change, which
    /// Vixen refuses while it plans, and hands its plan over with `ExitPlanMode` on Vixen's hub:
    /// the call waits for the user, and tells the agent their answer. Neither CLI's own plan
    /// mode fits: Gemini doesn't say what a plan holds when it asks, and Codex's collaboration
    /// modes are behind its experimental API. Approved, Vixen answers in the new mode.
    Cli,
}

impl Planner {
    /// How a Claude Code agent plans, if it starts in `mode`.
    pub(super) fn for_claude_code(mode: &str, on_vixen_tools: bool) -> Option<Self> {
        (mode == PLAN).then_some(if on_vixen_tools { Self::ClaudeCodeOnVixenTools } else { Self::ClaudeCode })
    }

    /// How an engine agent plans, if it starts in `mode`.
    pub(super) fn for_engine(mode: &str) -> Option<Self> {
        (mode == PLAN).then_some(Self::Engine)
    }

    /// How an agent in another coding CLI plans, if it starts in `mode`.
    pub(super) fn for_cli(mode: &str) -> Option<Self> {
        (mode == PLAN).then_some(Self::Cli)
    }
}

/// The `--permission-mode` Claude Code starts in: its own plan mode for an agent that plans on
/// its own tools; default when Vixen answers what it asks; else the agent's own mode.
pub(super) fn claude_code_mode(mode: &str, on_vixen_tools: bool, answered_by_vixen: bool) -> &str {
    if on_vixen_tools {
        "default"
    } else if mode == PLAN {
        PLAN
    } else if answered_by_vixen {
        "default"
    } else {
        mode
    }
}

/// The mode an approved plan is carried out in, unless the user picks another: the Settings
/// page's own, as the agent would have run in without planning.
pub fn mode_after_plan(settings_mode: &str) -> &str {
    if settings_mode == PLAN { AFTER_PLAN } else { settings_mode }
}

/// Whether the agent is in a coding CLI, which hands its plans over on Vixen's hub.
fn hands_plans_over_on_hub(saved: &Saved) -> bool {
    matches!(saved.agent.session_runtime, Some(Runtime::Codex | Runtime::Gemini))
}

/// Whether the turn that handed over the plan at `index` ended, as when the user stopped it.
fn turn_is_over(saved: &Saved, index: usize) -> bool {
    saved.transcript.entries[index..].iter().any(|entry| matches!(entry, Entry::TurnEnded { .. }))
}

/// The agent's status once the user answered the plan at `index`: back to work, unless
/// something else waits for them. With `gone`, the call that handed the plan over has ended and
/// the answer goes as a new message: from Idle once that turn is over, so the run makes way for
/// one in the new mode, or into the turn still going.
fn settle_after_review(saved: &mut Saved, index: usize, gone: bool) {
    if saved.transcript.pending_permissions() > 0 {
        return;
    }
    saved.agent.status = if gone && turn_is_over(saved, index) { AgentStatus::Idle } else { AgentStatus::Working };
}

/// A plan that waits for its answer, as it is before the user gives one.
struct Unanswered {
    index: usize,
    entry: Entry,
    permission_mode: Option<String>,
    status: AgentStatus,
}

impl Unanswered {
    fn of(saved: &Saved, request_id: &str) -> Option<Self> {
        let (index, _) = saved.transcript.pending_plan(request_id)?;
        Some(Self { index, entry: saved.transcript.entries[index].clone(), permission_mode: saved.agent.permission_mode.clone(), status: saved.agent.status })
    }

    fn put_back(self, saved: &mut Saved) {
        saved.transcript.entries[self.index] = self.entry;
        saved.agent.permission_mode = self.permission_mode;
        saved.agent.status = self.status;
    }
}

impl VixenTools {
    /// The same tools, for an agent that goes on in another permission mode.
    fn in_mode(&self, mode: &str) -> Self {
        Self {
            toolbox: self.toolbox.moved_to(self.toolbox.root.clone()),
            permission_mode: mode.to_string(),
            read_only: self.read_only,
            model: self.model.clone(),
            subagent_models: self.subagent_models.clone(),
            looking: self.looking,
        }
    }
}

impl AgentManager {
    /// Approve the plan agent `id` handed over as request `request_id`, as the user left it
    /// (`edited`, or as written), and let it carry the plan out in `mode`, in the same turn. A
    /// coding CLI whose call on the hub is gone hears it in a new turn instead.
    pub fn approve_plan(self: &Arc<Self>, id: &str, request_id: &str, mode: &str, edited: Option<String>) -> Result<(), String> {
        if mode == PLAN || !crate::config::PERMISSION_MODES.contains(&mode) {
            return Err("Pick the mode the agent carries out the plan in. It can't stay in Plan.".into());
        }
        if edited.as_deref().is_some_and(|plan| plan.trim().is_empty()) {
            return Err("Write the plan the agent should follow, or approve it as it is.".into());
        }
        let settings_mode = self.options_of(id).permission_mode;
        let waiting = self.is_waiting_on_hub(request_id);
        let (index, input, on_hub, gone, before) = self
            .update(id, |saved| {
                let before = Unanswered::of(saved, request_id)?;
                let (_, written) = saved.transcript.pending_plan(request_id)?;
                let mut input = written.clone();
                let edited = edited.filter(|plan| plan.trim() != plan::plan_of(written).trim());
                if let Some(plan) = &edited {
                    match input.as_object_mut() {
                        Some(fields) => _ = fields.insert("plan".into(), json!(plan)),
                        None => input = json!({ "plan": plan }),
                    }
                }
                let answer = PlanReview::Approved { mode: mode.to_string(), edited: edited.is_some() };
                let index = saved.transcript.review_plan(request_id, answer, input.clone())?;
                // The default mode, when that's the one picked; never Plan, which would plan again.
                saved.agent.permission_mode = (mode != settings_mode).then(|| mode.to_string());
                let on_hub = hands_plans_over_on_hub(saved);
                let gone = if on_hub { !waiting } else { turn_is_over(saved, index) };
                settle_after_review(saved, index, gone);
                Some((index, input, on_hub, gone, before))
            })?
            .ok_or("That plan was already answered.")?;
        self.emit_entry(id, index);
        // Nobody waits for the answer any more: it's told in a new turn, by a run in the new mode.
        let heard = if gone && !on_hub {
            if let Some(process) = self.running.lock().unwrap().get_mut(id) {
                process.planning = None;
                process.stale = true;
            }
            false
        } else {
            self.go_on_from_plan(id, request_id, input.clone(), mode)
        };
        if !heard && (on_hub || gone) {
            self.carry_on_after_plan(id, &plan::approved(&input), before)?;
        }
        self.emit_agent(id);
        self.host.attention_changed();
        Ok(())
    }

    /// Keep agent `id` planning: it hears what the user wants changed in the plan it handed
    /// over as request `request_id`, and hands over a new one.
    pub fn revise_plan(self: &Arc<Self>, id: &str, request_id: &str, feedback: &str) -> Result<(), String> {
        let feedback = feedback.trim();
        if feedback.is_empty() {
            return Err("Say what should change in the plan.".into());
        }
        let waiting = self.is_waiting_on_hub(request_id);
        let (index, on_hub, gone, before) = self
            .update(id, |saved| {
                let before = Unanswered::of(saved, request_id)?;
                let (_, input) = saved.transcript.pending_plan(request_id)?;
                let input = input.clone();
                let index = saved.transcript.review_plan(request_id, PlanReview::Revised { feedback: feedback.to_string() }, input)?;
                let on_hub = hands_plans_over_on_hub(saved);
                let gone = if on_hub { !waiting } else { turn_is_over(saved, index) };
                settle_after_review(saved, index, gone);
                Some((index, on_hub, gone, before))
            })?
            .ok_or("That plan was already answered.")?;
        self.emit_entry(id, index);
        let refusal = Input::Refuse { request_id: request_id.to_string(), message: plan::revise(feedback) };
        if !on_hub && !gone {
            self.write(id, refusal);
        } else if self.answer_plan(id, refusal).is_err() {
            self.carry_on_after_plan(id, &plan::revise(feedback), before)?;
        }
        self.emit_agent(id);
        self.host.attention_changed();
        Ok(())
    }

    /// Tell agent `id` the user's answer to a plan it handed over, as a new message, once the
    /// call that waited for it is gone: the user stopped the agent, or its CLI gave up waiting.
    /// It goes on in a new turn, started again in its new mode if the old one is over. Refused,
    /// as when a spending limit is reached, the plan waits for its answer again, as it was `before`.
    fn carry_on_after_plan(self: &Arc<Self>, id: &str, answer: &str, before: Unanswered) -> Result<(), String> {
        self.send(id, &format!("{GONE_CALL}\n\n{answer}")).inspect_err(|_| {
            let index = before.index;
            let taken_back = self.update(id, |saved| {
                // The message was taken, and the agent hears it once it can start.
                if saved.agent.status == AgentStatus::Failed {
                    return false;
                }
                before.put_back(saved);
                true
            });
            if taken_back == Ok(true) {
                self.emit_entry(id, index);
            }
            self.emit_agent(id);
            self.host.attention_changed();
        })
    }

    /// Whether the call that handed over plan `request_id` on the hub still waits for its answer.
    fn is_waiting_on_hub(&self, request_id: &str) -> bool {
        self.plans.lock().unwrap().contains_key(request_id)
    }

    /// Whether `request_id` is a plan agent `id` is waiting on.
    pub(super) fn is_pending_plan(&self, id: &str, request_id: &str) -> bool {
        self.with_agent(id, |saved| saved.transcript.pending_plan(request_id).is_some()).unwrap_or(false)
    }

    /// The mode a plan is carried out in when the user doesn't pick one.
    pub(super) fn default_mode_after_plan(&self, id: &str) -> String {
        mode_after_plan(&self.options_of(id).permission_mode).to_string()
    }

    /// Tell the running agent its plan is approved, and let it go on in `mode` without starting
    /// again: the one step each runtime takes its own way. It starts again before its next
    /// message, so that one runs with every setting of the new mode. False if a coding CLI's
    /// call on the hub was gone, so the agent didn't hear it.
    fn go_on_from_plan(&self, id: &str, request_id: &str, input: Value, mode: &str) -> bool {
        let mut running = self.running.lock().unwrap();
        let Some(process) = running.get_mut(id) else { return false };
        let request_id = request_id.to_string();
        let Some(planner) = process.planning.take() else {
            return process.input.send(Input::Permission { request_id, allow: true, input }).is_ok();
        };
        process.stale = true;
        let runtime_mode = match planner {
            Planner::ClaudeCode => {
                // Vixen answers what Claude Code asks while the agent only looks, and in Allow
                // all (see `start`): then Claude Code goes on asking it about everything.
                if process.mode_by_vixen.is_some() || mode == ALLOW_ALL {
                    process.mode_by_vixen = Some(mode.to_string());
                    "default"
                } else {
                    mode
                }
            }
            Planner::ClaudeCodeOnVixenTools => {
                if let Some(vixen) = &process.vixen {
                    process.vixen = Some(Arc::new(vixen.in_mode(mode)));
                }
                "default"
            }
            Planner::Engine => mode,
            Planner::Cli => {
                process.mode_by_vixen = Some(mode.to_string());
                mode
            }
        };
        let approval = Input::ApprovePlan { request_id, input, mode: runtime_mode.to_string() };
        if planner == Planner::Cli {
            drop(running);
            self.answer_plan(id, approval).is_ok()
        } else {
            process.input.send(approval).is_ok()
        }
    }

    /// Whether agent `id` is a coding CLI that plans: Vixen's hub offers it `ExitPlanMode`.
    pub fn plans_on_hub(&self, id: &str) -> bool {
        self.running.lock().unwrap().get(id).is_some_and(|process| process.planning == Some(Planner::Cli))
    }

    /// Hand the user the plan a coding CLI agent gave Vixen's `ExitPlanMode`, and wait for their
    /// answer: what the agent hears, as a result if they approved it and an error if not.
    pub async fn hand_over_plan(&self, id: &str, input: Value) -> Result<String, String> {
        if !self.plans_on_hub(id) {
            return Err(plan::NOT_PLANNING.into());
        }
        if plan::plan_of(&input).trim().is_empty() {
            return Err("plan is required: write the whole plan in Markdown.".into());
        }
        let request_id = format!("plan-{}", super::new_token());
        let (answer, answered) = tokio::sync::oneshot::channel();
        self.plans.lock().unwrap().insert(request_id.clone(), (id.to_string(), answer));
        self.record_event(id, super::Event::PermissionRequest { request_id, tool_name: EXIT_PLAN.into(), input });
        match answered.await {
            Ok(Input::ApprovePlan { input, .. } | Input::Permission { allow: true, input, .. }) => Ok(plan::approved(&input)),
            Ok(Input::Refuse { message, .. }) => Err(message),
            Ok(_) => Err("The user didn't approve the plan. Ask them what they'd like instead.".into()),
            Err(_) => Err("The plan wasn't answered: the user stopped the agent.".into()),
        }
    }

    /// Give the answer to a plan agent `id` handed over on the hub to the call waiting for it,
    /// or the input back if it isn't one. Stopping the agent lets go of what it waits for.
    pub(super) fn answer_plan(&self, id: &str, input: Input) -> Result<(), Input> {
        let request_id = match &input {
            Input::ApprovePlan { request_id, .. } | Input::Refuse { request_id, .. } | Input::Permission { request_id, .. } => request_id.clone(),
            Input::Interrupt => {
                self.forget_plans(id);
                return Err(input);
            }
            Input::User(_) | Input::Compact { .. } => return Err(input),
        };
        let waiting = self.plans.lock().unwrap().remove(&request_id);
        match waiting {
            Some((_, answer)) => answer.send(input),
            None => Err(input),
        }
    }

    /// Let go of the plans agent `id` handed over on the hub: their calls end unanswered, and
    /// the user's answer reaches the agent as a new message. On stop, and once the CLI no
    /// longer waits on them: its turn ended, or the call did.
    pub(super) fn forget_plans(&self, id: &str) {
        self.plans.lock().unwrap().retain(|_, (agent, _)| agent != id);
    }

    /// Whether the agent plans now: it changes nothing until the user approves its plan.
    pub(super) fn is_planning(&self, id: &str) -> bool {
        self.running.lock().unwrap().get(id).is_some_and(|process| process.planning.is_some())
    }

    /// Answer what a Claude Code agent asks while it plans, or asks about `ExitPlanMode` when
    /// it doesn't. True if answered; false leaves it to the usual answers, and a plan to the user.
    pub(super) fn answer_while_planning(&self, id: &str, request_id: &str, tool_name: &str, input: &Value) -> bool {
        let planner = self.running.lock().unwrap().get(id).and_then(|process| process.planning);
        let planning = planner.is_some();
        let name = tool_name.strip_prefix("mcp__vixen__").unwrap_or(tool_name);
        let refuse = |message: String| self.write(id, Input::Refuse { request_id: request_id.to_string(), message });
        if name == EXIT_PLAN && planner == Some(Planner::Cli) {
            // The CLI asks to call the hub, whose call hands the plan to the user.
            self.write(id, Input::Permission { request_id: request_id.to_string(), allow: true, input: input.clone() });
            return true;
        }
        if name == EXIT_PLAN {
            if !planning {
                refuse(plan::NOT_PLANNING.into());
            }
            return !planning;
        }
        if !planning {
            return false;
        }
        let allow = || self.write(id, Input::Permission { request_id: request_id.to_string(), allow: true, input: input.clone() });
        // Claude Code's own plan mode writes the plan to a file of its own; no other planner may.
        if planner == Some(Planner::ClaudeCode) && plan::is_edit(name) && plan::is_claude_codes_plan_file(input) {
            allow();
            return true;
        }
        let looking = self.with_agent(id, |saved| saved.agent.looking).unwrap_or(false);
        if let Some(refusal) = plan::planning_refusal(name, input, looking) {
            refuse(refusal);
            return true;
        }
        // A command that only looks runs where it is, without setting up a worktree.
        if name == "Bash" && only_looks(input["command"].as_str().unwrap_or_default()) && !crate::engine::tools::leaves_sandbox(name, input) {
            allow();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_code_plans_in_its_own_plan_mode_only_on_its_own_tools() {
        assert_eq!(claude_code_mode(PLAN, false, false), PLAN);
        assert_eq!(claude_code_mode(PLAN, false, true), PLAN, "also while it only looks");
        assert_eq!(claude_code_mode(PLAN, true, false), "default", "on Vixen's tools Vixen refuses its changes");
        assert_eq!(claude_code_mode("acceptEdits", false, false), "acceptEdits");
        assert_eq!(claude_code_mode("allowAll", false, true), "default");
    }

    #[test]
    fn an_approved_plan_goes_on_in_the_settings_mode_but_never_in_plan() {
        assert_eq!(mode_after_plan("acceptEdits"), "acceptEdits");
        assert_eq!(mode_after_plan(PLAN), AFTER_PLAN);
        assert_eq!(Planner::for_claude_code(PLAN, true), Some(Planner::ClaudeCodeOnVixenTools));
        assert_eq!(Planner::for_claude_code("auto", false), None);
        assert_eq!(Planner::for_engine(PLAN), Some(Planner::Engine));
        assert_eq!(Planner::for_cli(PLAN), Some(Planner::Cli));
        assert_eq!(Planner::for_cli("acceptEdits"), None);
    }
}

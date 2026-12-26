//! `agents/orchestrator-loop-recovery-call.ts`: the one call from the end-turn and reflection
//! handlers into loop recovery.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::agent_state::AgentState;
use sb_js::{JsString, jsre};
use sb_verify::agents::autonomy::control_loop_tracker::{ControlLoopGateKind, ControlLoopTracker};

use crate::agents::orchestrator_intervention_pipeline::{
    InterventionError, LoopRecoveryIntervention, LoopRecoveryParams,
    handle_background_loop_recovery,
};
use crate::agents::orchestrator_reflection_handler::types::{BgHandlerContext, HandlerCore};
use crate::re::fixed;
use crate::text::{trim, units};

fixed!(WHITESPACE, r"\s+", "g");

/// What the handler says about one recovery: the state, the kind, the reason and the gate.
#[derive(Clone)]
pub struct LoopRecoveryCall {
    pub state: AgentState,
    pub kind: ControlLoopGateKind,
    pub reason: JsString,
    pub gate: Option<JsString>,
}

/// The run state every call hands over. `tracker` differs: a background context has one, an
/// interactive one may not.
fn shared_params(
    core: &HandlerCore,
    tracker: Rc<RefCell<ControlLoopTracker>>,
    progress_assessment_enabled: Option<bool>,
    title: JsString,
    call: LoopRecoveryCall,
) -> LoopRecoveryParams {
    let iteration = call.state.iteration;
    LoopRecoveryParams {
        chat_id: core.chat_id.clone(),
        identity_key: core.identity_key.clone(),
        prompt: core.prompt.clone(),
        title,
        language: None,
        state: call.state,
        strategy: (*core.execution_strategy).clone(),
        tracker,
        execution_journal: Rc::clone(&core.execution_journal),
        kind: call.kind,
        reason: Some(call.reason),
        gate: call.gate,
        iteration,
        available_tool_names: Some(core.current_tool_names.clone()),
        self_verification: Rc::clone(&core.self_verification),
        usage_handler: core.usage_handler.clone(),
        on_progress: Rc::new(|_| Ok(())),
        session: Rc::clone(&core.session),
        worker_collector: None,
        workspace_lease: None,
        parent_run: core.parent_run.clone(),
        daemon_mode: false,
        max_recovery_episodes: None,
        progress_assessment_enabled,
        task_started_at_ms: Some(core.task_started_at_ms),
    }
}

pub fn bg_params(
    core: &HandlerCore,
    bg: &BgHandlerContext,
    daemon_mode: bool,
    call: LoopRecoveryCall,
) -> LoopRecoveryParams {
    let mut params = shared_params(
        core,
        Rc::clone(&bg.control_loop_tracker),
        bg.progress_assessment_enabled,
        bg.progress_title.clone(),
        call,
    );
    params.language = Some(bg.progress_language);
    params.iteration = bg.iteration;
    params.on_progress = Rc::clone(&bg.emit_progress);
    params.worker_collector = bg.worker_collector.clone();
    params.workspace_lease = bg.workspace_lease.clone();
    params.daemon_mode = daemon_mode;
    params
}

/// `prompt.replace(/\s+/g, " ").trim().slice(0, 80) || "Task"`.
fn title_of(prompt: &JsString) -> Result<JsString, InterventionError> {
    let collapsed = jsre::try_replace(prompt.units(), &mut WHITESPACE.clone(), &units(" "))?;
    let trimmed = trim(&JsString::from_units(collapsed));
    let title = JsString::from_units(trimmed.units()[..trimmed.units().len().min(80)].to_vec());
    Ok(if title.is_empty() {
        JsString::from("Task")
    } else {
        title
    })
}

/// `runBgLoopRecovery`. It returns the recovery's promise, which takes two turns more.
pub async fn run_bg_loop_recovery(
    params: LoopRecoveryParams,
    core: HandlerCore,
) -> Result<LoopRecoveryIntervention, InterventionError> {
    let recovery = sb_rt::start(handle_background_loop_recovery(
        params,
        Rc::clone(&core.intervention_deps),
    ));
    sb_rt::yield_now().await;
    recovery.await
}

/// `runInteractiveLoopRecovery`: nothing without a tracker.
pub async fn run_interactive_loop_recovery(
    core: HandlerCore,
    tracker: Option<Rc<RefCell<ControlLoopTracker>>>,
    progress_assessment_enabled: Option<bool>,
    call: LoopRecoveryCall,
) -> Result<Option<LoopRecoveryIntervention>, InterventionError> {
    let Some(tracker) = tracker else {
        return Ok(None);
    };
    let title = title_of(&core.prompt)?;
    let params = shared_params(&core, tracker, progress_assessment_enabled, title, call);
    // It returns the recovery's promise itself, as the background call does.
    Ok(Some(run_bg_loop_recovery(params, core).await?))
}

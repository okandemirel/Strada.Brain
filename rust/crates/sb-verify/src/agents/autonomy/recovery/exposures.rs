//! The exposures still to be closed: what the hooks showed, and the report that judges it.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::learning::hooks::error_learning_hooks as hooks;
use sb_contracts::traits::ErrorLessons;
use sb_js::JsString;

use super::parsers::Observation;
use super::{ErrorAnalysis, State};

/// A repair that lands later than this is not this error's repair.
const RESOLUTION_LINK_WINDOW_MS: f64 = 120_000.0;
/// One open error for each tool, this many tools.
const MAX_OPEN_ERRORS: usize = 32;

/// An analysed failure whose repair has not been reported yet.
pub(super) struct OpenError {
    /// The id the learning hooks issued for this exposure.
    pub(super) correlation_id: String,
    pub(super) error_output: JsString,
    pub(super) analysis: ErrorAnalysis,
    pub(super) at: f64,
}

/// The parameters of `recordResolution`.
#[derive(Clone, Debug)]
pub struct ResolutionReport {
    pub tool_name: String,
    pub error_output: JsString,
    pub analysis: ErrorAnalysis,
    pub action: JsString,
    pub success: bool,
    pub resolution_time_ms: Option<f64>,
    pub attempts: Option<f64>,
    /// Which guidance the run used; `None` means nobody said.
    pub applied_instinct_ids: Option<Vec<String>>,
    pub task_run_id: Option<String>,
    /// The exposure this closes; `None` means the engine's open error for the tool.
    pub correlation_id: Option<String>,
    pub derivation: Option<hooks::ResolutionDerivation>,
}

/// The hooks, when learning is enabled.
pub(super) fn enabled_hooks(state: &RefCell<State>) -> Option<Rc<dyn ErrorLessons>> {
    let state = state.borrow();
    state
        .hooks
        .clone()
        .filter(|_| state.config.enable_learning == Some(true))
}

/// The run this error belongs to, when the host knows it.
fn current_task_run_id(state: &RefCell<State>) -> Option<String> {
    let resolve = state.borrow().config.resolve_task_run_id.clone();
    resolve.and_then(|resolve| resolve())
}

/// `...((given ?? current()) === undefined ? {} : { taskRunId: given ?? current() })`.
fn task_run_id(state: &RefCell<State>, given: Option<&String>) -> Option<String> {
    let current = || given.cloned().or_else(|| current_task_run_id(state));
    current()?;
    current()
}

fn session_id(state: &RefCell<State>) -> String {
    let id = state.borrow().config.session_id.clone();
    id.unwrap_or_else(|| "default".to_owned())
}

/// The context of the one exposure an analysed failure makes.
pub(super) fn context_before(
    state: &RefCell<State>,
    tool_name: &str,
    content: &JsString,
    observed: Option<Observation>,
) -> hooks::ErrorContext {
    let session_id = session_id(state);
    let task_run_id = task_run_id(state, None);
    let user_id = state.borrow().config.user_id.clone();
    let (file_path, metadata) = observed.map_or((None, None), |o| (o.file_path, Some(o.metadata)));
    hooks::ErrorContext {
        tool_name: tool_name.to_owned(),
        error_output: content.clone(),
        analysis: hooks::ErrorAnalysis {
            has_errors: true,
            error_count: 0.0,
            summary: JsString::new(),
            recovery_injection: JsString::new(),
            learned_solutions: None,
        },
        session_id,
        task_run_id,
        user_id,
        timestamp: sb_rt::date_now(),
        file_path,
        metadata,
    }
}

/// Keep which exposure this is. One it replaces can no longer be closed, so the hooks let it go.
pub(super) fn remember(
    state: &RefCell<State>,
    tool_name: &str,
    mut open: OpenError,
) -> Result<(), AppError> {
    let discard = |id: String| -> Result<(), AppError> {
        let lessons = state.borrow().hooks.clone();
        lessons.map_or(Ok(()), |l| l.discard_exposure(id))
    };
    let replaced = state
        .borrow()
        .open_errors
        .iter()
        .find(|(tool, _)| tool == tool_name)
        .map(|(_, held)| held.correlation_id.clone());
    if let Some(replaced) = replaced.filter(|id| *id != open.correlation_id) {
        discard(replaced)?;
    }
    // The clock is read after the replaced exposure is discarded.
    open.at = sb_rt::date_now();
    {
        let open_errors = &mut state.borrow_mut().open_errors;
        match open_errors.iter_mut().find(|(tool, _)| tool == tool_name) {
            Some((_, held)) => *held = open,
            None => open_errors.push((tool_name.to_owned(), open)),
        }
    }
    loop {
        let oldest = {
            let open_errors = &mut state.borrow_mut().open_errors;
            if open_errors.len() <= MAX_OPEN_ERRORS {
                return Ok(());
            }
            open_errors.remove(0).1.correlation_id
        };
        discard(oldest)?;
    }
}

/// Take the tool's open error. One that is still in time becomes the report of an observed
/// success: no text is reported, because none was observed.
pub(super) fn take_observed(
    state: &RefCell<State>,
    tool_name: &str,
) -> Result<Option<ResolutionReport>, AppError> {
    let open = {
        let open_errors = &mut state.borrow_mut().open_errors;
        let at = open_errors.iter().position(|(tool, _)| tool == tool_name);
        at.map(|i| open_errors.remove(i).1)
    };
    let Some(open) = open else {
        return Ok(None);
    };
    if sb_rt::date_now() - open.at > RESOLUTION_LINK_WINDOW_MS {
        let lessons = state.borrow().hooks.clone();
        if let Some(lessons) = lessons {
            lessons.discard_exposure(open.correlation_id)?;
        }
        return Ok(None);
    }
    if enabled_hooks(state).is_none() {
        return Ok(None);
    }
    Ok(Some(ResolutionReport {
        tool_name: tool_name.to_owned(),
        error_output: open.error_output,
        analysis: open.analysis,
        action: JsString::new(),
        success: true,
        resolution_time_ms: None,
        attempts: None,
        applied_instinct_ids: None,
        task_run_id: None,
        correlation_id: Some(open.correlation_id),
        derivation: Some(hooks::ResolutionDerivation::ObservedSuccess),
    }))
}

pub(super) async fn record_resolution(
    state: Rc<RefCell<State>>,
    report: ResolutionReport,
) -> Result<(), AppError> {
    let Some(lessons) = enabled_hooks(&state) else {
        return Ok(());
    };
    let correlation_id = {
        let open_errors = &mut state.borrow_mut().open_errors;
        let at = open_errors
            .iter()
            .position(|(tool, _)| *tool == report.tool_name);
        let open = at.and_then(|i| open_errors.get(i).map(|(_, o)| o.correlation_id.clone()));
        let id = report.correlation_id.clone().or_else(|| open.clone());
        // Only the entry this resolution is for: a newer failure keeps its own.
        if let Some(i) = at.filter(|_| open == id) {
            open_errors.remove(i);
        }
        id
    };
    let error_context = hooks::ErrorContext {
        tool_name: report.tool_name,
        error_output: report.error_output,
        analysis: report.analysis.to_contract(),
        session_id: session_id(&state),
        task_run_id: None,
        user_id: None,
        timestamp: sb_rt::date_now(),
        file_path: None,
        metadata: None,
    };
    let resolution = hooks::ResolutionContext {
        error_context,
        action: report.action,
        success: report.success,
        resolution_tool: None,
        resolution_time_ms: report.resolution_time_ms,
        attempts: report.attempts,
        applied_instinct_ids: report.applied_instinct_ids,
        task_run_id: task_run_id(&state, report.task_run_id.as_ref()),
        correlation_id,
        derivation: report.derivation,
    };
    sb_rt::start(async move { lessons.on_after_error_resolution(resolution).await }).await
}

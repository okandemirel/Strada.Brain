//! The error recovery engine: tool failures are categorised and turned into context the model can
//! act on, and the exposures the learning hooks count are closed when the tool succeeds.

mod categories;
mod exposures;
mod parsers;
mod render;

pub use categories::ErrorCategory;
pub use exposures::ResolutionReport;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::learning::error_signature::ErrorSignature;
use sb_contracts::learning::hooks::error_learning_hooks as hooks;
use sb_contracts::traits::ErrorLessons;
use sb_js::{JsError, JsString};
use sb_rt::Task;

use exposures::OpenError;

/// A regular expression that ran out of stack.
fn threw(e: JsError) -> AppError {
    let mut error = AppError::new(e.message);
    error.name = "RangeError".to_owned();
    error
}

#[derive(Clone, Debug, PartialEq)]
pub struct ErrorAnalysis {
    pub has_errors: bool,
    pub error_count: f64,
    pub summary: JsString,
    /// Ready to append to the tool result.
    pub recovery_injection: JsString,
    pub learned_solutions: Option<JsString>,
    /// The failure's classification for error-pattern learning, never message text.
    pub signature: Option<ErrorSignature>,
}

impl ErrorAnalysis {
    /// The analysis as the hooks' context holds it: they do not read the signature.
    fn to_contract(&self) -> hooks::ErrorAnalysis {
        hooks::ErrorAnalysis {
            has_errors: self.has_errors,
            error_count: self.error_count,
            summary: self.summary.clone(),
            recovery_injection: self.recovery_injection.clone(),
            learned_solutions: self.learned_solutions.clone(),
        }
    }
}

/// `resolveTaskRunId`; a host that cannot answer says `None`.
pub type ResolveTaskRunId = Rc<dyn Fn() -> Option<String>>;

#[derive(Clone, Default)]
pub struct ErrorRecoveryConfig {
    pub enable_learning: Option<bool>,
    /// Session ID for learning correlation.
    pub session_id: Option<String>,
    /// Which run is executing right now, asked at the moment it is needed.
    pub resolve_task_run_id: Option<ResolveTaskRunId>,
    /// Whose run this engine serves.
    pub user_id: Option<String>,
}

#[derive(Default)]
struct State {
    hooks: Option<Rc<dyn ErrorLessons>>,
    config: ErrorRecoveryConfig,
    /// The exposure still to be closed, per tool, oldest tool first.
    open_errors: Vec<(String, OpenError)>,
}

pub struct ErrorRecoveryEngine {
    state: Rc<RefCell<State>>,
    /// The fire-and-forget learning work, so a caller can wait for it.
    learning_work: RefCell<Task<()>>,
}

impl Default for ErrorRecoveryEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ErrorRecoveryEngine {
    pub fn new() -> Self {
        let resolved = Task::pending();
        resolved.settle(());
        Self {
            state: Rc::default(),
            learning_work: RefCell::new(resolved),
        }
    }

    /// Wait for the learning work `analyze` started. Left out of the product: only tests wait.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn flush_learning(&self) {
        let work = self.learning_work.borrow().clone();
        work.await;
    }

    pub fn enable_learning(
        &self,
        lessons: Rc<dyn ErrorLessons>,
        config: Option<ErrorRecoveryConfig>,
    ) -> Result<(), AppError> {
        let mut config = config.unwrap_or_default();
        config.enable_learning.get_or_insert(true);
        {
            let mut state = self.state.borrow_mut();
            state.hooks = Some(Rc::clone(&lessons));
            state.config = config;
        }
        lessons.enable()
    }

    pub fn is_learning_enabled(&self) -> bool {
        exposures::enabled_hooks(&self.state).is_some()
    }

    /// Record a resolution for learning. Left out of the product: only tests report one from
    /// outside, `analyze` reports what it observes.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn record_resolution(&self, report: ResolutionReport) -> Result<(), AppError> {
        exposures::record_resolution(Rc::clone(&self.state), report).await
    }

    /// Analyze a tool result for actionable errors; `None` when there are none.
    pub fn analyze(
        &self,
        tool_name: &str,
        result: &ToolResult,
    ) -> Result<Option<ErrorAnalysis>, AppError> {
        let failed = result.is_error == Some(true);
        let content = &result.content;
        if !failed && !parsers::might_contain_errors(tool_name, content) {
            // The same tool succeeding after an analysed failure is the completion signal.
            self.report_observed_resolution(tool_name)?;
            return Ok(None);
        }

        let mut analysis = match tool_name {
            "dotnet_build" => render::build(content).map_err(threw)?,
            "dotnet_test" => render::tests(content).map_err(threw)?,
            "shell_exec" => render::shell(content).map_err(threw)?,
            _ => failed.then(|| render::generic(tool_name, content)),
        };

        // Learned solutions only for an error that has an analysis to carry them.
        let mut learned = JsString::new();
        let mut correlation_id: Option<String> = None;
        if analysis.is_some()
            && let Some(lessons) = exposures::enabled_hooks(&self.state)
        {
            let observed = parsers::observation_context(content).map_err(threw)?;
            let shown = lessons.on_before_error_analysis(exposures::context_before(
                &self.state,
                tool_name,
                content,
                observed,
            ))?;
            learned = JsString::from(shown.recovery_injection.as_str());
            correlation_id = Some(shown.correlation_id).filter(|id| !id.is_empty());
        }

        if self.is_learning_enabled()
            && let Some(analysis) = &mut analysis
        {
            analysis.learned_solutions = Some(learned.clone());
            if !learned.is_empty() {
                analysis.recovery_injection.push_str("\n");
                analysis.recovery_injection.push(&learned);
            }
        }

        match (&analysis, correlation_id) {
            (Some(analysis), Some(correlation_id)) => {
                exposures::remember(
                    &self.state,
                    tool_name,
                    OpenError {
                        correlation_id,
                        error_output: content.clone(),
                        analysis: analysis.clone(),
                        // Set by `remember`.
                        at: 0.0,
                    },
                )?;
            }
            (None, _) if !failed => self.report_observed_resolution(tool_name)?,
            _ => {}
        }
        Ok(analysis)
    }

    /// The same tool succeeded after an analysed failure: report it, as observed.
    fn report_observed_resolution(&self, tool_name: &str) -> Result<(), AppError> {
        let Some(report) = exposures::take_observed(&self.state, tool_name)? else {
            return Ok(());
        };
        // `analyze` is synchronous, so the record is scheduled behind the earlier ones.
        let earlier = self.learning_work.borrow().clone();
        let state = Rc::clone(&self.state);
        let work = sb_rt::start(async move {
            earlier.await;
            let record = sb_rt::start(exposures::record_resolution(state, report));
            // `then` returning a promise adopts it two ticks on, and `catch` adds one.
            sb_rt::yield_now().await;
            // Learning is never allowed to break a tool loop.
            let _ = record.await;
            sb_rt::yield_now().await;
        });
        *self.learning_work.borrow_mut() = work;
        Ok(())
    }
}

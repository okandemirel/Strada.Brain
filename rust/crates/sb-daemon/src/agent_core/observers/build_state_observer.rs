//! `agent-core/observers/build-state-observer.ts`: the build state of `SelfVerification`.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_verify::agents::autonomy::self_verification::GlobalBuildState;

use crate::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, Observer, create_observation,
};

/// `getState()`.
pub type BuildStateRef = Rc<dyn Fn() -> GlobalBuildState>;

/// What was last reported: the state and, for a failure, whether it was actionable.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reported {
    Unknown,
    Ok,
    FailedOwned,
    FailedNothingPending,
    FailedActionable,
}

pub struct BuildStateObserver {
    build_state: BuildStateRef,
    /// True while another subsystem owns repairing this build (the real-tree guardian).
    repair_owned_elsewhere: Rc<dyn Fn() -> bool>,
    last_reported: Cell<Option<Reported>>,
}

fn observe(summary: String, priority: f64, actionable: bool, context: Object) -> AgentObservation {
    create_observation(
        ObservationSource::Build,
        summary,
        ObservationOptions {
            priority: Some(priority),
            actionable: Some(actionable),
            context: Some(context),
        },
    )
}

fn pending_context(pending: &[String]) -> Object {
    let mut context = Object::new();
    let first = pending
        .iter()
        .take(10)
        .map(|file| Value::from(file.as_str()))
        .collect();
    context.insert("pendingFiles", Value::Array(first));
    context
}

impl BuildStateObserver {
    pub fn new(build_state: BuildStateRef) -> Self {
        Self::with_owner(build_state, Rc::new(|| false))
    }

    pub fn with_owner(
        build_state: BuildStateRef,
        repair_owned_elsewhere: Rc<dyn Fn() -> bool>,
    ) -> Self {
        Self {
            build_state,
            repair_owned_elsewhere,
            last_reported: Cell::new(None),
        }
    }
}

impl Observer for BuildStateObserver {
    fn name(&self) -> &str {
        "build-state-observer"
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        let state = (self.build_state)();
        let owned_elsewhere = state.last_build_ok == Some(false) && (self.repair_owned_elsewhere)();
        let file_count = state.pending_files.len();
        let key = match state.last_build_ok {
            None => Reported::Unknown,
            Some(true) => Reported::Ok,
            Some(false) if owned_elsewhere => Reported::FailedOwned,
            Some(false) if file_count == 0 => Reported::FailedNothingPending,
            Some(false) => Reported::FailedActionable,
        };

        // Only report on state changes.
        if self.last_reported.replace(Some(key)) == Some(key) {
            return Ok(Vec::new());
        }

        let observation = match key {
            Reported::Unknown => return Ok(Vec::new()),
            Reported::Ok => observe("Build succeeded".to_owned(), 10.0, false, Object::new()),
            Reported::FailedOwned => observe(
                format!(
                    "Build failed with {file_count} pending file(s) — the real-tree guardian owns this repair, so it is not work for anyone else"
                ),
                20.0,
                false,
                pending_context(&state.pending_files),
            ),
            // A failure with nothing pending names nothing to fix.
            Reported::FailedNothingPending => {
                let mut context = Object::new();
                context.insert(
                    "hasCompilableChanges",
                    Value::from(state.has_compilable_changes),
                );
                observe(
                    "Build state is failed, but no files are pending — nothing names what broke, so there is nothing to fix here".to_owned(),
                    20.0,
                    false,
                    context,
                )
            }
            Reported::FailedActionable => {
                let mut context = pending_context(&state.pending_files);
                context.insert(
                    "hasCompilableChanges",
                    Value::from(state.has_compilable_changes),
                );
                observe(
                    format!("Build failed with {file_count} pending file(s)"),
                    85.0,
                    true,
                    context,
                )
            }
        };
        Ok(vec![observation])
    }
}

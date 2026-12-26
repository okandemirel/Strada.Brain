//! What the original's tests replace with `vi.spyOn`. A hook sees the call's parameters and
//! returns the result to give, or `None` to let the function run. Built for tests only.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::jsre::JsError;

use sb_verify::agents::autonomy::visibility_boundary::InteractionBoundaryDecision;

use super::orchestrator_clarification::{ClarificationIntervention, UserVisibleBoundaryParams};
use super::orchestrator_intervention_pipeline::{
    DraftClarificationParams, InterventionError, LoopRecoveryParams, VerifierInterventionParams,
    VisibleDraftParams,
};
use super::orchestrator_intervention_pipeline::{LoopRecoveryIntervention, VerifierIntervention};

type Hook<P, T> = Option<Rc<dyn Fn(&P) -> Option<Result<T, InterventionError>>>>;

#[derive(Clone, Default)]
pub struct Hooks {
    pub verifier: Hook<VerifierInterventionParams, VerifierIntervention>,
    pub draft_clarification: Hook<DraftClarificationParams, ClarificationIntervention>,
    pub visible_draft: Hook<VisibleDraftParams, InteractionBoundaryDecision>,
    pub loop_recovery: Hook<LoopRecoveryParams, LoopRecoveryIntervention>,
    #[allow(clippy::type_complexity)]
    pub boundary: Option<
        Rc<
            dyn for<'a> Fn(
                &UserVisibleBoundaryParams<'a>,
            ) -> Option<Result<InteractionBoundaryDecision, JsError>>,
        >,
    >,
}

thread_local! {
    static HOOKS: RefCell<Hooks> = RefCell::default();
}

/// Replaces every hook of this thread.
pub fn set(hooks: Hooks) {
    HOOKS.with(|h| *h.borrow_mut() = hooks);
}

pub(crate) fn hooks() -> Hooks {
    HOOKS.with(|h| h.borrow().clone())
}

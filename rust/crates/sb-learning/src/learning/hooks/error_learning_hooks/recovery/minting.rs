//! What a resolution adds to the store: a rule, and a correction observation.

use std::future::Future;

use sb_contracts::learning::hooks::error_learning_hooks::{
    ResolutionContext, ResolutionDerivation,
};
use sb_contracts::learning::types::{ContextConditionType, InstinctType};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::classify::{extract_error_code, infer_error_category};
use super::hooks::{ErrorLearningHooks, Result};
use crate::host::call;
use crate::learning::pipeline::learning_pipeline::creation::condition;
use crate::learning::pipeline::learning_pipeline::{ConsiderInstinct, CorrectionObservation};

/// Whether there is a described repair to learn from: an observed success says only that the
/// failure stopped.
pub(super) fn describes_a_repair(resolution: &ResolutionContext) -> bool {
    resolution.derivation != Some(ResolutionDerivation::ObservedSuccess)
        && !sb_js::trim_units(resolution.action.units()).is_empty()
}

impl ErrorLearningHooks {
    pub(super) fn consider_instinct_from_resolution(
        &self,
        resolution: ResolutionContext,
    ) -> impl Future<Output = Result<()>> + 'static {
        let hooks = self.clone();
        async move {
            let context = &resolution.error_context;
            // The category of the original's details is not part of the rule.
            let _ = infer_error_category(&context.analysis);
            let message = context.error_output.slice(0, Some(500));
            let code = extract_error_code(&context.error_output);

            let mut params =
                ConsiderInstinct::new(InstinctType::ErrorFix, message, resolution.action.clone());
            params.tool_name = Some(context.tool_name.clone());
            params.context_conditions = Some(vec![
                condition(
                    ContextConditionType::ErrorCode,
                    code.as_deref().unwrap_or("unknown"),
                ),
                condition(ContextConditionType::ToolName, context.tool_name.as_str()),
            ]);
            call(hooks.inner.pipeline.consider_instinct_creation(params)).await?;
            Ok(())
        }
    }

    /// An error that was not tracked is still recorded as an observation.
    pub(super) fn learn_from_untracked_resolution(
        &self,
        resolution: ResolutionContext,
    ) -> impl Future<Output = Result<()>> + 'static {
        let hooks = self.clone();
        async move { call(hooks.record_resolution_observation(resolution)).await }
    }

    pub(super) fn record_resolution_observation(
        &self,
        resolution: ResolutionContext,
    ) -> impl Future<Output = Result<()>> + 'static {
        let hooks = self.clone();
        async move {
            if resolution.success && describes_a_repair(&resolution) {
                let context = resolution.error_context;
                let mut input = Object::new();
                input.insert(
                    JsString::from("error"),
                    Value::String(context.error_output.clone()),
                );
                call(
                    hooks
                        .inner
                        .pipeline
                        .observe_correction(CorrectionObservation {
                            session_id: context.session_id,
                            tool_name: context.tool_name,
                            original_input: input,
                            original_output: context.error_output,
                            correction: resolution.action,
                        }),
                )
                .await?;
            }
            Ok(())
        }
    }
}

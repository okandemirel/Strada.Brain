//! The case of `src/learning/hooks/error-learning-hooks.test.ts` that waited for the autonomy
//! bundle. The hooks here stand in for the learning ones: they give the private rule to its
//! owner only, so what is tested is that the run's user reaches them.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::learning::hooks::error_learning_hooks::{ErrorContext, ResolutionContext};
use sb_contracts::traits::{ErrorLessons, ErrorLessonsOnBeforeErrorAnalysisResult};
use sb_js::JsString;
use sb_turn::agents::orchestrator_autonomy_tracker::{
    CreateAutonomyBundleParams, ErrorLearning, create_autonomy_bundle,
};

struct Lessons;

#[async_trait(?Send)]
impl ErrorLessons for Lessons {
    fn enable(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn disable(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn on_before_error_analysis(
        &self,
        context: ErrorContext,
    ) -> Result<ErrorLessonsOnBeforeErrorAnalysisResult, AppError> {
        let own = context.user_id.as_deref() == Some("alice");
        Ok(ErrorLessonsOnBeforeErrorAnalysisResult {
            suggestions: Vec::new(),
            recovery_injection: if own {
                "Restore from the private package feed".to_owned()
            } else {
                String::new()
            },
            correlation_id: String::new(),
        })
    }
    async fn on_after_error_resolution(&self, _: ResolutionContext) -> Result<(), AppError> {
        Ok(())
    }
    fn discard_exposure(&self, _: String) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn carries_the_runs_user_from_the_autonomy_bundle_through_the_recovery_engine() {
    let failing = ToolResult {
        tool_call_id: "t".to_owned(),
        content: JsString::from(
            "\n### Errors\n  Assets/Irrigation/Valve.cs(3,7): CS0246 — The type or namespace name 'Sprinkler' could not be found\n",
        ),
        is_error: Some(true),
        metadata: None,
    };
    let for_user = |user: &str| {
        let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
            error_learning: Some(ErrorLearning {
                hooks: Rc::new(Lessons),
                session_id: Some(format!("chat-{user}")),
                resolve_task_run_id: None,
                user_id: Some(user.to_owned()),
            }),
            prompt: JsString::from("build the valve scheduler"),
            iteration_budget: 10.0,
            ..CreateAutonomyBundleParams::default()
        })
        .unwrap();
        bundle
            .error_recovery
            .analyze("dotnet_build", &failing)
            .unwrap()
            .and_then(|a| a.learned_solutions)
            .unwrap_or_default()
            .to_string_lossy()
    };

    assert!(!for_user("bob").contains("private package feed"));
    assert!(for_user("alice").contains("private package feed"));
}

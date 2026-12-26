//! The hooks recovery calls before it analyses an error and after it resolved one.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::learning::hooks::error_learning_hooks::{ErrorContext, ResolutionContext};
use sb_contracts::learning::types::{InstinctStatus, PatternMatch, PatternMatchInput};
use sb_contracts::traits::{ErrorLessons, ErrorLessonsOnBeforeErrorAnalysisResult};
use sb_js::JsString;

use super::admission::{RECOVERY_SAME_ERROR_MIN_SCORE, admitted_by_recovery};
use super::classify::{extract_error_code, infer_error_category};
use super::episodes::{Shown, exposure_episode, generate_error_id};
use super::render::build_recovery_injection;
use crate::host::{call, date_now};
use crate::learning::matching::pattern_matcher::{ErrorMatchOptions, PatternMatcher};
use crate::learning::pipeline::learning_pipeline::{
    GuidanceShown, LearningPipeline, LearningPipelineError,
};
use crate::learning::scoring::confidence_scorer::ConfidenceScorer;
use crate::learning::storage::learning_storage::LearningStorage;

pub(super) type Result<T> = std::result::Result<T, LearningPipelineError>;

pub(super) struct Inner {
    pub(super) pipeline: LearningPipeline,
    matcher: PatternMatcher,
    pub(super) scorer: ConfidenceScorer,
    pub(super) storage: LearningStorage,
    pub(super) enabled: Cell<bool>,
    /// Active errors and when each was tracked, oldest first.
    pub(super) active_errors: RefCell<LinkedHashMap<String, f64>>,
    /// What was shown for each active error. Guidance for an error nobody resolves is never
    /// judged.
    pub(super) shown_guidance: RefCell<LinkedHashMap<String, Shown>>,
}

/// `ErrorLearningHooks`. A clone is the same hooks.
#[derive(Clone)]
pub struct ErrorLearningHooks {
    pub(super) inner: Rc<Inner>,
}

/// What `onBeforeErrorAnalysis` gives.
#[derive(Clone, Debug)]
pub struct RecoveryOffer {
    pub suggestions: Vec<PatternMatch>,
    pub recovery_injection: JsString,
    /// The id the exposure is tracked under; a resolution passes it back.
    pub correlation_id: String,
}

impl ErrorLearningHooks {
    pub fn new(
        pipeline: LearningPipeline,
        pattern_matcher: PatternMatcher,
        confidence_scorer: ConfidenceScorer,
        storage: LearningStorage,
    ) -> Self {
        ErrorLearningHooks {
            inner: Rc::new(Inner {
                pipeline,
                matcher: pattern_matcher,
                scorer: confidence_scorer,
                storage,
                enabled: Cell::new(false),
                active_errors: RefCell::default(),
                shown_guidance: RefCell::default(),
            }),
        }
    }

    /// Enable learning hooks.
    pub fn enable(&self) {
        self.inner.enabled.set(true);
    }

    /// The errors tracked now.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn active_error_count(&self) -> usize {
        self.inner.active_errors.borrow().len()
    }

    /// Learned solutions for an error, before it is analysed.
    pub fn on_before_error_analysis(&self, context: &ErrorContext) -> Result<RecoveryOffer> {
        if !self.inner.enabled.get() {
            return Ok(RecoveryOffer {
                suggestions: Vec::new(),
                recovery_injection: JsString::default(),
                correlation_id: String::new(),
            });
        }

        let input = PatternMatchInput {
            error_code: extract_error_code(&context.error_output),
            error_message: Some(context.error_output.clone()),
            error_category: infer_error_category(&context.analysis),
            file_path: context.file_path.clone(),
            tool_name: Some(context.tool_name.clone()).filter(|t| !t.is_empty()),
            language: None,
            context: context.metadata.clone(),
            session_id: None,
        };

        let matches = self.inner.matcher.find_instincts_for_error(
            &input,
            ErrorMatchOptions {
                min_confidence: Some(RECOVERY_SAME_ERROR_MIN_SCORE),
                admit: Some(Box::new(admitted_by_recovery)),
                max_results: Some(3.0),
                // A rule that graduated is offered too.
                status_filter: Some(vec![
                    InstinctStatus::Active,
                    InstinctStatus::Proposed,
                    InstinctStatus::Evolved,
                    InstinctStatus::Permanent,
                ]),
                user_id: context.user_id.clone(),
            },
        )?;

        let recovery_injection = build_recovery_injection(&matches)?;

        let error_id = generate_error_id(context);
        self.track_error(&error_id);
        // Only guidance that actually reached the prompt counts as shown.
        if !recovery_injection.is_empty() && !matches.is_empty() {
            let shown = Shown {
                instinct_ids: matches
                    .iter()
                    .filter_map(|m| m.instinct.as_ref().map(|i| i.id.clone()))
                    .filter(|id| !id.is_empty())
                    .collect(),
                shown_at: date_now(),
            };
            {
                let mut all = self.inner.shown_guidance.borrow_mut();
                match all.get_mut(&error_id) {
                    Some(slot) => *slot = shown.clone(),
                    None => {
                        all.insert(error_id.clone(), shown.clone());
                    }
                }
            }
            // The same moment reaches the credit ledger's exposure column, under the key the
            // judgement looks for.
            self.inner.pipeline.note_guidance_shown(&GuidanceShown {
                session_id: context.session_id.clone(),
                task_run_id: None,
                instinct_ids: shown.instinct_ids,
                shown_at: Some(shown.shown_at),
                exposure_run_id: Some(exposure_episode(&error_id, context.task_run_id.as_deref())),
            });
        }

        Ok(RecoveryOffer {
            suggestions: matches,
            recovery_injection,
            correlation_id: error_id,
        })
    }

    /// Updates confidence and records the correction after an error was resolved. The future is
    /// `async`: start it.
    pub fn on_after_error_resolution(
        &self,
        resolution: ResolutionContext,
    ) -> impl Future<Output = Result<()>> + 'static {
        let hooks = self.clone();
        async move { hooks.after_resolution(resolution).await }
    }

    async fn after_resolution(self, resolution: ResolutionContext) -> Result<()> {
        if !self.inner.enabled.get() {
            return Ok(());
        }

        // The id the exposure was tracked under when the caller carries it: recomputing it
        // hashes a timestamp.
        let error_id = resolution
            .correlation_id
            .as_deref()
            .map(sb_js::trim)
            .filter(|c| !c.is_empty())
            .map_or_else(
                || generate_error_id(&resolution.error_context),
                str::to_owned,
            );

        if !self.inner.active_errors.borrow().contains_key(&error_id) {
            return call(self.learn_from_untracked_resolution(resolution)).await;
        }
        self.inner.active_errors.borrow_mut().remove(&error_id);

        let evidence = self.application_evidence(&resolution)?;
        let applied = evidence.applied.first().cloned();
        if resolution.success {
            call(self.handle_successful_resolution(
                resolution.clone(),
                applied,
                error_id.clone(),
                evidence.demonstrated,
            ))
            .await?;
        } else {
            self.handle_failed_resolution(&resolution, applied.as_deref())?;
        }

        // Every other rule this run was shown cost it an attempt.
        self.record_non_applications(&error_id, &resolution, &evidence)?;

        call(self.record_resolution_observation(resolution)).await
    }
}

#[async_trait::async_trait(?Send)]
impl ErrorLessons for ErrorLearningHooks {
    fn enable(&self) -> std::result::Result<(), AppError> {
        self.enable();
        Ok(())
    }

    /// The trait has it; its one caller in the original is never called.
    fn disable(&self) -> std::result::Result<(), AppError> {
        self.inner.enabled.set(false);
        Ok(())
    }

    fn on_before_error_analysis(
        &self,
        context: ErrorContext,
    ) -> std::result::Result<ErrorLessonsOnBeforeErrorAnalysisResult, AppError> {
        let offer = self.on_before_error_analysis(&context)?;
        Ok(ErrorLessonsOnBeforeErrorAnalysisResult {
            suggestions: offer.suggestions,
            // The contract holds text: a half pair left by the cut of an action is replaced.
            recovery_injection: offer.recovery_injection.to_string_lossy(),
            correlation_id: offer.correlation_id,
        })
    }

    async fn on_after_error_resolution(
        &self,
        resolution: ResolutionContext,
    ) -> std::result::Result<(), AppError> {
        Ok(self.on_after_error_resolution(resolution).await?)
    }

    fn discard_exposure(&self, correlation_id: String) -> std::result::Result<(), AppError> {
        self.discard_exposure(&correlation_id);
        Ok(())
    }
}

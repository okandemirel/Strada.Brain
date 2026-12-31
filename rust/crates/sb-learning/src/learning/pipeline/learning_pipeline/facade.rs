//! The pipeline itself: what it holds, how it is built, started and stopped, and its getters.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::BayesianConfig;
use sb_contracts::core::event_bus::{
    FeedbackReactionType, FeedbackSource as EventSource, LearningEvent,
};
use sb_contracts::learning::feedback::response_attribution::WarnedRule;
use sb_contracts::learning::types::{CONFIDENCE_THRESHOLDS, FeedbackSource, LearningConfig};
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::traits::{
    LearningSink, LearningSinkObserveCorrectionParams, LearningSinkRecordTrajectoryParams,
};
use sb_contracts::vault::vault_interface::DevKnowledgeNoteWriter;
use sb_js::number::number_to_string;
use sb_js::{JsError, JsString};
use sb_rt::{Bus, BusListener, Handled, Thrown, TimerHandle, set_interval, start};

use sb_config::config::strada_deps::StradaDepsStatus;

use super::feedback::{CorrectionObservation, TrajectoryRecord};
use super::miners::PendingResolution;
use super::run_credit::{Credit, SettledRun};
use crate::host::call;
use crate::learning::feedback::feedback_handler::{
    FeedbackError, FeedbackHandler, FeedbackHandlerOptions, ReactionContext, ReactionParams,
};
use crate::learning::feedback::response_attribution::ResponseAttributionLedger;
use crate::learning::intervention::intervention_engine::InterventionEngine;
use crate::learning::matching::pattern_matcher::{
    PatternMatcher, PatternMatcherOptions, embedder_from_provider,
};
use crate::learning::pipeline::embedding_queue::EmbeddingQueue;
use crate::learning::runtime_artifact_manager::RuntimeArtifactManager;
use crate::learning::scoring::confidence_scorer::{ConfidenceScorer, ConfidenceScorerConfig};
use crate::learning::seeds::framework_seeds::seed_all_framework_conventions;
use crate::learning::storage::learning_storage::{
    LearningStats, LearningStorage, LearningStorageError,
};

/// What the pipeline throws.
#[derive(Debug, thiserror::Error)]
pub enum LearningPipelineError {
    /// A `RangeError` of the constructor.
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    Storage(#[from] LearningStorageError),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    /// Thrown by a collaborator: the hooks of the feedback handler, the settlement barrier.
    #[error("{}", .0.message)]
    Collaborator(AppError),
}

impl From<FeedbackError> for LearningPipelineError {
    fn from(error: FeedbackError) -> Self {
        match error {
            FeedbackError::Storage(error) => Self::Storage(error),
            FeedbackError::Hook(error) => Self::Collaborator(error),
        }
    }
}

impl From<LearningPipelineError> for AppError {
    fn from(error: LearningPipelineError) -> Self {
        match error {
            LearningPipelineError::Config(message) => AppError {
                name: "RangeError".to_owned(),
                message,
                code: None,
                spend: None,
                class: None,
            },
            LearningPipelineError::Storage(error) => error.into(),
            LearningPipelineError::Js(error) => AppError {
                name: match error.kind {
                    sb_js::ErrorKind::SyntaxError => "SyntaxError",
                    sb_js::ErrorKind::TypeError => "TypeError",
                    sb_js::ErrorKind::RangeError => "RangeError",
                }
                .to_owned(),
                message: error.message,
                code: None,
                spend: None,
                class: None,
            },
            LearningPipelineError::Collaborator(error) => error,
        }
    }
}

pub(super) type Result<T> = std::result::Result<T, LearningPipelineError>;

/// What the settlement barrier is told beside the work.
pub struct SettlementOptions {
    /// What the work is, for the queue's overflow warning and shutdown report.
    pub label: String,
    /// What to do if the queue cannot carry the work.
    pub on_abandoned: Box<dyn FnOnce() -> std::result::Result<(), AppError>>,
}

/// Orders a terminal settlement behind a run's own tool events: it takes the work and answers
/// `Some(false)` when it will not carry it.
pub type SettlementBarrier = Rc<
    dyn Fn(
        Box<dyn FnOnce() -> std::result::Result<(), AppError>>,
        SettlementOptions,
    ) -> std::result::Result<Option<bool>, AppError>,
>;

pub(super) struct Inner {
    pub(super) storage: LearningStorage,
    pub(super) scorer: ConfidenceScorer,
    pub(super) matcher: PatternMatcher,
    pub(super) runtime_artifacts: RuntimeArtifactManager,
    pub(super) config: LearningConfig,
    pub(super) bayesian: BayesianConfig,
    /// The confidence at which an active rule is promoted to permanent and a rule is
    /// materialized as a runtime artifact.
    pub(super) auto_evolve_bar: f64,
    pub(super) event_bus: Option<Bus<LearningEvent>>,
    pub(super) feedback_handler: std::cell::OnceCell<FeedbackHandler>,
    pub(super) trust_ladder: InterventionEngine,
    pub(super) response_attributions: Rc<ResponseAttributionLedger>,
    pub(super) embedding_queue: Option<EmbeddingQueue>,
    evolution_timer: RefCell<Option<TimerHandle>>,
    periodic_timer: RefCell<Option<TimerHandle>>,
    feedback_listener: RefCell<Option<BusListener<LearningEvent>>>,
    tool_listener: RefCell<Option<BusListener<LearningEvent>>>,
    is_running: Cell<bool>,
    /// Inline-detection windows, one per session, least recently touched first.
    pub(super) recent_observations: RefCell<LinkedHashMap<String, super::miners::Window>>,
    /// `${sessionId}:${toolName}` to the failure waiting for its repair.
    pub(super) pending_resolutions: RefCell<LinkedHashMap<String, PendingResolution>>,
    pub(super) note_writer: RefCell<Option<Rc<dyn DevKnowledgeNoteWriter>>>,
    pub(super) noted_ids: RefCell<LinkedHashSet<String>>,
    pub(super) project_path: RefCell<Option<String>>,
    /// Distinct projects needed for universal promotion.
    pub(super) promotion_threshold: Cell<f64>,
    /// Credit a run holds pending until it ends.
    pub(super) run_pending_credits: RefCell<LinkedHashMap<String, LinkedHashMap<String, Credit>>>,
    /// When each run was shown each rule.
    pub(super) run_guidance_shown_at: RefCell<LinkedHashMap<String, LinkedHashMap<String, f64>>>,
    /// Run, rule, the exposures already judged (as bit patterns of their times).
    pub(super) run_non_applied: RefCell<LinkedHashMap<String, LinkedHashMap<String, HashSet<u64>>>>,
    /// The verdicts of settled runs, for events that arrive late.
    pub(super) settled_runs: RefCell<LinkedHashMap<String, SettledRun>>,
    pub(super) settlement_barrier: RefCell<Option<SettlementBarrier>>,
    #[cfg(any(test, feature = "test-hooks"))]
    pub(super) evolution_ticks: RefCell<Vec<(Option<String>, f64)>>,
}

/// `LearningPipeline`. A clone is the same pipeline.
#[derive(Clone)]
pub struct LearningPipeline {
    pub(super) inner: Rc<Inner>,
}

/// The pipeline a hook of the feedback handler belongs to, while it lives.
fn upgraded(weak: &Weak<Inner>) -> Option<LearningPipeline> {
    weak.upgrade().map(|inner| LearningPipeline { inner })
}

fn feedback_hooks(weak: Weak<Inner>) -> FeedbackHandlerOptions {
    let (reaction, signal, warning) = (weak.clone(), weak.clone(), weak);
    FeedbackHandlerOptions {
        on_reaction: Some(Rc::new(move |instinct, positive| {
            let Some(pipeline) = upgraded(&reaction) else {
                return Ok(());
            };
            Ok(pipeline.apply_reaction_evidence(&instinct, positive)?)
        })),
        on_human_signal: Some(Rc::new(
            move |instinct_id, user_id, positive, context: &ReactionContext| {
                if let Some(pipeline) = upgraded(&signal) {
                    pipeline.record_human_trust_signal(&super::TrustSignalParams {
                        instinct_id: instinct_id.to_owned(),
                        user_id: Some(user_id.to_owned()),
                        requester_user_id: context.requester_user_id.clone(),
                        run_id: context.run_id.clone(),
                        approval: positive,
                    });
                }
                Ok(())
            },
        )),
        on_warning_verdict: Some(Rc::new(
            move |rule, user_id, accepted, context: &ReactionContext| {
                if let Some(pipeline) = upgraded(&warning) {
                    pipeline.record_warning_verdict(&super::WarningVerdict {
                        instinct_id: rule.instinct_id.clone(),
                        tool_name: rule.tool_name.clone(),
                        user_id: Some(user_id.to_owned()),
                        requester_user_id: context.requester_user_id.clone(),
                        run_id: context.run_id.clone(),
                        accepted,
                    });
                }
                Ok(())
            },
        )),
    }
}

fn thrown(error: LearningPipelineError) -> Thrown {
    Thrown(error.to_string())
}

impl LearningPipeline {
    /// `new LearningPipeline(...)`. `config` is the defaults with the caller's members over them.
    pub fn new(
        storage: LearningStorage,
        config: LearningConfig,
        embedding_provider: Option<Rc<dyn IEmbeddingProvider>>,
        bayesian_config: Option<BayesianConfig>,
        event_bus: Option<Bus<LearningEvent>>,
    ) -> Result<Self> {
        // A creation gate above the initial-confidence cap rejects every instinct: refuse the
        // configuration instead of learning nothing silently.
        if config.min_confidence_for_creation > CONFIDENCE_THRESHOLDS::MAX_INITIAL {
            return Err(LearningPipelineError::Config(format!(
                "minConfidenceForCreation ({}) is above the initial confidence cap ({}), so no instinct could ever be created",
                number_to_string(config.min_confidence_for_creation),
                number_to_string(CONFIDENCE_THRESHOLDS::MAX_INITIAL),
            )));
        }
        let bayesian = bayesian_config.unwrap_or_else(default_bayesian_config);
        let scorer = ConfidenceScorer::new(ConfidenceScorerConfig::default());
        let auto_evolve_bar = super::reachable_auto_evolve_bar(&bayesian, &scorer);
        // The provider that embeds every created instinct is also what reads those vectors back.
        let matcher = PatternMatcher::new(
            storage.clone(),
            PatternMatcherOptions {
                embedder: embedding_provider.clone().map(embedder_from_provider),
                ..Default::default()
            },
        );
        let embedding_queue =
            embedding_provider.map(|provider| EmbeddingQueue::new(provider, storage.clone()));
        let inner = Rc::new(Inner {
            runtime_artifacts: RuntimeArtifactManager::new(storage.clone()),
            trust_ladder: InterventionEngine::new(storage.clone()),
            response_attributions: Rc::new(ResponseAttributionLedger::new(storage.clone(), None)),
            storage: storage.clone(),
            scorer,
            matcher,
            config,
            bayesian,
            auto_evolve_bar,
            event_bus,
            #[cfg(any(test, feature = "test-hooks"))]
            evolution_ticks: RefCell::default(),
            feedback_handler: std::cell::OnceCell::new(),
            embedding_queue,
            evolution_timer: RefCell::default(),
            periodic_timer: RefCell::default(),
            feedback_listener: RefCell::default(),
            tool_listener: RefCell::default(),
            is_running: Cell::new(false),
            recent_observations: RefCell::default(),
            pending_resolutions: RefCell::default(),
            note_writer: RefCell::default(),
            noted_ids: RefCell::default(),
            project_path: RefCell::default(),
            promotion_threshold: Cell::new(3.0),
            run_pending_credits: RefCell::default(),
            run_guidance_shown_at: RefCell::default(),
            run_non_applied: RefCell::default(),
            settled_runs: RefCell::default(),
            settlement_barrier: RefCell::default(),
        });
        // Reactions must reach the stored confidence the lifecycle, ranking and intervention
        // tier read.
        inner
            .feedback_handler
            .get_or_init(|| FeedbackHandler::new(storage, feedback_hooks(Rc::downgrade(&inner))));
        let pipeline = LearningPipeline { inner };
        pipeline.subscribe();
        Ok(pipeline)
    }

    fn subscribe(&self) {
        let Some(bus) = &self.inner.event_bus else {
            return;
        };
        let pipeline = self.clone();
        let reactions: BusListener<LearningEvent> = Rc::new(move |event| {
            let LearningEvent::FeedbackReaction(event) = event else {
                return Handled::Done(Ok(()));
            };
            let params = ReactionParams {
                instinct_ids: event.instinct_ids.clone(),
                user_id: event.user_id.clone(),
                // The event's sources are two of the handler's.
                source: match event.source {
                    EventSource::Reaction => FeedbackSource::Reaction,
                    EventSource::Button => FeedbackSource::Button,
                },
                context: ReactionContext {
                    run_id: event.run_id.clone(),
                    requester_user_id: event.requester_user_id.clone(),
                    warned_rules: event.warned_rules.as_ref().map(|rules| {
                        rules
                            .iter()
                            .map(|rule| WarnedRule {
                                instinct_id: rule.instinct_id.clone(),
                                tool_name: rule.tool_name.clone(),
                            })
                            .collect()
                    }),
                },
            };
            let Some(handler) = pipeline.inner.feedback_handler.get() else {
                return Handled::Done(Ok(()));
            };
            let handled = match event.r#type {
                FeedbackReactionType::ThumbsUp => handler.handle_thumbs_up(&params),
                FeedbackReactionType::ThumbsDown => handler.handle_thumbs_down(&params),
            };
            Handled::Done(handled.map_err(|e| thrown(e.into())))
        });
        bus.on("feedback:reaction", &reactions);
        self.inner.feedback_listener.replace(Some(reactions));

        // Registered here, in the constructor, so this listener runs before the one that queues
        // the event's processing. The queue may evict or discard the event; what the run's
        // settlement depends on is already durable by then.
        let pipeline = self.clone();
        let credits: BusListener<LearningEvent> = Rc::new(move |event| {
            if let LearningEvent::ToolResult(event) = event {
                // A credit note never takes the emitter's tool call down with it; the queued
                // `handle_tool_result` tries again.
                let _ = pipeline.note_applied_instinct_credit(event);
            }
            Handled::Done(Ok(()))
        });
        bus.on("tool:result", &credits);
        self.inner.tool_listener.replace(Some(credits));
    }

    /// Sets how a terminal settlement is ordered behind the run's own events.
    pub fn set_settlement_barrier(&self, barrier: SettlementBarrier) {
        self.inner.settlement_barrier.replace(Some(barrier));
    }

    /// Set the project path for scope-aware instinct creation.
    pub fn set_project_path(&self, path: &str) {
        self.inner.project_path.replace(Some(path.to_owned()));
    }

    /// The project path, when one that is not empty was set.
    pub(super) fn project_path(&self) -> Option<String> {
        self.inner
            .project_path
            .borrow()
            .clone()
            .filter(|p| !p.is_empty())
    }

    /// Set the promotion threshold for scope promotion.
    pub fn set_promotion_threshold(&self, threshold: f64) {
        self.inner.promotion_threshold.set(threshold);
    }

    /// Core conventions are always seeded; Modules and MCP only when `strada_deps` says the
    /// package is installed.
    pub fn start(&self, strada_deps: Option<StradaDepsStatus>) {
        if self.inner.is_running.get() || !self.inner.config.enabled {
            return;
        }
        self.inner.is_running.set(true);

        // Idempotent; a seed error is not fatal, the next boot seeds again.
        let seeding = seed_all_framework_conventions(self.inner.storage.clone(), strada_deps);
        drop(start(async move {
            let _ = call(seeding).await;
        }));

        // Detection is event-driven; drain what previous sessions left over now.
        let drain = self.run_detection_batch();
        drop(start(async move {
            let _ = call(drain).await;
        }));

        let pipeline = self.clone();
        self.inner.evolution_timer.replace(Some(set_interval(
            self.inner.config.evolution_interval_ms,
            move || pipeline.tick_evolution(),
        )));
        let pipeline = self.clone();
        self.inner.periodic_timer.replace(Some(set_interval(
            self.inner.config.detection_interval_ms,
            move || pipeline.tick_periodic_extraction(),
        )));
    }

    /// Evolution tick with error isolation: the next tick retries.
    pub fn tick_evolution(&self) {
        #[cfg(any(test, feature = "test-hooks"))]
        self.inner.evolution_ticks.borrow_mut().push((
            self.inner.project_path.borrow().clone(),
            self.inner.promotion_threshold.get(),
        ));
        let _ = self.run_evolution();
    }

    /// Periodic-extraction tick with error isolation: the next tick retries.
    fn tick_periodic_extraction(&self) {
        let extraction = self.run_periodic_extraction();
        drop(start(async move {
            let _ = call(extraction).await;
        }));
    }

    pub fn stop(&self) {
        if let Some(queue) = &self.inner.embedding_queue {
            queue.shutdown();
        }
        self.inner.is_running.set(false);
        if let Some(timer) = self.inner.evolution_timer.take() {
            timer.clear();
        }
        if let Some(timer) = self.inner.periodic_timer.take() {
            timer.clear();
        }
        if let Some(bus) = &self.inner.event_bus {
            if let Some(listener) = self.inner.feedback_listener.take() {
                bus.off("feedback:reaction", &listener);
            }
            if let Some(listener) = self.inner.tool_listener.take() {
                bus.off("tool:result", &listener);
            }
        }
    }

    pub fn get_runtime_artifact_manager(&self) -> &RuntimeArtifactManager {
        &self.inner.runtime_artifacts
    }

    /// The sent-response registry channels record into and reactions resolve through.
    pub fn get_response_attributions(&self) -> Rc<ResponseAttributionLedger> {
        self.inner.response_attributions.clone()
    }

    pub fn get_stats(&self) -> Result<LearningStats> {
        Ok(self.inner.storage.get_stats()?)
    }

    /// Whether trajectory-level instinct credit is enabled.
    pub fn is_trajectory_level_credit_enabled(&self) -> bool {
        self.inner.config.trajectory_level_credit
    }
}

/// What the pipeline's tests reach into.
#[cfg(any(test, feature = "test-hooks"))]
impl LearningPipeline {
    /// The project path and promotion threshold each evolution tick ran under.
    pub fn evolution_ticks_for_tests(&self) -> Vec<(Option<String>, f64)> {
        self.inner.evolution_ticks.borrow().clone()
    }

    /// The matcher the pipeline built.
    pub fn matcher(&self) -> &PatternMatcher {
        &self.inner.matcher
    }

    /// How many failures wait for their repair.
    pub fn pending_resolution_count(&self) -> usize {
        self.inner.pending_resolutions.borrow().len()
    }

    /// One pass of the periodic extraction, its outcome not isolated.
    pub fn periodic_extraction(&self) -> impl Future<Output = Result<()>> + 'static {
        self.run_periodic_extraction()
    }
}

/// The confidence system config used when none is provided.
fn default_bayesian_config() -> BayesianConfig {
    BayesianConfig {
        enabled: true,
        deprecated_threshold: 0.3,
        active_threshold: 0.7,
        evolution_threshold: 0.9,
        auto_evolve_threshold: 0.95,
        max_initial: 0.5,
        cooling_period_days: 7.0,
        cooling_min_observations: 10.0,
        cooling_max_failures: 3.0,
        promotion_min_observations: 25.0,
        verdict_clean_success: 0.9,
        verdict_retry_success: 0.6,
        verdict_failure: 0.2,
    }
}

#[async_trait::async_trait(?Send)]
impl LearningSink for LearningPipeline {
    async fn observe_correction(
        &self,
        params: LearningSinkObserveCorrectionParams,
    ) -> std::result::Result<(), AppError> {
        let observed = LearningPipeline::observe_correction(
            self,
            CorrectionObservation {
                session_id: params.session_id,
                tool_name: params.tool_name,
                original_input: params.original_input,
                original_output: JsString::from(params.original_output.as_str()),
                correction: JsString::from(params.correction.as_str()),
            },
        );
        // The inherent method is the async function: awaiting it here adds no tick.
        Ok(observed.await?)
    }

    fn record_trajectory(
        &self,
        params: LearningSinkRecordTrajectoryParams,
    ) -> std::result::Result<(), AppError> {
        Ok(self.record_trajectory(TrajectoryRecord {
            session_id: params.session_id,
            chat_id: params.chat_id,
            task_run_id: params.task_run_id,
            user_id: params.user_id,
            project_id: params.project_id,
            task_description: JsString::from(params.task_description.as_str()),
            steps: params.steps,
            outcome: params.outcome,
            applied_instinct_ids: params.applied_instinct_ids,
        })?)
    }
}

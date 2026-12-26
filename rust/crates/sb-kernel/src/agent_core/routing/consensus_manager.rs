//! `agent-core/routing/consensus-manager.ts`: a second provider's verification when confidence
//! is low. With one provider it is skipped.

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agent_core::routing::routing_types::{
    ConsensusResult, ConsensusStrategy, ConsensusUnanswered, OriginalOutput, TaskClassification,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_log::{Logger, Meta, NotInitialized, get_logger};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_records::learning::learning_metrics::LearningMetrics;
use sb_rt::{start, yield_now};

use super::consensus::policy::should_consult;
pub use super::consensus::policy::{ConsensusConfig, DEFAULT_CONSENSUS_CONFIG};
use super::consensus::reviewer::{Reviewer, Spent};
use super::consensus::strategy::{Review, re_execute_strategy, review_strategy, tool_calls};

/// What `import()` of a module that is already loaded takes in Node 26 (RECORD-W4-RET1).
const IMPORT_TICKS: usize = 7;

pub struct VerifyParams {
    pub original_output: OriginalOutput,
    pub original_provider: String,
    pub task: TaskClassification,
    pub confidence: f64,
    pub review_provider: Rc<dyn IAIProvider>,
    pub prompt: JsString,
}

pub struct ConsensusManager {
    config: ConsensusConfig,
    logger: &'static Logger,
    health: ProviderHealthRegistry,
}

impl ConsensusManager {
    /// `health` stands for `ProviderHealthRegistry.getInstance()`. Fails, as `getLogger` does,
    /// while there is no logger.
    pub fn new(
        config: ConsensusConfig,
        health: ProviderHealthRegistry,
    ) -> Result<Self, NotInitialized> {
        Ok(Self {
            config,
            logger: get_logger()?,
            health,
        })
    }

    /// The configured mode, which tells an owner's opt-in from the default.
    pub fn mode(&self) -> ConsensusMode {
        self.config.mode
    }

    pub fn should_consult(
        &self,
        confidence: f64,
        task: TaskClassification,
        available_provider_count: f64,
    ) -> ConsensusStrategy {
        should_consult(&self.config, confidence, task, available_provider_count)
    }

    /// Verify the output with a second provider. It never fails: a broken review path does not
    /// approve.
    pub async fn verify(self: Rc<Self>, params: VerifyParams) -> ConsensusResult {
        // At least the review provider is there.
        let consulted = self.should_consult(params.confidence, params.task, 2.0);
        // A re-execution is sent without tools, so against a tool-calling turn it would
        // disagree without comparing anything; the review judges the serialized calls.
        let strategy = if consulted == ConsensusStrategy::ReExecute
            && !tool_calls(&params.original_output).is_empty()
        {
            ConsensusStrategy::Review
        } else {
            consulted
        };
        let original_provider = params.original_provider;
        if strategy == ConsensusStrategy::Skip {
            return ConsensusResult {
                agreed: true,
                strategy,
                original_provider,
                review_provider: None,
                reasoning: Some("Consensus skipped — confidence sufficient or disabled".into()),
                usages: None,
                unanswered: None,
            };
        }

        // Every reviewer call lands here, so a failure after the first still reports it.
        let spent: Spent = Rc::new(RefCell::new(Vec::new()));
        let review = Rc::new(Review {
            original_output: params.original_output,
            original_provider: original_provider.clone(),
            review_provider: params.review_provider,
            prompt: params.prompt,
            task: params.task,
        });
        let reviewer = Reviewer {
            health: self.health.clone(),
            review_timeout_ms: self.config.review_timeout_ms,
        };
        let outcome = if strategy == ConsensusStrategy::Review {
            start(review_strategy(reviewer, review, spent.clone())).await
        } else {
            start(re_execute_strategy(reviewer, review, spent.clone())).await
        };
        match outcome {
            Ok(result) => {
                // `await import("../../learning/learning-metrics.js")`.
                for _ in 0..IMPORT_TICKS {
                    yield_now().await;
                }
                LearningMetrics::get_instance().record_consensus_result(
                    result.agreed,
                    result.strategy.as_str().into(),
                    result.reasoning.clone().unwrap_or_default(),
                );
                result
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("error", error.message.as_str());
                let _ = self
                    .logger
                    .error("Consensus verification failed", Some(meta));
                let spent = spent.borrow();
                // Fail closed. Nor is it a reviewer's objection: nobody reviewed anything.
                ConsensusResult {
                    agreed: false,
                    strategy,
                    original_provider,
                    review_provider: None,
                    reasoning: Some("Consensus failed — manual review required".into()),
                    usages: (!spent.is_empty()).then(|| spent.clone()),
                    unanswered: Some(ConsensusUnanswered {
                        error: error.message,
                    }),
                }
            }
        }
    }
}

/// The private strategy methods, which the original's tests call past `verify`.
#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks {
    use sb_contracts::AppError;

    use super::*;

    fn parts(manager: &ConsensusManager, params: VerifyParams) -> (Reviewer, Rc<Review>, Spent) {
        (
            Reviewer {
                health: manager.health.clone(),
                review_timeout_ms: manager.config.review_timeout_ms,
            },
            Rc::new(Review {
                original_output: params.original_output,
                original_provider: params.original_provider,
                review_provider: params.review_provider,
                prompt: params.prompt,
                task: params.task,
            }),
            Rc::new(RefCell::new(Vec::new())),
        )
    }

    /// `reviewStrategy(params)`.
    pub async fn review(
        manager: &ConsensusManager,
        params: VerifyParams,
    ) -> Result<ConsensusResult, AppError> {
        let (reviewer, review, spent) = parts(manager, params);
        start(review_strategy(reviewer, review, spent)).await
    }

    /// `reExecuteStrategy(params)`.
    pub async fn re_execute(
        manager: &ConsensusManager,
        params: VerifyParams,
    ) -> Result<ConsensusResult, AppError> {
        let (reviewer, review, spent) = parts(manager, params);
        start(re_execute_strategy(reviewer, review, spent)).await
    }
}

//! `agent-core/agent-core-types.ts`.

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::agents::instinct_retriever::{InsightResult, InstinctRetriever};

/// `ActionType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionType {
    Execute,
    Wait,
    Notify,
    Escalate,
    Batch,
    Defer,
    Adjust,
}

impl ActionType {
    pub const ALL: [Self; 7] = [
        Self::Execute,
        Self::Wait,
        Self::Notify,
        Self::Escalate,
        Self::Batch,
        Self::Defer,
        Self::Adjust,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Execute => "execute",
            Self::Wait => "wait",
            Self::Notify => "notify",
            Self::Escalate => "escalate",
            Self::Batch => "batch",
            Self::Defer => "defer",
            Self::Adjust => "adjust",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceBoost {
    pub source: JsString,
    pub delta: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdjustmentSpec {
    pub priority_threshold: Option<f64>,
    pub source_boost: Option<SourceBoost>,
    pub reasoning_interval_ms: Option<f64>,
}

impl AdjustmentSpec {
    /// The object the original holds: only the members it set, in the order it set them.
    pub fn to_value(&self) -> Value {
        let mut out = Object::new();
        if let Some(n) = self.priority_threshold {
            out.insert("priorityThreshold", Value::from(n));
        }
        if let Some(boost) = &self.source_boost {
            let mut inner = Object::new();
            inner.insert("source", Value::String(boost.source.clone()));
            inner.insert("delta", Value::from(boost.delta));
            out.insert("sourceBoost", Value::Object(inner));
        }
        if let Some(n) = self.reasoning_interval_ms {
            out.insert("reasoningIntervalMs", Value::from(n));
        }
        Value::Object(out)
    }
}

/// `ActionDecision`.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionDecision {
    pub action: ActionType,
    pub goal: Option<JsString>,
    pub message: Option<JsString>,
    pub question: Option<JsString>,
    pub reasoning: JsString,
    pub batch_observation_ids: Option<Vec<JsString>>,
    pub defer_minutes: Option<f64>,
    pub adjustments: Option<AdjustmentSpec>,
    /// This "wait" is not a decision: the response was empty, unparseable or the wrong shape.
    pub unparsed: bool,
}

/// `AgentCoreConfig`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentCoreConfig {
    /// Minimum observation priority to trigger LLM reasoning (0-100).
    pub min_observation_priority: f64,
    /// Minimum interval between LLM reasoning calls in ms.
    pub min_reasoning_interval_ms: f64,
    /// Skip reasoning if the budget is below this percentage.
    pub budget_floor_pct: f64,
}

/// `Partial<AgentCoreConfig>`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PartialAgentCoreConfig {
    pub min_observation_priority: Option<f64>,
    pub min_reasoning_interval_ms: Option<f64>,
    pub budget_floor_pct: Option<f64>,
}

pub const DEFAULT_AGENT_CORE_CONFIG: AgentCoreConfig = AgentCoreConfig {
    min_observation_priority: 30.0,
    min_reasoning_interval_ms: 30_000.0,
    budget_floor_pct: 10.0,
};

/// `InstinctRetrieverRef`.
pub trait InstinctRetrieverRef {
    fn get_insights_for_task(
        &self,
        task_description: JsString,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>>;

    /// `recordOutcome?()`: `None` when the retriever has none. The call does its synchronous
    /// work at once.
    fn record_outcome(
        &self,
        _instinct_id: &str,
        _success: bool,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        None
    }
}

impl InstinctRetrieverRef for InstinctRetriever {
    fn get_insights_for_task(
        &self,
        task_description: JsString,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        let found = InstinctRetriever::get_insights_for_task(self, task_description, None, None);
        Box::pin(async move { found.await.map_err(|e| AppError::new(e.to_string())) })
    }

    fn record_outcome(
        &self,
        instinct_id: &str,
        success: bool,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        let done = InstinctRetriever::record_outcome(self, instinct_id, success)
            .map_err(|e| AppError::new(e.to_string()));
        Some(Box::pin(std::future::ready(done)))
    }
}

/// What `getUsage()` answers, as far as the loop and its callers read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetRefUsage {
    pub used_usd: f64,
    pub limit_usd: Option<f64>,
    pub pct: f64,
}

/// `BudgetTrackerRef`.
pub trait BudgetTrackerRef {
    fn get_usage(&self) -> Result<BudgetRefUsage, AppError>;
}

impl BudgetTrackerRef for sb_budget::daemon::budget::budget_tracker::BudgetTracker {
    fn get_usage(&self) -> Result<BudgetRefUsage, AppError> {
        let usage = sb_budget::daemon::budget::budget_tracker::BudgetTracker::get_usage(self)?;
        Ok(BudgetRefUsage {
            used_usd: usage.used_usd,
            limit_usd: usage.limit_usd,
            pct: usage.pct,
        })
    }
}

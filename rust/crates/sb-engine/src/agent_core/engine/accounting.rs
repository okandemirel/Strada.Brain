//! `engine/accounting.ts`: execution traces, phase outcomes, served and auxiliary usage, task
//! metrics, and the failure classification the verdict gate reads.

use std::cell::RefCell;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    ProviderCallBilling, ProviderUsageLedger, ServedUsage,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionTrace, ExecutionTraceSource, PhaseOutcome, PhaseOutcomeStatus,
    PhaseOutcomeTelemetry, TaskClassification,
};
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_js::JsString;
use sb_kernel::agent_core::control::budget_scope::debit_run_budget;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_records::metrics::metrics_recorder::{MetricsRecorder, TaskEnd, TaskStart};
use sb_rt::date_now;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use sb_turn::agents::orchestrator_loop_shared as loop_shared;
use sb_turn::agents::orchestrator_phase_telemetry::{
    ExecutionTraceParams, PhaseOutcomeParams, build_execution_trace_record,
    build_phase_outcome_record,
};
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter, record_provider_usage as record_provider_usage_helper,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorAssignment;
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

use crate::agent_core::engine::engine_deps::{EngineRunContext, RoutingContextSource};
use crate::agent_core::runner::orchestrator_port::FailureVerdictContribution;

/// What `providerRouter` records.
pub trait PhaseRecorder {
    fn record_execution_trace(&self, record: ExecutionTrace) -> Result<(), AppError>;
    fn record_phase_outcome(&self, record: PhaseOutcome) -> Result<(), AppError>;
}

impl PhaseRecorder for ProviderRouter {
    fn record_execution_trace(&self, record: ExecutionTrace) -> Result<(), AppError> {
        ProviderRouter::record_execution_trace(self, record);
        Ok(())
    }

    fn record_phase_outcome(&self, record: PhaseOutcome) -> Result<(), AppError> {
        ProviderRouter::record_phase_outcome(self, record);
        Ok(())
    }
}

/// What the engine asks of `metricsRecorder`.
pub trait MetricsRecording {
    fn start_task(&self, task: TaskStart) -> Result<String, AppError>;
    fn end_task(&self, metric_id: &str, result: TaskEnd) -> Result<(), AppError>;
}

impl MetricsRecording for MetricsRecorder {
    fn start_task(&self, task: TaskStart) -> Result<String, AppError> {
        Ok(MetricsRecorder::start_task(self, task))
    }

    fn end_task(&self, metric_id: &str, result: TaskEnd) -> Result<(), AppError> {
        MetricsRecorder::end_task(self, metric_id, result);
        Ok(())
    }
}

/// `AccountingDeps`.
pub trait AccountingDeps: RoutingContextSource {
    /// The task run id in scope; an explicit id wins.
    fn resolve_task_run_id(
        &self,
        chat_id: Option<&str>,
        explicit_task_run_id: Option<&str>,
    ) -> Option<String>;
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>>;
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>>;
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>>;
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>>;
}

#[derive(Clone)]
pub struct RecordExecutionTraceParams {
    pub chat_id: Option<String>,
    pub identity_key: String,
    pub assignment: SupervisorAssignment,
    pub phase: ExecutionPhase,
    pub source: Option<ExecutionTraceSource>,
    pub task: TaskClassification,
    pub reason: Option<String>,
    pub task_run_id: Option<String>,
}

#[derive(Clone)]
pub struct RecordPhaseOutcomeParams {
    pub chat_id: Option<String>,
    pub identity_key: String,
    pub assignment: SupervisorAssignment,
    pub phase: ExecutionPhase,
    pub status: PhaseOutcomeStatus,
    pub task: TaskClassification,
    pub source: Option<ExecutionTraceSource>,
    pub reason: Option<JsString>,
    pub telemetry: Option<PhaseOutcomeTelemetry>,
    pub task_run_id: Option<String>,
    pub awaits_owner: Option<bool>,
}

/// What the end-of-turn handlers record.
impl From<loop_shared::RecordPhaseOutcomeParams> for RecordPhaseOutcomeParams {
    fn from(p: loop_shared::RecordPhaseOutcomeParams) -> Self {
        Self {
            chat_id: Some(p.chat_id),
            identity_key: p.identity_key,
            assignment: p.assignment,
            phase: p.phase,
            status: p.status,
            task: p.task,
            source: None,
            reason: p.reason,
            telemetry: p.telemetry,
            task_run_id: None,
            awaits_owner: p.awaits_owner,
        }
    }
}

/// `RecordMetricEndResult`: the fields the recorder reads.
pub type RecordMetricEndResult = TaskEnd;

/// Where a consensus reviewer's spend goes: the same path a model turn's usage takes. A sink
/// answers nothing, so a rate limiter's failure ends here.
pub fn consensus_usage_sink(
    deps: Rc<dyn AccountingDeps>,
    on_usage: Option<Rc<dyn Fn(TaskUsageEvent)>>,
) -> UsageHandler {
    Rc::new(move |usage: TaskUsageEvent| {
        let provider_usage = TokenUsage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            total_tokens: usage.input_tokens + usage.output_tokens,
            cache_creation_input_tokens: usage.cache_creation_input_tokens,
            cache_read_input_tokens: usage.cache_read_input_tokens,
            cache_read_field: None,
        };
        let _ = record_provider_usage(
            deps.as_ref(),
            &usage.provider,
            Some(&provider_usage),
            on_usage.as_deref(),
            usage.model.as_deref(),
        );
    })
}

/// One of the three entry points a served call is recorded through: it debits the Budget of the
/// run the call was made in, then records it.
pub fn record_provider_usage(
    deps: &dyn AccountingDeps,
    provider_name: &str,
    usage: Option<&TokenUsage>,
    on_usage: Option<&dyn Fn(TaskUsageEvent)>,
    model_id: Option<&str>,
) -> Result<(), AppError> {
    let ctx = deps.get_supervisor_routing_context();
    record_served_call(
        ctx.metrics.as_deref(),
        ctx.rate_limiter.as_deref(),
        provider_name,
        usage,
        on_usage,
        model_id,
        true,
    )
}

fn record_served_call(
    metrics: Option<&dyn UsageMetrics>,
    rate_limiter: Option<&dyn UsageRateLimiter>,
    provider_name: &str,
    usage: Option<&TokenUsage>,
    on_usage: Option<&dyn Fn(TaskUsageEvent)>,
    model_id: Option<&str>,
    run_pays: bool,
) -> Result<(), AppError> {
    if run_pays {
        debit_run_budget(usage, provider_name, model_id);
    }
    record_provider_usage_helper(
        metrics,
        rate_limiter,
        provider_name,
        usage,
        on_usage,
        model_id,
    )
}

/// The cost ledger (`UnifiedBudgetManager.recordCost`).
pub trait CostBook {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: CostMetadata,
    ) -> Result<(), AppError>;
}

impl CostBook for UnifiedBudgetManager {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: CostMetadata,
    ) -> Result<(), AppError> {
        UnifiedBudgetManager::record_cost(self, amount, source, &metadata)
            .map_err(|e| AppError::new(e.to_string()))
    }
}

/// What the process ledger writes to.
#[derive(Clone, Default)]
pub struct ProviderUsageLedgerDeps {
    pub metrics: Option<Rc<dyn UsageMetrics>>,
    pub rate_limiter: Option<Rc<dyn UsageRateLimiter>>,
    /// Where a call that belongs to no run is booked.
    pub budget: Option<Rc<dyn CostBook>>,
}

struct Ledger(ProviderUsageLedgerDeps);

/// The ledger every direct provider call bills through. A call that is part of a run takes the
/// run's own path; a call that belongs to no run debits no run's Budget and is booked to the
/// ledger under the source the caller named.
pub fn create_provider_usage_ledger(deps: ProviderUsageLedgerDeps) -> Rc<dyn ProviderUsageLedger> {
    Rc::new(Ledger(deps))
}

impl ProviderUsageLedger for Ledger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        // A sink answers nothing, so its failure is kept and returned.
        let failed: Rc<RefCell<Option<AppError>>> = Rc::default();
        let keep = Rc::clone(&failed);
        let run_pays = matches!(billing, ProviderCallBilling::Run(_));
        let on_usage: Option<Box<dyn Fn(TaskUsageEvent)>> = match billing {
            ProviderCallBilling::Run(run) => run.on_usage.clone().map(|on_usage| {
                Box::new(move |usage| {
                    if let Err(error) = on_usage(usage) {
                        keep.replace(Some(error));
                    }
                }) as Box<dyn Fn(TaskUsageEvent)>
            }),
            ProviderCallBilling::Ownerless(owner) => self.0.budget.clone().map(|budget| {
                let owner = owner.clone();
                Box::new(move |usage: TaskUsageEvent| {
                    let cost = estimate_cost_with_cache(
                        &CacheableTokenUsage {
                            input_tokens: usage.input_tokens,
                            output_tokens: usage.output_tokens,
                            cache_creation_input_tokens: usage.cache_creation_input_tokens,
                            cache_read_input_tokens: usage.cache_read_input_tokens,
                            model: usage.model.clone(),
                        },
                        &usage.provider,
                    );
                    if cost <= 0.0 {
                        return;
                    }
                    let metadata = CostMetadata {
                        model: Some(usage.model.unwrap_or(usage.provider)),
                        tokens_in: Some(usage.input_tokens),
                        tokens_out: Some(usage.output_tokens),
                        trigger_name: Some(owner.purpose.clone()),
                        campaign_id: owner.campaign_id.clone(),
                        ..CostMetadata::default()
                    };
                    if let Err(error) = budget.record_cost(cost, owner.ownerless, metadata) {
                        keep.replace(Some(error));
                    }
                }) as Box<dyn Fn(TaskUsageEvent)>
            }),
        };
        record_served_call(
            self.0.metrics.as_deref(),
            self.0.rate_limiter.as_deref(),
            &served.provider,
            Some(&served.usage),
            on_usage.as_deref(),
            served.model.as_deref(),
            run_pays,
        )?;
        match failed.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

pub fn record_execution_trace(
    deps: &dyn AccountingDeps,
    params: &RecordExecutionTraceParams,
) -> Result<(), AppError> {
    let Some(router) = deps.provider_router() else {
        return Ok(());
    };
    let timestamp_ms = date_now();
    let task_run_id =
        deps.resolve_task_run_id(params.chat_id.as_deref(), params.task_run_id.as_deref());
    router.record_execution_trace(build_execution_trace_record(ExecutionTraceParams {
        identity_key: &params.identity_key,
        assignment: params.assignment.telemetry(),
        phase: params.phase,
        task: params.task.clone(),
        source: params.source,
        reason: params.reason.as_deref(),
        timestamp_ms,
        chat_id: params.chat_id.as_deref(),
        task_run_id: task_run_id.as_deref(),
    }))
}

pub fn record_phase_outcome(
    deps: &dyn AccountingDeps,
    params: &RecordPhaseOutcomeParams,
) -> Result<(), AppError> {
    let Some(router) = deps.provider_router() else {
        return Ok(());
    };
    let timestamp_ms = date_now();
    let task_run_id =
        deps.resolve_task_run_id(params.chat_id.as_deref(), params.task_run_id.as_deref());
    router.record_phase_outcome(build_phase_outcome_record(PhaseOutcomeParams {
        identity_key: &params.identity_key,
        assignment: params.assignment.telemetry(),
        phase: params.phase,
        status: params.status,
        task: params.task.clone(),
        timestamp_ms,
        source: params.source,
        reason: params.reason.as_ref(),
        telemetry: params.telemetry.clone(),
        chat_id: params.chat_id.as_deref(),
        task_run_id: task_run_id.as_deref(),
        awaits_owner: params.awaits_owner,
    }))
}

pub fn record_metric_end(
    deps: &dyn AccountingDeps,
    metric_id: Option<&str>,
    result: RecordMetricEndResult,
) -> Result<(), AppError> {
    if let Some(metric_id) = metric_id.filter(|id| !id.is_empty())
        && let Some(recorder) = deps.metrics_recorder()
    {
        recorder.end_task(metric_id, result)?;
    }
    Ok(())
}

/// A reviewer or assessment call's spend. `model_id` is the model that answered: the limiter
/// prices a free model at nothing only when it is told the model.
pub fn record_auxiliary_usage(
    deps: &dyn AccountingDeps,
    provider: &str,
    usage: Option<&TokenUsage>,
    sink: Option<&dyn Fn(TaskUsageEvent)>,
    model_id: Option<&str>,
) -> Result<(), AppError> {
    let Some(usage) = usage else {
        return Ok(());
    };
    debit_run_budget(Some(usage), provider, model_id);
    if let Some(metrics) = deps.metrics() {
        metrics.record_token_usage(usage.input_tokens, usage.output_tokens, provider);
    }
    if let Some(limiter) = deps.rate_limiter() {
        limiter.record_token_usage(
            CacheableTokenUsage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_creation_input_tokens: usage.cache_creation_input_tokens,
                cache_read_input_tokens: usage.cache_read_input_tokens,
                model: model_id.map(str::to_owned),
            },
            provider,
        )?;
    }
    if let Some(sink) = sink {
        sink(TaskUsageEvent {
            provider: provider.to_owned(),
            model: model_id.map(str::to_owned),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_creation_input_tokens: usage.cache_creation_input_tokens,
            cache_read_input_tokens: usage.cache_read_input_tokens,
        });
    }
    Ok(())
}

/// Records the failed call in the tracker behind the run's health adapter. A stalled or
/// timed-out call is judged like any other failed call; a task-level abort is read by the spine
/// from the task token itself.
pub fn classify_agent_core_failure(
    provider: &str,
    run_ctx: &EngineRunContext,
) -> FailureVerdictContribution {
    use sb_kernel::agent_core::control::failure_ledger::HealthCore;
    run_ctx.health_adapter.set_provider(provider);
    run_ctx.health_adapter.record_failure();
    FailureVerdictContribution {
        task_cancel_reason: None,
    }
}

//! The services `registerDashboardPostBootStage` hands the dashboard, as the objects the
//! dashboard reads of them. In the original they are passed as they are.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, PhaseScore, RoutingDecision, RoutingPreset, TaskClassification,
};
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_contracts::agents::providers::provider_types::{
    ProviderDescriptor, ProviderExecutionCandidate,
};
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::deployment::deployment_executor::DeploymentExecutor;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::AgentManager;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::dynamic_behavioral_profiles::DynamicProfileSnapshot;
use sb_providers::agents::providers::provider_behavioral_profiles::{
    BehavioralDimension, WorkloadType,
};
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_tasks::tasks::task_manager::TaskManager;
use sb_toolset::core::tool_registry::ToolRegistry;
use sb_web::daemon::daemon_cli::DaemonConsolidation;
use sb_web::dashboard::server_types::{
    DashboardAgentBudgetTracker, DashboardAgentManager, DashboardConsolidationEngine,
    DashboardDeploymentExecutor, DashboardEmbeddingStatusProvider, DashboardOrchestratorSessions,
    DashboardProviderManager, DashboardProviderRouter, DashboardSoulLoader, DashboardTaskManager,
    DashboardToolRegistry,
};

use crate::core::bootstrap_stages::bootstrap_stages_types::BootstrapEmbeddingStatus;

fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        // A member that is `undefined` is not in the JSON.
        if !matches!(value, Value::Undefined) {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn opt<V: Into<Value>>(value: Option<V>) -> Value {
    value.map_or(Value::Undefined, Into::into)
}

fn texts(items: &[String]) -> Value {
    Value::Array(items.iter().map(|item| item.as_str().into()).collect())
}

pub struct Agents(pub Rc<AgentManager>);

impl DashboardAgentManager for Agents {
    fn get_all_agents(&self) -> Result<Vec<Value>, AppError> {
        Ok(self
            .0
            .get_all_agents()?
            .into_iter()
            .map(|agent| {
                object([
                    ("id", agent.id.as_str().into()),
                    ("key", agent.key.as_str().into()),
                    ("channelType", agent.channel_type.as_str().into()),
                    ("chatId", agent.chat_id.as_str().into()),
                    ("status", agent.status.as_str().into()),
                    ("createdAt", agent.created_at.into()),
                    ("lastActivity", agent.last_activity.into()),
                    ("budgetCapUsd", agent.budget_cap_usd.into()),
                    ("memoryEntryCount", agent.memory_entry_count.into()),
                ])
            })
            .collect())
    }

    fn get_active_count(&self) -> Result<f64, AppError> {
        Ok(self.0.get_active_count() as f64)
    }
}

pub struct AgentBudgets(pub Rc<AgentBudgetTracker>);

impl DashboardAgentBudgetTracker for AgentBudgets {
    fn get_global_usage(&self, cap: Option<f64>) -> Result<Value, AppError> {
        let usage = self.0.get_global_usage(cap)?;
        Ok(object([
            ("usedUsd", usage.used_usd.into()),
            ("limitUsd", opt(usage.limit_usd)),
            ("pct", usage.pct.into()),
        ]))
    }

    fn get_all_agent_usages(&self) -> Result<Vec<(String, f64)>, AppError> {
        Ok(self
            .0
            .get_all_agent_usages()?
            .into_iter()
            .map(|(id, used)| (id.as_str().to_owned(), used))
            .collect())
    }
}

pub struct Consolidation(pub Rc<dyn DaemonConsolidation>);

impl DashboardConsolidationEngine for Consolidation {
    fn get_stats(&self) -> Result<Value, AppError> {
        self.0.get_stats()
    }
}

pub struct Deployments(pub Rc<DeploymentExecutor>);

impl DashboardDeploymentExecutor for Deployments {
    fn get_history(&self, limit: Option<f64>) -> Result<Vec<Value>, AppError> {
        Ok(self
            .0
            .get_history(limit)?
            .iter()
            .map(|entry| entry.to_value())
            .collect())
    }

    fn get_stats(&self) -> Result<Value, AppError> {
        let stats = self.0.get_stats(None)?;
        Ok(object([
            ("totalDeployments", stats.total_deployments.into()),
            ("successful", stats.successful.into()),
            ("failed", stats.failed.into()),
            (
                "lastDeployment",
                stats
                    .last_deployment
                    .map_or(Value::Undefined, |last| last.to_value()),
            ),
            (
                "circuitBreakerState",
                stats.circuit_breaker_state.as_str().into(),
            ),
        ]))
    }
}

/// `{ getAllTools: () => toolRegistry.getToolInventory() }`.
pub struct Inventory(pub Rc<ToolRegistry>);

impl DashboardToolRegistry for Inventory {
    fn get_all_tools(&self) -> Result<Vec<Value>, AppError> {
        Ok(self
            .0
            .get_tool_inventory()
            .into_iter()
            .map(|entry| {
                let tool = entry.metadata;
                object([
                    ("name", tool.name.as_str().into()),
                    ("description", tool.description.as_str().into()),
                    ("category", tool.category.as_str().into()),
                    ("dangerous", Value::Bool(tool.dangerous)),
                    (
                        "requiresConfirmation",
                        Value::Bool(tool.requires_confirmation),
                    ),
                    ("readOnly", Value::Bool(tool.read_only)),
                    (
                        "dependencies",
                        tool.dependencies.as_deref().map_or(Value::Undefined, texts),
                    ),
                    ("controlPlaneOnly", opt(tool.control_plane_only)),
                    ("requiresBridge", opt(tool.requires_bridge)),
                    ("installed", opt(tool.installed)),
                    ("available", opt(tool.available)),
                    ("availabilityReason", opt(tool.availability_reason)),
                    ("type", entry.r#type.as_str().into()),
                ])
            })
            .collect())
    }
}

pub struct Sessions(pub Rc<Orchestrator>);

impl DashboardOrchestratorSessions for Sessions {
    fn get_sessions(&self) -> Result<Vec<(String, f64, f64)>, AppError> {
        Ok(self
            .0
            .get_sessions()
            .into_iter()
            .map(|(chat, last, count)| (chat, last, count as f64))
            .collect())
    }
}

pub struct Soul(pub Rc<SoulLoader>);

impl DashboardSoulLoader for Soul {
    fn get_content(&self) -> Result<String, AppError> {
        Ok(self.0.get_content(None))
    }

    fn get_active_profile(&self) -> Result<String, AppError> {
        Ok(self.0.get_active_profile())
    }

    fn get_profiles(&self) -> Result<Vec<String>, AppError> {
        Ok(self.0.get_profiles())
    }

    fn get_channel_overrides(&self) -> Result<Vec<(String, String)>, AppError> {
        Ok(self.0.get_channel_overrides())
    }

    fn switch_profile(&self, _name: String) -> LocalFuture<'static, Result<bool, AppError>> {
        // No route calls it, and the loader's port does not have it (W6-03).
        Box::pin(std::future::ready(Ok(false)))
    }

    fn save_profile(
        &self,
        name: String,
        content: String,
    ) -> LocalFuture<'static, Result<bool, AppError>> {
        let saved = sb_rt::start(self.0.clone().save_profile(name, content.as_str().into()));
        Box::pin(async move { saved.await.map_err(|e| AppError::new(e.to_string())) })
    }

    fn delete_profile(&self, name: String) -> LocalFuture<'static, Result<bool, AppError>> {
        let deleted = sb_rt::start(self.0.clone().delete_profile(name));
        Box::pin(async move { deleted.await.map_err(|e| AppError::new(e.to_string())) })
    }
}

/// The provider manager, each listed provider marked as configured.
pub struct Providers(pub Rc<ProviderManager>);

/// The members of one listed provider, without the models.
fn candidate(entry: &ProviderExecutionCandidate) -> Vec<(&'static str, Value)> {
    let signals = entry
        .official_signals
        .as_ref()
        .map_or(Value::Undefined, |signals| {
            Value::Array(
                signals
                    .iter()
                    .map(|signal| {
                        object([
                            ("kind", signal.kind.as_str().into()),
                            ("title", signal.title.as_str().into()),
                            ("value", signal.value.as_str().into()),
                            ("url", signal.url.as_str().into()),
                            ("sourceLabel", signal.source_label.as_str().into()),
                            ("tags", texts(&signal.tags)),
                        ])
                    })
                    .collect(),
            )
        });
    let list = |items: &Option<Vec<String>>| items.as_deref().map_or(Value::Undefined, texts);
    vec![
        ("name", entry.name.as_str().into()),
        ("label", entry.label.as_str().into()),
        ("defaultModel", entry.default_model.as_str().into()),
        ("contextWindow", opt(entry.context_window)),
        ("thinkingSupported", opt(entry.thinking_supported)),
        ("specialFeatures", list(&entry.special_features)),
        ("officialSignals", signals),
        ("officialSourceUrls", list(&entry.official_source_urls)),
        ("catalogUpdatedAt", opt(entry.catalog_updated_at)),
        ("catalogFreshnessScore", opt(entry.catalog_freshness_score)),
        ("catalogAgeMs", opt(entry.catalog_age_ms)),
        ("catalogStale", opt(entry.catalog_stale)),
        (
            "officialAlignmentScore",
            opt(entry.official_alignment_score),
        ),
        (
            "capabilityDriftReasons",
            list(&entry.capability_drift_reasons),
        ),
    ]
}

fn listed(members: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        if !matches!(value, Value::Undefined) {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn with_default_model(entry: &ProviderExecutionCandidate) -> Value {
    let mut members = candidate(entry);
    members.push(("configured", Value::Bool(true)));
    members.push((
        "models",
        Value::Array(vec![entry.default_model.as_str().into()]),
    ));
    listed(members)
}

impl DashboardProviderManager for Providers {
    fn list_available(&self) -> Result<Vec<Value>, AppError> {
        Ok(self
            .0
            .list_available()
            .iter()
            .map(with_default_model)
            .collect())
    }

    fn list_execution_candidates(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<Value>, AppError>> {
        Some(
            self.0
                .list_execution_candidates(identity_key)
                .map(|entries| entries.iter().map(with_default_model).collect()),
        )
    }

    fn list_available_with_models(
        &self,
    ) -> Option<LocalFuture<'static, Result<Vec<Value>, AppError>>> {
        let listing = self.0.list_available_with_models();
        Some(Box::pin(async move {
            Ok(listing
                .await?
                .iter()
                .map(|provider| {
                    let mut members = candidate(&provider.entry);
                    members.push(("models", texts(&provider.models)));
                    members.push(("configured", Value::Bool(true)));
                    members.push(("activeModel", provider.entry.default_model.as_str().into()));
                    listed(members)
                })
                .collect())
        }))
    }

    fn describe_available(&self) -> Option<Result<Vec<ProviderDescriptor>, AppError>> {
        Some(Ok(self.0.describe_available()))
    }

    fn get_provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Option<Result<Option<ProviderCapabilities>, AppError>> {
        Some(Ok(self.0.get_provider_capabilities(name, model)))
    }

    fn refresh_catalog(&self) -> Option<LocalFuture<'static, Result<Value, AppError>>> {
        let refreshing = self.0.refresh_model_catalog();
        Some(Box::pin(async move {
            Ok(refreshing.await?.map_or(Value::Null, |result| {
                object([
                    ("modelsUpdated", result.models_updated.into()),
                    ("source", result.source.as_str().into()),
                    ("errors", texts(&result.errors)),
                ])
            }))
        }))
    }

    fn get_model_catalog_freshness(&self, name: &str) -> Option<Result<Option<Value>, AppError>> {
        Some(Ok(self.0.get_model_catalog_freshness(name).map(|fresh| {
            object([
                ("stale", Value::Bool(fresh.stale)),
                ("fetchedAt", opt(fresh.fetched_at)),
            ])
        })))
    }

    fn get_active_info(&self, chat_id: &str) -> Result<Option<Value>, AppError> {
        let info = self.0.get_active_info(chat_id)?;
        Ok(Some(object([
            ("provider", info.provider_name.as_str().into()),
            ("providerName", info.provider_name.as_str().into()),
            ("model", info.model.as_str().into()),
            ("isDefault", Value::Bool(info.is_default)),
            ("selectionMode", info.selection_mode.as_str().into()),
            (
                "executionPolicyNote",
                info.execution_policy_note.as_str().into(),
            ),
        ])))
    }

    fn set_preference(
        &self,
        chat_id: Value,
        provider: sb_js::JsString,
        model: Value,
        selection_mode: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let mode = selection_mode
            .as_deref()
            .and_then(ProviderSelectionMode::parse);
        let set = self
            .0
            .set_preference_values(&chat_id, &provider.to_string_lossy(), &model, mode);
        Box::pin(std::future::ready(set))
    }
}

pub struct Tasks(pub Rc<TaskManager>);

impl DashboardTaskManager for Tasks {
    fn list_all_active_tasks(&self) -> Result<Vec<sb_contracts::tasks::types::Task>, AppError> {
        self.0
            .list_all_active_tasks()
            .map_err(sb_tasks::Error::into_app)
    }

    fn count_active_foreground_tasks(
        &self,
        excluded_chat_ids: Option<&[String]>,
    ) -> Result<f64, AppError> {
        self.0
            .count_active_foreground_tasks(excluded_chat_ids.unwrap_or_default())
            .map(|count| count as f64)
            .map_err(sb_tasks::Error::into_app)
    }

    fn list_recoverable_tasks(
        &self,
        limit: f64,
    ) -> Result<Vec<sb_contracts::tasks::types::Task>, AppError> {
        self.0
            .list_recoverable_tasks(Some(limit))
            .map_err(sb_tasks::Error::into_app)
    }
}

/// `{ getStatus: () => ({ ...embeddingStatus }) }`.
pub struct Embedding(pub Rc<RefCell<BootstrapEmbeddingStatus>>);

impl DashboardEmbeddingStatusProvider for Embedding {
    fn get_status(&self) -> Result<Value, AppError> {
        let status = self.0.borrow();
        Ok(object([
            ("state", status.state.as_str().into()),
            ("ragEnabled", Value::Bool(status.rag_enabled)),
            (
                "configuredProvider",
                status.configured_provider.as_str().into(),
            ),
            ("configuredModel", opt(status.configured_model.clone())),
            ("configuredDimensions", opt(status.configured_dimensions)),
            (
                "resolvedProviderName",
                opt(status.resolved_provider_name.clone()),
            ),
            ("resolutionSource", opt(status.resolution_source.clone())),
            ("activeDimensions", opt(status.active_dimensions)),
            ("verified", Value::Bool(status.verified)),
            ("usingHashFallback", Value::Bool(status.using_hash_fallback)),
            ("notice", opt(status.notice.clone())),
        ]))
    }
}

fn task(task: &TaskClassification) -> Value {
    object([
        ("type", task.r#type.as_str().into()),
        ("complexity", task.complexity.as_str().into()),
        ("criticality", task.criticality.as_str().into()),
    ])
}

fn decision(d: &RoutingDecision) -> Value {
    object([
        ("provider", d.provider.as_str().into()),
        ("model", opt(d.model.clone())),
        ("reason", d.reason.as_str().into()),
        ("task", task(&d.task)),
        ("timestamp", d.timestamp.into()),
        ("identityKey", opt(d.identity_key.clone())),
        ("shared", opt(d.shared)),
        (
            "catalogSignal",
            d.catalog_signal.map_or(Value::Undefined, |s| {
                object([
                    ("freshnessScore", s.freshness_score.into()),
                    ("alignmentScore", s.alignment_score.into()),
                    ("stale", Value::Bool(s.stale)),
                    ("updatedAt", opt(s.updated_at)),
                ])
            }),
        ),
        (
            "replaySignal",
            d.replay_signal.map_or(Value::Undefined, |s| {
                object([
                    ("phase", s.phase.as_str().into()),
                    ("score", s.score.into()),
                    ("sampleSize", s.sample_size.into()),
                    ("sameWorldMatches", s.same_world_matches.into()),
                    ("verdictSampleSize", s.verdict_sample_size.into()),
                    ("verdictScore", s.verdict_score.into()),
                    ("latestTimestamp", s.latest_timestamp.into()),
                ])
            }),
        ),
    ])
}

fn trace(t: &ExecutionTrace) -> Value {
    object([
        ("provider", t.provider.as_str().into()),
        ("model", opt(t.model.clone())),
        ("modelUnconfirmed", opt(t.model_unconfirmed)),
        ("role", t.role.as_str().into()),
        ("phase", t.phase.as_str().into()),
        ("source", t.source.as_str().into()),
        ("reason", t.reason.as_str().into()),
        ("task", task(&t.task)),
        ("timestamp", t.timestamp.into()),
        ("identityKey", opt(t.identity_key.clone())),
        ("chatId", opt(t.chat_id.clone())),
        ("taskRunId", opt(t.task_run_id.clone())),
    ])
}

fn outcome(o: &PhaseOutcome) -> Value {
    let telemetry = o.telemetry.as_ref().map_or(Value::Undefined, |t| {
        object([
            (
                "verifierDecision",
                opt(t.verifier_decision.map(|v| v.as_str())),
            ),
            ("phaseVerdict", opt(t.phase_verdict.map(|v| v.as_str()))),
            ("phaseVerdictScore", opt(t.phase_verdict_score)),
            ("retryCount", opt(t.retry_count)),
            ("rollbackDepth", opt(t.rollback_depth)),
            ("failureFingerprint", opt(t.failure_fingerprint.clone())),
            (
                "projectWorldFingerprint",
                opt(t.project_world_fingerprint.clone()),
            ),
            ("inputTokens", opt(t.input_tokens)),
            ("outputTokens", opt(t.output_tokens)),
        ])
    });
    object([
        ("provider", o.provider.as_str().into()),
        ("model", opt(o.model.clone())),
        ("modelUnconfirmed", opt(o.model_unconfirmed)),
        ("role", o.role.as_str().into()),
        ("phase", o.phase.as_str().into()),
        ("source", o.source.as_str().into()),
        ("status", o.status.as_str().into()),
        ("reason", Value::String(o.reason.clone())),
        ("task", task(&o.task)),
        ("timestamp", o.timestamp.into()),
        ("identityKey", opt(o.identity_key.clone())),
        ("chatId", opt(o.chat_id.clone())),
        ("taskRunId", opt(o.task_run_id.clone())),
        ("telemetry", telemetry),
        ("awaitsOwner", opt(o.awaits_owner)),
    ])
}

fn score(s: &PhaseScore) -> Value {
    object([
        ("provider", s.provider.as_str().into()),
        ("role", s.role.as_str().into()),
        ("phase", s.phase.as_str().into()),
        ("sampleSize", s.sample_size.into()),
        ("score", s.score.into()),
        ("approvedCount", s.approved_count.into()),
        ("continuedCount", s.continued_count.into()),
        ("replannedCount", s.replanned_count.into()),
        ("blockedCount", s.blocked_count.into()),
        ("failedCount", s.failed_count.into()),
        ("verifierSampleSize", s.verifier_sample_size.into()),
        ("verifierCleanRate", s.verifier_clean_rate.into()),
        ("verdictSampleSize", s.verdict_sample_size.into()),
        ("verdictScore", s.verdict_score.into()),
        ("rollbackRate", s.rollback_rate.into()),
        ("avgRetryCount", s.avg_retry_count.into()),
        ("avgTokenCost", s.avg_token_cost.into()),
        ("repeatedFailureCount", s.repeated_failure_count.into()),
        (
            "repeatedWorldContextCount",
            s.repeated_world_context_count.into(),
        ),
        ("latestTimestamp", s.latest_timestamp.into()),
        ("latestReason", Value::String(s.latest_reason.clone())),
        ("identityKey", opt(s.identity_key.clone())),
    ])
}

fn snapshot(s: &DynamicProfileSnapshot) -> Value {
    let dimensions = |values: &[(BehavioralDimension, f64)]| {
        let mut out = Object::new();
        for (dimension, value) in values {
            out.insert(dimension.as_str(), *value);
        }
        Value::Object(out)
    };
    object([
        ("key", s.key.as_str().into()),
        ("provider", s.provider.as_str().into()),
        ("model", opt(s.model.clone())),
        ("scores", dimensions(&s.scores)),
        ("confidence", dimensions(&s.confidence)),
        ("observationCount", s.observation_count.into()),
        ("updatedAt", s.updated_at.into()),
    ])
}

pub struct Router(pub Rc<ProviderRouter>);

impl DashboardProviderRouter for Router {
    fn get_recent_decisions(
        &self,
        n: f64,
        identity_key: Option<&str>,
    ) -> Result<Vec<Value>, AppError> {
        Ok(self
            .0
            .get_recent_decisions(n, identity_key)
            .iter()
            .map(decision)
            .collect())
    }

    fn get_recent_execution_traces(
        &self,
        n: f64,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<Value>, AppError>> {
        let traces = self.0.get_recent_execution_traces(n, identity_key);
        Some(Ok(traces.iter().map(trace).collect()))
    }

    fn get_recent_phase_outcomes(
        &self,
        n: f64,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<Value>, AppError>> {
        let outcomes = self.0.get_recent_phase_outcomes(n, identity_key);
        Some(Ok(outcomes.iter().map(outcome).collect()))
    }

    fn get_phase_scoreboard(
        &self,
        n: f64,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<Value>, AppError>> {
        let scores = self.0.get_phase_scoreboard(n, identity_key);
        Some(Ok(scores.iter().map(score).collect()))
    }

    fn has_dynamic_scores(&self) -> bool {
        true
    }

    fn get_dynamic_model_rankings(
        &self,
        workload: &str,
        live_models: Option<&HashMap<String, Vec<String>>>,
    ) -> Option<Result<Vec<Value>, AppError>> {
        let Some(workload) = WorkloadType::parse(workload) else {
            return Some(Ok(Vec::new()));
        };
        let live: Option<HashMap<String, HashSet<String>>> = live_models.map(|live| {
            live.iter()
                .map(|(name, models)| (name.clone(), models.iter().cloned().collect()))
                .collect()
        });
        let rankings = self.0.get_dynamic_model_rankings(workload, live.as_ref());
        Some(Ok(rankings
            .iter()
            .map(|r| {
                object([
                    ("provider", r.provider.as_str().into()),
                    ("model", opt(r.model.clone())),
                    ("key", r.key.as_str().into()),
                    ("score", r.score.into()),
                    ("confidence", r.confidence.into()),
                    ("drift", r.drift.into()),
                    ("observationCount", r.observation_count.into()),
                ])
            })
            .collect()))
    }

    fn get_dynamic_profile_snapshots(&self) -> Option<Result<Vec<Value>, AppError>> {
        let snapshots = self.0.get_dynamic_profile_snapshots();
        Some(Ok(snapshots.iter().map(snapshot).collect()))
    }

    fn get_preset(&self) -> Result<String, AppError> {
        Ok(self.0.get_preset().to_owned())
    }

    fn set_preset(&self, preset: &str) -> Result<(), AppError> {
        if let Some(preset) = RoutingPreset::parse(preset) {
            self.0.set_preset(preset);
        }
        Ok(())
    }
}

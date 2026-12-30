//! The stand-ins behind the other commands: router, budget, profiles, checkpoints, vaults.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, PhaseOutcome,
    PhaseOutcomeStatus, PhaseScore, RoutingDecision, RoutingPreset, TaskClassification,
    TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::learning::types::{
    RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactState, RuntimeArtifactStats,
};
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultKind, VaultQuery, VaultQueryResult, VaultStats, VaultSyncResult,
    VaultUpdate,
};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay::{CheckpointStore, ReplayStart};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::runtime_artifact_manager::RecentArtifactsOptions;
use sb_memory::memory::unified::StoreError;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousModeStore, AutonomousState, SetFuture, StateFuture, UserProfile,
};
use sb_records::checkpoint_store::Checkpoint;
use sb_tasks::tasks::command_handler::{
    CommandBudget, CommandPersonas, CommandProfiles, ProviderRouterRef, RecentArtifacts,
    Resubmitted, ResumeOrchestrator, VaultLookup,
};
use sb_tasks::tasks::heartbeat_loop_ref::{AutonomousOverride, DaemonStatus, HeartbeatLoopRef};

use super::Trace;
use super::services::{fail, raise, ready};
use super::values::{flag, get, has, items, js, num, object, optional, string, strings, text};

// ---- router ----

pub struct Router {
    trace: Trace,
    setup: Value,
    preset: RefCell<String>,
}

fn decision_of(v: &Value) -> RoutingDecision {
    let task = get(v, "task").unwrap();
    RoutingDecision {
        provider: string(v, "provider"),
        model: text(v, "model"),
        reason: string(v, "reason"),
        task: TaskClassification {
            r#type: TaskType::parse(&string(task, "type")).unwrap(),
            complexity: TaskComplexity::parse(&string(task, "complexity")).unwrap(),
            criticality: TaskCriticality::parse(&string(task, "criticality")).unwrap(),
        },
        timestamp: num(v, "timestamp").unwrap(),
        identity_key: text(v, "identityKey"),
        shared: flag(v, "shared"),
        catalog_signal: None,
        replay_signal: None,
    }
}

impl Router {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        Router {
            trace,
            setup: setup.clone(),
            preset: RefCell::new(text(setup, "preset").unwrap_or_else(|| "balanced".to_owned())),
        }
    }

    /// The methods a router may lack: recorded only where the setup has them.
    fn optional_read<T>(
        &self,
        field: &str,
        method: &str,
        n: f64,
        identity_key: &str,
        read: fn(&Value) -> T,
    ) -> Option<Vec<T>> {
        has(&self.setup, field).then(|| {
            self.trace.call(method, vec![n.into(), identity_key.into()]);
            items(&self.setup, field).iter().map(read).collect()
        })
    }
}

fn task_of_record(v: &Value) -> TaskClassification {
    let task = get(v, "task").unwrap();
    TaskClassification {
        r#type: TaskType::parse(&string(task, "type")).unwrap(),
        complexity: TaskComplexity::parse(&string(task, "complexity")).unwrap(),
        criticality: TaskCriticality::parse(&string(task, "criticality")).unwrap(),
    }
}

fn execution_of(v: &Value) -> ExecutionTrace {
    ExecutionTrace {
        provider: string(v, "provider"),
        model: text(v, "model"),
        model_unconfirmed: None,
        role: ExecutionRole::parse(&string(v, "role")).unwrap(),
        phase: ExecutionPhase::parse(&string(v, "phase")).unwrap(),
        source: ExecutionTraceSource::parse(&string(v, "source")).unwrap(),
        reason: string(v, "reason"),
        task: task_of_record(v),
        timestamp: num(v, "timestamp").unwrap(),
        identity_key: None,
        chat_id: None,
        task_run_id: None,
    }
}

fn outcome_of(v: &Value) -> PhaseOutcome {
    PhaseOutcome {
        provider: string(v, "provider"),
        model: text(v, "model"),
        model_unconfirmed: None,
        role: ExecutionRole::parse(&string(v, "role")).unwrap(),
        phase: ExecutionPhase::parse(&string(v, "phase")).unwrap(),
        source: ExecutionTraceSource::parse(&string(v, "source")).unwrap(),
        status: PhaseOutcomeStatus::parse(&string(v, "status")).unwrap(),
        reason: js(v, "reason").unwrap(),
        task: task_of_record(v),
        timestamp: num(v, "timestamp").unwrap(),
        identity_key: None,
        chat_id: None,
        task_run_id: None,
        telemetry: None,
        awaits_owner: None,
    }
}

fn score_of(v: &Value) -> PhaseScore {
    let n = |key: &str| num(v, key).unwrap_or(0.0);
    PhaseScore {
        provider: string(v, "provider"),
        role: ExecutionRole::parse(&string(v, "role")).unwrap(),
        phase: ExecutionPhase::parse(&string(v, "phase")).unwrap(),
        sample_size: n("sampleSize"),
        score: n("score"),
        approved_count: n("approvedCount"),
        continued_count: n("continuedCount"),
        replanned_count: n("replannedCount"),
        blocked_count: n("blockedCount"),
        failed_count: n("failedCount"),
        verifier_sample_size: n("verifierSampleSize"),
        verifier_clean_rate: n("verifierCleanRate"),
        verdict_sample_size: n("verdictSampleSize"),
        verdict_score: n("verdictScore"),
        rollback_rate: n("rollbackRate"),
        avg_retry_count: n("avgRetryCount"),
        avg_token_cost: n("avgTokenCost"),
        repeated_failure_count: n("repeatedFailureCount"),
        repeated_world_context_count: n("repeatedWorldContextCount"),
        latest_timestamp: n("latestTimestamp"),
        latest_reason: js(v, "latestReason").unwrap_or_default(),
        identity_key: None,
    }
}

impl ProviderRouterRef for Router {
    fn preset(&self) -> Result<String, AppError> {
        self.trace.call("router.getPreset", Vec::new());
        fail(&self.setup, "getPreset")?;
        Ok(self.preset.borrow().clone())
    }

    fn set_preset(&self, preset: RoutingPreset) -> Result<(), AppError> {
        self.trace
            .call("router.setPreset", vec![preset.as_str().into()]);
        fail(&self.setup, "setPreset")?;
        *self.preset.borrow_mut() = preset.as_str().to_owned();
        Ok(())
    }

    fn recent_decisions(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Vec<RoutingDecision>, AppError> {
        self.trace.call(
            "router.getRecentDecisions",
            vec![n.into(), identity_key.into()],
        );
        fail(&self.setup, "getRecentDecisions")?;
        Ok(items(&self.setup, "decisions")
            .iter()
            .map(decision_of)
            .collect())
    }

    fn recent_execution_traces(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<ExecutionTrace>>, AppError> {
        Ok(self.optional_read(
            "traces",
            "router.getRecentExecutionTraces",
            n,
            identity_key,
            execution_of,
        ))
    }

    fn recent_phase_outcomes(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<PhaseOutcome>>, AppError> {
        Ok(self.optional_read(
            "outcomes",
            "router.getRecentPhaseOutcomes",
            n,
            identity_key,
            outcome_of,
        ))
    }

    fn phase_scoreboard(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<PhaseScore>>, AppError> {
        Ok(self.optional_read(
            "scores",
            "router.getPhaseScoreboard",
            n,
            identity_key,
            score_of,
        ))
    }
}

// ---- budget, profiles, personas, artifacts ----

pub struct Budget {
    pub trace: Trace,
    pub setup: Value,
}

impl CommandBudget for Budget {
    fn set_interactive_token_budget(&self, tokens: f64) -> Result<(), AppError> {
        self.trace.call(
            "budget.updateConfig",
            vec![object(vec![(
                "interactiveTokenBudget",
                Some(tokens.into()),
            )])],
        );
        raise(&self.setup, "throws")
    }
}

pub struct Profiles {
    trace: Trace,
    setup: Value,
    stored: RefCell<Vec<(String, bool, Option<f64>)>>,
}

impl Profiles {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        Profiles {
            trace,
            setup: setup.clone(),
            stored: RefCell::new(Vec::new()),
        }
    }
}

fn store_error(error: AppError) -> StoreError {
    StoreError::Random(error.message)
}

impl AutonomousModeStore for Profiles {
    fn get_profile(&self, _chat_id: &str) -> Option<Result<Option<UserProfile>, StoreError>> {
        Some(Ok(None))
    }

    fn set_autonomous_mode(
        &self,
        chat_id: &str,
        enabled: bool,
        expires_at: Option<f64>,
    ) -> SetFuture {
        self.trace.call(
            "profiles.setAutonomousMode",
            vec![chat_id.into(), enabled.into(), optional(expires_at)],
        );
        let outcome = fail(&self.setup, "setAutonomousMode").map_err(store_error);
        if outcome.is_ok() {
            let mut stored = self.stored.borrow_mut();
            stored.retain(|row| row.0 != chat_id);
            stored.push((chat_id.to_owned(), enabled, expires_at));
        }
        ready(outcome)
    }

    fn is_autonomous_mode(&self, chat_id: &str) -> StateFuture {
        self.trace
            .call("profiles.isAutonomousMode", vec![chat_id.into()]);
        let now = sb_rt::date_now();
        let kept = self
            .stored
            .borrow()
            .iter()
            .find(|row| row.0 == chat_id)
            .map(|row| (row.1, row.2));
        let (enabled, expires_at) = kept.unwrap_or_else(|| {
            let row = get(&self.setup, "stored").and_then(|s| get(s, chat_id));
            let enabled = row.and_then(|r| flag(r, "enabled")).unwrap_or(false);
            let expires_at = row.and_then(|r| {
                num(r, "in")
                    .map(|i| now + i)
                    .or_else(|| num(r, "expiresAt"))
            });
            (enabled, expires_at)
        });
        let expires_at = expires_at.filter(|_| enabled);
        ready(Ok(AutonomousState {
            enabled,
            expires_at,
            remaining_ms: expires_at.map(|at| (at - now).max(0.0)),
        }))
    }
}

impl CommandProfiles for Profiles {
    fn set_active_persona(&self, identity_key: &str, persona: &str) -> Result<(), AppError> {
        self.trace.call(
            "profiles.setActivePersona",
            vec![identity_key.into(), persona.into()],
        );
        fail(&self.setup, "setActivePersona")
    }
}

pub struct Soul {
    trace: Trace,
    setup: Value,
    profiles: RefCell<Vec<String>>,
    active: RefCell<String>,
}

impl Soul {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        Soul {
            trace,
            setup: setup.clone(),
            profiles: RefCell::new(strings(setup, "profiles")),
            active: RefCell::new(string(setup, "active")),
        }
    }
}

impl CommandPersonas for Soul {
    fn active_profile(&self) -> Result<String, AppError> {
        self.trace.call("soul.getActiveProfile", Vec::new());
        Ok(self.active.borrow().clone())
    }

    fn profiles(&self) -> Result<Vec<String>, AppError> {
        self.trace.call("soul.getProfiles", Vec::new());
        fail(&self.setup, "getProfiles")?;
        Ok(self.profiles.borrow().clone())
    }

    fn is_custom_profile(&self, name: &str) -> Result<bool, AppError> {
        self.trace.call("soul.isCustomProfile", vec![name.into()]);
        Ok(strings(&self.setup, "custom").iter().any(|c| c == name))
    }

    fn delete_profile(
        self: Rc<Self>,
        name: String,
    ) -> LocalFuture<'static, Result<bool, AppError>> {
        self.trace
            .call("soul.deleteProfile", vec![name.as_str().into()]);
        let outcome = fail(&self.setup, "deleteProfile").map(|()| {
            let deleted = flag(&self.setup, "delete").unwrap_or(false);
            if deleted {
                self.profiles.borrow_mut().retain(|p| *p != name);
                if *self.active.borrow() == name {
                    *self.active.borrow_mut() = "default".to_owned();
                }
            }
            deleted
        });
        ready(outcome)
    }
}

pub struct Artifacts {
    pub trace: Trace,
    pub setup: Value,
}

impl RecentArtifacts for Artifacts {
    fn recent_artifacts_for_identity(
        &self,
        identity_key: &str,
        options: &RecentArtifactsOptions,
    ) -> Result<Vec<RuntimeArtifact>, AppError> {
        let states: Vec<Value> = options
            .states
            .iter()
            .flatten()
            .map(|s| s.as_str().into())
            .collect();
        self.trace.call(
            "artifacts.getRecentArtifactsForIdentity",
            vec![
                identity_key.into(),
                object(vec![
                    ("states", Some(states.into())),
                    ("limit", options.limit.map(Value::from)),
                ]),
            ],
        );
        Ok(self
            .setup
            .as_array()
            .unwrap()
            .iter()
            .map(artifact_of)
            .collect())
    }
}

fn artifact_of(v: &Value) -> RuntimeArtifact {
    let stats = get(v, "stats").unwrap();
    let count = |key: &str| num(stats, key).unwrap();
    let updated_at = num(v, "updatedAt").unwrap();
    RuntimeArtifact {
        id: string(v, "id"),
        kind: RuntimeArtifactKind::from(string(v, "kind").as_str()),
        state: RuntimeArtifactState::from(string(v, "state").as_str()),
        name: js(v, "name").unwrap(),
        description: js(v, "description").unwrap(),
        guidance: JsString::default(),
        task_types: Vec::new(),
        task_patterns: Vec::new(),
        project_world_fingerprint: text(v, "projectWorldFingerprint"),
        required_tool_names: Vec::new(),
        required_capabilities: Vec::new(),
        source_instinct_ids: Vec::new(),
        source_trajectory_ids: Vec::new(),
        stats: RuntimeArtifactStats {
            shadow_sample_count: count("shadowSampleCount"),
            exposure_count: None,
            exposed_clean_count: None,
            active_use_count: count("activeUseCount"),
            clean_count: count("cleanCount"),
            retry_count: count("retryCount"),
            failure_count: count("failureCount"),
            blocker_count: count("blockerCount"),
            harmful_count: count("harmfulCount"),
            last_verdict: None,
            last_evaluated_at: None,
            last_failure_fingerprint: None,
            recent_evaluations: Vec::new(),
            regression_fingerprints: Object::new(),
            read_from: Object::new(),
        },
        shadow_activated_at: None,
        promoted_at: None,
        rejected_at: None,
        retired_at: None,
        last_state_reason: js(v, "lastStateReason"),
        owner_scope: None,
        owner_user_id: None,
        source_evidence_at_close: None,
        created_at: updated_at,
        updated_at,
    }
}

// ---- heartbeat ----

pub struct Heartbeat {
    trace: Trace,
    setup: Value,
    running: Cell<bool>,
}

impl Heartbeat {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        Heartbeat {
            trace,
            setup: setup.clone(),
            running: Cell::new(flag(setup, "running").unwrap_or(false)),
        }
    }
}

struct Policy(Trace);

impl AutonomousOverride for Policy {
    fn set_autonomous_override(&self, enabled: bool, expires_at: Option<f64>) {
        self.0.call(
            "policy.setAutonomousOverride",
            vec![enabled.into(), optional(expires_at)],
        );
    }
}

impl HeartbeatLoopRef for Heartbeat {
    fn start(&self) -> Result<(), AppError> {
        self.trace.call("heartbeat.start", Vec::new());
        fail(&self.setup, "start")?;
        self.running.set(true);
        Ok(())
    }

    fn stop(&self) -> Result<(), AppError> {
        self.trace.call("heartbeat.stop", Vec::new());
        fail(&self.setup, "stop")?;
        self.running.set(false);
        Ok(())
    }

    fn is_running(&self) -> bool {
        self.trace.call("heartbeat.isRunning", Vec::new());
        self.running.get()
    }

    fn get_daemon_status(&self) -> Result<DaemonStatus, AppError> {
        self.trace.call("heartbeat.getDaemonStatus", Vec::new());
        fail(&self.setup, "getDaemonStatus")?;
        Ok(DaemonStatus {
            running: self.running.get(),
            interval_ms: num(&self.setup, "intervalMs").unwrap_or(0.0),
            trigger_count: num(&self.setup, "triggerCount").unwrap_or(0.0),
            last_tick: None,
        })
    }

    fn get_security_policy(&self) -> Option<Rc<dyn AutonomousOverride>> {
        has(&self.setup, "policy")
            .then(|| Rc::new(Policy(self.trace.clone())) as Rc<dyn AutonomousOverride>)
    }
}

// ---- checkpoints and orchestrator ----

pub struct Checkpoints {
    trace: Trace,
    setup: Value,
    rows: RefCell<Vec<Value>>,
}

impl Checkpoints {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        Checkpoints {
            trace,
            setup: setup.clone(),
            rows: RefCell::new(items(setup, "rows").to_vec()),
        }
    }
}

impl CheckpointStore for Checkpoints {
    fn load_latest(
        &self,
        chat_id: &JsString,
        user_id: Option<&JsString>,
    ) -> LocalFuture<'static, Result<Option<Checkpoint>, AppError>> {
        self.trace.call(
            "cp.loadLatest",
            vec![chat_id.clone().into(), optional(user_id.cloned())],
        );
        let outcome = raise(&self.setup, "throws").map(|()| {
            self.rows
                .borrow()
                .iter()
                .find(|row| {
                    js(row, "chatId").as_ref() == Some(chat_id)
                        && (js(row, "userId").is_none()
                            || user_id.is_none()
                            || js(row, "userId").as_ref() == user_id)
                })
                .map(|row| Checkpoint::from_object(row.as_object().unwrap().clone()))
        });
        ready(outcome)
    }

    fn clear(&self, task_id: &JsString) -> LocalFuture<'static, Result<(), AppError>> {
        self.trace.call("cp.clear", vec![task_id.clone().into()]);
        if let Err(error) = raise(&self.setup, "clearThrows") {
            return ready(Err(error));
        }
        let mut rows = self.rows.borrow_mut();
        if let Some(at) = rows
            .iter()
            .position(|row| js(row, "taskId").as_ref() == Some(task_id))
        {
            rows.remove(at);
        }
        ready(Ok(()))
    }

    fn clear_run(&self, _task_id: &str) -> LocalFuture<'static, Result<(), AppError>> {
        ready(Ok(()))
    }
}

pub struct Resume {
    trace: Trace,
    setup: Value,
    calls: Cell<usize>,
}

impl Resume {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        Resume {
            trace,
            setup: setup.clone(),
            calls: Cell::new(0),
        }
    }
}

impl ResumeOrchestrator for Resume {
    fn continue_from_checkpoint(
        self: Rc<Self>,
        chat_id: String,
        task_id: String,
        user_id: Option<String>,
    ) -> LocalFuture<'static, Result<ReplayStart, AppError>> {
        self.trace.call(
            "orchestrator.continueFromCheckpoint",
            vec![
                chat_id.into(),
                object(vec![
                    ("taskId", Some(task_id.into())),
                    ("userId", user_id.map(Value::from)),
                ]),
            ],
        );
        let answer = match get(&self.setup, "continue") {
            None => object(vec![("status", Some("resumed".into()))]),
            Some(given) => match given.as_array() {
                Some(list) => list[self.calls.get().min(list.len() - 1)].clone(),
                None => given.clone(),
            },
        };
        self.calls.set(self.calls.get() + 1);
        let outcome = raise(&answer, "throws").map(|()| {
            let reason = text(&answer, "reason");
            match string(&answer, "status").as_str() {
                "resumed" => {
                    let carried = match text(&answer, "carriedThrows") {
                        Some(message) => Err(AppError::new(message)),
                        None => Ok(flag(&answer, "carried").unwrap_or(false)),
                    };
                    ReplayStart::Resumed {
                        carried: sb_rt::start(std::future::ready(carried)),
                    }
                }
                "not_found" => ReplayStart::NotFound { reason },
                _ => ReplayStart::Error { reason },
            }
        });
        ready(outcome)
    }

    fn resubmit_blocked_task(
        self: Rc<Self>,
        task_id: String,
        user_id: Option<String>,
    ) -> LocalFuture<'static, Result<Resubmitted, AppError>> {
        self.trace.call(
            "orchestrator.resubmitBlockedTask",
            vec![
                task_id.into(),
                object(vec![("userId", user_id.map(Value::from))]),
            ],
        );
        let answer = get(&self.setup, "resubmit").cloned();
        let outcome = answer
            .as_ref()
            .map_or(Ok(()), |a| raise(a, "throws"))
            .map(|()| Resubmitted {
                submitted: answer
                    .as_ref()
                    .is_none_or(|a| string(a, "status") == "submitted"),
                reason: answer.as_ref().and_then(|a| text(a, "reason")),
            });
        ready(outcome)
    }
}

// ---- vaults ----

struct Vault {
    trace: Trace,
    setup: Value,
}

impl Vault {
    fn note(&self, method: &str, throws: &str) -> Result<(), AppError> {
        self.trace
            .call(method, vec![string(&self.setup, "id").into()]);
        raise(&self.setup, throws)
    }
}

#[async_trait::async_trait(?Send)]
impl IVault for Vault {
    fn id(&self) -> String {
        string(&self.setup, "id")
    }

    fn kind(&self) -> VaultKind {
        VaultKind::UnityProject
    }

    fn root_path(&self) -> String {
        String::new()
    }

    async fn init(&self) -> Result<(), AppError> {
        self.note("vault.init", "initThrows")
    }

    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        self.note("vault.sync", "syncThrows")?;
        let given = get(&self.setup, "sync");
        let of = |key: &str, or: f64| given.and_then(|g| num(g, key)).unwrap_or(or);
        Ok(VaultSyncResult {
            changed: of("changed", 1.0),
            failed: of("failed", 0.0),
            duration_ms: of("durationMs", 5.0),
            canvas: None,
        })
    }

    async fn query(&self, _q: VaultQuery) -> Result<VaultQueryResult, AppError> {
        Err(AppError::new("not used"))
    }

    async fn stats(&self) -> Result<VaultStats, AppError> {
        self.note("vault.stats", "statsThrows")?;
        let given = get(&self.setup, "stats");
        let of = |key: &str, or: f64| given.and_then(|g| num(g, key)).unwrap_or(or);
        Ok(VaultStats {
            file_count: of("fileCount", 1.0),
            symbol_count: 0.0,
            chunk_count: of("chunkCount", 2.0),
            last_indexed_at: None,
            db_bytes: of("dbBytes", 3.0),
        })
    }

    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(Vec::new())
    }

    async fn read_file(&self, _path: &str) -> Result<String, AppError> {
        Err(AppError::new("not used"))
    }

    fn on_update(&self, _listener: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }

    fn start_watch(
        &self,
        _debounce_ms: Option<f64>,
    ) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        if flag(&self.setup, "watch") == Some(false) {
            return None;
        }
        Some(ready_borrowed(self.note("vault.startWatch", "watchThrows")))
    }
}

fn ready_borrowed<'a, T: 'a>(value: T) -> LocalFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

pub struct Vaults {
    trace: Trace,
    setup: Value,
    list: RefCell<Vec<Rc<Vault>>>,
}

impl Vaults {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        let list = items(setup, "list")
            .iter()
            .map(|v| {
                Rc::new(Vault {
                    trace: trace.clone(),
                    setup: v.clone(),
                })
            })
            .collect();
        Vaults {
            trace,
            setup: setup.clone(),
            list: RefCell::new(list),
        }
    }
}

impl VaultLookup for Vaults {
    fn get(&self, id: &str) -> Result<Option<Rc<dyn IVault>>, AppError> {
        self.trace.call("vaults.get", vec![id.into()]);
        let found = self.list.borrow().iter().find(|v| v.id() == id).cloned();
        Ok(found.map(|v| v as Rc<dyn IVault>))
    }

    fn list(&self) -> Result<Vec<Rc<dyn IVault>>, AppError> {
        self.trace.call("vaults.list", Vec::new());
        Ok(self
            .list
            .borrow()
            .iter()
            .map(|v| v.clone() as Rc<dyn IVault>)
            .collect())
    }

    fn create_and_register(
        self: Rc<Self>,
        root_path: String,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        self.trace
            .call("vaults.createAndRegister", vec![root_path.into()]);
        let outcome = raise(&self.setup, "createThrows").map(|()| {
            let setup = get(&self.setup, "created")
                .cloned()
                .unwrap_or_else(|| object(vec![("id", Some("vault_new".into()))]));
            let vault = Rc::new(Vault {
                trace: self.trace.clone(),
                setup,
            });
            self.list.borrow_mut().push(vault.clone());
            vault as Rc<dyn IVault>
        });
        ready(outcome)
    }

    fn track_init(&self, vault: &Rc<dyn IVault>, init: sb_rt::Task<Result<(), AppError>>) {
        self.trace.call("vaults.trackInit", vec![vault.id().into()]);
        drop(init);
    }
}

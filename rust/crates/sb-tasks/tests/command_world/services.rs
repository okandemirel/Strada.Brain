//! Stand-ins for the services of the command handler. Each records the calls made on it, under the
//! names the recording of the original gives them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    RoutingDecision, RoutingPreset, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_health::ProviderHealthStatus;
use sb_contracts::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_contracts::agents::providers::provider_source_registry::{
    ProviderOfficialSignal, ProviderOfficialSnapshot, ProviderSignalKind,
};
use sb_contracts::agents::providers::provider_types::{
    ProviderActiveInfo, ProviderDescriptor, ProviderExecutionCandidate,
};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::learning::types::{
    RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactState, RuntimeArtifactStats,
};
use sb_contracts::tasks::types::{ProgressEntry, Task, TaskCancelReason, TaskStatus};
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultKind, VaultQuery, VaultQueryResult, VaultStats, VaultSyncResult,
    VaultUpdate,
};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay::{CheckpointStore, ReplayHolds, ReplayStart, ReplayTasks};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::runtime_artifact_manager::RecentArtifactsOptions;
use sb_memory::memory::unified::StoreError;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousModeStore, AutonomousState, SetFuture, StateFuture, UserProfile,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, AvailableProvider};
use sb_providers::agents::providers::selection::routing_info::SeatModels;
use sb_records::checkpoint_store::Checkpoint;
use sb_tasks::tasks::command_handler::{
    CommandBudget, CommandPersonas, CommandProfiles, CommandProviders, CommandTasks,
    ProviderRouterRef, RecentArtifacts, Resubmitted, ResumeOrchestrator, VaultLookup,
};
use sb_tasks::tasks::heartbeat_loop_ref::{AutonomousOverride, DaemonStatus, HeartbeatLoopRef};

use super::Trace;
use super::values::{flag, get, has, items, js, num, object, optional, string, strings, text};

/// `throws.<key>` of a service's setup, as the error its call raises.
fn fail(setup: &Value, key: &str) -> Result<(), AppError> {
    match get(setup, "throws").and_then(|t| text(t, key)) {
        Some(message) => Err(AppError::new(message)),
        None => Ok(()),
    }
}

fn raise(setup: &Value, key: &str) -> Result<(), AppError> {
    match text(setup, key) {
        Some(message) => Err(AppError::new(message)),
        None => Ok(()),
    }
}

fn ready<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

// ---- tasks ----

pub struct Tasks {
    trace: Trace,
    setup: Value,
    rows: RefCell<Vec<Object>>,
    holds: ReplayHolds,
    submitted: Cell<usize>,
}

fn row_value(row: &Object) -> Value {
    Value::Object(row.clone())
}

fn task_of(row: &Object) -> Task {
    let v = row_value(row);
    let owned = |key: &str| text(&v, key);
    Task {
        id: string(&v, "id"),
        chat_id: string(&v, "chatId"),
        channel_type: string(&v, "channelType"),
        conversation_id: None,
        monitor_scope: None,
        user_id: owned("userId"),
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: js(&v, "title").unwrap_or_default(),
        status: TaskStatus::parse(&string(&v, "status")).unwrap(),
        prompt: js(&v, "prompt").unwrap_or_default(),
        result: js(&v, "result"),
        verification: None,
        error: js(&v, "error"),
        progress: items(&v, "progress")
            .iter()
            .map(|p| ProgressEntry {
                timestamp: num(p, "timestamp").unwrap(),
                message: js(p, "message").unwrap(),
            })
            .collect(),
        created_at: num(&v, "createdAt").unwrap(),
        updated_at: num(&v, "updatedAt").unwrap(),
        cancel_reason: owned("cancelReason").map(|r| TaskCancelReason::parse(&r).unwrap()),
        completed_at: num(&v, "completedAt"),
        parent_id: None,
        origin: owned("origin").map(|o| TaskOrigin::parse(&o).unwrap()),
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

impl Tasks {
    pub fn new(trace: Trace, world: &Value, start: f64) -> Self {
        let rows = items(world, "tasks")
            .iter()
            .map(|given| {
                let id = string(given, "id");
                let created =
                    num(given, "at").unwrap_or_else(|| start - num(given, "ago").unwrap_or(0.0));
                let mut row = Object::new();
                row.insert("chatId", "c1");
                row.insert("channelType", "web");
                row.insert("title", format!("title of {id}"));
                row.insert("status", "executing");
                row.insert("prompt", format!("prompt of {id}"));
                for (key, value) in given.as_object().unwrap().iter() {
                    row.insert(key.clone(), value.clone());
                }
                row.insert("createdAt", created);
                row.insert("updatedAt", num(given, "updatedAt").unwrap_or(created));
                let progress: Vec<Value> = items(given, "progress")
                    .iter()
                    .map(|p| {
                        object(vec![
                            (
                                "timestamp",
                                Some(num(p, "timestamp").unwrap_or(created).into()),
                            ),
                            ("message", js(p, "message").map(Value::from)),
                        ])
                    })
                    .collect();
                row.insert("progress", progress);
                row
            })
            .collect();
        Tasks {
            trace,
            setup: get(world, "tm")
                .cloned()
                .unwrap_or(Value::Object(Object::new())),
            rows: RefCell::new(rows),
            holds: ReplayHolds::default(),
            submitted: Cell::new(0),
        }
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.rows
            .borrow()
            .iter()
            .position(|row| string(&row_value(row), "id") == id)
    }

    fn find(&self, id: &str) -> Option<Task> {
        self.position(id).map(|at| task_of(&self.rows.borrow()[at]))
    }

    fn mapped(&self, table: &str, id: &str) -> Option<String> {
        get(&self.setup, table).and_then(|t| text(t, id))
    }
}

impl ReplayTasks for Tasks {
    fn replay_holds(&self) -> &ReplayHolds {
        &self.holds
    }

    fn get_status(&self, task_id: &str) -> Option<Task> {
        self.trace.call("tm.getStatus", vec![task_id.into()]);
        self.find(task_id)
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Option<String> {
        self.trace
            .call("tm.findLineageRootId", vec![task_id.into()]);
        self.mapped("roots", task_id)
    }

    fn find_latest_lineage_task(&self, root_id: &str) -> Option<Task> {
        self.trace
            .call("tm.findLatestLineageTask", vec![root_id.into()]);
        let id = self
            .mapped("latest", root_id)
            .unwrap_or_else(|| root_id.to_owned());
        self.find(&id)
    }

    fn set_aside_blocked(&self, task_id: &str) -> Result<(), AppError> {
        self.trace.call("tm.setAsideBlocked", vec![task_id.into()]);
        Ok(())
    }
}

impl CommandTasks for Tasks {
    fn task_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(ReplayTasks::get_status(self, task_id))
    }

    fn list_tasks(&self, chat_id: &str, limit: Option<f64>) -> Result<Vec<Task>, AppError> {
        self.trace
            .call("tm.listTasks", vec![chat_id.into(), optional(limit)]);
        fail(&self.setup, "listTasks")?;
        Ok(self
            .rows
            .borrow()
            .iter()
            .filter(|row| string(&row_value(row), "chatId") == chat_id)
            .map(task_of)
            .collect())
    }

    fn submit(
        &self,
        chat_id: &str,
        channel_type: &str,
        prompt: &JsString,
        user_id: &str,
    ) -> Result<Task, AppError> {
        self.trace.call(
            "tm.submit",
            vec![
                chat_id.into(),
                channel_type.into(),
                prompt.clone().into(),
                object(vec![("userId", Some(user_id.into()))]),
            ],
        );
        fail(&self.setup, "submit")?;
        let count = self.submitted.get();
        self.submitted.set(count + 1);
        let now = sb_rt::date_now();
        let mut row = Object::new();
        row.insert("id", format!("task_new_{count}"));
        row.insert("chatId", chat_id);
        row.insert("channelType", channel_type);
        row.insert("title", prompt.slice(0, Some(40)));
        row.insert("status", "pending");
        row.insert("prompt", prompt.clone());
        row.insert("userId", user_id);
        row.insert("createdAt", now);
        row.insert("updatedAt", now);
        row.insert("progress", Vec::<Value>::new());
        let task = task_of(&row);
        self.rows.borrow_mut().push(row);
        Ok(task)
    }

    fn cancel(&self, task_id: &str, reason: TaskCancelReason) -> Result<bool, AppError> {
        self.trace.call(
            "tm.cancel",
            vec![
                task_id.into(),
                object(vec![("reason", Some(reason.as_str().into()))]),
            ],
        );
        fail(&self.setup, "cancel")?;
        Ok(flag(&self.setup, "cancel").unwrap_or(true))
    }

    fn pause_task(&self, task_id: &str) -> Result<bool, AppError> {
        self.trace.call("tm.pauseTask", vec![task_id.into()]);
        fail(&self.setup, "pauseTask")?;
        Ok(flag(&self.setup, "pause").unwrap_or(true))
    }

    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.trace.call("tm.resumeTask", vec![task_id.into()]);
        fail(&self.setup, "resumeTask")?;
        let mut found = self.find(task_id);
        let patch = get(&self.setup, "after").and_then(|a| a.get(task_id));
        if let (Some(at), Some(patch)) = (self.position(task_id), patch) {
            match patch.as_object() {
                Some(patch) => {
                    let mut rows = self.rows.borrow_mut();
                    for (key, value) in patch.iter() {
                        rows[at].insert(key.clone(), value.clone());
                    }
                    found = Some(task_of(&rows[at]));
                }
                None => {
                    self.rows.borrow_mut().remove(at);
                }
            }
        }
        Ok(found.filter(|_| flag(&self.setup, "resume").unwrap_or(true)))
    }
}

// ---- channel ----

pub struct Stub {
    pub trace: Trace,
    pub setup: Value,
}

impl Stub {
    fn send(&self, kind: &str, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.trace
            .push(vec![kind.into(), chat_id.into(), text.clone().into()]);
        if strings(&self.setup, "fail").iter().any(|f| f == kind) {
            return Err(AppError::new(format!("{kind} failed")));
        }
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Stub {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.send("text", chat_id, text)
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.send("markdown", chat_id, markdown)
    }
}

impl Channel for Stub {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        has(&self.setup, "confirm").then_some(self as &dyn IChannelInteractive)
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Stub {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let options: Vec<Value> = req.options.into_iter().map(Value::from).collect();
        self.trace.push(vec![
            "confirm".into(),
            object(vec![
                ("chatId", Some(req.chat_id.into())),
                ("userId", req.user_id.map(Value::from)),
                ("question", Some(req.question.into())),
                ("options", Some(options.into())),
                ("details", req.details.map(Value::from)),
            ]),
        ]);
        if strings(&self.setup, "fail").iter().any(|f| f == "confirm") {
            return Err(AppError::new("confirm failed"));
        }
        Ok(js(&self.setup, "confirm").unwrap_or_default())
    }
}

// ---- providers ----

pub struct Providers {
    trace: Trace,
    setup: Value,
    active: RefCell<Object>,
}

fn capabilities_of(v: &Value) -> ProviderCapabilities {
    let on = |key: &str| flag(v, key).unwrap();
    ProviderCapabilities {
        max_tokens: num(v, "maxTokens").unwrap(),
        streaming: on("streaming"),
        structured_streaming: on("structuredStreaming"),
        tool_calling: on("toolCalling"),
        vision: on("vision"),
        system_prompt: on("systemPrompt"),
        context_window: num(v, "contextWindow"),
        thinking_supported: None,
        structured_output: None,
        reasoning_effort: None,
        first_response_timeout_ms: None,
        special_features: None,
    }
}

fn candidate_of(v: &Value) -> ProviderExecutionCandidate {
    ProviderExecutionCandidate {
        name: string(v, "name"),
        label: string(v, "label"),
        default_model: string(v, "defaultModel"),
        ..ProviderExecutionCandidate::default()
    }
}

fn descriptor_of(v: &Value) -> ProviderDescriptor {
    ProviderDescriptor {
        name: string(v, "name"),
        label: string(v, "label"),
        default_model: string(v, "defaultModel"),
        capabilities: get(v, "capabilities").map(capabilities_of),
        official_snapshot: get(v, "officialSnapshot").map(|s| ProviderOfficialSnapshot {
            provider: string(v, "name"),
            last_updated: 0.0,
            source_urls: Vec::new(),
            feature_tags: Vec::new(),
            signals: items(s, "signals")
                .iter()
                .map(|signal| ProviderOfficialSignal {
                    kind: ProviderSignalKind::parse(&string(signal, "kind")).unwrap(),
                    title: string(signal, "title"),
                    value: string(signal, "value"),
                    url: String::new(),
                    source_label: String::new(),
                    tags: Vec::new(),
                })
                .collect(),
        }),
    }
}

impl Providers {
    pub fn new(trace: Trace, setup: &Value) -> Self {
        Providers {
            trace,
            setup: setup.clone(),
            active: RefCell::new(
                get(setup, "active")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
            ),
        }
    }

    fn info(&self) -> ProviderActiveInfo {
        let v = Value::Object(self.active.borrow().clone());
        ProviderActiveInfo {
            provider_name: string(&v, "providerName"),
            model: string(&v, "model"),
            is_default: flag(&v, "isDefault").unwrap(),
            selection_mode: ProviderSelectionMode::parse(&string(&v, "selectionMode")).unwrap(),
            execution_policy_note: string(&v, "executionPolicyNote"),
            health_status: text(&v, "healthStatus")
                .map(|s| ProviderHealthStatus::parse(&s).unwrap()),
            health_error: js(&v, "healthError"),
        }
    }
}

impl SeatModels for Providers {
    fn get_active_info(&self, identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        self.trace
            .call("pm.getActiveInfo", vec![identity_key.into()]);
        let info = self.info();
        Ok(Some(ActiveInfo {
            provider_name: Some(info.provider_name),
            model: Some(info.model),
            selection_mode: Some(info.selection_mode.as_str().to_owned()),
        }))
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.trace.call("pm.listAvailable", Vec::new());
        Ok(items(&self.setup, "available")
            .iter()
            .map(|p| AvailableProvider {
                name: string(p, "name"),
                default_model: text(p, "defaultModel"),
            })
            .collect())
    }
}

impl CommandProviders for Providers {
    fn active_info(&self, identity_key: &str) -> Result<ProviderActiveInfo, AppError> {
        self.trace
            .call("pm.getActiveInfo", vec![identity_key.into()]);
        fail(&self.setup, "getActiveInfo")?;
        Ok(self.info())
    }

    fn list_execution_candidates(
        &self,
        identity_key: &str,
    ) -> Result<Vec<ProviderExecutionCandidate>, AppError> {
        self.trace
            .call("pm.listExecutionCandidates", vec![identity_key.into()]);
        Ok(items(&self.setup, "pool")
            .iter()
            .map(candidate_of)
            .collect())
    }

    fn worker_providers(&self) -> Result<Vec<ProviderExecutionCandidate>, AppError> {
        self.trace.call("pm.listAvailable", Vec::new());
        Ok(items(&self.setup, "available")
            .iter()
            .map(candidate_of)
            .collect())
    }

    fn describe_available(&self) -> Result<Option<Vec<ProviderDescriptor>>, AppError> {
        if !has(&self.setup, "describe") {
            return Ok(None);
        }
        self.trace.call("pm.describeAvailable", Vec::new());
        fail(&self.setup, "describeAvailable")?;
        Ok(Some(
            items(&self.setup, "describe")
                .iter()
                .map(descriptor_of)
                .collect(),
        ))
    }

    fn provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<ProviderCapabilities>, AppError> {
        if !has(&self.setup, "capabilities") {
            return Ok(None);
        }
        self.trace.call(
            "pm.getProviderCapabilities",
            vec![name.into(), optional(model)],
        );
        Ok(get(&self.setup, "capabilities").map(capabilities_of))
    }

    fn clear_preference(&self, identity_key: &str) -> Result<(), AppError> {
        self.trace
            .call("pm.clearPreference", vec![identity_key.into()]);
        fail(&self.setup, "clearPreference")?;
        let mut active = self.active.borrow_mut();
        active.insert("isDefault", true);
        active.insert("selectionMode", "strada-preference-bias");
        Ok(())
    }

    fn set_preference(
        &self,
        identity_key: &str,
        provider_name: &str,
        model: Option<&str>,
        mode: ProviderSelectionMode,
    ) -> Result<(), AppError> {
        self.trace.call(
            "pm.setPreference",
            vec![
                identity_key.into(),
                provider_name.into(),
                optional(model),
                mode.as_str().into(),
            ],
        );
        fail(&self.setup, "setPreference")?;
        let mut active = self.active.borrow_mut();
        active.insert("providerName", provider_name);
        let model = model.map_or_else(|| format!("{provider_name}-default"), str::to_owned);
        active.insert("model", model);
        active.insert("selectionMode", mode.as_str());
        active.insert("isDefault", false);
        Ok(())
    }

    fn is_available(&self, provider_name: &str) -> Result<bool, AppError> {
        self.trace
            .call("pm.isAvailable", vec![provider_name.into()]);
        Ok(strings(&self.setup, "isAvailable")
            .iter()
            .any(|n| n == provider_name))
    }
}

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
    ) -> Option<Vec<T>> {
        has(&self.setup, field).then(|| {
            self.trace.call(method, vec![n.into(), identity_key.into()]);
            Vec::new()
        })
    }
}

impl ProviderRouterRef for Router {
    fn preset(&self) -> Result<String, AppError> {
        self.trace.call("router.getPreset", Vec::new());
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
        Ok(items(&self.setup, "decisions")
            .iter()
            .map(decision_of)
            .collect())
    }

    fn recent_execution_traces(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<
        Option<Vec<sb_contracts::agent_core::routing::routing_types::ExecutionTrace>>,
        AppError,
    > {
        Ok(self.optional_read("traces", "router.getRecentExecutionTraces", n, identity_key))
    }

    fn recent_phase_outcomes(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<sb_contracts::agent_core::routing::routing_types::PhaseOutcome>>, AppError>
    {
        Ok(self.optional_read("outcomes", "router.getRecentPhaseOutcomes", n, identity_key))
    }

    fn phase_scoreboard(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<sb_contracts::agent_core::routing::routing_types::PhaseScore>>, AppError>
    {
        Ok(self.optional_read("scores", "router.getPhaseScoreboard", n, identity_key))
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
        last_state_reason: None,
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
    fn start(&self) {
        self.trace.call("heartbeat.start", Vec::new());
        self.running.set(true);
    }

    fn stop(&self) {
        self.trace.call("heartbeat.stop", Vec::new());
        self.running.set(false);
    }

    fn is_running(&self) -> bool {
        self.trace.call("heartbeat.isRunning", Vec::new());
        self.running.get()
    }

    fn get_daemon_status(&self) -> DaemonStatus {
        self.trace.call("heartbeat.getDaemonStatus", Vec::new());
        DaemonStatus {
            running: self.running.get(),
            interval_ms: num(&self.setup, "intervalMs").unwrap_or(0.0),
            trigger_count: num(&self.setup, "triggerCount").unwrap_or(0.0),
            last_tick: None,
        }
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
        Ok(VaultStats {
            file_count: 1.0,
            symbol_count: 0.0,
            chunk_count: 2.0,
            last_indexed_at: None,
            db_bytes: 3.0,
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

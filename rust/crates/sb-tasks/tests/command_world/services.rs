//! Stand-ins for the services of the command handler. Each records the calls made on it, under the
//! names the recording of the original gives them.

use std::cell::{Cell, RefCell};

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
use sb_contracts::tasks::types::{ProgressEntry, Task, TaskCancelReason, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay::{ReplayHolds, ReplayTasks};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, AvailableProvider};
use sb_providers::agents::providers::selection::routing_info::SeatModels;
use sb_tasks::tasks::command_handler::{CommandProviders, CommandTasks};

use super::Trace;
use super::values::{flag, get, has, items, js, num, object, optional, string, strings, text};

/// `throws.<key>` of a service's setup, as the error its call raises.
pub(super) fn fail(setup: &Value, key: &str) -> Result<(), AppError> {
    match get(setup, "throws").and_then(|t| text(t, key)) {
        Some(message) => Err(AppError::new(message)),
        None => Ok(()),
    }
}

pub(super) fn raise(setup: &Value, key: &str) -> Result<(), AppError> {
    match text(setup, key) {
        Some(message) => Err(AppError::new(message)),
        None => Ok(()),
    }
}

pub(super) fn ready<T: 'static>(value: T) -> LocalFuture<'static, T> {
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
        estimated_cost_usd: None,
        id: string(&v, "id"),
        chat_id: string(&v, "chatId"),
        channel_type: string(&v, "channelType"),
        conversation_id: None,
        monitor_scope: None,
        user_id: owned("userId"),
        goal_root_id: None,
        agent_id: None,
        campaign_id: owned("campaignId"),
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

    fn try_get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.trace.call("tm.getStatus", vec![task_id.into()]);
        fail(&self.setup, "getStatus")?;
        Ok(self.find(task_id))
    }

    fn try_find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        self.trace
            .call("tm.findLineageRootId", vec![task_id.into()]);
        fail(&self.setup, "findLineageRootId")?;
        Ok(self.mapped("roots", task_id))
    }

    fn try_find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        self.trace
            .call("tm.findLatestLineageTask", vec![root_id.into()]);
        fail(&self.setup, "findLatestLineageTask")?;
        let id = self
            .mapped("latest", root_id)
            .unwrap_or_else(|| root_id.to_owned());
        Ok(self.find(&id))
    }

    fn set_aside_blocked(&self, task_id: &str) -> Result<(), AppError> {
        self.trace.call("tm.setAsideBlocked", vec![task_id.into()]);
        fail(&self.setup, "setAsideBlocked")
    }
}

impl CommandTasks for Tasks {
    fn task_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        ReplayTasks::try_get_status(self, task_id)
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
        // A setup with no active provider stands for a manager without this method.
        if self.active.borrow().is_empty() {
            return Ok(None);
        }
        let info = self.info();
        Ok(Some(ActiveInfo {
            provider_name: Some(info.provider_name),
            model: Some(info.model),
            selection_mode: Some(info.selection_mode.as_str().to_owned()),
        }))
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.trace.call("pm.listAvailable", Vec::new());
        fail(&self.setup, "listAvailable")?;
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
        fail(&self.setup, "listExecutionCandidates")?;
        Ok(items(&self.setup, "pool")
            .iter()
            .map(candidate_of)
            .collect())
    }

    fn worker_providers(&self) -> Result<Vec<ProviderExecutionCandidate>, AppError> {
        self.trace.call("pm.listAvailable", Vec::new());
        fail(&self.setup, "listAvailable")?;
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
        fail(&self.setup, "isAvailable")?;
        Ok(strings(&self.setup, "isAvailable")
            .iter()
            .any(|n| n == provider_name))
    }
}

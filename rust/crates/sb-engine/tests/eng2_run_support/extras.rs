//! What a check world's `x` arms: the request's further fields and the setup's collaborators.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_contracts::agents::providers::provider_interface::ProviderCallOptions;
use sb_contracts::memory::manager::{IMemoryManager, MemoryResult};
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_contracts::tasks::types::{GoalContext, Task, TaskWorkspacePolicy};
use sb_contracts::traits::TaskControlSubmitOptions;
use sb_contracts::vault::vault_interface::VaultQuery;
use sb_engine::agent_core::engine::budget::{
    BudgetManagerSource, BudgetManagerView, BudgetSnapshotLike, UsageWindow,
};
use sb_kernel::agent_core::engine::instinct_scope::InstinctOwner;
use sb_memory::memory::unified::StoreError;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousModeStore, AutonomousState, SetFuture, StateFuture, UserProfile,
};
use sb_prompt::PromptError;
use sb_prompt::agents::context::strada_knowledge::prompt_sections::vault::{
    ProjectVault, RenderHit,
};
use sb_prompt::agents::orchestrator_text_utils::identity::IdentityLinkResolver;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_knowledge::ModelCapabilitySnapshot;
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, Standing,
};
use sb_providers::agents::providers::selection::model_selector::{
    ModelSelector, Substitution, install_model_selector,
};
use sb_security::security::dm_policy::AutonomousPreferences;
use sb_turn::agents::orchestrator_supervisor_routing::{SupervisorAssignment, SupervisorRole};

use super::*;

fn bool_or_null(v: Option<bool>) -> Value {
    v.map_or(Value::Null, Value::Bool)
}

fn goal(v: Option<&GoalContext>) -> Value {
    v.map_or(Value::Null, |g| {
        object(vec![
            ("rootId", Some(s(&g.root_id))),
            ("nodeId", Some(s(&g.node_id))),
        ])
    })
}

/// The run's provider under the pin's name and capabilities.
struct Pinned {
    inner: Rc<dyn IAIProvider>,
    vision: bool,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Pinned {
    fn name(&self) -> String {
        "pinned".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            vision: self.vision,
            ..self.inner.capabilities()
        }
    }
    async fn chat(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.inner.chat(system, messages, tools, options).await
    }
}

fn pinned(env: &Env, provider: &Rc<dyn IAIProvider>) -> Rc<dyn IAIProvider> {
    Rc::new(Pinned {
        inner: Rc::clone(provider),
        vision: flag(env.armed(), "vision"),
    })
}

pub fn primary(
    env: &Env,
    provider: &Rc<dyn IAIProvider>,
    name: &str,
    model: Option<&str>,
) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
    if env.x().is_none() {
        return Ok(None);
    }
    env.push("primary", array(vec![s(name), maybe(model)]));
    env.thrown("primary")?;
    Ok((!flag(env.armed(), "unknownPin")).then(|| pinned(env, provider)))
}

pub fn picked(
    env: &Env,
    provider: &Rc<dyn IAIProvider>,
    pick: &ModelPick,
    baseline: &SeatModel,
    order: Option<&[String]>,
) -> Option<Rc<dyn IAIProvider>> {
    env.push(
        "picked",
        array(vec![
            s(&pick.seat),
            s(&pick.model),
            object(vec![
                ("seat", Some(s(&baseline.seat))),
                ("model", Some(s(&baseline.model))),
            ]),
            order.map_or(Value::Null, |o| array(o.iter().map(|p| s(p)).collect())),
        ]),
    );
    let unbuildable = some(env.armed(), "substitute").is_some_and(|v| flag(v, "unbuildable"));
    (!unbuildable).then(|| pinned(env, provider))
}

pub fn capabilities(env: &Env, name: &str, model: Option<&str>) -> Option<ProviderCapabilities> {
    env.x()?;
    env.push("capabilities", array(vec![s(name), maybe(model)]));
    Some(ProviderCapabilities {
        max_tokens: 1000.0,
        streaming: true,
        tool_calling: true,
        system_prompt: true,
        context_window: Some(number(env.armed(), "contextWindow")?),
        ..ProviderCapabilities::default()
    })
}

struct Dollars {
    limit: f64,
    used: f64,
}
impl BudgetManagerView for Dollars {
    fn snapshot(&self) -> Result<Option<BudgetSnapshotLike>, AppError> {
        let window = |used_usd, limit_usd| UsageWindow {
            used_usd,
            limit_usd,
        };
        Ok(Some(BudgetSnapshotLike {
            daily: window(self.used, self.limit),
            monthly: window(0.0, 0.0),
            estimates: None,
        }))
    }
}

pub fn dollars(env: &Env) -> BudgetManagerSource {
    let manager = some(env.armed(), "dollars").map(|d| {
        Rc::new(Dollars {
            limit: number(d, "limit").unwrap(),
            used: number(d, "used").unwrap(),
        }) as Rc<dyn BudgetManagerView>
    });
    Rc::new(move || manager.clone())
}

/// A task manager nothing calls: a run only asks whether there is one.
pub struct Tasks;
impl TaskControl for Tasks {
    fn submit(
        &self,
        _chat: String,
        _channel: String,
        _prompt: String,
        _options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        unreachable!()
    }
    fn get_status(&self, _id: String) -> Result<Option<Task>, AppError> {
        unreachable!()
    }
    fn list_active_tasks(&self, _chat: String) -> Result<Vec<Task>, AppError> {
        unreachable!()
    }
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        unreachable!()
    }
    fn fail(&self, _id: String, _error: String) -> Result<(), AppError> {
        unreachable!()
    }
}

pub struct Policy(pub Rc<Env>);
impl AutonomyCheck for Policy {
    fn is_autonomous_active(&self, chat: &str, user: Option<&str>) -> bool {
        self.0.push("dmActive", array(vec![s(chat), maybe(user)]));
        some(self.0.armed(), "dm").is_some_and(|d| flag(d, "active"))
    }
    fn init_from_profile(&self, chat: &str, p: AutonomousPreferences, user: Option<&str>) {
        self.0.push(
            "initFromProfile",
            array(vec![
                s(chat),
                Value::Bool(p.autonomous_mode),
                p.autonomous_expires_at.map_or(Value::Null, num),
                maybe(user),
            ]),
        );
    }
}

pub fn health(env: &Env) -> ProviderHealthRegistry {
    let registry = ProviderHealthRegistry::new(Default::default(), Default::default());
    if let Some(name) = text(env.armed(), "cooled").filter(|n| !n.is_empty()) {
        registry.record_quota_exhausted(&name, "quota exhausted");
    }
    registry
}

pub struct Profiles {
    env: Rc<Env>,
    reads: Cell<u32>,
}

impl Profiles {
    pub fn of(env: &Rc<Env>) -> Option<Rc<Self>> {
        let armed = env.armed();
        (some(armed, "profile").is_some() || flag(armed, "noProfile")).then(|| {
            Rc::new(Self {
                env: Rc::clone(env),
                reads: Cell::new(0),
            })
        })
    }

    fn read(&self, key: &str) -> Result<Option<UserProfile>, AppError> {
        self.env.push("getProfile", s(key));
        self.env.thrown("getProfile")?;
        let Some(profile) = some(self.env.armed(), "profile") else {
            return Ok(None);
        };
        if flag(profile, "late") {
            self.reads.set(self.reads.get() + 1);
            if self.reads.get() == 1 {
                return Ok(None);
            }
        }
        Ok(Some(UserProfile {
            chat_id: "chat-1".to_owned(),
            display_name: Some("Ada".to_owned()),
            language: text(profile, "language").unwrap_or_else(|| "en".to_owned()),
            timezone: None,
            active_persona: text(profile, "persona").unwrap_or_else(|| "default".to_owned()),
            preferences: some(profile, "preferences").unwrap().clone(),
            context_summary: None,
            last_topics: array(Vec::new()),
            first_seen_at: 1.0,
            last_seen_at: 2.0,
        }))
    }
}

impl ProfileStore for Profiles {
    fn get_profile(&self, key: &str) -> Result<Option<UserProfile>, AppError> {
        self.read(key)
    }
}

impl SetupProfileStore for Profiles {
    fn touch_last_seen(&self, key: &str) -> Result<(), AppError> {
        self.env.push("touch", s(key));
        self.env.thrown("touch")
    }
    fn identity_links(&self) -> &dyn IdentityLinkResolver {
        self
    }
    fn autonomous_modes(&self) -> &dyn AutonomousModeStore {
        self
    }
}

impl IdentityLinkResolver for Profiles {
    fn resolve_linked_identity(
        &self,
        channel: &str,
        user: &str,
    ) -> Result<Option<String>, PromptError> {
        self.env.push("linked", array(vec![s(channel), s(user)]));
        Ok(text(self.env.armed(), "linked"))
    }
}

impl AutonomousModeStore for Profiles {
    fn get_profile(&self, key: &str) -> Option<Result<Option<UserProfile>, StoreError>> {
        Some(self.read(key).map_err(|e| StoreError::Random(e.message)))
    }
    fn set_autonomous_mode(&self, key: &str, on: bool, until: Option<f64>) -> SetFuture {
        self.env.push(
            "setAutonomous",
            array(vec![
                s(key),
                Value::Bool(on),
                until.map_or(Value::Null, |at| num(at - sb_rt::date_now())),
            ]),
        );
        let done = self.env.thrown("setAutonomous");
        Box::pin(std::future::ready(
            done.map_err(|e| StoreError::Random(e.message)),
        ))
    }
    fn is_autonomous_mode(&self, key: &str) -> StateFuture {
        self.env.push("isAutonomous", s(key));
        let auto = some(self.env.armed(), "auto");
        let state = AutonomousState {
            enabled: auto.is_some_and(|a| flag(a, "enabled")),
            expires_at: auto.and_then(|a| number(a, "expiresAt")),
            remaining_ms: None,
        };
        let done = self.env.thrown("isAutonomous").map(|()| state);
        Box::pin(std::future::ready(
            done.map_err(|e| StoreError::Random(e.message)),
        ))
    }
}

struct Vault {
    env: Rc<Env>,
    spec: Value,
}
impl ProjectVault for Vault {
    fn id(&self) -> String {
        text(&self.spec, "id").unwrap()
    }
    fn query(&self, q: VaultQuery) -> LocalFuture<'static, Result<Vec<RenderHit>, PromptError>> {
        self.env.push(
            "vault",
            array(vec![
                s(&self.id()),
                js(&q.text),
                q.top_k.map_or(Value::Null, num),
                q.budget_tokens.map_or(Value::Null, num),
                q.focus_files.map_or(Value::Null, |f| {
                    array(f.iter().map(|p| s(&p.to_string_lossy())).collect())
                }),
            ]),
        );
        let found = if flag(&self.spec, "throws") {
            Err(PromptError::Thrown("vault broke".to_owned()))
        } else {
            Ok(items(&self.spec, "hits")
                .iter()
                .map(|h| RenderHit {
                    path: text(h, "path").unwrap(),
                    content: js_text(h, "content").unwrap(),
                    start_line: number(h, "startLine"),
                    end_line: number(h, "endLine"),
                })
                .collect())
        };
        Box::pin(std::future::ready(found))
    }
}

pub fn vaults(env: &Rc<Env>) -> Option<VaultList> {
    some(env.armed(), "vaults")?;
    let env = Rc::clone(env);
    Some(Rc::new(move || {
        items(env.armed(), "vaults")
            .iter()
            .map(|spec| {
                Rc::new(Vault {
                    env: Rc::clone(&env),
                    spec: spec.clone(),
                }) as Rc<dyn ProjectVault>
            })
            .collect()
    }))
}

pub struct Embedder(pub Rc<Env>);
#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "embedder".to_owned()
    }
    fn dimensions(&self) -> f64 {
        2.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.0.push("embed", array(texts.iter().map(js).collect()));
        let embeddings = match text(self.0.armed(), "embed").as_deref() {
            Some("throws") => return Err(AppError::new("embedder broke")),
            Some("empty") => Vec::new(),
            _ => vec![vec![0.5, 0.25]],
        };
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: 1.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

pub struct Known(pub Rc<Env>);
impl ModelIntelligenceLookup for Known {
    fn get_model_info(&self, id: &str) -> Option<ModelCapabilitySnapshot> {
        self.0.push("modelInfo", s(id));
        Some(ModelCapabilitySnapshot {
            context_window: number(self.0.armed(), "known").unwrap(),
            ..ModelCapabilitySnapshot::default()
        })
    }
}

pub fn thresholds(env: &Env) -> LoopThresholds {
    let Some(t) = some(env.armed(), "thresholds") else {
        return LoopThresholds::default();
    };
    LoopThresholds {
        fingerprint_threshold: number(t, "loopFingerprintThreshold"),
        max_recovery_episodes: number(t, "loopMaxRecoveryEpisodes"),
        stale_analysis_threshold: number(t, "loopStaleAnalysisThreshold"),
        hard_cap_replan: number(t, "loopHardCapReplan"),
        hard_cap_block: number(t, "loopHardCapBlock"),
        ..LoopThresholds::default()
    }
}

pub fn memory(env: &Rc<Env>) -> Option<Rc<dyn IMemoryManager>> {
    if !flag(env.armed(), "memory") {
        return None;
    }
    let env = Rc::clone(env);
    Some(Rc::new(mock_memory::Memory {
        store: Some(Box::new(move |chat, summary, options| {
            env.push(
                "store",
                array(vec![
                    s(chat),
                    num(summary.units().len() as f64),
                    object(vec![
                        ("userMessage", options.user_message.as_ref().map(js)),
                        (
                            "assistantMessage",
                            options.assistant_message.as_ref().map(js),
                        ),
                        ("userId", options.user_id.as_deref().map(s)),
                    ]),
                ]),
            );
            Ok(MemoryResult::Ok("m-1".to_owned()))
        })),
        ..mock_memory::Memory::default()
    }))
}

pub fn history(env: &Env) -> Vec<Message> {
    let count = number(env.armed(), "history").unwrap_or(0.0) as usize;
    (0..count)
        .map(|i| {
            let role = if i % 2 == 1 { "assistant" } else { "user" };
            message(role, s(&format!("old {i}")))
        })
        .collect()
}

pub fn seed_session(env: &Env, manager: &Rc<SessionManager>) {
    let owner = text(env.armed(), "owner");
    let old = history(env);
    if old.is_empty() && owner.is_none() {
        return;
    }
    let session = manager.get_or_create_session("chat-1").unwrap();
    let mut session = session.borrow_mut();
    session.messages.extend(old);
    session.memory_owner_id = owner;
}

struct NeverAsked;
impl ModelChooser for NeverAsked {
    fn choose(&self, _r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(None)
    }
    fn trial(&self, _r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(None)
    }
    fn standing(
        &self,
        _kind: WorkloadType,
        _role: ChoiceRole,
        _model: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "unproven".to_owned(),
            n: 0.0,
            price: None,
        })
    }
    fn stands(&self, _p: Option<&ModelPick>, _b: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

pub fn substitute(env: &Env) -> Option<Box<dyn Fn()>> {
    let spec = some(env.armed(), "substitute").filter(|v| v.get("seat").is_some())?;
    let selector = Rc::new(ModelSelector::new(
        Rc::new(NeverAsked),
        Box::new(|_| Ok(())),
        Rc::new(sb_rt::date_now),
    ));
    selector.assign(
        &text(&env.spec, "taskRunId").unwrap(),
        Substitution {
            pick: ModelPick {
                seat: text(spec, "seat").unwrap(),
                model: text(spec, "model").unwrap(),
                why: "better".to_owned(),
                ..ModelPick::default()
            },
            baseline: SeatModel {
                seat: "scripted".to_owned(),
                model: "m-1".to_owned(),
            },
            assigned: true,
        },
    );
    Some(install_model_selector(selector))
}

struct Lease;
#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease-1".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        PROJECT.to_owned()
    }
    fn lease_root(&self) -> String {
        "/leases".to_owned()
    }
    fn path(&self) -> String {
        "/leases/one".to_owned()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        1.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        unreachable!()
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

pub fn fill_request(env: &Rc<Env>, request: &mut AgentRunRequest) {
    let Some(x) = env.x() else { return };
    let more = some(x, "request").unwrap();
    request.assigned_provider = text(more, "assignedProvider");
    request.assigned_model = text(more, "assignedModel");
    request.monitor_scope = text(more, "monitorScope");
    request.goal_context = some(more, "goalContext").map(|g| GoalContext {
        root_id: text(g, "rootId").unwrap(),
        node_id: text(g, "nodeId").unwrap(),
    });
    request.workspace_policy = some(more, "workspacePolicy").map(|_| TaskWorkspacePolicy::None);
    request.workspace_lease_retained = get(more, "workspaceLeaseRetained").and_then(Value::as_bool);
    request.parent_metric_id = text(more, "parentMetricId");
    request.instinct_owner = some(more, "instinctOwner").map(|o| InstinctOwner {
        user_id: text(o, "userId"),
    });
    request.max_epochs = number(more, "maxEpochs");
    if flag(x, "lease") {
        request.workspace_lease = Some(Rc::new(Lease));
    }
    if flag(x, "usage") {
        let env = Rc::clone(env);
        request.on_usage = Some(Rc::new(move |u| {
            env.push(
                "onUsage",
                array(vec![
                    s(&u.provider),
                    maybe(u.model.as_deref()),
                    num(u.input_tokens),
                    num(u.output_tokens),
                    u.cache_creation_input_tokens.map_or(Value::Null, num),
                    u.cache_read_input_tokens.map_or(Value::Null, num),
                ]),
            );
            Ok(())
        }));
    }
}

pub fn request_fields(r: &AgentRunSetupInput) -> Value {
    array(vec![
        maybe(r.assigned_provider.as_deref()),
        maybe(r.assigned_model.as_deref()),
        maybe(r.monitor_scope.as_deref()),
        maybe(r.parent_metric_id.as_deref()),
        r.workspace_policy.map_or(Value::Null, |p| s(p.as_str())),
        goal(r.goal_context.as_ref()),
        r.workspace_lease
            .as_ref()
            .map_or(Value::Null, |l| s(&l.id())),
        bool_or_null(r.workspace_lease_retained),
        r.instinct_owner.as_ref().map_or(Value::Null, |o| {
            object(vec![("userId", o.user_id.as_deref().map(s))])
        }),
    ])
}

pub fn execute_fields(o: &ToolExecutionOptions) -> Value {
    array(vec![
        maybe(o.recall_user_id.as_deref()),
        maybe(o.project_path_override.as_deref()),
        maybe(o.working_directory_override.as_deref()),
        o.workspace_lease
            .as_ref()
            .map_or(Value::Null, |l| s(&l.id())),
        goal(o.goal_context.as_ref()),
        o.strategy
            .as_ref()
            .map_or(Value::Null, |v| s(&v.executor.provider_name)),
    ])
}

pub fn language(l: ProgressLanguage) -> &'static str {
    match l {
        ProgressLanguage::Tr => "tr",
        ProgressLanguage::De => "de",
        ProgressLanguage::Ja => "ja",
        ProgressLanguage::En => "en",
        _ => "other",
    }
}

pub fn context_fields(c: &EngineRunContext) -> Value {
    let fixed = c.fixed_execution_strategy.as_ref();
    let names = c.last_tool_names.borrow();
    array(vec![
        maybe(c.profile_language.as_deref()),
        s(language(c.progress_language)),
        js(&c.progress_title),
        maybe(c.memory_owner_id.as_deref()),
        maybe(c.user_id.as_deref()),
        s(&c.identity_key),
        maybe(c.conversation_scope.as_deref()),
        Value::Bool(c.joins_parent_episode),
        maybe(c.worker_monitor_scope.as_deref()),
        Value::Bool(c.real_tree_run),
        c.workspace_lease
            .as_ref()
            .map_or(Value::Null, |l| s(&l.id())),
        bool_or_null(c.workspace_lease_retained),
        goal(c.goal_context.as_ref()),
        mode_name(c.tool_exec_mode),
        maybe(c.metric_id.as_deref()),
        js(&c.request_text),
        maybe(c.channel_type.as_deref()),
        fixed.map_or(Value::Null, |f| s(&f.executor.provider_name)),
        num(c.cumulative_output_tokens.get()),
        num(c.plain_loop_step_index.get()),
        Value::Bool(c.goals_decomposed.get()),
        array(names.iter().map(|n| s(n)).collect()),
        fixed
            .and_then(|f| f.executor.substitution.as_ref())
            .map_or(Value::Null, |v| s(&v.pick.model)),
    ])
}

pub fn fixed_strategy(
    env: &Env,
    prompt: &JsString,
    key: &str,
    name: &str,
    model: Option<&str>,
    provider: Rc<dyn IAIProvider>,
) -> Result<SupervisorExecutionStrategy, AppError> {
    env.push(
        "fixedStrategy",
        array(vec![
            js(prompt),
            s(key),
            s(name),
            maybe(model),
            s(&provider.name()),
        ]),
    );
    env.thrown("fixedStrategy")?;
    let all = |role| SupervisorAssignment {
        role,
        provider_name: name.to_owned(),
        model_id: model.map(str::to_owned),
        provider: Rc::clone(&provider),
        reason: "pinned".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    };
    Ok(SupervisorExecutionStrategy {
        task: task(),
        planner: all(SupervisorRole::Planner),
        executor: all(SupervisorRole::Executor),
        reviewer: all(SupervisorRole::Reviewer),
        synthesizer: all(SupervisorRole::Synthesizer),
        uses_multiple_providers: false,
        provider_pinned: true,
    })
}

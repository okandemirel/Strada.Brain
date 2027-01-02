//! `executeToolCalls`: the tool calls of one turn, each through the gate chain. The chain is an
//! order of gates, one refusal message per gate, and the first refusal wins.

use std::rc::Rc;

use sb_codeintel::agents::dotnet_project_presence::DOTNET_PROJECT_TOOLS;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, SkillHotLoadVerdict, SkillStatus as HotLoadStatus, SoulLoaderLike,
    SoulLoaderWithPersistence, ToolContext, ToolExecutionResult, UserProfileStoreLike,
};
use sb_contracts::agents::tools::tool_interface::{ITool, null_input_error};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::dashboard::workspace_events::{
    MonitorSubstep, Substep, SubstepStatus, WorkspaceEvent,
};
use sb_contracts::learning::types::InterventionTier;
use sb_contracts::skills::types::SkillStatus;
use sb_contracts::traits::VaultDirectory;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsError, JsString, template_string};
use sb_kernel::agent_core::control::capability_bindings::{
    ToolCapabilityMeta, capability_for_tool,
};
use sb_kernel::agent_core::control::capability_guard::{
    GuardExecuteParams, GuardExecuteResult, guard_execute,
};
use sb_kernel::agent_core::control::capability_registry::format_blocked;
use sb_kernel::agent_core::engine::phase_write_access::{
    phase_allows_writes, phase_write_refusal_result,
};
use sb_learning::agents::tool_failure_archive::{
    ArchivedToolFailure, archive_tool_failure, tool_failure_archive_root,
};
use sb_learning::learning::chains::tool::CompositeTool;
use sb_learning::learning::feedback::learned_text::cap_learned_text;
use sb_learning::learning::feedback::response_attribution::RunWarning;
use sb_learning::learning::intervention::intervention_types::InterventionAction;
use sb_log::Meta;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_prompt::agents::unknown_tool_hint::unknown_tool_message;
use sb_retrieval::vault::path_policy::is_vault_inside_project;
use sb_rt::{Task, all, date_now, start, yield_now};
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};
use sb_security::security::prompt_injection::sanitize_prompt_injection;
use sb_security::security::read_only_guard::{
    ReadOnlyToolTraits, check_read_only_tool_access, create_read_only_tool_stub,
};
use sb_tools::agents::tools::file_read::{
    MAX_SYMBOL_LEN, VaultRead, to_vault_relative, vault_file_read,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};
use sb_turn::agents::orchestrator_runtime_utils::tools::result_sanitizer::{
    ResultNotes, metadata_object, model_facing_result, sanitize_tool_result,
};
use sb_turn::agents::orchestrator_tool_execution::failure_target;
use sb_turn::agents::orchestrator_write_gate::{ChatWriteCall, rule_on_chat_write};
use sb_values::common::constants::{FILE_LIMITS, WRITE_OPERATIONS};
use sb_values::utils::error_messages::{Thrown, describe_tool_error};
use sb_verify::agents::autonomy::batch_write_gate::BATCH_DISPATCH_TOOLS;
use sb_verify::agents::autonomy::constants::is_verification_tool_name;
use sb_verify::agents::autonomy::self_verification::{VerdictResult, tool_reports_verdict};
use sb_workspace::agents::unity_editor_lock::{
    is_unity_editor_exclusive_tool, log_unity_editor_wait, with_unity_editor_lock,
};

use super::{
    AskUserClarification, Measured, Orchestrator, SELF_IMPROVEMENT_TOOLS, TOOL_FAILURE_LOG_PREVIEW,
    TOOL_RESULT_LOG_PREVIEW, ToolCallGateContext,
};
use crate::agents::liveness_hub::notify_task_liveness;
use crate::agents::tool_call_cancel::cancelled_tool_result;
use crate::error::AgentError;

/// `onSkillCreated` as the tool context carries it.
type HotLoadHook =
    Rc<dyn Fn(String) -> LocalFuture<'static, Result<Option<SkillHotLoadVerdict>, AppError>>>;

fn js<T>(result: Result<T, JsError>) -> Result<T, AppError> {
    result.map_err(|e| AppError::new(e.to_string()))
}

fn agent<T>(result: Result<T, AgentError>) -> Result<T, AppError> {
    result.map_err(AgentError::into_app_error)
}

pub(super) fn log() -> Result<&'static sb_log::Logger, AppError> {
    sb_log::get_logger().map_err(|e| AppError::new(e.to_string()))
}

fn result(id: &Value, content: impl Into<JsString>, is_error: bool) -> ToolResult {
    ToolResult {
        tool_call_id: id.clone(),
        content: content.into(),
        is_error: Some(is_error),
        metadata: None,
    }
}

/// The status in the type a tool reads.
fn skill_status(status: SkillStatus) -> HotLoadStatus {
    match status {
        SkillStatus::Active => HotLoadStatus::Active,
        SkillStatus::Disabled => HotLoadStatus::Disabled,
        SkillStatus::Gated => HotLoadStatus::Gated,
        SkillStatus::Error => HotLoadStatus::Error,
        SkillStatus::Incomplete => HotLoadStatus::Incomplete,
        SkillStatus::Untrusted => HotLoadStatus::Untrusted,
    }
}

fn read_only_stub(name: &str, id: &Value) -> ToolResult {
    let call_id = id
        .as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default();
    let stub = create_read_only_tool_stub(name, &call_id);
    result(id, stub.content.as_str(), stub.is_error)
}

/// `Number(value)` of a tool argument.
fn number_of(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        Value::String(s) => sb_js::number::to_number(&s.to_string_lossy()),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Null => 0.0,
        // A list counts as its text does.
        Value::Array(_) => template_string(value, &mut DepthGuard::new(1000))
            .map_or(f64::NAN, |text| sb_js::number::to_number(&text)),
        _ => f64::NAN,
    }
}

/// `String(value ?? "").slice(0, max)`.
fn preview(content: &JsString, max: usize) -> JsString {
    content.slice(0, Some(max as i64))
}

/// The original's built-in tools and bundled skills that read a field of their input before
/// they answer, and that field. Handed `null` they throw there and do nothing. Those that count
/// the call first answer it themselves ([`ITool::execute_raw`]).
const FIRST_FIELD_READ: [(&str, &str); 62] = [
    ("ask_user", "question"),
    ("code_quality", "mode"),
    ("code_search", "query"),
    ("create_personality", "name"),
    ("create_skill", "name"),
    ("dotnet_build", "project"),
    ("dotnet_test", "project"),
    ("echo", "message"),
    ("file_delete", "path"),
    ("file_delete_directory", "path"),
    ("file_edit", "path"),
    ("file_find_large", "directory"),
    ("file_line_search", "directory"),
    ("file_read", "path"),
    ("file_rename", "old_path"),
    ("file_stats", "path"),
    ("file_write", "path"),
    ("gh_issue_list", "args"),
    ("gh_pr_status", "args"),
    ("gh_repo_view", "args"),
    ("git_branch", "action"),
    ("git_commit", "message"),
    ("git_diff", "staged"),
    ("git_log", "count"),
    ("git_push", "remote"),
    ("git_stash", "action"),
    ("glob_search", "pattern"),
    ("grep_search", "pattern"),
    ("json_diff", "a"),
    ("json_format", "json"),
    ("json_query", "json"),
    ("list_directory", "path"),
    ("memory_search", "query"),
    ("obsidian_append", "path"),
    ("obsidian_search", "query"),
    ("rag_index", "file_path"),
    ("shell_exec", "command"),
    ("show_plan", "summary"),
    ("speech_to_text", "audio_url"),
    ("strada_create_component", "name"),
    ("strada_create_mediator", "name"),
    ("strada_create_module", "name"),
    ("strada_create_system", "name"),
    ("switch_personality", "profile"),
    ("unity_bind_sprite", "target"),
    ("unity_delivery_measure", "listPlaceholders"),
    ("unity_find_scripts", "directory"),
    ("unity_generate_audio", "name"),
    ("unity_generate_mesh", "provider"),
    ("unity_generate_sprite", "provider"),
    ("unity_list_scenes", "directory"),
    ("unity_my_assets_cloud", "action"),
    ("unity_place_prefab", "scene"),
    ("unity_prerender_frames", "prefab"),
    ("vault_graph_explore", "query"),
    ("vault_init", "vaultId"),
    ("vault_search", "query"),
    ("vault_status", "vaultId"),
    ("vault_sync", "vaultId"),
    ("vault_write_note", "path"),
    ("web_fetch_url", "url"),
    ("web_search", "query"),
];

/// Those that say the vault is unavailable, with no vault registry, before they read anything.
const ASKS_FOR_A_VAULT_FIRST: [&str; 3] =
    ["vault_graph_explore", "vault_search", "vault_write_note"];

/// The error the original's tool `name` throws on a `null` input. `None`: the tool runs.
///
/// A list or a scalar needs no row: a built-in tool reads no field of one, and only `file_write`
/// and `file_edit` answer it differently from `{}`, which the write review refuses first.
fn refused_null_input(name: &str, input: &Value, context: &ToolContext) -> Option<AppError> {
    if !matches!(input, Value::Null) {
        return None;
    }
    let (_, field) = FIRST_FIELD_READ.iter().find(|(tool, _)| *tool == name)?;
    if context.vault_registry.is_none() && ASKS_FOR_A_VAULT_FIRST.contains(&name) {
        return None;
    }
    Some(null_input_error(field))
}

fn input_object(input: &Value) -> Object {
    input.as_object().cloned().unwrap_or_default()
}

/// The loader as a tool sees it.
struct SoulProfiles(Rc<SoulLoader>);

impl SoulLoaderLike for SoulProfiles {
    fn get_profiles(&self) -> Result<Vec<String>, AppError> {
        Ok(self.0.get_profiles())
    }

    fn persistence(self: Rc<Self>) -> Option<Rc<dyn SoulLoaderWithPersistence>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl SoulLoaderWithPersistence for SoulProfiles {
    async fn save_profile(&self, name: &str, content: JsString) -> Result<bool, AppError> {
        self.0
            .clone()
            .save_profile(name.to_owned(), content)
            .await
            .map_err(|e| AppError::new(e.to_string()))
    }

    async fn get_profile_content(&self, name: &str) -> Result<Option<JsString>, AppError> {
        let content = self
            .0
            .clone()
            .get_profile_content(name.to_owned())
            .await
            .map_err(|e| AppError::new(e.to_string()))?;
        Ok(content.map(JsString::from))
    }
}

impl Orchestrator {
    /// What the tools of one turn are given.
    fn tool_context(self: &Rc<Self>, chat_id: &str, options: &ToolExecutionOptions) -> ToolContext {
        let workspace_path = options
            .workspace_lease
            .as_ref()
            .map(|lease| lease.path().to_owned());
        let project_path = options
            .project_path_override
            .clone()
            .or_else(|| workspace_path.clone())
            .unwrap_or_else(|| self.project_path.clone());
        let working_directory = options
            .working_directory_override
            .clone()
            .or(workspace_path)
            .unwrap_or_else(|| self.project_path.clone());
        let channel: Rc<dyn Channel> = self.channel.clone();
        let tools = self.clone();
        let skills = self.on_skill_created.is_some().then(|| self.clone());
        ToolContext {
            project_path,
            // Survives the lease swap above, so that vault lookups resolve to the project the
            // vault is registered against.
            source_project_path: Some(self.source_project_path.clone()),
            user_authorized_paths: Some(self.user_authorized_paths_for(chat_id)),
            working_directory,
            read_only: self.read_only,
            user_id: options.user_id.clone(),
            recall_user_id: options
                .recall_user_id
                .clone()
                .or_else(|| options.user_id.clone()),
            chat_id: Some(chat_id.to_owned()),
            session_id: None,
            channel: Some(channel),
            signal: options.signal.clone(),
            parent_run: options.parent_run.clone(),
            register_dynamic_tool: None,
            unregister_dynamic_tool: None,
            lookup_tool: Some(Rc::new(move |name: &str| {
                tools
                    .tools
                    .borrow()
                    .get(name)
                    .cloned()
                    .map(|tool| tool as Rc<dyn IToolBase>)
            })),
            on_skill_created: skills.map(|this| {
                let hook: HotLoadHook = Rc::new(move |path: String| {
                    let this = this.clone();
                    Box::pin(async move {
                        let verdict = agent(start(this.hot_load_skill(path)).await)?;
                        Ok(verdict.map(|v| SkillHotLoadVerdict {
                            status: skill_status(v.status),
                            path: v.path,
                            gate_reason: v.gate_reason,
                            tools: v.tools.map(|tools| {
                                tools
                                    .into_iter()
                                    .map(|tool| tool as Rc<dyn IToolBase>)
                                    .collect()
                            }),
                        }))
                    })
                });
                hook
            }),
            vault_registry: self
                .vault_registry
                .clone()
                .map(|registry| Rc::new(registry) as Rc<dyn VaultDirectory>),
            soul_loader: self
                .soul_loader
                .clone()
                .map(|loader| Rc::new(SoulProfiles(loader)) as Rc<dyn SoulLoaderLike>),
            user_profile_store: self
                .user_profile_store
                .clone()
                .map(|store| store as Rc<dyn UserProfileStoreLike>),
        }
    }

    /// Runs the calls of one turn and returns one result for each, in the order of the calls.
    pub(crate) fn execute_tool_calls(
        self: &Rc<Self>,
        chat_id: String,
        tool_calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        let this = self.clone();
        Box::pin(async move {
            log()?;
            let mode = options.mode.unwrap_or(ToolExecutionMode::Interactive);
            let tool_context = this.tool_context(&chat_id, &options);
            let goal_context = options.goal_context.clone();
            let context = Rc::new(ToolCallGateContext {
                chat_id,
                mode,
                options,
                tool_context,
                goal_context,
            });
            let mut results = Vec::new();
            let mut substep_order = 0_usize;

            // Only the leading run of parallel-safe calls runs side by side: a read after a
            // write in the same turn stays serial.
            let mut boundary = 0;
            for candidate in &tool_calls {
                if !this.is_parallel_safe_tool_call(candidate) {
                    break;
                }
                boundary += 1;
            }

            if boundary >= 2 {
                // A block of substep orders is reserved for the group.
                let base_order = substep_order;
                substep_order += boundary;
                let running: Vec<Task<Result<ToolResult, AppError>>> = tool_calls[..boundary]
                    .iter()
                    .enumerate()
                    .map(|(index, call)| {
                        start(this.clone().execute_single_tool_call(
                            call.clone(),
                            base_order + index,
                            context.clone(),
                        ))
                    })
                    .collect();
                for one in all(running).await {
                    results.push(one?);
                }
            } else {
                boundary = 0;
            }

            for call in tool_calls.into_iter().skip(boundary) {
                let order = substep_order;
                substep_order += 1;
                let one = start(this.clone().execute_single_tool_call(
                    call,
                    order,
                    context.clone(),
                ))
                .await?;
                results.push(one);
            }
            Ok(results)
        })
    }

    /// Whether a call may run beside its siblings. Only the concurrency depends on it, never
    /// which tools run or how they are gated.
    pub(super) fn is_parallel_safe_tool_call(&self, call: &ToolCall) -> bool {
        let name = call.name.as_str();
        if name == "ask_user" || name == "show_plan" {
            return false;
        }
        if WRITE_OPERATIONS.contains(&name) {
            return false;
        }
        // create_skill registers tools: concurrent registrations must not race.
        if name == "create_skill" {
            return false;
        }
        // Verification tools drive one editor, and .NET builds one obj/ and bin/.
        if is_unity_editor_exclusive_tool(name) {
            return false;
        }
        if DOTNET_PROJECT_TOOLS.contains(&name) {
            return false;
        }
        // A positive read-only classification is required; unknown is serial.
        self.tool_metadata_by_name
            .borrow()
            .get(name)
            .and_then(|m| m.read_only)
            == Some(true)
    }

    /// One call through the chain. Exactly one result, also when a gate fails.
    async fn execute_single_tool_call(
        self: Rc<Self>,
        call: ToolCall,
        order: usize,
        context: Rc<ToolCallGateContext>,
    ) -> Result<ToolResult, AppError> {
        let id = call.id.clone();
        let name = call.name.clone();
        match start(
            self.clone()
                .run_tool_call_gate_chain(call, order, context.clone()),
        )
        .await
        {
            Ok(result) => Ok(result),
            // The call's tool_use is already in the session, so it must get a result.
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("chatId", context.chat_id.as_str());
                meta.insert("tool", name.as_str());
                meta.insert("error", error.message.as_str());
                js(log()?.error("Tool call gate failed", Some(meta)))?;
                let mut content = JsString::from("Tool execution failed: ");
                content.push(&js(describe_tool_error(Thrown::Error(&JsString::from(
                    error.message.as_str(),
                ))))?);
                Ok(result(&id, content, true))
            }
        }
    }

    async fn run_tool_call_gate_chain(
        self: Rc<Self>,
        call: ToolCall,
        order: usize,
        context: Rc<ToolCallGateContext>,
    ) -> Result<ToolResult, AppError> {
        let chat_id = context.chat_id.as_str();
        let mode = context.mode;
        let options = &context.options;
        let tool_context = &context.tool_context;
        let aborted = || {
            options
                .signal
                .as_ref()
                .is_some_and(sb_rt::AbortSignal::aborted)
        };

        // Gate: cancelled.
        if aborted() {
            return Ok(cancelled_tool_result(call.id.clone()));
        }

        // Gate: the phase's write restriction, applied where the phase is known.
        let phase = options.agent_state.as_ref().map(|state| state.phase);
        if let Some(phase) = phase
            && self.phase_refuses(&call.name, phase)
        {
            let mut meta = Meta::new();
            meta.insert("chatId", chat_id);
            meta.insert("tool", call.name.value());
            meta.insert("phase", phase.as_str());
            meta.insert("at", "gate");
            js(log()?.info("Phase write refused", Some(meta)))?;
            return Ok(phase_write_refusal_result(&call.id, phase));
        }

        let mut active = call;
        // Gate: interactive resolution of plans and questions.
        let resolution = start(self.clone().resolve_interactive_tool_call(
            chat_id.to_owned(),
            active.clone(),
            mode,
            options.task_prompt.clone(),
            options.user_id.clone(),
        ))
        .await?;
        if let Some(resolution) = resolution {
            return Ok(resolution);
        }

        // Gate: clarification loop, counted within one run.
        let ask_user_scope = self.run_scope(chat_id).0;
        let task_prompt = options.task_prompt.clone().filter(|p| !p.is_empty());
        let identity_key = options.identity_key.clone().filter(|k| !k.is_empty());
        if mode == ToolExecutionMode::Interactive
            && active.name == "ask_user"
            && let Some(prompt) = task_prompt
            && let Some(identity_key) = identity_key
            && let Some(state) = options.agent_state.clone()
        {
            const MAX_ASK_USER_BLOCKS: f64 = 2.0;
            let block_count = self
                .ask_user_block_counts
                .borrow()
                .get(&ask_user_scope)
                .copied()
                .unwrap_or(0.0);
            if block_count < MAX_ASK_USER_BLOCKS {
                let intervention = agent(
                    start(self.clone().resolve_ask_user_clarification_intervention(
                        AskUserClarification {
                            chat_id: chat_id.to_owned(),
                            identity_key,
                            tool_call: active.clone(),
                            prompt,
                            state,
                            strategy: options.strategy.clone(),
                            touched_files: options.touched_files.clone(),
                            usage_handler: options.on_usage.clone(),
                        },
                    ))
                    .await,
                )?;
                if intervention.kind.as_str() == "continue" {
                    self.ask_user_block_counts
                        .borrow_mut()
                        .replace(ask_user_scope, block_count + 1.0);
                    let content = intervention.gate.unwrap_or_else(|| {
                        JsString::from("Continue internally without asking the user yet.")
                    });
                    return Ok(result(&active.id, content, false));
                }
                if let Some(input) = intervention.input {
                    active.input = Value::Object(input);
                }
            } else {
                let mut meta = Meta::new();
                meta.insert("chatId", chat_id);
                meta.insert("blockCount", block_count);
                js(log()?.info(
                    "Clarification loop breaker: letting ask_user through after repeated blocks",
                    Some(meta),
                ))?;
            }
            // Reset when ask_user goes through.
            self.ask_user_block_counts
                .borrow_mut()
                .remove(&ask_user_scope);
        }

        // Gate: read-only mode.
        let traits = self
            .tool_metadata_by_name
            .borrow()
            .get(active.name.as_str())
            .map(|m| ReadOnlyToolTraits {
                read_only: m.read_only,
                read_only_inferred: None,
            });
        if !check_read_only_tool_access(&active.name, self.read_only, traits).allowed {
            if let Some(metrics) = &self.metrics {
                metrics.record_tool_blocked();
            }
            return Ok(read_only_stub(&active.name, &active.id));
        }

        // Gate: the tool exists.
        let found = self.tools.borrow().get(active.name.as_str()).cloned();
        let Some(tool) = found else {
            // Only what this turn can call is suggested.
            let writes_allowed = phase.is_none_or(phase_allows_writes);
            let callable: Vec<String> = {
                let metadata = self.tool_metadata_by_name.borrow();
                self.tools
                    .borrow()
                    .keys()
                    .filter(|name| {
                        let meta = metadata.get(*name);
                        if meta.and_then(|m| m.control_plane_only) == Some(true)
                            || meta.and_then(|m| m.available) == Some(false)
                        {
                            return false;
                        }
                        writes_allowed || meta.and_then(|m| m.read_only) != Some(false)
                    })
                    .cloned()
                    .collect()
            };
            return Ok(result(
                &active.id,
                js(unknown_tool_message(&active.name, &callable))?.as_str(),
                true,
            ));
        };

        // Gate: a file_read the vault can answer. A symbol over the cap or a vault outside the
        // session project falls through to the tool, which applies its guards itself.
        if active.name == "file_read"
            && let Some(registry) = &self.vault_registry
            && !tool_context.project_path.is_empty()
        {
            let input = super::interactive_driver::fields_read(&active.input, "path")?;
            let raw_symbol = input.get("symbol");
            let symbol_within_cap =
                !matches!(raw_symbol, Some(Value::String(s)) if s.len() > MAX_SYMBOL_LEN);
            if let Some(Value::String(raw_path)) = input.get("path")
                && symbol_within_cap
            {
                let project = tool_context.project_path.clone();
                let path = raw_path.to_string_lossy();
                let checked = {
                    let project = project.clone();
                    start(async move {
                        validate_path(&project, &path, ValidatePathOptions::default()).await
                    })
                    .await
                };
                let checked = js(checked)?;
                if checked.valid {
                    let vault = registry
                        .resolve_vault_for_path(checked.full_path.clone(), Some(project.clone()))?;
                    if let Some(vault) =
                        vault.filter(|v| is_vault_inside_project(&v.root_path(), &project))
                    {
                        let vault_rel_path = to_vault_relative(vault.as_ref(), &checked.full_path);
                        let read = VaultRead {
                            vault,
                            vault_rel_path,
                            abs_path: checked.full_path,
                            display_path: raw_path.clone(),
                            offset: input
                                .get("offset")
                                .filter(|v| !matches!(v, Value::Undefined))
                                .map(|v| sb_js::number::js_max(1.0, number_of(v))),
                            limit: input
                                .get("limit")
                                .filter(|v| !matches!(v, Value::Undefined))
                                .map(|v| {
                                    sb_js::number::js_min(
                                        FILE_LIMITS.max_lines,
                                        sb_js::number::js_max(1.0, number_of(v)),
                                    )
                                }),
                            symbol: match raw_symbol {
                                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                                _ => None,
                            },
                        };
                        let intercepted = start(vault_file_read(read)).await?;
                        if let Some(intercepted) = intercepted {
                            let metadata = intercepted.metadata.as_ref().map(metadata_object);
                            return Ok(ToolResult {
                                tool_call_id: active.id.clone(),
                                content: intercepted.content,
                                is_error: Some(false),
                                metadata,
                            });
                        }
                    }
                }
            }
        }

        // Gate: the circuit breaker. Named verification tools are exempt: they answer an error
        // when the verification failed, not the tool.
        let (breaker_key, breaker_label) = self.tool_breaker_scope(chat_id);
        let breaker_target = active.input.as_object().and_then(failure_target);
        let tripped =
            self.tool_is_circuit_broken(&breaker_key, &active.name, breaker_target.as_ref(), None);
        if let Some(tripped) = tripped
            && !is_verification_tool_name(&active.name)
        {
            let place = match (&tripped.measured, &breaker_target) {
                (Measured::SameTarget, Some(target)) if !target.is_empty() => {
                    let mut place = JsString::from("on '");
                    place.push(target);
                    place.push_str("'");
                    place
                }
                _ => JsString::from("across different targets"),
            };
            let mut content = JsString::from(format!(
                "Tool '{}' has failed {} consecutive times ",
                active.name,
                sb_js::number::number_to_string(tripped.count),
            ));
            content.push(&place);
            content.push_str(&format!(
                " in this {} and is temporarily disabled: one retry is admitted after {}s. Use a \
                 different approach or tool meanwhile.",
                breaker_label.as_str(),
                sb_js::number::number_to_string((tripped.retry_after_ms / 1000.0).ceil()),
            ));
            return Ok(result(&active.id, content, true));
        }

        // Gate: availability as it is now, the same answer the offering gives.
        let offered = self.tool_offered_now(&active.name);
        let tool_meta = self
            .tool_metadata_by_name
            .borrow()
            .get(active.name.as_str())
            .cloned();
        let live_meta = self
            .live_tool_metadata
            .as_ref()
            .and_then(|live| live.borrow().get(active.name.as_str()).cloned());
        let available = live_meta
            .as_ref()
            .and_then(|m| m.available)
            .or_else(|| tool_meta.as_ref().and_then(|m| m.available));
        if available == Some(false) {
            let reason = if live_meta.as_ref().and_then(|m| m.available) == Some(false) {
                live_meta.and_then(|m| m.availability_reason)
            } else {
                tool_meta.and_then(|m| m.availability_reason)
            };
            let content = reason
                .filter(|r| !r.is_empty())
                .or_else(|| offered.reason.filter(|r| !r.is_empty()))
                .unwrap_or_else(|| format!("Tool '{}' is currently unavailable.", active.name));
            return Ok(result(&active.id, content.as_str(), true));
        }

        // Gate: the execution policy.
        let policy = self.resolve_tool_execution_policy(
            chat_id,
            &active.name,
            mode,
            options.user_id.as_deref(),
        )?;
        let mut meta = Meta::new();
        meta.insert("chatId", chat_id);
        meta.insert("tool", active.name.as_str());
        meta.insert("mode", policy.mode.as_str());
        meta.insert("reason", policy.reason);
        meta.insert(
            "hardBlockers",
            policy
                .hard_blockers
                .iter()
                .map(|b| b.as_str().to_owned())
                .collect::<Vec<String>>(),
        );
        js(log()?.debug("Resolved tool execution policy", Some(meta)))?;
        if policy.mode.as_str() == "blocked" {
            if policy
                .hard_blockers
                .iter()
                .any(|b| b.as_str() == "read_only_mode")
            {
                return Ok(read_only_stub(&active.name, &active.id));
            }
            let is_write = self.is_write_operation(&active.name);
            let block = self
                .interaction_policy
                .0
                .borrow()
                .get_write_block(chat_id, is_write);
            if let Some(block) = block {
                let content = format!(
                    "Plan approval is still required before '{}' can run. Reason: {}. Revise or \
                     reshow the plan, or wait for the user to approve it first.",
                    active.name, block.reason
                );
                return Ok(result(&active.id, content.as_str(), true));
            }
            return Ok(result(&active.id, policy.reason, true));
        }

        // Learned warnings: shown to the model on the result it reads.
        let mut learned_warnings: Vec<JsString> = Vec::new();
        if let (Some(engine), Some(retriever)) =
            (&self.intervention_engine, &self.instinct_retriever)
        {
            let scan: Result<(), AppError> = async {
                let matching = retriever.get_matched_instincts(
                    JsString::from(active.name.as_str()),
                    None,
                    None,
                );
                let relevant =
                    start(async move { matching.await.map_err(|e| AppError::new(e.to_string())) })
                        .await?;
                if !relevant.is_empty() {
                    let intervention = engine.evaluate(&active.name, &relevant);
                    for matched in intervention
                        .matches
                        .iter()
                        .filter(|m| m.tier == Some(InterventionTier::Warn))
                    {
                        let Some(source) = relevant
                            .iter()
                            .find(|i| i.id.as_str() == matched.instinct_id)
                        else {
                            continue;
                        };
                        let mut stored = source.name.clone();
                        stored.push_str(": ");
                        stored.push(&source.action);
                        let clean = js(sanitize_prompt_injection(stored))?;
                        learned_warnings.push(cap_learned_text(&clean, 300.0));
                        self.note_run_warning(
                            chat_id,
                            RunWarning {
                                instinct_id: matched.instinct_id.clone(),
                                tool_name: active.name.to_string(),
                                name: source.name.clone(),
                                seed: source.seed == Some(true),
                            },
                        );
                        engine
                            .log_intervention(
                                &matched.instinct_id,
                                &active.name,
                                "warn",
                                "applied",
                                None,
                            )
                            .map_err(|e| AppError::new(e.to_string()))?;
                        yield_now().await;
                    }
                    if intervention.action == InterventionAction::AutoApply {
                        for matched in intervention
                            .matches
                            .iter()
                            .filter(|m| m.tier == Some(InterventionTier::Auto))
                        {
                            engine
                                .log_intervention(
                                    &matched.instinct_id,
                                    &active.name,
                                    "auto",
                                    "applied",
                                    None,
                                )
                                .map_err(|e| AppError::new(e.to_string()))?;
                            yield_now().await;
                        }
                    }
                }
                Ok(())
            }
            .await;
            if let Err(error) = scan {
                let mut meta = Meta::new();
                meta.insert("error", error.message.as_str());
                js(log()?.debug("Intervention evaluation skipped", Some(meta)))?;
            }
        }

        let mut meta = Meta::new();
        meta.insert("chatId", chat_id);
        meta.insert("tool", active.name.as_str());
        meta.insert("input", active.input.clone());
        js(log()?.debug("Executing tool", Some(meta)))?;

        // Gate: review of the write, then the judge of a chat request's writes.
        let mut ruling = None;
        if self.is_write_operation(&active.name) {
            if matches!(policy.mode.as_str(), "self_managed" | "user_confirm") {
                let review = start(self.clone().review_self_managed_write_operation(
                    chat_id.to_owned(),
                    active.name.to_string(),
                    active.input.clone(),
                    mode,
                    options.clone(),
                ))
                .await?;
                if !review.approved {
                    return self.build_self_managed_write_rejection(
                        &active.id,
                        &active.name,
                        mode,
                        review
                            .reason
                            .as_deref()
                            .unwrap_or("operation did not pass local safety review"),
                    );
                }
            }
            let this = self.clone();
            let host = agent(self.chat_write_host())?;
            let call = ChatWriteCall {
                mode: super::mode_name(mode).to_owned(),
                chat_id: chat_id.to_owned(),
                user_id: options.user_id.clone(),
                run_id: self
                    .get_task_execution_context()
                    .and_then(|c| c.task_run_id.clone()),
                tool_category: self
                    .tools
                    .borrow()
                    .get(active.name.as_str())
                    .and_then(|t| t.metadata())
                    .map(|m| m.category.as_str().to_owned()),
                tool_name: active.name.to_string(),
                input: active.input.clone(),
                dispatched: self.dispatched_operations(&active.name, &active.input)?,
                signal: options.signal.clone(),
                project_path: tool_context.project_path.clone(),
                host,
                is_write: Rc::new(move |name: &str| this.is_write_operation(name)),
            };
            ruling = start(rule_on_chat_write(call)).await?;
            if ruling.is_some() {
                // An answered or expired question is not a hung run.
                self.fire_liveness();
            }
            if let Some(refusal) = ruling.as_ref().and_then(|r| r.refusal) {
                return Ok(result(&active.id, refusal, false));
            }
        }

        // Gate: cancelled while a confirmation or a review waited.
        if aborted() {
            return Ok(cancelled_tool_result(active.id.clone()));
        }

        let tool_start = date_now();
        let substep_id = format!("{}-{order}", active.name);
        let emit_substep = |status: SubstepStatus| {
            let bus = self.workspace_bus.borrow().clone();
            if let (Some(goal), Some(bus)) = (&context.goal_context, bus) {
                bus.emit(&WorkspaceEvent::MonitorSubstep(MonitorSubstep {
                    root_id: goal.root_id.clone(),
                    node_id: goal.node_id.clone(),
                    substep: Substep {
                        id: substep_id.clone(),
                        label: JsString::from(active.name.as_str()),
                        status,
                        order: (order + 1) as f64,
                        files: None,
                    },
                }));
            }
        };
        emit_substep(SubstepStatus::Active);

        let ran = async {
            let input = active.input.clone();
            let invoke = {
                let tool = tool.clone();
                let name = active.name.to_string();
                let tool_context = tool_context.clone();
                let chat_id = chat_id.to_owned();
                move || -> Task<Result<ToolExecutionResult, AppError>> {
                    Self::invoke_tool(tool, name, input, tool_context, chat_id)
                }
            };
            let outcome = if let Some(registry) = &self.capability_registry {
                let requires_bridge = self
                    .tool_metadata_by_name
                    .borrow()
                    .get(active.name.as_str())
                    .and_then(|m| m.requires_bridge);
                let capability_id = capability_for_tool(Some(&ToolCapabilityMeta {
                    requires_bridge,
                    category: None,
                }));
                let adapter = self
                    .capability_adapters
                    .as_ref()
                    .and_then(|a| a.get(capability_id))
                    .cloned();
                let guarded = guard_execute(GuardExecuteParams {
                    registry,
                    capability_id,
                    adapter: adapter.as_deref(),
                    emit_heartbeat: None,
                    run: Box::new(invoke),
                    cancel_reason: None,
                })
                .await?;
                match guarded {
                    GuardExecuteResult::Blocked(blocked) => {
                        // Blocked is no progress and no tool error.
                        emit_substep(SubstepStatus::Skipped);
                        let content =
                            js(sanitize_tool_result(&format_blocked(&blocked), None, None))?;
                        return Ok(result(&active.id, content, true));
                    }
                    GuardExecuteResult::Ok(value) => value,
                }
            } else {
                invoke().await?
            };
            let duration = date_now() - tool_start;
            // A tool just ran: this task is not hung, whatever the outcome.
            self.fire_liveness();
            notify_task_liveness(chat_id);
            let is_error = outcome.is_error.unwrap_or(false);
            if let Some(metrics) = &self.metrics {
                let message = is_error.then(|| preview(&outcome.content, 200));
                js(metrics.record_tool_call(&active.name, duration, !is_error, message.as_ref()))?;
            }
            // The outcome is logged, not only the attempt.
            let mut meta = Meta::new();
            meta.insert("chatId", chat_id);
            meta.insert("tool", active.name.as_str());
            meta.insert("durationMs", duration);
            meta.insert("isError", is_error);
            let max = if is_error {
                TOOL_FAILURE_LOG_PREVIEW
            } else {
                TOOL_RESULT_LOG_PREVIEW
            };
            meta.insert("resultPreview", preview(&outcome.content, max));
            js(log()?.info("Tool executed", Some(meta)))?;
            match ruling.as_ref().and_then(|r| r.ran.clone()) {
                Some(ran) => start(ran(!is_error)).await?,
                None => yield_now().await,
            }
            if !is_error && self.vault_registry.is_some() {
                start(
                    self.clone()
                        .maybe_fire_vault_write_hook(active.name.to_string(), active.input.clone()),
                )
                .await?;
            }
            if !is_error && active.name != "ask_user" {
                self.ask_user_block_counts
                    .borrow_mut()
                    .remove(&ask_user_scope);
            }
            emit_substep(if is_error {
                SubstepStatus::Skipped
            } else {
                SubstepStatus::Done
            });

            // A verdict is not a tool failure and does not count toward the breaker.
            let failed = is_error
                && !js(tool_reports_verdict(
                    &active.name,
                    active.input.as_object(),
                    Some(VerdictResult {
                        is_error: outcome.is_error,
                        content: Some(&Value::String(outcome.content.clone())),
                        metadata: outcome.metadata.as_ref().map(metadata_object).as_ref(),
                    }),
                ))?;
            self.track_tool_error(&breaker_key, &active.name, failed, breaker_target.as_ref());

            // Archived from the result as the tool returned it, before truncation.
            let archived_failure = if is_error {
                self.archive_failure(&active, chat_id, outcome.content.clone())?
            } else {
                None
            };
            js(model_facing_result(
                &active.id,
                &active.name,
                &outcome,
                &ResultNotes {
                    learned_warnings: std::mem::take(&mut learned_warnings),
                    archived_failure,
                },
            ))
        }
        .await;

        match ran {
            Ok(result) => Ok(result),
            Err(error) => {
                if let Some(metrics) = &self.metrics {
                    let message = preview(&JsString::from(error.message.as_str()), 200);
                    js(metrics.record_tool_call(
                        &active.name,
                        date_now() - tool_start,
                        false,
                        Some(&message),
                    ))?;
                }
                let mut meta = Meta::new();
                meta.insert("chatId", chat_id);
                meta.insert("tool", active.name.as_str());
                meta.insert("error", error.message.as_str());
                js(log()?.error("Tool execution error", Some(meta)))?;
                emit_substep(SubstepStatus::Skipped);
                self.track_tool_error(&breaker_key, &active.name, true, breaker_target.as_ref());
                // A thrown error is a failure too: the whole message is kept on disk.
                let archived =
                    self.archive_failure(&active, chat_id, JsString::from(error.message.as_str()))?;
                let mut content = JsString::from("Tool execution failed: ");
                content.push(&js(describe_tool_error(Thrown::Error(&JsString::from(
                    error.message.as_str(),
                ))))?);
                let mut failed = result(&active.id, content, true);
                failed.metadata = archived.filter(|a| !a.is_empty()).map(|a| {
                    let mut metadata = Object::new();
                    metadata.insert("archivedFailure", Value::String(a));
                    metadata
                });
                Ok(failed)
            }
        }
    }

    /// `tool.execute(input, context)`: a synthesized chain maps from the value the model sent.
    async fn execute_tool(
        tool: Rc<dyn ITool>,
        name: &str,
        input: Value,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if let Some(chain) = Self::chain_dispatch_tool(tool.as_ref()) {
            return chain.execute_given(input, context).await;
        }
        if !matches!(input, Value::Object(_))
            && let Some(answer) = tool.execute_raw(&input, &context)
        {
            return answer.await;
        }
        if let Some(error) = refused_null_input(name, &input, &context) {
            return Err(error);
        }
        tool.execute(input_object(&input), context).await
    }

    /// The tool itself, under the one editor lock where the tool drives the editor.
    fn invoke_tool(
        tool: Rc<dyn ITool>,
        name: String,
        input: Value,
        context: ToolContext,
        chat_id: String,
    ) -> Task<Result<ToolExecutionResult, AppError>> {
        if !is_unity_editor_exclusive_tool(&name) {
            return start(async move { Self::execute_tool(tool, &name, input, context).await });
        }
        let waited = name.clone();
        let waited_name = name.clone();
        start(with_unity_editor_lock(
            name,
            move || async move { Self::execute_tool(tool, &waited_name, input, context).await },
            Some(Box::new(move |wait| {
                let _ = log_unity_editor_wait(&waited, &chat_id, &wait);
            })),
        ))
    }

    fn archive_failure(
        &self,
        call: &ToolCall,
        chat_id: &str,
        content: JsString,
    ) -> Result<Option<JsString>, AppError> {
        let archived = js(archive_tool_failure(
            &ArchivedToolFailure {
                tool: call.name.to_string(),
                chat_id: chat_id.to_owned(),
                input: Some(call.input.clone()),
                content,
                at: None,
            },
            &tool_failure_archive_root(&self.env),
        ))?;
        Ok(archived.map(JsString::from))
    }

    pub(crate) fn fire_liveness(&self) {
        let on_liveness = self.on_liveness.borrow().clone();
        if let Some(on_liveness) = on_liveness {
            on_liveness();
        }
    }

    /// Whether a call of `tool_name` made in `phase` is refused: a write in a phase that does
    /// not write.
    pub(crate) fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool {
        !phase_allows_writes(phase)
            && self.is_write_operation(tool_name)
            && !SELF_IMPROVEMENT_TOOLS.contains(&tool_name)
    }

    /// Whether a tool call can change the project.
    pub(crate) fn is_write_operation(&self, tool_name: &str) -> bool {
        if WRITE_OPERATIONS.contains(&tool_name) {
            return true;
        }
        // A batch dispatch tool is a write by construction, and so is a synthesized chain.
        if BATCH_DISPATCH_TOOLS.contains(&tool_name) {
            return true;
        }
        if self
            .tools
            .borrow()
            .get(tool_name)
            .is_some_and(|tool| Self::chain_dispatch_tool(tool.as_ref()).is_some())
        {
            return true;
        }
        // Registration is where the rest is decided.
        self.tool_metadata_by_name
            .borrow()
            .get(tool_name)
            .and_then(|m| m.read_only)
            == Some(false)
    }

    /// `isChainDispatchTool(tool)`: the tool as a synthesized chain, when it is one.
    pub(super) fn chain_dispatch_tool(tool: &dyn ITool) -> Option<&CompositeTool> {
        tool.as_chain()?.as_any().downcast_ref::<CompositeTool>()
    }
}

#[cfg(test)]
mod tests {
    use super::{Value, number_of};

    /// Each expected value is what `Number(..)` gives in Node.
    #[test]
    fn an_argument_counts_as_number_does() {
        let cases = [
            ("7", 7.0),
            ("\" 7 \"", 7.0),
            ("true", 1.0),
            ("null", 0.0),
            ("[]", 0.0),
            ("[null]", 0.0),
            ("[7]", 7.0),
            ("[[\"7\"]]", 7.0),
            ("[true]", f64::NAN),
            ("[[false]]", f64::NAN),
            ("[1,2]", f64::NAN),
            ("{}", f64::NAN),
        ];
        for (text, expected) in cases {
            let value: Value = sb_js::json::parse(text).unwrap();
            assert_eq!(
                number_of(&value).to_bits(),
                f64::to_bits(expected),
                "{text}"
            );
        }
    }
}

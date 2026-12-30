//! The interactive driver: which calls are resolved without the person, the execution policy of a
//! call, the review of a write the run manages itself, and the progress signals of a tool batch.

use sb_contracts::agent_core::routing::routing_types::{ExecutionTrace, PhaseOutcome};
use sb_contracts::learning::types::TrajectoryReplayContext;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_prompt::PromptError;
use sb_prompt::agents::orchestrator_trajectory_replay::{
    ExecutionRecords, TrajectoryReplayDeps, TrajectoryReplayParams, build_trajectory_replay_context,
};
use sb_rt::{start, yield_now};
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, supports_interactivity};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::tasks::types::{TaskProgressKind, TaskProgressSignal, TaskProgressUpdate};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::review::{
    ReviewShellOptions, review_shell_command_with_provider,
};
use sb_engine::agent_core::engine::setup::run_context::progress_language;
use sb_goals::tasks::progress_signals::{ProgressLanguage, build_task_progress_summary};
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{DepthGuard, JsError, JsString, template_string};
use sb_prompt::agents::orchestrator_text_utils::identity::resolve_identity_key;
use sb_security::security::dm_policy::{DestructiveShellFlag, destructive_shell_flag};
use sb_security::security::path_guard::project_relative_target;
use sb_turn::agents::orchestrator_interaction_policy::{
    ExecutionReviewMode, InteractionReviewMode, ResolveExecutionPolicyInput,
    ResolvedExecutionPolicy, format_requested_plan, normalize_interactive_text,
    normalize_shell_command_for_review, resolve_execution_policy, review_autonomous_plan,
    review_autonomous_question,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};
use sb_verify::agents::autonomy::batch_write_gate::{
    BATCH_DISPATCH_TOOLS, BatchOperation, BatchParse, ChainDispatchTool, ChainJudge,
    parse_batch_operations, parse_chain_operations,
};
use sb_verify::agents::autonomy::constants::{
    MUTATION_TOOLS, extract_file_path, is_verification_tool_name,
};
use sb_verify::agents::autonomy::user_explicitly_asked_for_plan;
use sb_workspace::agents::orchestrator::find_module_twin;

use super::{Orchestrator, SelfManagedWriteReview};

fn js<T>(result: Result<T, JsError>) -> Result<T, AppError> {
    result.map_err(|e| AppError::new(e.to_string()))
}

fn matches(pattern: &str, flags: &str, text: &str) -> Result<bool, AppError> {
    let mut pattern = js(RegExp::new(JsString::from(pattern).units(), flags))?;
    js(pattern.try_test(JsString::from(text).units()))
}

fn refused(reason: impl Into<String>) -> SelfManagedWriteReview {
    SelfManagedWriteReview {
        approved: false,
        reason: Some(reason.into()),
    }
}

const APPROVED: SelfManagedWriteReview = SelfManagedWriteReview {
    approved: true,
    reason: None,
};

fn tool_result(id: &Value, content: impl Into<JsString>, is_error: Option<bool>) -> ToolResult {
    ToolResult {
        tool_call_id: id.clone(),
        content: content.into(),
        is_error,
        metadata: None,
    }
}

impl Orchestrator {
    fn is_self_managed_interactive_mode(
        &self,
        chat_id: &str,
        mode: ToolExecutionMode,
        user_id: Option<&str>,
    ) -> bool {
        mode != ToolExecutionMode::Interactive
            || self.dm_policy.is_autonomous_active(chat_id, user_id)
    }

    pub(super) fn resolve_tool_execution_policy(
        &self,
        chat_id: &str,
        tool_name: &str,
        mode: ToolExecutionMode,
        user_id: Option<&str>,
    ) -> Result<ResolvedExecutionPolicy, AppError> {
        let autonomous_active = self.dm_policy.is_autonomous_active(chat_id, user_id);
        let is_write_operation = self.is_write_operation(tool_name);
        let gate_is_write = self.is_write_operation(tool_name);
        let has_plan_review_gate = self
            .interaction_policy
            .0
            .borrow()
            .get_write_block(chat_id, gate_is_write)
            .is_some();
        Ok(resolve_execution_policy(ResolveExecutionPolicyInput {
            execution_mode: match mode {
                ToolExecutionMode::Interactive => ExecutionReviewMode::Interactive,
                ToolExecutionMode::Background => ExecutionReviewMode::Background,
                ToolExecutionMode::Delegated => ExecutionReviewMode::Delegated,
            },
            autonomous_active,
            is_write_operation,
            require_confirmation: self.require_confirmation,
            read_only: self.read_only,
            has_plan_review_gate,
        }))
    }

    pub(crate) fn normalize_interactive_text(&self, value: &Value) -> JsString {
        // A value `String()` cannot render has no text.
        normalize_interactive_text(Some(value)).unwrap_or_default()
    }

    /// Who may approve a plan parked now: the identity of the run that asked for it.
    fn resolve_plan_requester_key(
        &self,
        chat_id: &str,
        user_id: Option<&str>,
    ) -> Result<String, AppError> {
        let scoped = self.get_task_execution_context();
        let same = scoped.as_ref().filter(|c| c.chat_id == chat_id);
        if let Some(key) = same
            .and_then(|c| c.identity_key.clone())
            .filter(|k| !k.is_empty())
        {
            return Ok(key);
        }
        resolve_identity_key(
            chat_id,
            user_id,
            same.and_then(|c| c.conversation_id.as_deref()),
            self.user_profile_store
                .as_deref()
                .map(|store| store as &dyn sb_prompt::agents::orchestrator_text_utils::identity::IdentityLinkResolver),
            None,
        )
        .map_err(|e| AppError::new(e.to_string()))
    }

    /// The answer of a plan or a question that does not reach the person as a tool; `None` where
    /// the call goes on down the chain.
    pub(super) async fn resolve_interactive_tool_call(
        self: Rc<Self>,
        chat_id: String,
        call: ToolCall,
        mode: ToolExecutionMode,
        task_prompt: Option<JsString>,
        user_id: Option<String>,
    ) -> Result<Option<ToolResult>, AppError> {
        let interaction_mode = if mode == ToolExecutionMode::Interactive {
            InteractionReviewMode::Interactive
        } else {
            InteractionReviewMode::Background
        };
        let id = &call.id;
        if call.name == "show_plan" {
            let explicit = match task_prompt.filter(|p| !p.is_empty()) {
                Some(prompt) => js(user_explicitly_asked_for_plan(&prompt))?,
                None => false,
            };
            let input = &fields_read(&call.input, "summary")?;
            if !explicit {
                let review = js(review_autonomous_plan(input, interaction_mode))?;
                return Ok(Some(tool_result(id, review.content, review.is_error)));
            }
            let plan_text = js(format_requested_plan(input))?.filter(|t| !t.is_empty());
            let requested_by = self.resolve_plan_requester_key(&chat_id, user_id.as_deref())?;
            let reason = JsString::from("user explicitly asked to review a plan first");
            let Some(plan_text) = plan_text else {
                self.interaction_policy.0.borrow_mut().require_plan_review(
                    &chat_id,
                    &reason,
                    None,
                    &requested_by,
                );
                return Ok(Some(tool_result(
                    id,
                    "Plan request could not be satisfied because the proposed plan is incomplete. \
                     Provide a concrete summary and actionable steps before asking the user to \
                     review it. Do not execute write-capable actions until the plan is reviewed.",
                    Some(true),
                )));
            };
            self.interaction_policy.0.borrow_mut().require_plan_review(
                &chat_id,
                &reason,
                Some(&plan_text),
                &requested_by,
            );

            let channel: Rc<dyn Channel> = self.channel.clone();
            if mode == ToolExecutionMode::Interactive
                && supports_interactivity(Some(channel.as_ref())).is_some()
            {
                let request = ConfirmationRequest {
                    chat_id: chat_id.clone(),
                    user_id: user_id.clone(),
                    question: plan_text,
                    options: ["Approve", "Modify", "Reject"]
                        .into_iter()
                        .map(JsString::from)
                        .collect(),
                    details: Some(JsString::from(
                        "User explicitly asked to review the plan before execution.",
                    )),
                };
                let response = sb_rt::start(async move {
                    match supports_interactivity(Some(channel.as_ref())) {
                        Some(interactive) => interactive.request_confirmation(request).await,
                        None => Err(AppError::new("the channel is not interactive")),
                    }
                })
                .await?;
                if response == "timeout" {
                    return Ok(Some(tool_result(
                        id,
                        "User did not respond to the requested plan review. Wait for their \
                         decision before proceeding with write-capable actions.",
                        Some(true),
                    )));
                }
                if response == "Approve" {
                    self.interaction_policy.0.borrow_mut().clear(&chat_id);
                    return Ok(Some(tool_result(
                        id,
                        "Plan approved by user. Proceed with execution.",
                        None,
                    )));
                }
                let rejected = response == "Reject";
                let content = if rejected {
                    JsString::from(
                        "Plan rejected by user. Revise the approach or ask one focused follow-up \
                         question only if a real decision blocker remains. Do not execute \
                         write-capable actions until the revised plan is approved.",
                    )
                } else {
                    let mut content = JsString::from("User requested plan changes: \"");
                    content.push(&response);
                    content.push_str(
                        "\". Revise the plan accordingly and show it again before proceeding. Do \
                         not execute write-capable actions until the revised plan is approved.",
                    );
                    content
                };
                return Ok(Some(tool_result(id, content, Some(rejected))));
            }

            return Ok(Some(tool_result(
                id,
                "User explicitly asked to review the plan before execution. Present the plan in \
                 your next user-facing response and wait for approval or revision before any \
                 write-capable actions.",
                Some(true),
            )));
        }

        if !self.is_self_managed_interactive_mode(&chat_id, mode, user_id.as_deref()) {
            return Ok(None);
        }
        if call.name == "ask_user" {
            let input = &fields_read(&call.input, "question")?;
            let review = js(review_autonomous_question(input, interaction_mode))?;
            return Ok(Some(tool_result(id, review.content, review.is_error)));
        }
        Ok(None)
    }

    /// The local conformance review of a write. It boxes itself: a batch reviews each of its
    /// operations with it.
    pub(super) fn review_self_managed_write_operation(
        self: Rc<Self>,
        chat_id: String,
        tool_name: String,
        input: Value,
        mode: ToolExecutionMode,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<SelfManagedWriteReview, AppError>> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.review_self_managed_write.clone() {
            hook();
            return Box::pin(async {
                Ok(SelfManagedWriteReview {
                    approved: true,
                    reason: None,
                })
            });
        }
        Box::pin(async move {
            let empty = Object::new();
            let fields = input.as_object().unwrap_or(&empty);
            let text = |name: &str| {
                self.normalize_interactive_text(fields.get(name).unwrap_or(&Value::Undefined))
            };
            // What decides the review is what a tool dispatches, not what it is called.
            if let Some(chain) = self.chain_operations(&tool_name, fields)? {
                return match chain {
                    BatchParse::Unreviewable { reason } => Ok(refused(format!(
                        "chain cannot be reviewed: {reason}; run its steps as separate calls"
                    ))),
                    BatchParse::Ok { operations } => {
                        self.clone()
                            .review_batched_operations(chat_id, operations, mode, options)
                            .await
                    }
                };
            }
            match tool_name.as_str() {
                "shell_exec" => {
                    fields_read(&input, "command")?;
                    // The command as it will run, newlines included.
                    let command = js(normalize_shell_command_for_review(fields.get("command")))?;
                    if command.is_empty() {
                        return Ok(refused("shell command is missing"));
                    }
                    let command = command.to_string_lossy();
                    // A destructive act is refused outright; an execution shape goes to the
                    // reviewer.
                    if js(destructive_shell_flag(&command, None))?
                        == Some(DestructiveShellFlag::Action)
                    {
                        return Ok(refused("shell command looks destructive"));
                    }
                    let project_path = self.run_root(&options);
                    self.clone()
                        .review_shell_command(
                            chat_id,
                            command,
                            mode,
                            options,
                            project_path,
                            fields.clone(),
                        )
                        .await
                }
                "file_rename" => {
                    fields_read(&input, "old_path")?;
                    let old_path = text("old_path");
                    let new_path = text("new_path");
                    if old_path.is_empty() || new_path.is_empty() {
                        return Ok(refused(
                            "rename operation is missing a source or destination path",
                        ));
                    }
                    // A rename is a write at its destination.
                    Ok(
                        match self
                            .framework_paths_violation(&new_path.to_string_lossy(), &options)?
                        {
                            Some(violation) => refused(violation),
                            None => APPROVED,
                        },
                    )
                }
                "git_commit" => {
                    fields_read(&input, "message")?;
                    Ok(if text("message").len() < 3 {
                        refused("git commit message is too short")
                    } else {
                        APPROVED
                    })
                }
                "file_write"
                | "file_create"
                | "file_edit"
                | "file_delete"
                | "file_delete_directory" => {
                    fields_read(&input, "path")?;
                    let path = text("path");
                    if path.is_empty() {
                        return Ok(refused("target path is missing"));
                    }
                    if tool_name != "file_delete"
                        && tool_name != "file_delete_directory"
                        && let Some(violation) =
                            self.framework_paths_violation(&path.to_string_lossy(), &options)?
                    {
                        return Ok(refused(violation));
                    }
                    Ok(APPROVED)
                }
                "batch_execute" => match self.batch_operations(&input)? {
                    BatchParse::Unreviewable { reason } => {
                        Ok(refused(format!("batch cannot be reviewed: {reason}")))
                    }
                    BatchParse::Ok { operations } => {
                        self.clone()
                            .review_batched_operations(chat_id, operations, mode, options)
                            .await
                    }
                },
                _ => Ok(APPROVED),
            }
        })
    }

    /// The root the tools of this call resolve against.
    fn run_root(&self, options: &ToolExecutionOptions) -> String {
        options
            .project_path_override
            .clone()
            .or_else(|| {
                options
                    .workspace_lease
                    .as_ref()
                    .map(|lease| lease.path().to_owned())
            })
            .unwrap_or_else(|| self.project_path.clone())
    }

    async fn review_shell_command(
        self: Rc<Self>,
        chat_id: String,
        command: String,
        mode: ToolExecutionMode,
        options: ToolExecutionOptions,
        project_path: String,
        input: Object,
    ) -> Result<SelfManagedWriteReview, AppError> {
        let review_options = ReviewShellOptions {
            user_id: options.user_id.clone(),
            task_prompt: options.task_prompt.clone(),
            session_messages: options
                .session_messages
                .as_ref()
                .map(|session| session.borrow().messages.clone()),
            on_usage: options.on_usage.clone(),
            project_path: Some(project_path),
            source_project_path: Some(self.source_project_path.clone()),
        };
        let deps = Rc::new(super::EngineShell(self.clone()));
        let review = super::returned(review_shell_command_with_provider(
            deps,
            chat_id,
            command,
            mode,
            review_options,
            input,
        ))
        .await?;
        Ok(SelfManagedWriteReview {
            approved: review.approved,
            reason: match &review.reason {
                None | Some(Value::Undefined | Value::Null) => None,
                Some(Value::String(text)) => Some(text.to_string_lossy()),
                Some(other) => Some(js(template_string(other, &mut DepthGuard::new(1000)))?),
            },
        })
    }

    /// The `frameworkPathsOnly` wall: why `path` would put game code outside the module layout.
    fn framework_paths_violation(
        &self,
        path: &str,
        options: &ToolExecutionOptions,
    ) -> Result<Option<String>, AppError> {
        if self.conformance_framework_paths_only == Some(false) {
            return Ok(None);
        }
        // Judged where the write lands, not by its spelling.
        let root = self.run_root(options);
        let Some(normalized) = project_relative_target(&root, path) else {
            return Ok(None);
        };
        let loose = matches(r"\.cs$", "i", &normalized)?
            && matches(r"^assets\/", "i", &normalized)?
            && !matches(
                r"^assets\/(modules|editor|tests|plugins)\/",
                "i",
                &normalized,
            )?;
        if !loose {
            return Ok(None);
        }
        let way_out = match find_module_twin(&root, &normalized).filter(|t| !t.is_empty()) {
            Some(twin) => format!(
                " {normalized} is a loose duplicate of {twin}: edit the module copy, and delete \
                 the loose one with file_delete (deletes are not walled, and a commit applies the \
                 deletion of the system's own file)."
            ),
            None => {
                " Create or extend the owning module and put the script there; if a loose copy \
                     must go, file_delete is not walled."
                    .to_owned()
            }
        };
        Ok(Some(format!(
            "Strada conformance (frameworkPathsOnly): compilable game code belongs under \
             Assets/Modules/<Name>Module/ (the Strada.Core module pattern — config + DI + \
             systems), Assets/Editor/, Assets/Tests/ or Assets/Plugins/. Do not write loose \
             scripts elsewhere under Assets/.{way_out}"
        )))
    }

    /// What a dispatching tool would run; `None` for a tool that runs only itself.
    pub(super) fn dispatched_operations(
        &self,
        tool_name: &str,
        input: &Value,
    ) -> Result<Option<BatchParse>, AppError> {
        if BATCH_DISPATCH_TOOLS.contains(&tool_name) {
            return Ok(Some(self.batch_operations(input)?));
        }
        let empty = Object::new();
        self.chain_operations(tool_name, input.as_object().unwrap_or(&empty))
    }

    /// A batch's operations, with a dispatcher among them refused as a nested batch is.
    fn batch_operations(&self, input: &Value) -> Result<BatchParse, AppError> {
        let dispatches = |name: &str| self.dispatches_in_turn(name);
        let input = fields_read(input, "operations")?;
        Ok(self.held_operations_only(
            parse_batch_operations(&input, Some(&dispatches)),
            |index, tool| format!("operation {index} names {tool}"),
        ))
    }

    /// A synthesized chain's plan, read the way a batch is.
    fn chain_operations(
        &self,
        tool_name: &str,
        input: &Object,
    ) -> Result<Option<BatchParse>, AppError> {
        struct Judge<'a>(&'a Orchestrator);
        impl ChainJudge for Judge<'_> {
            fn is_write(&self, tool: &str) -> bool {
                self.0.is_write_operation(tool)
            }
            fn dispatches(&self, tool: &str) -> bool {
                self.0.dispatches_in_turn(tool)
            }
        }
        let Some(tool) = self.tools.borrow().get(tool_name).cloned() else {
            return Ok(None);
        };
        let Some(chain) = Self::chain_dispatch_tool(tool.as_ref()) else {
            return Ok(None);
        };
        let parsed = parse_chain_operations(&chain.planned_operations(input), &Judge(self));
        Ok(Some(self.held_operations_only(parsed, |index, step| {
            format!("step {} runs {step}", index + 1)
        })))
    }

    /// Refuses an operation naming a tool this orchestrator does not hold: what this run cannot
    /// call directly it does not reach through a dispatcher either.
    fn held_operations_only(
        &self,
        parsed: BatchParse,
        describe: impl Fn(usize, &str) -> String,
    ) -> BatchParse {
        let BatchParse::Ok { operations } = &parsed else {
            return parsed;
        };
        let tools = self.tools.borrow();
        match operations
            .iter()
            .enumerate()
            .find(|(_, op)| !tools.contains_key(&op.tool))
        {
            None => parsed,
            Some((index, op)) => BatchParse::Unreviewable {
                reason: format!(
                    "{}, which this run does not have",
                    describe(index, &op.tool)
                ),
            },
        }
    }

    /// Whether a tool dispatches tools of its own: one dispatcher inside another is refused.
    fn dispatches_in_turn(&self, tool_name: &str) -> bool {
        BATCH_DISPATCH_TOOLS.contains(&tool_name)
            || self
                .tools
                .borrow()
                .get(tool_name)
                .is_some_and(|tool| Self::chain_dispatch_tool(tool.as_ref()).is_some())
    }

    /// The direct-call rules applied to each operation: one refusal refuses the batch.
    async fn review_batched_operations(
        self: Rc<Self>,
        chat_id: String,
        operations: Vec<BatchOperation>,
        mode: ToolExecutionMode,
        options: ToolExecutionOptions,
    ) -> Result<SelfManagedWriteReview, AppError> {
        for operation in operations {
            // Reads inside a batch are as free as reads outside one.
            if !self.is_write_operation(&operation.tool) {
                continue;
            }
            let review = sb_rt::start(self.clone().review_self_managed_write_operation(
                chat_id.clone(),
                operation.tool.clone(),
                Value::Object(operation.input),
                mode,
                options.clone(),
            ))
            .await?;
            if !review.approved {
                return Ok(refused(format!(
                    "batched {} was refused: {}",
                    operation.tool,
                    review.reason.as_deref().unwrap_or("no reason given")
                )));
            }
        }
        Ok(APPROVED)
    }

    pub(super) fn build_self_managed_write_rejection(
        &self,
        call_id: &Value,
        tool_name: &str,
        mode: ToolExecutionMode,
        reason: &str,
    ) -> Result<ToolResult, AppError> {
        // A rejection that names no alternative sends the run back to the same shape.
        let guidance = if matches(r"python\d?\s+-c\b|node\s+-e\b|perl\s+-e\b", "i", reason)? {
            " Inline interpreters are always refused in this mode. Do the same work with the file \
             tools: file_read to inspect, file_write to create or replace, file_edit for targeted \
             changes."
        } else {
            " Choose a safer bounded operation and continue without waiting for user approval."
        };
        Ok(tool_result(
            call_id,
            format!(
                "Self-managed write review rejected ({} mode) for '{tool_name}': {reason}.{guidance}",
                super::mode_name(mode)
            )
            .as_str(),
            Some(true),
        ))
    }

    pub(crate) fn build_structured_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        mut signal: TaskProgressSignal,
        language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        if signal.user_summary.is_none() {
            let update = TaskProgressUpdate::Signal(signal.clone());
            signal.user_summary = Some(build_task_progress_summary(
                title,
                prompt,
                Some(&update),
                language.unwrap_or_else(|| progress_language(&self.default_language)),
                None,
            ));
        }
        Ok(signal)
    }

    pub(crate) fn build_tool_batch_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        tool_calls: &[ToolCall],
        language: ProgressLanguage,
    ) -> Result<TaskProgressSignal, AppError> {
        let names: Vec<String> = tool_calls.iter().map(|c| c.name.clone()).collect();
        let mut files: Vec<String> = Vec::new();
        for call in tool_calls {
            let file = js(extract_file_path(&fields_read(&call.input, "path")?))?;
            if !sb_js::trim(&file).is_empty() && !files.contains(&file) {
                files.push(file);
            }
        }
        let delegation = names.iter().find(|n| n.starts_with("delegate_"));
        let mut verification = false;
        for call in tool_calls {
            if self.is_verification_progress_tool(call)? {
                verification = true;
                break;
            }
        }
        let mutation = tool_calls
            .iter()
            .any(|c| MUTATION_TOOLS.contains(&c.name.as_str()));
        let inspection = tool_calls.iter().any(|c| {
            c.name == "file_read"
                || c.name == "list_directory"
                || c.name.contains("search")
                || c.name.contains("analyze")
        });
        let kind = if delegation.is_some() {
            TaskProgressKind::Delegation
        } else if verification {
            TaskProgressKind::Verification
        } else if mutation {
            TaskProgressKind::Editing
        } else if inspection {
            TaskProgressKind::Inspection
        } else {
            TaskProgressKind::Analysis
        };
        self.build_structured_progress_signal(
            prompt,
            title,
            TaskProgressSignal {
                kind,
                message: JsString::from(format!("Running tools: {}", names.join(", ")).as_str()),
                user_summary: None,
                reason: None,
                files: Some(files),
                delegation_type: delegation
                    .and_then(|n| n.strip_prefix("delegate_"))
                    .map(str::to_owned),
                tool_names: Some(names),
            },
            Some(language),
        )
    }

    fn is_verification_progress_tool(&self, call: &ToolCall) -> Result<bool, AppError> {
        if is_verification_tool_name(&call.name) {
            return Ok(true);
        }
        if call.name != "shell_exec" {
            return Ok(false);
        }
        let command = call
            .input
            .as_object()
            .and_then(|input| input.get("command"))
            .and_then(Value::as_str)
            .map(|c| sb_js::trim(&c.to_string_lossy()).to_owned())
            .unwrap_or_default();
        matches(
            r"\b(?:test|build|check|lint|typecheck|verify|compile|playmode|editmode|smoke)\b",
            "iu",
            &command,
        )
    }
}

/// The fields of a tool's input, whose first read is of `key`: a model's arguments can be `null`,
/// and that read is then the error. Any other value that is no object has no field.
pub(super) fn fields_read(input: &Value, key: &str) -> Result<Object, AppError> {
    let kind = match input {
        Value::Null => "null",
        Value::Undefined => "undefined",
        other => return Ok(other.as_object().cloned().unwrap_or_default()),
    };
    Err(AppError {
        name: "TypeError".to_owned(),
        message: format!("Cannot read properties of {kind} (reading '{key}')"),
        code: None,
        spend: None,
        class: None,
    })
}

/// The router's recent records, as the replay reads them.
struct RouterRecords(Rc<ProviderRouter>);

impl ExecutionRecords for RouterRecords {
    fn get_recent_execution_traces(
        &self,
        limit: f64,
        identity_key: &str,
    ) -> Option<Result<Vec<ExecutionTrace>, PromptError>> {
        Some(Ok(self
            .0
            .get_recent_execution_traces(limit, Some(identity_key))))
    }

    fn get_recent_phase_outcomes(
        &self,
        limit: f64,
        identity_key: &str,
    ) -> Option<Result<Vec<PhaseOutcome>, PromptError>> {
        Some(Ok(self
            .0
            .get_recent_phase_outcomes(limit, Some(identity_key))))
    }
}

impl Orchestrator {
    /// The learning context a trajectory is replayed with.
    pub fn build_trajectory_replay_context(
        self: &Rc<Self>,
        params: TrajectoryReplayParams,
    ) -> LocalFuture<'static, Result<TrajectoryReplayContext, AppError>> {
        let resolver = self.clone();
        let deps = Rc::new(TrajectoryReplayDeps {
            trajectory_replay_retriever: self.trajectory_replay_retriever.clone().map(|r| r as _),
            task_execution_store: self.task_execution_store.clone().map(|s| s as _),
            user_profile_store: self.user_profile_store.clone().map(|s| s as _),
            memory_manager: self.memory_manager.clone(),
            // The project's world, as for the trajectory it replays, not a delegate's lease.
            project_path: self.source_project_path.clone(),
            provider_router: self
                .provider_router
                .clone()
                .map(|r| Rc::new(RouterRecords(r)) as Rc<dyn ExecutionRecords>),
            resolve_task_run_id: Box::new(move |chat_id, task_run_id| {
                resolver.resolve_task_run_id(chat_id, task_run_id)
            }),
        });
        let replay = start(async move {
            build_trajectory_replay_context(deps, params)
                .await
                .map_err(|e| AppError::new(e.to_string()))
        });
        Box::pin(async move {
            // An async method that returns the helper's promise.
            yield_now().await;
            replay.await
        })
    }
}

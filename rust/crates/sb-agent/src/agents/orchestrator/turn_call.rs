//! `silentStream`: one model call of a turn, streamed without visible messages, under the run
//! clock, with the non-streaming fallback.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    ProviderResponse, StopReason, TokenUsage, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::{AppError, ErrorClass};
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{JsError, JsString};
use sb_kernel::agent_core::control::run_clock::{CallLimits, CallScope, RunClock};
use sb_kernel::agent_core::model::model_gateway::{
    ModelGateway, SilentStreamArgs, silent_stream_port,
};
use sb_providers::agents::orchestrator_runtime_utils::is_empty_provider_response;
use sb_providers::agents::providers::provider_call_log::{
    ProviderCallOutcome, Thrown, TurnRequest, log_provider_call, tool_definition_chars,
    turn_request_fields,
};
use sb_providers::agents::providers::provider_health::SuccessKind;
use sb_rt::{AbortSignal, Task, date_now, start};
use sb_session::agents::message::to_contract;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_session::agents::turn_context::with_turn_context;
use sb_turn::agents::orchestrator_runtime_utils::providers::health_recording::{
    HealthFailureOptions, is_single_provider_chain, record_provider_health_failure,
};
use sb_values::agents::orchestrator_runtime_utils::quota_limit_re;

use super::Orchestrator;
use crate::agents::orchestrator_free_helpers::reject_when_aborted;

fn js<T>(result: Result<T, JsError>) -> Result<T, AppError> {
    result.map_err(|e| AppError::new(e.to_string()))
}

fn log() -> Result<&'static sb_log::Logger, AppError> {
    sb_log::get_logger().map_err(|e| AppError::new(e.to_string()))
}

/// Each definition as the object the original holds.
fn tool_values(tools: &[ToolDefinition]) -> Vec<Value> {
    tools
        .iter()
        .map(|tool| {
            let mut object = Object::new();
            object.insert("name", Value::from(tool.name.as_str()));
            object.insert("description", Value::from(tool.description.as_str()));
            object.insert("input_schema", Value::Object(tool.input_schema.clone()));
            Value::Object(object)
        })
        .collect()
}

/// The `content` of each message.
fn contents(session: &SessionRef) -> Vec<Value> {
    session
        .borrow()
        .messages
        .iter()
        .map(|m| m.get("content").cloned().unwrap_or(Value::Undefined))
        .collect()
}

/// What a call of `silentStream` carries.
struct Call {
    chat_id: String,
    system_prompt: JsString,
    session: SessionRef,
    provider: Rc<dyn IAIProvider>,
    tools: Vec<ToolDefinition>,
    external_signal: Option<AbortSignal>,
    turn_context: Option<JsString>,
    run_clock: Rc<dyn RunClock>,
}

impl Call {
    /// The call of `silentStream`'s arguments, and the liveness re-arm.
    #[allow(clippy::type_complexity)]
    fn from_args(args: SilentStreamArgs) -> Result<(Self, Option<Rc<dyn Fn()>>), AppError> {
        let SilentStreamArgs {
            chat_id,
            system_prompt,
            session,
            provider,
            tool_definitions,
            external_signal,
            on_liveness,
            run_clock,
            turn_context,
        } = args;
        let session: SessionRef = session
            .downcast::<RefCell<sb_session::agents::orchestrator_session_manager::Session>>()
            .map_err(|_| AppError::new("silentStream: the session is not a session"))?;
        let run_clock = run_clock
            .as_deref()
            .and_then(|c| <dyn Any>::downcast_ref::<Rc<dyn RunClock>>(c))
            .cloned()
            .ok_or_else(|| AppError::new("silentStream: a run clock is required"))?;
        let call = Self {
            chat_id,
            system_prompt,
            session,
            provider,
            tools: tool_definitions,
            external_signal,
            turn_context,
            run_clock,
        };
        Ok((call, on_liveness))
    }
}

#[cfg(any(test, feature = "test-hooks"))]
impl Orchestrator {
    /// `silentStreamFallback`.
    pub async fn silent_stream_fallback_for_tests(
        self: Rc<Self>,
        args: SilentStreamArgs,
    ) -> Result<ProviderResponse, AppError> {
        let (call, _) = Call::from_args(args)?;
        start(self.silent_stream_fallback(call)).await
    }
}

impl Orchestrator {
    /// `new ModelGateway(this.silentStream)`.
    pub(crate) fn create_gateway(self: &Rc<Self>) -> Rc<ModelGateway> {
        let this = self.clone();
        Rc::new(ModelGateway::new(silent_stream_port(move |args| {
            this.clone().silent_stream(args)
        })))
    }

    /// The messages sent: the session's, with the turn context after its last user turn.
    fn outgoing(
        session: &SessionRef,
        turn_context: Option<&JsString>,
    ) -> Result<
        Vec<sb_contracts::agents::providers::provider_core_interface::ConversationMessage>,
        AppError,
    > {
        let held = session.borrow();
        let with_context = js(with_turn_context(&held.messages, turn_context))?;
        Ok(with_context
            .as_deref()
            .unwrap_or(&held.messages)
            .iter()
            .map(|m| to_contract(m))
            .collect())
    }

    /// Records an empty 200 as a health failure, the predicate the per-task breaker uses.
    fn classify_silent_stream_response(
        &self,
        response: &ProviderResponse,
        provider: &Rc<dyn IAIProvider>,
    ) -> Result<(), AppError> {
        if is_empty_provider_response(response) {
            let reason = response
                .meta
                .as_ref()
                .and_then(|m| m.reason.clone())
                .unwrap_or_else(|| "empty response (no text, no tool calls)".to_owned());
            record_provider_health_failure(
                &self.provider_health,
                &provider.name(),
                &JsString::from(reason.as_str()),
                HealthFailureOptions {
                    is_single_provider: Some(is_single_provider_chain(provider.as_ref())),
                    ..HealthFailureOptions::default()
                },
            )
        } else {
            self.provider_health
                .record_success(&provider.name(), SuccessKind::Real);
            Ok(())
        }
    }

    /// Whether a streaming error means this provider will refuse the next call too.
    pub(crate) fn is_provider_refusal(message: &str) -> Result<bool, AppError> {
        let refused = js(RegExp::new(
            JsString::from(r"\b(?:401|403|429)\b").units(),
            "",
        ))?;
        if js(refused.clone().try_test(JsString::from(message).units()))? {
            return Ok(true);
        }
        let worded = js(RegExp::new(
            JsString::from("error|refus|denied|insufficient").units(),
            "i",
        ))?;
        Ok(js(quota_limit_re().test(message))?
            && js(worded.clone().try_test(JsString::from(message).units()))?)
    }

    /// The non-streaming fallback after a streaming error, under a call scope of the run clock.
    async fn silent_stream_fallback(
        self: Rc<Self>,
        call: Call,
    ) -> Result<ProviderResponse, AppError> {
        // The hard-timeout retry compacts just before this call, so the summary is read here.
        self.normalize_session_for_call(&call.session, &call.chat_id)?;
        let effective_prompt =
            Self::with_compaction_summary(&call.system_prompt, &call.session.borrow());
        let scope = call.run_clock.enter_call(CallLimits {
            first_response_ms: self.stream_initial_timeout_ms,
            stall_ms: self.stream_initial_timeout_ms,
            hard_ms: self.stream_initial_timeout_ms,
        });
        let token = scope.token().signal().clone();
        let signal = match &call.external_signal {
            Some(external) => AbortSignal::any(&[external.clone(), token]),
            None => token,
        };
        let result = self
            .fallback_chat(&call, effective_prompt, signal, &scope)
            .await;
        scope.leave();
        result
    }

    async fn fallback_chat(
        &self,
        call: &Call,
        effective_prompt: JsString,
        signal: AbortSignal,
        scope: &Rc<dyn CallScope>,
    ) -> Result<ProviderResponse, AppError> {
        let answered = match Self::outgoing(&call.session, call.turn_context.as_ref()) {
            Ok(messages) => {
                let provider = call.provider.clone();
                let tools = call.tools.clone();
                let options = ProviderCallOptions {
                    signal: Some(signal),
                    external_signal: call.external_signal.clone(),
                    ..ProviderCallOptions::default()
                };
                start(async move {
                    provider
                        .chat(&effective_prompt, messages, tools, Some(options))
                        .await
                })
                .await
                .and_then(|response| {
                    // `chat()` delivers the whole answer when it returns; an empty one stays
                    // silence.
                    if !is_empty_provider_response(&response) {
                        scope.first_token_seen();
                    }
                    self.classify_silent_stream_response(&response, &call.provider)?;
                    Ok(response)
                })
            }
            Err(error) => Err(error),
        };
        match answered {
            Ok(response) => Ok(response),
            Err(error) => {
                // A cancel is not a provider failure.
                if call
                    .external_signal
                    .as_ref()
                    .is_some_and(AbortSignal::aborted)
                {
                    return Err(error);
                }
                let message = JsString::from(error.message.as_str());
                let mut meta = sb_log::Meta::new();
                meta.insert("chatId", call.chat_id.as_str());
                meta.insert("error", error.message.as_str());
                log()?
                    .error("Silent stream fallback chat failed", Some(meta))
                    .map_err(|e| AppError::new(e.message))?;
                record_provider_health_failure(
                    &self.provider_health,
                    &call.provider.name(),
                    &message,
                    HealthFailureOptions {
                        is_single_provider: Some(is_single_provider_chain(call.provider.as_ref())),
                        retry_after_ms: None,
                        error: Some(&error),
                    },
                )?;
                // One redacted notice, replacing the previous one.
                js(
                    sb_session::agents::orchestrator_session_manager::replace_provider_failure_notice(
                        &mut call.session.borrow_mut(),
                        &call.provider.name(),
                        &message,
                    ),
                )?;
                // A synthetic empty response, flagged, so that the loop goes on.
                Ok(ProviderResponse {
                    text: JsString::new(),
                    tool_calls: Vec::new(),
                    stop_reason: StopReason::EndTurn,
                    usage: Some(TokenUsage::default()),
                    served_by: None,
                    meta: Some(
                        sb_contracts::agents::providers::provider_core_interface::ResponseMeta {
                            empty: Some(true),
                            reason: Some("provider_failure".to_owned()),
                        },
                    ),
                    auxiliary_usage: None,
                })
            }
        }
    }

    /// Streams the call and returns the whole response; nothing is shown to the person.
    pub(crate) async fn silent_stream(
        self: Rc<Self>,
        args: SilentStreamArgs,
    ) -> Result<ProviderResponse, AppError> {
        let (call, on_liveness) = Call::from_args(args)?;

        // Reasoning models may think in silence: their stall window is the initial timeout.
        let thinking_stall = (call.provider.capabilities().thinking_supported == Some(true))
            .then_some(self.stream_initial_timeout_ms);
        self.normalize_session_for_call(&call.session, &call.chat_id)?;
        let effective_prompt =
            Self::with_compaction_summary(&call.system_prompt, &call.session.borrow());
        let tools_as_values = tool_values(&call.tools);
        let request_overhead_chars = (effective_prompt.len()
            + call.turn_context.as_ref().map_or(0, JsString::len)
            + tool_definition_chars(Some(&tools_as_values)))
            as f64;

        // STREAMING_ENABLED=false: the non-streaming path, without opening a stream first.
        if !self.streaming_enabled {
            return start(self.clone().silent_stream_fallback(call)).await;
        }

        // The call scope's token aborts the live fetch through the composed signal.
        let scope = call.run_clock.enter_call(CallLimits {
            first_response_ms: self.stream_initial_timeout_ms,
            stall_ms: thinking_stall.unwrap_or(self.stream_stall_timeout_ms),
            hard_ms: self.stream_initial_timeout_ms,
        });
        let turn_started_at = date_now();
        let outcome = self
            .stream_in_scope(
                turn_started_at,
                &call,
                &effective_prompt,
                tools_as_values,
                on_liveness,
                &scope,
            )
            .await;
        let result = match outcome {
            Ok(response) => Ok(response),
            Err(error) => {
                self.after_stream_error(call, error, turn_started_at, request_overhead_chars)
                    .await
            }
        };
        scope.leave();
        result
    }

    /// The `try` of the streaming call.
    async fn stream_in_scope(
        &self,
        turn_started_at: f64,
        call: &Call,
        effective_prompt: &JsString,
        tools_as_values: Vec<Value>,
        on_liveness: Option<Rc<dyn Fn()>>,
        scope: &Rc<dyn CallScope>,
    ) -> Result<ProviderResponse, AppError> {
        let token = scope.token().signal().clone();
        let composed = match &call.external_signal {
            Some(external) => AbortSignal::any(&[token, external.clone()]),
            None => token,
        };
        let liveness_at = Cell::new(0.0_f64);
        let messages = Self::outgoing(&call.session, call.turn_context.as_ref())?;
        let chunk_scope = scope.clone();
        let clock = self.agent_core_clock.clone();
        let on_chunk: Rc<dyn Fn(JsString)> = Rc::new(move |chunk: JsString| {
            // A visible token starts the stall window; an empty chunk is a keepalive, which
            // keeps the long think window and only reports task liveness.
            if !chunk.is_empty() {
                chunk_scope.first_token_seen();
                chunk_scope.touch();
            } else if let Some(on_liveness) = &on_liveness {
                let now = clock.now();
                if now - liveness_at.get() >= 20_000.0 {
                    liveness_at.set(now);
                    on_liveness();
                }
            }
        });
        let streaming = call
            .provider
            .clone()
            .as_streaming()
            .ok_or_else(|| AppError {
                name: "TypeError".to_owned(),
                message: "provider.chatStream is not a function".to_owned(),
                code: None,
                spend: None,
                class: None,
            })?;
        let options = ProviderCallOptions {
            signal: Some(composed.clone()),
            external_signal: call.external_signal.clone(),
            ..ProviderCallOptions::default()
        };
        let tools = call.tools.clone();
        let prompt = effective_prompt.clone();
        let stream = start(async move {
            streaming
                .chat_stream(&prompt, messages, tools, on_chunk, Some(options))
                .await
        });
        // The call token is the ceiling, not a request: whatever swallows the abort downstream,
        // the turn ends here when the token says so.
        let aborted = reject_when_aborted(&composed);
        let first: Task<Result<ProviderResponse, AppError>> = Task::pending();
        let settle = first.clone();
        stream.react(move |response| settle.settle(response.clone()));
        let settle = first.clone();
        aborted.react(move |thrown| settle.settle(Err(AppError::from(thrown.clone()))));
        let response = first.await?;
        // The answer's arrival is activity even when no chunk announced it.
        if !is_empty_provider_response(&response) {
            scope.first_token_seen();
        }
        let messages = contents(&call.session);
        let mut extra = sb_log::Meta::new();
        extra.insert("chatId", call.chat_id.as_str());
        let fields = turn_request_fields(TurnRequest {
            system_prompt: Some(effective_prompt),
            messages: Some(&messages),
            tools: Some(&tools_as_values),
            turn_context: call.turn_context.as_ref(),
        });
        for (key, value) in fields.iter() {
            extra.insert(key.clone(), value.clone());
        }
        log_provider_call(
            "turn",
            &call.provider.name(),
            turn_started_at,
            &ProviderCallOutcome::Response(&response),
            extra,
        )?;
        self.classify_silent_stream_response(&response, &call.provider)?;
        Ok(response)
    }

    /// The `catch` of the streaming call.
    async fn after_stream_error(
        self: &Rc<Self>,
        call: Call,
        error: AppError,
        turn_started_at: f64,
        request_overhead_chars: f64,
    ) -> Result<ProviderResponse, AppError> {
        // A control-plane cancel is rethrown for the loop's own path.
        if call
            .external_signal
            .as_ref()
            .is_some_and(AbortSignal::aborted)
        {
            return Err(error);
        }
        let mut extra = sb_log::Meta::new();
        extra.insert("chatId", call.chat_id.as_str());
        log_provider_call(
            "turn",
            &call.provider.name(),
            turn_started_at,
            &ProviderCallOutcome::Error(&Thrown::Error(error.clone())),
            extra,
        )?;
        let mut meta = sb_log::Meta::new();
        meta.insert("chatId", call.chat_id.as_str());
        meta.insert("error", error.message.as_str());
        log()?
            .error("Silent stream error", Some(meta))
            .map_err(|e| AppError::new(e.message))?;
        // A refusal will refuse again: record it, then rethrow so that the failover happens now.
        if Self::is_provider_refusal(&error.message)? {
            let retry_after_ms = match error.class {
                Some(ErrorClass::QuotaExhausted { retry_after_ms })
                    if retry_after_ms.is_finite() =>
                {
                    Some(retry_after_ms)
                }
                _ => None,
            };
            record_provider_health_failure(
                &self.provider_health,
                &call.provider.name(),
                &JsString::from(error.message.as_str()),
                HealthFailureOptions {
                    is_single_provider: Some(is_single_provider_chain(call.provider.as_ref())),
                    // The structured Retry-After, not a flattened string.
                    retry_after_ms,
                    error: Some(&error),
                },
            )?;
            let mut meta = sb_log::Meta::new();
            meta.insert("chatId", call.chat_id.as_str());
            meta.insert("provider", call.provider.name().as_str());
            log()?
                .warn(
                    "Provider refused; not retrying it without streaming",
                    Some(meta),
                )
                .map_err(|e| AppError::new(e.message))?;
            return Err(error);
        }
        // Any other error: the non-streaming fallback, under a fresh scope.
        self.compact_session_after_hard_timeout(
            &error.message,
            &call.session,
            &call.chat_id,
            Some(&call.provider.name()),
            request_overhead_chars,
        )?;
        start(self.clone().silent_stream_fallback(call)).await
    }
}

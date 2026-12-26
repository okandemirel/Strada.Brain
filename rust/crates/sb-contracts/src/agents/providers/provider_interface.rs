//! `agents/providers/provider.interface.ts`.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::JsString;
use sb_rt::{AbortSignal, start, yield_now};

use super::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ServedModel, StreamCallback,
    StructuredStreamCallback, ToolDefinition, UserContent, UserMessage,
};
use crate::common::fetch_with_retry::BackoffInfo;
use crate::types::index::JsonObject;
use crate::{AppError, LocalFuture};

/// Control-plane hooks the fallback chain passes down through a provider call.
#[derive(Clone, Default)]
pub struct ProviderCallHooks {
    /// A provider's retry wrapper is about to wait on purpose.
    pub on_backoff: Option<Rc<dyn Fn(BackoffInfo)>>,
}

/// A JSON Schema the response must conform to.
#[derive(Clone, Debug, PartialEq)]
pub struct ResponseSchema {
    /// Sent to providers that require one. Keep it stable.
    pub name: String,
    pub schema: JsonObject,
}

#[derive(Clone, Default)]
pub struct ProviderCallOptions {
    pub hooks: ProviderCallHooks,
    /// Aborts the underlying request; may carry the per-call stall watchdog.
    pub signal: Option<AbortSignal>,
    /// The task or control-plane abort: a cancel, not a provider failure.
    pub external_signal: Option<AbortSignal>,
    /// Ignored by providers that cannot enforce it.
    pub response_schema: Option<ResponseSchema>,
    /// Per-call output cap.
    pub max_tokens: Option<f64>,
}

/// The core provider interface.
#[async_trait::async_trait(?Send)]
pub trait IAIProvider {
    /// Provider name for logging.
    fn name(&self) -> String;

    fn capabilities(&self) -> ProviderCapabilities;

    /// The `model` property a concrete provider happens to have, which is not part of the
    /// original's interface; the gateway reads it for an event label.
    fn model(&self) -> Option<String> {
        None
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError>;

    /// `healthCheck?()`: `None` when the provider has none.
    fn health_check(&self) -> Option<LocalFuture<'_, Result<bool, AppError>>> {
        None
    }

    /// `listModels?()`.
    fn list_models(&self) -> Option<LocalFuture<'_, Result<Vec<String>, AppError>>> {
        None
    }

    /// `listServedModels?()`: the account's own list; fails when it cannot be read.
    fn list_served_models(&self) -> Option<LocalFuture<'_, Result<Vec<ServedModel>, AppError>>> {
        None
    }

    /// `provider.disableThinking = on`, on a provider that declares the property.
    fn set_disable_thinking(&self, _on: bool) {}

    /// `getLastHealthDetail?()`: why the last health check failed, on a provider that says.
    fn last_health_detail(&self) -> Option<String> {
        None
    }

    /// `providerCount`, which only a fallback chain has.
    fn provider_count(&self) -> Option<usize> {
        None
    }

    /// The provider as a streaming one, when it has `chatStream`.
    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        None
    }

    /// The provider as a structured-streaming one, when it has `chatStreamStructured`.
    fn as_structured_streaming(self: Rc<Self>) -> Option<Rc<dyn IStructuredStreamingProvider>> {
        None
    }
}

/// A provider that streams text.
#[async_trait::async_trait(?Send)]
pub trait IStreamingProvider: IAIProvider {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError>;
}

/// A provider that streams structured chunks.
#[async_trait::async_trait(?Send)]
pub trait IStructuredStreamingProvider: IAIProvider {
    async fn chat_stream_structured(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StructuredStreamCallback,
    ) -> Result<ProviderResponse, AppError>;
}

/// The streaming side of a provider: only when it says it streams and has `chatStream`.
pub fn supports_streaming(provider: Rc<dyn IAIProvider>) -> Option<Rc<dyn IStreamingProvider>> {
    if provider.capabilities().streaming {
        provider.as_streaming()
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamOrChatMode {
    /// STREAMING_ENABLED. `Some(false)`: always `chat()`.
    pub streaming: Option<bool>,
}

/// A single-user-message, tool-less call, streamed when the provider can.
pub async fn stream_or_chat_text(
    provider: Rc<dyn IAIProvider>,
    system_prompt: JsString,
    user_message: JsString,
    options: Option<ProviderCallOptions>,
    mode: Option<StreamOrChatMode>,
) -> Result<ProviderResponse, AppError> {
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text(user_message),
    })];
    if mode.and_then(|m| m.streaming) != Some(false)
        && let Some(streaming) = supports_streaming(provider.clone())
    {
        let accumulated = Rc::new(RefCell::new(JsString::new()));
        let sink = accumulated.clone();
        let on_chunk: StreamCallback = Rc::new(move |chunk| {
            if !chunk.is_empty() {
                sink.borrow_mut().push(&chunk);
            }
        });
        let mut response = start(async move {
            streaming
                .chat_stream(&system_prompt, messages, Vec::new(), on_chunk, options)
                .await
        })
        .await?;
        if response.text.is_empty() {
            response.text = accumulated.borrow().clone();
        }
        return Ok(response);
    }
    // `return provider.chat(...)`: the call now, then the two ticks in which an async function
    // takes over the promise it returns.
    let pending = start(async move {
        provider
            .chat(&system_prompt, messages, Vec::new(), options)
            .await
    });
    yield_now().await;
    pending.await
}

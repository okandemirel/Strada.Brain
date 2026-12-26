//! `agents/providers/fallback-chain.ts`: a provider that asks several in order.
//!
//! Tries providers in order. If one fails, falls through to the next. Errors the request
//! itself causes are re-thrown without trying a sibling.

mod attempt;
mod classify;
mod failover;
mod probe;
mod report;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StreamCallback, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_rt::{Task, start, yield_now};

use super::js_value::max;
use super::provider_health::ProviderHealthRegistry;
use super::selection::model_selector::note_member_failed;
use super::selection::model_shape::{CapabilityCell, chain_capabilities};
use attempt::Call;
pub use report::describe_cooling_chain;

/// Told the provider and model of one chain position.
pub type ModelNotice = Rc<dyn Fn(&str, &str)>;

/// The same of a member that went silent. What it throws ends the call, as in the original.
pub type SilenceNotice = Rc<dyn Fn(&str, &str) -> Result<(), AppError>>;

/// Canonical provider name and model id for one chain position.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainAttemptMeta {
    pub provider: String,
    pub model: String,
    /// A model the chooser substituted in that the owner neither configured nor chose. It
    /// writes no seat-keyed state, never ends the chain, and its failures are charged to
    /// that (seat, model) alone.
    pub newcomer: Option<bool>,
}

#[derive(Clone, Default)]
pub struct FallbackChainOptions {
    /// Per-attempt first-response hard timeout; 0 disables it.
    pub attempt_timeout_ms: Option<f64>,
    pub attempt_meta: Vec<ChainAttemptMeta>,
    /// An attempt timed out with no first response.
    pub on_model_unresponsive: Option<SilenceNotice>,
    /// An attempt succeeded.
    pub on_model_responsive: Option<ModelNotice>,
    /// A member failed.
    pub on_member_failure: Option<ModelNotice>,
}

/// A probe in flight, told apart from a later one by its number.
type Probe = (u64, Task<Result<(), AppError>>);

struct Inner {
    name: String,
    providers: Vec<Rc<dyn IAIProvider>>,
    attempt_timeout_ms: f64,
    attempt_meta: Vec<ChainAttemptMeta>,
    on_model_unresponsive: Option<SilenceNotice>,
    on_model_responsive: Option<ModelNotice>,
    on_member_failure: ModelNotice,
    /// Recovery probes in flight, by provider, so a second caller waits for the probe.
    probing: RefCell<HashMap<String, Probe>>,
    probes: Cell<u64>,
    /// The single-point-of-failure warning fires once per collapse.
    spof_warned: Cell<bool>,
    capabilities: CapabilityCell,
    health: ProviderHealthRegistry,
}

pub struct FallbackChainProvider(Rc<Inner>);

/// A member's `capabilities`, read on each access.
fn member_cell(provider: &Rc<dyn IAIProvider>) -> Result<Rc<CapabilityCell>, AppError> {
    let cell = CapabilityCell::new(provider.capabilities());
    let provider = provider.clone();
    cell.make_live(Rc::new(move |_| Ok(provider.capabilities())))?;
    Ok(Rc::new(cell))
}

impl FallbackChainProvider {
    pub fn new(
        providers: Vec<Rc<dyn IAIProvider>>,
        options: FallbackChainOptions,
        health: &ProviderHealthRegistry,
    ) -> Result<Self, AppError> {
        if providers.is_empty() {
            return Err(AppError::new(
                "FallbackChainProvider requires at least one provider",
            ));
        }
        let names: Vec<String> = providers.iter().map(|p| p.name()).collect();
        let capabilities = CapabilityCell::new(ProviderCapabilities::default());
        let members = providers
            .iter()
            .map(member_cell)
            .collect::<Result<Vec<_>, _>>()?;
        chain_capabilities(&capabilities, members)?;
        Ok(Self(Rc::new(Inner {
            name: format!("chain({})", names.join("→")),
            providers,
            attempt_timeout_ms: max(0.0, options.attempt_timeout_ms.unwrap_or(0.0)),
            attempt_meta: options.attempt_meta,
            on_model_unresponsive: options.on_model_unresponsive,
            on_model_responsive: options.on_model_responsive,
            on_member_failure: options
                .on_member_failure
                .unwrap_or_else(|| Rc::new(note_member_failed)),
            probing: RefCell::default(),
            probes: Cell::new(0),
            spof_warned: Cell::new(false),
            capabilities,
            health: health.clone(),
        })))
    }

    async fn run(
        &self,
        label: &'static str,
        call: Call,
        messages: Vec<ConversationMessage>,
    ) -> Result<ProviderResponse, AppError> {
        // `return this.tryWithFallback(..)`: the promise is adopted.
        let answer = start(
            self.0
                .clone()
                .try_with_fallback(label, Rc::new(call), messages),
        );
        yield_now().await;
        answer.await
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for FallbackChainProvider {
    fn name(&self) -> String {
        self.0.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.0.capabilities.read().unwrap_or_default()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let call = Call {
            system_prompt: system_prompt.clone(),
            tools,
            options,
            on_chunk: None,
        };
        self.run("chat", call, messages).await
    }

    fn health_check(&self) -> Option<LocalFuture<'_, Result<bool, AppError>>> {
        Some(Box::pin(async move {
            for provider in &self.0.providers {
                if provider.health_check().is_none() {
                    return Ok(true);
                }
                let asked = provider.clone();
                let check = start(async move {
                    match asked.health_check() {
                        Some(check) => check.await,
                        None => Ok(true),
                    }
                });
                // A member that fails to answer: try the next.
                if let Ok(true) = check.await {
                    return Ok(true);
                }
            }
            Ok(false)
        }))
    }

    fn list_models(&self) -> Option<LocalFuture<'_, Result<Vec<String>, AppError>>> {
        Some(Box::pin(async move {
            for provider in &self.0.providers {
                if provider.list_models().is_none() {
                    continue;
                }
                let asked = provider.clone();
                let listing = start(async move {
                    match asked.list_models() {
                        Some(listing) => listing.await,
                        None => Ok(Vec::new()),
                    }
                });
                if let Ok(models) = listing.await
                    && !models.is_empty()
                {
                    return Ok(models);
                }
            }
            Ok(Vec::new())
        }))
    }

    /// Distinct seats, not members: one seat listed twice is still one seat.
    fn provider_count(&self) -> Option<usize> {
        Some(self.0.seat_count())
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for FallbackChainProvider {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let call = Call {
            system_prompt: system_prompt.clone(),
            tools,
            options,
            on_chunk: Some(on_chunk),
        };
        self.run("streaming", call, messages).await
    }
}

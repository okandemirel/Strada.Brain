//! `agents/providers/billed-call.ts`: the one way a direct provider call reaches the spend
//! counters.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
pub use sb_contracts::agents::providers::billed_call::{ServedUsage, ServedUsageSink};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, ProviderServedBy, TokenUsage, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, StreamOrChatMode, stream_or_chat_text,
};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_js::JsString;
use sb_log::get_logger_safe;
use sb_log::logger::{Meta, MetaValue};
use sb_rt::{Task, start};

use crate::budget::budget_types::BudgetSource;

/// Why a served reply was not billed: its usage was absent, or read 0 in and 0 out.
#[derive(Clone, Debug, PartialEq)]
pub struct UnmeasuredUsage {
    pub provider: String,
    pub model: Option<String>,
    pub reason: &'static str,
}

/// The seat (registry name) and exact model a direct call on a bare provider was sent to.
#[derive(Clone, Debug, PartialEq)]
pub struct AskedModel {
    pub provider: String,
    pub model: Option<String>,
}

/// The parts of a reply the billing reads. A reply may carry no usage at all.
#[derive(Clone, Copy, Debug, Default)]
pub struct ServedReply<'a> {
    pub usage: Option<&'a TokenUsage>,
    pub served_by: Option<&'a ProviderServedBy>,
    pub auxiliary_usage: Option<&'a TokenUsage>,
}

impl<'a> From<&'a ProviderResponse> for ServedReply<'a> {
    fn from(r: &'a ProviderResponse) -> Self {
        Self {
            usage: r.usage.as_ref(),
            served_by: r.served_by.as_ref(),
            auxiliary_usage: r.auxiliary_usage.as_ref(),
        }
    }
}

/// Report one served reply to the sink — exactly once per reply that came back.
pub fn report_served_usage(
    sink: Option<&ServedUsageSink>,
    response: ServedReply<'_>,
    provider_name: &str,
    asked: Option<&AskedModel>,
) -> Option<UnmeasuredUsage> {
    let mut forward = |served| {
        if let Some(sink) = sink {
            sink(served);
        }
        Ok(())
    };
    report_served_into(&mut forward, response, provider_name, asked)
        .ok()
        .flatten()
}

/// Bill what a call that threw had already spent. False: the spend was not measured.
pub fn report_failed_call_usage(
    sink: Option<&ServedUsageSink>,
    err: &AppError,
    provider_name: &str,
    asked: Option<&AskedModel>,
) -> bool {
    let mut forward = |served| {
        if let Some(sink) = sink {
            sink(served);
        }
        Ok(())
    };
    report_failed_into(&mut forward, err, provider_name, asked).unwrap_or(true)
}

/// A sink that can throw, as the process ledger can.
type Sink<'a> = dyn FnMut(ServedUsage) -> Result<(), AppError> + 'a;

fn report_served_into(
    sink: &mut Sink<'_>,
    response: ServedReply<'_>,
    provider_name: &str,
    asked: Option<&AskedModel>,
) -> Result<Option<UnmeasuredUsage>, AppError> {
    // What the reply says about itself first, then what the caller says it asked.
    let (provider, model) = match response.served_by {
        Some(by) => identity(&by.provider, by.model.as_deref()),
        None => identity(
            asked.map_or(provider_name, |a| &a.provider),
            asked.and_then(|a| a.model.as_deref()),
        ),
    };
    let served = |usage: &TokenUsage| ServedUsage {
        provider: provider.clone(),
        model: model.clone(),
        usage: usage.clone(),
    };
    // The attempts this reply superseded inside the chain.
    if let Some(lost) = response.auxiliary_usage.filter(|u| has_tokens(u)) {
        sink(served(lost))?;
    }
    match response.usage {
        Some(usage) if has_tokens(usage) => {
            sink(served(usage))?;
            Ok(None)
        }
        usage => Ok(Some(UnmeasuredUsage {
            reason: if usage.is_some() {
                "the provider reported 0 input and 0 output tokens"
            } else {
                "the provider returned no usage field"
            },
            provider,
            model,
        })),
    }
}

fn report_failed_into(
    sink: &mut Sink<'_>,
    err: &AppError,
    provider_name: &str,
    asked: Option<&AskedModel>,
) -> Result<bool, AppError> {
    let Some(spend) = &err.spend else {
        return Ok(false);
    };
    // Each chain member's share is billed under that member's own name.
    let mut parts = spend
        .usage_by
        .iter()
        .filter(|p| has_tokens(&p.usage))
        .peekable();
    if parts.peek().is_some() {
        for p in parts {
            sink(ServedUsage {
                provider: p.provider.clone(),
                model: p.model.clone(),
                usage: p.usage.clone(),
            })?;
        }
        return Ok(true);
    }
    let Some(spent) = spend.usage.as_ref().filter(|u| has_tokens(u)) else {
        return Ok(false);
    };
    let (provider, model) = identity(
        asked.map_or(provider_name, |a| &a.provider),
        asked.and_then(|a| a.model.as_deref()),
    );
    sink(ServedUsage {
        provider,
        model,
        usage: spent.clone(),
    })?;
    Ok(true)
}

fn identity(provider: &str, model: Option<&str>) -> (String, Option<String>) {
    (
        provider.to_owned(),
        model.filter(|m| !m.is_empty()).map(str::to_owned),
    )
}

fn has_tokens(usage: &TokenUsage) -> bool {
    usage.input_tokens > 0.0 || usage.output_tokens > 0.0
}

// ─── Who pays ────────────────────────────────────────────────────────────────

/// The run's `onUsage`.
pub type OnUsage = Rc<dyn Fn(TaskUsageEvent) -> Result<(), AppError>>;

/// The call is part of a run: it bills the run's own sink.
#[derive(Clone)]
pub struct RunBilling {
    /// What the call is for, in logs.
    pub purpose: String,
    /// Absent on an interactive run, whose turns bill the counters only.
    pub on_usage: Option<OnUsage>,
    pub served: Option<AskedModel>,
}

/// The call belongs to no run: it is booked to the cost ledger under this budget source.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnerlessBilling {
    /// What the call is for; recorded as the ledger row's trigger.
    pub purpose: String,
    pub ownerless: BudgetSource,
    pub campaign_id: Option<String>,
    pub served: Option<AskedModel>,
}

#[derive(Clone)]
pub enum ProviderCallBilling {
    Run(RunBilling),
    Ownerless(OwnerlessBilling),
}

impl ProviderCallBilling {
    pub fn purpose(&self) -> &str {
        match self {
            Self::Run(b) => &b.purpose,
            Self::Ownerless(b) => &b.purpose,
        }
    }

    pub fn served(&self) -> Option<&AskedModel> {
        match self {
            Self::Run(b) => b.served.as_ref(),
            Self::Ownerless(b) => b.served.as_ref(),
        }
    }
}

// ─── The process ledger ──────────────────────────────────────────────────────

/// Where billed usage goes.
pub trait ProviderUsageLedger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError>;
}

thread_local! {
    static INSTALLED: RefCell<Option<Rc<dyn ProviderUsageLedger>>> = const { RefCell::new(None) };
}

/// Bootstrap installs the process ledger once; `None` uninstalls it.
pub fn install_provider_usage_ledger(ledger: Option<Rc<dyn ProviderUsageLedger>>) {
    INSTALLED.with_borrow_mut(|installed| *installed = ledger);
}

fn usage_meta(usage: &TokenUsage) -> Meta {
    let mut meta = Meta::new();
    meta.insert("inputTokens", usage.input_tokens);
    meta.insert("outputTokens", usage.output_tokens);
    meta.insert("totalTokens", usage.total_tokens);
    if let Some(n) = usage.cache_creation_input_tokens {
        meta.insert("cacheCreationInputTokens", n);
    }
    if let Some(n) = usage.cache_read_input_tokens {
        meta.insert("cacheReadInputTokens", n);
    }
    if let Some(field) = &usage.cache_read_field {
        meta.insert("cacheReadField", field.as_str());
    }
    meta
}

fn call_meta(purpose: &str, provider: &str, model: Option<&str>) -> Meta {
    let mut meta = Meta::new();
    meta.insert("purpose", purpose);
    meta.insert("provider", provider);
    if let Some(model) = model {
        meta.insert("model", model);
    }
    meta
}

fn warn(message: &str, meta: Meta) {
    // A log call never fails its caller.
    let _ = get_logger_safe().warn(message, Some(meta));
}

fn sink_for(billing: &ProviderCallBilling, served: ServedUsage) -> Result<(), AppError> {
    let Some(ledger) = INSTALLED.with_borrow(Clone::clone) else {
        let mut meta = call_meta(billing.purpose(), &served.provider, served.model.as_deref());
        meta.insert("usage", MetaValue::from(usage_meta(&served.usage)));
        warn(
            "Provider call not billed — no usage ledger is installed",
            meta,
        );
        return Ok(());
    };
    ledger.record(served, billing)
}

fn billed(
    provider: Rc<dyn IAIProvider>,
    billing: ProviderCallBilling,
    call: impl Future<Output = Result<ProviderResponse, AppError>> + 'static,
) -> Task<Result<ProviderResponse, AppError>> {
    start(async move {
        let mut sink = |served| sink_for(&billing, served);
        let response = match call.await {
            Ok(response) => response,
            Err(err) => {
                if !report_failed_into(&mut sink, &err, &provider.name(), billing.served())? {
                    let mut meta = Meta::new();
                    meta.insert("purpose", billing.purpose());
                    meta.insert("provider", provider.name());
                    warn(
                        "Provider call usage not measured — the call threw before a reply",
                        meta,
                    );
                }
                return Err(err);
            }
        };
        let name = provider.name();
        let unmeasured =
            report_served_into(&mut sink, (&response).into(), &name, billing.served())?;
        if let Some(u) = unmeasured {
            let mut meta = call_meta(billing.purpose(), &u.provider, u.model.as_deref());
            meta.insert("reason", u.reason);
            warn(
                "Provider call usage not measured — nothing billed for this call",
                meta,
            );
        }
        Ok(response)
    })
}

/// `provider.chat(...)`, billed to `billing`. The call is made at once.
pub fn billed_chat(
    provider: Rc<dyn IAIProvider>,
    billing: ProviderCallBilling,
    system_prompt: JsString,
    messages: Vec<ConversationMessage>,
    tools: Vec<ToolDefinition>,
    options: Option<ProviderCallOptions>,
) -> Task<Result<ProviderResponse, AppError>> {
    let chatting = provider.clone();
    let call = start(async move {
        chatting
            .chat(&system_prompt, messages, tools, options)
            .await
    });
    billed(provider, billing, call.into_future())
}

/// `streamOrChatText(provider, ...)`, billed to `billing`. The call is made at once.
pub fn billed_stream_or_chat_text(
    provider: Rc<dyn IAIProvider>,
    billing: ProviderCallBilling,
    system_prompt: JsString,
    user_message: JsString,
    options: Option<ProviderCallOptions>,
    mode: Option<StreamOrChatMode>,
) -> Task<Result<ProviderResponse, AppError>> {
    let call = start(stream_or_chat_text(
        provider.clone(),
        system_prompt,
        user_message,
        options,
        mode,
    ));
    billed(provider, billing, call.into_future())
}

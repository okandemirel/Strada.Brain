//! The plan call: the retry ladder over the provider, and what counts as an outage.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, StreamOrChatMode, stream_or_chat_text,
};
use sb_contracts::goals::types::LlmDecompositionOutput;
use sb_contracts::{AppError, ErrorClass};
use sb_js::{JsString, number};
use sb_log::logger::Meta;
use sb_providers::agents::providers::provider_outage::all_providers_cooling_down_ms;
use sb_rt::{AbortSignal, Task, set_timeout, start, yield_now};

use super::decomposer::{DecomposeOptions, GoalDecomposer};
use super::reply::warn;
use crate::goals::decomposition_usage::{report_decomposition_usage, report_failed_attempt_usage};
use crate::text::{self, js};

/// The endpoint closed the stream before the answer ended.
const MID_STREAM_DROP_RE: &str = r"\bterminated\b|mid-?stream|socket hang up|ECONNRESET";
const TRANSIENT_RE: &str = "providers failed|503|500|502|504|network|timeout|ECONN";

/// Every provider is unavailable or unresponsive: a real outage, not a bad reply.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct GoalDecompositionProviderError {
    pub message: String,
    pub cause: Option<Box<AppError>>,
}

impl GoalDecompositionProviderError {
    pub const NAME: &'static str = "GoalDecompositionProviderError";
}

pub fn is_provider_outage_error(error: &AppError) -> bool {
    let message = sb_js::to_lower_case(&error.message);
    [
        "all providers failed",
        "providers failed or unavailable",
        "sent no response within",
        "unresponsive endpoint",
        "rate-limited",
        "429",
        "usage quota exhausted",
    ]
    .iter()
    .any(|sign| message.contains(sign))
}

/// A sleep that ends early, without failing, when the signal aborts.
fn abortable_delay(ms: f64, signal: Option<&AbortSignal>) -> Task<()> {
    let done: Task<()> = Task::pending();
    if signal.is_some_and(AbortSignal::aborted) {
        done.settle(());
        return done;
    }
    let listener: Rc<Cell<Option<u64>>> = Rc::default();
    let timer = set_timeout(ms, {
        let (done, listener, signal) = (done.clone(), listener.clone(), signal.cloned());
        move || {
            if let (Some(signal), Some(id)) = (signal, listener.get()) {
                signal.remove_listener(id);
            }
            done.settle(());
        }
    });
    if let Some(signal) = signal {
        let done = done.clone();
        listener.set(Some(signal.add_listener(move |_| {
            timer.clear();
            done.settle(());
            Ok(())
        })));
    }
    done
}

impl GoalDecomposer {
    /// One plan from the model, or `None` when there is none to be had.
    pub(super) async fn call_llm_for_decomposition(
        self: Rc<Self>,
        system_prompt: JsString,
        user_message: JsString,
        options: DecomposeOptions,
        reject_exploration_only: bool,
    ) -> Result<Option<LlmDecompositionOutput>, GoalDecompositionProviderError> {
        let Some(provider) = self.provider.clone() else {
            return Ok(None);
        };
        let served = self
            .ladder(&provider, &system_prompt, &user_message, &options)
            .await;
        // Billed before the parse: a reply the parse refuses still cost its tokens. A record
        // that fails ends the call as a failed one.
        let served = served.and_then(|response| {
            response
                .map(|response| {
                    let unmeasured = report_decomposition_usage(
                        options.on_usage.as_ref(),
                        (&response).into(),
                        &provider.name(),
                        None,
                    )?;
                    Ok((response, unmeasured))
                })
                .transpose()
        });
        let error = match served {
            Ok(None) => return Ok(None),
            Ok(Some((response, unmeasured))) => {
                if let Some(unmeasured) = unmeasured {
                    yield_now().await;
                    let mut meta = Meta::new();
                    meta.insert("provider", unmeasured.provider);
                    if let Some(model) = unmeasured.model {
                        meta.insert("model", model);
                    }
                    meta.insert("reason", unmeasured.reason);
                    warn(
                        "Goal decomposition usage not measured — nothing billed for this call",
                        meta,
                    );
                }
                return Ok(self
                    .judge_reply(&provider.name(), &response, reject_exploration_only)
                    .await);
            }
            Err(error) => error,
        };
        yield_now().await;
        let mut meta = Meta::new();
        meta.insert("error", error.message.clone());
        warn("Goal decomposition LLM call failed", meta);
        // An outage must not turn into a silent single-node plan.
        if is_provider_outage_error(&error) {
            return Err(GoalDecompositionProviderError {
                message: error.message.clone(),
                cause: Some(Box::new(error)),
            });
        }
        Ok(None)
    }

    /// The call, retried on the slow clock through transient outages. `None`: cancelled.
    async fn ladder(
        &self,
        provider: &Rc<dyn IAIProvider>,
        system_prompt: &JsString,
        user_message: &JsString,
        options: &DecomposeOptions,
    ) -> Result<Option<ProviderResponse>, AppError> {
        let signal = options.signal.as_ref();
        let aborted = || signal.is_some_and(AbortSignal::aborted);
        let rounds = self.outage_backoff_ms.len().max(1);
        // Halved after a dropped stream: the same length dies the same way.
        let mut max_tokens: Option<f64> = None;
        for round in 0..rounds {
            let backoff = self.outage_backoff_ms.get(round).copied().unwrap_or(0.0);
            if backoff > 0.0 {
                abortable_delay(backoff, signal).await;
            }
            if aborted() {
                return Ok(None);
            }
            let cap = max_tokens.filter(|t| *t != 0.0 && !t.is_nan());
            let call_options = (cap.is_some() || signal.is_some()).then(|| ProviderCallOptions {
                max_tokens: cap,
                signal: signal.cloned(),
                ..ProviderCallOptions::default()
            });
            let call = start(stream_or_chat_text(
                provider.clone(),
                system_prompt.clone(),
                user_message.clone(),
                call_options,
                Some(StreamOrChatMode {
                    streaming: self.streaming_enabled,
                }),
            ));
            let error = match call.await {
                Ok(response) => return Ok(Some(response)),
                Err(error) => error,
            };
            // What the failed call had already spent is billed first.
            let billed = report_failed_attempt_usage(
                options.on_usage.as_ref(),
                &error,
                &provider.name(),
                None,
            )?;
            if aborted() {
                return Ok(None);
            }
            let message = JsString::from(error.message.as_str());
            let dropped = text::test(MID_STREAM_DROP_RE, "i", message.units());
            let last = round + 1 >= rounds;
            if dropped && !last {
                let base = max_tokens.unwrap_or_else(|| provider.capabilities().max_tokens);
                let half = (base / 2.0).floor();
                max_tokens = Some(if half.is_nan() {
                    half
                } else {
                    half.max(4096.0)
                });
                yield_now().await;
                let mut meta = Meta::new();
                meta.insert("error", text::head(&message, 120));
                meta.insert("maxTokens", max_tokens.unwrap_or_default());
                warn(
                    "Goal decomposition stream dropped mid-way — retrying with half the output cap",
                    meta,
                );
            }
            // A quota wall or a chain that is wholly cooling down is no blink: give up now.
            yield_now().await; // `await import("../common/fetch-with-retry.js")`
            yield_now().await; // `await import("../agents/providers/provider-outage.js")`
            if matches!(error.class, Some(ErrorClass::QuotaExhausted { .. }))
                || all_providers_cooling_down_ms(&self.health) > 0.0
            {
                yield_now().await;
                let mut meta = Meta::new();
                meta.insert("error", text::head(&message, 200));
                warn(
                    "Goal decomposition aborted — chain quota/cooldown, ladder would burn",
                    meta,
                );
                return Err(error);
            }
            let transient = text::test(TRANSIENT_RE, "i", message.units()) || dropped;
            yield_now().await;
            let line = js!(
                "Goal decomposition attempt ",
                round + 1,
                "/",
                number::number_to_string(rounds as f64),
                " failed",
                if transient && !last {
                    "; retrying on the slow clock"
                } else {
                    ""
                }
            );
            let mut meta = Meta::new();
            meta.insert("error", text::head(&message, 200));
            meta.insert(
                "usage",
                if billed {
                    "billed from the chain's record of the lost attempts"
                } else {
                    "not measured — the call threw before a reply"
                },
            );
            warn(&line.to_string_lossy(), meta);
            if !transient || last {
                return Err(error);
            }
        }
        Ok(None)
    }
}

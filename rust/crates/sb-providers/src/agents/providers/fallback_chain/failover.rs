//! The loop over the members.

use std::rc::Rc;

use sb_budget::agents::providers::lost_usage::LostUsage;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, ProviderServedBy, TokenUsage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_log::{Meta, get_logger};
use sb_net::common::fetch_with_retry::sleep;
use sb_rt::{AbortSignal, Task, date_now, race, start};
use sb_values::agents::orchestrator_runtime_utils::holds_no_answer;

use super::Inner;
use super::attempt::Call;
use super::classify::{
    abort_reason_of, aborted_promise, distinct, is_reasoning_timeout, sanitized,
};
use crate::agents::providers::fallback_chain_vision::{image_first_order, strip_images_for};
use crate::agents::providers::provider_call_log::usage_fields;
use crate::agents::providers::provider_health::SuccessKind;
use crate::agents::providers::selection::chain_model_failure::{
    is_credential_rejection, is_model_benched, is_non_retryable_request_error,
    is_quota_hard_stop_message, note_newcomer_answer, note_newcomer_failure,
};
use crate::agents::providers::selection::model_selector::failed_in_conversation;

/// The sleep runs on the monotonic clock while a cooldown is compared against the wall clock.
const RECOVERY_WAIT_SLACK_MS: f64 = 10.0;
/// Long enough for a transient blip to pass, short enough not to stall a task.
const EMPTY_RESPONSE_RETRY_DELAY_MS: f64 = 1_500.0;

fn meta(fields: &[(&'static str, &str)]) -> Meta {
    let mut meta = Meta::new();
    for (key, value) in fields {
        meta.insert(*key, *value);
    }
    meta
}

fn empty_response(name: &str) -> AppError {
    AppError::new(format!(
        "Provider \"{name}\" returned an empty response (no text or tool calls)"
    ))
}

fn no_answer(response: &ProviderResponse) -> bool {
    holds_no_answer(Some(&response.text), response.tool_calls.len())
}

async fn pause(ms: f64, signal: Option<&AbortSignal>) -> Result<(), AppError> {
    sleep(ms, signal).await.map_err(AppError::from)
}

/// What one member's turn leaves the loop to do.
enum Turn {
    Answered(Box<ProviderResponse>),
    Next,
}

struct Run {
    label: &'static str,
    call: Rc<Call>,
    messages: Vec<ConversationMessage>,
    lost: LostUsage,
    last_error: Option<AppError>,
    attempted: usize,
    /// Providers skipped by a failed recovery probe.
    probe_failed: usize,
}

impl Run {
    fn add_lost(&mut self, idx: usize, usage: &TokenUsage) {
        self.lost.add(idx, usage);
    }

    fn with_lost(&self, error: AppError) -> AppError {
        self.lost.on_error(error)
    }
}

impl Inner {
    /// Tries each provider in order, falling back on transient errors.
    pub(super) async fn try_with_fallback(
        self: Rc<Self>,
        label: &'static str,
        call: Rc<Call>,
        messages: Vec<ConversationMessage>,
    ) -> Result<ProviderResponse, AppError> {
        let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
        // Tokens consumed by attempts that did not become the answer. They ride on the
        // response that finally answers, or on the error when nothing does.
        let members = self.clone();
        let lost = LostUsage::new(Box::new(move |idx| {
            // The registry key the cost model prices, not the display label.
            let meta = members.attempt_meta.get(idx);
            let provider = meta.map(|m| m.provider.clone()).unwrap_or_else(|| {
                members
                    .providers
                    .get(idx)
                    .map(|p| p.name())
                    .unwrap_or_default()
            });
            let model = meta.map(|m| m.model.clone()).filter(|m| !m.is_empty());
            (provider, model)
        }));
        let mut run = Run {
            label,
            call,
            messages,
            lost,
            last_error: None,
            attempted: 0,
            probe_failed: 0,
        };
        let external = run.call.external_signal();

        // When every provider is cooled but the soonest is about to recover, wait once
        // rather than failing the whole task on a brief cooldown overlap.
        if !external.as_ref().is_some_and(AbortSignal::aborted) {
            let names = self.names();
            let wait = self
                .health
                .suggest_recovery_wait_ms(date_now(), Some(&names));
            if let Some(wait_ms) = wait.filter(|ms| *ms > 0.0) {
                let mut line = Meta::new();
                line.insert("waitMs", wait_ms);
                line.insert("totalProviders", self.providers.len() as f64);
                let _ = logger.info(
                    format!(
                        "All providers transiently cooled; waiting {}ms for soonest recovery before aborting ({label})",
                        sb_js::number::number_to_string(wait_ms)
                    ),
                    Some(line),
                );
                pause(wait_ms + RECOVERY_WAIT_SLACK_MS, external.as_ref()).await?;
            }
        }

        let order = image_first_order(
            &self.providers,
            &self.attempt_meta,
            &run.messages,
            label,
            &self.health,
        )?;
        for (pos, &i) in order.iter().enumerate() {
            // The members still to ask, in the order they will be asked.
            let later: Vec<Rc<dyn IAIProvider>> = order
                .iter()
                .skip(pos + 1)
                .filter_map(|&j| self.providers.get(j).cloned())
                .collect();
            match self.turn(&mut run, i, later).await? {
                Turn::Answered(response) => return Ok(*response),
                Turn::Next => {}
            }
        }

        let error =
            self.terminal_error(run.attempted, run.probe_failed, run.last_error.as_ref())?;
        Err(run.with_lost(error))
    }

    /// One pass of the loop. It awaits nothing of its own beyond what the loop body does.
    async fn turn(
        self: &Rc<Self>,
        run: &mut Run,
        i: usize,
        later: Vec<Rc<dyn IAIProvider>>,
    ) -> Result<Turn, AppError> {
        let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let label = run.label;
        let Some(provider) = self.providers.get(i).cloned() else {
            return Ok(Turn::Next);
        };
        let name = provider.name();
        let external = run.call.external_signal();
        let external_aborted = || external.as_ref().is_some_and(AbortSignal::aborted);
        let caller = run.call.signal();

        // The caller's own signal is dead: every member handed it would fail before a
        // request left the machine and be charged a failure it never made.
        if let Some(signal) = &caller
            && signal.aborted()
            && !external_aborted()
        {
            let error = run
                .last_error
                .clone()
                .unwrap_or_else(|| abort_reason_of(signal));
            return Err(run.with_lost(error));
        }

        let meta_i = self.attempt_meta.get(i).cloned();
        let newcomer = meta_i.as_ref().is_some_and(|m| m.newcomer == Some(true));
        if let Some(m) = meta_i.as_ref().filter(|_| newcomer)
            && (is_model_benched(&m.provider, &m.model)
                || failed_in_conversation(&m.provider, &m.model))
        {
            return Ok(Turn::Next);
        }

        // Skip providers in cooldown.
        if !self.health.is_available(&name) {
            let status = self.health.get_status(&name);
            let _ = logger.debug(
                format!("Skipping unhealthy provider ({label})"),
                Some(meta(&[("provider", &name), ("status", status.as_str())])),
            );
            return Ok(Turn::Next);
        }

        // A probe for a provider that left its cooldown but has not proven healthy yet.
        let in_flight = self.probe_in_flight(&name);
        if self.health.is_recovering(&name) && in_flight.is_none() {
            // A newcomer's model never probes: the seat's configured member does.
            let probe_at = if newcomer {
                self.providers.iter().enumerate().position(|(j, p)| {
                    p.name() == name
                        && self.attempt_meta.get(j).and_then(|m| m.newcomer) != Some(true)
                })
            } else {
                Some(i)
            };
            let Some((probe_at, prober)) =
                probe_at.and_then(|at| Some((at, self.providers.get(at)?.clone())))
            else {
                return Ok(Turn::Next);
            };
            // Cancelling this call stops it waiting; it does not abort the probe.
            let probe = self.begin_probe(provider.clone(), prober, probe_at);
            let verdict = match &external {
                Some(signal) => race(vec![probe, aborted_promise(signal)]).await.value,
                None => probe.await,
            };
            if let Err(error) = verdict {
                if external_aborted() {
                    return Err(AppError::new(format!(
                        "Aborted during the recovery probe of \"{name}\" ({label})"
                    )));
                }
                run.probe_failed += 1;
                run.last_error = Some(error);
                return Ok(Turn::Next);
            }
        } else if self.health.is_recovering(&name)
            && let Some(probe) = in_flight
        {
            // Another call is probing this provider: wait for its verdict.
            let _ = logger.info(
                "Waiting for the recovery probe already in flight",
                Some(meta(&[("provider", &name)])),
            );
            let abort = match &external {
                Some(signal) => aborted_promise(signal),
                None => Task::pending(),
            };
            let probe_ok = race(vec![probe, abort]).await.value.is_ok();
            if external_aborted() {
                return Err(AppError::new(format!(
                    "Aborted while waiting for the recovery probe of \"{name}\" ({label})"
                )));
            }
            if !probe_ok {
                run.probe_failed += 1;
                run.last_error = Some(AppError::new(format!(
                    "{name}: the recovery probe run by another call did not clear it"
                )));
                return Ok(Turn::Next);
            }
        }

        run.attempted += 1;
        let call_started_at = date_now();
        let answered: Result<ProviderResponse, (AppError, bool)> = 'attempt: {
            // Thinking suppression after reasoning timeouts.
            if !newcomer && self.health.is_thinking_disabled(&name) {
                provider.set_disable_thinking(true);
            }
            let safe_messages = match strip_images_for(
                run.messages.clone(),
                provider.as_ref(),
                meta_i.as_ref().map(|m| m.model.as_str()),
                label,
            ) {
                Ok(messages) => messages,
                Err(error) => break 'attempt Err((error, false)),
            };
            let first = start(self.clone().attempt_surviving_one_stall(
                provider.clone(),
                run.call.clone(),
                safe_messages.clone(),
                later.clone(),
                label,
            ))
            .await;
            let mut response = match first {
                Ok(response) => response,
                Err(failed) => break 'attempt Err((failed.error, failed.mid_stream)),
            };
            // A resolved-but-empty response is not a success. Detection is by content only.
            if no_answer(&response) {
                if later.iter().any(|p| self.health.is_available(&p.name())) {
                    if let Some(usage) = &response.usage {
                        run.add_lost(i, usage);
                    }
                    break 'attempt Err((empty_response(&name), false));
                }
                let _ = logger.warn(
                    format!(
                        "Empty response from the only live provider; asking once more ({label})"
                    ),
                    Some(meta(&[("provider", &name)])),
                );
                if let Err(error) = pause(EMPTY_RESPONSE_RETRY_DELAY_MS, external.as_ref()).await {
                    break 'attempt Err((error, false));
                }
                // Counted before the retry, so a retry that throws does not lose them.
                if let Some(discarded) = &response.usage {
                    run.add_lost(i, discarded);
                }
                let again = start(self.clone().run_attempt_with_timeout(
                    provider.clone(),
                    run.call.clone(),
                    safe_messages,
                ))
                .await;
                response = match again {
                    Ok(response) => response,
                    Err(failed) => break 'attempt Err((failed.error, failed.mid_stream)),
                };
                if no_answer(&response) {
                    // Twice running is not a blip.
                    if let Some(usage) = &response.usage {
                        run.add_lost(i, usage);
                    }
                    break 'attempt Err((empty_response(&name), false));
                }
            }
            Ok(response)
        };

        match answered {
            Ok(response) => self
                .answered(
                    run,
                    &provider,
                    meta_i.as_ref(),
                    newcomer,
                    call_started_at,
                    response,
                )
                .map(|r| Turn::Answered(Box::new(r))),
            Err((error, mid_stream)) => {
                self.failed(
                    run,
                    &provider,
                    meta_i.as_ref(),
                    &later,
                    call_started_at,
                    error,
                    mid_stream,
                )?;
                Ok(Turn::Next)
            }
        }
    }

    fn answered(
        &self,
        run: &Run,
        provider: &Rc<dyn IAIProvider>,
        ok_meta: Option<&super::ChainAttemptMeta>,
        newcomer: bool,
        call_started_at: f64,
        response: ProviderResponse,
    ) -> Result<ProviderResponse, AppError> {
        let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let name = provider.name();
        // A newcomer's answer says nothing about the seat's configured model.
        match ok_meta.filter(|m| m.newcomer == Some(true)) {
            Some(m) => note_newcomer_answer(&m.provider, &m.model),
            None => {
                self.health.record_success(&name, SuccessKind::Real);
                if let (Some(m), Some(responsive)) = (ok_meta, &self.on_model_responsive) {
                    responsive(&m.provider, &m.model);
                }
            }
        }
        let mut line = meta(&[("label", run.label), ("provider", &name)]);
        if let Some(m) = ok_meta {
            line.insert("model", m.model.as_str());
        }
        line.insert("ms", date_now() - call_started_at);
        for (key, value) in usage_fields(response.usage.as_ref()).iter() {
            line.insert(key.clone(), value.clone());
        }
        line.insert("stopReason", response.stop_reason.as_str());
        line.insert("toolCalls", response.tool_calls.len() as f64);
        let _ = logger.info("Provider call", Some(line));

        // Three successes in a row before thinking is turned back on.
        if !newcomer
            && self.health.is_thinking_disabled(&name)
            && self.health.record_thinking_success(&name)
        {
            self.health.enable_thinking(&name);
            provider.set_disable_thinking(false);
            let _ = logger.info(
                "Re-enabled thinking after 3 consecutive successes",
                Some(meta(&[("provider", &name)])),
            );
        }

        if run.attempted > 1 {
            let mut line = meta(&[("provider", &name)]);
            line.insert("attempt", run.attempted as f64);
            let _ = logger.info("Fallback provider succeeded", Some(line));
        }
        // A nested chain's own stamp wins: it names the real member.
        let mut response = response;
        if response.served_by.is_none() {
            response.served_by = Some(ProviderServedBy {
                provider: ok_meta.map_or(name, |m| m.provider.clone()),
                model: ok_meta.map(|m| m.model.clone()).filter(|m| !m.is_empty()),
            });
        }
        Ok(run.lost.on_response(response))
    }

    /// The `catch` of a member's turn: returning is `continue`.
    #[allow(clippy::too_many_arguments)]
    fn failed(
        &self,
        run: &mut Run,
        provider: &Rc<dyn IAIProvider>,
        meta_i: Option<&super::ChainAttemptMeta>,
        later: &[Rc<dyn IAIProvider>],
        call_started_at: f64,
        error: AppError,
        mid_stream: bool,
    ) -> Result<(), AppError> {
        let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let label = run.label;
        let name = provider.name();
        let message = error.message.clone();
        run.last_error = Some(error.clone());
        // Every attempt leaves a line, not only the successful one.
        let mut line = meta(&[("label", label), ("provider", &name)]);
        if let Some(m) = meta_i {
            line.insert("model", m.model.as_str());
        }
        line.insert("ms", date_now() - call_started_at);
        line.insert(
            "error",
            JsString::from(message.as_str()).slice(0, Some(1200)),
        );
        line.insert("midStream", mid_stream);
        let _ = logger.info("Provider call failed", Some(line));

        // The external signal aborted this call: a cancel, not a provider outage.
        let external = run.call.external_signal();
        if external.as_ref().is_some_and(AbortSignal::aborted) {
            return Err(run.with_lost(error));
        }

        if let Some(m) = meta_i {
            (self.on_member_failure)(&m.provider, &m.model);
        }
        // A newcomer is charged to its own (seat, model); the next member is asked.
        if let Some(m) = meta_i.filter(|m| m.newcomer == Some(true)) {
            note_newcomer_failure(&m.provider, &m.model, &error);
            if mid_stream {
                return Err(error);
            }
            let mut line = meta(&[("provider", &m.provider), ("model", &m.model)]);
            line.insert("error", sanitized(&message)?.slice(0, Some(300)));
            let _ = logger.warn(
                format!("Substituted model failed, asking the next member ({label})"),
                Some(line),
            );
            return Ok(());
        }

        if error.class == Some(ErrorClass::FirstResponseTimeout)
            && let (Some(m), Some(unresponsive)) = (meta_i, &self.on_model_unresponsive)
        {
            unresponsive(&m.provider, &m.model)?;
        }

        let quota_hard_stop = matches!(error.class, Some(ErrorClass::QuotaExhausted { .. }))
            || is_quota_hard_stop_message(&message)?;
        let single = self.seat_count() == 1;
        // A refused key is benched before the redundancy check below reads the chain.
        if is_credential_rejection(&error)? {
            let successor = self.health.live_successor(&self.names(), &name);
            self.health
                .record_credential_rejected(&name, &message, Some(successor))
                .map_err(super::classify::threw)?;
        } else {
            self.record_seat_failure(provider, &error, &message)?;
        }

        self.health.reset_thinking_success_counter(&name);
        self.watch_redundancy();

        let reasoning_timeout = is_reasoning_timeout(&message, provider)?;
        if reasoning_timeout {
            let _ = logger.warn(
                format!("Possible reasoning model timeout ({label})"),
                Some(meta(&[
                    ("provider", &name),
                    ("hint", "Reasoning models may need more time than the API proxy allows. Consider adding a faster fallback provider or reducing prompt complexity."),
                ])),
            );
            // A lone provider: turn thinking off for later calls.
            if single && !self.health.is_thinking_disabled(&name) {
                self.health.disable_thinking(&name);
                let _ = logger.warn(
                    "Auto-disabled thinking for single provider after reasoning timeout",
                    Some(meta(&[("provider", &name)])),
                );
            }
        }

        // Sanitized at each site that says it, as the original calls it.
        let failure = || -> Result<Meta, AppError> {
            let mut line = meta(&[("provider", &name)]);
            line.insert("error", sanitized(&message)?);
            Ok(line)
        };
        let shown = || Ok::<_, AppError>(sanitized(&message)?.to_string_lossy());
        // A stream that delivered output does not fail over.
        if mid_stream {
            let _ = logger.error(
                format!("Mid-stream failure after partial output ({label}), not trying fallbacks"),
                Some(failure()?),
            );
            return Err(error);
        }

        if is_credential_rejection(&error)? {
            let _ = logger.error(
                format!("Provider credential rejected; benched for this session ({label})"),
                Some(failure()?),
            );
            return Ok(());
        }

        if is_non_retryable_request_error(&error)? {
            let _ = logger.error(
                format!("Non-retryable provider error ({label}), not trying fallbacks"),
                Some(failure()?),
            );
            return Err(run.with_lost(error));
        }

        let remaining: Vec<String> = later
            .iter()
            .map(|p| p.name())
            .filter(|p| self.health.is_available(p))
            .collect();
        let next = remaining.first();

        // The same dead signal as at the top of the turn.
        if run.call.signal().is_some_and(|s| s.aborted()) && next.is_some() {
            return Err(run.with_lost(error));
        }

        if quota_hard_stop {
            let Some(next) = next else {
                let mut line = failure()?;
                line.insert("totalProviders", self.providers.len() as f64);
                let _ = logger.error(
                    format!("Provider usage quota exhausted, no available provider ({label})"),
                    Some(line),
                );
                return Err(AppError::new(format!(
                    "Provider \"{name}\": {} — no available provider",
                    shown()?
                )));
            };
            let mut line = meta(&[("failedProvider", &name), ("nextProvider", next)]);
            line.insert("error", sanitized(&message)?);
            let _ = logger.warn(
                format!("Provider usage quota exhausted, failing over ({label})"),
                Some(line),
            );
            return Ok(());
        }

        let Some(next) = next else {
            if reasoning_timeout && single {
                let disabled = self.health.is_thinking_disabled(&name);
                let hint = format!(
                    "Reasoning models (e.g. MiniMax) may exceed the API proxy timeout during extended thinking. {}To fix: (1) configure a fallback provider via PROVIDER_CHAIN (e.g. PROVIDER_CHAIN=minimax,openai), or (2) increase the provider's timeout/proxy limit.",
                    if disabled {
                        "Thinking has been auto-disabled for future retries. "
                    } else {
                        ""
                    }
                );
                let mut line = failure()?;
                line.insert("hint", hint.as_str());
                line.insert("thinkingDisabled", disabled);
                let _ = logger.error(
                    format!("Reasoning model timeout with no fallback ({label})"),
                    Some(line),
                );
                return Err(AppError::new(format!(
                    "Provider \"{name}\" timed out during reasoning with no fallback available. {hint} Original error: {}",
                    shown()?
                )));
            }
            let mut line = failure()?;
            line.insert("totalProviders", self.providers.len() as f64);
            let _ = logger.error(format!("All providers failed ({label})"), Some(line));
            return Err(run.with_lost(AppError::new(format!(
                "All providers failed. Last error: {}",
                shown()?
            ))));
        };

        let _ = logger.warn(
            format!("Provider failed ({label}), trying next healthy provider"),
            Some(meta(&[
                ("failedProvider", &name),
                ("nextProvider", next),
                ("error", &message),
            ])),
        );
        Ok(())
    }

    /// Warns once per collapse when at most one working provider is left, so a dead
    /// fallback is surfaced.
    fn watch_redundancy(&self) {
        let seats = distinct(&self.providers);
        if seats.len() <= 1 {
            return;
        }
        let live: Vec<String> = seats
            .iter()
            .map(|p| p.name())
            .filter(|p| self.health.is_available(p))
            .collect();
        if live.len() <= 1 && !self.spof_warned.get() {
            self.spof_warned.set(true);
            let mut line = Meta::new();
            line.insert("configured", seats.len() as f64);
            line.insert("available", live.len() as f64);
            line.insert("liveProvider", live.first().map_or("none", String::as_str));
            line.insert(
                "hint",
                "A configured fallback is failing health (e.g. expired key or unsupported model). Fix it via PROVIDER_CHAIN / credentials so the chain keeps redundancy.",
            );
            if let Ok(logger) = get_logger() {
                let _ = logger.warn(
                    "Provider chain collapsed to a single working provider — no real fallback remains",
                    Some(line),
                );
            }
        } else if live.len() > 1 && self.spof_warned.get() {
            self.spof_warned.set(false);
        }
    }
}

//! One attempt on one member: the first-response budget, and the second chance of a lone
//! provider that went silent.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, StreamCallback, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, supports_streaming,
};
use sb_contracts::common::fetch_with_retry::BackoffInfo;
use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_js::number::number_to_string;
use sb_log::{Meta, get_logger};
use sb_net::common::fetch_with_retry::sleep;
use sb_rt::{
    AbortController, AbortReason, AbortSignal, Task, TimerHandle, set_timeout, start, yield_now,
};

use super::Inner;
use crate::agents::providers::selection::chain_model_failure::{
    first_response_timeout_error, rate_limited_error,
};

/// For a first-response stall: the whole budget is already spent.
const FIRST_RESPONSE_STALL_RETRY_DELAY_MS: f64 = 2_000.0;

/// The caller's call, as each member is handed it.
pub(super) struct Call {
    pub(super) system_prompt: JsString,
    pub(super) tools: Vec<ToolDefinition>,
    pub(super) options: Option<ProviderCallOptions>,
    /// `chatStream` when set.
    pub(super) on_chunk: Option<StreamCallback>,
}

/// Why an attempt failed.
#[derive(Clone)]
pub(super) struct AttemptError {
    pub(super) error: AppError,
    /// A stream that failed after output reached the consumer.
    pub(super) mid_stream: bool,
}

impl From<AppError> for AttemptError {
    fn from(error: AppError) -> Self {
        Self {
            error,
            mid_stream: false,
        }
    }
}

pub(super) type Attempted = Result<ProviderResponse, AttemptError>;

/// What a single provider attempt is handed.
#[derive(Clone)]
struct AttemptControl {
    mark_activity: Rc<dyn Fn()>,
    on_backoff: Rc<dyn Fn(BackoffInfo)>,
    timeout_signal: Option<AbortSignal>,
}

impl Call {
    pub(super) fn external_signal(&self) -> Option<AbortSignal> {
        self.options.as_ref()?.external_signal.clone()
    }

    pub(super) fn signal(&self) -> Option<AbortSignal> {
        self.options.as_ref()?.signal.clone()
    }

    /// The caller's options with the attempt's timeout signal and backoff handler.
    fn options_for(&self, control: &AttemptControl) -> ProviderCallOptions {
        let mut options = self.options.clone().unwrap_or_default();
        if let Some(timeout) = &control.timeout_signal {
            options.signal = Some(match &options.signal {
                Some(signal) => AbortSignal::any(&[signal.clone(), timeout.clone()]),
                None => timeout.clone(),
            });
        }
        // The chain listening for a 429 wait must not silence a caller that listens too.
        let own = control.on_backoff.clone();
        options.hooks.on_backoff = Some(match options.hooks.on_backoff.take() {
            Some(caller) => Rc::new(move |info: BackoffInfo| {
                own(info.clone());
                caller(info);
            }),
            None => own,
        });
        options
    }

    fn begin(
        &self,
        provider: Rc<dyn IAIProvider>,
        messages: Vec<ConversationMessage>,
        control: &AttemptControl,
    ) -> Task<Attempted> {
        let options = self.options_for(control);
        let system_prompt = self.system_prompt.clone();
        let tools = self.tools.clone();
        let Some(on_chunk) = self.on_chunk.clone() else {
            return start(async move {
                provider
                    .chat(&system_prompt, messages, tools, Some(options))
                    .await
                    .map_err(AttemptError::from)
            });
        };
        // Whether this attempt already put a byte in the consumer's hands. Once true, its
        // failure does not fail over: the consumer is holding half a response.
        let emitted = Rc::new(Cell::new(false));
        let attempt = match supports_streaming(provider.clone()) {
            Some(streaming) => {
                let mark = control.mark_activity.clone();
                let emitted = emitted.clone();
                let relay: StreamCallback = Rc::new(move |chunk: JsString| {
                    // An empty chunk is a liveness heartbeat: it forfeits nothing.
                    mark();
                    if !chunk.is_empty() {
                        emitted.set(true);
                    }
                    on_chunk(chunk);
                });
                start(async move {
                    streaming
                        .chat_stream(&system_prompt, messages, tools, relay, Some(options))
                        .await
                })
            }
            None => start(async move {
                provider
                    .chat(&system_prompt, messages, tools, Some(options))
                    .await
            }),
        };
        // `attempt.catch(..)`
        // A rejection passes through the handler's own rejected promise: two more turns.
        start(async move {
            match attempt.await {
                Ok(response) => Ok(response),
                Err(error) => {
                    let mid_stream = emitted.get();
                    yield_now().await;
                    yield_now().await;
                    Err(AttemptError { error, mid_stream })
                }
            }
        })
    }
}

#[derive(Default)]
struct Watch {
    timer: RefCell<Option<TimerHandle>>,
    settled: Cell<bool>,
    disarmed: Cell<bool>,
    /// The provider's own retry wrapper hit a 429 and waited on purpose.
    rate_limited: Cell<bool>,
}

impl Watch {
    fn clear(&self) {
        if let Some(timer) = self.timer.borrow_mut().take() {
            timer.clear();
        }
    }

    fn arm(self: &Rc<Self>, ms: f64, fire: &Rc<dyn Fn()>) {
        let fire = fire.clone();
        let timer = set_timeout(ms, move || fire());
        *self.timer.borrow_mut() = Some(timer);
    }
}

fn declared_budget(provider: &Rc<dyn IAIProvider>) -> Option<f64> {
    provider
        .capabilities()
        .first_response_timeout_ms
        .filter(|ms| ms.is_finite() && *ms > 0.0)
}

impl Inner {
    /// For a recovery probe: a provider that told us how long it needs is believed.
    pub(super) fn probe_budget_for(provider: &Rc<dyn IAIProvider>) -> f64 {
        const DEFAULT_PROBE_TIMEOUT_MS: f64 = 15_000.0;
        declared_budget(provider).unwrap_or(DEFAULT_PROBE_TIMEOUT_MS)
    }

    /// One attempt under a first-response hard timeout.
    pub(super) async fn run_attempt_with_timeout(
        self: Rc<Self>,
        provider: Rc<dyn IAIProvider>,
        call: Rc<Call>,
        messages: Vec<ConversationMessage>,
    ) -> Attempted {
        if self.attempt_timeout_ms <= 0.0 {
            let control = AttemptControl {
                mark_activity: Rc::new(|| {}),
                on_backoff: Rc::new(|_| {}),
                timeout_signal: None,
            };
            let attempt = call.begin(provider, messages, &control);
            yield_now().await;
            return attempt.await;
        }
        // Per provider; a declared value wins outright.
        let budget_ms = declared_budget(&provider).unwrap_or(self.attempt_timeout_ms);
        let controller = Rc::new(AbortController::new());
        let watch = Rc::new(Watch::default());
        let result: Task<Attempted> = Task::pending();

        let fire: Rc<dyn Fn()> = {
            let (watch, controller, result) = (watch.clone(), controller.clone(), result.clone());
            let name = provider.name();
            Rc::new(move || {
                if watch.settled.get() {
                    return;
                }
                controller.abort(AbortReason::Aborted);
                let budget = number_to_string(budget_ms);
                let error = if watch.rate_limited.get() {
                    rate_limited_error(format!(
                        "Provider \"{name}\" rate-limited (HTTP 429) — retry backoff exceeded the {budget}ms first-response budget"
                    ))
                } else {
                    first_response_timeout_error(format!(
                        "Provider \"{name}\" sent no response within {budget}ms (unresponsive endpoint or model)"
                    ))
                };
                result.settle(Err(error.into()));
            })
        };
        // The first byte of a stream clears the timer for good.
        let mark_activity: Rc<dyn Fn()> = {
            let watch = watch.clone();
            Rc::new(move || {
                watch.disarmed.set(true);
                watch.clear();
            })
        };
        // A deliberate backoff extends the deadline by its length.
        let on_backoff: Rc<dyn Fn(BackoffInfo)> = {
            let (watch, fire) = (watch.clone(), fire.clone());
            Rc::new(move |info: BackoffInfo| {
                if watch.settled.get() || watch.disarmed.get() {
                    return;
                }
                if info.status == 429.0 {
                    watch.rate_limited.set(true);
                }
                watch.clear();
                let extend = if info.delay_ms.is_finite() && info.delay_ms > 0.0 {
                    info.delay_ms
                } else {
                    0.0
                };
                watch.arm(budget_ms + extend, &fire);
            })
        };

        watch.arm(budget_ms, &fire);
        let control = AttemptControl {
            mark_activity,
            on_backoff,
            timeout_signal: Some(controller.signal().clone()),
        };
        let attempt = call.begin(provider, messages, &control);
        {
            let (watch, result) = (watch.clone(), result.clone());
            // `.then(..).catch(..)`: a failure takes one more turn than an answer.
            start(async move {
                let outcome = attempt.await;
                if outcome.is_err() {
                    yield_now().await;
                }
                watch.settled.set(true);
                result.settle(outcome);
            });
        }
        let outcome = result.await;
        watch.clear();
        outcome
    }

    /// One attempt, and a second one if the provider went silent and there is nowhere
    /// else to go.
    pub(super) async fn attempt_surviving_one_stall(
        self: Rc<Self>,
        provider: Rc<dyn IAIProvider>,
        call: Rc<Call>,
        messages: Vec<ConversationMessage>,
        later: Vec<Rc<dyn IAIProvider>>,
        label: &'static str,
    ) -> Attempted {
        let external = call.external_signal();
        let first = start(self.clone().run_attempt_with_timeout(
            provider.clone(),
            call.clone(),
            messages.clone(),
        ))
        .await;
        let failed = match first {
            Ok(response) => return Ok(response),
            Err(failed) => failed,
        };
        let silent =
            !failed.mid_stream && failed.error.class == Some(ErrorClass::FirstResponseTimeout);
        if !silent || external.as_ref().is_some_and(AbortSignal::aborted) {
            return Err(failed);
        }
        if later.iter().any(|p| self.health.is_available(&p.name())) {
            return Err(failed);
        }

        let mut meta = Meta::new();
        meta.insert("provider", provider.name());
        if let Ok(logger) = get_logger() {
            let _ = logger.warn(
                format!("The only live provider went silent; asking once more ({label})"),
                Some(meta),
            );
        }
        sleep(FIRST_RESPONSE_STALL_RETRY_DELAY_MS, external.as_ref())
            .await
            .map_err(|thrown| AttemptError::from(AppError::from(thrown)))?;
        let again = start(self.run_attempt_with_timeout(provider, call, messages));
        yield_now().await;
        again.await
    }
}

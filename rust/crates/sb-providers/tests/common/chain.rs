//! The shared world of the W3-PRV3 tests: a clock that only moves when told to, the process
//! logger read back, a health registry and a scripted provider.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, StreamCallback,
    TokenUsage, ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::common::fetch_with_retry::BackoffInfo;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_rt::{AbortSignal, run, sleep, use_virtual_time};

static SERIAL: Mutex<()> = Mutex::new(());
static MARKS: Mutex<u64> = Mutex::new(0);

pub fn logger() -> &'static sb_log::Logger {
    static DIR: OnceLock<sb_replay::TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| sb_replay::TempDir::new().unwrap());
    sb_log::create_logger("debug", &dir.join("test.log")).unwrap()
}

/// One test at a time in a binary (the log is the process's), on its own thread.
pub fn world<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    let _serial: MutexGuard<'_, ()> = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let logger = logger();
    let mark = {
        let mut marks = MARKS.lock().unwrap_or_else(PoisonError::into_inner);
        *marks += 1;
        format!("-- test {}", *marks)
    };
    logger.info(mark.as_str(), None).unwrap();
    let joined = std::thread::spawn(move || {
        run(async move {
            use_virtual_time();
            test().await;
        })
        .unwrap();
    })
    .join();
    if let Err(panic) = joined {
        std::panic::resume_unwind(panic);
    }
}

/// One line logged by the running test.
#[derive(Debug, Clone)]
pub struct Line {
    pub level: &'static str,
    pub message: String,
    /// The meta, as JSON.
    pub meta: String,
}

pub fn logs() -> Vec<Line> {
    let entries = logger().ring_buffer();
    let start = entries
        .iter()
        .rposition(|e| e.message.to_string_lossy().starts_with("-- test "))
        .map_or(0, |i| i + 1);
    entries[start..]
        .iter()
        .map(|e| Line {
            level: e.level.name(),
            message: e.message.to_string_lossy(),
            meta: e.meta.clone().map_or_else(String::new, |m| {
                sb_js::json::stringify(&Value::Object(m)).unwrap_or_default()
            }),
        })
        .collect()
}

/// The lines at `level` whose message holds `part`.
pub fn logged(level: &str, part: &str) -> Vec<Line> {
    logs()
        .into_iter()
        .filter(|l| l.level == level && l.message.contains(part))
        .collect()
}

pub fn health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

pub fn user(text: &str) -> Vec<ConversationMessage> {
    vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text(JsString::from(text)),
    })]
}

pub fn caps() -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens: 4096.0,
        streaming: false,
        tool_calling: true,
        system_prompt: true,
        ..ProviderCapabilities::default()
    }
}

pub fn usage(input: f64, output: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        ..TokenUsage::default()
    }
}

pub fn response(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: JsString::from(text),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(usage(10.0, 5.0)),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

/// What one call of a scripted provider does.
#[derive(Clone)]
pub enum Act {
    Answer(ProviderResponse),
    Fail(AppError),
    /// Never settles, and ignores any abort.
    Hang,
    /// Waits, then does the next act.
    After(f64, Box<Act>),
    /// Reports a retry backoff to the caller, waits its delay, then does the next act.
    Backoff(f64, f64, Box<Act>),
    /// Hands these chunks to the stream callback, then does the next act.
    Chunks(Vec<&'static str>, Box<Act>),
}

impl Act {
    pub fn text(text: &str) -> Self {
        Act::Answer(response(text))
    }

    pub fn fail(message: &str) -> Self {
        Act::Fail(AppError::new(message))
    }

    pub fn after(ms: f64, next: Act) -> Self {
        Act::After(ms, Box::new(next))
    }

    pub fn backoff(status: f64, delay_ms: f64, next: Act) -> Self {
        Act::Backoff(status, delay_ms, Box::new(next))
    }

    pub fn chunks(chunks: Vec<&'static str>, next: Act) -> Self {
        Act::Chunks(chunks, Box::new(next))
    }
}

/// A call a scripted provider saw.
#[derive(Clone)]
pub struct Seen {
    pub at: f64,
    pub streamed: bool,
    pub system_prompt: String,
    pub messages: Vec<ConversationMessage>,
    pub signal: Option<AbortSignal>,
    pub external_signal: Option<AbortSignal>,
}

/// A `vi.fn()` provider: the acts are used in turn and the last one repeats.
pub struct Scripted {
    pub name: String,
    pub capabilities: RefCell<ProviderCapabilities>,
    acts: RefCell<VecDeque<Act>>,
    pub calls: RefCell<Vec<Seen>>,
    pub disable_thinking: Cell<Option<bool>>,
    /// `healthCheck`, when the stand-in has one.
    pub healthy: RefCell<Option<Result<bool, AppError>>>,
    /// `listModels`, when the stand-in has one.
    pub models: RefCell<Option<Result<Vec<String>, AppError>>>,
}

impl Scripted {
    pub fn new(name: &str, acts: Vec<Act>) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            capabilities: RefCell::new(caps()),
            acts: RefCell::new(acts.into()),
            calls: RefCell::default(),
            disable_thinking: Cell::new(None),
            healthy: RefCell::default(),
            models: RefCell::default(),
        })
    }

    pub fn answering(name: &str, text: &str) -> Rc<Self> {
        Self::new(name, vec![Act::text(text)])
    }

    pub fn failing(name: &str, message: &str) -> Rc<Self> {
        Self::new(name, vec![Act::fail(message)])
    }

    /// One that has `chatStream`.
    pub fn streaming(name: &str, acts: Vec<Act>) -> Rc<Self> {
        let provider = Self::new(name, acts);
        provider.capabilities.borrow_mut().streaming = true;
        provider
    }

    pub fn count(&self) -> usize {
        self.calls.borrow().len()
    }

    async fn call(
        &self,
        streamed: bool,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        on_chunk: Option<StreamCallback>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let options = options.unwrap_or_default();
        self.calls.borrow_mut().push(Seen {
            at: sb_rt::date_now(),
            streamed,
            system_prompt: system_prompt.to_string_lossy(),
            messages,
            signal: options.signal.clone(),
            external_signal: options.external_signal.clone(),
        });
        let mut act = {
            let mut acts = self.acts.borrow_mut();
            if acts.len() > 1 {
                acts.pop_front().unwrap()
            } else {
                acts.front().cloned().unwrap()
            }
        };
        loop {
            act = match act {
                Act::Answer(response) => return Ok(response),
                Act::Fail(error) => return Err(error),
                Act::Hang => {
                    let never: sb_rt::Task<()> = sb_rt::Task::pending();
                    never.await;
                    unreachable!()
                }
                Act::After(ms, next) => {
                    sleep(ms).await;
                    *next
                }
                Act::Backoff(status, delay_ms, next) => {
                    if let Some(on_backoff) = &options.hooks.on_backoff {
                        on_backoff(BackoffInfo {
                            status,
                            delay_ms,
                            rate_limit: None,
                        });
                    }
                    sleep(delay_ms).await;
                    *next
                }
                Act::Chunks(chunks, next) => {
                    if let Some(on_chunk) = &on_chunk {
                        for chunk in chunks {
                            on_chunk(JsString::from(chunk));
                        }
                    }
                    *next
                }
            };
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.borrow().clone()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.call(false, system_prompt, messages, None, options)
            .await
    }

    fn health_check(&self) -> Option<LocalFuture<'_, Result<bool, AppError>>> {
        let healthy = self.healthy.borrow().clone()?;
        Some(Box::pin(async move { healthy }))
    }

    fn list_models(&self) -> Option<LocalFuture<'_, Result<Vec<String>, AppError>>> {
        let models = self.models.borrow().clone()?;
        Some(Box::pin(async move { models }))
    }

    fn set_disable_thinking(&self, on: bool) {
        self.disable_thinking.set(Some(on));
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Scripted {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.call(true, system_prompt, messages, Some(on_chunk), options)
            .await
    }
}

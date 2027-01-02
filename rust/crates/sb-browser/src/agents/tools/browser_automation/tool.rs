//! `BrowserAutomationTool`: the tool's face, its state and the action router.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::{ITool, null_input_error};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_log::logger::Logger;
use sb_log::{Meta, MetaValue, get_logger};
use sb_rt::{Task, TimerHandle, start};
use sb_security::security::browser_security::{
    BrowserRateLimiter, BrowserSecurityConfig, BrowserSessionManager, PinnedTransport,
    TargetResolver,
};

use super::actions;
use super::error::BrowserError;
use super::host::BrowserType;
use super::js_value::js_text;
use super::navigation::handle_navigate;
use super::session::{
    SessionState, browser_session_key, close_session, load_config, start_cleanup_interval,
};

const NAME: &str = "browser_automation";
const DESCRIPTION: &str = "Automate browser actions using Playwright. Actions: navigate, click, type, fill, select, scroll, screenshot, evaluate, wait, get_content, download.";

const INPUT_SCHEMA: &str = r#"{"type":"object","properties":{"action":{"type":"string","enum":["navigate","click","type","fill","select","scroll","screenshot","evaluate","wait","get_content","download"],"description":"The browser action to perform"},"url":{"type":"string","description":"URL for navigate or download actions"},"selector":{"type":"string","description":"CSS selector for element interactions"},"text":{"type":"string","description":"Text to type (for type action)"},"value":{"type":"string","description":"Value to fill (for fill action)"},"option":{"type":"string","description":"Option value to select (for select action)"},"direction":{"type":"string","enum":["up","down","left","right"],"description":"Scroll direction"},"amount":{"type":"number","description":"Scroll amount in pixels or wait time in ms"},"waitFor":{"type":"string","description":"Selector to wait for (for wait action)"},"timeout":{"type":"number","description":"Timeout in milliseconds"},"fullPage":{"type":"boolean","description":"Take full page screenshot"},"script":{"type":"string","description":"JavaScript to evaluate"},"downloadPath":{"type":"string","description":"Local path to save downloaded file"},"headers":{"type":"object","description":"Custom headers for navigation"},"viewport":{"type":"object","properties":{"width":{"type":"number"},"height":{"type":"number"}},"description":"Viewport dimensions"}},"required":["action"]}"#;

/// What the tool is given: `playwright`, `undici` and `dns.lookup` of the original.
pub struct BrowserToolDeps {
    pub chromium: Rc<dyn BrowserType>,
    pub transport: Rc<dyn PinnedTransport>,
    pub resolver: Option<TargetResolver>,
}

pub(super) struct Inner {
    pub deps: BrowserToolDeps,
    pub sessions: RefCell<LinkedHashMap<String, Rc<SessionState>>>,
    /// The lock of each session, with a ticket that tells one from the next.
    pub session_locks: RefCell<LinkedHashMap<String, (u64, Task<()>)>>,
    pub next_lock: Cell<u64>,
    pub rate_limiter: RefCell<BrowserRateLimiter>,
    pub session_manager: RefCell<BrowserSessionManager>,
    pub config: BrowserSecurityConfig,
    pub logger: &'static Logger,
}

pub struct BrowserAutomationTool {
    pub(super) inner: Rc<Inner>,
    cleanup_interval: RefCell<Option<TimerHandle>>,
}

impl BrowserAutomationTool {
    /// `new BrowserAutomationTool()`; it arms timers, so it is made on the runtime.
    pub fn new(deps: BrowserToolDeps) -> Result<Self, AppError> {
        let config = load_config();
        let rate_limiter = BrowserRateLimiter::new(Some(config.max_operations_per_minute));
        let session_manager = BrowserSessionManager::new(Some(config.max_concurrent_sessions))
            .map_err(|e| AppError::new(e.to_string()))?;
        let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let inner = Rc::new(Inner {
            deps,
            sessions: RefCell::default(),
            session_locks: RefCell::default(),
            next_lock: Cell::new(0),
            rate_limiter: RefCell::new(rate_limiter),
            session_manager: RefCell::new(session_manager),
            config,
            logger,
        });
        let cleanup_interval = RefCell::new(Some(start_cleanup_interval(&inner)));
        Ok(Self {
            inner,
            cleanup_interval,
        })
    }

    pub async fn close_session(&self, session_id: &str) -> Result<(), AppError> {
        start(close_session(self.inner.clone(), session_id.to_owned())).await
    }

    pub async fn dispose(&self) -> Result<(), AppError> {
        if let Some(interval) = self.cleanup_interval.borrow_mut().take() {
            interval.clear();
        }
        let ids: Vec<String> = self.inner.sessions.borrow().keys().cloned().collect();
        for session_id in ids {
            self.close_session(&session_id).await?;
        }
        self.inner.rate_limiter.borrow_mut().dispose();
        Ok(())
    }

    /// `execute(input, context)`: it never throws.
    pub async fn run(&self, input: Object, context: ToolContext) -> ToolExecutionResult {
        start(execute(self.inner.clone(), Rc::new(input), context)).await
    }
}

/// Counts the call; the refusal when this minute's calls are used up.
fn rate_limited(inner: &Inner, session_id: &str) -> Option<ToolExecutionResult> {
    let check = inner.rate_limiter.borrow().check_limit(session_id);
    if check.allowed {
        return None;
    }
    let seconds = (check.retry_after_ms.unwrap_or(60_000.0) / 1000.0).ceil();
    Some(failed(format!(
        "Rate limit exceeded. Try again in {} seconds.",
        number_to_string(seconds)
    )))
}

async fn execute(inner: Rc<Inner>, input: Rc<Object>, context: ToolContext) -> ToolExecutionResult {
    let session_id = browser_session_key(&context);

    if let Some(refused) = rate_limited(&inner, &session_id) {
        return refused;
    }

    let action = field(&input, "action");
    let outcome = start(execute_action(
        inner.clone(),
        input,
        action.clone(),
        session_id,
        Rc::new(context),
    ))
    .await;
    match outcome {
        Ok(result) => result,
        Err(error) => {
            let message = error.to_string();
            let _ = inner.logger.error(
                "Browser automation error",
                Some(meta([
                    ("action", action.into()),
                    ("error", message.as_str().into()),
                ])),
            );
            failed(format!("Browser automation error: {message}"))
        }
    }
}

async fn execute_action(
    inner: Rc<Inner>,
    input: Rc<Object>,
    action: Value,
    session_id: String,
    context: Rc<ToolContext>,
) -> Result<ToolExecutionResult, BrowserError> {
    let name = match &action {
        Value::String(name) => name.to_string_lossy(),
        _ => String::new(),
    };
    let id = session_id;
    match name.as_str() {
        "navigate" => start(handle_navigate(inner, input, id)).await,
        "click" => start(actions::handle_click(inner, input, id)).await,
        "type" => start(actions::handle_type(inner, input, id)).await,
        "fill" => start(actions::handle_fill(inner, input, id)).await,
        "select" => start(actions::handle_select(inner, input, id)).await,
        "scroll" => start(actions::handle_scroll(inner, input, id)).await,
        "screenshot" => start(actions::handle_screenshot(inner, input, id, context)).await,
        "evaluate" => start(actions::handle_evaluate(inner, input, id)).await,
        "wait" => start(actions::handle_wait(inner, input, id)).await,
        "get_content" => start(actions::handle_get_content(inner, id)).await,
        "download" => start(actions::handle_download(inner, input, id, context)).await,
        _ => {
            let mut content = JsString::from("Unknown action: ");
            content.push(&js_text(&action)?);
            Ok(failed(content))
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for BrowserAutomationTool {
    fn name(&self) -> String {
        NAME.to_owned()
    }

    fn description(&self) -> String {
        DESCRIPTION.to_owned()
    }

    fn input_schema(&self) -> Object {
        match &sb_js::json::parse(INPUT_SCHEMA) {
            Ok(Value::Object(schema)) => schema.clone(),
            _ => Object::new(),
        }
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(self.run(input, context).await)
    }
}

impl ITool for BrowserAutomationTool {
    /// The call is counted before the input is read.
    fn execute_raw(
        &self,
        input: &Value,
        context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        let context = context.clone();
        matches!(input, Value::Null).then(|| {
            Box::pin(async move {
                rate_limited(&self.inner, &browser_session_key(&context))
                    .ok_or_else(|| null_input_error("action"))
            }) as LocalFuture<'_, _>
        })
    }
}

/// `input[name]`.
pub(super) fn field(input: &Object, name: &str) -> Value {
    input.get(name).cloned().unwrap_or(Value::Undefined)
}

pub(super) fn meta<const N: usize>(entries: [(&str, MetaValue); N]) -> Meta {
    entries.into_iter().collect()
}

fn with_extra(extra: Object) -> ToolResultMetadata {
    ToolResultMetadata {
        extra,
        ..ToolResultMetadata::default()
    }
}

/// `{ content, metadata }`.
pub(super) fn done(content: JsString, metadata: Option<Object>) -> ToolExecutionResult {
    ToolExecutionResult {
        content,
        is_error: None,
        metadata: metadata.map(with_extra),
    }
}

/// `{ content, isError: true }`.
pub(super) fn failed(content: impl Into<JsString>) -> ToolExecutionResult {
    ToolExecutionResult {
        content: content.into(),
        is_error: Some(true),
        metadata: None,
    }
}

/// The error result that names where a refused navigation went.
pub(super) fn redirected(message: String, url: &Value, final_url: &str) -> ToolExecutionResult {
    let mut metadata = Object::new();
    metadata.insert("url", url.clone());
    metadata.insert("redirectedTo", Value::String(final_url.into()));
    ToolExecutionResult {
        metadata: Some(with_extra(metadata)),
        ..failed(message)
    }
}

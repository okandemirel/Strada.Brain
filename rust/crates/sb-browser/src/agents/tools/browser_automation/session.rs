//! The browser sessions: their configuration, keys, locks and lifetime.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{Object, Value};
use sb_js::number::parse_int;
use sb_log::logger::error_value;
use sb_log::{Meta, MetaValue};
use sb_rt::{Task, date_now, set_interval, start};
use sb_security::security::browser_security::{
    BrowserSecurityConfig, PublicTargetOptions, TargetUrl, assert_public_target,
};

use super::credentials::{OriginCredentials, VettedSlot, take_vetted_document};
use super::error::{BrowserError, thrown};
use super::fetch_body::normalize_url;
use super::host::{Browser, BrowserContext, ContextOptions, Page, PolicyContext, PolicyPage};
use super::js_value::{js_str, or_else};
use super::policy::{NetworkPolicyOptions, POLICY_CONTEXT_SERVICE_WORKERS, install_network_policy};
use super::tool::{Inner, failed, meta};

/// Idle time after which a session is closed, and how often that is looked at.
const CLEANUP_INTERVAL_MS: f64 = 300_000.0;
const SESSION_IDLE_TIMEOUT_MS: f64 = 30.0 * 60.0 * 1000.0;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

/// Requested URL -> vetted final URL, in the order the redirects were refused.
pub(super) type Redirects = Rc<RefCell<LinkedHashMap<String, String>>>;

pub(super) struct SessionState {
    pub browser: Rc<dyn Browser>,
    pub context: Rc<dyn BrowserContext>,
    pub page: Rc<dyn Page>,
    pub last_used: Cell<f64>,
    /// Document requests refused because the chain left the requested origin.
    pub cross_origin_redirects: Redirects,
    /// Document requests refused because the chain ended on another URL of the same origin.
    pub same_origin_redirects: Redirects,
    /// The box the network policy reads the agent's credentials out of on every request.
    pub credentials: Rc<RefCell<Option<OriginCredentials>>>,
    /// The response a refused same-origin redirect already fetched, for ONE delivery.
    pub vetted_document: Rc<VettedSlot>,
}

fn env_int(name: &str, default: &str) -> f64 {
    let value = std::env::var_os(name).map(|v| v.to_string_lossy().into_owned());
    parse_int(value.as_deref().unwrap_or(default), 10)
}

pub(super) fn load_config() -> BrowserSecurityConfig {
    BrowserSecurityConfig {
        max_navigation_time_ms: env_int("BROWSER_TIMEOUT_MS", "30000"),
        max_screenshot_size_mb: env_int("BROWSER_SCREENSHOT_MAX_SIZE_MB", "10"),
        max_download_size_mb: env_int("BROWSER_DOWNLOAD_MAX_SIZE_MB", "50"),
        max_concurrent_sessions: env_int("BROWSER_MAX_CONCURRENT", "5"),
        max_operations_per_minute: 60.0,
        ..BrowserSecurityConfig::default()
    }
}

/// Which browser a call drives: a session, or else a chat and its user, gets its own; a call
/// with neither keeps the directory key.
pub fn browser_session_key(context: &ToolContext) -> String {
    let pair = |id: &str| {
        let user = context
            .user_id
            .as_ref()
            .map_or(Value::Null, |user| Value::String(user.as_str().into()));
        let pair = Value::Array(vec![Value::String(id.into()), user]);
        sb_js::json::stringify(&pair).unwrap_or_default()
    };
    if let Some(id) = context.session_id.as_deref().filter(|id| !id.is_empty()) {
        return format!("session:{}", pair(id));
    }
    if let Some(id) = context.chat_id.as_deref().filter(|id| !id.is_empty()) {
        return format!("chat:{}", pair(id));
    }
    context.working_directory.clone()
}

pub(super) fn resolver_options(inner: &Inner) -> PublicTargetOptions {
    PublicTargetOptions {
        resolver: inner.deps.resolver.clone(),
    }
}

/// The resolved-target policy for a tool-supplied URL: an error result when it is refused.
pub(super) async fn check_resolved_target(
    inner: Rc<Inner>,
    url: Value,
) -> Result<Option<ToolExecutionResult>, BrowserError> {
    // A value that is not a string is taken for a parsed `URL`, which has no protocol.
    let Value::String(url) = &url else {
        return Ok(Some(failed(
            "URL validation failed: Protocol \"undefined\" is not allowed (http/https only)",
        )));
    };
    let url = url.to_string_lossy();
    match assert_public_target(TargetUrl::Text(&url), resolver_options(&inner)).await {
        Ok(_) => Ok(None),
        Err(error) => Ok(Some(failed(format!("URL validation failed: {error}")))),
    }
}

pub(super) fn require_session(
    inner: &Inner,
    session_id: &str,
) -> Result<Rc<SessionState>, BrowserError> {
    let session = inner
        .sessions
        .borrow()
        .get(session_id)
        .cloned()
        .ok_or_else(|| thrown("No active browser session. Navigate to a page first."))?;
    session.last_used.set(date_now());
    Ok(session)
}

/// Runs `work` after every earlier holder of the session's lock has finished.
pub(super) async fn with_session_lock<T: Clone + 'static>(
    inner: Rc<Inner>,
    session_id: String,
    work: impl Future<Output = Result<T, AppError>> + 'static,
) -> Result<T, AppError> {
    let lock: Task<()> = Task::pending();
    let ticket = inner.next_lock.get();
    inner.next_lock.set(ticket + 1);
    let previous = inner
        .session_locks
        .borrow_mut()
        .insert(session_id.clone(), (ticket, lock.clone()));
    let previous = previous.map_or_else(
        || {
            let resolved = Task::pending();
            resolved.settle(());
            resolved
        },
        |(_, task)| task,
    );
    previous.await;
    let outcome = start(work).await;
    lock.settle(());
    // Clean up if no subsequent lock replaced this one.
    let mut locks = inner.session_locks.borrow_mut();
    if locks
        .get(&session_id)
        .is_some_and(|(held, _)| *held == ticket)
    {
        locks.remove(&session_id);
    }
    outcome
}

pub(super) async fn get_or_create_session(
    inner: Rc<Inner>,
    session_id: String,
    viewport: Value,
) -> Result<Rc<SessionState>, AppError> {
    let held = inner.sessions.borrow().get(&session_id).cloned();
    if let Some(session) = held {
        session.last_used.set(date_now());
        return Ok(session);
    }

    let headless = std::env::var_os("BROWSER_HEADLESS").is_none_or(|v| v != "false");
    let mut browser = None;
    let mut context = None;
    let outcome = create_session(
        &inner,
        &session_id,
        viewport,
        headless,
        &mut browser,
        &mut context,
    )
    .await;
    if outcome.is_err() {
        if let Some(context) = context {
            let _ = context.close().await;
        }
        if let Some(browser) = browser {
            let _ = browser.close().await;
        }
    }
    outcome
}

/// The body of the `try` of `getOrCreateSession`.
async fn create_session(
    inner: &Rc<Inner>,
    session_id: &str,
    viewport: Value,
    headless: bool,
    opened_browser: &mut Option<Rc<dyn Browser>>,
    opened_context: &mut Option<Rc<dyn BrowserContext>>,
) -> Result<Rc<SessionState>, AppError> {
    let browser = inner.deps.chromium.launch(headless).await?;
    *opened_browser = Some(browser.clone());

    let default_viewport = || {
        let mut size = Object::new();
        size.insert("width", Value::Number(1280.0));
        size.insert("height", Value::Number(720.0));
        Value::Object(size)
    };
    let context = browser
        .new_context(ContextOptions {
            viewport: or_else(&viewport, default_viewport()),
            user_agent: USER_AGENT.to_owned(),
            // A service worker would be an unpoliced network path out of the page.
            service_workers: POLICY_CONTEXT_SERVICE_WORKERS,
        })
        .await?;
    *opened_context = Some(context.clone());

    let page = context.new_page().await?;
    let cross_origin_redirects = Redirects::default();
    let same_origin_redirects = Redirects::default();
    let credentials: Rc<RefCell<Option<OriginCredentials>>> = Rc::default();
    let vetted_document: Rc<VettedSlot> = Rc::default();

    let options = policy_options(
        inner,
        session_id,
        &cross_origin_redirects,
        &same_origin_redirects,
        &credentials,
        &vetted_document,
    );
    let policy_context: Rc<dyn PolicyContext> = context.clone();
    let policy_page: Rc<dyn PolicyPage> = page.clone();
    start(install_network_policy(policy_context, policy_page, options)).await?;

    let session = Rc::new(SessionState {
        browser,
        context,
        page,
        last_used: Cell::new(date_now()),
        cross_origin_redirects,
        same_origin_redirects,
        credentials,
        vetted_document,
    });
    inner
        .sessions
        .borrow_mut()
        .insert(session_id.to_owned(), session.clone());
    inner
        .logger
        .info(
            "Created new browser session",
            Some(meta([("sessionId", session_id.into())])),
        )
        .map_err(|e| AppError::new(e.to_string()))?;
    Ok(session)
}

fn policy_options(
    inner: &Rc<Inner>,
    session_id: &str,
    cross: &Redirects,
    same: &Redirects,
    credentials: &Rc<RefCell<Option<OriginCredentials>>>,
    vetted: &Rc<VettedSlot>,
) -> NetworkPolicyOptions {
    // The policy lives as long as the context, which the tool owns.
    let tool = Rc::downgrade(inner);
    let id = session_id.to_owned();
    let close_on = |message: &'static str| {
        let tool = tool.clone();
        let id = id.clone();
        Rc::new(move |url: String, reason: String| {
            let tool = tool.upgrade();
            let id = id.clone();
            start(async move {
                let Some(tool) = tool else { return Ok(()) };
                let _ = tool
                    .logger
                    .warn(message, Some(url_reason(&id, &url, Some(&reason))));
                start(close_session(tool, id)).await
            })
        })
    };
    let warn = |message: &'static str| {
        let logger = inner.logger;
        let id = id.clone();
        move |url: &str, reason: Option<&str>| {
            let _ = logger.warn(message, Some(url_reason(&id, url, reason)));
        }
    };

    let mut options = NetworkPolicyOptions::new(
        inner.deps.transport.clone(),
        close_on("Browser navigated to a forbidden destination; closing session"),
    );
    options.resolver = inner.deps.resolver.clone();
    options.document_timeout_ms = Some(inner.config.max_navigation_time_ms);
    let held = credentials.clone();
    options.origin_credentials = Some(Rc::new(move || held.borrow().clone()));
    let blocked = warn("Browser request blocked by network policy");
    options.on_blocked_request = Some(Rc::new(move |url, reason| blocked(url, Some(reason))));
    let cross = cross.clone();
    options.on_cross_origin_redirect = Some(Rc::new(move |url, final_url| {
        set_redirect(&cross, normalize_url(url), final_url);
    }));
    let same = same.clone();
    let slot = vetted.clone();
    options.on_same_origin_redirect = Some(Rc::new(move |url, final_url, document| {
        set_redirect(&same, normalize_url(url), final_url);
        // Keep the response the chain already produced, for ONE delivery at its own URL.
        *slot.borrow_mut() = document.map(|document| super::credentials::HeldDocument {
            url: normalize_url(final_url),
            document,
            stored_at: date_now(),
        });
    }));
    let slot = vetted.clone();
    options.take_vetted_document = Some(Rc::new(move |url| take_vetted_document(&slot, url, None)));
    let refused = warn("Browser WebSocket refused by network policy");
    options.on_blocked_web_socket = Some(Rc::new(move |url| refused(url, None)));
    options.on_forbidden_redirect = Some(close_on(
        "Browser sub-resource redirect chain hit a forbidden hop; closing session",
    ));
    options
}

/// `map.set(key, value)`: a key that is there keeps its place.
fn set_redirect(map: &Redirects, key: String, value: &str) {
    let mut map = map.borrow_mut();
    match map.get_mut(&key) {
        Some(held) => value.clone_into(held),
        None => {
            map.insert(key, value.to_owned());
        }
    }
}

fn url_reason(session_id: &str, url: &str, reason: Option<&str>) -> Meta {
    let mut entries: Vec<(&str, MetaValue)> =
        vec![("sessionId", session_id.into()), ("url", url.into())];
    if let Some(reason) = reason {
        entries.push(("reason", reason.into()));
    }
    entries.into_iter().collect()
}

pub(super) async fn close_session(inner: Rc<Inner>, session_id: String) -> Result<(), AppError> {
    let work = close_session_unsafe(inner.clone(), session_id.clone());
    start(with_session_lock(inner, session_id, work)).await
}

async fn close_session_unsafe(inner: Rc<Inner>, session_id: String) -> Result<(), AppError> {
    let held = inner.sessions.borrow().get(&session_id).cloned();
    let Some(session) = held else { return Ok(()) };

    let closed = async {
        session.context.close().await?;
        session.browser.close().await
    }
    .await;
    if let Err(error) = closed {
        let error = error_value(error.name, error.message, None, None, None);
        let _ = inner.logger.error(
            "Error closing browser session",
            Some(meta([
                ("sessionId", session_id.as_str().into()),
                ("error", error),
            ])),
        );
    }

    inner.sessions.borrow_mut().remove(&session_id);
    inner
        .session_manager
        .borrow_mut()
        .release_session(&session_id);
    inner.rate_limiter.borrow().reset_session(&session_id);
    Ok(())
}

/// Every five minutes, closes the sessions that have been idle for half an hour.
pub(super) fn start_cleanup_interval(inner: &Rc<Inner>) -> sb_rt::TimerHandle {
    let tool = Rc::downgrade(inner);
    set_interval(CLEANUP_INTERVAL_MS, move || {
        let Some(inner) = tool.upgrade() else { return };
        start(async move {
            let now = date_now();
            let ids: Vec<String> = inner.sessions.borrow().keys().cloned().collect();
            for session_id in ids {
                let last_used = inner
                    .sessions
                    .borrow()
                    .get(&session_id)
                    .map(|s| s.last_used.get());
                if last_used.is_some_and(|at| now - at > SESSION_IDLE_TIMEOUT_MS) {
                    let _ = inner.logger.info(
                        "Closing inactive browser session",
                        Some(meta([("sessionId", session_id.as_str().into())])),
                    );
                    let _ = start(close_session(inner.clone(), session_id)).await;
                }
            }
        });
    })
}

/// `js_str` of a URL argument, for the places that treat it as text.
pub(super) fn url_text(url: &Value) -> Result<String, BrowserError> {
    js_str(url)
}

//! grammY's `Bot` as far as the channel uses it: `init`, `start` and `stop` with simple long
//! polling, and the retries of each.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_rt::{AbortController, AbortSignal, Task, abortable, sleep, start};

use super::client::{ApiError, BotApi, readable};
use super::inbound::text_of;

/// Handles one update; what it throws goes to the error handler.
pub type UpdateHandler = Rc<dyn Fn(Rc<Value>) -> LocalFuture<'static, Result<(), AppError>>>;
/// `bot.catch`.
pub type ErrorHandler = Rc<dyn Fn(&AppError)>;

/// An object of members in their order.
pub fn object<const N: usize>(members: [(&str, Value); N]) -> Object {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    out
}

struct Inner {
    api: Rc<dyn BotApi>,
    me: RefCell<Option<Value>>,
    /// The `getMe` under way, which every caller of `init` waits for.
    asking: RefCell<Option<Task<Result<Value, ApiError>>>>,
    running: Cell<bool>,
    abort: RefCell<Option<AbortController>>,
    last_update_id: Cell<f64>,
    on_update: RefCell<Option<UpdateHandler>>,
    on_error: RefCell<Option<ErrorHandler>>,
}

/// A handle: clones are the same bot.
#[derive(Clone)]
pub struct Bot(Rc<Inner>);

/// `sleep(seconds, signal)`.
async fn pause(seconds: f64, signal: Option<&AbortSignal>) -> Result<(), ApiError> {
    let waited = sleep(1000.0 * seconds);
    match signal {
        Some(signal) => abortable(waited, signal)
            .await
            .map_err(|_| ApiError::Other(Box::new(AppError::new("Aborted delay")))),
        None => {
            waited.await;
            Ok(())
        }
    }
}

/// `withRetries`: network failures, server errors and flood control are tried again. The
/// delays are doubled from 50 and taken as seconds.
async fn with_retries<T, F: Future<Output = Result<T, ApiError>>>(
    task: impl Fn() -> F,
    signal: Option<&AbortSignal>,
) -> Result<T, ApiError> {
    const INITIAL_DELAY: f64 = 50.0;
    const TWENTY_MINUTES: f64 = 20.0 * 60.0 * 1000.0;
    let mut last_delay = INITIAL_DELAY;
    loop {
        let error = match task().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let mut delay = false;
        match &error {
            ApiError::Network { .. } => delay = true,
            ApiError::Telegram { error_code, .. }
                if error_code.as_number().is_some_and(|code| code >= 500.0) =>
            {
                delay = true;
            }
            ApiError::Telegram {
                error_code,
                retry_after,
                ..
            } if error_code.as_number() == Some(429.0) => match retry_after.as_deref() {
                Some(Value::Number(seconds)) => {
                    pause(*seconds, signal).await?;
                    last_delay = INITIAL_DELAY;
                }
                _ => delay = true,
            },
            _ => return Err(error),
        }
        if delay {
            if last_delay != INITIAL_DELAY {
                pause(last_delay, signal).await?;
            }
            last_delay = TWENTY_MINUTES.min(2.0 * last_delay);
        }
    }
}

impl Bot {
    pub fn new(api: Rc<dyn BotApi>) -> Self {
        Self(Rc::new(Inner {
            api,
            me: RefCell::default(),
            asking: RefCell::default(),
            running: Cell::default(),
            abort: RefCell::default(),
            last_update_id: Cell::new(0.0),
            on_update: RefCell::default(),
            on_error: RefCell::default(),
        }))
    }

    pub fn api(&self) -> Rc<dyn BotApi> {
        self.0.api.clone()
    }

    pub fn set_handlers(&self, on_update: UpdateHandler, on_error: ErrorHandler) {
        self.0.on_update.replace(Some(on_update));
        self.0.on_error.replace(Some(on_error));
    }

    pub fn is_inited(&self) -> bool {
        self.0.me.borrow().is_some()
    }

    /// `botInfo.username`.
    pub fn username(&self) -> Value {
        let me = self.0.me.borrow();
        let name = me.as_ref().and_then(|me| me.get("username"));
        name.cloned().unwrap_or(Value::Undefined)
    }

    /// Asks who the bot is. `isInited` is asked before.
    pub fn init(&self) -> Task<Result<(), ApiError>> {
        let inner = self.0.clone();
        start(async move {
            let standing = inner.asking.borrow().clone();
            let asking = standing.unwrap_or_else(|| {
                let api = inner.api.clone();
                let asking = start(async move {
                    with_retries(|| api.call("getMe", Object::new(), None), None).await
                });
                inner.asking.replace(Some(asking.clone()));
                asking
            });
            let me = asking.await;
            inner.asking.replace(None);
            let me = me?;
            readable(&me, "username").map_err(|e| ApiError::Other(Box::new(e)))?;
            inner.me.borrow_mut().get_or_insert(me);
            Ok(())
        })
    }

    /// Starts polling and returns when it stops; `init` has succeeded before. `on_start` is told the bot's user name.
    pub fn start<S: FnOnce(String) + 'static>(
        &self,
        on_start: S,
    ) -> impl Future<Output = Result<(), ApiError>> + use<S> {
        let bot = self.clone();
        async move {
            let inner = &bot.0;
            if inner.running.get() {
                return Ok(());
            }
            inner.running.set(true);
            let controller = AbortController::new();
            inner.abort.replace(Some(controller.clone()));
            let started = async {
                let api = inner.api.clone();
                let signal = controller.signal();
                // What users sent while the daemon was restarting is kept.
                let payload = object([("drop_pending_updates", Value::Bool(false))]);
                with_retries(
                    || api.call("deleteWebhook", payload.clone(), Some(signal.clone())),
                    Some(signal),
                )
                .await?;
                on_start(text_of(&bot.username()));
                Ok::<_, ApiError>(())
            }
            .await;
            if let Err(error) = started {
                inner.running.set(false);
                inner.abort.replace(None);
                return Err(error);
            }
            if !inner.running.get() {
                return Ok(());
            }
            let polled = bot.poll().await;
            inner.running.set(false);
            polled
        }
    }

    fn signal(&self) -> Option<AbortSignal> {
        self.0.abort.borrow().as_ref().map(|c| c.signal().clone())
    }

    async fn poll(&self) -> Result<(), ApiError> {
        let inner = &self.0;
        let mut first = true;
        while inner.running.get() {
            let offset = inner.last_update_id.get() + 1.0;
            let updates = loop {
                let mut payload = object([
                    ("offset", Value::Number(offset)),
                    ("timeout", Value::Number(30.0)),
                ]);
                if first {
                    payload.insert("allowed_updates", Value::Array(Vec::new()));
                }
                match inner.api.call("getUpdates", payload, self.signal()).await {
                    Ok(Value::Undefined) => {}
                    Ok(updates) => break Some(updates),
                    Err(error) => self.polling_error(error).await?,
                }
                if !inner.running.get() {
                    break None;
                }
            };
            let Some(updates) = updates else { break };
            self.handle_updates(updates).await?;
            first = false;
        }
        Ok(())
    }

    async fn polling_error(&self, error: ApiError) -> Result<(), ApiError> {
        if !self.0.running.get() {
            return Ok(());
        }
        let mut seconds = 3.0;
        if let ApiError::Telegram {
            error_code,
            retry_after,
            ..
        } = &error
        {
            let code = error_code.as_number();
            if code == Some(401.0) || code == Some(409.0) {
                return Err(error);
            }
            if code == Some(429.0)
                && let Some(after) = retry_after.as_deref()
            {
                seconds = times_as_number(after);
            }
        }
        pause(seconds, None).await
    }

    /// Updates are handled one at a time; nothing more is fetched until the last one returns.
    async fn handle_updates(&self, updates: Value) -> Result<(), ApiError> {
        let Some(updates) = updates.as_array() else {
            return Err(ApiError::Other(Box::new(AppError::new(
                "updates is not iterable",
            ))));
        };
        for update in updates {
            readable(update, "update_id").map_err(|e| ApiError::Other(Box::new(e)))?;
            let id = update.get("update_id").and_then(Value::as_number);
            self.0.last_update_id.set(id.unwrap_or(f64::NAN));
            let handler = self.0.on_update.borrow().clone();
            let Some(handler) = handler else { continue };
            if let Err(error) = start(handler(Rc::new(update.clone()))).await {
                let on_error = self.0.on_error.borrow().clone();
                if let Some(on_error) = on_error {
                    on_error(&error);
                }
            }
        }
        Ok(())
    }

    /// Confirms the updates handled so far and ends the poll under way.
    pub fn stop(&self) -> impl Future<Output = Result<(), ApiError>> + use<> {
        let bot = self.clone();
        async move {
            let inner = &bot.0;
            if !inner.running.get() {
                return Ok(());
            }
            inner.running.set(false);
            if let Some(controller) = inner.abort.borrow().clone() {
                controller.abort(sb_rt::AbortReason::Aborted);
            }
            let offset = inner.last_update_id.get() + 1.0;
            let payload = object([
                ("offset", Value::Number(offset)),
                ("limit", Value::Number(1.0)),
            ]);
            let confirmed = inner.api.call("getUpdates", payload, None).await;
            inner.abort.replace(None);
            confirmed.map(|_| ())
        }
    }
}

/// What `1000 * value` reads `value` as. An array or an object counts as no number.
fn times_as_number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        Value::String(text) => sb_js::number::to_number(&text.to_string_lossy()),
        Value::Bool(b) => f64::from(u8::from(*b)),
        _ => f64::NAN,
    }
}

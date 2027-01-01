//! `common/errors.ts`: the error types of the application that something uses, and the handler
//! for rejections before the runtime starts.
//!
//! `stack` is the header line only: the frames are Node's own text.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use sb_js::JsString;
use sb_js::date::to_iso_string;
use sb_js::json::{Object, Value};
use sb_log::sanitize_secrets_quiet;

/// `ErrorContext`: an object.
pub type ErrorContext = Object;

fn now_ms() -> f64 {
    sb_js::test_clock::wall(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64),
    )
}

/// `name: message`, as the first line of a stack.
fn header(name: &str, message: &JsString) -> JsString {
    let mut out = JsString::from(name);
    if !message.is_empty() {
        out.push_str(": ");
        out.push(message);
    }
    out
}

#[derive(Clone, Debug)]
pub struct AppError {
    /// The class of the error: `this.constructor.name`.
    pub name: &'static str,
    pub message: JsString,
    pub code: String,
    pub status_code: f64,
    pub context: Option<ErrorContext>,
    pub is_operational: bool,
    /// Epoch milliseconds.
    pub timestamp: f64,
    pub stack: JsString,
}

impl AppError {
    /// `new AppError(message, code, statusCode, context, isOperational)`; `None` takes the
    /// default.
    pub fn new(
        message: impl Into<JsString>,
        code: Option<&str>,
        status_code: Option<f64>,
        context: Option<ErrorContext>,
        is_operational: Option<bool>,
    ) -> Self {
        Self::named(
            "AppError",
            message.into(),
            code.unwrap_or("UNKNOWN_ERROR"),
            status_code.unwrap_or(500.0),
            context,
            is_operational.unwrap_or(true),
        )
    }

    fn named(
        name: &'static str,
        message: JsString,
        code: &str,
        status_code: f64,
        context: Option<ErrorContext>,
        is_operational: bool,
    ) -> Self {
        Self {
            name,
            stack: header(name, &message),
            message,
            code: code.to_owned(),
            status_code,
            context,
            is_operational,
            timestamp: now_ms(),
        }
    }

    /// Serialize the error for logging.
    pub fn to_json(&self) -> Value {
        let mut out = Object::new();
        out.insert("name", Value::from(self.name));
        out.insert("message", Value::String(self.message.clone()));
        out.insert("code", Value::from(self.code.as_str()));
        out.insert("statusCode", Value::Number(self.status_code));
        out.insert(
            "context",
            self.context.clone().map_or(Value::Undefined, Value::Object),
        );
        out.insert(
            "timestamp",
            to_iso_string(self.timestamp).map_or(Value::Null, |iso| Value::from(iso.as_str())),
        );
        out.insert("stack", Value::String(self.stack.clone()));
        Value::Object(out)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for AppError {}

#[derive(Clone, Debug)]
pub struct ValidationError {
    pub base: AppError,
    /// The messages of each field, in the order the object listed them.
    pub field_errors: Option<Vec<(JsString, Value)>>,
}

impl ValidationError {
    /// `field_errors` is a `Record<string, string[]>`.
    pub fn new(
        message: impl Into<JsString>,
        field_errors: Option<&Object>,
        context: Option<ErrorContext>,
    ) -> Self {
        Self {
            base: AppError::named(
                "ValidationError",
                message.into(),
                "VALIDATION_ERROR",
                400.0,
                context,
                true,
            ),
            field_errors: field_errors.map(|fields| {
                fields
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect()
            }),
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.base.fmt(f)
    }
}

impl std::error::Error for ValidationError {}

#[derive(Clone, Debug)]
pub struct ProviderError {
    pub base: AppError,
    pub provider_name: JsString,
}

impl ProviderError {
    pub fn new(
        provider_name: impl Into<JsString>,
        message: impl Into<JsString>,
        code: Option<&str>,
        context: Option<&ErrorContext>,
    ) -> Self {
        let provider_name = provider_name.into();
        let mut full = JsString::from("Provider '");
        full.push(&provider_name);
        full.push_str("' error: ");
        full.push(&message.into());
        // `{ providerName, ...context }`.
        let mut merged = Object::new();
        merged.insert("providerName", Value::String(provider_name.clone()));
        if let Some(context) = context {
            for (key, value) in context.iter() {
                merged.insert(key.clone(), value.clone());
            }
        }
        Self {
            base: AppError::named(
                "ProviderError",
                full,
                code.unwrap_or("PROVIDER_ERROR"),
                503.0,
                Some(merged),
                true,
            ),
            provider_name,
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.base.fmt(f)
    }
}

impl std::error::Error for ProviderError {}

/// The `Error` a rejection is reported as; a reason that is no `Error` is `new Error(String(it))`.
#[derive(Clone, Debug, PartialEq)]
pub struct Rejection {
    pub name: JsString,
    pub message: JsString,
    pub stack: Option<JsString>,
}

type Handler = Rc<dyn Fn(&Rejection)>;

thread_local! {
    /// The `unhandledRejection` listeners of this module, oldest first.
    static HANDLERS: RefCell<Vec<(u64, Handler)>> = const { RefCell::new(Vec::new()) };
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// `setupGlobalErrorHandlers`: prints each rejection, redacted, with `print` (the original's
/// `console.error`), then hands it to `on_error`. Returns what removes the handler.
pub fn setup_global_error_handlers(
    print: Rc<dyn Fn(&JsString)>,
    on_error: Option<Handler>,
) -> impl Fn() {
    let handler: Handler = Rc::new(move |error: &Rejection| {
        let text = error.stack.clone().unwrap_or_else(|| {
            let mut out = error.name.clone();
            out.push_str(": ");
            out.push(&error.message);
            out
        });
        let mut line = JsString::from("Unhandled Rejection: ");
        // A redaction that runs out of stack throws in the original; nothing is printed.
        if let Ok(safe) = sanitize_secrets_quiet(text) {
            line.push(&safe);
            print(&line);
            if let Some(on_error) = &on_error {
                on_error(error);
            }
        }
    });
    let id = NEXT.replace(NEXT.get() + 1);
    HANDLERS.with_borrow_mut(|all| all.push((id, handler)));
    move || HANDLERS.with_borrow_mut(|all| all.retain(|(of, _)| *of != id))
}

/// `process.emit("unhandledRejection", ...)` for the handlers above: what the runtime's
/// rejection hook calls. `false` when none is installed.
pub fn emit_unhandled_rejection(error: &Rejection) -> bool {
    let handlers: Vec<Handler> =
        HANDLERS.with_borrow(|all| all.iter().map(|(_, h)| h.clone()).collect());
    for handler in &handlers {
        handler(error);
    }
    !handlers.is_empty()
}

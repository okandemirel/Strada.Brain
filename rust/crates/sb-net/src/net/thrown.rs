//! What a caller of the original catches: an `Error` with what Node hangs on it, or any value.

use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_js::number::number_to_string;
use sb_rt::{AbortReason, CancelReason, ScopeLevel, TokenResource, VerdictCause};

/// An `Error`, a `TypeError` or a `DOMException`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ErrorInfo {
    pub name: String,
    pub message: JsString,
    /// A string on Node's errors, a number on a `DOMException`.
    pub code: Option<Value>,
    pub errno: Option<f64>,
    pub syscall: Option<JsString>,
    pub hostname: Option<JsString>,
    pub cause: Option<Thrown>,
    /// `Object.prototype.toString` calls it `[object DOMException]`.
    pub dom: bool,
}

/// `QuotaExhaustedError`: a 429 that cannot recover inside the retry budget.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct QuotaExhaustedError {
    /// The `callerName` of the call.
    pub provider: String,
    pub retry_after_ms: f64,
    pub message: JsString,
}

impl QuotaExhaustedError {
    pub const NAME: &'static str = "QuotaExhaustedError";

    /// Never retried.
    pub fn retryable(&self) -> bool {
        false
    }
}

/// The crate's error: whatever was thrown.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Thrown {
    #[error("undefined")]
    Undefined,
    /// Something that is no `Error`: an abort reason, say.
    #[error("{}", string_of(.0))]
    Value(Value),
    #[error("{}", .0.message)]
    Error(Box<ErrorInfo>),
    #[error(transparent)]
    Quota(Box<QuotaExhaustedError>),
}

/// `String(value)`.
fn string_of(value: &Value) -> String {
    match value {
        Value::Undefined => "undefined".to_owned(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_to_string(*n),
        Value::String(s) => s.to_string_lossy(),
        Value::Array(items) => {
            let join = |v: &Value| match v {
                Value::Undefined | Value::Null => String::new(),
                other => string_of(other),
            };
            items.iter().map(join).collect::<Vec<_>>().join(",")
        }
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

impl Thrown {
    pub fn named(name: &str, message: impl Into<JsString>) -> Self {
        Thrown::from(ErrorInfo {
            name: name.to_owned(),
            message: message.into(),
            ..ErrorInfo::default()
        })
    }

    /// `new Error(message)`.
    pub fn error(message: impl Into<JsString>) -> Self {
        Self::named("Error", message)
    }

    /// `new TypeError(message)`.
    pub fn type_error(message: impl Into<JsString>) -> Self {
        Self::named("TypeError", message)
    }

    /// An error with a `code`.
    pub fn coded(name: &str, message: impl Into<JsString>, code: &str) -> Self {
        Thrown::from(ErrorInfo {
            name: name.to_owned(),
            message: message.into(),
            code: Some(code.into()),
            ..ErrorInfo::default()
        })
    }

    /// `new TypeError(message, { cause })`.
    pub fn caused(message: &str, cause: Thrown) -> Self {
        Thrown::from(ErrorInfo {
            name: "TypeError".to_owned(),
            message: message.into(),
            cause: Some(cause),
            ..ErrorInfo::default()
        })
    }

    /// A `DOMException`.
    pub fn dom(name: &str, message: &str, code: f64) -> Self {
        Thrown::from(ErrorInfo {
            name: name.to_owned(),
            message: message.into(),
            code: Some(Value::Number(code)),
            dom: true,
            ..ErrorInfo::default()
        })
    }

    /// The `DOMException` of `abort()` with no reason.
    pub fn abort_error() -> Self {
        Self::dom("AbortError", "This operation was aborted", 20.0)
    }

    /// `signal.reason`.
    pub fn from_reason(reason: &AbortReason) -> Self {
        match reason {
            AbortReason::Aborted => Self::abort_error(),
            AbortReason::TimedOut => Self::dom(
                "TimeoutError",
                "The operation was aborted due to timeout",
                23.0,
            ),
            AbortReason::Cancelled(cancel) => Thrown::Value(cancel_value(cancel)),
            AbortReason::Other(text) => Thrown::Value(Value::from(&**text)),
        }
    }

    /// `err instanceof Error`.
    pub fn is_error(&self) -> bool {
        matches!(self, Thrown::Error(_) | Thrown::Quota(_))
    }

    /// `error.name`, empty for what is no `Error`.
    pub fn name(&self) -> &str {
        match self {
            Thrown::Error(e) => &e.name,
            Thrown::Quota(_) => QuotaExhaustedError::NAME,
            Thrown::Undefined | Thrown::Value(_) => "",
        }
    }

    /// `err instanceof Error ? err.message : String(err)`.
    pub fn message_js(&self) -> JsString {
        match self {
            Thrown::Error(e) => e.message.clone(),
            Thrown::Quota(q) => q.message.clone(),
            Thrown::Value(Value::String(s)) => s.clone(),
            other => other.to_string().into(),
        }
    }

    /// `error.code`, when it is a string.
    pub fn code(&self) -> Option<String> {
        match self {
            Thrown::Error(e) => e
                .code
                .as_ref()
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy),
            _ => None,
        }
    }

    /// `error.cause`.
    pub fn cause(&self) -> Option<&Thrown> {
        match self {
            Thrown::Error(e) => e.cause.as_ref(),
            _ => None,
        }
    }

    /// `JSON.stringify` of an `Error`, which has no enumerable `message`.
    pub(crate) fn json(&self) -> Option<String> {
        let value = match self {
            Thrown::Value(v) => v.clone(),
            Thrown::Quota(q) => {
                let mut o = Object::new();
                o.insert("retryable", false);
                o.insert("provider", q.provider.as_str());
                o.insert("retryAfterMs", q.retry_after_ms);
                o.insert("name", QuotaExhaustedError::NAME);
                Value::Object(o)
            }
            _ => Value::Object(Object::new()),
        };
        stringify(&value).ok()
    }
}

impl From<ErrorInfo> for Thrown {
    fn from(info: ErrorInfo) -> Self {
        Thrown::Error(Box::new(info))
    }
}

impl From<AppError> for Thrown {
    fn from(error: AppError) -> Self {
        let number = match error.class {
            Some(ErrorClass::DomException { code }) => Some(Value::Number(code)),
            _ => None,
        };
        Thrown::from(ErrorInfo {
            name: error.name,
            message: error.message.into(),
            dom: number.is_some(),
            code: number.or_else(|| error.code.map(Value::from)),
            ..ErrorInfo::default()
        })
    }
}

impl From<Thrown> for AppError {
    fn from(thrown: Thrown) -> Self {
        let mut error = AppError::new(thrown.to_string());
        if thrown.is_error() {
            error.name = thrown.name().to_owned();
        }
        error.code = thrown.code();
        if let Thrown::Error(info) = &thrown
            && info.dom
            && let Some(Value::Number(code)) = info.code
        {
            error.class = Some(ErrorClass::DomException { code });
        }
        if let Thrown::Quota(quota) = &thrown {
            error.class = Some(ErrorClass::QuotaExhausted {
                retry_after_ms: quota.retry_after_ms,
            });
        }
        error
    }
}

/// The object a `CancelReason` is.
fn cancel_value(reason: &CancelReason) -> Value {
    let scope = |s: &ScopeLevel| match s {
        ScopeLevel::Task => "task",
        ScopeLevel::Call => "call",
    };
    let mut o = Object::new();
    o.insert("kind", reason.kind());
    match reason {
        CancelReason::ParentCancelled { root_cause } => {
            // A deep chain is cut where `JSON.stringify` would still be far from its limit.
            let mut wraps = Vec::new();
            let mut at: &CancelReason = root_cause;
            while let CancelReason::ParentCancelled { root_cause } = at {
                wraps.push(at.kind());
                at = root_cause;
                if wraps.len() >= 64 {
                    break;
                }
            }
            let mut value = match at {
                CancelReason::ParentCancelled { .. } => Value::Null,
                leaf => cancel_value(leaf),
            };
            for kind in wraps.into_iter().rev() {
                let mut outer = Object::new();
                outer.insert("kind", kind);
                outer.insert("rootCause", value);
                value = Value::Object(outer);
            }
            o.insert("rootCause", value);
        }
        CancelReason::ProviderStall { scope: s } | CancelReason::HardTimeout { scope: s } => {
            o.insert("scope", scope(s));
        }
        CancelReason::BudgetExhausted { resource } => {
            let resource = match resource {
                TokenResource::Tokens => "tokens",
                TokenResource::Cost => "cost",
            };
            o.insert("resource", resource);
        }
        CancelReason::VerdictStop { cause } => {
            let cause = match cause {
                VerdictCause::Health => "health",
                VerdictCause::LoopDetected => "loop-detected",
            };
            o.insert("cause", cause);
        }
        _ => {}
    }
    Value::Object(o)
}

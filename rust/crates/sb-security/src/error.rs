/// Every failure the original throws here; `Display` is its message.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    /// `openNoFollow`'s refusal, an `ELOOP` of its own.
    #[error(
        "ELOOP: refusing to open through a symbolic link, or a file that changed while it was opened: {path}"
    )]
    FollowRefusal { path: String },
    /// A system call, worded as Node words it.
    #[error("{0}")]
    Fs(#[from] sb_rt::common::rename::FsError),
    #[error("parent directory escaped the project root")]
    ParentEscaped,
    /// `RangeError` of `RateLimiter.updateConfig`.
    #[error("Invalid rate limit — {0}")]
    InvalidRateLimit(String),
    /// A regular expression or a recursion that ran out of stack.
    #[error("{}", .0.message)]
    Js(#[from] sb_js::JsError),
    /// `getLogger()` before there is one.
    #[error("{0}")]
    Logger(String),
    /// What OpenSSL itself refused.
    #[error("{0}")]
    Crypto(String),
}

impl From<sb_log::logger::NotInitialized> for Error {
    fn from(error: sb_log::logger::NotInitialized) -> Self {
        Error::Logger(error.to_string())
    }
}

impl From<openssl::error::ErrorStack> for Error {
    fn from(error: openssl::error::ErrorStack) -> Self {
        Error::Crypto(error.to_string())
    }
}

impl Error {
    /// Node's `code`, when the error has one.
    pub fn code(&self) -> Option<&str> {
        match self {
            Error::FollowRefusal { .. } => Some("ELOOP"),
            Error::Fs(e) => Some(&e.code),
            _ => None,
        }
    }
}

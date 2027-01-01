//! What the skills and the registry throw: `Display` is the message of the original's error.

use sb_contracts::AppError;
use sb_js::JsError;
use sb_proc::host::ProcError;
use sb_sqlite::DbError;

#[derive(Clone, Debug, thiserror::Error)]
pub enum SkillError {
    /// A `new Error(message)` of the original.
    #[error("{0}")]
    Refused(String),
    /// A system error, worded as Node words it.
    #[error("{message}")]
    Fs { message: String, code: String },
    #[error("{}", .0.message)]
    Js(JsError),
    #[error("{0}")]
    Proc(ProcError),
    /// A better-sqlite3 error, with its `code` where it has one (`SQLITE_BUSY`).
    #[error("{message}")]
    Db {
        message: String,
        code: Option<String>,
    },
    /// What a collaborator (a tool module, a registrar) threw.
    #[error("{0}")]
    Thrown(String),
}

impl SkillError {
    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            SkillError::Js(e) => match e.kind {
                sb_js::ErrorKind::TypeError => "TypeError",
                sb_js::ErrorKind::RangeError => "RangeError",
                _ => "Error",
            },
            SkillError::Proc(e) => e.name(),
            _ => "Error",
        }
    }

    /// `error.code`, of a system or database error.
    pub fn code(&self) -> Option<&str> {
        match self {
            SkillError::Fs { code, .. } => Some(code),
            SkillError::Db { code, .. } => code.as_deref(),
            _ => None,
        }
    }

    /// The failure of `call` (`open`, `mkdir`, …) on `path`, as `fs` reports it.
    pub fn fs(error: &std::io::Error, call: &str, path: Option<&str>) -> Self {
        let reason = sb_log::node_fs::reason(error);
        let code = reason.split(':').next().unwrap_or_default().to_owned();
        let message = match path {
            Some(path) => {
                let at = format!("{call} '{path}'");
                format!("{reason}, {}", sb_log::node_fs::call(&at))
            }
            None => format!("{reason}, {call}"),
        };
        SkillError::Fs { message, code }
    }
}

impl From<JsError> for SkillError {
    fn from(e: JsError) -> Self {
        SkillError::Js(e)
    }
}

impl From<ProcError> for SkillError {
    fn from(e: ProcError) -> Self {
        SkillError::Proc(e)
    }
}

impl From<DbError> for SkillError {
    fn from(e: DbError) -> Self {
        SkillError::Db {
            code: e.code().map(str::to_owned),
            message: e.to_string(),
        }
    }
}

impl From<AppError> for SkillError {
    fn from(e: AppError) -> Self {
        SkillError::Thrown(e.to_string())
    }
}

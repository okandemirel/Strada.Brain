//! What the vault throws. `Display` is the original's message.

use sb_contracts::AppError;
use sb_sqlite::DbError;

#[derive(Clone, Debug, thiserror::Error)]
pub enum VaultError {
    /// An `Error` with this message.
    #[error("{0}")]
    Failed(String),
    /// A Node system error: `ENOENT: no such file or directory, lstat '...'`.
    #[error("{message}")]
    Fs { code: String, message: String },
    /// What better-sqlite3 throws.
    #[error("{}", .0.message())]
    Db(DbError),
}

impl VaultError {
    pub fn failed(message: impl Into<String>) -> Self {
        VaultError::Failed(message.into())
    }

    /// `syscall_and_paths` is what follows the reason, `lstat '/a'`.
    pub fn fs(error: &std::io::Error, syscall_and_paths: &str) -> Self {
        let reason = sb_log::node_fs::reason(error);
        let code = reason.split(':').next().unwrap_or_default().to_owned();
        VaultError::Fs {
            code,
            message: format!("{reason}, {syscall_and_paths}"),
        }
    }

    /// `error.code`.
    pub fn code(&self) -> Option<&str> {
        match self {
            VaultError::Failed(_) => None,
            VaultError::Fs { code, .. } => Some(code),
            VaultError::Db(e) => e.code(),
        }
    }

    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            // Node's own argument check throws a `TypeError`.
            VaultError::Fs { code, .. } if code == "ERR_INVALID_ARG_VALUE" => "TypeError",
            VaultError::Failed(_) | VaultError::Fs { .. } => "Error",
            VaultError::Db(e) => e.name(),
        }
    }
}

impl From<DbError> for VaultError {
    fn from(error: DbError) -> Self {
        VaultError::Db(error)
    }
}

impl From<VaultError> for AppError {
    fn from(error: VaultError) -> Self {
        let mut out = AppError::new(error.to_string());
        out.name = error.name().to_owned();
        out.code = error.code().map(str::to_owned);
        out
    }
}

//! The logger, secret redaction and the runtime paths: `utils/logger.ts`,
//! `security/{secret-patterns,secret-sanitizer,api-key-redaction}.ts` and
//! `common/runtime-paths.ts`.

pub mod api_key_redaction;
pub mod logger;
pub mod node_fs;
mod node_fs_system;
pub mod node_process;
pub mod patient;
pub mod runtime_paths;
pub mod secret_patterns;
pub mod secret_sanitizer;
pub mod win_program;

pub use api_key_redaction::{redact_secrets_in_file_text, redact_sensitive_text};
pub use logger::{
    Level, LogEntry, Logger, LoggerError, Meta, MetaValue, NotInitialized, SafeLogger,
    create_logger, get_log_ring_buffer, get_logger, get_logger_safe, logger,
};
pub use runtime_paths::{RuntimePathOptions, RuntimePaths, resolve_runtime_paths};
pub use secret_patterns::{
    redact_secrets, redact_secrets_deep, sanitize_secrets, sanitize_secrets_quiet,
    set_sanitization_callback, stringify_redacted,
};

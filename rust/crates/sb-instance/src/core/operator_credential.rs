//! `core/operator-credential.ts`: the per-run token a dashboard publishes for the local
//! operator's command line, in a file only this OS user can read.

use std::future::{Ready, ready};
use std::io::Read;

use sb_config::env_file::remove_lock_if_unchanged;
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString, path, whatwg_url, zod};
use sb_log::node_fs;
use sb_rt::common::atomic_file::{AtomicFileError, AtomicWriteOptions, write_file_atomic};
use sb_rt::common::rename::FsError;
use sb_rt::{Task, start, yield_now};

use super::runtime_lock::{install_root_key, install_state_dir};

/// The only place the dashboard reads the operator token from. Never a query string.
pub const OPERATOR_TOKEN_HEADER: &str = "x-strada-operator-token";

#[derive(Clone, Debug, PartialEq)]
pub struct OperatorCredential {
    /// Where the dashboard that wrote this file listens.
    pub base_url: JsString,
    /// The runtime process that wrote it, for messages.
    pub pid: f64,
    pub token: JsString,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum CredentialError {
    #[error("{0}")]
    Fs(#[from] FsError),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    /// The system gave no random bytes.
    #[error("{0}")]
    Random(String),
}

fn is_web_url(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|url| whatwg_url::parse_url(&url.to_string_lossy(), None))
        .is_some_and(|url| url.protocol == "http:" || url.protocol == "https:")
}

fn schema() -> zod::Schema {
    zod::object([
        ("baseUrl", zod::string().refine(is_web_url)),
        ("pid", zod::number().int().positive()),
        ("token", zod::string().min(32.0).max(256.0)),
    ])
}

/// Where one install's credential lives: beside its runtime lock, keyed the same way.
pub fn operator_credential_path(config_root: &str, install_root: &str) -> String {
    path::join(&[
        &install_state_dir(config_root),
        &format!("{}.operator.json", install_root_key(install_root)),
    ])
}

/// A fresh per-run token: 32 random bytes, base64url.
pub fn generate_operator_token() -> Result<String, CredentialError> {
    use base64::Engine as _;
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| CredentialError::Random(e.to_string()))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// `mkdir(dir, { recursive: true, mode: 0o700 })`.
fn make_private_dirs(dir: &str) -> Ready<Result<(), FsError>> {
    let made = node_fs::make_dirs_promised(dir, 0o700);
    ready(made.map_err(|(e, at)| FsError::new(&e, &format!("mkdir '{at}'"))))
}

/// Write the credential readable by this OS user only. Returns the exact bytes written.
pub async fn publish_operator_credential(
    file_path: &str,
    credential: &OperatorCredential,
) -> Result<String, CredentialError> {
    let mut object = Object::new();
    object.insert("baseUrl", credential.base_url.clone());
    object.insert("pid", credential.pid);
    object.insert("token", credential.token.clone());
    let bytes = format!("{}\n", json::stringify(&Value::Object(object))?);
    make_private_dirs(&path::dirname(file_path)).await?;
    let (target, data) = (file_path.to_owned(), bytes.clone());
    start(async move {
        let options = AtomicWriteOptions { mode: Some(0o600) };
        write_file_atomic(&target, data.as_bytes(), options)
            .await
            .map_err(|error| match error {
                AtomicFileError::Fs(error) => CredentialError::Fs(error),
                other => CredentialError::Random(other.to_string()),
            })
    })
    .await?;
    Ok(bytes)
}

/// Remove the credential only while it still holds `written_bytes`.
pub fn withdraw_operator_credential(
    file_path: &str,
    written_bytes: &str,
) -> Task<Result<bool, CredentialError>> {
    let (file, expected) = (file_path.to_owned(), written_bytes.to_owned());
    let removed = start(async move {
        remove_lock_if_unchanged(&file, &expected)
            .await
            .map_err(|error| CredentialError::Random(error.to_string()))
    });
    // The original's `async` function returns the removal's promise: two adoption ticks.
    start(async move {
        yield_now().await;
        removed.await
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum OperatorCredentialRead {
    Ok(OperatorCredential),
    /// No file: nothing published one for this install and config root.
    Missing,
    /// A file this process could not read (permissions, I/O).
    Unreadable {
        code: String,
    },
    /// A file that is not a credential.
    Invalid,
}

/// `readFile(file, "utf-8")`; the error is its `code`.
fn read_text(file: &str) -> Ready<Result<String, String>> {
    let read = || -> Result<String, String> {
        if file.contains('\0') {
            return Err("ERR_INVALID_ARG_VALUE".to_owned());
        }
        let code = |e: std::io::Error| FsError::new(&e, "").code;
        let mut bytes = Vec::new();
        let mut handle = std::fs::File::open(sb_log::node_fs::named(file)).map_err(|e| {
            // Windows refuses to open a directory; Node opens it and its read fails with `EISDIR`.
            if cfg!(windows)
                && e.kind() == std::io::ErrorKind::PermissionDenied
                && std::fs::metadata(sb_log::node_fs::named(file)).is_ok_and(|m| m.is_dir())
            {
                "EISDIR".to_owned()
            } else {
                code(e)
            }
        })?;
        handle.read_to_end(&mut bytes).map_err(code)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    ready(read())
}

pub async fn read_operator_credential(file_path: &str) -> OperatorCredentialRead {
    let raw = match read_text(file_path).await {
        Ok(raw) => raw,
        Err(code) if code == "ENOENT" => return OperatorCredentialRead::Missing,
        Err(code) => return OperatorCredentialRead::Unreadable { code },
    };
    let Ok(parsed) = json::parse(&raw) else {
        return OperatorCredentialRead::Invalid;
    };
    let Ok(data) = schema().safe_parse(parsed) else {
        return OperatorCredentialRead::Invalid;
    };
    match (
        data.get("baseUrl").and_then(Value::as_str),
        data.get("pid").and_then(Value::as_number),
        data.get("token").and_then(Value::as_str),
    ) {
        (Some(base_url), Some(pid), Some(token)) => {
            OperatorCredentialRead::Ok(OperatorCredential {
                base_url: base_url.clone(),
                pid,
                token: token.clone(),
            })
        }
        _ => OperatorCredentialRead::Invalid,
    }
}

//! `common/setup-env-persistence.ts`: what a person saves is merged into the existing `.env`,
//! under a lock the Node original takes too, and written by rename.
//!
//! Every function that is `async` in the original is one here, and awaits where it does.

mod disk;
pub(crate) use disk::is_directory_refusal;
#[cfg(feature = "test-hooks")]
pub mod hooks;
mod lock;
mod merge;
mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sb_js::json::Object;
use sb_js::{JsError, path};
use sb_log::node_fs;

pub use lock::{
    LockRecovery, LockTimings, LockVerdict, judge_lock, recover_abandoned_lock,
    remove_lock_if_unchanged,
};
pub use merge::{
    EnvUpdateEntry, MergeEnvResult, format_env_value, merge_env_content, parse_env_lines,
};
pub use view::{EffectiveBudget, describe_effective_budget, redact_effective_config};

#[derive(Debug)]
pub enum EnvFileError {
    /// The value mixes all three quotes.
    Unstorable,
    /// A Node system error, its message in Node's words.
    System(String),
    /// Another process kept the lock past the deadline.
    Locked(String),
    /// What V8 throws.
    Js(JsError),
}

impl EnvFileError {
    /// `error.name`.
    pub fn name(&self) -> String {
        match self {
            EnvFileError::Js(e) => format!("{:?}", e.kind),
            _ => "Error".to_owned(),
        }
    }
}

impl fmt::Display for EnvFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvFileError::Unstorable => f.write_str(
                "This value cannot be stored in .env: it mixes single quotes, double quotes and backticks.",
            ),
            EnvFileError::System(message) | EnvFileError::Locked(message) => f.write_str(message),
            EnvFileError::Js(e) => f.write_str(&e.message),
        }
    }
}

impl std::error::Error for EnvFileError {}

impl From<JsError> for EnvFileError {
    fn from(e: JsError) -> Self {
        EnvFileError::Js(e)
    }
}

/// Nesting at which Node gives up on an array it joins into a text.
const JOIN_DEPTH: usize = 4_400;

/// `at` is what follows Node's comma: `open '/x'`.
fn system(error: &io::Error, at: &str) -> EnvFileError {
    EnvFileError::System(format!("{}, {}", node_fs::reason(error), node_fs::call(at)))
}

/// What `readFile` throws.
fn read_failed(error: &disk::ReadError, file: &str) -> EnvFileError {
    match error {
        disk::ReadError::Open(e) => system(e, &format!("open '{file}'")),
        disk::ReadError::Read(e) => system(e, "read"),
    }
}

/// `Date.now()`.
fn now_ms() -> f64 {
    sb_js::test_clock::wall(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64),
    )
}

/// `randomBytes(n).toString("hex")`.
fn random_hex<const N: usize>() -> Result<String, EnvFileError> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|e| EnvFileError::System(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Clone, Debug, Default)]
pub struct PersistSetupOptions {
    /// Keys the caller owns: in the file but not among the lines, they are removed.
    pub owned_keys: Vec<String>,
    /// Keys written only when the file does not define them yet.
    pub default_keys: Vec<String>,
    pub lock: LockTimings,
}

#[derive(Debug)]
pub struct PersistSetupResult {
    pub env_path: String,
    pub merge: MergeEnvResult,
    /// The `.env` as parsed back after the write.
    pub effective: Object,
    /// False when the bytes on disk right after the commit were not the ones committed.
    pub disk_matches_commit: bool,
}

/// One save at a time per name.
fn save_chain(env_path: &str) -> Rc<tokio::sync::Mutex<()>> {
    thread_local! {
        static SAVE_CHAINS: RefCell<HashMap<String, Rc<tokio::sync::Mutex<()>>>> =
            RefCell::default();
    }
    SAVE_CHAINS.with_borrow_mut(|chains| chains.entry(env_path.to_owned()).or_default().clone())
}

/// Merges `lines` (`KEY=value`, comments allowed) into the `.env` at `env_path`, writes it and
/// reads the effective map back. A missing or empty file is written from `lines` as they are.
pub async fn persist_setup(
    env_path: &str,
    lines: &[String],
    options: &PersistSetupOptions,
) -> Result<PersistSetupResult, EnvFileError> {
    // The queue is that of the name as given: resolving first would let two saves issued back
    // to back run at once.
    let chain = save_chain(env_path);
    let _turn = chain.lock().await;
    persist_resolved(env_path, lines, options).await
}

/// Saves the file the name resolves to, so that two spellings of one file take one lock.
async fn persist_resolved(
    env_path: &str,
    lines: &[String],
    options: &PersistSetupOptions,
) -> Result<PersistSetupResult, EnvFileError> {
    persist_once(&resolve_env_target(env_path).await, lines, options).await
}

/// Reads, merges, commits and reads back with the cross-process lock held.
async fn persist_once(
    env_path: &str,
    lines: &[String],
    options: &PersistSetupOptions,
) -> Result<PersistSetupResult, EnvFileError> {
    let lock = lock::acquire(env_path, &options.lock).await?;
    let result = persist_locked(env_path, lines, options).await;
    lock.release().await;
    result
}

/// The file, not the name that points at it: the rename must not replace a link.
async fn resolve_env_target(env_path: &str) -> String {
    if let Ok(real) = disk::realpath(env_path).await {
        return real;
    }
    // Not there yet: the folder is resolved, so two spellings of it share one lock.
    match disk::realpath(&path::dirname(env_path)).await {
        Ok(folder) => path::join(&[&folder, path::basename(env_path)]),
        Err(_) => env_path.to_owned(),
    }
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

async fn persist_locked(
    env_path: &str,
    lines: &[String],
    options: &PersistSetupOptions,
) -> Result<PersistSetupResult, EnvFileError> {
    let existing = match disk::read_text(env_path).await {
        Ok(text) => text,
        Err(e) if e.not_found() => String::new(),
        Err(e) => return Err(read_failed(&e, env_path)),
    };

    let entries = parse_env_lines(lines)?;
    let merge = if sb_js::trim(&existing).is_empty() {
        MergeEnvResult {
            content: lines.join("\n") + "\n",
            added: entries.into_iter().map(|e| e.key).collect(),
            ..MergeEnvResult::default()
        }
    } else {
        merge_env_content(&existing, &entries, options)?
    };

    // Written beside the target and renamed over it, so a reader never sees half a file.
    let counter = TMP_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    let tmp = format!(
        "{env_path}.{}.{}.{counter}.{}.tmp",
        std::process::id(),
        now_ms() as u64,
        random_hex::<4>()?
    );
    disk::write_file(&tmp, &merge.content)
        .await
        .map_err(|e| match e {
            disk::WriteError::Open(e) => system(&e, &format!("open '{tmp}'")),
            disk::WriteError::Write(e) => system(&e, "write"),
        })?;
    disk::rename(&tmp, env_path)
        .await
        .map_err(|e| system(&e, &format!("rename '{tmp}' -> '{env_path}'")))?;
    // Read back with the lock still held, so this save describes its own file.
    let on_disk = disk::read_text(env_path).await.ok();
    let disk_matches_commit = on_disk.as_deref() == Some(merge.content.as_str());
    let effective = crate::dotenv::parse(&merge.content)?;
    Ok(PersistSetupResult {
        env_path: env_path.to_owned(),
        merge,
        effective,
        disk_matches_commit,
    })
}

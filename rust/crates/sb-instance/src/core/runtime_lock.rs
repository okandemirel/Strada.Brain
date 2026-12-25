//! `core/runtime-lock.ts`: one install gets one live runtime.
//!
//! The lock lives under the config root, named by a short hash of the install root, and is
//! mirrored at `<installRoot>/.strada/runtime.lock` where older versions look. An owner on
//! this host and in this pid namespace is judged by its pid; any other by the lock's mtime,
//! which the holder refreshes. A claim is a whole file hard-linked into place, and a stale lock
//! is taken over only inside a `.recovery` claim that nobody but its creator removes.

mod disk;
#[cfg(feature = "test-hooks")]
pub mod hooks;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock, PoisonError};

use sb_config::env_file::remove_lock_if_unchanged;
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString, path, trim};
use sb_log::logger::{Logger, Meta, MetaValue};
use sb_log::node_process::{host_name, process_is_alive};
use sb_rt::common::rename::FsError;
use sb_rt::core::process_start_time::{
    START_TIME_MARGIN_MS, get_process_boot_start, get_process_start_time, read_process_boot_start,
    read_process_start_time,
};
use sb_rt::{Task, date_now, detach, set_interval, sleep, start, yield_now};
use sha2::{Digest, Sha256};

const LOCK_FILE_NAME: &str = "runtime.lock";

/// How often a holder refreshes its lock's mtime.
const HEARTBEAT_MS: f64 = 15_000.0;
/// An owner nobody here can probe is stale after this long without a refresh.
pub const STALE_AFTER_MS: f64 = 60_000.0;
/// How long a starter waits for another starter's takeover to finish.
const RECOVERY_WAIT_MS: f64 = 1_000.0;
const RECOVERY_POLL_MS: f64 = 25.0;
/// Judge-and-claim rounds before giving up to whoever holds the lock.
const MAX_CLAIM_ATTEMPTS: u32 = 4;

/// Hard links are the atomic publish; these codes mean the filesystem has none.
const NO_HARD_LINK_CODES: [&str; 5] = ["EPERM", "ENOTSUP", "EOPNOTSUPP", "ENOSYS", "EMLINK"];
/// A directory nobody may write to: the legacy mirror is skipped, never forced.
const UNWRITABLE_CODES: [&str; 4] = ["EACCES", "EPERM", "EROFS", "ENOTDIR"];

#[derive(Clone, Debug, thiserror::Error)]
pub enum LockError {
    #[error("{0}")]
    Fs(#[from] FsError),
    /// What the logger throws.
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    /// The system gave no random bytes.
    #[error("{0}")]
    Random(String),
}

impl LockError {
    /// `error.code`.
    pub fn code(&self) -> Option<&str> {
        match self {
            LockError::Fs(error) => Some(&error.code),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LockPayload {
    pub pid: f64,
    pub started_at_iso: JsString,
    pub channel: JsString,
    /// The writer's hostname; absent in locks from versions before it was recorded.
    pub host: Option<JsString>,
    /// The writer's pid namespace (Linux), so containers sharing a hostname are told apart.
    pub pid_namespace: Option<JsString>,
    /// When the writer's process started (ms since the epoch).
    pub process_started_at_ms: Option<f64>,
    /// The writer's start as `<boot id>:<clock ticks since boot>` (Linux).
    pub process_boot_start: Option<JsString>,
    pub token: Option<JsString>,
}

/// A test's stand-in for one step; calling it starts it.
pub type Pause = Rc<dyn Fn() -> Task<()>>;

/// Test seams: the defects live between a judgement and the action on it. Production passes
/// nothing.
#[derive(Clone, Default)]
pub struct RuntimeLockPauses {
    /// After the existing lock was read and judged, before anything is removed.
    pub after_judging: Option<Pause>,
    /// After our claim is written to its private file, before it is published.
    pub before_publish: Option<Pause>,
}

/// `await pause?.()`: a tick even when there is none.
async fn pause(pause: Option<&Pause>) {
    match pause {
        Some(pause) => pause().await,
        None => yield_now().await,
    }
}

fn current_dir() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Where an install's `kind` lock lives: `<configRoot>/.strada/locks/`.
pub fn install_lock_path(config_root: &str, install_root: &str, kind: &str) -> String {
    path::join(&[
        &install_state_dir(config_root),
        &format!("{}.{kind}.lock", install_root_key(install_root)),
    ])
}

/// `<configRoot>/.strada/locks/`: where per-install runtime state files live.
pub fn install_state_dir(config_root: &str) -> String {
    path::join(&[config_root, ".strada", "locks"])
}

/// The short hash of an install root that names its files in [`install_state_dir`].
pub fn install_root_key(install_root: &str) -> String {
    let root = path::resolve(&[install_root], current_dir);
    let hashed = if cfg!(windows) {
        sb_js::to_lower_case(&root)
    } else {
        root
    };
    let digest = Sha256::digest(hashed.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Where versions before COR-21 keep the runtime lock; they look nowhere else.
pub fn legacy_runtime_lock_path(install_root: &str) -> String {
    path::join(&[install_root, ".strada", LOCK_FILE_NAME])
}

/// `release()`: removes the lock only if this process still owns it, once.
#[derive(Clone)]
pub struct Release(Rc<dyn Fn() -> Task<Result<(), LockError>>>);

impl Release {
    pub fn release(&self) -> Task<Result<(), LockError>> {
        (self.0)()
    }
}

#[derive(Clone)]
pub enum AcquireResult {
    Acquired(Release),
    Refused {
        holder: LockPayload,
        /// False when the holder runs on another host or in another container: it cannot be
        /// signalled from here.
        local: bool,
        /// Set when another starter's takeover of a stale lock is in progress or was left
        /// unfinished.
        recovery_file: Option<String>,
    },
}

/// The tokens of the locks this process wrote: one list for the whole process.
static HELD_TOKENS: Mutex<Vec<JsString>> = Mutex::new(Vec::new());

fn with_held_tokens<R>(run: impl FnOnce(&mut Vec<JsString>) -> R) -> R {
    run(&mut HELD_TOKENS.lock().unwrap_or_else(PoisonError::into_inner))
}

struct Identity {
    host: JsString,
    pid_namespace: Option<JsString>,
}

fn own_identity() -> &'static Identity {
    static SELF: OnceLock<Identity> = OnceLock::new();
    SELF.get_or_init(|| Identity {
        host: JsString::from(host_name().as_str()),
        pid_namespace: read_pid_namespace(),
    })
}

/// This process's pid namespace, qualified by the boot it belongs to. Nothing off Linux.
fn read_pid_namespace() -> Option<JsString> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let boot = std::fs::read("/proc/sys/kernel/random/boot_id").ok()?;
    let namespace = std::fs::read_link("/proc/self/ns/pid").ok()?;
    let text = format!(
        "{}/{}",
        trim(&String::from_utf8_lossy(&boot)),
        namespace.to_string_lossy()
    );
    Some(JsString::from(text.as_str()))
}

fn own_pid() -> f64 {
    f64::from(std::process::id())
}

/// Whether `lock`'s pid names a process in this process's own pid namespace.
fn is_local_owner(lock: &LockPayload) -> bool {
    let own = own_identity();
    lock.host
        .as_ref()
        .is_none_or(|host| *host == own.host && lock.pid_namespace == own.pid_namespace)
}

#[derive(Clone)]
struct LockState {
    raw: String,
    payload: Option<LockPayload>,
    mtime_ms: f64,
}

/// Is the owner of the lock read as `state` still running?
fn holder_is_live(state: &LockState) -> bool {
    // A corrupt or truncated lock is treated as stale.
    let Some(lock) = &state.payload else {
        return false;
    };
    if lock.host.is_none() {
        // Written before owners recorded their host: judged by pid alone, as then.
        return lock.pid != own_pid() && process_is_alive(lock.pid);
    }
    if is_local_owner(lock) {
        return if lock.pid == own_pid() {
            lock.token
                .as_ref()
                .is_some_and(|token| with_held_tokens(|held| held.contains(token)))
        } else {
            process_is_alive(lock.pid)
        };
    }
    // Another host or container: only its heartbeat can say it is alive.
    date_now() - state.mtime_ms < STALE_AFTER_MS
}

async fn read_lock_raw(path: String) -> Option<String> {
    disk::read_text(&path).await
}

async fn read_lock_state(path: String) -> Option<LockState> {
    let raw = start(read_lock_raw(path.clone())).await?;
    let payload = parse_lock(&raw);
    // Nothing when it was removed between the read and the stat.
    let mtime_ms = disk::mtime_ms(&path).await?;
    Some(LockState {
        raw,
        payload,
        mtime_ms,
    })
}

fn parse_lock(raw: &str) -> Option<LockPayload> {
    let parsed = json::parse(raw).ok()?;
    let text = |key: &str| parsed.get(key).and_then(Value::as_str).cloned();
    let number = |key: &str| parsed.get(key).and_then(Value::as_number);
    Some(LockPayload {
        pid: number("pid")?,
        started_at_iso: text("startedAtIso").unwrap_or_default(),
        channel: text("channel").unwrap_or_default(),
        host: text("host"),
        pid_namespace: text("pidNamespace"),
        process_started_at_ms: number("processStartedAtMs"),
        process_boot_start: text("processBootStart"),
        token: text("token"),
    })
}

/// `O_EXCL` create-and-write: exclusive, but briefly shows an empty file.
async fn claim_exclusive(path: String, body: String) -> Result<(), LockError> {
    let mut handle = disk::open_exclusive(&path).await?;
    let written = disk::write_to(&mut handle, &body).await;
    disk::close(handle).await;
    Ok(written?)
}

fn random_hex<const BYTES: usize>() -> Result<String, LockError> {
    let mut bytes = [0_u8; BYTES];
    getrandom::fill(&mut bytes).map_err(|e| LockError::Random(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Publish `body` at `path` only if nothing is there. The body is written to a private file
/// first and hard-linked into place; a filesystem without hard links falls back to the
/// `O_EXCL` write.
async fn claim(
    path: String,
    body: String,
    pauses: Option<RuntimeLockPauses>,
) -> Result<(), LockError> {
    let staged = format!("{path}.{}.{}.tmp", std::process::id(), random_hex::<4>()?);
    disk::write_new(&staged, &body).await?;
    pause(pauses.as_ref().and_then(|p| p.before_publish.as_ref())).await;
    let published = match disk::link(&staged, &path).await {
        Ok(()) => Ok(()),
        Err(error) if NO_HARD_LINK_CODES.contains(&error.code.as_str()) => {
            start(claim_exclusive(path, body)).await
        }
        Err(error) => Err(error.into()),
    };
    disk::unlink_quietly(&staged).await;
    published
}

/// [`claim`], reporting a lost race as false.
async fn try_claim(
    path: String,
    body: String,
    pauses: Option<RuntimeLockPauses>,
) -> Result<bool, LockError> {
    match start(claim(path, body, pauses)).await {
        Ok(()) => Ok(true),
        Err(error) if error.code() == Some("EEXIST") => Ok(false),
        Err(error) => Err(error),
    }
}

/// Keep `path`'s mtime fresh while it still holds our claim.
async fn refresh_if_ours(path: String, body: String) {
    // Gone or unreadable: there is nothing of ours to keep fresh.
    if disk::read_text(&path).await.as_deref() != Some(body.as_str()) {
        return;
    }
    disk::set_times(&path, date_now().floor()).await;
}

fn refusal(state: Option<LockState>, recovery_file: Option<String>) -> AcquireResult {
    let holder = state.and_then(|s| s.payload).unwrap_or(LockPayload {
        pid: -1.0,
        started_at_iso: JsString::new(),
        channel: JsString::new(),
        host: None,
        pid_namespace: None,
        process_started_at_ms: None,
        process_boot_start: None,
        token: None,
    });
    let local = holder.pid == -1.0 || is_local_owner(&holder);
    AcquireResult::Refused {
        holder,
        local,
        recovery_file,
    }
}

/// Why a local holder could not be confirmed as the lock's writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnidentifiedHolderReason {
    NoStartRecorded,
    StartUnreadable,
    StartedAtAnotherTime,
}

impl UnidentifiedHolderReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoStartRecorded => "no-start-recorded",
            Self::StartUnreadable => "start-unreadable",
            Self::StartedAtAnotherTime => "started-at-another-time",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeLockHolder {
    pub holder: LockPayload,
    /// False when it runs on another host or in another container: it cannot be signalled from
    /// here.
    pub local: bool,
    /// True only when the process now at `holder.pid` is the one that wrote the lock. Only
    /// then may it be signalled.
    pub identified: bool,
    /// Set for a local holder that is not identified.
    pub unidentified_because: Option<UnidentifiedHolderReason>,
    /// The lock file that names it.
    pub lock_file: String,
}

fn boot_start_of(pid: f64) -> Option<String> {
    #[cfg(feature = "test-hooks")]
    if let Some(start) = hooks::boot_start(pid) {
        return Some(start);
    }
    read_process_boot_start(pid)
}

fn own_boot_start() -> Option<String> {
    #[cfg(feature = "test-hooks")]
    if let Some(start) = hooks::boot_start(own_pid()) {
        return Some(start);
    }
    get_process_boot_start()
}

/// Whether the live process at `lock.pid` is the lock's writer; `None` when it is.
fn check_lock_writer(lock: &LockPayload) -> Option<UnidentifiedHolderReason> {
    use UnidentifiedHolderReason as Reason;
    if let Some(recorded) = &lock.process_boot_start
        && let Some(now) = boot_start_of(lock.pid)
    {
        let same = now.encode_utf16().eq(recorded.units().iter().copied());
        return (!same).then_some(Reason::StartedAtAnotherTime);
    }
    let Some(recorded) = lock.process_started_at_ms else {
        return Some(Reason::NoStartRecorded);
    };
    let Some(started_at) = read_process_start_time(lock.pid) else {
        return Some(Reason::StartUnreadable);
    };
    let near = (started_at - recorded).abs() <= START_TIME_MARGIN_MS;
    (!near).then_some(Reason::StartedAtAnotherTime)
}

/// The live runtime holding this install's lock, judged as a starter would, or nothing. Reads
/// only.
pub async fn read_runtime_lock_holder(
    install_root: String,
    config_root: String,
) -> Option<RuntimeLockHolder> {
    let paths = [
        install_lock_path(&config_root, &install_root, "runtime"),
        legacy_runtime_lock_path(&install_root),
    ];
    for path in paths {
        let Some(state) = start(read_lock_state(path.clone())).await else {
            continue;
        };
        if !holder_is_live(&state) {
            continue;
        }
        let Some(holder) = state.payload else {
            continue;
        };
        let local = is_local_owner(&holder);
        let writer = local.then(|| check_lock_writer(&holder));
        return Some(RuntimeLockHolder {
            holder,
            local,
            identified: writer == Some(None),
            unidentified_because: writer.flatten(),
            lock_file: path,
        });
    }
    None
}

/// `opts` of [`acquire_runtime_lock`].
#[derive(Clone, Default)]
pub struct AcquireOptions {
    pub install_root: String,
    /// The writable config root the lock lives under.
    pub config_root: String,
    pub channel_type: String,
    pub logger: Option<&'static Logger>,
    pub pauses: Option<RuntimeLockPauses>,
}

fn payload_body(channel_type: &str, token: &str) -> Result<String, LockError> {
    let boot_start = own_boot_start();
    let started_at = date_now();
    let identity = own_identity();
    let mut payload = Object::new();
    payload.insert("pid", own_pid());
    payload.insert(
        "startedAtIso",
        sb_js::date::to_iso_string(started_at).unwrap_or_default(),
    );
    payload.insert("channel", channel_type);
    payload.insert("host", identity.host.clone());
    if let Some(namespace) = &identity.pid_namespace {
        payload.insert("pidNamespace", namespace.clone());
    }
    // Windows, where kill and restart do not run, skips it.
    if !cfg!(windows) {
        payload.insert("processStartedAtMs", get_process_start_time());
    }
    if let Some(boot_start) = boot_start {
        payload.insert("processBootStart", boot_start);
    }
    // Makes every claim's bytes unique, so "is it still ours" is exact.
    payload.insert("token", token);
    Ok(json::stringify(&Value::Object(payload))?)
}

/// Try to become THE runtime for this install. The result of a success releases the lock only
/// if this process still owns it.
pub async fn acquire_runtime_lock(opts: AcquireOptions) -> Result<AcquireResult, LockError> {
    let token = random_hex::<8>()?;
    let body = payload_body(&opts.channel_type, &token)?;
    let token = JsString::from(token.as_str());
    with_held_tokens(|held| held.push(token.clone()));

    let result = acquire_with(opts, body, token.clone()).await;
    if !matches!(result, Ok(AcquireResult::Acquired(_))) {
        forget(&token);
    }
    result
}

fn forget(token: &JsString) {
    with_held_tokens(|held| held.retain(|held| held != token));
}

/// The `try` block of the original.
async fn acquire_with(
    opts: AcquireOptions,
    body: String,
    token: JsString,
) -> Result<AcquireResult, LockError> {
    // A runtime from before COR-21 holds only the legacy lock. Reading it needs nothing
    // writable, so a read-only install root still gets this check.
    let legacy_path = legacy_runtime_lock_path(&opts.install_root);
    let legacy = start(read_lock_state(legacy_path.clone())).await;
    if let Some(legacy) = legacy
        && holder_is_live(&legacy)
    {
        return Ok(refusal(Some(legacy), None));
    }

    let primary_path = install_lock_path(&opts.config_root, &opts.install_root, "runtime");
    let primary = start(claim_lock(
        primary_path.clone(),
        body.clone(),
        opts.logger,
        opts.pauses,
    ))
    .await?;
    let AcquireResult::Acquired(primary) = primary else {
        return Ok(primary);
    };

    // Mirror the claim where older versions look, so they see this runtime too. An unwritable
    // install root skips the mirror; it never blocks the start.
    let mirror = match start(claim_lock(
        legacy_path.clone(),
        body.clone(),
        opts.logger,
        None,
    ))
    .await
    {
        Ok(mirror) => Some(mirror),
        Err(error) => {
            let code = error.code().unwrap_or_default().to_owned();
            if !UNWRITABLE_CODES.contains(&code.as_str()) {
                primary.release().await?;
                return Err(error);
            }
            if let Some(logger) = opts.logger {
                let mut meta = Meta::new();
                meta.insert("legacyPath", legacy_path.as_str());
                meta.insert("code", code.as_str());
                logger.debug(
                    "Install root is not writable; runtime lock kept under the config root only",
                    Some(meta),
                )?;
            }
            None
        }
    };
    let mirror = match mirror {
        Some(refused @ AcquireResult::Refused { .. }) => {
            // An older version claimed the legacy lock between our check and now.
            primary.release().await?;
            return Ok(refused);
        }
        Some(AcquireResult::Acquired(mirror)) => Some(mirror),
        None => None,
    };

    let mut owned = vec![primary_path];
    if mirror.is_some() {
        owned.push(legacy_path);
    }
    let heartbeat = set_interval(HEARTBEAT_MS, move || {
        for path in &owned {
            let refresh = refresh_if_ours(path.clone(), body.clone());
            detach("refreshIfOurs", async move {
                refresh.await;
                Ok(())
            });
        }
    });
    heartbeat.unref();

    let released = Rc::new(Cell::new(false));
    Ok(AcquireResult::Acquired(Release(Rc::new(move || {
        let (released, heartbeat) = (released.clone(), heartbeat.clone());
        let (primary, mirror, token) = (primary.clone(), mirror.clone(), token.clone());
        start(async move {
            if released.replace(true) {
                return Ok(());
            }
            heartbeat.clear();
            primary.release().await?;
            if let Some(mirror) = mirror {
                mirror.release().await?;
            }
            forget(&token);
            Ok(())
        })
    }))))
}

fn meta_text(value: Option<&JsString>) -> MetaValue {
    MetaValue::Data(value.map_or(Value::Undefined, |text| Value::String(text.clone())))
}

/// Claim `lock_path`, taking over a stale lock only through the serialized recovery.
async fn claim_lock(
    lock_path: String,
    body: String,
    logger: Option<&'static Logger>,
    first_pauses: Option<RuntimeLockPauses>,
) -> Result<AcquireResult, LockError> {
    for attempt in 1..=MAX_CLAIM_ATTEMPTS {
        // The pauses are seams for the first judgement only.
        let pauses = first_pauses.clone().filter(|_| attempt == 1);
        let existing = start(read_lock_state(lock_path.clone())).await;
        if let Some(existing) = &existing
            && holder_is_live(existing)
        {
            return Ok(refusal(Some(existing.clone()), None));
        }
        pause(pauses.as_ref().and_then(|p| p.after_judging.as_ref())).await;
        start(mkdir_safe(path::dirname(&lock_path))).await?;

        let Some(existing) = existing else {
            if start(try_claim(lock_path.clone(), body.clone(), pauses)).await? {
                return Ok(owned_lock(lock_path, body));
            }
            continue; // a claim landed meanwhile: judge it
        };

        if let Some(logger) = logger {
            let payload = existing.payload.as_ref();
            let mut meta = Meta::new();
            meta.insert(
                "stalePid",
                MetaValue::Data(payload.map_or(Value::Undefined, |p| Value::Number(p.pid))),
            );
            meta.insert(
                "staleHost",
                meta_text(payload.and_then(|p| p.host.as_ref())),
            );
            meta.insert(
                "startedAtIso",
                meta_text(payload.map(|p| &p.started_at_iso)),
            );
            logger.info("Taking over stale runtime lock", Some(meta))?;
        }
        let outcome = start(take_over_stale(
            lock_path.clone(),
            existing.raw,
            body.clone(),
        ))
        .await?;
        if outcome == Takeover::Acquired {
            return Ok(owned_lock(lock_path, body));
        }
        if outcome == Takeover::Busy && !start(wait_for_recovery(recovery_path(&lock_path))).await {
            let state = start(read_lock_state(recovery_path(&lock_path))).await;
            return Ok(refusal(state, Some(recovery_path(&lock_path))));
        }
    }
    let state = start(read_lock_state(lock_path)).await;
    Ok(refusal(state, None))
}

fn recovery_path(lock_path: &str) -> String {
    format!("{lock_path}.recovery")
}

#[derive(Clone, Copy, PartialEq)]
enum Takeover {
    Acquired,
    /// The lock changed, came back to life, or someone else claimed the vacant pathname.
    Retry,
    /// Another starter is taking over.
    Busy,
}

/// Remove the stale lock read as `judged_raw` and claim the pathname, inside the recovery
/// mutex.
async fn take_over_stale(
    lock_path: String,
    judged_raw: String,
    body: String,
) -> Result<Takeover, LockError> {
    let breaker = recovery_path(&lock_path);
    // The recovery file names its creator the way a lock does, for the refusal.
    if !start(try_claim(breaker.clone(), body.clone(), None)).await? {
        return Ok(Takeover::Busy);
    }
    let taken = async {
        // Re-judged inside the mutex: a handover since the caller looked, or a heartbeat that
        // resumed, is seen before anything moves.
        let now = start(read_lock_state(lock_path.clone())).await;
        if !now.is_some_and(|now| now.raw == judged_raw && !holder_is_live(&now)) {
            return Ok(Takeover::Retry);
        }
        // Only recoverers remove another process's lock, and they are serialized, so the
        // rename moves exactly the lock judged here.
        if !start(remove_if_unchanged(lock_path.clone(), judged_raw)).await? {
            return Ok(Takeover::Retry);
        }
        Ok(if start(try_claim(lock_path, body, None)).await? {
            Takeover::Acquired
        } else {
            Takeover::Retry
        })
    }
    .await;
    disk::unlink_quietly(&breaker).await;
    taken
}

async fn remove_if_unchanged(lock_path: String, expected: String) -> Result<bool, LockError> {
    remove_lock_if_unchanged(&lock_path, &expected)
        .await
        .map_err(|error| LockError::Random(error.to_string()))
}

/// Wait for another starter's takeover to finish; false if its recovery file outlived the wait.
async fn wait_for_recovery(breaker: String) -> bool {
    let deadline = date_now() + RECOVERY_WAIT_MS;
    while date_now() < deadline {
        sleep(RECOVERY_POLL_MS).await;
        if start(read_lock_raw(breaker.clone())).await.is_none() {
            return true;
        }
    }
    false
}

fn owned_lock(lock_path: String, body: String) -> AcquireResult {
    let released = Rc::new(Cell::new(false));
    AcquireResult::Acquired(Release(Rc::new(move || {
        let released = released.clone();
        let (lock_path, body) = (lock_path.clone(), body.clone());
        start(async move {
            if released.replace(true) {
                return Ok(());
            }
            // A successor's claim has other bytes and is left alone.
            start(remove_if_unchanged(lock_path, body)).await?;
            Ok(())
        })
    })))
}

async fn mkdir_safe(dir: String) -> Result<(), LockError> {
    Ok(disk::make_dirs(&dir).await?)
}

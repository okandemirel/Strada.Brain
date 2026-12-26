//! `daemon/real-tree-guardian.ts`: the detect-and-fix loop for the real project tree. On a slow
//! interval, when no foreground task runs, it has the tree compiled; on red it submits one fix
//! task and waits for that to settle.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::daemon::real_tree_guardian::{
    PlayVerdict, RealTreeGuardianSnapshot, TreeVerdict,
};
use sb_contracts::tasks::types::{ACTIVE_STATUSES, DAEMON_RUN_CHANNEL, TaskStatus};
use sb_contracts::traits::{
    TaskControl, TaskControlSubmitOptions, TaskControlSubmitOptionsSupervisorMode,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{self, Object, Value};
use sb_js::jsre::{ErrorKind, JsError, RegExp, replace_all};
use sb_js::number::{number_to_string, to_number};
use sb_js::{DepthGuard, JsString, js_concat, js_join};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Thrown, TimerHandle, date_now, detach, set_interval, set_timeout, start, yield_now};
use sha2::{Digest, Sha256};

use super::error::DaemonError;
use super::reporting::digest_formatter::math_round;

const DEFAULT_INTERVAL_MS: f64 = 15.0 * 60_000.0;
/// The boot look: after salvage has had its say, before the first sprint turn lands.
const DEFAULT_FIRST_CHECK_DELAY_MS: f64 = 2.0 * 60_000.0;
/// The write-back look: right after the files land.
const DEFAULT_WRITE_BACK_CHECK_DELAY_MS: f64 = 5_000.0;
/// After submitting a fix, verify no sooner than this.
const POST_FIX_QUIET_MS: f64 = 10.0 * 60_000.0;
/// Fix attempts per distinct error fingerprint before escalating.
const MAX_FIX_ATTEMPTS_PER_FINGERPRINT: f64 = 3.0;
/// Consecutive fix attempts that fail to beat the fewest errors seen, before escalating.
const MAX_ATTEMPTS_WITHOUT_PROGRESS: f64 = 3.0;
/// The back-off after escalating; a changed error list resets earlier.
const ESCALATION_BACKOFF_MS: f64 = 6.0 * 60.0 * 60_000.0;
/// Consecutive ticks whose verifier could not run before the user is told.
const BLIND_TICKS_BEFORE_ESCALATION: u64 = 4;
/// How often a steady green tree is noted.
const GREEN_HEARTBEAT_MS: f64 = 60.0 * 60_000.0;
/// Least time between two play-throughs.
const PLAY_MIN_INTERVAL_MS: f64 = 20.0 * 60_000.0;
/// How long one fix task may run, counted from the first tick that sees it out of the queue.
const MAX_FIX_TASK_RUNTIME_MS: f64 = 45.0 * 60_000.0;

/// What a verifier answers. `ran: Some(false)` says it could not run, which says nothing about
/// the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct VerifierAnswer {
    pub ok: bool,
    pub detail: JsString,
    pub ran: Option<bool>,
}

/// The verifier of a project root; an `Err` is its rejection.
pub type RealTreeVerifier =
    Rc<dyn Fn(String) -> LocalFuture<'static, Result<VerifierAnswer, AppError>>>;

/// Delivers one note to a chat.
pub type GuardianMessenger =
    Rc<dyn Fn(String, JsString) -> LocalFuture<'static, Result<(), AppError>>>;

pub struct RealTreeGuardianOptions {
    pub task_manager: Rc<dyn TaskControl>,
    pub verify: RealTreeVerifier,
    /// The play rung; without it the guardian only compiles.
    pub play: Option<RealTreeVerifier>,
    pub project_root: String,
    pub messenger: Option<GuardianMessenger>,
    /// Where notes go; the CLI's local session when absent.
    pub chat_id: Option<String>,
    pub interval_ms: Option<f64>,
    /// The clock; `Date.now` when absent.
    pub now: Option<Rc<dyn Fn() -> f64>>,
    pub first_check_delay_ms: Option<f64>,
    pub write_back_check_delay_ms: Option<f64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Rung {
    Compile,
    Play,
}

struct State {
    timer: Option<TimerHandle>,
    pending_check: Option<TimerHandle>,
    tick_in_flight: bool,
    fix_task_id: Option<String>,
    fix_task_started_at: f64,
    /// When a tick first saw the fix out of the queue; 0 = not yet.
    fix_task_running_since: f64,
    /// The rung the fix in the slot was submitted for.
    fix_rung: Rung,
    next_verify_at: f64,
    red_fingerprint: Option<String>,
    fix_attempts: f64,
    /// Fewest errors since the tree was last green; infinite when none yet.
    best_error_count: f64,
    attempts_without_progress: f64,
    escalated: bool,
    blind_streak: u64,
    blind_reported: bool,
    last_green_note_at: f64,
    was_red: bool,
    last_verdict: TreeVerdict,
    last_play_verdict: PlayVerdict,
    last_play_detail: JsString,
    last_played_at: f64,
    /// Something reached the tree since the last play-through.
    play_dirty: bool,
    play_fingerprint: Option<String>,
    play_fix_attempts: f64,
    last_checked_at: f64,
    last_error_count: Option<f64>,
    last_detail: JsString,
}

struct Inner {
    task_manager: Rc<dyn TaskControl>,
    verify: RealTreeVerifier,
    play: Option<RealTreeVerifier>,
    project_root: String,
    messenger: Option<GuardianMessenger>,
    chat_id: String,
    interval_ms: f64,
    now: Rc<dyn Fn() -> f64>,
    first_check_delay_ms: f64,
    write_back_check_delay_ms: f64,
    state: RefCell<State>,
}

#[derive(Clone)]
pub struct RealTreeGuardian(Rc<Inner>);

fn text(s: impl AsRef<str>) -> JsString {
    JsString::from(s.as_ref())
}

fn concat(parts: &[&JsString]) -> JsString {
    js_concat(parts)
}

/// `value.slice(0, end)`.
fn head(value: &JsString, end: i64) -> JsString {
    value.slice(0, Some(end))
}

fn regex(source: &str, flags: &str) -> Result<RegExp, DaemonError> {
    Ok(RegExp::from_str(source, flags)?)
}

/// `value?.key` of a parsed JSON value.
fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(object) => object_get(object, key),
        _ => None,
    }
}

fn object_get<'a>(object: &'a Object, key: &str) -> Option<&'a Value> {
    object.get(key)
}

/// The nesting at which joining an array runs out of stack.
const JOIN_DEPTH: usize = 3000;

/// `String(value)` of a parsed JSON value.
fn js_string_of(value: &Value, depth: &mut DepthGuard) -> Result<JsString, DaemonError> {
    Ok(match value {
        Value::Undefined => text("undefined"),
        Value::Null => text("null"),
        Value::Bool(b) => text(if *b { "true" } else { "false" }),
        Value::Number(n) => text(number_to_string(*n)),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                parts.push(match item {
                    Value::Null | Value::Undefined => JsString::new(),
                    item => depth.enter(|deeper| js_string_of(item, deeper))??,
                });
            }
            js_join(&parts, ",")
        }
        // An own `toString` out of JSON is not callable, and `valueOf` gives no primitive.
        Value::Object(o) if o.get("toString").is_some() => {
            return Err(DaemonError::Js(JsError {
                kind: ErrorKind::TypeError,
                message: "Cannot convert object to primitive value".to_owned(),
            }));
        }
        Value::Object(_) => text("[object Object]"),
    })
}

/// `String(entry?.key ?? "")`.
fn field(entry: &Value, key: &str) -> Result<JsString, DaemonError> {
    match member(entry, key) {
        None | Some(Value::Null | Value::Undefined) => Ok(JsString::new()),
        Some(value) => js_string_of(value, &mut DepthGuard::new(JOIN_DEPTH)),
    }
}

fn message_of(entry: &Value) -> Result<JsString, DaemonError> {
    let message = field(entry, "message")?;
    Ok(JsString::from_units(
        sb_js::trim_units(message.units()).to_vec(),
    ))
}

/// `String(entry?.type ?? "").toLowerCase()`.
fn type_of(entry: &Value) -> Result<JsString, DaemonError> {
    Ok(lower(&field(entry, "type")?))
}

/// `toLowerCase()`; a lone surrogate stays.
fn lower(value: &JsString) -> JsString {
    if let Some(value) = value.to_utf8() {
        return text(sb_js::to_lower_case(&value));
    }
    let mut out = JsString::new();
    let mut run = String::new();
    for unit in char::decode_utf16(value.units().iter().copied()) {
        match unit {
            Ok(c) => run.push(c),
            Err(lone) => {
                out.push_str(&sb_js::to_lower_case(&run));
                run.clear();
                out.push(&JsString::from_units(vec![lone.unpaired_surrogate()]));
            }
        }
    }
    out.push_str(&sb_js::to_lower_case(&run));
    out
}

fn test(source: &str, value: &JsString) -> Result<bool, DaemonError> {
    Ok(regex(source, "i")?.test(value.units()))
}

fn is_warning_line(message: &JsString) -> Result<bool, DaemonError> {
    Ok(test(r"\bwarning\s+(?:CS|BC|NU)\d{4}\b", message)? && !test(r"\berror\b", message)?)
}

fn is_error_entry(entry: &Value) -> Result<bool, DaemonError> {
    let message = message_of(entry)?;
    if is_warning_line(&message)? {
        return Ok(false);
    }
    let kind = type_of(entry)?;
    Ok(["error", "exception", "assert"]
        .iter()
        .any(|known| kind == text(known))
        || test(r"\berror\s+(?:CS|BC|NU)\d{4}\b", &message)?)
}

/// The messages that differ in more than case and spacing, empty ones dropped.
fn distinct(messages: Vec<JsString>) -> Result<Vec<JsString>, DaemonError> {
    let mut spaces = regex(r"\s+", "g")?;
    let mut seen: Vec<JsString> = Vec::new();
    let mut seen_set = std::collections::HashSet::new();
    let mut out = Vec::new();
    for message in messages {
        let collapsed = replace_all(message.units(), &mut spaces, &[u16::from(b' ')])?;
        let key = lower(&JsString::from_units(collapsed));
        if key.is_empty() || !seen_set.insert(key.units().to_vec()) {
            continue;
        }
        seen.push(key);
        out.push(message);
    }
    Ok(out)
}

/// The verifier's verdict reduced to what a fixer can act on: the errors the compile payload
/// lists. Anything else, and a payload that lists none, is returned as it is.
pub fn compact_compile_detail(detail: &JsString) -> Result<JsString, DaemonError> {
    let Ok(root) = json::parse_js(detail) else {
        return Ok(detail.clone());
    };
    let entries = member(&root, "compile")
        .and_then(|compile| member(compile, "diagnostics"))
        .and_then(|diagnostics| member(diagnostics, "entries"));
    let Some(Value::Array(entries)) = entries else {
        return Ok(detail.clone());
    };

    let mut messages = Vec::new();
    let mut error_entries = Vec::new();
    for entry in entries {
        if is_error_entry(entry)? {
            error_entries.push(entry);
        }
    }
    for entry in error_entries {
        messages.push(message_of(entry)?);
    }
    let errors = distinct(messages)?;
    if errors.is_empty() {
        return Ok(detail.clone());
    }
    let mut warning_entries = Vec::new();
    for entry in entries {
        if type_of(entry)? == text("warning") || is_warning_line(&message_of(entry)?)? {
            warning_entries.push(entry);
        }
    }
    let mut messages = Vec::new();
    for entry in warning_entries {
        messages.push(message_of(entry)?);
    }
    let warnings = distinct(messages)?;

    let reason = match member(&root, "reason") {
        Some(Value::String(reason)) => reason.clone(),
        _ => text(format!("Compile failed with {} error(s).", errors.len())),
    };
    let item = |message: &JsString| concat(&[&text("- "), message]);
    let mut lines = vec![reason, text(format!("{} distinct error(s):", errors.len()))];
    lines.extend(errors.iter().take(40).map(item));
    if !warnings.is_empty() {
        lines.push(text(format!(
            "{} warning(s) — not errors; the tree is red because of the errors above:",
            warnings.len()
        )));
        lines.extend(warnings.iter().take(10).map(item));
    }
    Ok(js_join(&lines, "\n"))
}

/// How many errors the verifier counted, if it named a number: the JSON field first, then the
/// prose.
pub fn count_compile_errors(detail: &JsString) -> Result<Option<f64>, DaemonError> {
    if detail.is_empty() {
        return Ok(None);
    }
    let first = |source: &str| -> Result<Option<String>, DaemonError> {
        let units = detail.units();
        Ok(regex(source, "i")?
            .exec(units)
            .and_then(|found| found.group(units, 1))
            .map(String::from_utf16_lossy))
    };
    let json = first(r#""compileErrors"\s*:\s*(\d+)"#)?;
    let prose = first(r"(\d+)\s*(?:error\(s\)|errors?\b)")?;
    Ok(json
        .or(prose)
        .map(|raw| to_number(&raw))
        .filter(|n| n.is_finite()))
}

fn play_fix_task_prompt(detail: &JsString, project_root: &str) -> JsString {
    concat(&[
        &text(format!(
            "The REAL project tree at {project_root} compiles but CANNOT BE PLAYED by the framework. unity_playthrough said:\n\n"
        )),
        &head(detail, 1500),
        &text(
            "\n\nWork directly in the real tree (no workspace lease is used for this task). Fix what the verdict names — \
             a Strada.Core.Play.IPlaythroughDriver that is not registered, a bootstrapper that never publishes its \
             services, a session that never ends, a screen that never changes — then run unity_playthrough again and \
             report its verdict VERBATIM. Do not touch art and do not audit; a verdict that is not ok is not done.",
        ),
    ])
}

fn fix_task_prompt(detail: &JsString, project_root: &str) -> Result<JsString, DaemonError> {
    Ok(concat(&[
        &text(format!(
            "The REAL project tree at {project_root} does not compile. This is the tree the user opens — it must stay green. Errors:\n"
        )),
        &compact_compile_detail(detail)?,
        &text(
            "\n\nFix the root cause directly on this tree (you are NOT in a workspace lease — edits land on the real \
             project, which is exactly what is needed here; deletions are allowed and often the point — e.g. a \
             duplicate type left by a salvage merge). Then verify with unity_verify_change and report the verdict.",
        ),
    ]))
}

/// `createHash("sha256").update(detail).digest("hex").slice(0, 16)`.
fn fingerprint_of(detail: &JsString) -> String {
    Sha256::digest(detail.to_string_lossy().as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn warn(message: &str, meta: Meta) {
    let _ = get_logger_safe().warn(message, Some(meta));
}

fn info(message: &str, meta: Meta) {
    let _ = get_logger_safe().info(message, Some(meta));
}

fn one(key: &str, value: impl Into<sb_log::MetaValue>) -> Meta {
    let mut meta = Meta::new();
    meta.insert(key, value);
    meta
}

impl RealTreeGuardian {
    pub fn new(options: RealTreeGuardianOptions) -> Self {
        let state = State {
            timer: None,
            pending_check: None,
            tick_in_flight: false,
            fix_task_id: None,
            fix_task_started_at: 0.0,
            fix_task_running_since: 0.0,
            fix_rung: Rung::Compile,
            next_verify_at: 0.0,
            red_fingerprint: None,
            fix_attempts: 0.0,
            best_error_count: f64::INFINITY,
            attempts_without_progress: 0.0,
            escalated: false,
            blind_streak: 0,
            blind_reported: false,
            last_green_note_at: 0.0,
            was_red: false,
            last_verdict: TreeVerdict::Unknown,
            last_play_verdict: PlayVerdict::Unknown,
            last_play_detail: JsString::new(),
            last_played_at: 0.0,
            play_dirty: true,
            play_fingerprint: None,
            play_fix_attempts: 0.0,
            last_checked_at: 0.0,
            last_error_count: None,
            last_detail: JsString::new(),
        };
        RealTreeGuardian(Rc::new(Inner {
            task_manager: options.task_manager,
            verify: options.verify,
            play: options.play,
            project_root: options.project_root,
            messenger: options.messenger,
            chat_id: options.chat_id.unwrap_or_else(|| "cli-local".to_owned()),
            interval_ms: options.interval_ms.unwrap_or(DEFAULT_INTERVAL_MS),
            now: options.now.unwrap_or_else(|| Rc::new(date_now)),
            first_check_delay_ms: options
                .first_check_delay_ms
                .unwrap_or(DEFAULT_FIRST_CHECK_DELAY_MS),
            write_back_check_delay_ms: options
                .write_back_check_delay_ms
                .unwrap_or(DEFAULT_WRITE_BACK_CHECK_DELAY_MS),
            state: RefCell::new(state),
        }))
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.0.state.borrow_mut())
    }

    fn now(&self) -> f64 {
        (self.0.now)()
    }

    /// Starts the interval and arms the boot check.
    pub fn start(&self) {
        if self.with(|s| s.timer.is_some()) {
            return;
        }
        let this = self.clone();
        let handle = set_interval(self.0.interval_ms, move || {
            this.run_tick(false, "Real-tree guardian tick failed", None);
        });
        handle.unref();
        self.with(|s| s.timer = Some(handle));
        // Boot salvage may have written into the project: look soon.
        self.check_soon("boot", self.0.first_check_delay_ms);
    }

    /// A lease was written back into the project: verify it soon, foreground work or not.
    pub fn note_write_back(&self, source: &str) {
        self.with(|s| s.play_dirty = true);
        self.check_soon(source, self.0.write_back_check_delay_ms);
    }

    fn check_soon(&self, source: &str, delay_ms: f64) {
        if let Some(pending) = self.with(|s| s.pending_check.clone()) {
            pending.clear();
        }
        let this = self.clone();
        let source = source.to_owned();
        let handle = set_timeout(delay_ms, move || {
            this.with(|s| {
                s.pending_check = None;
                s.next_verify_at = 0.0;
            });
            this.run_tick(
                true,
                "Real-tree guardian write-back check failed",
                Some(source),
            );
        });
        handle.unref();
        self.with(|s| s.pending_check = Some(handle));
    }

    /// `void this.tick(opts).catch(warn)`.
    fn run_tick(&self, ignore_foreground: bool, failed: &'static str, source: Option<String>) {
        let this = self.clone();
        let tick = start(async move {
            this.tick(ignore_foreground)
                .await
                .map_err(|error| error.to_string())
        });
        detach("real-tree guardian", async move {
            if let Err(error) = tick.await {
                let mut meta = Meta::new();
                if let Some(source) = &source {
                    meta.insert("source", source.as_str());
                }
                meta.insert("error", error.as_str());
                warn(failed, meta);
            }
            Ok::<(), Thrown>(())
        });
    }

    pub fn stop(&self) {
        if let Some(timer) = self.with(|s| s.timer.take()) {
            timer.clear();
        }
        if let Some(pending) = self.with(|s| s.pending_check.take()) {
            pending.clear();
        }
    }

    /// One look at the tree. `ignore_foreground` is the look a write-back or a boot earns.
    pub async fn tick(&self, ignore_foreground: bool) -> Result<(), DaemonError> {
        if self.with(|s| s.tick_in_flight) {
            return Ok(());
        }
        if self.now() < self.with(|s| s.next_verify_at) {
            return Ok(());
        }
        // Never compete with sprint work.
        if !ignore_foreground && self.0.task_manager.has_active_foreground_tasks()? {
            return Ok(());
        }
        self.with(|s| s.tick_in_flight = true);
        let looked = self.look().await;
        self.with(|s| s.tick_in_flight = false);
        looked
    }

    async fn look(&self) -> Result<(), DaemonError> {
        // A submitted fix that is in flight is given room. One that has not left the queue is
        // not touching the tree, so the tree is verified while it waits.
        let mut queued_fix_id: Option<String> = None;
        if let Some(id) = self.fix_task_id() {
            let fix = self.0.task_manager.get_status(id.clone())?;
            if let Some(fix) = fix
                .as_ref()
                .filter(|fix| ACTIVE_STATUSES.contains(&fix.status))
            {
                if self.with(|s| s.fix_task_running_since) == 0.0
                    && matches!(fix.status, TaskStatus::Planning | TaskStatus::Executing)
                {
                    let now = self.now();
                    self.with(|s| s.fix_task_running_since = now);
                }
                let since_now = self.now();
                let since = self.with(|s| s.fix_task_running_since);
                let ran_for = since_now - since;
                if since > 0.0 && ran_for > MAX_FIX_TASK_RUNTIME_MS {
                    // Take the tree back: the task is looping inside itself.
                    let mut meta = one("fixTaskId", id.as_str());
                    meta.insert("ranForMinutes", math_round(ran_for / 60_000.0));
                    warn(
                        "Real-tree fix task overran its budget — cancelling and re-diagnosing",
                        meta,
                    );
                    // Already settled is nothing to report.
                    let _ = self.0.task_manager.cancel(id);
                    self.clear_slot();
                } else if fix.status == TaskStatus::Pending {
                    queued_fix_id = Some(id);
                } else {
                    return Ok(());
                }
            }
            if let Some(finished) = self.fix_task_id()
                && queued_fix_id.is_none()
            {
                let settled_ok = fix
                    .as_ref()
                    .is_some_and(|fix| fix.status == TaskStatus::Completed);
                self.clear_slot();
                if !settled_ok {
                    warn(
                        "Real-tree fix task did not complete; re-diagnosing",
                        one("fixTaskId", finished.as_str()),
                    );
                }
            }
        }

        let verify = (self.0.verify)(self.0.project_root.clone());
        let verdict = start(verify).await?;
        let checked_at = self.now();
        self.with(|s| s.last_checked_at = checked_at);
        if verdict.ran == Some(false) {
            self.with(|s| {
                s.last_verdict = TreeVerdict::Blind;
                s.last_detail = head(&verdict.detail, 300);
            });
            let this = self.clone();
            let detail = verdict.detail;
            start(async move {
                this.note_blind_tick(detail).await;
            })
            .await;
            return Ok(());
        }
        self.with(|s| {
            s.blind_streak = 0;
            s.blind_reported = false;
        });
        if verdict.ok {
            // A queued compile fix has nothing left to do; a queued play fix is judged by the
            // play rung.
            if let Some(id) = &queued_fix_id
                && self.with(|s| s.fix_rung) == Rung::Compile
            {
                self.withdraw_queued_fix(id)?;
            }
            let recovered = self.with(|s| {
                s.last_verdict = TreeVerdict::Green;
                s.last_error_count = Some(0.0);
                s.last_detail = JsString::new();
                let recovered = s.was_red;
                s.red_fingerprint = None;
                s.fix_attempts = 0.0;
                s.best_error_count = f64::INFINITY;
                s.attempts_without_progress = 0.0;
                s.escalated = false;
                s.was_red = false;
                recovered
            });
            let now = self.now();
            let root = self.0.project_root.as_str();
            if recovered {
                info("Real tree is back to green", one("projectRoot", root));
                self.tell(text("✅ The project tree compiles again.")).await;
                self.with(|s| s.last_green_note_at = now);
            } else {
                let last = self.with(|s| s.last_green_note_at);
                if last == 0.0 || now - last >= GREEN_HEARTBEAT_MS {
                    info(
                        "Real-tree guardian: tree is green",
                        one("projectRoot", root),
                    );
                    self.with(|s| s.last_green_note_at = now);
                }
            }
            let queued_play = match queued_fix_id {
                Some(id) if self.with(|s| s.fix_rung) == Rung::Play && self.is_queued(&id)? => {
                    Some(id)
                }
                _ => None,
            };
            self.await_play(queued_play).await?;
            return Ok(());
        }
        self.with(|s| s.was_red = true);

        // The same error list as the failed attempts before counts a streak.
        let fingerprint = fingerprint_of(&verdict.detail);
        // A repair that keeps changing which errors exist never repeats a list, so progress is
        // counted as well.
        let errors = count_compile_errors(&verdict.detail)?;
        self.with(|s| {
            s.last_verdict = TreeVerdict::Red;
            s.last_error_count = errors;
        });
        let compact = head(&compact_compile_detail(&verdict.detail)?, 300);
        self.with(|s| s.last_detail = compact);
        if let Some(id) = &queued_fix_id
            && (self.with(|s| s.fix_rung) == Rung::Compile || !self.withdraw_queued_fix(id)?)
        {
            // A queued compile fix already carries this job.
            return Ok(());
        }
        if let Some(errors) = errors {
            let (stuck, attempts, best, escalated) = self.with(|s| {
                if errors < s.best_error_count {
                    s.best_error_count = errors;
                    s.attempts_without_progress = 0.0;
                } else {
                    s.attempts_without_progress += 1.0;
                }
                (
                    s.attempts_without_progress >= MAX_ATTEMPTS_WITHOUT_PROGRESS,
                    s.attempts_without_progress,
                    s.best_error_count,
                    s.escalated,
                )
            });
            if stuck {
                if !escalated {
                    self.with(|s| s.escalated = true);
                    let mut meta = one("errors", errors);
                    meta.insert("best", best);
                    meta.insert("attemptsWithoutProgress", attempts);
                    warn(
                        "Real-tree guardian escalating: autonomous repair is not converging",
                        meta,
                    );
                    self.tell(concat(&[
                        &text(format!(
                            "❌ Autonomous repair is NOT converging — {} attempts in a row failed to get below {} error(s), and the tree is at {}. Stopping so a person can look.\n```\n",
                            number_to_string(attempts),
                            number_to_string(best),
                            number_to_string(errors)
                        )),
                        &head(&verdict.detail, 500),
                        &text("\n```"),
                    ]))
                    .await;
                }
                let until = self.now() + ESCALATION_BACKOFF_MS;
                self.with(|s| s.next_verify_at = until);
                return Ok(());
            }
        }

        if self.with(|s| s.red_fingerprint.as_deref() == Some(fingerprint.as_str())) {
            let (attempts, escalated) = self.with(|s| (s.fix_attempts, s.escalated));
            if attempts >= MAX_FIX_ATTEMPTS_PER_FINGERPRINT {
                if !escalated {
                    self.with(|s| s.escalated = true);
                    let mut meta = one("attempts", attempts);
                    meta.insert("fingerprint", fingerprint.as_str());
                    warn(
                        "Real-tree guardian escalating: same errors after max fix attempts",
                        meta,
                    );
                    self.tell(concat(&[
                        &text(format!(
                            "❌ The project tree stayed red after {} autonomous fix attempts — the same errors persist and this needs a person.\n```\n",
                            number_to_string(attempts)
                        )),
                        &head(&verdict.detail, 500),
                        &text("\n```"),
                    ]))
                    .await;
                }
                let until = self.now() + ESCALATION_BACKOFF_MS;
                self.with(|s| s.next_verify_at = until);
                return Ok(());
            }
        } else {
            self.with(|s| {
                s.red_fingerprint = Some(fingerprint.clone());
                s.fix_attempts = 0.0;
                s.escalated = false;
            });
        }
        let attempt = self.with(|s| {
            s.fix_attempts += 1.0;
            s.fix_attempts
        });

        let mut meta = one("detail", head(&verdict.detail, 300));
        meta.insert("attempt", attempt);
        meta.insert("fingerprint", fingerprint.as_str());
        warn("Real tree is red — submitting autonomous fix", meta);
        let prompt = fix_task_prompt(&verdict.detail, &self.0.project_root)?;
        let id = self.submit(&prompt)?;
        let started = self.now();
        self.with(|s| {
            s.fix_task_id = Some(id);
            s.fix_task_started_at = started;
            s.fix_task_running_since = 0.0;
            s.fix_rung = Rung::Compile;
        });
        let until = self.now() + POST_FIX_QUIET_MS;
        self.with(|s| s.next_verify_at = until);
        if self.0.messenger.is_some() {
            let shown = head(&compact_compile_detail(&verdict.detail)?, 500);
            self.tell(concat(&[
                &text(format!(
                    "⚠️ The project tree doesn't compile — I'm fixing it autonomously (attempt {}/{}).\n```\n",
                    number_to_string(attempt),
                    number_to_string(MAX_FIX_ATTEMPTS_PER_FINGERPRINT)
                )),
                &shown,
                &text("\n```"),
            ]))
            .await;
        }
        Ok(())
    }

    /// The fix task in the slot; an empty id is none.
    fn fix_task_id(&self) -> Option<String> {
        self.with(|s| s.fix_task_id.clone().filter(|id| !id.is_empty()))
    }

    fn clear_slot(&self) {
        self.with(|s| {
            s.fix_task_id = None;
            s.fix_task_started_at = 0.0;
            s.fix_task_running_since = 0.0;
        });
    }

    fn submit(&self, prompt: &JsString) -> Result<String, DaemonError> {
        let task = self.0.task_manager.submit(
            self.0.chat_id.clone(),
            DAEMON_RUN_CHANNEL.to_owned(),
            prompt.to_string_lossy(),
            Some(TaskControlSubmitOptions {
                origin: Some(TaskOrigin::Daemon),
                trigger_name: Some("real-tree-guardian".to_owned()),
                workspace_policy: Some("none".to_owned()),
                // One agent fixes the named errors.
                supervisor_mode: Some(TaskControlSubmitOptionsSupervisorMode::Off),
                goal_tree: None,
                force_shared_planning: None,
                user_content: None,
                attachments: None,
                orchestrator: None,
                conversation_id: None,
                user_id: None,
                parent_id: None,
                goal_root_id: None,
                agent_id: None,
                campaign_id: None,
            }),
        )?;
        Ok(task.id.to_string())
    }

    /// `await this.messenger(chatId, note).catch(() => undefined)`, where there is one.
    async fn tell(&self, note: JsString) {
        let Some(messenger) = &self.0.messenger else {
            return;
        };
        let sent = start(messenger(self.0.chat_id.clone(), note));
        let _ = sent.await;
        // `catch` makes one more promise to wait for.
        yield_now().await;
    }

    /// `await this.maybePlay(queuedFix)`.
    async fn await_play(&self, queued_fix: Option<String>) -> Result<(), DaemonError> {
        let this = self.clone();
        start(async move { this.maybe_play(queued_fix).await.map_err(AppError::from) }).await?;
        Ok(())
    }

    /// The play rung: on a compiling tree, after a change, not more often than the interval.
    /// `queued_fix` is a play fix still in the queue, which an ok play-through withdraws.
    async fn maybe_play(&self, queued_fix: Option<String>) -> Result<(), DaemonError> {
        let Some(play) = &self.0.play else {
            return Ok(());
        };
        if !self.with(|s| s.play_dirty) {
            return Ok(());
        }
        if let Some(id) = self.fix_task_id()
            && queued_fix.as_ref() != Some(&id)
        {
            return Ok(());
        }
        let now = self.now();
        let played = self.with(|s| s.last_played_at);
        if played > 0.0 && now - played < PLAY_MIN_INTERVAL_MS {
            return Ok(());
        }
        // The obligation is cleared only by an attempt that measured something.
        self.with(|s| {
            s.last_played_at = now;
            s.play_dirty = false;
        });
        let verdict = match start(play(self.0.project_root.clone())).await {
            Ok(verdict) => verdict,
            Err(error) => {
                let detail = head(&text(&error.message), 300);
                self.blind_play(detail, "Real-tree guardian: the play-through threw");
                return Ok(());
            }
        };
        if verdict.ran == Some(false) {
            let detail = head(&verdict.detail, 300);
            self.blind_play(detail, "Real-tree guardian: play-through could not run");
            return Ok(());
        }
        if verdict.ok {
            // Started meanwhile: it will write to the tree, so play again after it.
            if let Some(id) = queued_fix.as_ref().filter(|id| !id.is_empty())
                && !self.withdraw_queued_fix(id)?
            {
                self.with(|s| s.play_dirty = true);
            }
            let recovered = self.with(|s| {
                let recovered = s.last_play_verdict == PlayVerdict::Failed;
                s.last_play_verdict = PlayVerdict::Ok;
                s.last_play_detail = JsString::new();
                s.play_fingerprint = None;
                s.play_fix_attempts = 0.0;
                recovered
            });
            info(
                "Real-tree guardian: the game plays",
                one("projectRoot", self.0.project_root.as_str()),
            );
            if recovered {
                self.tell(text(
                    "✅ The real tree plays again — unity_playthrough is ok.",
                ))
                .await;
            }
            return Ok(());
        }
        let shown = head(&verdict.detail, 300);
        self.with(|s| {
            s.last_play_verdict = PlayVerdict::Failed;
            s.last_play_detail = shown.clone();
        });
        if queued_fix.as_ref().is_some_and(|id| !id.is_empty()) {
            // The queued fix still carries this job; the obligation to play again stands.
            self.with(|s| s.play_dirty = true);
            return Ok(());
        }
        let fingerprint = fingerprint_of(&verdict.detail);
        if self.with(|s| s.play_fingerprint.as_deref() == Some(fingerprint.as_str())) {
            let (attempts, escalated) = self.with(|s| (s.play_fix_attempts, s.escalated));
            if attempts >= MAX_FIX_ATTEMPTS_PER_FINGERPRINT {
                if !escalated {
                    self.with(|s| s.escalated = true);
                    let mut meta = one("attempts", attempts);
                    meta.insert("fingerprint", fingerprint.as_str());
                    warn(
                        "Real-tree guardian escalating: the game still cannot be played after max fix attempts",
                        meta,
                    );
                    self.tell(concat(&[
                        &text(format!(
                            "❌ The real tree compiles but still cannot be played after {} autonomous fix attempts — this needs a person.\n```\n",
                            number_to_string(attempts)
                        )),
                        &head(&verdict.detail, 500),
                        &text("\n```"),
                    ]))
                    .await;
                }
                self.with(|s| s.next_verify_at = now + ESCALATION_BACKOFF_MS);
                return Ok(());
            }
        } else {
            self.with(|s| {
                s.play_fingerprint = Some(fingerprint.clone());
                s.play_fix_attempts = 0.0;
            });
        }
        let attempt = self.with(|s| {
            s.play_fix_attempts += 1.0;
            s.play_fix_attempts
        });
        let mut meta = one("detail", shown);
        meta.insert("attempt", attempt);
        meta.insert("fingerprint", fingerprint.as_str());
        warn(
            "Real tree compiles but cannot be played — submitting autonomous fix",
            meta,
        );
        let id = self.submit(&play_fix_task_prompt(&verdict.detail, &self.0.project_root))?;
        self.with(|s| {
            s.fix_task_id = Some(id);
            s.fix_task_started_at = now;
            s.fix_task_running_since = 0.0;
            s.fix_rung = Rung::Play;
            // The fix will write back; play again after it.
            s.play_dirty = true;
            s.next_verify_at = now + POST_FIX_QUIET_MS;
        });
        self.tell(concat(&[
            &text(format!(
                "⚠️ The project compiles but cannot be played — I'm fixing it autonomously (attempt {}/{}).\n```\n",
                number_to_string(attempt),
                number_to_string(MAX_FIX_ATTEMPTS_PER_FINGERPRINT)
            )),
            &head(&verdict.detail, 500),
            &text("\n```"),
        ]))
        .await;
        Ok(())
    }

    fn blind_play(&self, detail: JsString, message: &str) {
        self.with(|s| {
            s.play_dirty = true;
            s.last_play_verdict = PlayVerdict::Blind;
            s.last_play_detail = detail.clone();
        });
        warn(message, one("detail", detail));
    }

    /// The fix in the slot is `id` and has not left the queue.
    fn is_queued(&self, id: &str) -> Result<bool, DaemonError> {
        if self.with(|s| s.fix_task_id.as_deref() != Some(id)) {
            return Ok(false);
        }
        Ok(self
            .0
            .task_manager
            .get_status(id.to_owned())?
            .is_some_and(|task| task.status == TaskStatus::Pending))
    }

    /// Takes back a fix that never left the queue; nothing ran, so nothing is counted. False
    /// when it started meanwhile.
    fn withdraw_queued_fix(&self, id: &str) -> Result<bool, DaemonError> {
        if !self.is_queued(id)? {
            return Ok(false);
        }
        // Already settled is nothing to report.
        let _ = self.0.task_manager.cancel(id.to_owned());
        self.with(|s| {
            if s.fix_rung == Rung::Play {
                s.play_fix_attempts = sb_js::number::js_max(0.0, s.play_fix_attempts - 1.0);
            } else {
                s.fix_attempts = sb_js::number::js_max(0.0, s.fix_attempts - 1.0);
            }
        });
        self.clear_slot();
        info(
            "Real-tree guardian withdrew a queued fix the tree no longer needs",
            one("fixTaskId", id),
        );
        Ok(true)
    }

    /// The last measurements; reading them looks at nothing.
    pub fn snapshot(&self) -> RealTreeGuardianSnapshot {
        self.with(|s| RealTreeGuardianSnapshot {
            last_play_verdict: s.last_play_verdict,
            last_play_detail: s.last_play_detail.clone(),
            last_played_at: s.last_played_at,
            play_fix_attempts: s.play_fix_attempts,
            project_root: self.0.project_root.clone(),
            last_verdict: s.last_verdict,
            last_checked_at: s.last_checked_at,
            last_error_count: s.last_error_count,
            last_detail: s.last_detail.clone(),
            fix_task_id: s.fix_task_id.clone(),
            fix_task_started_at: s.fix_task_started_at,
            fix_attempts: s.fix_attempts,
            max_fix_attempts: MAX_FIX_ATTEMPTS_PER_FINGERPRINT,
            best_error_count: Some(s.best_error_count).filter(|best| best.is_finite()),
            attempts_without_progress: s.attempts_without_progress,
            escalated: s.escalated,
            blind_streak: s.blind_streak as f64,
            next_verify_at: s.next_verify_at,
        })
    }

    /// Counts a tick whose verifier could not run, and tells the user once a streak.
    async fn note_blind_tick(&self, detail: JsString) {
        let streak = self.with(|s| {
            s.blind_streak += 1;
            s.blind_streak
        });
        if streak == 1 || streak.is_multiple_of(BLIND_TICKS_BEFORE_ESCALATION) {
            let mut meta = one("detail", head(&detail, 300));
            meta.insert("consecutive", streak as f64);
            warn(
                "Real-tree guardian could not verify the tree (verifier did not run)",
                meta,
            );
        }
        if streak >= BLIND_TICKS_BEFORE_ESCALATION
            && !self.with(|s| s.blind_reported)
            && self.0.messenger.is_some()
        {
            self.with(|s| s.blind_reported = true);
            let minutes = math_round(streak as f64 * self.0.interval_ms / 60_000.0);
            self.tell(concat(&[
                &text(format!(
                    "⚠️ The real-tree guardian has not been able to verify the project tree for {streak} consecutive checks (~{} min) — it is NOT watching the tree right now. Reason: ",
                    number_to_string(minutes)
                )),
                &head(&detail, 300),
            ]))
            .await;
        }
    }
}

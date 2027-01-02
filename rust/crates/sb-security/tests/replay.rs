//! Cases recorded from the original by `rust/fixtures/sb-security/W2-SEC1/record.ts`:
//! `cases.json` while the port was written, `heldout.json` with another seed afterwards.
//! `SB_SECURITY_FIXTURE` replays one more file, for a differential run over many seeds.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};
use sb_log::node_fs::symlink;
use sb_log::runtime_paths::home_dir;
use sb_replay::{Case, Outcome, TempDir, assert_replay, load_here, object, to_number};
use sb_security::Error;
use sb_security::agents::tools::{file_write, shell_exec};
use sb_security::security::access_policy::{
    EmptyAllowlistMode, is_allowed_by_any_of_policy, is_allowed_by_single_id_policy,
};
use sb_security::security::auth::{AuthManager, AuthOptions};
use sb_security::security::dm_policy::{
    AutonomousPreferences, DMPolicy, DestructiveShellFlag, HistoryKind, destructive_shell_flag,
    history_shell_command,
};
use sb_security::security::framework_package_path as framework;
use sb_security::security::open_no_follow::open_no_follow;
use sb_security::security::path_guard::{self as guard, PathApi, ValidatePathOptions};
use sb_security::security::prompt_injection as injection;
use sb_security::security::rate_limiter::{
    OverrideLogger, RateLimitOptions, RateLimitOverrideSource, RateLimitSettingField, RateLimiter,
    SpendLedgerReader, apply_stored_rate_limit_overrides, parse_rate_limit_value,
};
use sb_security::security::read_only_guard as read_only;
use sb_security::security::shell_lexer::{
    ShellLex, ShellOperator, ShellWord, lex_shell, plain_commands,
};
use sb_security::security::user_authorized_paths as user_paths;
use sb_security::vault::path_policy::canonical_vault_path;
use sb_values::common::cost_model::CacheableTokenUsage;

// ── Values ─────────────────────────────────────────────────────────────────

fn s(text: impl AsRef<str>) -> Value {
    Value::String(JsString::from(text.as_ref()))
}

fn list<T>(items: impl IntoIterator<Item = T>, each: impl Fn(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(each).collect())
}

fn strings<T: AsRef<str>>(items: &[T]) -> Value {
    list(items, s)
}

fn opt<T>(value: Option<T>, each: impl Fn(T) -> Value) -> Value {
    value.map_or(Value::Null, each)
}

fn or_undefined<T>(value: Option<T>, each: impl Fn(T) -> Value) -> Value {
    value.map_or(Value::Undefined, each)
}

static UNDEFINED: Value = Value::Undefined;

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&UNDEFINED)
}

fn is_undefined(value: &Value) -> bool {
    matches!(value, Value::Undefined)
        || matches!(value.get("$js"), Some(Value::String(t)) if *t == "undefined")
}

fn text(value: &Value) -> String {
    match value {
        Value::String(t) => t.to_string_lossy(),
        other => panic!("not text: {:?}", json::stringify(other)),
    }
}

fn given<'a>(input: &'a Value, key: &str) -> Option<&'a Value> {
    Some(field(input, key)).filter(|v| !is_undefined(v) && !matches!(v, Value::Null))
}

fn t(input: &Value, key: &str) -> String {
    text(field(input, key))
}

fn js(input: &Value, key: &str) -> JsString {
    match field(input, key) {
        Value::String(t) => t.clone(),
        _ => panic!("{key} is not text"),
    }
}

fn flag_of(input: &Value, key: &str) -> bool {
    matches!(field(input, key), Value::Bool(true))
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        _ => &[],
    }
}

fn texts(value: &Value) -> Vec<String> {
    items(value).iter().map(text).collect()
}

fn thrown(e: JsError) -> Outcome {
    Outcome::from(e)
}

fn failed(e: Error) -> Outcome {
    let name = if matches!(e, Error::InvalidRateLimit(_) | Error::Js(_)) {
        "RangeError"
    } else {
        "Error"
    };
    Outcome::error(name, e.to_string())
}

fn on_spine<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(future).expect("a runtime")
}

// ── Shell ──────────────────────────────────────────────────────────────────

fn word(w: &ShellWord) -> Value {
    object([
        ("value", s(&w.value)),
        ("raw", s(&w.raw)),
        ("expands", strings(&w.expands)),
        ("glob", Value::Bool(w.glob)),
    ])
}

fn commands(commands: &[Vec<ShellWord>]) -> Value {
    list(commands, |words| list(words, word))
}

fn lexed(r: &ShellLex) -> Value {
    object([
        ("commands", commands(&r.commands)),
        ("operators", list(&r.operators, |o| s(o.as_str()))),
        ("redirectTargets", strings(&r.redirect_targets)),
        ("nested", list(&r.nested, lexed)),
        ("hazards", list(&r.hazards, |h| s(h.as_str()))),
    ])
}

fn operator(name: &str) -> ShellOperator {
    use ShellOperator as O;
    [
        O::Pipe,
        O::PipeBoth,
        O::And,
        O::Or,
        O::Semicolon,
        O::Background,
        O::Newline,
    ]
    .into_iter()
    .find(|o| o.as_str() == name)
    .expect("an operator")
}

/// The key-shaped string the fixtures write as `$KEY`.
fn key() -> String {
    ["sk", "-", &"Q1w2E3r4T5y6U7i8O9p0".repeat(2)].concat()
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Every `from` in `text`, lone surrogates kept.
fn replaced(text: &JsString, from: &str, to: &str) -> JsString {
    let (from, to) = (units(from), units(to));
    let mut out = Vec::new();
    let mut rest = text.units();
    while let Some(&first) = rest.first() {
        if let Some(after) = rest.strip_prefix(from.as_slice()) {
            out.extend_from_slice(&to);
            rest = after;
        } else {
            out.push(first);
            rest = &rest[1..];
        }
    }
    JsString::from_units(out)
}

fn filled(input: &Value) -> JsString {
    replaced(&js(input, "text"), "$KEY", &key())
}

fn hidden(text: JsString) -> Value {
    Value::String(replaced(&text, &key(), "$KEY"))
}

// ── The tree ───────────────────────────────────────────────────────────────

struct Tree {
    _dir: TempDir,
    root: String,
}

impl Tree {
    fn build(spec: &Value) -> Tree {
        let dir = TempDir::new().expect("a temporary folder");
        let root = sb_log::node_fs::canonicalize(dir.path())
            .expect("its real path")
            .join("w")
            .to_string_lossy()
            .into_owned();
        fs::create_dir(&root).expect("the tree's folder");
        for entry in items(field(spec, "tree")) {
            let parts = items(entry);
            let kind = text(&parts[0]);
            let at = PathBuf::from(format!("{root}/{}", text(&parts[1])));
            match kind.as_str() {
                "dir" => fs::create_dir_all(&at).expect("a folder"),
                // With `/`: the owner records are JSON, where a `\\` would start an escape.
                "file" => fs::write(&at, text(&parts[2]).replace("$W", &root.replace('\\', "/")))
                    .expect("a file"),
                _ => symlink(&text(&parts[2]), at.to_str().expect("text")).expect("a link"),
            }
        }
        Tree { _dir: dir, root }
    }

    fn expand(&self, text: &str) -> String {
        text.replace("$W", &self.root)
    }

    fn out(&self, text: &str) -> String {
        // On Windows the root is found however its separators are written.
        let fold = |p: &str| {
            if cfg!(windows) {
                p.replace("\\\\", "/").replace('\\', "/")
            } else {
                p.to_owned()
            }
        };
        let (root, text) = (fold(&self.root), fold(text));
        let parent = root.strip_suffix("/w").expect("the tree's folder");
        let slash = |p: &str| p.trim_start_matches('/').to_owned();
        text.replace(&root, "$W")
            .replace(&slash(&root), "$W1")
            .replace(parent, "$P")
            .replace(&slash(parent), "$P1")
    }

    fn content(&self, path: &str) -> Value {
        fs::read(path).map_or(Value::Null, |b| s(String::from_utf8_lossy(&b)))
    }

    fn failure(&self, e: &Error) -> Value {
        object([
            ("code", opt(e.code(), s)),
            ("message", s(self.out(&e.to_string()))),
        ])
    }
}

thread_local! {
    /// The case being played was recorded on this system.
    static NATIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `$CWD`, `$UP`, `$UP2` and `$HOME` as the recorder writes them, the innermost folder first.
fn shown(path: &str) -> String {
    let cwd = std::env::current_dir().expect("a folder");
    let up = cwd.parent().expect("a checkout has a parent");
    let up2 = up.parent().expect("and that has one");
    let fold = |p: &str| {
        if cfg!(windows) {
            p.replace('\\', "/")
        } else {
            p.to_owned()
        }
    };
    fold(path)
        .replace(&fold(&cwd.to_string_lossy()), "$CWD")
        .replace(&fold(&up.to_string_lossy()), "$UP")
        .replace(&fold(&up2.to_string_lossy()), "$UP2")
        .replace(&fold(&home_dir()), "$HOME")
}

/// `/a/b` is a place nobody has. Resolved on Windows it takes the drive, where `$UP2` can be a
/// folder as near the top as `D:\a` (CI's) and take its first name for itself.
fn unplaced(target: &str, resolved: String) -> String {
    let derived = cfg!(windows) && !NATIVE.get();
    if derived && target.starts_with('/') && resolved.as_bytes().get(1) == Some(&b':') {
        return resolved.chars().skip(2).collect();
    }
    resolved
}

// ── Limits ─────────────────────────────────────────────────────────────────

/// Moves the virtual clock to `at`, forwards only.
async fn until(at: f64) {
    loop {
        let left = at - sb_rt::date_now();
        if left <= 0.0 {
            return;
        }
        sb_rt::sleep(left.min(1_000_000_000.0)).await;
    }
}

type Log = Rc<RefCell<Vec<Value>>>;

fn is_month_start(at: f64) -> bool {
    let first = |year: i32| {
        (0..12).map(move |m| {
            sb_js::date::utc_ms(f64::from(year), f64::from(m), 1.0, 0.0, 0.0, 0.0, 0.0)
        })
    };
    (2099..2400).flat_map(first).any(|t| t == at)
}

struct Ledger {
    log: Log,
    spec: Value,
    start: f64,
}

impl SpendLedgerReader for Ledger {
    fn recorded_spend_since(&self, since: f64) -> Result<f64, String> {
        let mut log = self.log.borrow_mut();
        log.extend(logged_since_mark());
        mark();
        log.push(list([s("since"), Value::Number(since - self.start)], |v| v));
        if let Some(fail) = given(&self.spec, "fail") {
            return Err(text(fail));
        }
        // The first of a month is asked for the month.
        Ok(to_number(field(
            &self.spec,
            if is_month_start(since) {
                "monthly"
            } else {
                "daily"
            },
        )))
    }
}

struct Stored(Value);

impl RateLimitOverrideSource for Stored {
    fn get_settings_override(&self, key: &str) -> Result<Option<String>, String> {
        Ok(given(&self.0, key).map(text))
    }
}

struct Unused;

impl OverrideLogger for Unused {
    fn info(&self, message: &str, meta: sb_log::Meta) {
        let _ = sb_log::get_logger().map(|l| l.info(message, Some(meta)));
    }
    fn warn(&self, message: &str, meta: sb_log::Meta) {
        let _ = sb_log::get_logger().map(|l| l.warn(message, Some(meta)));
    }
}

fn setting(name: &str) -> RateLimitSettingField {
    use RateLimitSettingField as F;
    [F::MessagesPerMinute, F::MessagesPerHour, F::TokensPerDay]
        .into_iter()
        .find(|f| f.name() == name)
        .expect("a field")
}

const MARK: &str = "-- replay mark --";

/// The logger keeps only its last lines, so a mark is logged and what follows it is read.
fn mark() {
    let logger = sb_log::get_logger().expect("a logger");
    logger.debug(MARK, None).expect("a line");
}

/// What the process's logger was given since the mark, as the recorder's stub saw it.
fn logged_since_mark() -> Vec<Value> {
    let ring = sb_log::get_logger().expect("a logger").ring_buffer();
    let from = ring
        .iter()
        .rposition(|e| e.message == MARK)
        .expect("the mark is still kept");
    ring.iter()
        .skip(from + 1)
        .map(|e| {
            let meta = e.meta.clone().map_or(Value::Null, Value::Object);
            list(
                [s(e.level.name()), Value::String(e.message.clone()), meta],
                |v| v,
            )
        })
        .collect()
}

fn options(config: &Value) -> RateLimitOptions {
    let number = |key| given(config, key).map(to_number);
    RateLimitOptions {
        messages_per_minute: number("messagesPerMinute"),
        messages_per_hour: number("messagesPerHour"),
        tokens_per_day: number("tokensPerDay"),
        daily_budget_usd: number("dailyBudgetUsd"),
        monthly_budget_usd: number("monthlyBudgetUsd"),
    }
}

async fn limiter_case(input: Value) -> Result<Value, Error> {
    let start = to_number(field(&input, "start"));
    until(start).await;
    // Entries of the ledger and of the logger, in the order they happen.
    let log: Log = Log::default();
    mark();
    let drain = |log: &Log| {
        log.borrow_mut().extend(logged_since_mark());
        mark();
    };
    let ledger_of = |spec: &Value| Ledger {
        log: log.clone(),
        spec: spec.clone(),
        start,
    };
    let ledger = given(&input, "ledger").map(ledger_of);
    let limiter = RateLimiter::new(
        options(field(&input, "config")),
        ledger.as_ref().map(|l| l as &dyn SpendLedgerReader),
    )?;
    drain(&log);
    let stored = Stored(field(&input, "stored").clone());
    let patch = apply_stored_rate_limit_overrides(&limiter, &stored, Some(&Unused))?;
    drain(&log);
    let mut out = vec![list(&patch, |(f, n)| {
        list([s(f.name()), Value::Number(*n)], |v| v)
    })];
    for step in items(field(&input, "steps")) {
        until(start + to_number(field(step, "at"))).await;
        let arg = field(step, "arg");
        let answer: Result<Value, String> = match t(step, "op").as_str() {
            "check" => limiter
                .check_message_rate(&text(arg))
                .map(|r| {
                    let mut o = Object::new();
                    o.insert("allowed", r.allowed);
                    if let Some(reason) = r.reason {
                        o.insert("reason", s(reason));
                    }
                    if let Some(ms) = r.retry_after_ms {
                        o.insert("retryAfterMs", ms);
                    }
                    Value::Object(o)
                })
                .map_err(|e| format!("{:?}: {}", e.kind, e.message)),
            "usage" => {
                let a = items(arg);
                let cache = items(&a[4]);
                let number = |i: usize| {
                    cache
                        .get(i)
                        .filter(|v| !matches!(v, Value::Null))
                        .map(to_number)
                };
                let usage = CacheableTokenUsage {
                    input_tokens: to_number(&a[0]),
                    output_tokens: to_number(&a[1]),
                    cache_creation_input_tokens: number(0),
                    cache_read_input_tokens: number(1),
                    model: Some(&a[3]).filter(|v| !matches!(v, Value::Null)).map(text),
                };
                limiter
                    .record_token_usage(usage, &text(&a[2]))
                    .map(|()| Value::Null)
                    .map_err(|e| e.to_string())
            }
            "snapshot" => {
                let q = limiter.get_snapshot();
                Ok(object([
                    ("tokensToday", q.tokens_today.into()),
                    ("costToday", q.cost_today.into()),
                    ("costThisMonth", q.cost_this_month.into()),
                    ("messagesToday", q.messages_today.into()),
                    ("activeUsers", q.active_users.into()),
                ]))
            }
            "update" => {
                let patch: Vec<_> = items(arg)
                    .iter()
                    .map(|e| (setting(&text(&items(e)[0])), items(e)[1].clone()))
                    .collect();
                limiter
                    .update_config(&patch)
                    .map(|()| Value::Null)
                    .map_err(|e| format!("RangeError: {e}"))
            }
            "seed" => limiter
                .seed_spend(&ledger_of(arg))
                .map(|()| Value::Null)
                .map_err(|e| e.to_string()),
            _ => {
                let c = limiter.get_config();
                Ok(object([
                    ("messagesPerMinute", c.messages_per_minute.into()),
                    ("messagesPerHour", c.messages_per_hour.into()),
                    ("tokensPerDay", c.tokens_per_day.into()),
                    ("dailyBudgetUsd", c.daily_budget_usd.into()),
                    ("monthlyBudgetUsd", c.monthly_budget_usd.into()),
                ]))
            }
        };
        drain(&log);
        out.push(answer.unwrap_or_else(s));
    }
    let logged = log.borrow().clone();
    Ok(object([
        ("out", Value::Array(out)),
        ("logged", Value::Array(logged)),
    ]))
}

async fn policy_case(input: Value) -> Value {
    let mut at = to_number(field(&input, "start"));
    let policy = DMPolicy::new();
    let mut out = Vec::new();
    for step in items(field(&input, "steps")) {
        at += to_number(field(step, "at"));
        until(at).await;
        let chat = t(step, "chat");
        let user = given(step, "user").map(text);
        let answer = if t(step, "op") == "init" {
            let expires = field(step, "expires");
            // NaN is written apart from "no expiry".
            let expires = (!matches!(expires, Value::Null)).then(|| at + to_number(expires));
            let preferences = AutonomousPreferences {
                autonomous_mode: flag_of(step, "on"),
                autonomous_expires_at: expires,
            };
            policy.init_from_profile(&chat, preferences, user.as_deref())
        } else {
            policy.is_autonomous_active(&chat, user.as_deref())
        };
        out.push(Value::Bool(answer));
    }
    Value::Array(out)
}

// ── Dispatch ───────────────────────────────────────────────────────────────

#[derive(Default)]
struct Replay {
    tree: Option<Tree>,
}

impl Replay {
    fn tree(&self) -> &Tree {
        self.tree.as_ref().expect("the tree case comes first")
    }

    fn run(&mut self, case: &Case) -> Outcome {
        let input = &case.input;
        match self.value(&case.op, input) {
            Ok(value) => Outcome::Ok(value),
            Err(thrown) => thrown,
        }
    }

    fn value(&mut self, op: &str, input: &Value) -> Result<Value, Outcome> {
        Ok(match op {
            "lex" => {
                let r =
                    lex_shell(&t(input, "command"), Some(flag_of(input, "cmd"))).map_err(thrown)?;
                lexed(&r)
            }
            "plain" => {
                let joiners: Vec<_> = texts(field(input, "joiners"))
                    .iter()
                    .map(|j| operator(j))
                    .collect();
                let found =
                    plain_commands(&t(input, "command"), &joiners, Some(flag_of(input, "cmd")))
                        .map_err(thrown)?;
                found.map_or(Value::Null, |c| commands(&c))
            }
            "flag" => {
                let flag =
                    destructive_shell_flag(&t(input, "command"), Some(&t(input, "platform")))
                        .map_err(thrown)?;
                opt(flag, |f| {
                    s(match f {
                        DestructiveShellFlag::Action => "action",
                        DestructiveShellFlag::Shape => "shape",
                    })
                })
            }
            "deep" => {
                let repeat = to_number(field(input, "repeat")) as usize;
                let command = format!("{}git push", t(input, "word").repeat(repeat));
                let flag = destructive_shell_flag(&command, Some("linux")).map_err(thrown)?;
                opt(flag, |_| s("action"))
            }
            "history" => {
                let found =
                    history_shell_command(&t(input, "command"), Some(&t(input, "platform")))
                        .map_err(thrown)?;
                opt(found, |h| {
                    let kind = match h.kind {
                        HistoryKind::Push => "push",
                        HistoryKind::History => "history",
                    };
                    object([("kind", s(kind)), ("command", s(h.command))])
                })
            }
            "tables" => tables()?,
            "detect" => {
                let d = injection::detect_prompt_injection(filled(input)).map_err(thrown)?;
                object([
                    ("clean", hidden(d.clean)),
                    ("flagged", Value::Bool(d.flagged)),
                    ("reasons", strings(&d.reasons)),
                ])
            }
            "sanitize" => {
                hidden(injection::sanitize_prompt_injection(filled(input)).map_err(thrown)?)
            }
            "retrieval" => retrieval(input)?,
            "readonly-tables" => object([
                ("write", strings(read_only::WRITE_TOOLS)),
                ("read", strings(read_only::READ_TOOLS)),
                ("prompt", s(read_only::get_read_only_system_prompt())),
            ]),
            "readonly" => {
                let traits = given(input, "traits").map(|v| read_only::ReadOnlyToolTraits {
                    read_only: given(v, "readOnly").map(|b| matches!(b, Value::Bool(true))),
                    read_only_inferred: given(v, "readOnlyInferred")
                        .map(|b| matches!(b, Value::Bool(true))),
                });
                let r = read_only::check_read_only_tool_access(
                    &t(input, "name"),
                    flag_of(input, "mode"),
                    traits,
                );
                let mut o = Object::new();
                o.insert("allowed", r.allowed);
                if let Some(error) = r.error {
                    o.insert("error", s(error));
                }
                if let Some(suggestion) = r.suggestion {
                    o.insert("suggestion", s(suggestion));
                }
                Value::Object(o)
            }
            "stub" => {
                let r = read_only::create_read_only_tool_stub(&t(input, "name"), "call-1");
                object([
                    ("toolCallId", s(r.tool_call_id)),
                    ("content", s(r.content)),
                    ("isError", Value::Bool(r.is_error)),
                ])
            }
            "policy" => {
                let set = |key| texts(field(input, key)).into_iter().collect();
                let mode = if t(input, "mode") == "open" {
                    EmptyAllowlistMode::Open
                } else {
                    EmptyAllowlistMode::Closed
                };
                let subject = t(input, "subject");
                list(
                    [
                        is_allowed_by_single_id_policy(&subject, &set("list"), mode),
                        is_allowed_by_any_of_policy(
                            &subject,
                            &set("list"),
                            &texts(field(input, "attributes")),
                            &set("roles"),
                            mode,
                        ),
                    ],
                    Value::Bool,
                )
            }
            "auth" => auth_case(input)?,
            "csharp" => {
                let name = t(input, "name");
                list(
                    [
                        guard::is_valid_csharp_identifier(&name, false),
                        guard::is_valid_csharp_identifier(&name, true),
                        guard::is_valid_csharp_type(&name),
                    ],
                    |r| Value::Bool(r.expect("a short name")),
                )
            }
            "refusal" => {
                Value::Bool(guard::is_path_target_refusal(&t(input, "text")).map_err(thrown)?)
            }
            "sensitive" => Value::Bool(guard::is_sensitive_path(&t(input, "p")).map_err(thrown)?),
            "framework" => {
                let p = t(input, "p");
                list(
                    [
                        Value::Bool(framework::is_framework_package_path(&p).map_err(thrown)?),
                        or_undefined(
                            framework::framework_package_write_refusal(&p).map_err(thrown)?,
                            s,
                        ),
                        Value::Bool(framework::is_unity_manifest_path(&p).map_err(thrown)?),
                    ],
                    |v| v,
                )
            }
            "manifest" => {
                let before = given(input, "before").map(text);
                let after = given(input, "after").map(text);
                let refusal =
                    framework::strada_manifest_change_refusal(before.as_deref(), after.as_deref())
                        .map_err(thrown)?;
                or_undefined(refusal, s)
            }
            "userpaths" => {
                let found = user_paths::extract_user_authorized_paths(&t(input, "message"))
                    .map_err(thrown)?;
                list(found, |p| s(shown(&p)))
            }
            "remember" => remember(),
            "authorized" => {
                let target = t(input, "target");
                let known = [
                    // `/a/b` itself; on Windows resolved, as every path the guard keeps.
                    // The derived answers know `/a/b` resolved; the recorder gives it as written.
                    if cfg!(windows) && !NATIVE.get() {
                        user_paths::resolve_user_named_path("/a/b")
                    } else {
                        "/a/b".to_owned()
                    },
                    user_paths::resolve_user_named_path("~/x"),
                    user_paths::resolve_user_named_path("x"),
                ];
                list(
                    [
                        Value::Bool(user_paths::is_user_authorized_path(&target, None)),
                        Value::Bool(user_paths::is_user_authorized_path(&target, Some(&[]))),
                        Value::Bool(user_paths::is_user_authorized_path(&target, Some(&known))),
                        s(shown(&unplaced(
                            &target,
                            user_paths::resolve_user_named_path(&target),
                        ))),
                    ],
                    |v| v,
                )
            }
            "win32" => {
                let (root, raw) = (t(input, "root"), t(input, "input"));
                list(
                    [
                        s(sb_js::path::win32::normalize(&raw)),
                        normalized(
                            guard::normalize_tool_path_input(&root, &raw, PathApi::Win32),
                            |r| r,
                        ),
                        s(shell_exec::redirect_source_working_directory(
                            &raw,
                            Some(&root),
                            "C:\\lease",
                            PathApi::Win32,
                        )),
                    ],
                    |v| v,
                )
            }
            "redirect" => {
                let (cmd, project) = (t(input, "cmd"), t(input, "project"));
                let source = given(input, "source").map(text);
                list(
                    [
                        s(shell_exec::redirect_source_project_path(
                            &cmd,
                            source.as_deref(),
                            &project,
                        )),
                        s(shell_exec::redirect_source_working_directory(
                            &cmd,
                            source.as_deref(),
                            &project,
                            PathApi::Posix,
                        )),
                    ],
                    |v| v,
                )
            }
            "parse-limit" => {
                let raw = field(input, "raw");
                let raw = match raw.get("$js") {
                    Some(_) if is_undefined(raw) => Value::Undefined,
                    Some(_) => Value::Number(to_number(raw)),
                    None => raw.clone(),
                };
                match parse_rate_limit_value(setting(&t(input, "field")), &raw) {
                    Ok(value) => {
                        object([("ok", Value::Bool(true)), ("value", Value::Number(value))])
                    }
                    Err(error) => object([("ok", Value::Bool(false)), ("error", s(error))]),
                }
            }
            "limiter" => on_spine({
                let input = input.clone();
                async move {
                    sb_rt::use_virtual_time();
                    limiter_case(input).await.map_err(Rc::new)
                }
            })
            .map_err(|e| failed((*e).clone()))?,
            "policy-steps" => on_spine({
                let input = input.clone();
                async move {
                    sb_rt::use_virtual_time();
                    Rc::new(policy_case(input).await)
                }
            })
            .as_ref()
            .clone(),
            "tree" => {
                self.tree = Some(Tree::build(input));
                Value::Null
            }
            _ => self.in_tree(op, input)?,
        })
    }

    fn in_tree(&mut self, op: &str, input: &Value) -> Result<Value, Outcome> {
        let tree = self.tree();
        let path_of = |key: &str| tree.expand(&t(input, key));
        Ok(match op {
            "validate" => {
                let (root, p) = (path_of("root"), path_of("p"));
                let options = field(input, "options");
                let options = ValidatePathOptions {
                    allow_missing_parents: flag_of(options, "allowMissingParents"),
                    write: flag_of(options, "write"),
                };
                let r = on_spine(
                    async move { Rc::new(guard::validate_path(&root, &p, options).await) },
                );
                let r = r.as_ref().clone().map_err(thrown)?;
                let mut o = Object::new();
                o.insert("valid", r.valid);
                o.insert("fullPath", s(tree.out(&r.full_path)));
                if let Some(error) = r.error {
                    o.insert("error", s(tree.out(&error)));
                }
                if let Some(from) = r.redirected_from {
                    o.insert("redirectedFrom", s(tree.out(&from)));
                }
                Value::Object(o)
            }
            "relative" => or_undefined(
                guard::project_relative_target(&path_of("root"), &path_of("p")),
                |r| s(tree.out(&r)),
            ),
            "normalize" => normalized(
                guard::normalize_tool_path_input(
                    &path_of("root"),
                    &path_of("p"),
                    PathApi::native(),
                ),
                |r| tree.out(&r),
            ),
            "lease" => {
                let root = path_of("root");
                let owner = guard::lease_owner_root_of(&root);
                let rel = guard::redirect_real_checkout_path(&root, &path_of("p"));
                list(
                    [
                        opt(owner, |o| s(tree.out(&o))),
                        opt(rel, |r| s(tree.out(&r))),
                        s(shown(&tree.out(&unplaced(
                            &path_of("p"),
                            canonical_vault_path(&path_of("p")),
                        )))),
                    ],
                    |v| v,
                )
            }
            "manifest-write" => {
                let (root, full) = (path_of("root"), path_of("full"));
                let after = given(input, "after").map(text);
                let before = given(input, "before").map(text);
                let refusal = on_spine(async move {
                    Rc::new(
                        framework::manifest_write_refusal(
                            &root,
                            &full,
                            after.as_deref(),
                            before.as_deref(),
                        )
                        .await,
                    )
                });
                opt(refusal.as_ref().clone().map_err(thrown)?, s)
            }
            "open" => {
                let path = format!("{}/{}", tree.root, t(input, "name"));
                let flags = match t(input, "flags").as_str() {
                    "r" => libc::O_RDONLY,
                    "w" => libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                    "x" => libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
                    "rw" => libc::O_RDWR,
                    "rt" => libc::O_RDONLY | libc::O_TRUNC,
                    _ => libc::O_WRONLY | libc::O_CREAT,
                };
                let target = path.clone();
                match on_spine(async move {
                    open_no_follow(target, flags, Some(0o600))
                        .await
                        .map_err(Rc::new)
                }) {
                    Ok(file) => {
                        drop(file);
                        object([("content", tree.content(&path))])
                    }
                    Err(e) => tree.failure(&e),
                }
            }
            "write" | "open-inside" => {
                let root = format!("{}/{}", tree.root, t(input, "root"));
                let path = format!("{}/{}", tree.root, t(input, "name"));
                let content = field(input, "text").clone();
                let exclusive = flag_of(input, "exclusive");
                let (target, writing) = (path.clone(), op == "write");
                let result = on_spine(async move {
                    if writing {
                        file_write::write_file_inside_root(
                            &root,
                            &target,
                            &text(&content),
                            exclusive,
                        )
                        .await
                    } else {
                        file_write::open_file_inside_root(root, target, exclusive)
                            .await
                            .map(drop)
                    }
                    .map_err(Rc::new)
                });
                match result {
                    Ok(()) => object([("content", tree.content(&path))]),
                    Err(e) => tree.failure(&e),
                }
            }
            other => panic!("unknown op {other}"),
        })
    }
}

fn normalized(result: guard::NormalizedPath, shown: impl Fn(String) -> String) -> Value {
    match result {
        Ok(path) => object([("ok", Value::Bool(true)), ("relativePath", s(shown(path)))]),
        Err(error) => object([("ok", Value::Bool(false)), ("error", s(error))]),
    }
}

fn tables() -> Result<Value, Outcome> {
    let patterns: Object = injection::directive_patterns()
        .into_iter()
        .map(|(name, rules)| {
            let rules = list(rules, |re| {
                list([String::from_utf16_lossy(&re.source()), re.flags()], |v| {
                    s(v)
                })
            });
            (name, rules)
        })
        .collect();
    Ok(object([
        ("patterns", Value::Object(patterns)),
        (
            "families",
            list(injection::CHAT_TEMPLATE_FAMILIES, |r| {
                object([
                    ("family", s(r.family)),
                    ("models", s(r.models)),
                    ("open", strings(r.open)),
                    ("close", strings(r.close)),
                    ("closeInTurn", strings(r.close_in_turn)),
                    ("lone", strings(r.lone)),
                ])
            }),
        ),
        (
            "exempt",
            list(injection::CHAT_TEMPLATE_EXEMPT, |r| {
                object([
                    ("family", s(r.family)),
                    ("models", s(r.models)),
                    ("why", s(r.why)),
                ])
            }),
        ),
    ]))
}

fn retrieval(input: &Value) -> Result<Value, Outcome> {
    let warns: Rc<RefCell<Vec<Value>>> = Rc::default();
    let seen = warns.clone();
    injection::set_retrieval_logger(Some(Box::new(move |source, reasons, length| {
        let meta = object([
            ("source", s(source)),
            ("reasons", strings(reasons)),
            ("length", Value::Number(length as f64)),
        ]);
        let message = s("[sanitizeRetrievalContent] prompt-injection carriers filtered");
        seen.borrow_mut().push(list([message, meta], |v| v));
    })));
    let clean = injection::sanitize_retrieval_content(filled(input), &t(input, "source"));
    injection::set_retrieval_logger(None);
    let warns = warns.borrow().clone();
    Ok(object([
        ("clean", hidden(clean.map_err(thrown)?)),
        ("warns", Value::Array(warns)),
    ]))
}

fn auth_case(input: &Value) -> Result<Value, Outcome> {
    let auth = AuthManager::new(
        &items(field(input, "telegram"))
            .iter()
            .map(|v| to_number(v) as i64)
            .collect::<Vec<_>>(),
        AuthOptions {
            allowed_discord_ids: texts(field(input, "users")).into_iter().collect(),
            allowed_discord_roles: texts(field(input, "roles")).into_iter().collect(),
        },
    );
    mark();
    let mut out = Vec::new();
    for call in items(field(input, "calls")) {
        let call = items(call);
        let (kind, id, user, roles) = (
            text(&call[0]),
            to_number(&call[1]) as i64,
            text(&call[2]),
            texts(&call[3]),
        );
        out.push(Value::Bool(match kind.as_str() {
            "telegram" => auth.is_telegram_user_allowed(id).map_err(failed)?,
            "discord" => auth
                .is_discord_user_allowed(&user, &roles)
                .map_err(failed)?,
            _ => auth.is_discord_id_allowed(&user),
        }));
    }
    Ok(object([
        ("out", Value::Array(out)),
        ("logged", Value::Array(logged_since_mark())),
    ]))
}

fn remember() -> Value {
    let mut store = user_paths::AuthorizedStore::new();
    for i in 0..300 {
        user_paths::remember_user_authorized_paths(
            &mut store,
            &format!("chat{i}"),
            &[format!("/a/{i}")],
        );
    }
    let many: Vec<String> = (0..70).map(|i| format!("/p/{}", i % 66)).collect();
    user_paths::remember_user_authorized_paths(&mut store, "chat60", &many);
    user_paths::remember_user_authorized_paths(&mut store, "chat61", &[]);
    let twice = ["/x".to_owned(), "/x".to_owned()];
    user_paths::remember_user_authorized_paths(&mut store, "new", &twice);
    list(store.iter(), |(key, paths)| {
        list([s(key), strings(paths)], |v| v)
    })
}

fn replay(path: &Path) {
    let mut replay = Replay::default();
    if !cfg!(windows) {
        assert_replay(path, |case| replay.run(case));
        return;
    }
    // The recordings are the POSIX ones: on Windows the separators and the current drive are
    // folded on both sides. Listed in sb-proc/RECORD-W10-WIN1.md.
    let mut cases = load_here(path).expect("the fixture");
    cases.retain(|case| !answered_by_the_system(case));
    let here = sb_replay::recorded_here(path).expect("this system's recording");
    for case in cases.iter_mut().filter(|case| here.contains(&case.name)) {
        case.expect = folded_outcome(&case.expect);
    }
    // What the Linux recording holds is turned into what Windows answers.
    for case in cases.iter_mut().filter(|case| !here.contains(&case.name)) {
        // Both are told by name, and a name is another case in the other recording.
        if path.ends_with("cases.json") {
            as_win32_climbs(case);
        } else if path.ends_with("heldout.json") {
            as_a_unc_root(case);
        }
        case.expect = folded_outcome(&case.expect);
    }
    // The report shows the first difference; every case that differs is named.
    let mut differ = Vec::new();
    let report = sb_replay::replay(&cases, |case| {
        NATIVE.set(here.contains(&case.name));
        let got = folded_outcome(&replay.run(case));
        // Judged as the report judges it.
        let alone = sb_replay::replay(std::slice::from_ref(case), |_| got.clone());
        if alone.failed > 0 {
            differ.push(case.name.clone());
        }
        got
    });
    assert!(
        report.failed == 0,
        "{}: {report}\ndiffer: {differ:?}",
        path.display()
    );
}

/// Windows takes `..` and `.` out of a path by its spelling, before any link is followed
/// (`GetFullPathNameW`, as Node asks for a path there), so the `canonicalVaultPath` of three
/// recorded paths is what the shortened path leads to.
fn as_win32_climbs(case: &mut Case) {
    let physical = match case.name.as_str() {
        "lease 10908" => "$W/proj/Packages/Submodules/Strada.Core",
        "lease 11440" => "$W/proj",
        "lease 11676" => "$W/proj/.env",
        _ => return,
    };
    let Outcome::Ok(Value::Array(answers)) = &mut case.expect else {
        return;
    };
    if let Some(vault) = answers.last_mut() {
        *vault = physical.into();
    }
}

/// `//out/config` names a share there, so it resolves to `\\\\out\\config\\`, which [`folded`] reads
/// as `/out/config/`: what Node 26 gives of the two recorded calls.
fn as_a_unc_root(case: &mut Case) {
    let Outcome::Ok(recorded) = &mut case.expect else {
        return;
    };
    match (case.name.as_str(), recorded) {
        ("lease 11752", Value::Array(answers)) => {
            if let Some(vault) = answers.last_mut() {
                *vault = "/out/config/".into();
            }
        }
        ("validate 11749", Value::Object(answer)) => {
            answer.insert("fullPath", "/out/config/");
        }
        _ => {}
    }
}

/// The recorded answers that depend on the system, left out on Windows: a path below a file is
/// `ENOTDIR`; `ftruncate` of a read-only descriptor is `EINVAL`; a `file:` URL with no drive names
/// a file; `\\` and `D:` are parts of names; an owner checkout of `/` holds every path; and a
/// directory opened for writing is `EISDIR`. Listed in sb-proc/RECORD-W10-WIN1.md.
fn answered_by_the_system(case: &Case) -> bool {
    let recorded = match &case.expect {
        Outcome::Ok(value) => sb_js::json::stringify(value).expect("json"),
        Outcome::Err { message, .. } => message.clone(),
    };
    let input = |key: &str| case.input.get(key).map(text).unwrap_or_default();
    recorded.contains("ENOTDIR")
        || recorded.contains("ftruncate")
        || (matches!(case.op.as_str(), "open" | "write" | "open-inside")
            && recorded.contains("EISDIR"))
        || input("root") == "$W/rootowner"
        // The repository has `scripts/`: without regard to case, `Scripts` names it.
        || (case.op == "lease" && ["Scripts", "Scripts/keys/../."].contains(&input("p").as_str()))
        || (case.op == "userpaths"
            && ["file:", ":/", "\\"]
                .iter()
                .any(|mark| input("message").to_lowercase().contains(mark)))
        || (matches!(
            case.op.as_str(),
            "validate" | "normalize" | "relative" | "lease"
        ) && input("p").contains('\\'))
}

fn folded_outcome(outcome: &Outcome) -> Outcome {
    match outcome {
        Outcome::Ok(value) => Outcome::Ok(folded(value)),
        Outcome::Err { name, message } => Outcome::error(name.clone(), message.replace('\\', "/")),
    }
}

/// `value` with each `\` in its strings read as `/` and the current drive taken off.
fn folded(value: &Value) -> Value {
    match value {
        Value::String(t) => {
            let cwd = std::env::current_dir().expect("a folder");
            let text = t.to_string_lossy();
            let mut out = text.replace("\\\\", "/").replace('\\', "/");
            for folder in [cwd, std::env::temp_dir()] {
                let drive: String = folder.to_string_lossy().chars().take(2).collect();
                out = out.replace(&format!("{drive}/"), "/");
            }
            if out == text { value.clone() } else { s(out) }
        }
        Value::Array(items) => Value::Array(items.iter().map(folded).collect()),
        Value::Object(fields) => {
            let mut out = Object::new();
            for (key, value) in fields.iter() {
                out.insert(key.clone(), folded(value));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

#[test]
fn recorded_cases_replay_equal() {
    // One logger for the process; what it is given is read back from its ring.
    let log = TempDir::new().expect("a temporary folder");
    sb_log::create_logger("debug", &log.join("sb-security.log")).expect("a logger");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-security/W2-SEC1");
    // The recorder stands at the repository's root, and a relative path is resolved from there.
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    std::env::set_current_dir(repository).expect("the repository");
    // Each file was recorded by a process of its own; a thread of its own gives it
    // the same fresh once-per-process state (which names were already warned about).
    let fresh = |path: &Path| {
        std::thread::scope(|scope| {
            if let Err(panic) = scope.spawn(|| replay(path)).join() {
                std::panic::resume_unwind(panic);
            }
        });
    };
    if let Some(one) = std::env::var_os("SB_SECURITY_FIXTURE") {
        fresh(Path::new(&one));
        return;
    }
    for name in ["cases.json", "heldout.json"] {
        fresh(&fixtures.join(name));
    }
}

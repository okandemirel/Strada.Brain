//! The Rust side of `rust/fixtures/sb-instance/world.ts`, step for step.

// Each test binary uses some of this.
#![allow(dead_code, clippy::unwrap_used, clippy::string_slice)]

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::process::{Child, Command};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use sb_instance::core::operator_credential::{
    CredentialError, OperatorCredential, OperatorCredentialRead, operator_credential_path,
    publish_operator_credential, read_operator_credential, withdraw_operator_credential,
};
use sb_instance::core::runtime_lock::{
    AcquireOptions, AcquireResult, LockPayload, Pause, RuntimeLockHolder, RuntimeLockPauses,
    acquire_runtime_lock, install_lock_path, legacy_runtime_lock_path, read_runtime_lock_holder,
};
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, Regex};
use sb_log::logger::{Logger, LoggerConfig};
use sb_log::node_process::host_name;
use sb_replay::{TempDir, object};
use sb_rt::start;

pub const DEAD: &str = "134217728";

pub fn block<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(main).unwrap()
}

/// A process that lives until it is dropped.
pub struct Sleeper(pub Child);

impl Sleeper {
    pub fn new() -> Self {
        // Windows has no `sleep`; `ping` waits as long.
        let mut command = Command::new(if cfg!(windows) { "ping" } else { "sleep" });
        if cfg!(windows) {
            command
                .args(["-n", "600", "127.0.0.1"])
                .stdout(std::process::Stdio::null());
        } else {
            command.arg("600");
        }
        Sleeper(command.spawn().unwrap())
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `text` without the JSON property `key` holding the string `value`, quotes escaped or not.
pub fn without_field(text: &str, key: &str, value: &str) -> String {
    let mut out = text.to_owned();
    for quote in ["\"", "\\\""] {
        let field = format!("{quote}{key}{quote}:{quote}{value}{quote}");
        out = out.replace(&format!(",{field}"), "");
        out = out.replace(&format!("{field},"), "");
    }
    out
}

/// What only Linux records of a lock's writer, taken out of an answer it recorded: for the
/// replay on a system that has neither.
pub fn without_linux_identity(value: &Value) -> Value {
    let mut written = json::stringify(value).unwrap();
    for (key, held) in [("pidNamespace", "$NS"), ("processBootStart", "$BOOT")] {
        written = without_field(&written, key, held);
    }
    json::parse(&written).unwrap()
}

/// A recorded answer as the original gives it on Windows: a lock records no start time there
/// (`runtime-lock.ts`), and a file is 0666 or 0444.
pub fn as_on_windows(value: &Value) -> Value {
    let written = json::stringify(value).unwrap();
    let written = written
        // As Node answers there: a path through a file is `ENOENT` to a read, and the promised
        // recursive `mkdir` names the file in the way, not the directory asked for.
        .replace(
            r#"{"kind":"unreadable","code":"ENOTDIR"}"#,
            r#"{"kind":"missing"}"#,
        )
        .replace(
            "ENOTDIR: not a directory, mkdir '$T/config/.strada/locks'",
            "ENOTDIR: not a directory, mkdir '$T/config/.strada'",
        )
        .replace(
            "ENOTDIR: not a directory, mkdir '$T/f/.strada/locks'",
            "ENOTDIR: not a directory, mkdir '$T/f'",
        )
        .replace(
            "ENOTDIR: not a directory, mkdir '$T/f/a/b/.strada/locks'",
            "ENOTDIR: not a directory, mkdir '$T/f'",
        )
        .replace(
            r#"{"kind":"unreadable","code":"ENAMETOOLONG"}"#,
            r#"{"kind":"missing"}"#,
        )
        .replace(
            "ENAMETOOLONG: name too long, mkdir",
            "ENOENT: no such file or directory, mkdir",
        )
        .replace(r#""code":"ENAMETOOLONG""#, r#""code":"ENOENT""#)
        // That `mkdir` stops at the long name itself; the last `n` of it is matched here.
        .replace("n/.strada/locks'", "n'")
        .replace("n/.strada'", "n'");
    of_windows(&json::parse(&written).unwrap())
}

/// A listed file is `[path, what it holds, mode]`. A lock the runtime wrote itself is the one
/// with `$ISO`.
fn of_windows(value: &Value) -> Value {
    match value {
        // Node on Windows writes a relative link's target with `\` (`preprocessSymlinkDestination`).
        Value::String(text) if text.to_string_lossy().starts_with("-> ..") => {
            text.to_string_lossy().replace('/', "\\").as_str().into()
        }
        Value::String(text) if text.to_string_lossy().contains(r#""startedAtIso":"$ISO""#) => {
            without_field(&text.to_string_lossy(), "processStartedAtMs", "$STARTED")
                .as_str()
                .into()
        }
        Value::Array(items) => {
            let mut items: Vec<Value> = items.iter().map(of_windows).collect();
            if let [path, held, mode] = items.as_slice()
                && path.as_str().is_some()
                && held.as_str().is_some()
                && let Some(mode) = mode.as_number()
            {
                let writable = mode as u32 & 0o200 != 0;
                items[2] = f64::from(if writable { 0o666 } else { 0o444 }).into();
            }
            Value::Array(items)
        }
        Value::Object(properties) => {
            // `checkLockWriter`: a holder with no recorded start cannot be identified.
            let own = |v: &Value| {
                v.get("startedAtIso")
                    .and_then(Value::as_str)
                    .is_some_and(|iso| iso.to_string_lossy() == "$ISO")
            };
            let unstarted = value.get("identified").and_then(Value::as_bool) == Some(true)
                && value
                    .get("holder")
                    .is_some_and(|h| own(h) || h.get("processStartedAtMs").is_none());
            // `rename` over a directory is refused with `EPERM` there.
            let renamed = value.get("error").and_then(Value::as_str).is_some_and(|e| {
                e.to_string_lossy()
                    .starts_with("EISDIR: illegal operation on a directory, rename")
            });
            let mut out = Object::new();
            for (key, item) in properties.iter() {
                if renamed {
                    let item = item.as_str().map(|text| {
                        text.to_string_lossy().replace(
                            "EISDIR: illegal operation on a directory",
                            "EPERM: operation not permitted",
                        )
                    });
                    let item = item.map(|text| text.replace("EISDIR", "EPERM"));
                    out.insert(key.clone(), item.unwrap_or_default().as_str());
                    continue;
                }
                if own(value) && key.to_string_lossy() == "processStartedAtMs" {
                    continue;
                }
                if unstarted && key.to_string_lossy() == "identified" {
                    out.insert("identified", false);
                    out.insert("unidentifiedBecause", "no-start-recorded");
                } else {
                    out.insert(key.clone(), of_windows(item));
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// What Windows gives, with the paths under the world's folder written as recorded.
pub fn with_recorded_separators(value: &Value) -> Value {
    match value {
        // A text with no `\` is left as it is, a lone surrogate with it.
        Value::String(text) if text.to_string_lossy().contains('\\') => {
            let text = text.to_string_lossy();
            let mut out = String::new();
            let mut inside = false;
            let mut chars = text.char_indices().peekable();
            while let Some((at, c)) = chars.next() {
                let rest = &text[at..];
                inside = (inside && !matches!(c, '"' | '\'' | ' '))
                    || rest.starts_with("$T")
                    || rest.starts_with("$REL");
                if inside && c == '\\' {
                    // Doubled where the path is in a JSON text.
                    chars.next_if(|(_, next)| *next == '\\');
                    out.push('/');
                } else {
                    out.push(c);
                }
            }
            out.as_str().into()
        }
        Value::Array(items) => Value::Array(items.iter().map(with_recorded_separators).collect()),
        Value::Object(properties) => Value::Object(
            properties
                .iter()
                .map(|(key, item)| (key.clone(), with_recorded_separators(item)))
                .collect(),
        ),
        other => other.clone(),
    }
}

thread_local! {
    /// The case being played was recorded on this system.
    pub static NATIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether an input holds a lock of this host that names no pid namespace. On Linux that is
/// another container's lock, elsewhere this system's own, so the answer is Linux's alone.
pub fn names_no_namespace(input: &Value) -> bool {
    match input {
        Value::String(held) => {
            let held = held.to_string_lossy();
            held.contains(r#""host":"$HOST""#) && !held.contains(r#""pidNamespace":""#)
        }
        Value::Array(items) => items.iter().any(names_no_namespace),
        Value::Object(properties) => properties.iter().any(|(_, item)| names_no_namespace(item)),
        _ => false,
    }
}

pub fn text(value: &Value) -> String {
    value
        .as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

pub fn js(value: &JsString) -> Value {
    Value::String(value.clone())
}

pub fn payload_value(p: &LockPayload) -> Value {
    let mut out = Object::new();
    out.insert("pid", sb_replay::number(p.pid));
    out.insert("startedAtIso", p.started_at_iso.clone());
    out.insert("channel", p.channel.clone());
    let optional = [("host", &p.host), ("pidNamespace", &p.pid_namespace)];
    for (key, value) in optional {
        if let Some(value) = value {
            out.insert(key, value.clone());
        }
    }
    if let Some(at) = p.process_started_at_ms {
        out.insert("processStartedAtMs", at);
    }
    for (key, value) in [
        ("processBootStart", &p.process_boot_start),
        ("token", &p.token),
    ] {
        if let Some(value) = value {
            out.insert(key, value.clone());
        }
    }
    Value::Object(out)
}

pub fn holder_value(h: &RuntimeLockHolder) -> Value {
    let mut out = Object::new();
    out.insert("holder", payload_value(&h.holder));
    out.insert("local", h.local);
    out.insert("identified", h.identified);
    if let Some(why) = h.unidentified_because {
        out.insert("unidentifiedBecause", why.as_str());
    }
    out.insert("lockFile", h.lock_file.as_str());
    Value::Object(out)
}

struct World {
    // Kept so the folder goes when the world does.
    _dir: TempDir,
    root: String,
    /// The root spelled from the working directory, whatever that is.
    from_here: String,
    install: RefCell<String>,
    config: RefCell<String>,
    live: Sleeper,
    namespace: OnceCell<String>,
    logger: &'static Logger,
    seen_logs: RefCell<usize>,
    results: RefCell<Vec<AcquireResult>>,
    written: RefCell<HashMap<String, String>>,
    seen: RefCell<Vec<Value>>,
}

impl World {
    fn install(&self) -> String {
        self.install.borrow().clone()
    }

    fn config(&self) -> String {
        self.config.borrow().clone()
    }

    fn at(&self, name: &str) -> String {
        let primary = || install_lock_path(&self.config(), &self.install(), "runtime");
        match name {
            "primary" => primary(),
            "legacy" => legacy_runtime_lock_path(&self.install()),
            "recovery" => format!("{}.recovery", primary()),
            "legacyRecovery" => format!("{}.recovery", legacy_runtime_lock_path(&self.install())),
            "credential" => operator_credential_path(&self.config(), &self.install()),
            other => format!("{}/{other}", self.root),
        }
    }

    fn live_pid(&self) -> String {
        self.live.0.id().to_string()
    }

    fn fill(&self, template: &str) -> String {
        // Where a lock records no pid namespace, neither does a template of one: for the Linux
        // answers. A recording of this system was made with the field in place, naming "none".
        let template = match self.namespace.get() {
            None if !NATIVE.get() => without_field(template, "pidNamespace", "$NS"),
            _ => template.to_owned(),
        };
        template
            .replace("$PID", &std::process::id().to_string())
            .replace("$LIVE", &self.live_pid())
            .replace("$DEAD", DEAD)
            .replace("$HOST", &host_name())
            .replace("$NS", self.namespace.get().map_or("none", String::as_str))
            .replace("$REL", &self.from_here)
            .replace("$T", &self.root)
    }

    fn mask(&self, text: &str) -> String {
        let replace = |text: String, source: &str, with: &str| {
            Regex::new(source, "g")
                .unwrap()
                .replace(&text, with)
                .unwrap()
        };
        let mut out = replace(
            text.to_owned(),
            r#""token":"[0-9a-f]{16}""#,
            r#""token":"$$TOKEN""#,
        );
        out = replace(
            out,
            r#""startedAtIso":"(?!2026-01-01)\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z""#,
            r#""startedAtIso":"$$ISO""#,
        );
        out = replace(
            out,
            r#""processStartedAtMs":\d+(\.\d+)?"#,
            r#""processStartedAtMs":"$$STARTED""#,
        );
        out = replace(
            out,
            r#""processBootStart":"[0-9a-f-]{36}:\d+""#,
            r#""processBootStart":"$$BOOT""#,
        );
        if let Some(namespace) = self.namespace.get() {
            out = out.replace(namespace, "$NS");
        }
        out = out.replace(&self.from_here, "$REL");
        out = out.replace(&self.root, "$T");
        // Whole words only: a pid can have the digits of a year.
        let pid = std::process::id().to_string();
        let host: String = host_name()
            .chars()
            .flat_map(|c| {
                let escape = (!c.is_alphanumeric() && c != '-' && c != '_').then_some('\\');
                escape.into_iter().chain([c])
            })
            .collect();
        for (text, with) in [
            (pid, "$$PID"),
            (self.live_pid(), "$$LIVE"),
            (host, "$$HOST"),
        ] {
            out = replace(out, &format!(r"(?<![\w-]){text}(?![\w-])"), with);
        }
        out = replace(out, r"[0-9a-f]{16}(?=\.(runtime|operator|update))", "$$KEY");
        replace(out, r"\$PID\.[0-9a-f]{8}\.tmp", "$$PID.$$HEX.tmp")
    }

    /// `show` of the recorder: the machine's own numbers and texts replaced.
    fn show(&self, value: &Value) -> Value {
        let number = value.as_number();
        if number == Some(f64::from(std::process::id())) {
            return "$PID".into();
        }
        if number == Some(f64::from(self.live.0.id())) {
            return "$LIVE".into();
        }
        match value {
            Value::String(s) => match s.to_utf8() {
                Some(s) => self.mask(&s).as_str().into(),
                None => value.clone(),
            },
            Value::Array(items) => Value::Array(items.iter().map(|v| self.show(v)).collect()),
            Value::Object(properties) => {
                let mut out = Object::new();
                for (key, item) in properties.iter() {
                    let key = key.to_string_lossy();
                    let is = |source: &str| {
                        item.as_str().is_some_and(|s| {
                            Regex::new(source, "")
                                .unwrap()
                                .test(&s.to_string_lossy())
                                .unwrap()
                        })
                    };
                    let shown = match key.as_str() {
                        "token" if is("^[0-9a-f]{16}$") => "$TOKEN".into(),
                        "startedAtIso" if is(r"^(?!2026-01-01)\d{4}-\d\d-\d\dT[\d:.]+Z$") => {
                            "$ISO".into()
                        }
                        "processStartedAtMs" if item.as_number().is_some() => "$STARTED".into(),
                        "processBootStart" if is(r"^[0-9a-f-]{36}:\d+$") => "$BOOT".into(),
                        _ => self.show(item),
                    };
                    out.insert(key.as_str(), shown);
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }

    fn note(&self, items: Vec<Value>) {
        self.seen.borrow_mut().push(Value::Array(items));
    }

    fn drain_logs(&self) {
        let ring = self.logger.ring_buffer();
        let from = self.seen_logs.replace(ring.len());
        for entry in ring.iter().skip(from) {
            let meta = entry.meta.clone().map_or(Value::Undefined, Value::Object);
            let line = Value::Array(vec![
                entry.level.name().into(),
                Value::String(entry.message.clone()),
                meta,
            ]);
            let shown = self.show(&line);
            self.seen.borrow_mut().push(shown);
        }
    }

    fn listing(&self) -> Vec<Value> {
        let mut out = Vec::new();
        self.walk(&self.root, &mut out);
        out
    }

    fn walk(&self, dir: &str, out: &mut Vec<Value>) {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        // Two claims in the making differ by chance alone in their names: by what they hold,
        // then.
        let key = |name: &str| self.mask(&format!("{dir}/{name}"));
        let held = |name: &str| self.mask(&fs::read_to_string(format!("{dir}/{name}")).unwrap());
        for at in 1..names.len() {
            for i in (1..=at).rev() {
                let (before, after) = (&names[i - 1], &names[i]);
                if key(before) == key(after) && held(after) < held(before) {
                    names.swap(i - 1, i);
                }
            }
        }
        for name in names {
            let path = format!("{dir}/{name}");
            let stat = fs::symlink_metadata(&path).unwrap();
            if stat.is_dir() {
                out.push(Value::Array(vec![
                    format!("{}/", self.mask(&path)).as_str().into(),
                ]));
                self.walk(&path, out);
            } else if stat.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                let target = format!("-> {}", self.mask(target.to_str().unwrap()));
                out.push(Value::Array(vec![
                    self.mask(&path).as_str().into(),
                    target.as_str().into(),
                ]));
            } else {
                let held = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
                out.push(Value::Array(vec![
                    self.mask(&path).as_str().into(),
                    self.mask(&held).as_str().into(),
                    f64::from(sb_log::node_fs::mode_of(&stat) & 0o777).into(),
                ]));
            }
        }
    }

    fn view(&self, result: &AcquireResult) -> Value {
        match result {
            AcquireResult::Acquired(_) => object([("acquired", true.into())]),
            AcquireResult::Refused {
                holder,
                local,
                recovery_file,
            } => self.show(&object([
                ("acquired", false.into()),
                ("holder", payload_value(holder)),
                ("local", (*local).into()),
                (
                    "recoveryFile",
                    recovery_file.as_deref().map_or(Value::Null, Value::from),
                ),
            ])),
        }
    }
}

fn hook(world: &Rc<World>, steps: Option<&Value>, name: &'static str) -> Option<Pause> {
    let steps = steps?.as_array()?.to_vec();
    let world = world.clone();
    Some(Rc::new(move || {
        let (world, steps) = (world.clone(), steps.clone());
        start(async move {
            world.note(vec!["pause".into(), name.into()]);
            for step in steps {
                run_step(world.clone(), step).await;
            }
        })
    }))
}

async fn acquire(world: Rc<World>, channel: String, inner: Value) {
    let options = AcquireOptions {
        install_root: world.install(),
        config_root: world.config(),
        channel_type: channel.clone(),
        logger: Some(world.logger),
        pauses: Some(RuntimeLockPauses {
            after_judging: hook(&world, inner.get("afterJudging"), "afterJudging"),
            before_publish: hook(&world, inner.get("beforePublish"), "beforePublish"),
        }),
    };
    let shown = match start(async move { acquire_runtime_lock(options).await }).await {
        Ok(result) => {
            let view = world.view(&result);
            world.results.borrow_mut().push(result);
            view
        }
        Err(error) => object([
            ("error", world.mask(&error.to_string()).as_str().into()),
            ("code", error.code().map_or(Value::Null, Value::from)),
        ]),
    };
    world.note(vec!["acquire".into(), channel.as_str().into(), shown]);
    world.drain_logs();
}

fn credential_value(read: &OperatorCredentialRead) -> Value {
    match read {
        OperatorCredentialRead::Ok(c) => object([
            ("kind", "ok".into()),
            (
                "credential",
                object([
                    ("baseUrl", js(&c.base_url)),
                    ("pid", c.pid.into()),
                    ("token", js(&c.token)),
                ]),
            ),
        ]),
        OperatorCredentialRead::Missing => object([("kind", "missing".into())]),
        OperatorCredentialRead::Unreadable { code } => object([
            ("kind", "unreadable".into()),
            ("code", code.as_str().into()),
        ]),
        OperatorCredentialRead::Invalid => object([("kind", "invalid".into())]),
    }
}

/// One step; boxed, because a step can hold steps.
fn run_step(world: Rc<World>, step: Value) -> std::pin::Pin<Box<dyn Future<Output = ()>>> {
    Box::pin(async move {
        let step = step.as_array().unwrap();
        let op = text(&step[0]);
        let arg = |i: usize| step.get(i + 1).cloned().unwrap_or(Value::Undefined);
        match op.as_str() {
            "write" => {
                let path = world.at(&text(&arg(0)));
                fs::create_dir_all(sb_js::path::dirname(&path)).unwrap();
                fs::write(&path, world.fill(&text(&arg(1)))).unwrap();
                sb_log::node_fs::set_mode(&path, 0o644).unwrap();
                let age = arg(2).as_number().unwrap_or(0.0);
                let away = Duration::from_secs_f64(age.abs());
                let now = SystemTime::now();
                let when = if age < 0.0 { now + away } else { now - away };
                let file = fs::File::options().write(true).open(&path).unwrap();
                file.set_times(fs::FileTimes::new().set_accessed(when).set_modified(when))
                    .unwrap();
            }
            "bytes" => {
                let path = world.at(&text(&arg(0)));
                fs::create_dir_all(sb_js::path::dirname(&path)).unwrap();
                let bytes: Vec<u8> = world
                    .fill(&text(&arg(1)))
                    .chars()
                    .map(|c| u8::try_from(u32::from(c)).unwrap())
                    .collect();
                fs::write(&path, bytes).unwrap();
            }
            "deep" => {
                let depth = arg(2).as_number().unwrap() as usize;
                let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
                let body = text(&arg(1)).replace("$DEEP", &nested);
                let step = vec!["write".into(), arg(0), body.as_str().into()];
                run_step(world.clone(), Value::Array(step)).await;
            }
            "symlink" => {
                let path = world.at(&text(&arg(0)));
                fs::create_dir_all(sb_js::path::dirname(&path)).unwrap();
                sb_log::node_fs::symlink(&world.fill(&text(&arg(1))), &path).unwrap();
            }
            "roots" => {
                world.install.replace(world.fill(&text(&arg(0))));
                world.config.replace(world.fill(&text(&arg(1))));
            }
            "mkdir" => fs::create_dir_all(world.at(&text(&arg(0)))).unwrap(),
            "acquire" => start(acquire(world.clone(), text(&arg(0)), arg(1))).await,
            "release" => {
                let at = arg(0).as_number().unwrap() as usize;
                let held = world.results.borrow().get(at).cloned();
                if let Some(AcquireResult::Acquired(release)) = held {
                    release.release().await.unwrap();
                }
                world.note(vec!["released".into(), arg(0)]);
            }
            "holder" => {
                let (install, config) = (world.install(), world.config());
                let held = start(read_runtime_lock_holder(install, config)).await;
                let shown = held.map_or(Value::Null, |h| world.show(&holder_value(&h)));
                world.note(vec!["holder".into(), shown]);
            }
            "publish" => {
                let credential = OperatorCredential {
                    base_url: arg(0).as_str().unwrap().clone(),
                    pid: arg(1).as_number().unwrap(),
                    token: arg(2).as_str().unwrap().clone(),
                };
                let path = world.at("credential");
                let published =
                    start(async move { publish_operator_credential(&path, &credential).await })
                        .await;
                let shown = match published {
                    Ok(bytes) => {
                        let shown = bytes.as_str().into();
                        world.written.borrow_mut().insert(text(&arg(2)), bytes);
                        shown
                    }
                    Err(error) => {
                        let CredentialError::Fs(failed) = &error else {
                            panic!("{error}");
                        };
                        let message = Regex::new(r"\.(?:\d+|\$PID)\.\d+\.[0-9a-f]{8}\.tmp", "g")
                            .unwrap()
                            .replace(&world.mask(&error.to_string()), ".$$PID.$$N.$$HEX.tmp")
                            .unwrap();
                        object([
                            ("error", message.as_str().into()),
                            ("code", failed.code.as_str().into()),
                        ])
                    }
                };
                world.note(vec!["published".into(), shown]);
            }
            "read" => {
                let name = arg(0).as_str().map(JsString::to_string_lossy);
                let path = world.at(name.as_deref().unwrap_or("credential"));
                let read = start(async move { read_operator_credential(&path).await }).await;
                let shown = world.show(&credential_value(&read));
                world.note(vec!["read".into(), shown]);
            }
            "withdraw" => {
                let bytes = world.written.borrow().get(&text(&arg(0))).cloned();
                let bytes = bytes.unwrap_or_else(|| "absent".to_owned());
                let gone = withdraw_operator_credential(&world.at("credential"), &bytes).await;
                world.note(vec!["withdrew".into(), gone.unwrap().into()]);
            }
            "list" => {
                let listing = Value::Array(world.listing());
                world.note(vec!["list".into(), listing]);
            }
            other => panic!("unknown step {other}"),
        }
    })
}

/// The pid namespace as a lock of this process records it.
async fn learn_identity(world: &World) -> Option<String> {
    let root = format!("{}/id", world.root);
    let options = AcquireOptions {
        install_root: root.clone(),
        config_root: root.clone(),
        channel_type: "id".to_owned(),
        ..AcquireOptions::default()
    };
    let AcquireResult::Acquired(release) =
        start(async move { acquire_runtime_lock(options).await })
            .await
            .unwrap()
    else {
        panic!("no identity");
    };
    let written = fs::read_to_string(install_lock_path(&root, &root, "runtime")).unwrap();
    release.release().await.unwrap();
    fs::remove_dir_all(&root).unwrap();
    let parsed = json::parse(&written).unwrap();
    parsed.get("pidNamespace").map(text)
}

/// Runs a scenario's steps in a new world and gives what was seen.
pub fn scenario(steps: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for folder in ["install", "config"] {
        fs::create_dir(format!("{root}/{folder}")).unwrap();
    }
    let log = TempDir::new().unwrap();
    let mut config = LoggerConfig::new("debug", log.join("log").into());
    config.console = Box::new(std::io::sink());
    let here = std::env::current_dir().unwrap();
    let up = vec![".."; here.components().count() - 1].join("/");
    let world = Rc::new(World {
        _dir: dir,
        from_here: format!("{up}{root}"),
        install: RefCell::new(format!("{root}/install")),
        config: RefCell::new(format!("{root}/config")),
        root,
        live: Sleeper::new(),
        namespace: OnceCell::new(),
        logger: Box::leak(Box::new(Logger::new(config).unwrap())),
        seen_logs: RefCell::new(0),
        results: RefCell::default(),
        written: RefCell::default(),
        seen: RefCell::default(),
    });
    let steps = steps.as_array().unwrap().to_vec();
    block(async move {
        if let Some(namespace) = learn_identity(&world).await {
            world.namespace.set(namespace).unwrap();
        }
        for step in steps {
            run_step(world.clone(), step).await;
        }
        let results = world.results.borrow().clone();
        for result in results {
            if let AcquireResult::Acquired(release) = result {
                release.release().await.unwrap();
            }
        }
        Value::Array(world.seen.take())
    })
}

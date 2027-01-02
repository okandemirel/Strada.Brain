//! What the replayed scenarios and the ported tests share: one event log, the process's logger
//! read back into it, waits a test releases by name, and stand-ins for a terminal, the process,
//! a feedback port and the Bot API.
#![allow(clippy::unwrap_used, clippy::string_slice, dead_code)]

pub mod telegram;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::rc::Rc;
use std::sync::OnceLock;
use std::task::Poll;

use sb_channels::channels::cli::repl::{ProcessSignals, Readline, ReadlineEvents, Terminal};
use sb_channels::channels::telegram::client::{ApiError, BotApi, read_answer, request_body};
use sb_contracts::AppError;
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_js::json::{self, Object, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_rt::{AbortSignal, Task, abortable, set_immediate, sleep};

// ─── values ──────────────────────────────────────────────────────────────────

pub fn text(value: &str) -> Value {
    Value::from(value)
}

pub fn obj<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(members.into_iter().collect::<Object>())
}

pub fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

/// `JSON.stringify(value)`.
pub fn js(value: &Value) -> String {
    json::stringify(value).unwrap()
}

/// `JSON.stringify(string)`.
pub fn quoted(value: &str) -> String {
    js(&text(value))
}

pub fn quoted_js(value: &sb_js::JsString) -> String {
    js(&Value::String(value.clone()))
}

pub fn str_of(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

pub fn num_of(value: &Value, key: &str) -> Option<f64> {
    value.get(key).map(sb_replay::to_number)
}

pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or(&[])
}

pub fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let mut n = 0_u32;
        for i in 0..3 {
            n = (n << 8) | u32::from(chunk.get(i).copied().unwrap_or(0));
        }
        for i in 0..4 {
            if i <= chunk.len() {
                let at = (n >> (18 - 6 * i)) & 63;
                out.push(char::from(ALPHABET[at as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn unbase64(data: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0_u32, 0);
    for c in data.bytes().filter(|c| *c != b'=') {
        let six = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        bits = (bits << 6) | u32::from(six);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}

// ─── the event log and the logger ────────────────────────────────────────────

const MARK: &str = "~mark~";

thread_local! {
    static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The process's logger, once per test binary.
pub fn init_logger() {
    static DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("sb-channels-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        create_logger("debug", &dir.join("test.log").to_string_lossy()).unwrap();
        dir
    });
}

fn mark() {
    let _ = sb_log::get_logger().unwrap().info(MARK, None);
}

/// The lines logged since the last mark, as events.
fn take_log_lines() {
    let ring = get_log_ring_buffer();
    let from = ring
        .iter()
        .rposition(|e| e.message.to_string_lossy() == MARK)
        .map_or(0, |i| i + 1);
    let lines: Vec<String> = ring[from..]
        .iter()
        .map(|e| {
            let meta = e
                .meta
                .as_ref()
                .map(|m| format!(" {}", js(&Value::Object(m.clone()))))
                .unwrap_or_default();
            format!(
                "log {} {}{meta}",
                e.level.name(),
                e.message.to_string_lossy()
            )
        })
        .collect();
    if !lines.is_empty() {
        mark();
        EVENTS.with_borrow_mut(|events| events.extend(lines));
    }
}

/// Starts a scenario's log.
pub fn reset_events() {
    init_logger();
    mark();
    EVENTS.with_borrow_mut(Vec::clear);
}

/// `log(line)`, after whatever the logger took before it.
pub fn log(line: impl Into<String>) {
    take_log_lines();
    EVENTS.with_borrow_mut(|events| events.push(line.into()));
}

/// Writes `<dir>` for a temporary folder in the lines so far.
pub fn mask(dir: &str) {
    take_log_lines();
    EVENTS.with_borrow_mut(|events| {
        events.iter_mut().for_each(|line| *line = masked(line, dir));
    });
}

/// `line` with `dir` as `<dir>`. On Windows the folder is written with `\`, doubled inside
/// JSON, and the cases, recorded on Unix, have `/` below it.
fn masked(line: &str, dir: &str) -> String {
    if !cfg!(windows) {
        return line.replace(dir, "<dir>");
    }
    line.replace(&dir.replace('\\', r"\\"), "<dir>")
        .replace(dir, "<dir>")
        .replace(r"<dir>\\nested\\", "<dir>/nested/")
        .replace(r"<dir>\nested\", "<dir>/nested/")
}

pub fn events() -> Vec<String> {
    take_log_lines();
    EVENTS.with_borrow(Clone::clone)
}

// ─── waits ───────────────────────────────────────────────────────────────────

/// Waits a scenario releases by name.
#[derive(Clone, Default)]
pub struct Gates(Rc<RefCell<HashMap<String, Gate>>>);

type Gate = Task<Result<(), String>>;

impl Gates {
    pub fn wait(&self, name: &str) -> Task<Result<(), String>> {
        let task = Task::pending();
        self.0.borrow_mut().insert(name.to_owned(), task.clone());
        task
    }

    pub fn release(&self, name: &str, fail: Option<String>) {
        let task = self.0.borrow_mut().remove(name);
        if let Some(task) = task {
            task.settle(fail.map_or(Ok(()), Err));
        }
    }
}

// ─── feedback ────────────────────────────────────────────────────────────────

pub struct Feedback {
    pub react: bool,
    /// Writes a reference without its time, which the terminal's references carry.
    pub mask_time: bool,
}

impl ResponseFeedbackPort for Feedback {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        let mut reference = message_ref.to_owned();
        if self.mask_time {
            let parts: Vec<&str> = reference
                .split('-')
                .map(|p| {
                    if sb_js::len16(p) == 13 && p.bytes().all(|b| b.is_ascii_digit()) {
                        "T"
                    } else {
                        p
                    }
                })
                .collect();
            reference = parts.join("-");
        }
        log(format!(
            "record {chat_id} {reference} {}",
            attribution.run_id.unwrap_or_else(|| "undefined".to_owned())
        ));
    }

    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        user_id: Option<&str>,
        source: ReactionSource,
    ) -> bool {
        let mut fields = Object::new();
        fields.insert("chatId", text(&target.chat_id));
        if let Some(message_ref) = &target.message_ref {
            fields.insert("messageRef", text(&message_ref.to_string_lossy()));
        }
        log(format!(
            "react {} {} {} {}",
            r#type.as_str(),
            js(&Value::Object(fields)),
            user_id.unwrap_or("undefined"),
            source.as_str()
        ));
        self.react
    }
}

// ─── the terminal and the process ────────────────────────────────────────────

#[derive(Default)]
pub struct FakeTerminal {
    pub events: RefCell<Option<Rc<ReadlineEvents>>>,
}

struct FakeReadline;

impl Readline for FakeReadline {
    fn close(&self) {
        log("rl close");
    }
    fn prompt(&self) {
        log("rl prompt");
    }
    fn set_prompt(&self, prompt: &str) {
        log(format!("rl setPrompt {}", quoted(prompt)));
    }
}

impl FakeTerminal {
    pub fn line(&self, line: String) {
        let events = self.events.borrow().clone();
        if let Some(events) = events {
            (events.line)(line);
        }
    }

    pub fn closed(&self) {
        let events = self.events.borrow().clone();
        if let Some(events) = events {
            (events.close)();
        }
    }
}

impl Terminal for FakeTerminal {
    fn log(&self, line: &str) {
        log(format!("out {}", quoted(line)));
    }
    fn error(&self, line: &str) {
        log(format!("errout {}", quoted(line)));
    }
    fn write(&self, line: &str) {
        log(format!("write {}", quoted(line)));
    }
    fn create_interface(&self, events: ReadlineEvents) -> Rc<dyn Readline> {
        self.events.replace(Some(Rc::new(events)));
        Rc::new(FakeReadline)
    }
}

pub struct FakeProcess {
    pub listener: bool,
}

impl ProcessSignals for FakeProcess {
    fn sigint_listener_count(&self) -> usize {
        usize::from(self.listener)
    }
    fn emit_sigint(&self) {
        log("SIGINT listener");
    }
    fn kill_self_with_sigint(&self) {
        log("kill SIGINT");
    }
}

// ─── the Bot API ─────────────────────────────────────────────────────────────

/// Telegram as the recording's `fetch` played it.
pub struct FakeApi {
    scripts: RefCell<HashMap<String, VecDeque<Value>>>,
    updates: RefCell<Vec<Value>>,
    wake: RefCell<Task<()>>,
    next_message: Cell<f64>,
    next_update: Cell<f64>,
    paths: Value,
}

impl FakeApi {
    pub fn new(responses: Option<&Value>, paths: Value) -> Rc<Self> {
        let scripts = responses
            .and_then(Value::as_object)
            .map(|o| {
                o.iter()
                    .map(|(method, list)| {
                        let list = list.as_array().unwrap_or(&[]).iter().cloned().collect();
                        (method.to_string_lossy(), list)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Rc::new(Self {
            scripts: RefCell::new(scripts),
            updates: RefCell::default(),
            wake: RefCell::new(Task::pending()),
            next_message: Cell::new(100.0),
            next_update: Cell::new(1.0),
            paths,
        })
    }

    pub fn push<'a>(&self, updates: impl IntoIterator<Item = &'a Value>) {
        for update in updates {
            let mut with_id = Object::new();
            let id = self.next_update.replace(self.next_update.get() + 1.0);
            with_id.insert("update_id", Value::Number(id));
            for (k, v) in update.as_object().into_iter().flat_map(Object::iter) {
                with_id.insert(k.clone(), v.clone());
            }
            self.updates.borrow_mut().push(Value::Object(with_id));
        }
        let waiting = self.wake.replace(Task::pending());
        waiting.settle(());
    }

    async fn answer(
        &self,
        method: &str,
        payload: &Object,
        signal: Option<AbortSignal>,
    ) -> Result<Value, ApiError> {
        let network = || ApiError::Network {
            method: method.to_owned(),
        };
        let scripted = self
            .scripts
            .borrow_mut()
            .get_mut(method)
            .and_then(VecDeque::pop_front);
        match &scripted {
            Some(Value::Null) | None => {}
            Some(Value::String(word)) if word.to_string_lossy() == "netfail" => {
                return Err(network());
            }
            Some(Value::String(word)) if word.to_string_lossy() == "hang" => {
                return Task::<Result<Value, ApiError>>::pending().await;
            }
            Some(answer) => {
                return read_answer(method, "http://fake", js(answer).as_bytes());
            }
        }
        let get = |key: &str| payload.get(key).cloned().unwrap_or(Value::Undefined);
        Ok(match method {
            "getMe" => obj([
                ("id", Value::Number(1.0)),
                ("is_bot", Value::Bool(true)),
                ("first_name", text("Strada")),
                ("username", text("strada_test_bot")),
            ]),
            "getUpdates" => {
                let offset = sb_replay::to_number(&get("offset"));
                let limit = payload.get("limit").map(sb_replay::to_number);
                loop {
                    let ready: Vec<Value> = self
                        .updates
                        .borrow()
                        .iter()
                        .filter(|u| num_of(u, "update_id").unwrap() >= offset)
                        .take(limit.map_or(100, |l| l as usize))
                        .cloned()
                        .collect();
                    if !ready.is_empty() || limit == Some(1.0) {
                        break Value::Array(ready);
                    }
                    let wake = self.wake.borrow().clone();
                    match &signal {
                        Some(signal) => abortable(async move { wake.await }, signal)
                            .await
                            .map_err(|_| network())?,
                        None => wake.await,
                    }
                }
            }
            "sendMessage" => {
                let id = self.next_message.replace(self.next_message.get() + 1.0);
                obj([
                    ("message_id", Value::Number(id)),
                    ("chat", obj([("id", get("chat_id"))])),
                ])
            }
            "getFile" => {
                let id = get("file_id");
                let path = id
                    .as_str()
                    .and_then(|id| self.paths.get(&id.to_string_lossy()))
                    .cloned();
                let mut file = Object::new();
                file.insert("file_id", id);
                if let Some(path) = path {
                    file.insert("file_path", path);
                }
                Value::Object(file)
            }
            _ => Value::Bool(true),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl BotApi for FakeApi {
    async fn call(
        &self,
        method: &str,
        payload: Object,
        signal: Option<AbortSignal>,
    ) -> Result<Value, ApiError> {
        log(format!("api {method} {}", request_body(payload.clone())?));
        // An answer from the network is never ready before the next turn of the loop.
        set_immediate().await;
        // The client's own deadline of 500 seconds, which `HttpBotApi` keeps.
        let mut answered = pin!(self.answer(method, &payload, signal));
        let mut late = pin!(sleep(500_000.0));
        poll_fn(|cx| {
            if let Poll::Ready(answer) = answered.as_mut().poll(cx) {
                return Poll::Ready(answer);
            }
            late.as_mut().poll(cx).map(|()| {
                Err(ApiError::Timeout {
                    method: method.to_owned(),
                })
            })
        })
        .await
    }
}

/// An `AppError` with this message.
pub fn error(message: impl Into<String>) -> AppError {
    AppError::new(message.into())
}

// ─── for the ported tests ────────────────────────────────────────────────────

/// Held by every test of a binary that reads the logger's lines, which are the process's.
pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Runs a test's body on a runtime of its own with a clock that moves only when it waits.
pub fn run_virtual<T: Clone + 'static>(body: impl Future<Output = T> + 'static) -> T {
    init_logger();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        body.await
    })
    .unwrap()
}

/// Turns of the loop enough for everything that is ready.
pub async fn drain() {
    for _ in 0..50 {
        set_immediate().await;
    }
}

/// `vi.advanceTimersByTimeAsync(ms)`.
pub async fn advance(ms: f64) {
    drain().await;
    // A timer's delay is a 32-bit number.
    let mut left = ms;
    while left >= 1.0 {
        let step = left.min(f64::from(i32::MAX));
        sleep(step).await;
        left -= step;
    }
    drain().await;
}

/// The events that begin so.
pub fn events_starting(prefix: &str) -> Vec<String> {
    events()
        .into_iter()
        .filter(|line| line.starts_with(prefix))
        .collect()
}

/// Runs `body` in a process of its own, this test binary run again for the one test `name`,
/// with `env` set and `unset` removed; `HOME` and the like are read from the process.
pub fn in_child(name: &str, env: &[(&str, &std::path::Path)], unset: &[&str], body: impl FnOnce()) {
    const CHILD: &str = "SB_CHANNELS_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        body();
        return;
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, "1");
    for key in unset {
        command.env_remove(key);
    }
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && out.contains("1 passed"),
        "{out}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// `openDescriptorsOn(file)` of `src/tests/helpers/open-handles.ts`: 0 where `/proc` is not.
pub fn open_descriptors_on(file: &std::path::Path) -> usize {
    let target = match (file.parent(), file.file_name()) {
        (Some(dir), Some(name)) => dir
            .canonicalize()
            .map_or_else(|_| file.to_path_buf(), |d| d.join(name)),
        _ => file.to_path_buf(),
    };
    let deleted = format!("{} (deleted)", target.display());
    let Ok(fds) = std::fs::read_dir("/proc/self/fd") else {
        return 0;
    };
    fds.filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter(|link| *link == target || link.to_string_lossy() == deleted)
        .count()
}

/// One `react` call: reaction, chat, message ref, user, source.
pub type Reaction = (&'static str, String, Option<String>, String, &'static str);

/// A feedback port that keeps what it was told, attribution included.
#[derive(Default)]
pub struct KeptFeedback {
    pub refuse: Cell<bool>,
    pub recorded: RefCell<Vec<(String, String, ResponseAttribution)>>,
    pub reactions: RefCell<Vec<Reaction>>,
}

impl ResponseFeedbackPort for KeptFeedback {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        self.recorded
            .borrow_mut()
            .push((chat_id.to_owned(), message_ref.to_owned(), attribution));
    }

    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        user_id: Option<&str>,
        source: ReactionSource,
    ) -> bool {
        self.reactions.borrow_mut().push((
            r#type.as_str(),
            target.chat_id,
            target.message_ref.map(|r| r.to_string_lossy()),
            user_id.unwrap_or_default().to_owned(),
            source.as_str(),
        ));
        !self.refuse.get()
    }
}

/// What the original's tests use as an attribution.
pub fn attribution_of(run_id: &str, requester: &str) -> ResponseAttribution {
    ResponseAttribution {
        instinct_ids: vec!["instinct-a".to_owned()],
        warned_rules: Vec::new(),
        run_id: Some(run_id.to_owned()),
        requester_user_id: Some(requester.to_owned()),
    }
}

/// Awaits what must settle without the clock moving: under virtual time an await with nothing
/// ready jumps to the next timer, whose answer can read like the expected one.
pub async fn settled_since<T>(since: f64, promise: impl IntoFuture<Output = T>) -> T {
    let value = promise.await;
    assert_eq!(sb_rt::date_now(), since, "settled only by a later timer");
    value
}

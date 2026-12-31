//! The Rust side of `gate-world.ts`: the same world from the same data, the same trace.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::ConfirmationRequest;
use sb_contracts::channels::channel_core_interface::IChannelInteractive;
use sb_contracts::channels::channel_interface::Channel;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_memory::memory::unified::StoreError;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousDefaultOptions, AutonomousModeStore, AutonomousState, SetFuture, StateFuture,
    UserProfile,
};
use sb_records::tasks::chat_work_store::{ChatWorkStore, Outcome as TaskOutcome};
use sb_replay::{TempDir, to_number};
use sb_rt::common::asking_a_person::start_deadline;
use sb_rt::{AbortController, AbortReason, Task, start, yield_now};
use sb_sqlite::{Db, Handle};
use sb_turn::agents::orchestrator_write_gate::*;
use sb_verify::agents::autonomy::batch_write_gate::{BatchOperation, BatchParse};

use crate::common::{Logs, decode, flag, list, object_of, s, text, texts};

/// How long a step waits for the state it asks for.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether a child process of this one (a `git` of the judge) is still there. The `ps` that looks
/// is one itself.
#[cfg(not(windows))]
fn has_children() -> bool {
    let ps = std::process::Command::new("ps")
        .args(["-A", "-o", "ppid=", "-o", "pid="])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (me, looking) = (std::process::id().to_string(), ps.id().to_string());
    let out = ps.wait_with_output().unwrap();
    assert!(out.status.success(), "ps failed");
    String::from_utf8_lossy(&out.stdout).lines().any(|line| {
        let mut ids = line.split_whitespace();
        ids.next() == Some(me.as_str()) && ids.next() != Some(looking.as_str())
    })
}

/// Whether a child process of this one (a `git` of the judge) is still there, from a snapshot of
/// the processes: Windows has no `ps`.
#[cfg(windows)]
#[allow(unsafe_code)]
fn has_children() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: no pointers; the handle is checked and closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    assert!(snapshot != INVALID_HANDLE_VALUE, "no process snapshot");
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).unwrap(),
        ..PROCESSENTRY32W::default()
    };
    let me = std::process::id();
    let mut found = false;
    // SAFETY: `snapshot` is open and `entry` says its own size.
    let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) };
    while more != 0 && !found {
        found = entry.th32ParentProcessID == me;
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &raw mut entry) };
    }
    // SAFETY: opened above and closed once.
    unsafe { CloseHandle(snapshot) };
    found
}

type Out = Result<Option<ChatWriteRuling>, AppError>;

type Pending = std::pin::Pin<Box<dyn Future<Output = Out>>>;
type Leaf = Box<dyn FnOnce() -> Pending>;

fn pending_of(task: Task<Out>) -> Pending {
    Box::pin(std::future::IntoFuture::into_future(task))
}

struct Question {
    answer: Task<Result<JsString, AppError>>,
    open: Cell<bool>,
}

#[derive(Default)]
struct Call {
    done: Cell<bool>,
    ruling: RefCell<Option<ChatWriteRuling>>,
}

/// What every collaborator of one world writes into.
struct Shared {
    trace: RefCell<Vec<String>>,
    logs: Logs,
    /// (what stands in the fixture, what stands here), the innermost first.
    masks: Vec<(&'static str, String)>,
    questions: RefCell<Vec<Rc<Question>>>,
    finished: Cell<usize>,
}

impl Shared {
    fn mask(&self, line: &str) -> String {
        self.masks
            .iter()
            .fold(line.to_owned(), |line, (name, path)| {
                sb_replay::mask_root(&line, path, name)
            })
    }

    fn push(&self, line: impl AsRef<str>) {
        for line in self.logs.take() {
            let line = self.mask(&format!("log {line}"));
            self.trace.borrow_mut().push(line);
        }
        let line = self.mask(line.as_ref());
        self.trace.borrow_mut().push(line);
    }

    /// The data's `<root>` and `<link>` turned into this world's folders.
    fn at(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => {
                let text = self
                    .masks
                    .iter()
                    .fold(text.to_string_lossy(), |t, (name, path)| {
                        t.replace(name, path)
                    });
                s(text.as_str())
            }
            Value::Array(items) => Value::Array(items.iter().map(|v| self.at(v)).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), self.at(v)))
                    .collect::<Object>(),
            ),
            other => other.clone(),
        }
    }
}

struct Chan {
    shared: Rc<Shared>,
    interactive: bool,
}

impl Channel for Chan {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        if self.interactive { Some(self) } else { None }
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Chan {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let index = self.shared.questions.borrow().len();
        let mut o = Object::new();
        o.insert("chatId", s(req.chat_id.as_str()));
        o.insert("userId", req.user_id.map_or(Value::Null, |u| s(u.as_str())));
        o.insert("question", Value::String(req.question));
        o.insert(
            "options",
            Value::Array(req.options.into_iter().map(Value::String).collect()),
        );
        if let Some(details) = req.details {
            o.insert("details", Value::String(details));
        }
        self.shared.push(format!(
            "ask {index} {}",
            stringify(&Value::Object(o)).unwrap()
        ));
        let question = Rc::new(Question {
            answer: Task::pending(),
            open: Cell::new(true),
        });
        let answer = question.answer.clone();
        self.shared.questions.borrow_mut().push(question);
        answer.await
    }
}

struct Policy {
    shared: Rc<Shared>,
    active: Vec<String>,
}

impl AutonomyPolicy for Policy {
    fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool {
        let user = user_id.unwrap_or("-");
        self.shared.push(format!("policy {chat_id} {user}"));
        self.active.contains(&format!("{chat_id}|{user}"))
    }
}

struct Profiles {
    shared: Rc<Shared>,
    spec: Value,
    stored: RefCell<HashMap<String, bool>>,
}

impl AutonomousModeStore for Profiles {
    fn get_profile(&self, key: &str) -> Option<Result<Option<UserProfile>, StoreError>> {
        if flag(&self.spec, "noGetProfile") == Some(true) {
            return None;
        }
        self.shared.push(format!("getProfile {key}"));
        if let Some(message) = text(&self.spec, "getThrows") {
            return Some(Err(StoreError::Random(message)));
        }
        let preferences = self.spec.get("preferences").and_then(|p| p.get(key));
        Some(Ok(preferences.map(|p| UserProfile {
            chat_id: key.to_owned(),
            display_name: None,
            language: "en".to_owned(),
            timezone: None,
            active_persona: "default".to_owned(),
            preferences: p.clone(),
            context_summary: None,
            last_topics: Value::Array(Vec::new()),
            first_seen_at: 0.0,
            last_seen_at: 0.0,
        })))
    }

    fn set_autonomous_mode(&self, key: &str, enabled: bool, expires_at: Option<f64>) -> SetFuture {
        let hours = (expires_at.unwrap_or(f64::NAN) - sb_rt::date_now()) / 3_600_000.0;
        self.shared
            .push(format!("setAutonomous {key} {enabled} {hours:.2}"));
        self.stored.borrow_mut().insert(key.to_owned(), enabled);
        Box::pin(async { Ok(()) })
    }

    fn is_autonomous_mode(&self, key: &str) -> StateFuture {
        self.shared.push(format!("isAutonomous {key}"));
        let result = match self.spec.get("isThrows").and_then(|t| text(t, key)) {
            Some(message) => Err(StoreError::Random(message)),
            None => Ok(AutonomousState {
                enabled: self.stored.borrow().get(key) == Some(&true),
                expires_at: None,
                remaining_ms: None,
            }),
        };
        Box::pin(async move { result })
    }
}

struct World {
    shared: Rc<Shared>,
    host: ChatWriteHost,
    chat_work: ChatWork,
    root: String,
    alias: String,
    base: String,
    linked: bool,
    aborts: RefCell<HashMap<String, Rc<AbortController>>>,
    calls: RefCell<HashMap<String, Rc<Call>>>,
}

impl World {
    fn abort_of(&self, name: &str) -> Rc<AbortController> {
        Rc::clone(
            self.aborts
                .borrow_mut()
                .entry(name.to_owned())
                .or_insert_with(|| Rc::new(AbortController::new())),
        )
    }

    fn host_of(&self, over: Option<&Value>) -> ChatWriteHost {
        let mut host = self.host.clone();
        if let Some(required) = over.and_then(|o| flag(o, "requireConfirmation")) {
            host.require_confirmation = required;
        }
        host
    }

    /// Runs `leaf` inside the wrappers, the first outermost.
    fn wrapped(self: &Rc<Self>, wrappers: Vec<Value>, leaf: Leaf) -> Pending {
        let mut rest = wrappers.into_iter();
        let Some(first) = rest.next() else {
            return leaf();
        };
        let rest: Vec<Value> = rest.collect();
        let world = Rc::clone(self);
        let inner = move || world.wrapped(rest, leaf);
        if let Some(lineage) = text(&first, "lineage") {
            return pending_of(in_chat_lineage(&lineage, inner));
        }
        let chat = first.get("chat").unwrap();
        let context = ChatWorkContext {
            chat_id: text(chat, "chatId").unwrap_or_default(),
            user_id: text(chat, "userId"),
            task_run_id: text(chat, "taskRunId"),
            identity_key: text(chat, "identityKey"),
            answering: flag(chat, "answering") == Some(true),
        };
        match with_chat_work(
            &self.chat_work,
            self.host_of(chat.get("host")),
            context,
            inner,
        ) {
            Ok(task) => pending_of(task),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    fn launch(self: &Rc<Self>, name: String, c: &Value) {
        let state = Rc::new(Call::default());
        let budget_name = name.clone();
        self.calls
            .borrow_mut()
            .insert(name.clone(), Rc::clone(&state));
        let shared = Rc::clone(&self.shared);
        let operation = |v: &Value| BatchOperation {
            tool: text(v, "tool").unwrap_or_default(),
            input: object_of(v, "input"),
        };
        let dispatched = match (c.get("steps"), text(c, "unreviewable")) {
            (Some(steps @ Value::Array(_)), _) => Some(BatchParse::Ok {
                operations: self
                    .shared
                    .at(steps)
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(operation)
                    .collect(),
            }),
            (_, Some(reason)) => Some(BatchParse::Unreviewable { reason }),
            _ => None,
        };
        let reads: Vec<String> = texts(c, "reads")
            .iter()
            .map(JsString::to_string_lossy)
            .collect();
        let call = ChatWriteCall {
            mode: text(c, "mode").unwrap_or_else(|| "background".to_owned()),
            chat_id: text(c, "chatId").unwrap_or_else(|| "chat-1".to_owned()),
            user_id: text(c, "userId"),
            run_id: text(c, "runId"),
            tool_category: text(c, "category"),
            tool_name: text(c, "tool").unwrap(),
            input: Value::Object(match c.get("input") {
                Some(input @ Value::Object(_)) => match &self.shared.at(input) {
                    Value::Object(o) => o.clone(),
                    _ => Object::new(),
                },
                _ => Object::new(),
            }),
            dispatched,
            is_write: Rc::new(move |tool: &str| {
                shared.push(format!("isWrite {tool}"));
                !reads.iter().any(|r| r == tool)
            }),
            signal: text(c, "signal").map(|n| self.abort_of(&n).signal().clone()),
            project_path: match text(c, "lease") {
                Some(lease) => format!("{}/{lease}", self.base),
                None if self.linked => self.alias.clone(),
                None => self.root.clone(),
            },
            host: self.host_of(None),
        };
        let wrappers = list(c, "wrap").to_vec();
        let world = Rc::clone(self);
        let run = move |deadline: Option<Rc<sb_rt::common::asking_a_person::Deadline>>| {
            // A wrapper has started the call already and hands on its task, as the original hands
            // on the promise; a bare call is started here.
            let bare = wrappers.is_empty();
            let pending = world.wrapped(
                wrappers,
                Box::new(move || Box::pin(rule_on_chat_write(call))),
            );
            let pending = if bare {
                pending_of(start(pending))
            } else {
                pending
            };
            let shared = Rc::clone(&world.shared);
            start(async move {
                let ruled = pending.await;
                state.done.set(true);
                shared.finished.set(shared.finished.get() + 1);
                match ruled {
                    Ok(ruling) => {
                        let what = match &ruling {
                            None => "none".to_owned(),
                            Some(r) => match r.refusal {
                                Some(refusal) => format!("refused {refusal}"),
                                None => "go".to_owned(),
                            },
                        };
                        *state.ruling.borrow_mut() = ruling;
                        shared.push(format!("done {name} {what}"));
                    }
                    Err(e) => shared.push(format!("done {name} threw {}: {}", e.name, e.message)),
                }
                if let Some(deadline) = deadline {
                    deadline.clear();
                }
            });
        };
        match c.get("budget").map(to_number) {
            Some(budget) => {
                let shared = Rc::clone(&self.shared);
                let label = budget_name.clone();
                let deadline = Rc::new(start_deadline(budget, move || {
                    shared.push(format!("budget of {label} expired"));
                }));
                let handle = Rc::clone(&deadline);
                deadline.run(move || run(Some(handle)));
            }
            None => run(None),
        }
    }

    async fn answer(&self, index: usize, answer: Result<JsString, AppError>) {
        self.rest().await;
        let before = self.shared.finished.get();
        let question = Rc::clone(&self.shared.questions.borrow()[index]);
        question.open.set(false);
        question.answer.settle(answer);
        // Where each step after the answer falls, a microtask at a time.
        for _ in 0..40 {
            if self.shared.finished.get() != before {
                break;
            }
            self.shared.trace.borrow_mut().push("t".to_owned());
            yield_now().await;
        }
        self.rest().await;
    }

    async fn until(&self, what: &str, mut ready: impl FnMut() -> bool) {
        let since = std::time::Instant::now();
        while !ready() {
            assert!(
                since.elapsed() <= PATIENCE,
                "never {what}: {:#?}",
                self.shared.trace.borrow()
            );
            sb_rt::sleep(3.0).await;
        }
    }

    /// Waits until nothing moves without the script: no child process and no new line of the
    /// trace, three looks in a row. What is left waits for an answer or for another call. The
    /// port reads files at the call, so none is ever under way here.
    async fn rest(&self) {
        let mut quiet = 0;
        let mut seen = usize::MAX;
        self.until("at rest", || {
            let traced = self.shared.trace.borrow().len();
            quiet = if traced != seen || has_children() {
                0
            } else {
                quiet + 1
            };
            seen = traced;
            quiet > 3
        })
        .await;
    }

    fn done(&self, name: &str) -> bool {
        self.calls.borrow()[name].done.get()
    }
}

fn git(root: &str, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    command
        .args([
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .current_dir(root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    assert!(command.status().unwrap().success(), "git {args:?}");
}

fn write(root: &str, path: &str, content: &str) {
    let file = std::path::Path::new(root).join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, content).unwrap();
}

fn rows(db: &Db, connection: &Handle, sql: String) -> Vec<Object> {
    db.with(connection, move |c| sb_sqlite::all(c, &sql, &[]))
        .unwrap()
}

fn exec(db: &Db, connection: &Handle, sql: String) {
    db.with(connection, move |c| sb_sqlite::exec(c, &sql))
        .unwrap();
}

/// One world, run on the kernel of this call.
#[allow(clippy::too_many_lines)]
pub async fn run_world(spec: Value, log_dir: String) -> Value {
    let spec = decode(&spec);
    sb_log::create_logger("debug", &format!("{log_dir}/gate.log")).unwrap();
    let temp = TempDir::new().unwrap();
    let base = temp.path();
    // As the gate's `realpath` names it, with the system's separator.
    let root = sb_js::path::join(&[&base, "project"]);
    std::fs::create_dir(&root).unwrap();
    let alias = sb_js::path::join(&[&base, "link"]);
    sb_log::node_fs::symlink(&root, &alias).unwrap();
    let shared = Rc::new(Shared {
        trace: RefCell::default(),
        logs: Logs::new(),
        masks: vec![
            ("<link>", alias.clone()),
            ("<root>", root.clone()),
            ("<base>", base.clone()),
        ],
        questions: RefCell::default(),
        finished: Cell::new(0),
    });
    for file in list(&spec, "files") {
        let pair = file.as_array().unwrap();
        write(
            &root,
            &pair[0].as_str().unwrap().to_string_lossy(),
            &pair[1].as_str().unwrap().to_string_lossy(),
        );
    }
    if let Some(committed @ Value::Array(_)) = spec.get("git") {
        git(&root, &["init", "-q"]);
        let paths: Vec<String> = committed
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap().to_string_lossy())
            .collect();
        if !paths.is_empty() {
            let mut args = vec!["add", "--"];
            args.extend(paths.iter().map(String::as_str));
            git(&root, &args);
            git(&root, &["commit", "-qm", "seed"]);
        }
    }
    let db = Db::spawn().unwrap();
    let connection = db.open(":memory:").unwrap();
    exec(
        &db,
        &connection,
        "CREATE TABLE tasks (id TEXT PRIMARY KEY, status TEXT)".to_owned(),
    );
    for task in list(&spec, "tasks") {
        let pair = task.as_array().unwrap();
        exec(
            &db,
            &connection,
            format!(
                "INSERT INTO tasks VALUES ('{}', '{}')",
                pair[0].as_str().unwrap().to_string_lossy(),
                pair[1].as_str().unwrap().to_string_lossy()
            ),
        );
    }
    let store = Rc::new(ChatWorkStore::new(db.clone(), connection.clone()).unwrap());
    let chat_work: ChatWork = {
        let store = Rc::clone(&store);
        Rc::new(move || Ok(Rc::clone(&store)))
    };
    let host = spec
        .get("host")
        .cloned()
        .unwrap_or(Value::Object(Object::new()));
    let linked = flag(&host, "linked") == Some(true);
    let uuids = Cell::new(0);
    let channel = Rc::new(Chan {
        shared: Rc::clone(&shared),
        interactive: flag(&host, "interactive") != Some(false),
    });
    let can_request: Option<CanAskChat> = host.get("canRequest").cloned().map(|map| {
        let shared = Rc::clone(&shared);
        Rc::new(move |chat: &str| {
            shared.push(format!("canAsk {chat}"));
            flag(&map, chat).unwrap_or(true)
        }) as CanAskChat
    });
    let profiles = match host.get("profiles") {
        Some(spec @ Value::Object(_)) => {
            let stored = object_of(spec, "stored")
                .iter()
                .map(|(k, v)| (k.to_string_lossy(), *v == Value::Bool(true)))
                .collect();
            Some(Rc::new(Profiles {
                shared: Rc::clone(&shared),
                spec: spec.clone(),
                stored: RefCell::new(stored),
            }) as Rc<dyn AutonomousModeStore>)
        }
        _ => None,
    };
    let world = Rc::new(World {
        shared: Rc::clone(&shared),
        host: ChatWriteHost {
            channel,
            can_request_confirmation: can_request,
            dm_policy: Rc::new(Policy {
                shared: Rc::clone(&shared),
                active: texts(&host, "autonomous")
                    .iter()
                    .map(JsString::to_string_lossy)
                    .collect(),
            }),
            profiles,
            autonomous_default: AutonomousDefaultOptions {
                enabled: flag(&host, "defaultEnabled") == Some(true),
                hours: host.get("hours").map_or(24.0, to_number),
                now: None,
            },
            require_confirmation: flag(&host, "requireConfirmation").unwrap_or(true),
            source_project_path: if linked { alias.clone() } else { root.clone() },
            chat_work: Rc::clone(&chat_work),
            random_uuid: Rc::new(move || {
                uuids.set(uuids.get() + 1);
                format!("uuid-{}", uuids.get())
            }),
        },
        chat_work: Rc::clone(&chat_work),
        root: root.clone(),
        alias,
        base,
        linked,
        aborts: RefCell::default(),
        calls: RefCell::default(),
    });
    let steps = list(&spec, "steps").to_vec();
    // The long timers run on a clock the world moves; no world that moves it starts a process.
    if steps.iter().any(|step| {
        step.as_array().unwrap()[0]
            .as_str()
            .is_some_and(|o| o.to_string_lossy() == "advance")
    }) {
        sb_rt::use_virtual_time();
    }
    for step in &steps {
        let step = step.as_array().unwrap();
        let op = step[0].as_str().unwrap().to_string_lossy();
        let a = &step[1..];
        let word = |i: usize| {
            a.get(i)
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy)
        };
        match op.as_str() {
            "call" => world.launch(word(0).unwrap(), &a[1]),
            "wait" => {
                let name = word(0).unwrap();
                world
                    .until(&format!("done {name}"), || world.done(&name))
                    .await;
                world.rest().await;
            }
            "asked" => {
                let n = to_number(&a[0]) as usize;
                world
                    .until(&format!("asked {n}"), || {
                        shared.questions.borrow().len() >= n
                    })
                    .await;
                world.rest().await;
            }
            "answer" => {
                let answer = a[1].as_str().unwrap().clone();
                world.answer(to_number(&a[0]) as usize, Ok(answer)).await;
            }
            "reject" => {
                let error = AppError::new(word(1).unwrap());
                world.answer(to_number(&a[0]) as usize, Err(error)).await;
            }
            "drive" => {
                let names: Vec<String> = a[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| n.as_str().unwrap().to_string_lossy())
                    .collect();
                let answers = a[1].as_array().unwrap();
                let mut used = 0;
                loop {
                    world.rest().await;
                    if names.iter().all(|n| world.done(n)) {
                        break;
                    }
                    let open = shared.questions.borrow().iter().position(|q| q.open.get());
                    let Some(open) = open else {
                        world
                            .until("a call moved", || {
                                shared.questions.borrow().iter().any(|q| q.open.get())
                                    || names.iter().all(|n| world.done(n))
                            })
                            .await;
                        continue;
                    };
                    let answer = answers
                        .get(used)
                        .and_then(Value::as_str)
                        .cloned()
                        .unwrap_or_else(|| JsString::from("Yes"));
                    used += 1;
                    world.answer(open, Ok(answer)).await;
                }
            }
            "rest" => world.rest().await,
            "abort" => {
                let name = word(0).unwrap();
                world.rest().await;
                shared.push(format!("abort {name}"));
                world.abort_of(&name).abort(AbortReason::Aborted);
            }
            "advance" => {
                let ms = to_number(&a[0]);
                shared.push(format!("advance {ms}"));
                sb_rt::sleep(ms).await;
                world.rest().await;
            }
            "ran" => {
                let name = word(0).unwrap();
                let ok = a[1] == Value::Bool(true);
                let ran = world.calls.borrow()[&name]
                    .ruling
                    .borrow()
                    .as_ref()
                    .and_then(|r| r.ran.clone());
                let booked = if ran.is_some() { "booked" } else { "-" };
                shared.push(format!("ran {name} {ok} {booked}"));
                if let Some(ran) = ran {
                    ran(ok).await.unwrap();
                }
                world.rest().await;
            }
            "put" => write(&root, &word(0).unwrap(), &word(1).unwrap()),
            "rm" => {
                std::fs::remove_file(format!("{root}/{}", word(0).unwrap())).unwrap_or_default()
            }
            "status" => exec(
                &db,
                &connection,
                format!(
                    "UPDATE tasks SET status = '{}' WHERE id = '{}'",
                    word(1).unwrap(),
                    word(0).unwrap()
                ),
            ),
            "settle" => {
                let (id, outcome) = (word(0).unwrap(), word(1).unwrap());
                let line = store
                    .settle(
                        &id,
                        if outcome == "completed" {
                            TaskOutcome::Completed
                        } else {
                            TaskOutcome::Failed
                        },
                    )
                    .unwrap();
                shared.push(format!(
                    "settle {id} {outcome} -> {}",
                    line.unwrap_or_else(|| "-".to_owned())
                ));
            }
            "undo" => {
                let paths: Vec<String> = a[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| p.as_str().unwrap().to_string_lossy())
                    .collect();
                store.forget_undone(&root, &paths).unwrap();
                shared.push(format!("undo {}", paths.join(",")));
            }
            "note" => {
                let id = word(0).unwrap();
                note_waiting_person(
                    &chat_work,
                    &id,
                    word(1).as_deref(),
                    word(2).as_deref(),
                    word(3).as_deref(),
                )
                .unwrap();
                shared.push(format!("note {id}"));
            }
            "waiting" => {
                let found = waiting_person_of(&chat_work, word(0).as_deref()).unwrap();
                let shown = match found {
                    None => "null".to_owned(),
                    Some(WaitingPerson { user_id }) => {
                        let mut o = Object::new();
                        if let Some(user) = user_id {
                            o.insert("userId", s(user.as_str()));
                        }
                        stringify(&Value::Object(o)).unwrap()
                    }
                };
                let asked = word(0).unwrap_or_else(|| "null".to_owned());
                shared.push(format!("waiting {asked} -> {shown}"));
            }
            "inherit" => {
                let (from, to) = (word(0), word(1).unwrap());
                let wrappers = a[2].as_array().unwrap_or_default().to_vec();
                let leaf = {
                    let (chat_work, from, to) = (Rc::clone(&chat_work), from.clone(), to.clone());
                    Box::new(move || {
                        let done = inherit_write_hold(&chat_work, from.as_deref(), &to);
                        Box::pin(async move { done.map(|()| None) }) as Pending
                    })
                };
                assert!(start(world.wrapped(wrappers, leaf)).await.is_ok());
                let from = from.unwrap_or_else(|| "null".to_owned());
                shared.push(format!("inherit {from} {to}"));
                world.rest().await;
            }
            "dump" => {
                for table in [
                    "chat_task",
                    "chat_lineage",
                    "chat_trust",
                    "chat_task_use",
                    "chat_trust_path",
                ] {
                    for row in rows(
                        &db,
                        &connection,
                        format!("SELECT * FROM {table} ORDER BY rowid"),
                    ) {
                        shared.push(format!(
                            "{table} {}",
                            stringify(&Value::Object(row)).unwrap()
                        ));
                    }
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
    shared.push("end");
    // Nothing may stay in the gate's queue for the next world.
    let traced = shared.trace.borrow().len();
    world
        .until("the end of every call", || {
            let open: Vec<Rc<Question>> = shared
                .questions
                .borrow()
                .iter()
                .filter(|q| q.open.get())
                .cloned()
                .collect();
            for q in open {
                q.open.set(false);
                q.answer.settle(Ok(JsString::from("No")));
            }
            world.calls.borrow().values().all(|c| c.done.get())
        })
        .await;
    shared.trace.borrow_mut().truncate(traced);
    let trace = shared
        .trace
        .borrow()
        .iter()
        .map(|l| s(l.as_str()))
        .collect();
    Value::Array(trace)
}

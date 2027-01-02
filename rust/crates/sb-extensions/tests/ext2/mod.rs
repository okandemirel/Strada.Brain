//! Worlds for the bundled skills: the folders, the fake `gh` and `df`, `node:os` and the network,
//! all scripted.

// Test code may unwrap; not every test uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, SkillHotLoadVerdict, SkillStatus, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::agents::tools::dynamic::create_skill::CreateSkillTool;
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::bundled::github_utils::{ExecFile, exec_on};
use sb_extensions::skills::bundled::system_info::{Machine, NetworkAddress};
use sb_extensions::skills::bundled::web_search::{
    BodyReader, PlainFetch, PlainResponse, ResponseReading, WebWorld,
};
use sb_extensions::skills::bundled::{
    file_utils, github_utils, hello_world, json_utils, system_info, unity_helpers, web_search,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_replay::{TempDir, to_number};
use sb_rt::{AbortSignal, Task};
use sb_security::security::browser_security::{
    DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport, ResolvedAddress,
    ResponseBody, ResponseHeaders, TargetResolver,
};
use sb_sqlite::Db;

pub fn text(value: &Value) -> String {
    value.as_str().map(JsString::to_string_lossy).unwrap()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

pub fn object(properties: Vec<(&str, Value)>) -> Value {
    Value::Object(properties.into_iter().collect::<Object>())
}

fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> Value {
    Value::Array(items.into_iter().map(Value::from).collect())
}

/// `{ content, isError }`, or what the call threw.
pub fn shape(outcome: Result<ToolExecutionResult, AppError>) -> Value {
    match outcome {
        Ok(result) => object(vec![
            ("content", Value::String(result.content)),
            ("isError", Value::Bool(result.is_error.unwrap_or(false))),
        ]),
        Err(error) => object(vec![(
            "threw",
            strings([error.name.as_str(), error.message.as_str()]),
        )]),
    }
}

/// The bytes of a chunk or of a file of the recording.
pub fn chunk(value: &Value) -> Vec<u8> {
    if let Some(s) = value.as_str() {
        return s.to_string_lossy().into_bytes();
    }
    if let Some(bytes) = value.get("bytes") {
        return array(bytes).iter().map(|b| to_number(b) as u8).collect();
    }
    let unit = text(value.get("repeat").unwrap()).into_bytes();
    unit.repeat(to_number(value.get("times").unwrap()) as usize)
}

/// A case's folder with `project` and `home` in it.
pub struct Folder {
    _dir: TempDir,
    pub t: String,
}

impl Folder {
    pub fn new(files: &Value) -> Self {
        let dir = TempDir::new().unwrap();
        let t = sb_log::node_fs::canonicalize(dir.path())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let folder = Folder { _dir: dir, t };
        for name in ["project", "home"] {
            std::fs::create_dir_all(folder.path(name)).unwrap();
        }
        // Links are made last: Windows makes a link to a folder only when the folder is there.
        let mut links = Vec::new();
        for file in array(files) {
            let path = folder.path(&text(&array(file)[0]));
            let content = &array(file)[1];
            if matches!(content, Value::Null) {
                std::fs::create_dir_all(&path).unwrap();
                continue;
            }
            std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
            match content.get("link") {
                Some(target) => links.push((folder.fill(&text(target)), path)),
                None => std::fs::write(&path, chunk(content)).unwrap(),
            }
        }
        for (target, path) in links {
            sb_log::node_fs::symlink(&target, &path).unwrap();
        }
        folder
    }

    pub fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.t)
    }

    pub fn fill(&self, s: &str) -> String {
        s.replace("$T", &self.t)
    }

    /// `$T` for the folder in every string of an input.
    pub fn placed(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => match s.to_utf8() {
                Some(s) => self.fill(&s).as_str().into(),
                None => value.clone(),
            },
            Value::Array(items) => Value::Array(items.iter().map(|v| self.placed(v)).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), self.placed(v)))
                    .collect::<Object>(),
            ),
            _ => value.clone(),
        }
    }

    /// The value with this folder and the process's folder masked.
    pub fn mask(&self, value: &Value) -> Value {
        let here = std::env::current_dir().unwrap();
        let written = json::stringify(value).unwrap().to_string();
        let written = sb_replay::mask_root(&written, &self.t, "$T");
        let written = sb_replay::mask_root(&written, here.to_str().unwrap(), "$CWD");
        json::parse(&written).unwrap()
    }

    #[cfg(not(windows))]
    fn script(&self, name: &str, source: &str) {
        let path = self.path(&format!("bin/{name}"));
        std::fs::write(&path, source).unwrap();
        sb_log::node_fs::set_mode(&path, 0o755).unwrap();
    }

    /// A `PATH` of one folder, holding the fake `name` of `world.ts` when it has an answer.
    pub fn fake(&self, name: &str, answer: &Value) -> (ExecFile, Rc<ProcessEnv>) {
        let bin = self.path("bin");
        std::fs::create_dir_all(&bin).unwrap();
        if !matches!(answer, Value::Null) {
            #[cfg(not(windows))]
            self.script(name, &fake_script(&name.to_uppercase()));
            #[cfg(windows)]
            std::fs::copy(stand_in(), format!("{bin}/{name}.exe")).unwrap();
            for part in ["stdout", "stderr", "exit"] {
                let written = match answer.get(part) {
                    Some(Value::String(s)) => s.to_string_lossy(),
                    Some(value) => sb_js::number::number_to_string(to_number(value)),
                    None => String::new(),
                };
                std::fs::write(format!("{bin}/{part}"), written).unwrap();
            }
        }
        let env =
            ProcessEnv::from_entries(vec![("PATH".into(), bin.clone()), ("SB_FAKE".into(), bin)]);
        (exec_on(EnvHost::system(env.clone())), env)
    }

    /// Each run of the fake: its folder, then its arguments.
    pub fn runs(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.path("bin/calls"))
            .unwrap_or_default()
            .split("\n--\n")
            .filter(|run| !run.is_empty())
            .map(|run| {
                let mut words: Vec<String> = run.split('\0').map(str::to_owned).collect();
                words.pop();
                words
            })
            .collect()
    }
}

/// `stand_in.rs`, built once.
#[cfg(windows)]
fn stand_in() -> &'static str {
    static BUILT: std::sync::OnceLock<(TempDir, String)> = std::sync::OnceLock::new();
    let (_, built) = BUILT.get_or_init(|| {
        let folder = TempDir::new().unwrap();
        let built = folder.join("stand-in.exe");
        let made = std::process::Command::new("rustc")
            .args(["--edition", "2024", "-o", &built])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ext2/stand_in.rs"))
            .status()
            .unwrap();
        assert!(made.success(), "the stand-in was not built");
        (folder, built)
    });
    built
}

/// The fake as the recording wrote it, from the template literal in `world.ts`.
#[cfg(not(windows))]
fn fake_script(name: &str) -> String {
    let world = sb_replay::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-extensions/W7-EXT2/world.ts"),
    )
    .unwrap();
    let (_, rest) = world.split_once(&format!("const {name} = `")).unwrap();
    let (script, _) = rest.split_once("`;\n").unwrap();
    script.replace("\\\\", "\\")
}

/// `node:os` answering from a case.
pub struct Facts(pub Value);

impl Facts {
    fn answer(&self, name: &str) -> Result<(), AppError> {
        match self.0.get("throws").map(array) {
            Some(throws) if text(&throws[0]) == name => Err(AppError::new(text(&throws[1]))),
            _ => Ok(()),
        }
    }

    fn number(&self, key: &str) -> f64 {
        to_number(self.0.get(key).unwrap())
    }
}

impl Machine for Facts {
    fn uptime(&self) -> Result<f64, AppError> {
        self.answer("uptime")?;
        Ok(self.number("uptime"))
    }
    fn loadavg(&self) -> Result<[f64; 3], AppError> {
        self.answer("loadavg")?;
        let loads = array(self.0.get("loadavg").unwrap());
        Ok([0, 1, 2].map(|i| to_number(&loads[i])))
    }
    fn cpus(&self) -> Result<Vec<String>, AppError> {
        self.answer("cpus")?;
        Ok(array(self.0.get("cpus").unwrap())
            .iter()
            .map(text)
            .collect())
    }
    fn totalmem(&self) -> Result<f64, AppError> {
        self.answer("totalmem")?;
        Ok(self.number("total"))
    }
    fn freemem(&self) -> Result<f64, AppError> {
        self.answer("freemem")?;
        Ok(self.number("free"))
    }
    fn network_interfaces(&self) -> Result<Vec<(String, Vec<NetworkAddress>)>, AppError> {
        self.answer("networkInterfaces")?;
        Ok(array(self.0.get("interfaces").unwrap())
            .iter()
            .map(|entry| {
                let addresses = array(&array(entry)[1])
                    .iter()
                    .map(|a| NetworkAddress {
                        family: text(&array(a)[0]),
                        address: text(&array(a)[1]),
                        internal: matches!(array(a)[2], Value::Bool(true)),
                    })
                    .collect();
                (text(&array(entry)[0]), addresses)
            })
            .collect())
    }
}

// ── The network ─────────────────────────────────────────────────────────────

#[derive(Default)]
struct Script {
    trace: RefCell<Vec<Value>>,
    responses: RefCell<std::collections::VecDeque<Value>>,
    dns: RefCell<Value2>,
    lookups: RefCell<Vec<PinnedLookup>>,
    /// When set, `Agent.close()` waits until a body is cancelled, as it does for a body in flight.
    release: RefCell<Option<Task<Result<(), AppError>>>>,
}

/// A `Value` with a default.
struct Value2(Value);

impl Default for Value2 {
    fn default() -> Self {
        Value2(Value::Null)
    }
}

impl Script {
    fn note(&self, entry: Vec<Value>) {
        self.trace.borrow_mut().push(Value::Array(entry));
    }

    fn next(&self) -> Value {
        self.responses
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| object(vec![("error", "no more responses".into())]))
    }
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

/// A promise that only the abort of `signal` settles, by rejecting.
fn until_aborted<T: Clone + 'static>(signal: &AbortSignal) -> Task<Result<T, AppError>> {
    let task: Task<Result<T, AppError>> = Task::pending();
    let settle = task.clone();
    let listener = signal.add_listener(move |_| {
        let mut error = AppError::new("This operation was aborted");
        error.name = "AbortError".to_owned();
        settle.settle(Err(error));
        Ok(())
    });
    // The listener stays for as long as the signal.
    let _ = listener;
    task
}

struct Agent(Rc<Script>);

impl DispatchAgent for Agent {
    fn close(&self) -> Task<Result<(), AppError>> {
        self.0.note(vec!["close".into()]);
        match self.0.release.borrow().as_ref() {
            Some(release) => release.clone(),
            None => settled(Ok(())),
        }
    }
    fn destroy(&self) -> Task<Result<(), AppError>> {
        self.0.note(vec!["destroy".into()]);
        settled(Ok(()))
    }
}

struct Headers(Option<String>);

impl ResponseHeaders for Headers {
    fn get(&self, name: &str) -> Option<String> {
        self.0.clone().filter(|_| name == "location")
    }
    fn get_set_cookie(&self) -> Option<Vec<String>> {
        Some(Vec::new())
    }
}

/// The response of one `fetch`, as `source` of the transport's answer.
struct Served {
    script: Rc<Script>,
    spec: Value,
    signal: AbortSignal,
}

struct Body(Rc<Script>);

impl ResponseBody for Body {
    fn cancel(&self) -> Task<Result<(), AppError>> {
        self.0.note(vec!["cancel-body".into()]);
        if let Some(release) = self.0.release.borrow().as_ref() {
            release.settle(Ok(()));
        }
        settled(Ok(()))
    }
}

struct Reader {
    script: Rc<Script>,
    spec: Value,
    signal: AbortSignal,
    at: std::cell::Cell<usize>,
}

impl BodyReader for Reader {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, AppError>> {
        self.script.note(vec!["read".into()]);
        let chunks = array(self.spec.get("chunks").unwrap());
        if let Some(next) = chunks.get(self.at.get()) {
            self.at.set(self.at.get() + 1);
            return settled(Ok(Some(chunk(next))));
        }
        match self.spec.get("then").and_then(Value::as_str) {
            Some(then) if *then == "stall" => until_aborted(&self.signal),
            Some(then) => settled(Err(AppError::new(then.to_string_lossy()))),
            None => settled(Ok(None)),
        }
    }
    fn cancel(&self) -> Task<Result<(), AppError>> {
        self.script.note(vec!["cancel-reader".into()]);
        settled(Ok(()))
    }
}

struct Net(Rc<Script>);

impl PinnedTransport for Net {
    fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        self.0.lookups.borrow_mut().push(lookup);
        self.0.note(vec!["agent".into()]);
        Rc::new(Agent(self.0.clone()))
    }

    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        self.0.note(vec![
            "fetch".into(),
            url.into(),
            request.method.as_str().into(),
            request.redirect.into(),
            Value::Object(request.headers.clone()),
        ]);
        let spec = self.0.next();
        let signal = request.signal.unwrap();
        if spec.get("stall").is_some() {
            return until_aborted(&signal);
        }
        if let Some(error) = spec.get("error") {
            return settled(Err(AppError::new(text(error))));
        }
        let body: Option<Rc<dyn ResponseBody>> = match spec.get("chunks") {
            Some(Value::Null) => None,
            _ => Some(Rc::new(Body(self.0.clone()))),
        };
        settled(Ok(FetchResponse {
            status: to_number(spec.get("status").unwrap()),
            headers: Rc::new(Headers(spec.get("location").map(text))),
            body,
            source: Some(Rc::new(Served {
                script: self.0.clone(),
                spec,
                signal,
            })),
        }))
    }
}

struct Reading;

impl ResponseReading for Reading {
    fn status_text(&self, response: &FetchResponse) -> String {
        let served = response.source.as_ref().unwrap();
        text(
            served
                .downcast_ref::<Served>()
                .unwrap()
                .spec
                .get("statusText")
                .unwrap(),
        )
    }
    fn reader(&self, response: &FetchResponse) -> Option<Rc<dyn BodyReader>> {
        let served = response.source.as_ref().unwrap();
        let served = served.downcast_ref::<Served>().unwrap();
        response.body.as_ref()?;
        Some(Rc::new(Reader {
            script: served.script.clone(),
            spec: served.spec.clone(),
            signal: served.signal.clone(),
            at: std::cell::Cell::new(0),
        }))
    }
}

struct Plain {
    script: Rc<Script>,
    spec: Value,
    signal: AbortSignal,
}

impl PlainResponse for Plain {
    fn status(&self) -> f64 {
        to_number(self.spec.get("status").unwrap())
    }
    fn bytes(&self) -> Task<Result<Vec<u8>, AppError>> {
        self.script.note(vec!["text".into()]);
        match self.spec.get("then").and_then(Value::as_str) {
            Some(then) if *then == "stall" => until_aborted(&self.signal),
            Some(then) => settled(Err(AppError::new(then.to_string_lossy()))),
            None => settled(Ok(self
                .spec
                .get("chunks")
                .map(array)
                .unwrap_or_default()
                .iter()
                .flat_map(chunk)
                .collect())),
        }
    }
}

struct Fetch(Rc<Script>);

impl PlainFetch for Fetch {
    fn fetch(
        &self,
        url: &str,
        headers: Object,
        signal: AbortSignal,
    ) -> Task<Result<Rc<dyn PlainResponse>, AppError>> {
        self.0.note(vec![
            "plain-fetch".into(),
            url.into(),
            Value::Object(headers),
        ]);
        let spec = self.0.next();
        if spec.get("stall").is_some() {
            return until_aborted(&signal);
        }
        if let Some(error) = spec.get("error") {
            return settled(Err(AppError::new(text(error))));
        }
        settled(Ok(Rc::new(Plain {
            script: self.0.clone(),
            spec,
            signal,
        })))
    }
}

fn resolver(script: Rc<Script>) -> TargetResolver {
    Rc::new(move |hostname| {
        script.note(vec!["resolve".into(), hostname.into()]);
        let dns = script.dns.borrow();
        settled(match dns.0.get(hostname) {
            Some(Value::String(failure)) => Err(AppError::new(failure.to_string_lossy())),
            Some(found) => Ok(array(found)
                .iter()
                .map(|a| ResolvedAddress {
                    address: text(&array(a)[0]),
                    family: to_number(&array(a)[1]) as u8,
                })
                .collect()),
            None => Ok(vec![ResolvedAddress {
                address: "93.184.216.34".to_owned(),
                family: 4,
            }]),
        })
    })
}

/// The two web tools over a scripted network, and the trace of what they asked of it.
pub struct Web {
    script: Rc<Script>,
    pub tools: Vec<Rc<dyn ITool>>,
}

impl Web {
    pub fn new(case: &Value) -> Self {
        let script = Rc::new(Script::default());
        if let Some(responses) = case.get("responses") {
            *script.responses.borrow_mut() = array(responses).iter().cloned().collect();
        }
        if let Some(dns) = case.get("dns") {
            script.dns.borrow_mut().0 = dns.clone();
        }
        let world = WebWorld {
            transport: Rc::new(Net(script.clone())),
            reading: Rc::new(Reading),
            fetch: Rc::new(Fetch(script.clone())),
            resolver: Some(resolver(script.clone())),
        };
        Web {
            tools: web_search::tools(&world),
            script,
        }
    }

    /// The `connect.lookup` of each Agent made.
    pub fn lookups(&self) -> Vec<PinnedLookup> {
        self.script.lookups.borrow().clone()
    }

    pub fn set_dns(&self, dns: Value) {
        self.script.dns.borrow_mut().0 = dns;
    }

    pub fn hold_close_until_cancel(&self) {
        *self.script.release.borrow_mut() = Some(Task::pending());
    }

    pub fn trace(&self) -> Vec<Value> {
        self.script.trace.borrow().clone()
    }
}

// ── The tools ───────────────────────────────────────────────────────────────

pub fn named(tools: Vec<Rc<dyn ITool>>, name: &str) -> Rc<dyn ITool> {
    tools.into_iter().find(|t| t.name() == name).unwrap()
}

pub fn members(input: &Value) -> Object {
    input.as_object().cloned().unwrap_or_default()
}

pub async fn execute(tool: Rc<dyn ITool>, input: Object, context: ToolContext) -> Value {
    shape(sb_rt::start(async move { tool.execute(input, context).await }).await)
}

pub fn no_exec() -> ExecFile {
    Rc::new(|_, _, _, _| unreachable!("no program runs here"))
}

pub fn file_tool(name: &str) -> Rc<dyn ITool> {
    let mut tools = file_utils::tools();
    tools.extend(unity_helpers::tools());
    named(tools, name)
}

pub fn plain_tool(name: &str) -> Rc<dyn ITool> {
    let mut tools = json_utils::tools();
    tools.extend(hello_world::tools());
    named(tools, name)
}

/// The world `create_skill` records approvals in.
pub fn skills_world(folder: &Folder) -> World {
    let env = ProcessEnv::from_entries(vec![
        ("HOME".into(), folder.path("home")),
        ("USERPROFILE".into(), folder.path("home")),
        ("STRADA_HOME".into(), folder.path("home/.strada")),
    ]);
    World {
        host: EnvHost::system(env.clone()),
        env,
        db: Db::spawn().unwrap(),
    }
}

pub fn create_tool(folder: &Folder) -> Rc<dyn ITool> {
    Rc::new(CreateSkillTool::new(skills_world(folder)))
}

struct Named(String);

#[async_trait::async_trait(?Send)]
impl IToolBase for Named {
    fn name(&self) -> String {
        self.0.clone()
    }
    fn description(&self) -> String {
        self.0.clone()
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult::default())
    }
}

pub type HotLoad = Rc<
    dyn Fn(
        String,
    )
        -> sb_contracts::LocalFuture<'static, Result<Option<SkillHotLoadVerdict>, AppError>>,
>;

/// `context.onSkillCreated` answering from a case, noting what it was given.
pub fn hot_load(answer: Value, calls: Rc<RefCell<Vec<String>>>) -> HotLoad {
    Rc::new(move |path| {
        calls.borrow_mut().push(path);
        let answer = answer.clone();
        Box::pin(async move {
            if let Some(message) = answer.get("throws") {
                return Err(AppError::new(text(message)));
            }
            let entry = match answer.get("entry") {
                Some(Value::Null) | None => return Ok(None),
                Some(entry) => entry,
            };
            Ok(Some(SkillHotLoadVerdict {
                status: SkillStatus::parse(&text(entry.get("status").unwrap())).unwrap(),
                path: text(entry.get("path").unwrap()),
                gate_reason: entry.get("gateReason").map(text),
                tools: entry.get("tools").map(|names| {
                    array(names)
                        .iter()
                        .map(|n| Rc::new(Named(text(n))) as Rc<dyn IToolBase>)
                        .collect()
                }),
            }))
        })
    })
}

/// The declarations of every tool, by skill.
pub fn declarations(folder: &Folder) -> Value {
    let exec = no_exec();
    let machine: Rc<dyn Machine> = Rc::new(Facts(Value::Null));
    let skills = [
        ("file-utils", file_utils::tools()),
        ("github-utils", github_utils::tools(&exec)),
        ("hello-world", hello_world::tools()),
        ("json-utils", json_utils::tools()),
        ("system-info", system_info::tools(&machine, &exec)),
        ("unity-helpers", unity_helpers::tools()),
        ("web-search", Web::new(&Value::Null).tools),
        ("create-skill", vec![create_tool(folder)]),
    ];
    Value::Object(
        skills
            .into_iter()
            .map(|(skill, tools)| {
                let tools = tools
                    .iter()
                    .map(|t| {
                        object(vec![
                            ("name", t.name().as_str().into()),
                            ("description", t.description().as_str().into()),
                            ("inputSchema", Value::Object(t.input_schema())),
                        ])
                    })
                    .collect();
                (JsString::from(skill), Value::Array(tools))
            })
            .collect::<Object>(),
    )
}

// ── For the ported tests ────────────────────────────────────────────────────

/// A world on disk with `project` as the session's project, and `outside` beside it.
pub struct Project {
    pub folder: Folder,
    pub dir: String,
    pub outside: String,
}

impl Default for Project {
    fn default() -> Self {
        let folder = Folder::new(&Value::Array(Vec::new()));
        std::fs::create_dir_all(folder.path("outside")).unwrap();
        let (dir, outside) = (folder.path("project"), folder.path("outside"));
        Project {
            folder,
            dir,
            outside,
        }
    }
}

impl Project {
    pub fn context(&self) -> ToolContext {
        ToolContext {
            project_path: self.dir.clone(),
            working_directory: self.dir.clone(),
            ..ToolContext::default()
        }
    }

    pub fn put_at(&self, root: &str, rel: &str, content: impl AsRef<[u8]>) -> String {
        // As the tools name it, with the system's separator.
        let full = sb_js::path::join(&[root, rel]);
        std::fs::create_dir_all(Path::new(&full).parent().unwrap()).unwrap();
        std::fs::write(&full, content).unwrap();
        full
    }

    pub fn put(&self, rel: &str, content: impl AsRef<[u8]>) -> String {
        self.put_at(&self.dir, rel, content)
    }

    pub fn link(&self, target: &str, rel: &str) {
        sb_log::node_fs::symlink(target, &format!("{}/{rel}", self.dir)).unwrap();
    }
}

/// An input object of JSON text.
pub fn input(json_text: &str) -> Object {
    members(&json::parse(json_text).unwrap())
}

/// An input of string members.
pub fn strings_input(members: &[(&str, &str)]) -> Object {
    members
        .iter()
        .map(|(k, v)| (JsString::from(*k), Value::from(*v)))
        .collect()
}

/// `(content, isError)` of one run.
pub async fn call(tool: &Rc<dyn ITool>, input: Object, context: ToolContext) -> (String, bool) {
    let tool = tool.clone();
    let result = sb_rt::start(async move { tool.execute(input, context).await })
        .await
        .unwrap();
    (
        result.content.to_string_lossy(),
        result.is_error.unwrap_or(false),
    )
}

/// Runs a test body on the runtime's thread.
pub fn on_runtime(body: impl Future<Output = ()> + 'static) {
    sb_rt::run(body).unwrap();
}

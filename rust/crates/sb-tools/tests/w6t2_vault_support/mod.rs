//! The recorded world of `fixtures/sb-tools/W6-TOOL2/vault/world.ts`: fake vaults behind a real
//! registry, and one call of one vault or Obsidian tool. The named tests use the same fakes.

// Test code may unwrap, and not every test file uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::traits::VaultDirectory;
use sb_contracts::vault::vault_interface::*;
use sb_contracts::vault::vault_registry::VaultInitState;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value, parse};
use sb_js::{JsString, path};
use sb_replay::TempDir;
use sb_retrieval::vault::vault_registry::{VaultFactory, VaultRegistry};
use sb_rt::{Task, start, yield_now};
use sb_tools::agents::tools::obsidian_append_tool::ObsidianAppendTool;
use sb_tools::agents::tools::obsidian_search_tool::ObsidianSearchTool;
use sb_tools::agents::tools::vault_graph_explore_tool::VaultGraphExploreTool;
use sb_tools::agents::tools::vault_init_tool::VaultInitTool;
use sb_tools::agents::tools::vault_search_tool::VaultSearchTool;
use sb_tools::agents::tools::vault_status_tool::VaultStatusTool;
use sb_tools::agents::tools::vault_sync_tool::VaultSyncTool;
use sb_tools::agents::tools::vault_write_note_tool::VaultWriteNoteTool;

pub type Log = Rc<RefCell<Vec<Value>>>;

pub fn text(s: impl AsRef<str>) -> Value {
    Value::String(JsString::from(s.as_ref()))
}

pub fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

pub fn object(properties: Vec<(&str, Value)>) -> Value {
    let mut object = Object::new();
    for (key, value) in properties {
        if !matches!(value, Value::Undefined) {
            object.insert(key, value);
        }
    }
    Value::Object(object)
}

/// The value of a JSON text.
pub fn json(source: &str) -> Value {
    parse(source).unwrap()
}

pub fn obj(source: &str) -> Object {
    match json(source) {
        Value::Object(ref object) => object.clone(),
        other => panic!("not an object: {other:?}"),
    }
}

pub fn get<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value
        .as_object()
        .and_then(|o| o.get(name))
        // A recorded `undefined` is an object that says so.
        .filter(|v| {
            !matches!(v, Value::Undefined) && v.as_object().is_none_or(|o| o.get("$js").is_none())
        })
}

pub fn get_str(value: &Value, name: &str) -> Option<String> {
    match get(value, name) {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn get_js(value: &Value, name: &str) -> Option<JsString> {
    match get(value, name) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn get_num(value: &Value, name: &str) -> Option<f64> {
    match get(value, name) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

pub fn get_bool(value: &Value, name: &str) -> bool {
    matches!(get(value, name), Some(Value::Bool(true)))
}

pub fn items<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    match get(value, name) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// A fake vault: a method is there when its member of the spec is.
pub struct FakeVault {
    pub spec: Value,
    pub root: String,
    pub log: Log,
}

/// Logs the call, takes the turns of `delay`, and rejects with `err`.
async fn answer(log: Log, id: String, call: Vec<Value>, how: Value) -> Result<Value, AppError> {
    let name = call.first().cloned().unwrap_or(Value::Null);
    log.borrow_mut().push(array(call));
    if let Some(delay) = get_num(&how, "delay") {
        for _ in 0..delay as usize {
            yield_now().await;
        }
        log.borrow_mut()
            .push(array(vec![text("done"), text(&id), name]));
    }
    match get_str(&how, "err") {
        Some(err) => Err(AppError::new(err)),
        None => Ok(how),
    }
}

impl FakeVault {
    pub fn new(spec: Value, root: impl Into<String>, log: &Log) -> Rc<Self> {
        Rc::new(Self {
            spec,
            root: root.into(),
            log: Rc::clone(log),
        })
    }

    fn how(&self, member: &str) -> Option<Value> {
        get(&self.spec, member).cloned()
    }

    fn call(
        &self,
        name: &str,
        arguments: Vec<Value>,
        how: Value,
    ) -> impl Future<Output = Result<Value, AppError>> + use<> {
        let id = self.id();
        let mut call = vec![text(name), text(&id)];
        call.extend(arguments);
        answer(Rc::clone(&self.log), id, call, how)
    }

    /// A method that is `async` and awaits its answer: one turn more than the answer itself.
    fn awaited<T: 'static>(
        &self,
        name: &str,
        arguments: Vec<Value>,
        how: Value,
        then: impl FnOnce(Value) -> T + 'static,
    ) -> LocalFuture<'static, Result<T, AppError>> {
        let call = self.call(name, arguments, how);
        Box::pin(async move { Ok(then(start(call).await?)) })
    }
}

fn query_value(q: &VaultQuery) -> Value {
    let number = |n: Option<f64>| n.map_or(Value::Undefined, Value::Number);
    object(vec![
        ("text", Value::String(q.text.clone())),
        ("topK", number(q.top_k)),
        ("budgetTokens", number(q.budget_tokens)),
        (
            "langFilter",
            q.lang_filter.as_ref().map_or(Value::Undefined, |all| {
                array(all.iter().map(|l| Value::String(l.clone())).collect())
            }),
        ),
        (
            "pathGlob",
            q.path_glob.clone().map_or(Value::Undefined, Value::String),
        ),
        (
            "focusFiles",
            q.focus_files.as_ref().map_or(Value::Undefined, |all| {
                array(all.iter().map(|f| Value::String(f.clone())).collect())
            }),
        ),
    ])
}

fn hit(value: &Value) -> VaultHit {
    VaultHit {
        chunk: VaultChunk {
            chunk_id: String::new(),
            path: get_str(value, "path").unwrap(),
            start_line: get_num(value, "startLine").unwrap_or(1.0),
            end_line: get_num(value, "endLine").unwrap_or(2.0),
            content: get_js(value, "content").unwrap_or_else(|| "".into()),
            token_count: get_num(value, "tokenCount").unwrap_or(f64::NAN),
        },
        scores: VaultHitScores {
            fts: get_num(value, "fts"),
            hnsw: get_num(value, "hnsw"),
            rrf: get_num(value, "rrf").unwrap_or(0.0),
        },
    }
}

fn written(how: Value) -> VaultNoteWriteResult {
    VaultNoteWriteResult {
        reindexed: get_bool(&how, "reindexed"),
        reindex_error: get_str(&how, "reindexError"),
    }
}

#[async_trait::async_trait(?Send)]
impl IVault for FakeVault {
    fn id(&self) -> VaultId {
        get_str(&self.spec, "id").unwrap()
    }

    fn kind(&self) -> VaultKind {
        match get_str(&self.spec, "kind").unwrap().as_str() {
            "framework" => VaultKind::Framework,
            "unity-project" => VaultKind::UnityProject,
            "self" => VaultKind::Self_,
            "obsidian" => VaultKind::Obsidian,
            "knowledge" => VaultKind::Knowledge,
            other => panic!("no kind {other}"),
        }
    }

    fn root_path(&self) -> String {
        self.root.clone()
    }

    async fn init(&self) -> Result<(), AppError> {
        let how = self.how("init").unwrap_or_else(|| object(Vec::new()));
        start(self.call("init", Vec::new(), how)).await?;
        Ok(())
    }

    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        let how = self.how("sync").unwrap_or_else(|| object(Vec::new()));
        let how = self.call("sync", Vec::new(), how).await?;
        Ok(VaultSyncResult {
            changed: get_num(&how, "changed").unwrap_or(f64::NAN),
            failed: get_num(&how, "failed").unwrap_or(0.0),
            duration_ms: get_num(&how, "durationMs").unwrap_or(f64::NAN),
            canvas: None,
        })
    }

    async fn query(&self, q: VaultQuery) -> Result<VaultQueryResult, AppError> {
        let how = self.how("query").unwrap_or_else(|| object(Vec::new()));
        let how = start(self.call("query", vec![query_value(&q)], how)).await?;
        Ok(VaultQueryResult {
            hits: items(&how, "hits").iter().map(hit).collect(),
            budget_used: 0.0,
            truncated: get_bool(&how, "truncated"),
        })
    }

    async fn stats(&self) -> Result<VaultStats, AppError> {
        let how = self.how("stats").unwrap_or_else(|| object(Vec::new()));
        let how = self.call("stats", Vec::new(), how).await?;
        Ok(VaultStats {
            file_count: get_num(&how, "fileCount").unwrap_or(f64::NAN),
            symbol_count: 0.0,
            chunk_count: get_num(&how, "chunkCount").unwrap_or(f64::NAN),
            last_indexed_at: None,
            db_bytes: get_num(&how, "dbBytes").unwrap_or(f64::NAN),
        })
    }

    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(Vec::new())
    }

    async fn read_file(&self, _path: &str) -> Result<String, AppError> {
        Err(AppError::new("not read"))
    }

    fn on_update(&self, _listener: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }

    fn start_watch(
        &self,
        _debounce_ms: Option<f64>,
    ) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        let how = self.how("startWatch")?;
        Some(self.awaited("startWatch", Vec::new(), how, |_| ()))
    }

    fn read_canvas(&self) -> Option<LocalFuture<'_, Result<Value, AppError>>> {
        let how = self.how("canvas")?;
        Some(self.awaited("readCanvas", Vec::new(), how, |how| {
            get(&how, "value").cloned().unwrap_or(Value::Undefined)
        }))
    }

    fn write_file<'a>(
        &'a self,
        at: &'a str,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        let how = self.how("write")?;
        let call = self.call(
            "writeFile",
            vec![text(at), Value::String(content.clone())],
            how,
        );
        let target = path::join(&[&self.root, at]);
        let body = content.to_string_lossy();
        Some(Box::pin(async move {
            start(call).await?;
            fs::create_dir_all(path::dirname(&target)).unwrap();
            fs::write(&target, body).unwrap();
            Ok(())
        }))
    }

    fn reindex_file(&self, at: String) -> Option<LocalFuture<'static, Result<bool, AppError>>> {
        let how = self.how("reindex")?;
        Some(self.awaited("reindexFile", vec![text(at)], how, |_| true))
    }

    fn regenerate_canvas(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        let how = self.how("regen")?;
        Some(self.awaited("regenerateCanvas", Vec::new(), how, |_| ()))
    }

    fn append_note<'a>(
        &'a self,
        at: &'a str,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<VaultNoteWriteResult, AppError>>> {
        let how = self.how("append")?;
        let arguments = vec![text(at), Value::String(content.clone())];
        Some(self.awaited("appendNote", arguments, how, written))
    }

    fn append_to_heading<'a>(
        &'a self,
        at: &'a str,
        heading: &'a JsString,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<VaultNoteWriteResult, AppError>>> {
        let how = self.how("append")?;
        let arguments = vec![
            text(at),
            Value::String(heading.clone()),
            Value::String(content.clone()),
        ];
        Some(self.awaited("appendToHeading", arguments, how, written))
    }

    fn search_obsidian<'a>(
        &'a self,
        query: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<Value, AppError>>> {
        let how = self.how("search")?;
        let arguments = vec![Value::String(query.clone())];
        Some(self.awaited("searchObsidian", arguments, how, |how| {
            get(&how, "value").cloned().unwrap_or(Value::Undefined)
        }))
    }
}

/// The registry as the tools see it through the context, each question logged.
pub struct Logged {
    pub registry: VaultRegistry,
    pub log: Log,
}

impl Logged {
    fn note(&self, entry: Vec<Value>) {
        self.log.borrow_mut().push(array(entry));
    }
}

#[async_trait::async_trait(?Send)]
impl VaultDirectory for Logged {
    fn get_init_state(&self, id: String) -> Result<Option<VaultInitState>, AppError> {
        self.note(vec![text("getInitState"), text(&id)]);
        self.registry.get_init_state(id)
    }

    fn resolve(&self, requested: String) -> Result<Option<Rc<dyn IVault>>, AppError> {
        self.note(vec![text("resolve"), text(&requested)]);
        VaultDirectory::resolve(&self.registry, requested)
    }

    fn ids(&self) -> Result<Vec<String>, AppError> {
        self.note(vec![text("ids")]);
        self.registry.ids()
    }

    fn list(&self) -> Result<Vec<Rc<dyn IVault>>, AppError> {
        self.note(vec![text("list")]);
        self.registry.list()
    }

    fn resolve_vault_for_path(
        &self,
        at: String,
        cwd: Option<String>,
    ) -> Result<Option<Rc<dyn IVault>>, AppError> {
        self.note(vec![
            text("resolveVaultForPath"),
            text(&at),
            cwd.as_ref().map_or(Value::Undefined, text),
        ]);
        self.registry.resolve_vault_for_path(at, cwd)
    }
}

pub fn tool(name: &str, registry: &VaultRegistry) -> Rc<dyn ITool> {
    let registry = registry.clone();
    match name {
        "vault_graph_explore" => Rc::new(VaultGraphExploreTool::new()),
        "vault_init" => Rc::new(VaultInitTool::new(registry)),
        "vault_search" => Rc::new(VaultSearchTool::new()),
        "vault_status" => Rc::new(VaultStatusTool::new(registry)),
        "vault_sync" => Rc::new(VaultSyncTool::new(registry)),
        "vault_write_note" => Rc::new(VaultWriteNoteTool::new()),
        "obsidian_append" => Rc::new(ObsidianAppendTool::new(registry)),
        "obsidian_search" => Rc::new(ObsidianSearchTool::new(registry)),
        other => panic!("no tool {other}"),
    }
}

/// `{ name, description, schema }`.
pub fn describe(name: &str) -> Value {
    let tool = tool(name, &VaultRegistry::new());
    object(vec![
        ("name", text(tool.name())),
        ("description", text(tool.description())),
        ("schema", Value::Object(tool.input_schema())),
    ])
}

struct Factory {
    spec: Value,
    places: Places,
    log: Log,
}

impl VaultFactory for Factory {
    fn create_vault(
        &self,
        root_path: String,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        let (spec, log) = (self.spec.clone(), Rc::clone(&self.log));
        Box::pin(async move {
            log.borrow_mut()
                .push(array(vec![text("createVault"), text(&root_path)]));
            if let Some(err) = get_str(&spec, "err") {
                return Err(AppError::new(err));
            }
            let vault = get(&spec, "vault").cloned().unwrap();
            Ok(FakeVault::new(vault, root_path, &log) as Rc<dyn IVault>)
        })
    }

    fn allowed_root_paths(&self) -> Option<Vec<String>> {
        match &self.places.unmask(get(&self.spec, "allowed")?) {
            Value::Array(all) => Some(
                all.iter()
                    .map(|v| match v {
                        Value::String(s) => s.to_string_lossy(),
                        other => panic!("{other:?}"),
                    })
                    .collect(),
            ),
            other => panic!("{other:?}"),
        }
    }
}

/// `$T` is the project, `$B` the folder it lies in.
#[derive(Clone)]
pub struct Places {
    pub root: String,
    pub base: String,
}

impl Places {
    pub fn here(&self, s: &str) -> String {
        s.replace("$T", &self.root).replace("$B", &self.base)
    }

    fn mapped(&self, value: &Value, change: &dyn Fn(&str) -> String) -> Value {
        match value {
            Value::String(s) => Value::String(match s.to_utf8() {
                Some(s) => JsString::from(change(&s).as_str()),
                None => s.clone(),
            }),
            Value::Array(all) => array(all.iter().map(|v| self.mapped(v, change)).collect()),
            Value::Object(all) => {
                let mut out = Object::new();
                for (k, v) in all.iter() {
                    out.insert(k.clone(), self.mapped(v, change));
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }

    pub fn unmask(&self, value: &Value) -> Value {
        self.mapped(value, &|s| self.here(s))
    }

    pub fn mask(&self, value: &Value) -> Value {
        self.mapped(value, &|s| {
            s.replace(&self.root, "$T").replace(&self.base, "$B")
        })
    }
}

/// A temporary folder `$B` holding the project `$T`, both named by their real paths.
pub fn places() -> (TempDir, Places) {
    let dir = TempDir::new().unwrap();
    let base = fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let root = format!("{base}/p");
    fs::create_dir(&root).unwrap();
    (dir, Places { root, base })
}

pub fn build(places: &Places, entries: &[Value]) {
    for entry in entries {
        let at = path::join(&[&places.root, &get_str(entry, "path").unwrap()]);
        fs::create_dir_all(path::dirname(&at)).unwrap();
        if get_bool(entry, "dir") {
            fs::create_dir_all(&at).unwrap();
        } else if let Some(link) = get_str(entry, "link") {
            #[cfg(unix)]
            std::os::unix::fs::symlink(places.here(&link), &at).unwrap();
        } else {
            fs::write(&at, get_str(entry, "text").unwrap_or_default()).unwrap();
        }
    }
}

/// Every path under `dir`, in code-unit order, with what a file holds.
fn tree(root: &str, under: &str, out: &mut Vec<Value>) {
    let mut names: Vec<String> = fs::read_dir(path::join(&[root, under]))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    for name in names {
        let rel = if under.is_empty() {
            name
        } else {
            format!("{under}/{name}")
        };
        let at = path::join(&[root, &rel]);
        let info = fs::symlink_metadata(&at).unwrap();
        if info.is_symlink() {
            out.push(array(vec![text(&rel), text("link")]));
        } else if info.is_dir() {
            out.push(array(vec![text(&rel), text("dir")]));
            tree(root, &rel, out);
        } else {
            let body = String::from_utf8_lossy(&fs::read(&at).unwrap()).into_owned();
            out.push(array(vec![text(&rel), text(body)]));
        }
    }
}

pub fn result_value(result: ToolExecutionResult) -> Value {
    let metadata = result.metadata.map_or(Value::Undefined, |m| {
        let number = |n: Option<f64>| n.map_or(Value::Undefined, Value::Number);
        let mut all = vec![
            ("executionTimeMs", number(m.execution_time_ms)),
            ("itemsAffected", number(m.items_affected)),
        ];
        let extra: Vec<(String, Value)> = m
            .extra
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect();
        all.extend(extra.iter().map(|(k, v)| (k.as_str(), v.clone())));
        object(all)
    });
    object(vec![
        ("content", Value::String(result.content)),
        (
            "isError",
            result.is_error.map_or(Value::Undefined, Value::Bool),
        ),
        ("metadata", metadata),
    ])
}

async fn turns(n: usize) {
    for _ in 0..n {
        yield_now().await;
    }
}

/// The logger's ring is the process's: one scenario at a time reads what it added.
static WARNINGS: Mutex<()> = Mutex::new(());

fn keep_warnings() {
    static LOG: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    LOG.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        sb_log::create_logger("warn", &format!("{}/test.log", dir.path())).unwrap();
        dir
    });
}

/// One recorded case, run on the port.
pub fn run(scenario: Value) -> Value {
    let _serial = WARNINGS.lock().unwrap_or_else(PoisonError::into_inner);
    keep_warnings();
    let before = sb_log::get_log_ring_buffer();
    let (_dir, places) = places();
    build(&places, items(&scenario, "files"));
    let mut outcome = {
        let (places, scenario) = (places.clone(), scenario.clone());
        sb_rt::run(async move { call(places, scenario).await }).unwrap()
    };
    let after = sb_log::get_log_ring_buffer();
    // The ring drops its oldest entries once full, so the new ones are found by what was last.
    let from = before
        .last()
        .and_then(|last| after.iter().rposition(|entry| entry == last))
        .map_or(0, |at| at + 1);
    let warns = after
        .iter()
        .skip(from)
        .map(|entry| {
            array(vec![
                Value::String(entry.message.clone()),
                entry.meta.clone().map_or(Value::Undefined, Value::Object),
            ])
        })
        .collect();
    if let Value::Object(ref mut object) = outcome {
        object.insert("warns", places.mask(&array(warns)));
    }
    outcome
}

async fn call(places: Places, scenario: Value) -> Value {
    sb_rt::use_virtual_time();
    let log: Log = Rc::default();
    let registry = VaultRegistry::new();
    for spec in items(&scenario, "vaults") {
        let root = places.here(&get_str(spec, "root").unwrap());
        let name = get_str(spec, "name");
        registry
            .register(FakeVault::new(spec.clone(), root, &log), name.as_deref())
            .unwrap();
    }
    if let Some(Value::Object(states)) = get(&scenario, "states") {
        for (id, state) in states.iter() {
            let Value::String(state) = state else {
                panic!("a state")
            };
            let init: Task<Result<(), AppError>> = Task::pending();
            match state.to_string_lossy().as_str() {
                "indexing" => {}
                "ready" => init.settle(Ok(())),
                error => init.settle(Err(AppError::new(places.here(error)))),
            }
            let vault = registry.get(&id.to_string_lossy()).unwrap();
            registry.track_init(&vault, init);
        }
    }
    if let Some(factory) = get(&scenario, "factory") {
        registry.set_factory(Rc::new(Factory {
            spec: factory.clone(),
            places: places.clone(),
            log: Rc::clone(&log),
        }));
    }
    turns(4).await;

    let empty = object(Vec::new());
    let c = get(&scenario, "context").unwrap_or(&empty);
    let project = places.here(&get_str(c, "project").unwrap_or_else(|| "$T".to_owned()));
    let directory: Rc<dyn VaultDirectory> = Rc::new(Logged {
        registry: registry.clone(),
        log: Rc::clone(&log),
    });
    let context = ToolContext {
        project_path: project.clone(),
        source_project_path: get_str(c, "source").map(|s| places.here(&s)),
        working_directory: project,
        read_only: get_bool(c, "readOnly"),
        vault_registry: (!get_bool(c, "noRegistry")).then_some(directory),
        ..ToolContext::default()
    };
    let input = match places.unmask(get(&scenario, "input").unwrap()) {
        Value::Object(ref object) => object.clone(),
        other => panic!("{other:?}"),
    };
    let tool = tool(&get_str(&scenario, "tool").unwrap(), &registry);

    let over = Rc::new(Cell::new(false));
    let ticker = {
        let (over, log) = (Rc::clone(&over), Rc::clone(&log));
        let ticks = !matches!(get(&scenario, "ticks"), Some(Value::Bool(false)));
        start(async move {
            let mut turn = 0;
            while ticks && turn < 60 && !over.get() {
                yield_now().await;
                log.borrow_mut().push(text("-"));
                turn += 1;
            }
        })
    };
    let answered = start(async move { tool.execute(input, context).await }).await;
    over.set(true);
    ticker.await;
    turns(8).await;

    let ids = registry.registered_ids();
    let states = ids
        .iter()
        .filter_map(|id| {
            let state = registry.init_state(id)?;
            let mut entry = vec![text(id), text(state.status.as_str())];
            entry.extend(state.error.map(text));
            Some(array(entry))
        })
        .collect();
    let mut files = Vec::new();
    tree(&places.root, "", &mut files);
    let first = match answered {
        Ok(result) => ("result", result_value(result)),
        Err(error) => (
            "thrown",
            object(vec![
                ("name", text(&error.name)),
                ("message", text(&error.message)),
            ]),
        ),
    };
    let log = log.borrow().clone();
    places.mask(&object(vec![
        first,
        ("log", array(log)),
        ("warns", Value::Null),
        ("ids", array(ids.iter().map(text).collect())),
        ("states", array(states)),
        ("tree", array(files)),
    ]))
}

// -- what the named tests use --------------------------------------------

/// A registry of fake vaults, each spec a JSON object with `id`, `kind`, `root` and the methods
/// it has.
pub fn registry_of(specs: &[Value], log: &Log) -> VaultRegistry {
    let registry = VaultRegistry::new();
    for spec in specs {
        let root = get_str(spec, "root").unwrap();
        let name = get_str(spec, "name");
        registry
            .register(FakeVault::new(spec.clone(), root, log), name.as_deref())
            .unwrap();
    }
    registry
}

/// A vault spec: `id`, `kind`, `root` and `methods`, the inside of a JSON object.
pub fn spec(id: &str, kind: &str, root: &str, methods: &str) -> Value {
    let Value::Object(ref parsed) = json(&format!("{{{methods}}}")) else {
        panic!("not methods: {methods}")
    };
    let mut all = parsed.clone();
    all.insert("id", text(id));
    all.insert("kind", text(kind));
    all.insert("root", text(root));
    Value::Object(all)
}

pub fn context_of(registry: &VaultRegistry, project: &str, source: Option<&str>) -> ToolContext {
    ToolContext {
        project_path: project.to_owned(),
        source_project_path: source.map(str::to_owned),
        working_directory: project.to_owned(),
        vault_registry: Some(Rc::new(registry.clone())),
        ..ToolContext::default()
    }
}

/// One call from inside `sb_rt::run`.
pub async fn execute(
    name: &str,
    registry: &VaultRegistry,
    input: &str,
    context: ToolContext,
) -> ToolExecutionResult {
    let (tool, input) = (tool(name, registry), obj(input));
    start(async move { tool.execute(input, context).await })
        .await
        .unwrap()
}

pub fn content(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

pub fn is_error(result: &ToolExecutionResult) -> bool {
    result.is_error == Some(true)
}

/// The ids of the vaults whose method `name` was called, in order.
pub fn called(log: &Log, name: &str) -> Vec<String> {
    log.borrow()
        .iter()
        .filter_map(|entry| match entry {
            Value::Array(all) => match all.as_slice() {
                [Value::String(method), Value::String(id), ..]
                    if method.to_string_lossy() == name =>
                {
                    Some(id.to_string_lossy())
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

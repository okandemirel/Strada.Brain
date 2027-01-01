//! Replays `fixtures/sb-web/W10-WEB2/cases.json`: the original's answers to a route probe over
//! invented stores, the frames of its monitor bridge for a scripted goal run, and its canvas rows.
//! Clock values are masked on both sides; every other byte of a body must match.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_web2_vault_support/mod.rs"]
mod vault_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::TempDir;
use common::web::http;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::*;
use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_contracts::vault::vault_interface::*;
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::triggers::webhook_trigger::WebhookRateLimiter;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::history::project_history::get_project_history_store;
use sb_retrieval::vault::fts_query::VaultQueryError;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_sqlite::Db;
use sb_testkit::test_helpers::{ResponseOverrides, create_mock_provider};
use sb_web::dashboard::canvas_routes::handle_canvas_route;
use sb_web::dashboard::canvas_storage::{CanvasSave, CanvasStorage};
use sb_web::dashboard::monitor_bridge::MonitorBridge;
use sb_web::dashboard::monitor_lifecycle::MonitorLifecycle;
use sb_web::dashboard::monitor_routes::{
    MonitorActivityEntry, MonitorActivityLog, MonitorTaskManager, MonitorTaskRecord,
    handle_monitor_route,
};
use sb_web::dashboard::project_history_routes::handle_project_history_routes;
use sb_web::dashboard::server_types::RouteContext;
use sb_web::dashboard::server_vault_routes::{VaultFactory, handle_vault_routes};
use sb_web::dashboard::test_hooks::serve;
use sb_web::dashboard::workspace_routes::handle_workspace_route;

struct Identities {
    broken: bool,
}

impl Identities {
    fn checked(&self) -> Result<(), AppError> {
        if self.broken {
            let mut error = AppError::new("identity database is locked");
            error.name = "Error".to_owned();
            return Err(error);
        }
        Ok(())
    }
}

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, id: &str, token: &str) -> Result<bool, AppError> {
        self.checked()?;
        Ok(matches!(
            (id, token),
            ("p-owner", "t-owner") | ("p-guest", "t-guest")
        ))
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        self.checked()?;
        Ok(Some("p-owner".to_owned()))
    }
    fn has(&self, id: &str) -> Result<bool, AppError> {
        self.checked()?;
        Ok(matches!(id, "p-owner" | "p-guest"))
    }
    fn count(&self) -> Result<f64, AppError> {
        self.checked()?;
        Ok(2.0)
    }
}

struct FakeVault {
    id: String,
    kind: VaultKind,
    full: bool,
    fault: Fault,
}

/// What the recorder's two failing vaults do.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// Every call fails.
    Down,
    /// A query is refused, and no symbol is found.
    Refuses,
}

impl FakeVault {
    fn up(&self) -> Result<(), AppError> {
        match self.fault {
            Fault::Down => Err(AppError::new("vault is down")),
            _ => Ok(()),
        }
    }
}

fn symbol() -> VaultSymbol {
    VaultSymbol {
        symbol_id: "ts::a.ts::f".into(),
        path: "a.ts".into(),
        kind: SymbolKind::from("function"),
        name: "f".into(),
        display: "f()".into(),
        start_line: 1.0,
        end_line: 1.0,
        doc: None,
    }
}

fn edge() -> VaultEdge {
    VaultEdge {
        from_symbol: "ts::a.ts::g".into(),
        to_symbol: "ts::a.ts::f".into(),
        kind: EdgeKind::from("calls"),
        at_line: 3.0,
        resolved: Some(VaultEdgeResolved::from("exact")),
    }
}

/// `JSON.stringify(q)` of the query the route hands the vault.
fn described(q: &VaultQuery) -> String {
    let mut out = json::Object::new();
    out.insert("text", Value::from(q.text.clone()));
    out.insert("topK", Value::Number(q.top_k.unwrap()));
    if let Some(budget) = q.budget_tokens {
        out.insert("budgetTokens", Value::Number(budget));
    }
    if let Some(langs) = &q.lang_filter {
        let langs = langs.iter().map(|l| Value::from(l.as_str())).collect();
        out.insert("langFilter", Value::Array(langs));
    }
    if let Some(glob) = &q.path_glob {
        out.insert("pathGlob", Value::from(glob.clone()));
    }
    if let Some(files) = &q.focus_files {
        let files = files.iter().map(|f| Value::from(f.as_str())).collect();
        out.insert("focusFiles", Value::Array(files));
    }
    json::stringify(&Value::Object(out)).unwrap()
}

#[async_trait::async_trait(?Send)]
impl IVault for FakeVault {
    fn id(&self) -> VaultId {
        self.id.clone()
    }
    fn kind(&self) -> VaultKind {
        self.kind
    }
    fn root_path(&self) -> String {
        format!("/invented/{}", self.id.replace(':', "-"))
    }
    async fn init(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        self.up()?;
        Ok(VaultSyncResult {
            changed: 2.0,
            failed: 0.0,
            duration_ms: 7.0,
            canvas: Some(VaultCanvasStatus {
                ok: false,
                error: Some("/secret/path".into()),
            }),
        })
    }
    async fn query(&self, q: VaultQuery) -> Result<VaultQueryResult, AppError> {
        self.up()?;
        if self.fault == Fault::Refuses {
            let mut error = AppError::new("the query is not usable");
            error.name = VaultQueryError::NAME.to_owned();
            return Err(error);
        }
        Ok(VaultQueryResult {
            hits: vec![VaultHit {
                chunk: VaultChunk {
                    chunk_id: "c1".into(),
                    path: "a.ts".into(),
                    start_line: 1.0,
                    end_line: 2.0,
                    content: described(&q).into(),
                    token_count: 3.0,
                },
                scores: VaultHitScores {
                    fts: Some(0.5),
                    hnsw: None,
                    rrf: 0.25,
                },
            }],
            budget_used: 3.0,
            truncated: false,
        })
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        self.up()?;
        Ok(VaultStats {
            file_count: 1.0,
            symbol_count: 2.0,
            chunk_count: 3.0,
            last_indexed_at: None,
            db_bytes: 4096.0,
        })
    }
    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(vec![VaultFile {
            path: "a.ts".into(),
            blob_hash: "h".into(),
            mtime_ms: 1.0,
            size: 2.0,
            lang: VaultFileLang::from("typescript"),
            kind: VaultFileKind::from("source"),
            indexed_at: 3.0,
        }])
    }
    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        self.up()?;
        if path == "missing" {
            return Err(AppError::new("no"));
        }
        Ok("const x = 1; // \u{1F600}\n".to_owned())
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }
    fn find_callers<'a>(
        &'a self,
        _: &'a str,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultEdge>, AppError>>> {
        (self.full || self.fault == Fault::Down)
            .then(|| Box::pin(async { self.up().map(|()| vec![edge()]) }) as LocalFuture<'a, _>)
    }
    fn find_symbols_by_name<'a>(
        &'a self,
        _: &'a str,
        _: Option<f64>,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultSymbol>, AppError>>> {
        (self.full || self.fault != Fault::None).then(|| {
            Box::pin(async {
                self.up()?;
                Ok(match self.fault {
                    Fault::Refuses => Vec::new(),
                    _ => vec![symbol()],
                })
            }) as LocalFuture<'a, _>
        })
    }
    fn list_backlinks<'a>(
        &'a self,
        _: &'a str,
    ) -> Option<LocalFuture<'a, Result<VaultBacklinks, AppError>>> {
        (self.full || self.fault == Fault::Down).then(|| {
            Box::pin(async {
                self.up()?;
                Ok(VaultBacklinks {
                    wikilinks: vec![VaultWikilink {
                        from_note: "n.md".into(),
                        target: "a.ts".into(),
                        resolved: true,
                        original_target: Some(None),
                    }],
                    callers: vec![edge()],
                })
            }) as LocalFuture<'a, _>
        })
    }
    fn read_canvas(&self) -> Option<LocalFuture<'_, Result<Value, AppError>>> {
        (self.full || self.fault == Fault::Down).then(|| {
            Box::pin(async {
                self.up()?;
                Ok(json::parse(r#"{"nodes":[{"id":"n"}],"edges":[]}"#).unwrap())
            }) as LocalFuture<'_, _>
        })
    }
    fn regenerate_canvas(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        (self.full || self.fault == Fault::Down)
            .then(|| Box::pin(async { self.up() }) as LocalFuture<'_, _>)
    }
}

struct Factory {
    down: bool,
}

impl VaultFactory for Factory {
    fn create(
        &self,
        id: String,
        _: String,
        _: &'static str,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        let down = self.down;
        Box::pin(async move {
            if down {
                return Err(AppError::new("no maker"));
            }
            Ok(Rc::new(FakeVault {
                id,
                kind: VaultKind::Framework,
                full: false,
                fault: Fault::None,
            }) as Rc<dyn IVault>)
        })
    }
}

struct Tasks;

impl MonitorTaskManager for Tasks {
    fn list_all_active_tasks(&self) -> Result<Vec<MonitorTaskRecord>, AppError> {
        let task = |id: &str, chat: &str, channel: &str, user: Option<&str>, title: &str| {
            MonitorTaskRecord {
                id: id.into(),
                chat_id: chat.into(),
                channel_type: channel.into(),
                user_id: user.map(str::to_owned),
                title: title.into(),
                status: String::new(),
                created_at: 0.0,
                updated_at: 0.0,
                completed_at: None,
                result: None,
                error: None,
            }
        };
        let owner = MonitorTaskRecord {
            status: "executing".into(),
            created_at: 1000.0,
            updated_at: 2000.0,
            ..task(
                "task-owner",
                "chat-owner",
                "web",
                Some("p-owner"),
                "the owner's run",
            )
        };
        let guest = MonitorTaskRecord {
            status: "paused".into(),
            created_at: 1500.0,
            updated_at: 2500.0,
            completed_at: Some(2600.0),
            result: Some("r".into()),
            error: Some("e".into()),
            ..task(
                "task-guest",
                "chat-guest",
                "web",
                Some("p-guest"),
                &"x".repeat(120),
            )
        };
        let daemon = MonitorTaskRecord {
            status: "pending".into(),
            created_at: 500.0,
            updated_at: 600.0,
            ..task("task-daemon", "daemon", "daemon", None, "nightly")
        };
        Ok(vec![owner, guest, daemon])
    }
}

fn goal_tree(root: &str, session: &str, task: &str, created: f64) -> GoalTree {
    let node =
        |id: String, parent: Option<String>, task: &str, status, deps: Vec<String>, depth: f64| {
            GoalNode {
                id,
                parent_id: parent,
                task: task.into(),
                depends_on: deps,
                depth,
                status,
                result: None,
                error: None,
                created_at: 1000.0 + depth,
                updated_at: 2000.0,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            }
        };
    let top = node(root.into(), None, task, GoalStatus::Executing, vec![], 0.0);
    let a = GoalNode {
        started_at: Some(1100.0),
        completed_at: Some(1900.0),
        result: Some("done".into()),
        ..node(
            format!("{root}-a"),
            Some(root.into()),
            "first step",
            GoalStatus::Completed,
            vec![],
            1.0,
        )
    };
    let b = GoalNode {
        error: Some("boom".into()),
        ..node(
            format!("{root}-b"),
            Some(root.into()),
            "second step",
            GoalStatus::Failed,
            vec![format!("{root}-a")],
            1.0,
        )
    };
    GoalTree {
        root_id: root.into(),
        session_id: session.into(),
        task_description: task.into(),
        nodes: [top, a, b].into_iter().map(|n| (n.id.clone(), n)).collect(),
        created_at: created,
        plan_summary: None,
    }
}

/// Replaces what follows the clock: millisecond counts of now, and ISO times.
fn masked(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
    let mut out = String::new();
    let mut ids: Vec<String> = Vec::new();
    let mut at = 0;
    let hex = |at: usize| chars.get(at).is_some_and(char::is_ascii_hexdigit);
    while at < chars.len() {
        let uuid = "hhhhhhhh-hhhh-hhhh-hhhh-hhhhhhhhhhhh";
        if uuid.chars().enumerate().all(|(i, p)| match p {
            'h' => hex(at + i),
            p => chars.get(at + i) == Some(&p),
        }) {
            let id: String = chars[at..at + uuid.len()].iter().collect();
            let number = ids.iter().position(|seen| *seen == id).unwrap_or_else(|| {
                ids.push(id);
                ids.len() - 1
            });
            out.push_str(&format!("<uuid {number}>"));
            at += uuid.len();
            continue;
        }
        let iso = "dddd-dd-ddTdd:dd:dd.dddZ";
        if iso.chars().enumerate().all(|(i, p)| match p {
            'd' => digit(at + i),
            p => chars.get(at + i) == Some(&p),
        }) {
            out.push_str("<iso>");
            at += iso.len();
            continue;
        }
        if digit(at) {
            let run = (at..chars.len()).take_while(|i| digit(*i)).count();
            let number: String = chars[at..at + run].iter().collect();
            if run == 13 && number.as_str() > "1700000000000" {
                out.push_str("<ms>");
            } else {
                out.push_str(&number);
            }
            at += run;
            continue;
        }
        out.push(chars[at]);
        at += 1;
    }
    out
}

fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key)
}

fn text(value: &Value, key: &str) -> Option<String> {
    member(value, key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match member(value, key) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

fn fixture() -> Value {
    let path = format!(
        "{}/../../fixtures/sb-web/W10-WEB2/cases.json",
        env!("CARGO_MANIFEST_DIR")
    );
    json::parse(&sb_replay::read_to_string(path).unwrap()).unwrap()
}

fn project(root: &TempDir) -> String {
    use sb_log::node_fs::symlink;
    let project = root.join("proj");
    let at = |name: &str| format!("{project}/{name}");
    std::fs::create_dir_all(at("sub")).unwrap();
    std::fs::create_dir_all(at("node_modules")).unwrap();
    for (name, content) in [
        ("a.ts", "const x = 1;\n"),
        ("Zeta.txt", "z\n"),
        ("alpha.txt", "a\u{e9}\u{1F600}\n"),
        ("sub/b.md", "# b\n"),
        (".env", "SECRET=1\n"),
        ("node_modules/x.js", "1\n"),
    ] {
        std::fs::write(at(name), content).unwrap();
    }
    std::fs::write(at("big.bin"), vec![b'a'; 1_048_577]).unwrap();
    std::fs::create_dir(root.join("outside")).unwrap();
    std::fs::write(format!("{}/o.txt", root.join("outside")), "o\n").unwrap();
    symlink(&root.join("outside"), &at("out")).unwrap();
    symlink(&at(".env"), &at("innocent.txt")).unwrap();
    project
}

struct Stores {
    project: String,
    goals: Rc<GoalStorage>,
    tasks: Rc<dyn MonitorTaskManager>,
    activity: Rc<MonitorActivityLog>,
    canvas: Rc<CanvasStorage>,
    daemon: Rc<DaemonStorage>,
    registry: VaultRegistry,
    goals_down: Rc<GoalStorage>,
    canvas_down: Rc<CanvasStorage>,
    daemon_down: Rc<DaemonStorage>,
}

/// Takes the tables from under an open store, as the recorder does.
fn drop_tables(file: &str, tables: &[&str]) {
    let db = Db::spawn().unwrap();
    let handle = db.open(file).unwrap();
    let sql: String = std::iter::once("PRAGMA foreign_keys = OFF;".to_owned())
        .chain(tables.iter().map(|t| format!("DROP TABLE {t};")))
        .collect();
    db.with(&handle, move |c| sb_sqlite::exec(c, &sql)).unwrap();
    db.close(&handle).unwrap();
}

fn stores(root: &TempDir) -> Stores {
    let mut goals =
        GoalStorage::new(Db::spawn().unwrap(), root.join("goals.db")).with_strada_home(root.path());
    goals.initialize().unwrap();
    for tree in [
        goal_tree("goal_1_own", "p-owner", "owner work", 5000.0),
        goal_tree("goal_2_guest", "p-guest", "guest work \u{1F600}", 6000.0),
    ] {
        goals.upsert_tree(&tree, Some("executing")).unwrap();
    }

    let activity = MonitorActivityLog::default();
    let entry =
        |timestamp, action: &str, task: Option<&str>, detail: &str, origin: Option<&str>| {
            MonitorActivityEntry {
                task_id: task.map(str::to_owned),
                action: action.into(),
                tool: None,
                detail: detail.into(),
                timestamp,
                conversation_id: origin.map(str::to_owned),
            }
        };
    activity.push(entry(
        1000.0,
        "task_started",
        Some("task-owner"),
        "start",
        Some("p-owner"),
    ));
    activity.push(entry(
        1100.0,
        "review_result",
        Some("task-guest"),
        "looks good",
        Some("p-guest"),
    ));
    activity.push(entry(1200.0, "tick", None, "instance", None));

    let db = Db::spawn().unwrap();
    let handle = db.open(&root.join("canvas.db")).unwrap();
    let canvas = CanvasStorage::new(db, handle).unwrap();
    canvas
        .save(CanvasSave {
            id: "sess-bad".into(),
            session_id: "sess-bad".into(),
            user_id: Some("p-owner".into()),
            project_fingerprint: None,
            shapes: "not json".into(),
            connections: "[]".into(),
            viewport: None,
            version: None,
            created_at: Value::Number(1.0),
            updated_at: 1.0,
        })
        .unwrap();

    let daemon = Rc::new(DaemonStorage::new(
        Db::spawn().unwrap(),
        root.join("daemon.db"),
    ));
    daemon.initialize().unwrap();
    let history = get_project_history_store(&daemon);
    for record in [
        r#"{"id":"hist_decision_000000aaaa_0000aaaa","kind":"decision","projectId":"proj-1","summary":"owner decision","recordedAt":1000,"owner":{"scope":"user","profileId":"p-owner"}}"#,
        "{\"id\":\"hist_delivery_000000bbbb_0000bbbb\",\"kind\":\"delivery\",\"projectId\":\"proj-2\",\"summary\":\"shared delivery \u{1F600}\",\"recordedAt\":2000,\"owner\":{\"scope\":\"shared\"},\"version\":{\"commitSha\":\"abcdef1\"},\"payload\":{\"n\":1}}",
        r#"{"id":"hist_milestone_000000cccc_0000cccc","kind":"milestone","projectId":"proj-1","summary":"guest milestone","recordedAt":3000,"owner":{"scope":"user","profileId":"p-guest"}}"#,
    ] {
        history.record(&json::parse(record).unwrap()).unwrap();
    }

    let registry = VaultRegistry::new();
    for (id, kind, name, full) in [
        (
            "generic:11111111",
            VaultKind::Framework,
            Some("Named vault"),
            false,
        ),
        ("self:self", VaultKind::Self_, None, true),
    ] {
        let vault = FakeVault {
            id: id.into(),
            kind,
            full,
            fault: Fault::None,
        };
        registry.register(Rc::new(vault), name).unwrap();
    }
    for (id, fault) in [
        ("generic:22222222", Fault::Down),
        ("generic:33333333", Fault::Refuses),
    ] {
        let vault = FakeVault {
            id: id.into(),
            kind: VaultKind::Framework,
            full: false,
            fault,
        };
        registry.register(Rc::new(vault), None).unwrap();
    }

    let mut goals_down = GoalStorage::new(Db::spawn().unwrap(), root.join("goals-down.db"))
        .with_strada_home(root.path());
    goals_down.initialize().unwrap();
    drop_tables(&root.join("goals-down.db"), &["goal_nodes", "goal_trees"]);
    let db = Db::spawn().unwrap();
    let handle = db.open(&root.join("canvas-down.db")).unwrap();
    let canvas_down = CanvasStorage::new(db, handle).unwrap();
    drop_tables(&root.join("canvas-down.db"), &["canvas_states"]);
    let daemon_down = Rc::new(DaemonStorage::new(
        Db::spawn().unwrap(),
        root.join("daemon-down.db"),
    ));
    daemon_down.initialize().unwrap();
    get_project_history_store(&daemon_down);
    drop_tables(&root.join("daemon-down.db"), &["project_history"]);

    Stores {
        goals_down: Rc::new(goals_down),
        canvas_down: Rc::new(canvas_down),
        daemon_down,
        project: project(root),
        goals: Rc::new(goals),
        tasks: Rc::new(Tasks),
        activity: Rc::new(activity),
        canvas: Rc::new(canvas),
        daemon,
        registry,
    }
}

/// Sends one request and gives what comes back until the server closes.
async fn unanswered(
    port: u16,
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Vec<u8> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut head = format!(
        "{method} {url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let (mut read, mut write) = stream.into_split();
    let mut request = head.into_bytes();
    request.extend_from_slice(body);
    sb_rt::detach("request", async move {
        let _ = write.write_all(&request).await;
        sb_rt::sleep(60_000.0).await;
        drop(write);
        Ok(())
    });
    let mut data = Vec::new();
    let _ = read.read_to_end(&mut data).await;
    data
}

#[test]
fn the_route_probe_answers_as_the_original_does() {
    sb_rt::run(async {
        let _ = sb_log::logger::create_logger_with_console(
            "error",
            "/dev/null",
            Box::new(std::io::sink()),
        );
        let fixture = fixture();
        let root = TempDir::new("sb-web2-");
        let stores = Rc::new(stores(&root));
        let without = Rc::new(RefCell::new(String::new()));
        let handled = Rc::new(Cell::new(None::<bool>));
        let events: Rc<RefCell<Vec<Value>>> = Rc::default();
        let llm = Rc::new(Cell::new(false));

        let server = {
            let (stores, without, handled, events) = (
                stores.clone(),
                without.clone(),
                handled.clone(),
                events.clone(),
            );
            let llm = llm.clone();
            serve(Rc::new(move |exchange| {
                let off = without.borrow().clone();
                let kept = |name: &str| off != name;
                let bus: WorkspaceBus =
                    sb_rt::Bus::new(|error| panic!("{}", error.message), sb_rt::date_now);
                if kept("consumer") {
                    let events = events.clone();
                    let listener: sb_rt::BusListener<WorkspaceEvent> =
                        Rc::new(move |event: &WorkspaceEvent| {
                            events.borrow_mut().push(
                                sb_web::dashboard::workspace_event_json::payload_value(event),
                            );
                            sb_rt::Handled::Done(Ok(()))
                        });
                    bus.on("monitor:gate_response", &listener);
                }
                let mut ctx: RouteContext = vault_support::context();
                ctx.vault_registry = kept("registry").then(|| stores.registry.clone());
                ctx.vault_factory = kept("factory").then(|| {
                    let down = !kept("maker");
                    Rc::new(Factory { down }) as Rc<dyn VaultFactory>
                });
                let stores_up = kept("stores");
                ctx.daemon_storage = kept("daemon").then(|| match stores_up {
                    true => stores.daemon.clone(),
                    false => stores.daemon_down.clone(),
                });
                ctx.vault_search_rate_limiter =
                    (!kept("limit")).then(|| Rc::new(WebhookRateLimiter::new(0.0, 60_000.0)));
                ctx.llm_provider = llm.get().then(|| {
                    Rc::new(create_mock_provider(ResponseOverrides {
                        text: Some("a summary".into()),
                        ..ResponseOverrides::default()
                    })) as Rc<dyn IAIProvider>
                });
                let goals = if stores_up {
                    &stores.goals
                } else {
                    &stores.goals_down
                };
                let canvas = if stores_up {
                    &stores.canvas
                } else {
                    &stores.canvas_down
                };
                let url = exchange.req.url.clone();
                let method = exchange.req.method.clone();
                let taken = handle_vault_routes(&url, &method, &exchange, &ctx).unwrap()
                    || handle_monitor_route(
                        &url,
                        &method,
                        &exchange,
                        kept("goals").then_some(goals),
                        kept("tasks").then_some(&stores.tasks),
                        kept("bus").then_some(&bus),
                        &stores.activity,
                    )
                    .unwrap()
                    || handle_canvas_route(
                        &url,
                        &method,
                        &exchange,
                        kept("canvas").then_some(canvas),
                    )
                    || handle_project_history_routes(&url, &method, &exchange, &ctx)
                    || handle_workspace_route(
                        &url,
                        &method,
                        &exchange,
                        kept("root").then_some(stores.project.as_str()),
                    );
                handled.set(Some(taken));
                if !taken {
                    let _ = exchange.res.write_head(599, &[]);
                    exchange.res.end(b"");
                }
            }))
            .unwrap()
        };
        let port = server.port();

        let mut failures = Vec::new();
        for row in list(&fixture, "probe") {
            let name = text(row, "name").unwrap();
            let off = text(row, "without").unwrap_or_default();
            set_instance_identity_store(Some(Rc::new(Identities {
                broken: off == "identity",
            })));
            without.replace(off);
            llm.set(text(row, "who").as_deref() == Some("llm"));
            handled.set(None);
            events.borrow_mut().clear();
            let who = match text(row, "who").as_deref() {
                Some("owner") => vec![
                    ("x-strada-profile-id", "p-owner"),
                    ("x-strada-profile-token", "t-owner"),
                ],
                Some("guest") => vec![
                    ("x-strada-profile-id", "p-guest"),
                    ("x-strada-profile-token", "t-guest"),
                ],
                Some("forged") => vec![
                    ("x-strada-profile-id", "p-owner"),
                    ("x-strada-profile-token", "wrong"),
                ],
                _ => Vec::new(),
            };
            let body = match member(row, "bigBody") {
                Some(Value::Number(length)) => "x".repeat(*length as usize),
                _ => text(row, "body")
                    .unwrap_or_default()
                    // Inside a JSON string, where a Windows path's `\` is an escape.
                    .replace("<root>", &root.path().replace('\\', "\\\\")),
            };
            let (method, url) = (text(row, "method").unwrap(), text(row, "url").unwrap());
            let answer = member(row, "answer").unwrap();
            let was_handled = member(answer, "handled") == Some(&Value::Bool(true));
            let silent = member(row, "silent") == Some(&Value::Bool(true));
            // `req.destroy()` takes the socket: nothing reaches the client.
            if member(answer, "destroyed") == Some(&Value::Bool(true)) {
                let got = unanswered(port, &method, &url, &who, body.as_bytes()).await;
                if !got.is_empty() {
                    failures.push(format!("{name}: a destroyed request was answered"));
                }
                continue;
            }
            let reply = {
                let done: Rc<RefCell<Option<common::web::Reply>>> = Rc::default();
                let sink = done.clone();
                let (method, url) = (method.clone(), url.clone());
                sb_rt::detach("probe", async move {
                    // A destroyed socket gives no response head.
                    let reply = http(port, &method, &url, &who, body.as_bytes()).await;
                    sink.replace(Some(reply));
                    Ok(())
                });
                if silent {
                    common::web::until("the handler", || handled.get().is_some()).await;
                    for _ in 0..2000 {
                        sb_rt::set_immediate().await;
                    }
                } else {
                    common::web::until(&name, || done.borrow().is_some()).await;
                }
                done.take()
            };
            let mut check = |what: &str, got: String, want: String| {
                if got != want {
                    failures.push(format!("{name}: {what}: got {got}, want {want}"));
                }
            };
            if silent {
                check("answered", reply.is_some().to_string(), "false".into());
                continue;
            }
            let reply = reply.unwrap();
            check(
                "handled",
                (reply.status != 599).to_string(),
                was_handled.to_string(),
            );
            if !was_handled {
                continue;
            }
            let status = match member(answer, "status") {
                Some(Value::Number(status)) => *status as u16,
                _ => 0,
            };
            check("status", reply.status.to_string(), status.to_string());
            let want_body = text(answer, "body").unwrap_or_default();
            let got_body = reply.text().replace(&stores.project, "<project>");
            // The id of a vault registered over HTTP is a hash of its folder.
            let id_free = |body: String| match body.split_once(r#"{"id":"generic:"#) {
                Some((_, rest)) if status == 201 => format!("<id>{}", &rest[8..]),
                _ => body,
            };
            check(
                "body",
                id_free(masked(&got_body)),
                id_free(masked(&want_body)),
            );
            let Some(Value::Object(headers)) = member(answer, "headers") else {
                failures.push(format!("{name}: no headers recorded"));
                continue;
            };
            let mut want: Vec<(String, String)> = headers
                .iter()
                .map(|(n, v)| {
                    (
                        n.to_string_lossy().to_ascii_lowercase(),
                        v.as_str().unwrap().to_string_lossy(),
                    )
                })
                .collect();
            let mut got: Vec<(String, String)> = reply
                .headers
                .iter()
                .filter(|(n, _)| {
                    ![
                        "date",
                        "connection",
                        "content-length",
                        "transfer-encoding",
                        "keep-alive",
                    ]
                    .contains(&n.as_str())
                })
                .cloned()
                .collect();
            want.sort();
            got.sort();
            check("headers", format!("{got:?}"), format!("{want:?}"));
            let want_events =
                json::stringify(&Value::Array(list(answer, "events").to_vec())).unwrap();
            let got_events = json::stringify(&Value::Array(events.borrow().clone())).unwrap();
            check("events", masked(&got_events), masked(&want_events));
        }
        set_instance_identity_store(None);
        server.close();
        assert!(
            failures.is_empty(),
            "{}\n{}",
            failures.len(),
            failures.join("\n")
        );

        for want in list(&fixture, "canvasRows") {
            let session = text(want, "session_id").unwrap();
            let got = stores
                .canvas
                .get_by_session(&session)
                .unwrap()
                .unwrap()
                .to_object();
            for (column, member_name) in [
                ("id", "id"),
                ("user_id", "userId"),
                ("project_fingerprint", "projectFingerprint"),
                ("shapes", "shapes"),
                ("connections", "connections"),
                ("viewport", "viewport"),
                ("version", "version"),
            ] {
                let got = got.get(member_name).cloned().unwrap_or(Value::Null);
                let want = member(want, column).cloned().unwrap_or(Value::Null);
                assert_eq!(
                    json::stringify(&got).unwrap(),
                    json::stringify(&want).unwrap(),
                    "{session} {column}"
                );
            }
        }
    })
    .unwrap();
}

#[test]
fn the_monitor_bridge_forwards_what_the_original_forwards() {
    sb_rt::run(async {
        let fixture = fixture();
        let frames: Rc<RefCell<Vec<String>>> = Rc::default();
        let bus: WorkspaceBus =
            sb_rt::Bus::new(|error| panic!("{}", error.message), sb_rt::date_now);
        let sink = frames.clone();
        let bridge = MonitorBridge::new(
            bus.clone(),
            Rc::new(move |frame: String| {
                sink.borrow_mut().push(frame);
                Ok(())
            }),
        );
        let life = MonitorLifecycle::new(bus.clone());
        bridge.start();
        life.request_start(
            "chat-1",
            "do the thing \u{1F600}".repeat(8).into(),
            Some("p-owner"),
        );
        life.step_batch("chat-1", 0.0, "read", Some("p-owner"), None);
        life.step_batch("chat-1", 1.0, "write", Some("p-owner"), Some(true));
        life.join_episode("chat-1", "and more".into(), Some("p-owner"));
        life.goal_decomposed(
            "chat-1",
            &goal_tree("goal_3_run", "p-owner", "run work", 7000.0),
            Some("p-owner"),
        );
        life.step_batch("chat-1", 2.0, "ignored", Some("p-owner"), None);
        life.goal_restructured(
            "chat-1",
            &goal_tree("goal_3_run", "p-owner", "run work again", 7000.0),
            Some("p-owner"),
        );
        life.join_episode_end("chat-1", false, Some("p-owner"));
        life.request_end("chat-1", true, Some("p-owner"));
        life.request_start("chat-2", "second".into(), None);
        life.request_end("chat-2", false, None);
        let update = |root: &str, node: &str, status: &str| {
            WorkspaceEvent::MonitorTaskUpdate(MonitorTaskUpdate {
                root_id: root.into(),
                node_id: node.into(),
                status: status.into(),
                output: None,
                error: None,
                review_status: None,
                agent_id: None,
                phase: None,
                progress: None,
                elapsed: None,
                started_at: None,
                completed_at: None,
                conversation_id: None,
            })
        };
        for event in [
            update("goal_3_run", "goal_3_run-a", "executing"),
            update("unknown", "nobody", "failed"),
            WorkspaceEvent::MonitorReviewResult(MonitorReviewResult {
                root_id: "goal_3_run".into(),
                node_id: "goal_3_run-a".into(),
                review_type: ReviewType::SpecReview,
                passed: true,
                issues: Vec::new(),
                iteration: 1.0,
                max_iterations: 3.0,
            }),
            WorkspaceEvent::MonitorAgentActivity(MonitorAgentActivity {
                task_id: None,
                action: "tool".into(),
                tool: None,
                detail: "read".into(),
                timestamp: 1.0,
                conversation_id: None,
            }),
            WorkspaceEvent::ProgressNarrative(ProgressNarrative {
                node_id: Some("goal_3_run-b".into()),
                conversation_id: None,
                narrative: "halfway".into(),
                lang: "en".into(),
                milestone: None,
            }),
            WorkspaceEvent::MonitorDagInit(MonitorDag {
                root_id: "cli-root".into(),
                nodes: Vec::new(),
                edges: Vec::new(),
                conversation_id: None,
            }),
            WorkspaceEvent::CanvasShapesAdd(CanvasShapesAdd {
                shapes: Vec::new(),
                layout: None,
                conversation_id: None,
            }),
            WorkspaceEvent::WorkspaceModeSuggest(WorkspaceModeSuggest {
                mode: "monitor".into(),
                reason: "because".into(),
                conversation_id: None,
            }),
            WorkspaceEvent::BudgetWarning(WorkspaceBudgetWarning {
                source: "daily".into(),
                pct: 0.9,
                used_usd: 9.0,
                limit_usd: 10.0,
            }),
            WorkspaceEvent::SupervisorComplete(SupervisorComplete {
                total_nodes: 1.0,
                succeeded: 1.0,
                failed: 0.0,
                blocked: None,
                skipped: 0.0,
                cost: 0.5,
                duration: 10.0,
            }),
        ] {
            bus.emit(&event);
        }
        bridge.stop();
        bus.emit(&WorkspaceEvent::MonitorAgentActivity(
            MonitorAgentActivity {
                task_id: None,
                action: "after stop".into(),
                tool: None,
                detail: "x".into(),
                timestamp: 2.0,
                conversation_id: None,
            },
        ));

        // Masked as one text, so that an id is the same id in every frame.
        let got: Vec<String> = frames
            .borrow()
            .iter()
            .map(|frame| json::stringify(&json::parse(frame).unwrap()).unwrap())
            .collect();
        let want: Vec<String> = list(&fixture, "frames")
            .iter()
            .map(|frame| json::stringify(frame).unwrap())
            .collect();
        let lines = |frames: &[String]| -> Vec<String> {
            masked(&frames.join("\n"))
                .lines()
                .map(str::to_owned)
                .collect()
        };
        let (got, want) = (lines(&got), lines(&want));
        for (at, (got, want)) in got.iter().zip(&want).enumerate() {
            assert_eq!(got, want, "frame {at}");
        }
        assert_eq!(got.len(), want.len());
    })
    .unwrap();
}

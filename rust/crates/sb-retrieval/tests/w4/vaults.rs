//! The fakes of `src/test-helpers.ts` and the folders the ported vault tests work in.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::{IVault, VaultId};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorHit, VectorStore};
use sb_retrieval::vault::obsidian_client::{NetTransport, ObsidianApiConfig};
use sb_retrieval::vault::obsidian_vault::{ObsidianVault, ObsidianVaultDeps};
use sb_retrieval::vault::unity_project_vault::{UnityProjectVault, UnityVaultDeps};
use sb_retrieval::vault::watcher::{
    EventSink, WatchBackend, WatchEvent, WatchHandle, WatchOptions,
};
use sb_rt::{Task, sleep};

/// `createFakeEmbedding`, with the switches the tests override it with.
pub struct Embedding {
    pub dim: f64,
    pub calls: Cell<usize>,
    pub fail: Cell<bool>,
    /// Settled when the first `embed` is entered.
    pub entered: Task<()>,
    /// What every `embed` waits for.
    pub gate: RefCell<Option<Task<()>>>,
    pub sleep_ms: Cell<f64>,
    active: Cell<usize>,
    pub overlapped: Cell<bool>,
}

impl Embedding {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            dim: 4.0,
            calls: Cell::new(0),
            fail: Cell::new(false),
            entered: Task::pending(),
            gate: RefCell::new(None),
            sleep_ms: Cell::new(0.0),
            active: Cell::new(0),
            overlapped: Cell::new(false),
        })
    }
}

pub struct Provider(pub Rc<Embedding>);

impl EmbeddingProvider for Provider {
    fn model(&self) -> String {
        "fake-embed".to_owned()
    }

    fn dim(&self) -> f64 {
        self.0.dim
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        let fake = self.0.clone();
        fake.calls.set(fake.calls.get() + 1);
        Box::pin(async move {
            fake.active.set(fake.active.get() + 1);
            if fake.active.get() > 1 {
                fake.overlapped.set(true);
            }
            fake.entered.settle(());
            let gate = fake.gate.borrow().clone();
            if let Some(gate) = gate {
                gate.await;
            }
            if fake.sleep_ms.get() > 0.0 {
                sleep(fake.sleep_ms.get()).await;
            }
            fake.active.set(fake.active.get() - 1);
            if fake.fail.get() {
                return Err(AppError::new("transient embed failure"));
            }
            Ok(texts.iter().map(|_| vec![1.0, 0.0, 0.0, 0.0]).collect())
        })
    }
}

/// `createFakeVectorStore`: ids from 1, `search` gives the first `k` at score 1.
pub struct Vectors {
    pub semantic: bool,
    next: Cell<u32>,
    pub live: RefCell<Vec<(f64, Value)>>,
    pub searches: Cell<usize>,
}

impl Vectors {
    pub fn new(semantic: bool) -> Rc<Self> {
        Rc::new(Self {
            semantic,
            next: Cell::new(1),
            live: RefCell::default(),
            searches: Cell::new(0),
        })
    }

    pub fn ids(&self) -> Vec<f64> {
        self.live.borrow().iter().map(|e| e.0).collect()
    }
}

pub struct Store(pub Rc<Vectors>);

impl VectorStore for Store {
    fn add(&self, _: Vec<f32>, payload: Value) -> Result<f64, AppError> {
        let id = f64::from(self.0.next.get());
        self.0.next.set(self.0.next.get() + 1);
        self.0.live.borrow_mut().push((id, payload));
        Ok(id)
    }

    fn remove(&self, id: f64) -> Result<(), AppError> {
        self.0.live.borrow_mut().retain(|e| e.0 != id);
        Ok(())
    }

    fn search(&self, _: Vec<f32>, k: f64) -> Result<Vec<VectorHit>, AppError> {
        self.0.searches.set(self.0.searches.get() + 1);
        Ok(self
            .0
            .live
            .borrow()
            .iter()
            .take(k as usize)
            .map(|(id, payload)| VectorHit {
                id: *id,
                score: 1.0,
                payload: Some(payload.clone()),
            })
            .collect())
    }

    fn clear(&self) -> Result<(), AppError> {
        self.0.live.borrow_mut().clear();
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        Some(self.0.semantic)
    }
}

/// A watch backend that only counts what it is asked to watch.
#[derive(Default)]
pub struct Watched {
    pub roots: RefCell<Vec<String>>,
}

struct Idle;

impl WatchHandle for Idle {
    fn close(&self) -> Task<()> {
        let done = Task::pending();
        done.settle(());
        done
    }

    fn watched(&self) -> Vec<(String, Vec<String>)> {
        Vec::new()
    }
}

impl WatchBackend for Watched {
    fn watch(&self, root: &str, _: WatchOptions, sink: EventSink) -> Rc<dyn WatchHandle> {
        self.roots.borrow_mut().push(root.to_owned());
        sb_rt::set_timeout(0.0, move || sink(WatchEvent::Ready));
        Rc::new(Idle)
    }
}

/// A folder of its own, named by its real path.
pub struct Folder {
    _dir: TempDir,
    pub root: String,
}

impl Folder {
    pub fn new() -> Self {
        let dir = TempDir::new().expect("a temporary folder");
        let root = fs::canonicalize(dir.path())
            .expect("its real path")
            .to_string_lossy()
            .into_owned();
        Self { _dir: dir, root }
    }

    pub fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.root)
    }

    pub fn write(&self, rel: &str, body: &str) {
        let at = PathBuf::from(self.path(rel));
        fs::create_dir_all(at.parent().expect("a parent")).expect("folders");
        fs::write(at, body).expect("a file");
    }

    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path(rel)).expect("a file")
    }

    pub fn exists(&self, rel: &str) -> bool {
        fs::metadata(self.path(rel)).is_ok()
    }

    pub fn remove(&self, rel: &str) {
        fs::remove_file(self.path(rel)).expect("a file to remove");
    }

    pub fn mode(&self, rel: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(self.path(rel), fs::Permissions::from_mode(mode)).expect("chmod");
    }

    /// Makes every later write of a chunk fail, as a full disk would.
    pub fn fail_sql_writes(&self) {
        let db = sb_sqlite::Db::spawn().expect("a database thread");
        let handle = db
            .open(&self.path(".strada/vault/index.db"))
            .expect("the index");
        db.with(&handle, |connection| {
            sb_sqlite::exec(
                connection,
                "CREATE TRIGGER full_disk BEFORE INSERT ON vault_chunks \
                 BEGIN SELECT RAISE(ABORT, 'SQLITE_FULL: database or disk is full'); END",
            )
        })
        .expect("the trigger");
    }
}

/// Starts the log of this test program, once: before that the ring buffer stays empty, and a check
/// that nothing was warned of would hold whatever happened.
pub fn keep_warnings() {
    static LOG: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    LOG.get_or_init(|| {
        let dir = TempDir::new().expect("a temporary folder");
        sb_log::create_logger("warn", &format!("{}/test.log", dir.path())).expect("a logger");
        dir
    });
}

/// Whether permissions stop this process; root reads what they forbid.
pub fn permissions_bind() -> bool {
    let folder = Folder::new();
    folder.write("locked", "x");
    folder.mode("locked", 0o000);
    fs::read(folder.path("locked")).is_err()
}

pub fn unity_deps(
    folder: &Folder,
    id: &str,
    embedding: &Rc<Embedding>,
    vectors: &Rc<Vectors>,
) -> UnityVaultDeps {
    UnityVaultDeps {
        id: VaultId::from(id.to_owned()),
        root_path: folder.root.clone(),
        embedding: Rc::new(Provider(embedding.clone())),
        vector_store: Rc::new(Store(vectors.clone())),
        include_path: None,
        state_dir: None,
        db: sb_sqlite::Db::spawn().expect("a database thread"),
        watch_backend: Some(Rc::new(Watched::default())),
    }
}

pub fn unity(folder: &Folder) -> UnityProjectVault {
    UnityProjectVault::new(unity_deps(
        folder,
        "test-unity",
        &Embedding::new(),
        &Vectors::new(true),
    ))
    .expect("a vault")
}

/// What an Obsidian API nobody listens for, or one that takes writes, answers.
pub enum Api {
    Offline,
    /// Writes into `root` as the plugin would.
    Landing(String),
    Refusing,
}

impl Fetch for Api {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let method = init.method.clone().unwrap_or_else(|| "GET".to_owned());
        let answer = match self {
            Api::Offline => Err(Thrown::type_error("fetch failed")),
            Api::Refusing if method == "GET" => Ok(204.0),
            Api::Refusing => Ok(400.0),
            Api::Landing(root) => {
                if let (
                    Some(rel),
                    Some(sb_security::security::browser_security::FetchBody::Text(body)),
                ) = (
                    url.split("/vault/").nth(1).filter(|r| !r.is_empty()),
                    &init.body,
                ) {
                    let at = format!("{root}/{rel}");
                    let before = if method == "PUT" {
                        String::new()
                    } else {
                        fs::read_to_string(&at).unwrap_or_default()
                    };
                    fs::write(at, before + body).expect("the note");
                }
                Ok(204.0)
            }
        };
        let done = Task::pending();
        done.settle(answer.map(|status| {
            let mut response = Response::new(status, sb_net::net::Headers::new(), None);
            if status == 400.0 {
                response.status_text = "Bad Request".to_owned();
            }
            response
        }));
        done
    }
}

pub fn obsidian(
    folder: &Folder,
    id: &str,
    embedding: &Rc<Embedding>,
    api: Rc<dyn Fetch>,
) -> ObsidianVault {
    ObsidianVault::new(ObsidianVaultDeps {
        id: VaultId::from(id.to_owned()),
        root_path: folder.root.clone(),
        embedding: Rc::new(Provider(embedding.clone())),
        vector_store: Rc::new(Store(Vectors::new(true))),
        obsidian: ObsidianApiConfig {
            api_url: "http://127.0.0.1:1".to_owned(),
            api_key: "test".to_owned(),
            cert_path: None,
            request_timeout_ms: None,
        },
        db: sb_sqlite::Db::spawn().expect("a database thread"),
        transport: Rc::new(NetTransport(api)),
    })
    .expect("a vault")
}

/// The indexed paths.
pub fn paths(vault: &dyn IVault) -> Vec<String> {
    let mut paths: Vec<String> = vault
        .list_files()
        .expect("the files")
        .into_iter()
        .map(|f| f.path)
        .collect();
    paths.sort();
    paths
}

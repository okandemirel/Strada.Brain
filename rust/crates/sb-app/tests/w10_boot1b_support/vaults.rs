//! The fakes of the vault stage's tests, and the vault whose `init` and `start_watch` a test
//! holds, as the original spies them on the class.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_knowledge::{
    BuildVault, VaultSystem, build_obsidian_vault, build_self_vault, build_unity_vault,
};
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultId, VaultKind, VaultQuery, VaultQueryResult, VaultStats,
    VaultSyncResult, VaultUpdate,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorHit, VectorStore};
use sb_retrieval::vault::obsidian_vault::ObsidianVaultDeps;
use sb_retrieval::vault::unity_project_vault::UnityVaultDeps;
use sb_retrieval::vault::watcher::{
    EventSink, WatchBackend, WatchEvent, WatchHandle, WatchOptions,
};
use sb_rt::Task;
use sb_sqlite::Db;

pub struct Embedding;

impl EmbeddingProvider for Embedding {
    fn model(&self) -> String {
        "stub".to_owned()
    }
    fn dim(&self) -> f64 {
        4.0
    }
    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        Box::pin(std::future::ready(Ok(vec![vec![0.0; 4]; texts.len()])))
    }
}

pub struct Store(Cell<f64>, Option<bool>);

impl VectorStore for Store {
    fn add(&self, _: Vec<f32>, _: Value) -> Result<f64, AppError> {
        self.0.set(self.0.get() + 1.0);
        Ok(self.0.get())
    }
    fn remove(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn search(&self, _: Vec<f32>, _: f64) -> Result<Vec<VectorHit>, AppError> {
        Ok(Vec::new())
    }
    fn clear(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn semantic(&self) -> Option<bool> {
        self.1
    }
}

pub fn embedding() -> Rc<dyn EmbeddingProvider> {
    Rc::new(Embedding)
}

pub fn store(semantic: Option<bool>) -> Rc<dyn VectorStore> {
    Rc::new(Store(Cell::new(0.0), semantic))
}

/// A watch backend that only counts.
#[derive(Default)]
pub struct Watches(pub Cell<usize>);

struct Handle;

impl WatchHandle for Handle {
    fn close(&self) -> Task<()> {
        sb_rt::start(async {})
    }
    fn watched(&self) -> Vec<(String, Vec<String>)> {
        Vec::new()
    }
}

impl WatchBackend for Watches {
    fn watch(&self, _: &str, _: WatchOptions, sink: EventSink) -> Rc<dyn WatchHandle> {
        self.0.set(self.0.get() + 1);
        // Ready at once, though not before `watch` has returned.
        drop(sb_rt::start(async move {
            sb_rt::yield_now().await;
            sink(WatchEvent::Ready);
        }));
        Rc::new(Handle)
    }
}

pub fn system(watches: &Rc<Watches>) -> VaultSystem {
    VaultSystem {
        db: Db::spawn().unwrap(),
        watch_backend: Some(watches.clone()),
    }
}

/// What a test holds of the vault it had built.
#[derive(Default)]
pub struct Spy {
    /// `Some`: `init` is the test's promise, settled by `settle`.
    gate: Option<RefCell<Option<Result<(), &'static str>>>>,
    /// The debounce of every `start_watch`; the real one is not run.
    pub watched: RefCell<Vec<Option<f64>>>,
    pub built: Cell<usize>,
}

impl Spy {
    /// `init` waits for [`Spy::settle`].
    pub fn held() -> Rc<Self> {
        Rc::new(Self {
            gate: Some(RefCell::new(None)),
            ..Self::default()
        })
    }

    /// `init` is the vault's own.
    pub fn open() -> Rc<Self> {
        Rc::default()
    }

    pub fn settle(&self, outcome: Result<(), &'static str>) {
        *self.gate.as_ref().unwrap().borrow_mut() = Some(outcome);
    }

    fn wrap(self: &Rc<Self>, inner: Rc<dyn IVault>) -> Rc<dyn IVault> {
        self.built.set(self.built.get() + 1);
        Rc::new(Spied {
            inner,
            spy: self.clone(),
        })
    }

    pub fn unity(self: &Rc<Self>) -> BuildVault<UnityVaultDeps> {
        let spy = self.clone();
        let build = build_unity_vault();
        Rc::new(move |deps| Ok(spy.wrap(build(deps)?)))
    }

    pub fn own_source(self: &Rc<Self>) -> BuildVault<UnityVaultDeps> {
        let spy = self.clone();
        let build = build_self_vault();
        Rc::new(move |deps| Ok(spy.wrap(build(deps)?)))
    }

    pub fn obsidian(self: &Rc<Self>) -> BuildVault<ObsidianVaultDeps> {
        let spy = self.clone();
        let build = build_obsidian_vault();
        Rc::new(move |deps| Ok(spy.wrap(build(deps)?)))
    }
}

struct Spied {
    inner: Rc<dyn IVault>,
    spy: Rc<Spy>,
}

#[async_trait::async_trait(?Send)]
impl IVault for Spied {
    fn id(&self) -> VaultId {
        self.inner.id()
    }
    fn kind(&self) -> VaultKind {
        self.inner.kind()
    }
    fn root_path(&self) -> String {
        self.inner.root_path()
    }
    async fn init(&self) -> Result<(), AppError> {
        let Some(gate) = &self.spy.gate else {
            return self.inner.init().await;
        };
        loop {
            let settled = *gate.borrow();
            if let Some(outcome) = settled {
                return outcome.map_err(AppError::new);
            }
            sb_rt::sleep(5.0).await;
        }
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        self.inner.sync().await
    }
    async fn query(&self, q: VaultQuery) -> Result<VaultQueryResult, AppError> {
        self.inner.query(q).await
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        self.inner.stats().await
    }
    async fn dispose(&self) -> Result<(), AppError> {
        self.inner.dispose().await
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        self.inner.list_files()
    }
    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        self.inner.read_file(path).await
    }
    fn on_update(&self, listener: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        self.inner.on_update(listener)
    }
    fn start_watch(
        &self,
        debounce_ms: Option<f64>,
    ) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        self.spy.watched.borrow_mut().push(debounce_ms);
        Some(Box::pin(std::future::ready(Ok(()))))
    }
}

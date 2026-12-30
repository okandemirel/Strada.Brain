//! Vaults registered at boot, their first index running in the background.

use std::rc::Rc;

use sb_config::config::config_types::types::integrations::ObsidianConfig;
use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::IVault;
use sb_log::{MetaValue, log};
use sb_retrieval::vault::discovery::discover_unity_roots;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorStore};
use sb_retrieval::vault::framework_vault_targets::{FrameworkTargetState, FrameworkVaultTarget};
use sb_retrieval::vault::obsidian_client::{ObsidianApiConfig, ObsidianTransport};
use sb_retrieval::vault::obsidian_vault::{ObsidianVault, ObsidianVaultDeps};
use sb_retrieval::vault::self_vault::SelfVault;
use sb_retrieval::vault::unity_project_vault::{UnityProjectVault, UnityVaultDeps};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_retrieval::vault::watcher::WatchBackend;
use sb_rt::{Task, start, yield_now};
use sb_sqlite::Db;
use sha1::{Digest, Sha1};

use crate::core::promise::started;

/// A vault registered at boot whose initial index runs in the background.
#[derive(Clone)]
pub struct VaultStartup {
    pub vault: Rc<dyn IVault>,
    /// Settles once the initial index (and the watchers, for a watched vault) is up: true
    /// when it is, false when the index failed or the vault was disposed first.
    pub ready: Task<bool>,
}

/// Builds one kind of vault from what every vault needs.
pub type BuildVault<D> = Rc<dyn Fn(D) -> Result<Rc<dyn IVault>, AppError>>;

pub fn build_unity_vault() -> BuildVault<UnityVaultDeps> {
    Rc::new(|deps| Ok(Rc::new(UnityProjectVault::new(deps)?) as Rc<dyn IVault>))
}

pub fn build_self_vault() -> BuildVault<UnityVaultDeps> {
    Rc::new(|deps| Ok(Rc::new(SelfVault::new(deps)?) as Rc<dyn IVault>))
}

pub fn build_obsidian_vault() -> BuildVault<ObsidianVaultDeps> {
    Rc::new(|deps| Ok(Rc::new(ObsidianVault::new(deps)?) as Rc<dyn IVault>))
}

/// What every vault is given.
#[derive(Clone)]
pub struct VaultSystem {
    pub db: Db,
    /// What watches the files. Absent: the system's notices.
    pub watch_backend: Option<Rc<dyn WatchBackend>>,
}

type AfterInit = Box<dyn FnOnce() -> Task<Result<(), AppError>>>;

/// Register first and index in the background: registered, the vault is reachable by
/// shutdown (which stops the walk) and reports "indexing" until it is done.
pub fn index_in_background(
    registry: &VaultRegistry,
    vault: Rc<dyn IVault>,
    label: &str,
    after_init: Option<AfterInit>,
    name: Option<&str>,
) -> Result<VaultStartup, AppError> {
    registry.register(vault.clone(), name)?;
    let indexed = vault.clone();
    let init = start(async move { indexed.init().await });
    registry.track_init(&vault, init.clone());
    let (registry, followed, label) = (registry.clone(), vault.clone(), label.to_owned());
    let ready = start(async move {
        let outcome: Result<bool, AppError> = async {
            init.await?;
            // Disposed or replaced while indexing: watchers started now would never stop.
            let current = registry.get(&followed.id());
            if !current.is_some_and(|c| std::ptr::addr_eq(Rc::as_ptr(&c), Rc::as_ptr(&followed))) {
                return Ok(false);
            }
            match after_init {
                Some(after_init) => after_init().await?,
                // `await afterInit?.()` takes a tick without one too.
                None => yield_now().await,
            }
            log!(
                Info,
                format!("[vault] async init complete for {}", followed.id())
            );
            Ok(true)
        }
        .await;
        outcome.unwrap_or_else(|error| {
            log!(
                Warn,
                format!("[vault] {label} initialization failed for {}", followed.id()),
                "error" => error.message.as_str()
            );
            false
        })
    });
    Ok(VaultStartup { vault, ready })
}

/// The `afterInit` of a watched vault.
pub fn watch_after_init(vault: Rc<dyn IVault>, debounce_ms: f64) -> AfterInit {
    Box::new(move || {
        start(async move {
            match vault.start_watch(Some(debounce_ms)) {
                Some(watching) => watching.await,
                None => Ok(()),
            }
        })
    })
}

/// The first eight hex digits of the SHA-1 of a path.
fn short_hash(path: &str) -> String {
    Sha1::digest(path.as_bytes())
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `debounceMs ?? 800`.
const DEFAULT_DEBOUNCE_MS: f64 = 800.0;

pub struct InitVaultsInput {
    pub enabled: bool,
    pub debounce_ms: Option<f64>,
    pub unity_project_path: Option<String>,
    pub vault_registry: VaultRegistry,
    pub embedding: Rc<dyn EmbeddingProvider>,
    pub vector_store: Rc<dyn VectorStore>,
    pub system: VaultSystem,
    pub build: BuildVault<UnityVaultDeps>,
}

pub async fn init_vaults_from_bootstrap(
    input: InitVaultsInput,
) -> Result<Option<VaultStartup>, AppError> {
    if !input.enabled {
        return Ok(None);
    }
    let Some(project_path) = input.unity_project_path.filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    let asked = project_path.clone();
    if started(async move { discover_unity_roots(&asked).await })
        .await
        .is_none()
    {
        return Ok(None);
    }
    let hash = short_hash(&project_path);
    let vault = (input.build)(UnityVaultDeps {
        id: format!("unity:{hash}"),
        root_path: project_path,
        embedding: input.embedding,
        vector_store: input.vector_store,
        include_path: None,
        state_dir: None,
        db: input.system.db,
        watch_backend: input.system.watch_backend,
    })?;
    // Registered before the watchers start, so a failing start cannot leave watchers outside
    // the registry.
    let debounce_ms = input.debounce_ms.unwrap_or(DEFAULT_DEBOUNCE_MS);
    let after = watch_after_init(vault.clone(), debounce_ms);
    index_in_background(
        &input.vault_registry,
        vault,
        "Unity project vault",
        Some(after),
        None,
    )
    .map(Some)
}

pub struct InitFrameworkVaultsInput {
    /// What `framework_vault_targets` chose; a root that is not on disk is skipped.
    pub targets: Vec<FrameworkVaultTarget>,
    pub vault_registry: VaultRegistry,
    pub embedding: Rc<dyn EmbeddingProvider>,
    /// One store per vault: a shared one let one vault's rebuild clear the others.
    pub create_vector_store: Box<dyn Fn() -> Rc<dyn VectorStore>>,
    pub debounce_ms: Option<f64>,
    /// Where a framework package's index lives, one folder per checkout, under the app home.
    pub state_root: String,
    pub system: VaultSystem,
    pub build: BuildVault<UnityVaultDeps>,
}

/// The codebases every plan is written against, one vault each.
pub fn init_framework_vaults_from_bootstrap(
    input: InitFrameworkVaultsInput,
) -> Result<Vec<VaultStartup>, AppError> {
    let mut startups = Vec::new();
    for target in input.targets {
        if !std::path::Path::new(&target.root_path).exists() {
            continue;
        }
        let hash = short_hash(&target.root_path);
        let id = format!("generic:{hash}");
        if input
            .vault_registry
            .registered_ids()
            .iter()
            .any(|registered| registered.as_str() == id)
        {
            continue;
        }
        let scoped = target.include_path.is_some();
        let state_dir = target
            .state
            .map(|_| sb_js::path::join(&[&input.state_root, &format!("{}-{hash}", target.name)]));
        let vault = (input.build)(UnityVaultDeps {
            id,
            root_path: target.root_path.clone(),
            embedding: input.embedding.clone(),
            vector_store: (input.create_vector_store)(),
            include_path: target.include_path.clone(),
            state_dir,
            db: input.system.db.clone(),
            watch_backend: input.system.watch_backend.clone(),
        })?;
        let debounce_ms = input.debounce_ms.unwrap_or(DEFAULT_DEBOUNCE_MS);
        let after = watch_after_init(vault.clone(), debounce_ms);
        startups.push(index_in_background(
            &input.vault_registry,
            vault.clone(),
            &format!("Framework vault ({})", target.name),
            Some(after),
            Some(&target.name),
        )?);
        log_registered(
            &vault,
            &target.name,
            target.state,
            scoped,
            &target.root_path,
        );
    }
    Ok(startups)
}

fn log_registered(
    vault: &Rc<dyn IVault>,
    name: &str,
    state: Option<FrameworkTargetState>,
    scoped: bool,
    root_path: &str,
) {
    let Some(logger) = sb_log::logger() else {
        return;
    };
    let id = vault.id();
    let mut meta: Vec<(&str, MetaValue)> = vec![
        ("id", MetaValue::from(id.as_str())),
        ("name", MetaValue::from(name)),
    ];
    // `undefined` is not written.
    if let Some(state) = state {
        meta.push(("state", MetaValue::from(state.as_str())));
    }
    meta.push(("scoped", MetaValue::from(scoped)));
    meta.push(("rootPath", MetaValue::from(root_path)));
    let _ = logger.info(
        "[vault] registered framework vault",
        Some(meta.into_iter().collect()),
    );
}

pub struct InitSelfVaultInput {
    /// `vault.self.enabled`; only an explicit `false` skips the vault.
    pub self_enabled: Option<bool>,
    pub debounce_ms: Option<f64>,
    pub vault_registry: VaultRegistry,
    pub embedding: Rc<dyn EmbeddingProvider>,
    pub vector_store: Rc<dyn VectorStore>,
    /// The Strada.Brain root.
    pub repo_root: String,
    pub system: VaultSystem,
    pub build: BuildVault<UnityVaultDeps>,
}

/// Built whether or not `vault.enabled`: it indexes this system's own source.
pub fn init_self_vault_from_bootstrap(
    input: InitSelfVaultInput,
) -> Result<Option<VaultStartup>, AppError> {
    if input.self_enabled == Some(false) {
        return Ok(None);
    }
    let vault = (input.build)(UnityVaultDeps {
        id: "self:strada-brain".to_owned(),
        root_path: input.repo_root,
        embedding: input.embedding,
        vector_store: input.vector_store,
        include_path: None,
        state_dir: None,
        db: input.system.db,
        watch_backend: input.system.watch_backend,
    })?;
    let debounce_ms = input.debounce_ms.unwrap_or(DEFAULT_DEBOUNCE_MS);
    let after = watch_after_init(vault.clone(), debounce_ms);
    index_in_background(&input.vault_registry, vault, "SelfVault", Some(after), None).map(Some)
}

pub struct InitObsidianVaultInput {
    pub obsidian: Option<ObsidianConfig>,
    pub vault_registry: VaultRegistry,
    pub embedding: Rc<dyn EmbeddingProvider>,
    pub vector_store: Rc<dyn VectorStore>,
    pub db: Db,
    /// What the API client sends through.
    pub transport: Rc<dyn ObsidianTransport>,
    pub build: BuildVault<ObsidianVaultDeps>,
}

/// No watcher: `sync()` refreshes it.
pub fn init_obsidian_vault_from_bootstrap(
    input: InitObsidianVaultInput,
) -> Result<Option<VaultStartup>, AppError> {
    let Some(obsidian) = input
        .obsidian
        .filter(|o| o.enabled && !o.vault_path.is_empty())
    else {
        return Ok(None);
    };
    let hash = short_hash(&obsidian.vault_path);
    let vault = (input.build)(ObsidianVaultDeps {
        id: format!("obsidian:{hash}"),
        root_path: obsidian.vault_path,
        embedding: input.embedding,
        vector_store: input.vector_store,
        obsidian: ObsidianApiConfig {
            api_url: obsidian.api_url,
            api_key: obsidian.api_key,
            cert_path: obsidian.cert_path.flatten(),
            request_timeout_ms: None,
        },
        db: input.db,
        transport: input.transport,
    })?;
    index_in_background(&input.vault_registry, vault, "ObsidianVault", None, None).map(Some)
}

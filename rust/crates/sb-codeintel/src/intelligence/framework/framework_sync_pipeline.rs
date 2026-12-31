//! `intelligence/framework/framework-sync-pipeline.ts`: the boot sync, the watcher and the git
//! fallback.
//!
//! The file watcher of the original is chokidar, which has no port in these crates: the caller
//! passes one in as [`WatchFactory`].

use std::cell::RefCell;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_js::{len16, slice16};
use sb_log::get_logger_safe;
use sb_proc::host::{ExecFileOptions, SystemHost, exec_file};
use sb_rt::{Task, TimerHandle, date_now, set_timeout, start, yield_now};

use super::framework_drift::{format_framework_drift_report, validate_framework_drift};
use super::framework_extractor_csharp::shown;
use super::framework_extractor_factory::create_extractor;
use super::framework_files::{remove_dir, rename};
use super::framework_package_configs::{framework_package_config, framework_package_configs};
use super::framework_schema_provider::get_framework_schema_provider;
use super::framework_store::{FrameworkKnowledgeStore, StoreError, compute_snapshot_fingerprint};
use super::framework_types::{
    FrameworkApiSnapshot, FrameworkDriftReport, FrameworkPackageConfig, FrameworkSourceBinding,
    FrameworkSyncConfig, FrameworkSyncResult,
};
use super::text::truthy;
use crate::agents::tools::unity::meta_file_utils::cwd;

/// What a listener for stored snapshots throws is its message.
pub type SnapshotStoredListener = Rc<dyn Fn(&str) -> Result<(), String>>;

/// A running watcher.
pub trait PackageWatcher {
    /// `watcher.on(event, listener)`; the listener is given the path.
    fn on(&self, event: &str, listener: Rc<dyn Fn(&str)>);
    /// `watcher.close()`.
    fn close(&self) -> Task<()>;
}

/// `chokidar.watch(paths, { ignored, persistent, ignoreInitial })`.
pub trait WatchFactory {
    fn watch(
        &self,
        paths: &[String],
        ignored: fn(&str) -> bool,
        persistent: bool,
        ignore_initial: bool,
    ) -> Rc<dyn PackageWatcher>;
}

/// The source path a project has for a package, from its dependency scan.
pub fn resolve_deps_source_path(deps: &StradaDepsStatus, package_id: &str) -> Option<String> {
    match package_id {
        "core" => deps.core_path.as_ref().map(|p| p.to_string_lossy()),
        "modules" => deps.modules_path.as_ref().map(|p| p.to_string_lossy()),
        "mcp" => deps.mcp_path.clone(),
        _ => None,
    }
}

/// The identity of a project: the real path of its root, or the absolute one of a root that is
/// not there.
pub fn framework_project_id(project_root: &str) -> String {
    match std::fs::canonicalize(project_root) {
        Ok(real) => real.to_string_lossy().into_owned(),
        Err(_) => sb_js::path::resolve(&[project_root], cwd),
    }
}

/// Folders the watcher never goes into: whole segments only.
pub fn is_framework_watch_ignored(path: &str) -> bool {
    path.split(['/', '\\'])
        .any(|segment| matches!(segment, "node_modules" | ".git" | "bin" | "obj"))
}

/// Git without blocking: rejects with the message of a failed run.
fn run_git(args: Vec<String>) -> Task<Result<(), String>> {
    let done: Task<Result<(), String>> = Task::pending();
    let settle = done.clone();
    let mut env: Vec<(String, Option<String>)> = sb_log::runtime_paths::env_vars()
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                Some(v.to_string_lossy().into_owned()),
            )
        })
        .filter(|(k, _)| k != "GIT_ALLOW_PROTOCOL")
        .collect();
    env.push(("GIT_ALLOW_PROTOCOL".to_owned(), Some("https".to_owned())));
    let options = ExecFileOptions {
        cwd: None,
        env: Some(env),
        timeout: 60_000.0,
        windows_hide: true,
    };
    let spawned = exec_file(
        &SystemHost::default(),
        "git",
        &args,
        options,
        move |error, _, _| settle.settle(error.map_or(Ok(()), |e| Err(e.message))),
    );
    if let Err(error) = spawned {
        done.settle(Err(error.to_string()));
    }
    done
}

struct State {
    watcher: Option<Rc<dyn PackageWatcher>>,
    listeners: Vec<(u64, SnapshotStoredListener)>,
    next_listener: u64,
    /// The packages marked for the next flush, in the order they were marked.
    pending: Vec<&'static str>,
    debounce: Option<TimerHandle>,
    /// The path each package was last synced from in this process.
    synced: Vec<(String, String)>,
    flush_chain: Option<Task<()>>,
}

struct Inner {
    store: Rc<FrameworkKnowledgeStore>,
    config: FrameworkSyncConfig,
    deps: StradaDepsStatus,
    /// Whose sync this is: every per-project row is keyed by it.
    project_id: String,
    watch: Rc<dyn WatchFactory>,
    state: RefCell<State>,
}

/// `FrameworkSyncPipeline`. A clone is the same pipeline.
#[derive(Clone)]
pub struct FrameworkSyncPipeline(Rc<Inner>);

fn mtime_ms(path: &str) -> Option<f64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs_f64() * 1000.0,
        Err(before) => -before.duration().as_secs_f64() * 1000.0,
    })
}

fn exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

impl FrameworkSyncPipeline {
    /// `project_root` is the project this sync belongs to; without one, the working directory.
    pub fn new(
        store: Rc<FrameworkKnowledgeStore>,
        config: FrameworkSyncConfig,
        deps: StradaDepsStatus,
        project_root: Option<&str>,
        watch: Rc<dyn WatchFactory>,
    ) -> Self {
        let project_id = framework_project_id(&project_root.map_or_else(cwd, str::to_owned));
        Self(Rc::new(Inner {
            store,
            config,
            deps,
            project_id,
            watch,
            state: RefCell::new(State {
                watcher: None,
                listeners: Vec::new(),
                next_listener: 0,
                pending: Vec::new(),
                debounce: None,
                synced: Vec::new(),
                flush_chain: None,
            }),
        }))
    }

    /// The sources this project resolved, for binding readers to them.
    pub fn get_source_binding(&self) -> FrameworkSourceBinding {
        let inner = Rc::clone(&self.0);
        FrameworkSourceBinding {
            project_id: self.0.project_id.clone(),
            resolve: Rc::new(move |package_id| {
                let synced = inner
                    .state
                    .borrow()
                    .synced
                    .iter()
                    .find(|(id, _)| id == package_id)
                    .map(|(_, path)| path.clone());
                synced.or_else(|| resolve_deps_source_path(&inner.deps, package_id))
            }),
        }
    }

    /// Calls `listener` after each stored snapshot. The answer unsubscribes it.
    pub fn on_snapshot_stored(&self, listener: SnapshotStoredListener) -> Box<dyn Fn()> {
        {
            let mut state = self.0.state.borrow_mut();
            // A `Set`: the same function is held once, and a walk of it in progress sees what is
            // added and skips what is removed. The ids give that order.
            if !state
                .listeners
                .iter()
                .any(|(_, held)| Rc::ptr_eq(held, &listener))
            {
                state.next_listener += 1;
                let id = state.next_listener;
                state.listeners.push((id, Rc::clone(&listener)));
            }
        }
        let inner = Rc::downgrade(&self.0);
        Box::new(move || {
            if let Some(inner) = inner.upgrade() {
                inner
                    .state
                    .borrow_mut()
                    .listeners
                    .retain(|(_, held)| !Rc::ptr_eq(held, &listener));
            }
        })
    }

    fn notify(&self, package_id: &str) {
        if let Some(provider) = get_framework_schema_provider() {
            provider.invalidate_cache();
        }
        // A listener may subscribe or unsubscribe while the others are called.
        let mut last = 0;
        loop {
            let next = self
                .0
                .state
                .borrow()
                .listeners
                .iter()
                .find(|(id, _)| *id > last)
                .cloned();
            let Some((id, listener)) = next else { break };
            last = id;
            if let Err(message) = listener(package_id) {
                let _ = get_logger_safe().warn(
                    format!("Framework snapshot listener failed for {package_id}: {message}"),
                    None,
                );
            }
        }
    }

    fn store_and_notify(&self, snapshot: &FrameworkApiSnapshot) -> Result<(), StoreError> {
        self.0
            .store
            .store_snapshot(snapshot, Some(&self.0.project_id))?;
        self.notify(&snapshot.package_id);
        Ok(())
    }

    fn set_synced(&self, package_id: &str, path: &str) {
        let synced = &mut self.0.state.borrow_mut().synced;
        match synced.iter_mut().find(|(id, _)| id == package_id) {
            Some(entry) => entry.1 = path.to_owned(),
            None => synced.push((package_id.to_owned(), path.to_owned())),
        }
    }

    /// The sync of boot: each package is extracted, stored and checked for drift.
    ///
    /// # Errors
    ///
    /// What the store throws outside one package's extraction.
    pub async fn boot_sync(self) -> Result<FrameworkSyncResult, StoreError> {
        let logger = get_logger_safe();
        let mut reports = Vec::new();

        for config in framework_package_configs() {
            let package = config.package_id.clone();
            let mut source_path = self.resolve_source_path(&package).filter(|p| !p.is_empty());
            // Where the source came from is recorded, not assumed.
            let mut origin = "local";

            if source_path.is_none() && self.0.config.git_fallback_enabled {
                let fallback = start(self.clone().git_fallback_clone(config.clone())).await;
                if let Some((path, from)) = fallback? {
                    source_path = Some(path);
                    origin = from;
                }
            }

            let Some(source_path) = source_path.filter(|p| !p.is_empty()) else {
                let _ = logger.debug(
                    format!(
                        "Framework sync: skipping {} (not available)",
                        config.display_name
                    ),
                    None,
                );
                continue;
            };

            self.set_synced(&package, &source_path);

            // A change of origin shows in no version, hash or fingerprint: reconcile it first.
            if self.0.store.reconcile_source_origin(
                &self.0.project_id,
                &package,
                &source_path,
                origin,
            )? {
                let installed = if origin == "local" {
                    " (installed here — it is this project's live source)"
                } else {
                    " (not installed here)"
                };
                let _ = logger.info(
                    format!(
                        "Framework source origin reconciled for {} in {}: {source_path} is {origin}{installed} — corrected without any API change",
                        config.display_name, self.0.project_id
                    ),
                    None,
                );
            }

            if let Err(error) = self
                .sync_at_boot(&config, &source_path, origin, &mut reports)
                .await
            {
                let _ = logger.warn(
                    format!("Framework sync failed for {}: {error}", config.display_name),
                    None,
                );
            }
        }

        self.0.store.prune_history(5.0)?;
        Ok(FrameworkSyncResult {
            reports,
            synced_at: date_now(),
        })
    }

    /// The `try` of one package in the boot sync.
    async fn sync_at_boot(
        &self,
        config: &FrameworkPackageConfig,
        source_path: &str,
        origin: &str,
        reports: &mut Vec<FrameworkDriftReport>,
    ) -> Result<(), StoreError> {
        let logger = get_logger_safe();
        let package = config.package_id.as_str();
        let extractor = start(create_extractor(
            source_path.to_owned(),
            config.clone(),
            origin.to_owned(),
        ))
        .await;
        let snapshot = start(extractor.extract()).await?;

        // Drift and "did this change" are asked of this source.
        let previous = self
            .0
            .store
            .get_latest_snapshot(package, Some(source_path))?;
        // Version and git HEAD both stay put during an in-place edit, so the content counts.
        let fingerprint = compute_snapshot_fingerprint(&snapshot)?;
        if previous.is_some()
            && !self.0.store.needs_sync(
                package,
                &snapshot.version,
                &snapshot.git_hash,
                Some(&fingerprint),
                Some(source_path),
            )?
        {
            let head = if truthy(&snapshot.git_hash) {
                short(&shown(&snapshot.git_hash, "(none)"))
            } else {
                "(none)".to_owned()
            };
            let _ = logger.debug(
                format!(
                    "Framework sync: {} skipped — version {}, git HEAD {head} and extracted API content ({} files, fingerprint {}) all match the stored snapshot",
                    config.display_name,
                    shown(&snapshot.version, "(none)"),
                    sb_js::number::number_to_string(snapshot.file_count),
                    short(&fingerprint),
                ),
                None,
            );
            return Ok(());
        }

        self.store_and_notify(&snapshot)?;

        let report = validate_framework_drift(package, &snapshot, previous.as_ref());
        reports.push(report.clone());

        if report.drift_score > 0.0 && previous.is_some() {
            let mut line = sb_js::JsString::from(
                format!("Framework drift detected for {}:\n", config.display_name).as_str(),
            );
            line.push(&format_framework_drift_report(&report)?);
            let _ = logger.info(line, None);
        } else {
            let _ = logger.debug(
                format!(
                    "Framework sync: {} v{} stored ({} files)",
                    config.display_name,
                    shown(&snapshot.version, "unknown"),
                    sb_js::number::number_to_string(snapshot.file_count)
                ),
                None,
            );
        }
        Ok(())
    }

    /// Starts the file watcher for incremental updates.
    pub async fn start_watcher(self) {
        if !self.0.config.watch_enabled {
            return;
        }
        let watched: Vec<String> = framework_package_configs()
            .iter()
            .filter_map(|c| self.resolve_source_path(&c.package_id))
            .filter(|p| !p.is_empty())
            .collect();
        if watched.is_empty() {
            return;
        }
        let logger = get_logger_safe();
        // `await import("chokidar")`.
        yield_now().await;

        let watcher = self
            .0
            .watch
            .watch(&watched, is_framework_watch_ignored, true, true);
        self.0.state.borrow_mut().watcher = Some(Rc::clone(&watcher));

        let inner = Rc::downgrade(&self.0);
        let on_event: Rc<dyn Fn(&str)> = Rc::new(move |path| {
            if let Some(inner) = inner.upgrade() {
                Self(inner).handle_watch_event(path);
            }
        });
        for event in ["change", "add", "unlink"] {
            watcher.on(event, Rc::clone(&on_event));
        }

        let _ = logger.debug(
            format!("Framework watcher started for {} path(s)", watched.len()),
            None,
        );
    }

    /// Marks the package of a path and arms the debounce again.
    pub fn handle_watch_event(&self, file_path: &str) {
        let Some(package) = self.identify_package(file_path) else {
            return;
        };
        {
            let mut state = self.0.state.borrow_mut();
            if !state.pending.contains(&package) {
                state.pending.push(package);
            }
            if let Some(timer) = state.debounce.take() {
                timer.clear();
            }
        }
        let pipeline = self.clone();
        let timer = set_timeout(self.0.config.watch_debounce_ms, move || {
            let previous = {
                let mut state = pipeline.0.state.borrow_mut();
                state.debounce = None;
                state.flush_chain.take()
            };
            // A flush queues behind the one still running.
            let flushing = pipeline.clone();
            let chain = start(async move {
                match previous {
                    Some(previous) => previous.await,
                    None => yield_now().await,
                }
                start(flushing.flush_pending_sync()).await;
            });
            pipeline.0.state.borrow_mut().flush_chain = Some(chain);
        });
        self.0.state.borrow_mut().debounce = Some(timer);
    }

    /// Syncs every marked package once. The batch is taken before the first await, so what
    /// lands meanwhile stays for the next flush.
    pub async fn flush_pending_sync(self) {
        let logger = get_logger_safe();
        let batch = std::mem::take(&mut self.0.state.borrow_mut().pending);
        for package in batch {
            if let Err(error) = start(self.clone().sync_package(package.to_owned())).await {
                let _ = logger.warn(
                    format!("Incremental sync failed for {package}: {error}"),
                    None,
                );
            }
        }
    }

    /// Syncs one package. The drift report, or `None` when the package is not there.
    ///
    /// # Errors
    ///
    /// What the extraction or the store throws.
    pub async fn sync_package(
        self,
        package_id: String,
    ) -> Result<Option<FrameworkDriftReport>, StoreError> {
        let Some(config) = framework_package_config(&package_id) else {
            return Ok(None);
        };
        let Some(source_path) = self
            .resolve_source_path(&package_id)
            .filter(|p| !p.is_empty())
        else {
            return Ok(None);
        };

        // The whole package folder is gone: drop what was served from it.
        if !exists(&source_path) {
            self.drop_package(&package_id, &source_path)?;
            return Ok(None);
        }

        // The watcher only sees the project's own trees.
        self.set_synced(&package_id, &source_path);
        let extractor = start(create_extractor(
            source_path.clone(),
            config,
            "local".to_owned(),
        ))
        .await;
        let snapshot = start(extractor.extract()).await?;
        let previous = self
            .0
            .store
            .get_latest_snapshot(&package_id, Some(&source_path))?;

        self.store_and_notify(&snapshot)?;
        Ok(Some(validate_framework_drift(
            &package_id,
            &snapshot,
            previous.as_ref(),
        )))
    }

    /// Forgets the source that no longer exists, and tells every reader.
    fn drop_package(&self, package_id: &str, source_path: &str) -> Result<(), StoreError> {
        let logger = get_logger_safe();
        let removed = self.0.store.delete_source(package_id, source_path)?;
        self.0
            .state
            .borrow_mut()
            .synced
            .retain(|(id, _)| id != package_id);
        self.notify(package_id);
        let line = format!(
            "Framework package {package_id} is gone from {source_path}: {removed} stored snapshot(s) dropped and readers invalidated — its previous API is no longer served"
        );
        let _ = if removed > 0 {
            logger.warn(line, None)
        } else {
            logger.debug(line, None)
        };
        Ok(())
    }

    /// Stops the watcher and waits for a flush in flight.
    pub async fn stop(self) {
        let watcher = {
            let mut state = self.0.state.borrow_mut();
            if let Some(timer) = state.debounce.take() {
                timer.clear();
            }
            state.watcher.clone()
        };
        if let Some(watcher) = watcher {
            watcher.close().await;
            self.0.state.borrow_mut().watcher = None;
        }
        // Let a flush in flight finish, so the store is not closed under it.
        let chain = self.0.state.borrow().flush_chain.clone();
        match chain {
            Some(chain) => chain.await,
            None => yield_now().await,
        }
    }

    fn resolve_source_path(&self, package_id: &str) -> Option<String> {
        resolve_deps_source_path(&self.0.deps, package_id)
    }

    fn identify_package(&self, file_path: &str) -> Option<&'static str> {
        ["core", "modules", "mcp"].into_iter().find(|id| {
            self.resolve_source_path(id)
                .is_some_and(|root| !root.is_empty() && file_path.starts_with(&root))
        })
    }

    /// A shallow clone into the cache. The clone lands in a folder of its own, which replaces
    /// the cache only once it succeeded; a stale cache is served until then.
    async fn git_fallback_clone(
        self,
        config: FrameworkPackageConfig,
    ) -> Result<Option<(String, &'static str)>, StoreError> {
        let logger = get_logger_safe();
        let root = &self.0.config.git_cache_dir;
        let cache_dir = sb_js::path::join(&[root, &config.package_id]);

        let has_cache = exists(&cache_dir);
        if has_cache
            && let Some(mtime) = mtime_ms(&cache_dir)
            && date_now() - mtime < self.0.config.git_cache_max_age_ms
        {
            return Ok(Some((cache_dir, "cached")));
        }

        let clone_dir = format!(
            "{cache_dir}.clone-{}-{}",
            std::process::id(),
            sb_js::number::number_to_string(date_now())
        );
        let attempt: Result<(), String> = async {
            sb_sqlite::make_dirs(root).map_err(|e| e.message().to_owned())?;
            // Shallow, and over HTTPS only.
            let args = ["clone", "--depth", "1", "--", &config.repo_url, &clone_dir];
            run_git(args.iter().map(|a| (*a).to_owned()).collect()).await?;
            // Only now is the old cache replaced.
            remove_dir(&cache_dir).map_err(|e| e.message)?;
            rename(&clone_dir, &cache_dir).map_err(|e| e.message)
        }
        .await;

        match attempt {
            Ok(()) => {
                let _ = logger.debug(
                    format!(
                        "Git fallback: cloned {} to {cache_dir}",
                        config.display_name
                    ),
                    None,
                );
                Ok(Some((cache_dir, "git-clone")))
            }
            Err(message) => {
                remove_dir(&clone_dir)?;
                if has_cache && exists(&cache_dir) {
                    let _ = logger.warn(
                        format!(
                            "Git fallback clone failed for {}; using the stale cache at {cache_dir}: {message}",
                            config.display_name
                        ),
                        None,
                    );
                    return Ok(Some((cache_dir, "cached")));
                }
                let _ = logger.warn(
                    format!(
                        "Git fallback clone failed for {}: {message}",
                        config.display_name
                    ),
                    None,
                );
                Ok(None)
            }
        }
    }
}

/// `text.slice(0, 12)`.
fn short(text: &str) -> String {
    if len16(text) <= 12 {
        text.to_owned()
    } else {
        slice16(text, 0, Some(12)).into_owned()
    }
}

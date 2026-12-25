//! The manager: what it is built with, the lease it hands out, and the release of all of them.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_js::json::{self, Object, Value};
use sb_js::{path, trim};
use sb_log::logger::{Meta, MetaValue, error_value, get_logger_safe};
use sb_rt::{Task, all, date_now, start, yield_now};

use super::super::lease_code_index::{CodeIndex, register_checkout_code_index};
use super::super::lease_commit_ledger::clear_commit_ledger;
use super::super::lease_commit_list::read_lease_baseline;
use super::super::lease_copy_excludes::process_env;
use super::super::lease_seed_revision::{SeededLease, seeded_revision};
use super::super::lease_seed_sidecar::{
    LeaseBaseline, PersistedLeaseSeed, lease_seed_path, write_lease_seed,
};
use super::super::workspace_change_review::default_runner;
use super::WorkspaceCommandRunner;
use super::lease_handle::LeaseHandle;
use super::ownership::{LEASE_OWNER_FILE, lease_claim_path, salvage_key, slugify_segment};
use super::path_filter::{BASE_FALLBACK_COPY_EXCLUDES, is_inside_path};
use super::salvage::{list_orphaned_leases, salvage_orphaned_leases};
use super::seed_snapshot::{reconcile_seed_baseline, snapshot_mtimes, wait_for_seed_tick};
use super::seeding::temp_copy::create_temp_copy;
use super::seeding::worktree::{can_use_git_worktree, create_git_worktree};
use crate::error::{Error, Result};
use crate::fsx;

/// What a lease is asked for.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceLeaseRequest {
    pub label: Option<String>,
    pub worker_id: Option<String>,
    pub force_temp_copy: bool,
    pub source_root: Option<String>,
}

#[derive(Clone, Default)]
pub struct WorkspaceLeaseManagerOptions {
    pub project_root: String,
    pub lease_root: Option<String>,
    pub prefer_git_worktree: Option<bool>,
    pub command_runner: Option<WorkspaceCommandRunner>,
    pub worktree_timeout_ms: Option<f64>,
    /// Timeout for checking out submodules into a fresh worktree.
    pub submodule_timeout_ms: Option<f64>,
    /// Additional directory names to exclude from fallback temp-copy workspaces.
    pub additional_excludes: Option<Vec<String>>,
    /// How long publication waits for the project write lock.
    pub project_lock_timeout_ms: Option<f64>,
    /// The shared code index: a commit into the project updates it with what it published.
    pub code_index: Option<CodeIndex>,
}

const DEFAULT_WORKTREE_TIMEOUT_MS: f64 = 30_000.0;
const DEFAULT_SUBMODULE_TIMEOUT_MS: f64 = 300_000.0;

/// `os.tmpdir()`.
pub(super) fn os_tmpdir(env: &dyn Fn(&str) -> Option<String>) -> String {
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| env(name).filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "/tmp".to_owned());
    match dir.strip_suffix('/') {
        Some(shorter) if sb_js::len16(&dir) > 1 => shorter.to_owned(),
        _ => dir,
    }
}

thread_local! {
    /// Lease roots already salvaged by some manager in this process.
    static SALVAGED_LEASE_ROOTS: RefCell<HashSet<String>> = RefCell::default();
    /// The salvage in flight for a (lease root, project) pair, shared by every manager built
    /// against it.
    static SALVAGE_IN_FLIGHT: RefCell<HashMap<String, Task<()>>> = RefCell::default();
}

/// What a new process starts with.
#[cfg(any(test, feature = "test-hooks"))]
pub fn forget_salvaged_lease_roots() {
    SALVAGED_LEASE_ROOTS.with_borrow_mut(HashSet::clear);
    SALVAGE_IN_FLIGHT.with_borrow_mut(HashMap::clear);
}

pub(super) struct Inner {
    pub project_root: String,
    pub lease_root: String,
    pub prefer_git_worktree: bool,
    pub command_runner: WorkspaceCommandRunner,
    /// Lease path to shas of its commits that already landed on the project's HEAD.
    pub replayed_lease_commits: RefCell<HashMap<String, HashSet<String>>>,
    pub lease_baselines: RefCell<HashMap<String, Option<LeaseBaseline>>>,
    pub worktree_timeout_ms: f64,
    pub project_lock_timeout_ms: f64,
    pub code_index: Option<CodeIndex>,
    pub unregister_code_index: Option<Box<dyn Fn()>>,
    /// Leases whose commit list could not be read in full.
    pub unreadable_lease_commits: RefCell<HashSet<String>>,
    pub submodule_timeout_ms: f64,
    pub fallback_excludes: HashSet<String>,
    pub configured_heavy_excludes: HashSet<String>,
    pub active_leases: RefCell<LinkedHashMap<String, Rc<LeaseHandle>>>,
}

/// Hands out leases of a project and takes them back.
#[derive(Clone)]
pub struct WorkspaceLeaseManager {
    inner: Rc<Inner>,
}

impl WorkspaceLeaseManager {
    pub fn new(options: WorkspaceLeaseManagerOptions) -> Result<Self> {
        Self::new_in(options, &process_env)
    }

    /// [`Self::new`] with `env` as `process.env`.
    pub fn new_in(
        options: WorkspaceLeaseManagerOptions,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let named_root = options.lease_root.as_deref().is_some_and(|r| !r.is_empty());
        // Test isolation: under vitest the shared default root is refused.
        if env("VITEST").is_some_and(|v| !v.is_empty()) && !named_root {
            return Err(Error::Message(
                "WorkspaceLeaseManager under vitest must be given an isolated leaseRoot — the default root is shared with the live daemon".to_owned(),
            ));
        }
        if trim(&options.project_root).is_empty() {
            return Err(Error::Message("projectRoot is required".to_owned()));
        }

        let project_root = fsx::resolve(&[&options.project_root]);
        if !fsx::exists(&project_root) {
            return Err(Error::Message(format!(
                "Project root does not exist: {project_root}"
            )));
        }

        if options.lease_root.is_none()
            && (env("VITEST").is_some() || env("NODE_ENV").as_deref() == Some("test"))
        {
            return Err(Error::Message(
                "WorkspaceLeaseManager: tests must pass an explicit leaseRoot — the default is the machine-global production root, and constructing against it salvages (DELETES) live leases.".to_owned(),
            ));
        }
        let lease_root = match &options.lease_root {
            Some(root) => fsx::resolve(&[root]),
            None => fsx::resolve(&[&path::join(&[&os_tmpdir(env), "strada-workspaces"])]),
        };
        fsx::make_dirs(&lease_root)?;
        let additional = options.additional_excludes.unwrap_or_default();
        let fallback_excludes = BASE_FALLBACK_COPY_EXCLUDES
            .iter()
            .map(|name| (*name).to_owned())
            .chain(additional.iter().cloned())
            .collect();
        // An undo of published changes runs in the dashboard, which holds no index: it finds
        // this one by the checkout.
        let unregister = options
            .code_index
            .clone()
            .map(|index| register_checkout_code_index(&project_root, index));
        let inner = Rc::new(Inner {
            project_root,
            lease_root,
            prefer_git_worktree: options.prefer_git_worktree.unwrap_or(true),
            command_runner: options.command_runner.unwrap_or_else(default_runner),
            replayed_lease_commits: RefCell::default(),
            lease_baselines: RefCell::default(),
            worktree_timeout_ms: options
                .worktree_timeout_ms
                .unwrap_or(DEFAULT_WORKTREE_TIMEOUT_MS),
            project_lock_timeout_ms: options.project_lock_timeout_ms.unwrap_or(300_000.0),
            code_index: options.code_index,
            unregister_code_index: unregister,
            unreadable_lease_commits: RefCell::default(),
            submodule_timeout_ms: options
                .submodule_timeout_ms
                .unwrap_or(DEFAULT_SUBMODULE_TIMEOUT_MS),
            fallback_excludes,
            // Operator-configured heavy directories only: a derived lease still carries build
            // outputs like dist/.
            configured_heavy_excludes: additional.into_iter().collect(),
            active_leases: RefCell::default(),
        });
        // At construction there are by definition zero live leases: snapshot the list now and
        // salvage in the background.
        let key = salvage_key(&inner.lease_root, &inner.project_root);
        if SALVAGED_LEASE_ROOTS.with_borrow_mut(|all| all.insert(key.clone())) {
            let orphans = list_orphaned_leases(&inner);
            if !orphans.is_empty() {
                start_salvage(inner.clone(), orphans, key);
            }
        }
        Ok(WorkspaceLeaseManager { inner })
    }

    /// `acquireLease(request)`.
    pub fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> impl Future<Output = Result<Rc<dyn WorkspaceLease>>> + 'static {
        acquire_lease(self.inner.clone(), request)
    }

    /// `getActiveLeaseCount()`, which only tests ask.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn active_lease_count(&self) -> usize {
        self.inner.active_leases.borrow().len()
    }

    /// Release every outstanding lease, keeping the work in it.
    pub fn dispose(&self) -> impl Future<Output = ()> + 'static {
        dispose(self.inner.clone())
    }
}

#[cfg(any(test, feature = "test-hooks"))]
type SalvageStandIn = Rc<dyn Fn() -> Task<Result<()>>>;

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static SALVAGE_STAND_IN: RefCell<Option<SalvageStandIn>> = RefCell::default();
}

/// Puts a stand-in where the salvage of orphaned leases runs, for a test that holds or fails it.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_salvage_stand_in(stand_in: Option<SalvageStandIn>) {
    SALVAGE_STAND_IN.with_borrow_mut(|held| *held = stand_in);
}

/// `this.salvageOrphanedLeases(orphans)`.
fn salvage(inner: Rc<Inner>, orphans: Vec<String>) -> Task<Result<()>> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(stand_in) = SALVAGE_STAND_IN.with_borrow(Clone::clone) {
        return stand_in();
    }
    start(salvage_orphaned_leases(inner, orphans))
}

/// `salvageOrphanedLeases(orphans).catch(..).finally(..)`, kept for the leases that wait on it.
fn start_salvage(inner: Rc<Inner>, orphans: Vec<String>, key: String) {
    let running = salvage(inner, orphans);
    let salvage: Task<()> = Task::pending();
    let (done, slot) = (salvage.clone(), key.clone());
    sb_rt::detach("workspace lease salvage", async move {
        // Logged once here; a failed salvage is not a reason to refuse every later lease.
        if let Err(error) = running.await {
            let meta: Meta = [("error", MetaValue::from(error.to_string()))]
                .into_iter()
                .collect();
            let _ = get_logger_safe().warn("Orphaned workspace salvage failed", Some(meta));
        }
        yield_now().await;
        SALVAGE_IN_FLIGHT.with_borrow_mut(|all| all.remove(&slot));
        yield_now().await;
        done.settle(());
        Ok(())
    });
    SALVAGE_IN_FLIGHT.with_borrow_mut(|all| all.insert(key, salvage));
}

#[derive(Clone, Copy)]
enum Seeded {
    Worktree,
    Copy,
}

async fn acquire_lease(
    inner: Rc<Inner>,
    request: WorkspaceLeaseRequest,
) -> Result<Rc<dyn WorkspaceLease>> {
    // A salvage still writing a crashed owner's work into the project must finish before this
    // lease is seeded from it.
    let key = salvage_key(&inner.lease_root, &inner.project_root);
    let barrier = SALVAGE_IN_FLIGHT.with_borrow(|all| all.get(&key).cloned());
    if let Some(barrier) = barrier {
        barrier.await;
    }
    let id = random_uuid()?;
    let created_at = date_now();
    let named = |text: &Option<String>| {
        text.as_deref()
            .map(trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
    };
    let label = named(&request.label);
    let worker_id = named(&request.worker_id);
    let source_root = fsx::resolve(&[request
        .source_root
        .as_deref()
        .unwrap_or(&inner.project_root)]);
    if !fsx::exists(&source_root) {
        return Err(Error::Message(format!(
            "Workspace source root does not exist: {source_root}"
        )));
    }
    if source_root != inner.project_root
        && !is_inside_path(&inner.project_root, &source_root)
        && !is_inside_path(&inner.lease_root, &source_root)
    {
        return Err(Error::Message(format!(
            "Workspace source root must be inside the project root or lease root: {source_root}"
        )));
    }
    let base_name = slugify_segment(
        worker_id
            .as_deref()
            .or(label.as_deref())
            .unwrap_or("worker"),
    );
    let workspace_path = path::join(&[&inner.lease_root, &format!("{base_name}-{id}")]);
    let use_worktree = source_root == inner.project_root
        && inner.prefer_git_worktree
        && !request.force_temp_copy
        && start(can_use_git_worktree(inner.clone())).await?;

    // Claim ownership before the directory exists. The project travels in the record: the lease
    // root is machine-global.
    let mut record = Object::new();
    record.insert("pid", f64::from(std::process::id()));
    record.insert("startedAt", created_at);
    record.insert("projectRoot", inner.project_root.as_str());
    let owner_record = json::stringify(&Value::Object(record))?;
    // Best effort; an unclaimable lease degrades to the sidecar written after seeding.
    let _ = fsx::write(&lease_claim_path(&workspace_path), owner_record.as_bytes());

    // The project as the seeding saw it.
    let before_seed = start(snapshot_mtimes(
        inner.clone(),
        source_root.clone(),
        source_root.clone(),
        true,
    ))
    .await?;

    let seeding = async {
        let copy = || {
            start(create_temp_copy(
                inner.clone(),
                source_root.clone(),
                workspace_path.clone(),
            ))
        };
        if !use_worktree {
            return Ok((Seeded::Copy, copy().await?));
        }
        match start(create_git_worktree(inner.clone(), workspace_path.clone())).await {
            Ok(taken_from) => Ok((Seeded::Worktree, taken_from)),
            Err(_) => Ok((Seeded::Copy, copy().await?)),
        }
    };
    let seeded: Result<(Seeded, Option<String>)> = seeding.await;
    let (seeded, taken_from) = match seeded {
        Ok(seeded) => seeded,
        Err(error) => {
            // Seeding failed: the claim must not outlive the attempt.
            fsx::remove_file(&lease_claim_path(&workspace_path))?;
            fsx::remove_file(&lease_seed_path(&workspace_path))?;
            clear_commit_ledger(&workspace_path);
            return Err(error);
        }
    };
    let kind = match seeded {
        Seeded::Worktree => WorkspaceLeaseKind::GitWorktree,
        Seeded::Copy => WorkspaceLeaseKind::TempCopy,
    };

    // Ownership sidecar. Once it exists the pre-seed claim is retired. Best effort; an unownable
    // lease keeps its claim file as the signal.
    let owner_file = path::join(&[&workspace_path, LEASE_OWNER_FILE]);
    if fsx::write(&owner_file, owner_record.as_bytes()).is_ok()
        && fsx::remove_file(&lease_claim_path(&workspace_path)).is_ok()
        && fsx::remove_file(&lease_seed_path(&workspace_path)).is_ok()
    {
        clear_commit_ledger(&workspace_path);
    }

    // Two snapshots, both taken after seeding: the workspace as the agent received it, and the
    // project as it stood when the lease was taken.
    let lease_seed = Rc::new(
        start(snapshot_mtimes(
            inner.clone(),
            workspace_path.clone(),
            workspace_path.clone(),
            false,
        ))
        .await?,
    );
    let mut source_seed = start(snapshot_mtimes(
        inner.clone(),
        source_root.clone(),
        source_root.clone(),
        true,
    ))
    .await?;
    let moved = reconcile_seed_baseline(&before_seed, &mut source_seed);
    if moved > 0 {
        let meta: Meta = [
            ("sourceRoot", MetaValue::from(source_root.as_str())),
            ("count", MetaValue::from(moved as f64)),
        ]
        .into_iter()
        .collect();
        get_logger_safe().info(
            "Files changed in the project while the lease was being seeded",
            Some(meta),
        )?;
    }
    let source_seed = Rc::new(RefCell::new(source_seed));
    // For a file whose stamp moved, `<seedHead>:<path>` is what the lease was given.
    let seed_head = start(seeded_revision(
        inner.command_runner.clone(),
        SeededLease {
            source_root: source_root.clone(),
            workspace_path: workspace_path.clone(),
            worktree: kind == WorkspaceLeaseKind::GitWorktree,
            taken_from,
            lease_seed: lease_seed.clone(),
            source_seed: source_seed.clone(),
        },
    ))
    .await?;
    let source_seed = Rc::new(source_seed.take());
    let baseline = if kind == WorkspaceLeaseKind::GitWorktree {
        start(read_lease_baseline(
            inner.command_runner.clone(),
            workspace_path.clone(),
            inner.worktree_timeout_ms,
        ))
        .await?
    } else {
        None
    };
    inner
        .lease_baselines
        .borrow_mut()
        .insert(workspace_path.clone(), baseline.clone());
    write_lease_seed(
        &workspace_path,
        &PersistedLeaseSeed {
            seed_head: seed_head.clone(),
            lease_seed: (*lease_seed).clone(),
            source_seed: (*source_seed).clone(),
            baseline,
            revision_unrecorded: false,
        },
    );
    start(wait_for_seed_tick(
        workspace_path.clone(),
        lease_seed.clone(),
    ))
    .await?;

    let lease = Rc::new(LeaseHandle {
        inner: inner.clone(),
        id: id.clone(),
        kind,
        source_root,
        path: workspace_path,
        label,
        worker_id,
        created_at,
        lease_seed,
        source_seed,
        seed_head,
        released: Cell::new(false),
    });
    inner.active_leases.borrow_mut().insert(id, lease.clone());
    Ok(lease)
}

/// Version 4, as `crypto.randomUUID`.
pub(super) fn random_uuid() -> Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| Error::Message(e.to_string()))?;
    let mut text = String::with_capacity(36);
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = match i {
            6 => (*byte & 0x0f) | 0x40,
            8 => (*byte & 0x3f) | 0x80,
            _ => *byte,
        };
        if matches!(i, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        text.push_str(&format!("{byte:02x}"));
    }
    Ok(text)
}

/// Commit and release one lease at shutdown; it is kept when its work has not been published.
async fn dispose_lease(lease: Rc<LeaseHandle>) -> Result<()> {
    let committing = lease.clone();
    let keep = match start(async move { committing.commit().await }).await {
        Ok(result) => {
            if !result.written.is_empty()
                || !result.conflicts.is_empty()
                || !result.failed.is_empty()
            {
                let meta: Meta = [
                    ("leaseId", MetaValue::from(lease.id.as_str())),
                    ("written", MetaValue::from(result.written.len() as f64)),
                    ("conflicts", MetaValue::from(result.conflicts.len() as f64)),
                    ("failed", MetaValue::from(result.failed.len() as f64)),
                ]
                .into_iter()
                .collect();
                get_logger_safe().info("Workspace committed during shutdown", Some(meta))?;
            }
            let unpreserved = result.conflicts.len() as f64 - result.quarantined;
            if !result.failed.is_empty() {
                Some(format!(
                    "{} file(s) could not be written",
                    result.failed.len()
                ))
            } else if unpreserved > 0.0 {
                Some(format!(
                    "{} conflicted file(s) exist only in the workspace",
                    sb_js::number::number_to_string(unpreserved)
                ))
            } else {
                None
            }
        }
        Err(error) => {
            let meta: Meta = [
                ("leaseId", MetaValue::from(lease.id.as_str())),
                (
                    "err",
                    error_value(
                        error.name.as_str(),
                        error.message.as_str(),
                        None,
                        error.code.as_deref().map(MetaValue::from),
                        None,
                    ),
                ),
            ]
            .into_iter()
            .collect();
            get_logger_safe().warn(
                "Workspace could not be committed during shutdown",
                Some(meta),
            )?;
            Some(format!("the commit threw ({})", error.message))
        }
    };
    if let Some(keep) = keep {
        let meta: Meta = [
            ("leaseId", MetaValue::from(lease.id.as_str())),
            ("path", MetaValue::from(lease.path.as_str())),
            ("reason", MetaValue::from(keep)),
        ]
        .into_iter()
        .collect();
        get_logger_safe().error(
            "Workspace KEPT at shutdown — its work has not been published",
            Some(meta),
        )?;
        return Ok(());
    }
    let releasing = lease.clone();
    start(async move { releasing.release().await }).await?;
    Ok(())
}

async fn dispose(inner: Rc<Inner>) {
    if let Some(unregister) = &inner.unregister_code_index {
        unregister();
    }
    let leases: Vec<Rc<LeaseHandle>> = inner.active_leases.borrow().values().cloned().collect();
    inner.active_leases.borrow_mut().clear();
    // `Promise.allSettled`: a lease that fails does not stop the others.
    let running = leases
        .into_iter()
        .map(|lease| {
            start(async move {
                let _ = dispose_lease(lease).await;
            })
        })
        .collect();
    all(running).await;
}

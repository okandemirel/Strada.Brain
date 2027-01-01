//! "workspace commit verdict reaches the caller" and "a delegated sub-agent works in its
//! caller's tree".

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_contracts::agents::multi::delegation::delegation_types::DelegationCommit;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::{AppError, LocalFuture};
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::{date_now, sleep, start};
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseManagerOptions, WorkspaceLeaseRequest,
};

use super::*;
use sb_orchestrate::agents::multi::delegation::delegation_manager::LeaseSource;

pub(super) type Commit =
    Rc<dyn Fn() -> LocalFuture<'static, Result<WorkspaceCommitResult, AppError>>>;

pub(super) fn commits(result: WorkspaceCommitResult) -> Commit {
    Rc::new(move || {
        let result = result.clone();
        Box::pin(async move { Ok(result) })
    })
}

/// A lease manager of one scripted lease, counting what is done with it.
pub(super) struct FakeLeases {
    source_root: String,
    lease_root: String,
    path: String,
    commit: Commit,
    /// How long `acquireLease` waits before it answers.
    acquire_ms: f64,
    pub(super) requests: RefCell<Vec<WorkspaceLeaseRequest>>,
    pub(super) commits: Cell<usize>,
    pub(super) releases: Cell<usize>,
    pub(super) disposals: Cell<usize>,
    /// What happened, in order.
    pub(super) order: Rc<RefCell<Vec<&'static str>>>,
}

impl FakeLeases {
    pub(super) fn new(commit: Commit) -> Rc<Self> {
        Self::at(
            "/test/project",
            "/tmp/leases",
            "/tmp/leases/lease-1",
            0.0,
            commit,
        )
    }

    pub(super) fn at(
        source_root: &str,
        lease_root: &str,
        path: &str,
        acquire_ms: f64,
        commit: Commit,
    ) -> Rc<Self> {
        Rc::new(FakeLeases {
            source_root: source_root.to_owned(),
            lease_root: lease_root.to_owned(),
            path: path.to_owned(),
            commit,
            acquire_ms,
            requests: RefCell::default(),
            commits: Cell::new(0),
            releases: Cell::new(0),
            disposals: Cell::new(0),
            order: Rc::default(),
        })
    }
}

struct Lease(Rc<FakeLeases>);

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease-1".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        self.0.source_root.clone()
    }
    fn lease_root(&self) -> String {
        self.0.lease_root.clone()
    }
    fn path(&self) -> String {
        self.0.path.clone()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        date_now()
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        self.0.commits.set(self.0.commits.get() + 1);
        self.0.order.borrow_mut().push("commit");
        (self.0.commit)().await
    }
    async fn release(&self) -> Result<(), AppError> {
        self.0.releases.set(self.0.releases.get() + 1);
        self.0.order.borrow_mut().push("release");
        Ok(())
    }
}

/// The fake as the manager's lease manager; the case keeps its own handle on the counts.
pub(super) struct Shared(pub(super) Rc<FakeLeases>);

impl LeaseSource for Shared {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        self.0.requests.borrow_mut().push(request);
        let leases = self.0.clone();
        Box::pin(async move {
            if leases.acquire_ms > 0.0 {
                sleep(leases.acquire_ms).await;
            }
            Ok(Rc::new(Lease(leases)) as Rc<dyn WorkspaceLease>)
        })
    }
    fn dispose(&self) -> LocalFuture<'static, ()> {
        self.0.disposals.set(self.0.disposals.get() + 1);
        Box::pin(async {})
    }
}

impl World {
    /// A manager whose lease manager is `leases`.
    pub(super) fn leased(self: &Rc<Self>, leases: &Rc<FakeLeases>) -> Rc<DelegationManager> {
        let source = Rc::new(Shared(leases.clone()));
        self.manager(|o| o.workspace_lease_manager = Some(source))
    }
}

fn create() -> DelegationRequest {
    request("code_review", "Create Telescope.cs")
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_owned()).collect()
}

// ─── the commit verdict ──────────────────────────────────────────────────────

#[test]
fn tells_the_parent_which_deletions_were_not_applied_and_carries_the_commit_in_metadata() {
    run(async || {
        let w = world();
        let leases = FakeLeases::new(commits(WorkspaceCommitResult {
            written: strings(&["Assets/Scripts/Lens.cs"]),
            removed: strings(&["Assets/Old.asmdef"]),
            ..clean_commit()
        }));
        let result = w.leased(&leases).delegate(create()).await.unwrap();

        assert_eq!(leases.commits.get(), 1);
        assert_eq!(leases.releases.get(), 1);
        let content = result.content.to_string_lossy();
        assert!(content.contains(DONE));
        assert!(content.contains("LEFT IN PLACE in the project"));
        assert!(content.contains("Assets/Old.asmdef"));
        assert_eq!(
            result.metadata.commit,
            Some(DelegationCommit {
                written: 1.0,
                conflicts: Vec::new(),
                failed: Vec::new(),
                removed: strings(&["Assets/Old.asmdef"]),
                quarantined_under: None,
            })
        );
    });
}

#[test]
fn a_commit_that_published_nothing_fails_the_delegation_and_keeps_the_lease() {
    run(async || {
        let w = world();
        let leases = FakeLeases::new(commits(WorkspaceCommitResult {
            failed: strings(&[
                "(the whole commit): the project write lock could not be taken — another writer holds it",
            ]),
            ..clean_commit()
        }));
        let error = refused(w.leased(&leases).delegate(create()).await);

        assert!(error.contains("did not publish"), "{error}");
        assert!(error.contains("project write lock"), "{error}");
        assert_eq!(leases.releases.get(), 0);
        // A pricier tier would redo the work only to lose it the same way.
        assert_eq!(leases.requests.borrow().len(), 1);
        assert_eq!(w.history()[0].status, "failed");
        assert!(w.completed_events().is_empty());
        assert!(!w.failed_reasons().is_empty());
    });
}

#[test]
fn a_conflict_that_could_not_be_quarantined_fails_the_delegation_and_keeps_the_lease() {
    run(async || {
        let w = world();
        let leases = FakeLeases::new(commits(WorkspaceCommitResult {
            written: strings(&["Assets/Scripts/Lens.cs"]),
            conflicts: strings(&["Assets/Scripts/Telescope.cs"]),
            ..clean_commit()
        }));
        let error = refused(w.leased(&leases).delegate(create()).await);
        assert!(error.contains("did not publish"), "{error}");
        assert!(error.contains("could not be preserved"), "{error}");
        assert_eq!(leases.releases.get(), 0);
    });
}

fn write(path: impl AsRef<Path>, text: &str) {
    std::fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A folder, resolved (`/var` is a link on macOS).
fn folder() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = sb_log::node_fs::canonicalize(dir.path()).unwrap();
    (dir, path)
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn a_kept_sub_agent_lease_drops_its_engine_caches_and_keeps_its_work() {
    run(async || {
        let (_dir, lease_root) = folder();
        let lease = lease_root.join("lease-1");
        write(lease.join("Library/Artifacts/blob"), "cache");
        write(
            lease.join("Assets/Scripts/Telescope.cs"),
            "class Telescope {}",
        );
        let w = world();
        let leases = FakeLeases::at(
            "/test/project",
            &text(&lease_root),
            &text(&lease),
            0.0,
            commits(WorkspaceCommitResult {
                conflicts: strings(&["Assets/Scripts/Telescope.cs"]),
                ..clean_commit()
            }),
        );
        let error = refused(w.leased(&leases).delegate(create()).await);
        assert!(error.contains("could not be preserved"), "{error}");
        assert_eq!(leases.releases.get(), 0);
        assert!(!lease.join("Library").exists());
        assert!(lease.join("Assets/Scripts/Telescope.cs").exists());
    });
}

#[test]
fn a_quarantined_conflict_fails_the_delegation_and_the_lease_goes_quarantine_holds_the_bytes() {
    run(async || {
        let w = world();
        let under = "/test/project/.strada/lease-conflicts/lease-1";
        let leases = FakeLeases::new(commits(WorkspaceCommitResult {
            conflicts: strings(&["Assets/Scripts/Telescope.cs"]),
            conflicts_quarantined_under: Some(under.to_owned()),
            quarantined: 1.0,
            ..clean_commit()
        }));
        let error = refused(w.leased(&leases).delegate(create()).await);
        assert!(error.contains("did not publish"), "{error}");
        assert!(error.contains("Assets/Scripts/Telescope.cs"), "{error}");
        // The parent learns where its sub-agent's version went.
        assert!(error.contains(under), "{error}");
        assert_eq!(leases.releases.get(), 1);
    });
}

fn recorder_conflict(marked: bool) -> Result<(), String> {
    let out: Rc<RefCell<Option<Result<(), String>>>> = Rc::default();
    let outcome = out.clone();
    run(async move || {
        let (_dir, lease_root) = folder();
        let lease = lease_root.join("lease-1");
        let frame = "Recordings/playthrough/frame_s00_00012.png";
        std::fs::create_dir_all(lease.join("Recordings/playthrough")).unwrap();
        if marked {
            write(
                lease.join("Recordings/playthrough/.strada-recording"),
                "Written by Strada.MCP\n",
            );
        }
        let w = world();
        let leases = FakeLeases::at(
            "/test/project",
            &text(&lease_root),
            &text(&lease),
            0.0,
            commits(WorkspaceCommitResult {
                written: strings(&["Assets/Scripts/Telescope.cs"]),
                conflicts: strings(&[frame]),
                quarantined: 1.0,
                ..clean_commit()
            }),
        );
        let result = w.leased(&leases).delegate(create()).await;
        *outcome.borrow_mut() = Some(result.map(|_| ()).map_err(|e| e.message));
    });
    out.take().unwrap()
}

#[test]
fn a_conflict_on_a_recorder_frame_publishes_by_the_recorders_marker_in_the_sub_agents_lease() {
    assert_eq!(recorder_conflict(true), Ok(()));
}

#[test]
fn a_conflict_on_a_recorder_frame_fails_by_the_recorders_marker_in_the_sub_agents_lease() {
    let error = recorder_conflict(false).unwrap_err();
    assert!(error.contains("did not publish"), "{error}");
    assert!(error.contains("frame_s00_00012"), "{error}");
}

#[test]
fn names_where_the_work_is_kept_inside_the_300_characters_swarm_reports() {
    run(async || {
        let w = world();
        let leases = FakeLeases::new(commits(WorkspaceCommitResult {
            failed: (0..6)
                .map(|i| {
                    format!("Assets/Scripts/Generated/Observatory/LensMountingController{i}.cs (EACCES: permission denied)")
                })
                .collect(),
            ..clean_commit()
        }));
        let error = refused(w.leased(&leases).delegate(create()).await);
        assert!(error.contains("did not publish"), "{error}");
        // `String(err)` starts with the error's name.
        let reported: Vec<u16> = format!("Error: {error}").encode_utf16().take(300).collect();
        assert!(String::from_utf16_lossy(&reported).contains("/tmp/leases/lease-1"));
        assert_eq!(leases.releases.get(), 0);
    });
}

#[test]
fn a_failed_sub_agent_whose_commit_published_nothing_keeps_its_lease_too() {
    run(async || {
        let w = world();
        w.run_with(fails("Model failed"));
        let leases = FakeLeases::new(commits(WorkspaceCommitResult {
            failed: strings(&["Assets/Scripts/Telescope.cs"]),
            ..clean_commit()
        }));
        let mut premium = create();
        premium.r#type = "premium_task".to_owned();
        let error = refused(w.leased(&leases).delegate(premium).await);
        assert!(error.contains("Model failed"), "{error}");
        assert_eq!(leases.commits.get(), 1);
        assert_eq!(leases.releases.get(), 0);
    });
}

#[test]
fn adds_nothing_to_a_clean_commit_beyond_the_applied_count() {
    run(async || {
        let w = world();
        let leases = FakeLeases::new(commits(WorkspaceCommitResult {
            written: strings(&["Assets/Scripts/Telescope.cs"]),
            ..clean_commit()
        }));
        let result = w.leased(&leases).delegate(create()).await.unwrap();
        assert!(!result.content.to_string_lossy().contains("NOT applied"));
        let commit = result.metadata.commit.unwrap();
        assert_eq!(commit.written, 1.0);
        assert!(commit.conflicts.is_empty());
    });
}

#[test]
fn fails_the_delegation_when_the_commit_itself_throws_the_work_was_discarded() {
    run(async || {
        let w = world();
        let throws: Commit =
            Rc::new(|| Box::pin(async { Err(AppError::new("EACCES: project root not writable")) }));
        let leases = FakeLeases::new(throws);
        let error = refused(w.leased(&leases).delegate(create()).await);
        assert!(error.contains("commit failed"), "{error}");
        assert!(error.contains("EACCES"), "{error}");
        // The commit never finished: the lease is the only copy of the work.
        assert_eq!(leases.releases.get(), 0);
        assert_eq!(w.history()[0].status, "failed");
        assert!(w.completed_events().is_empty());
    });
}

// ─── with real leases ────────────────────────────────────────────────────────

fn real_leases(
    project: &Path,
    lease_root: &Path,
    lock_ms: Option<f64>,
) -> Rc<WorkspaceLeaseManager> {
    Rc::new(
        WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            project_root: text(project),
            lease_root: Some(text(lease_root)),
            prefer_git_worktree: Some(false),
            project_lock_timeout_ms: lock_ms,
            ..WorkspaceLeaseManagerOptions::default()
        })
        .unwrap(),
    )
}

struct Real(Rc<WorkspaceLeaseManager>);

impl LeaseSource for Real {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        LeaseSource::acquire_lease(&*self.0, request)
    }
    fn dispose(&self) -> LocalFuture<'static, ()> {
        LeaseSource::dispose(&*self.0)
    }
}

fn isolated(
    w: &Rc<World>,
    project: &Path,
    leases: &Rc<WorkspaceLeaseManager>,
) -> Rc<DelegationManager> {
    let source = Rc::new(Real(leases.clone()));
    let project = text(project);
    w.manager(|o| {
        o.project_path = project;
        o.workspace_lease_manager = Some(source);
    })
}

/// A run that writes `file` into its tree and says `said`; the tree it ran in.
fn writes(
    w: &World,
    file: &'static str,
    content: &'static str,
    said: &'static str,
) -> Rc<RefCell<PathBuf>> {
    let workspace: Rc<RefCell<PathBuf>> = Rc::default();
    let seen = workspace.clone();
    w.run_with(script(move |call| {
        let tree = PathBuf::from(&call.options.project_path);
        write(tree.join(file), content);
        *seen.borrow_mut() = tree;
        async move {
            call.say(said).await;
            Ok(completed(said))
        }
    }));
    workspace
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap()
}

const TELESCOPE: &str = "Assets/Scripts/Telescope.cs";

#[test]
fn with_a_real_lease_another_writer_holding_the_project_lock_leaves_the_sub_agents_file_in_its_workspace()
 {
    run_real(async || {
        let (_project_dir, project) = folder();
        let (_lease_dir, lease_root) = folder();
        let leases = real_leases(&project, &lease_root, Some(300.0));
        let w = world();
        let workspace = writes(
            &w,
            TELESCOPE,
            "the sub-agent's telescope",
            "I created Telescope.cs",
        );
        let root = text(&project);
        let other = start(async move {
            let options = LockOptions {
                timeout_ms: Some(1_000.0),
                stale_ms: None,
            };
            Rc::new(acquire_project_write_lock(&root, options).await)
        })
        .await;
        assert!(other.acquired);
        let manager = isolated(&w, &project, &leases);
        let mut request = create();
        request.tool_context.project_path = text(&project);

        let error = refused(manager.delegate(request).await);
        assert!(error.contains("did not publish"), "{error}");

        assert!(!project.join(TELESCOPE).exists());
        let workspace = workspace.borrow().clone();
        assert_eq!(read(workspace.join(TELESCOPE)), "the sub-agent's telescope");
        // …and the kept lease is still the manager's to publish once the lock is free.
        other.release();
        start(leases.dispose()).await;
        assert_eq!(read(project.join(TELESCOPE)), "the sub-agent's telescope");
    });
}

// ─── the caller's tree ───────────────────────────────────────────────────────

fn leased_caller() -> ToolContext {
    ToolContext {
        project_path: "/tmp/leases/task-1".to_owned(),
        working_directory: "/tmp/leases/task-1".to_owned(),
        source_project_path: Some("/test/project".to_owned()),
        ..tool_context()
    }
}

fn delegate_from(context: ToolContext) -> DelegationRequest {
    DelegationRequest {
        tool_context: context,
        ..request("code_review", "Review Telescope.cs")
    }
}

fn capturing() -> Rc<FakeLeases> {
    FakeLeases::at(
        "/tmp/leases/task-1",
        "/tmp/leases",
        "/tmp/leases/delegation-1",
        0.0,
        commits(clean_commit()),
    )
}

#[test]
fn seeds_the_sub_agents_lease_from_the_callers_lease_never_the_project_root() {
    run(async || {
        let w = world();
        let leases = capturing();
        w.leased(&leases)
            .delegate(delegate_from(leased_caller()))
            .await
            .unwrap();
        let requests = leases.requests.borrow();
        assert_eq!(
            requests[0].source_root.as_deref(),
            Some(sb_js::path::resolve(&["/tmp/leases/task-1"], cwd).as_str())
        );
        assert!(requests[0].force_temp_copy);
    });
}

#[test]
fn a_caller_working_in_the_project_itself_still_leases_the_project() {
    run(async || {
        let w = world();
        let leases = capturing();
        w.leased(&leases)
            .delegate(delegate_from(tool_context()))
            .await
            .unwrap();
        assert_eq!(leases.requests.borrow()[0].source_root, None);
    });
}

#[test]
fn without_isolation_the_sub_agent_runs_in_the_callers_tree_not_the_project_root() {
    run(async || {
        let w = world();
        w.manager(|_| {})
            .delegate(delegate_from(leased_caller()))
            .await
            .unwrap();
        assert_eq!(
            w.made.borrow()[0].project_path,
            sb_js::path::resolve(&["/tmp/leases/task-1"], cwd)
        );
    });
}

/// A project with one file, its lease manager and the caller's own lease.
struct Nested {
    project: PathBuf,
    leases: Rc<WorkspaceLeaseManager>,
    task: Rc<dyn WorkspaceLease>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

async fn nested(lock_ms: Option<f64>) -> Nested {
    let (project_dir, project) = folder();
    let (lease_dir, lease_root) = folder();
    write(project.join("Assets/Scripts/Lens.cs"), "lens");
    let leases = real_leases(&project, &lease_root, lock_ms);
    let task = start(leases.acquire_lease(WorkspaceLeaseRequest {
        label: Some("task".to_owned()),
        ..WorkspaceLeaseRequest::default()
    }))
    .await
    .unwrap();
    Nested {
        project,
        leases,
        task,
        _dirs: (project_dir, lease_dir),
    }
}

impl Nested {
    fn request(&self) -> DelegationRequest {
        delegate_from(ToolContext {
            project_path: self.task.path(),
            working_directory: self.task.path(),
            source_project_path: Some(text(&self.project)),
            ..tool_context()
        })
    }
}

#[test]
fn with_real_leases_the_sub_agent_sees_the_callers_edit_and_publishes_into_the_callers_lease() {
    run_real(async || {
        let n = nested(None).await;
        let task = PathBuf::from(n.task.path());
        // The caller's own, unpublished edit.
        write(task.join(TELESCOPE), "the caller's telescope");

        let saw: Rc<Cell<bool>> = Rc::default();
        let seen = saw.clone();
        let w = world();
        w.run_with(script(move |call| {
            let tree = PathBuf::from(&call.options.project_path);
            seen.set(tree.join(TELESCOPE).exists());
            write(
                tree.join("Assets/Scripts/TelescopeReview.cs"),
                "// reviewed",
            );
            async move {
                call.say("reviewed").await;
                Ok(completed("reviewed"))
            }
        }));
        isolated(&w, &n.project, &n.leases)
            .delegate(n.request())
            .await
            .unwrap();

        assert!(
            saw.get(),
            "the reviewer measured a tree without the caller's edit"
        );
        assert_eq!(
            read(task.join("Assets/Scripts/TelescopeReview.cs")),
            "// reviewed"
        );
        assert!(
            !n.project.join("Assets/Scripts/TelescopeReview.cs").exists(),
            "published behind the caller's lease"
        );
        start(n.leases.dispose()).await;
    });
}

#[test]
fn a_kept_nested_lease_outlives_its_callers_lease_shutdown_keeps_it_never_publishes_into_a_ghost() {
    run_real(async || {
        let n = nested(Some(300.0)).await;
        let w = world();
        let workspace = writes(
            &w,
            "Assets/Scripts/New.cs",
            "the delegate's file",
            "created New.cs",
        );
        let manager = isolated(&w, &n.project, &n.leases);
        let root = n.task.path();
        let caller_lock = start(async move {
            let options = LockOptions {
                timeout_ms: Some(1_000.0),
                stale_ms: None,
            };
            Rc::new(acquire_project_write_lock(&root, options).await)
        })
        .await;
        let error = refused(manager.delegate(n.request()).await);
        caller_lock.release();
        assert!(error.contains("did not publish"), "{error}");
        // The normal end of the caller's task.
        let task = n.task.clone();
        start(async move { task.commit().await }).await.unwrap();
        let task = n.task.clone();
        start(async move { task.release().await }).await.unwrap();

        start(n.leases.dispose()).await;

        assert!(
            !Path::new(&n.task.path()).exists(),
            "the shutdown commit re-created the released caller lease"
        );
        let workspace = workspace.borrow().clone();
        assert_eq!(
            read(workspace.join("Assets/Scripts/New.cs")),
            "the delegate's file",
            "the only copy was released"
        );
    });
}

/// What `path.resolve` asks for a path with no drive.
fn cwd() -> String {
    let cwd = std::env::current_dir().unwrap();
    cwd.to_str().unwrap().to_owned()
}

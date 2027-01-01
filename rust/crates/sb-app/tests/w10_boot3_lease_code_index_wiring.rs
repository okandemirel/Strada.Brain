//! `src/core/bootstrap-stages/lease-code-index-wiring.test.ts`: a lease's commit updates the code
//! index only when its manager was given one, so each manager here is the one the stage itself
//! built, taken from the options it hands its consumer.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "w10_boot3_support/agents.rs"]
mod agents;
#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    MultiAgentDelegationStageDeps, TaskRuntimeStageDeps,
};
use sb_app::core::bootstrap_stages::stage_agents::initialize_multi_agent_delegation_stage;
use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegationManager, LeaseSource as DelegateLeases,
};
use sb_tasks::tasks::background_executor::{BackgroundExecutor, LeaseSource};
use sb_workspace::agents::multi::lease_code_index::{CodeIndex, PublishedCodeIndex};
use sb_workspace::agents::multi::lease_seed_sidecar::{PersistedLeaseSeed, write_lease_seed};
use sb_workspace::agents::multi::workspace_change_review::{UndoOptions, UndoStatus, apply_undo};
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;
use sb_workspace::core::bootstrap_stages::workspace_lease_setup::workspace_lease_manager_or_none;
use stage::{Boot, boot};
use w10_boot3_support::{TempDir, resolved, run};

const REL: &str = "Assets/Scripts/Pantry/SpiceRack.cs";
const SOURCE: &str = "namespace Pantry\n{\n    public static class SpiceRack\n    {\n        public const int Jars = 24;\n    }\n}\n";

/// `vi.stubEnv("WORKSPACE_LEASE_ROOT", …)`: the process's variable, held by one case at a time.
struct LeaseRoot(#[allow(dead_code)] MutexGuard<'static, ()>);

impl LeaseRoot {
    #[allow(unsafe_code)]
    fn stub(path: &str) -> Self {
        static ENVIRONMENT: Mutex<()> = Mutex::new(());
        let held = ENVIRONMENT.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: every case of this file holds `ENVIRONMENT`, and reads go through std.
        unsafe { std::env::set_var("WORKSPACE_LEASE_ROOT", path) };
        Self(held)
    }
}

impl Drop for LeaseRoot {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { std::env::remove_var("WORKSPACE_LEASE_ROOT") };
    }
}

#[derive(Default)]
struct Index {
    indexed: RefCell<Vec<(String, String)>>,
    removed: RefCell<Vec<String>>,
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for Recording {
    async fn index_file(&self, file_path: &str, content: &str) -> Result<(), AppError> {
        self.0
            .indexed
            .borrow_mut()
            .push((file_path.to_owned(), content.to_owned()));
        Ok(())
    }
    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        self.0.removed.borrow_mut().push(file_path.to_owned());
        Ok(())
    }
}

struct Recording(Rc<Index>);

struct Setup {
    root: String,
    project: String,
    index: Rc<Index>,
    _env: LeaseRoot,
    _dir: TempDir,
}

/// A project, its own lease root, and a recording index.
fn setup() -> Setup {
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let project = sb_js::path::join(&[&root, "pantry"]);
    std::fs::create_dir_all(format!("{project}/Assets")).unwrap();
    let env = LeaseRoot::stub(&format!("{root}/leases"));
    Setup {
        root,
        project,
        index: Rc::default(),
        _env: env,
        _dir: dir,
    }
}

impl Setup {
    fn code_index(&self) -> CodeIndex {
        Rc::new(Recording(self.index.clone()))
    }

    fn assert_indexed(&self) {
        let expected = (sb_js::path::join(&[&self.project, REL]), SOURCE.to_owned());
        assert!(
            self.index.indexed.borrow().contains(&expected),
            "{:?}",
            self.index.indexed.borrow()
        );
    }
}

fn temp_copy() -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        force_temp_copy: true,
        ..WorkspaceLeaseRequest::default()
    }
}

fn put(path: &str, content: &str) {
    std::fs::create_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Publishes one new C# file into the lease.
async fn publish_through(lease: Rc<dyn WorkspaceLease>) {
    put(&format!("{}/{REL}", lease.path()), SOURCE);
    let result = lease.commit().await.unwrap();
    lease.release().await.unwrap();
    // `path.relative` names what was written.
    assert_eq!(result.written, [sb_js::path::normalize(REL)]);
}

#[test]
fn the_runtime_stage_a_task_lease_s_publication_is_indexed_under_the_project_s_path() {
    let s = setup();
    let (project, code_index) = (s.project.clone(), s.code_index());
    run(async move {
        let handed: Rc<RefCell<Option<Rc<dyn LeaseSource>>>> = Rc::default();
        let seen = handed.clone();
        let booted = boot(Boot {
            code_index: Some(code_index),
            configure: Some(Box::new(move |config, _| {
                config.unity_project_path = project;
            })),
            deps: TaskRuntimeStageDeps {
                create_background_executor: Some(Box::new(move |options| {
                    seen.borrow_mut()
                        .clone_from(&options.workspace_lease_manager);
                    Rc::new(BackgroundExecutor::new(options))
                })),
                ..TaskRuntimeStageDeps::default()
            },
            ..Boot::default()
        })
        .await;
        let manager = handed.borrow_mut().take();
        let manager = manager.expect("the stage built a lease manager");
        publish_through(manager.acquire_lease(temp_copy()).await.unwrap()).await;
        manager.dispose().await.unwrap();
        booted.close().await;
    });
    s.assert_indexed();
}

#[test]
fn the_agents_stage_a_delegate_lease_s_publication_is_indexed_under_the_project_s_path() {
    let s = setup();
    let (project, code_index) = (s.project.clone(), s.code_index());
    run(async move {
        let handed: Rc<RefCell<Option<Rc<dyn DelegateLeases>>>> = Rc::default();
        let seen = handed.clone();
        let deps = MultiAgentDelegationStageDeps {
            create_delegation_manager: Some(Box::new(move |options| {
                seen.borrow_mut()
                    .clone_from(&options.workspace_lease_manager);
                DelegationManager::new(options)
            })),
            ..MultiAgentDelegationStageDeps::default()
        };
        let (agents, mut params) = agents::params(|config, _| {
            agents::with_delegation(config);
            config.unity_project_path = project;
        });
        params.code_index = Some(code_index);
        let result = initialize_multi_agent_delegation_stage(params, &deps)
            .await
            .unwrap();
        let manager = handed.borrow_mut().take();
        let manager = manager.expect("the stage built a lease manager");
        publish_through(manager.acquire_lease(temp_copy()).await.unwrap()).await;
        manager.dispose().await;
        agents::close(&result, agents).await;
    });
    s.assert_indexed();
}

#[test]
fn the_manager_both_stages_build_salvages_a_crashed_lease_into_their_index_and_an_undo_from_the_dashboard_reaches_it()
 {
    let s = setup();
    // A crashed run's lease, waiting under WORKSPACE_LEASE_ROOT for the next start.
    let orphan = format!(
        "{}/leases/task-1-0f8fad5b-d9cb-469f-a165-70867728950e",
        s.root
    );
    put(&format!("{orphan}/{REL}"), SOURCE);
    put(
        &format!("{orphan}/.strada-lease-owner.json"),
        &format!(
            r#"{{"pid":2147483000,"startedAt":1,"projectRoot":"{}"}}"#,
            s.project.replace('\\', r"\\")
        ),
    );
    write_lease_seed(&orphan, &PersistedLeaseSeed::default());

    let (project, code_index) = (s.project.clone(), s.code_index());
    let added = "Assets/Scripts/Pantry/SaltCellar.cs";
    run(async move {
        // What both stages call with their code index.
        let manager = workspace_lease_manager_or_none(
            &project,
            &|message, _| panic!("{message}"),
            "Workspace isolation disabled",
            Some(code_index),
        )
        .expect("the stage helper built a lease manager");
        // A lease is seeded only after the salvage the constructor started is over.
        let first = LeaseSource::acquire_lease(&manager, temp_copy())
            .await
            .unwrap();
        first.release().await.unwrap();
        assert_eq!(
            std::fs::read_to_string(format!("{project}/{REL}")).unwrap(),
            SOURCE
        );

        // A publication, then its undo the way the dashboard asks for it.
        let lease = LeaseSource::acquire_lease(&manager, temp_copy())
            .await
            .unwrap();
        put(
            &format!("{}/{added}", lease.path()),
            &SOURCE.replace("SpiceRack", "SaltCellar"),
        );
        let published = lease.commit().await.unwrap();
        lease.release().await.unwrap();
        assert_eq!(published.written, [sb_js::path::normalize(added)]);
        let undone = apply_undo(
            project.clone(),
            published.change_review.unwrap().id,
            UndoOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(undone.status, UndoStatus::Undone);
        LeaseSource::dispose(&manager).await.unwrap();
    });
    s.assert_indexed();
    assert!(
        s.index
            .removed
            .borrow()
            .contains(&sb_js::path::join(&[&s.project, added]))
    );
}

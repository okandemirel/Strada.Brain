//! The cases of `kept-lease.test.ts` and `lease-code-index.test.ts` that go through the lease
//! manager.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::Slashed as _;
use common::native;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use common::*;
use lease::*;
use sb_contracts::AppError;
use sb_workspace::agents::multi::kept_lease::{KeptLease, shed_kept_lease};
use sb_workspace::agents::multi::lease_code_index::{CodeIndex, PublishedCodeIndex};
use sb_workspace::agents::multi::lease_copy_excludes::workspace_copy_excludes;
use sb_workspace::core::bootstrap_stages::workspace_lease_setup::create_workspace_lease_manager;

#[test]
fn still_publishes_the_work_and_reports_no_deletion_in_a_temp_copy_and_a_git_worktree() {
    for git_worktree in [false, true] {
        let temp = TempDir::new().unwrap();
        let (project, lease_root) = (native(temp.join("project")), native(temp.join("leases")));
        put(&project, "Assets/A.cs", "class A {}");
        // A project that TRACKS an excluded name: the case where a seed entry under it could
        // read as an agent deletion.
        put(&project, "UserSettings/prefs.asset", "prefs");
        if git_worktree {
            init_repo(&project);
            commit_all(&project, "initial");
        }
        let env = move |name: &str| (name == "WORKSPACE_LEASE_ROOT").then(|| lease_root.clone());
        let manager = create_workspace_lease_manager(&project, Some(&env), None).unwrap();
        let excludes = workspace_copy_excludes(&env);
        run(async move {
            let lease = manager
                .acquire_lease(WorkspaceLeaseRequest {
                    label: Some("kept".to_owned()),
                    ..Default::default()
                })
                .await
                .unwrap();
            let path = lease.path();
            // The git row must really be a worktree, not a temp-copy fallback.
            assert_eq!(exists(&path, ".git"), git_worktree);
            // What the engine leaves in a lease, then the agent's work.
            put(&path, "Library/cache.bin", "cache");
            put(&path, "UserSettings/prefs.asset", "prefs");
            put(&path, "Assets/New.cs", "class New {}");

            let kept = KeptLease {
                path,
                lease_root: lease.lease_root(),
            };
            let shed = shed_kept_lease(&kept, Some(&excludes)).unwrap();
            for name in ["Library", "UserSettings"] {
                assert!(shed.removed.iter().any(|r| r == name), "{:?}", shed.removed);
            }

            let result = lease.commit().await.unwrap().slashed();

            assert!(result.written.iter().any(|w| w == "Assets/New.cs"));
            assert_eq!(result.removed, Vec::<String>::new());
            assert_eq!(result.deleted, Vec::<String>::new());
            assert_eq!(read(&project, "UserSettings/prefs.asset"), "prefs");
            assert_eq!(read(&project, "Assets/New.cs"), "class New {}");
            lease.release().await.unwrap();
            manager.dispose().await;
        });
    }
}

#[derive(Default)]
struct Index {
    files: RefCell<BTreeMap<String, String>>,
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for Index {
    async fn index_file(&self, path: &str, content: &str) -> Result<(), AppError> {
        self.files
            .borrow_mut()
            .insert(path.to_owned(), content.to_owned());
        Ok(())
    }
    async fn remove_file(&self, path: &str) -> Result<(), AppError> {
        self.files.borrow_mut().remove(path);
        Ok(())
    }
}

#[test]
fn a_crashed_run_s_lease_that_the_next_start_salvages_is_in_code_search_as_soon_as_the_salvage_is_over()
 {
    const OVEN: &str = "Assets/Scripts/Kitchen/OvenRules.cs";
    const MIXER: &str = "Assets/Scripts/Kitchen/DoughMixer.cs";
    const PROOFER: &str = "Assets/Scripts/Kitchen/ProofingBox.cs";
    let temp = TempDir::new().unwrap();
    let project = native(temp.join("bakery"));
    let index = Rc::new(Index::default());
    for (rel, body) in [(OVEN, "LoavesPerTray = 12"), (MIXER, "FlourPerBatch = 900")] {
        let file = native(put(&project, rel, body));
        index.files.borrow_mut().insert(file, body.to_owned());
    }
    let code_index: CodeIndex = index.clone();
    let options = move |project: &str, lease_root: String| WorkspaceLeaseManagerOptions {
        project_root: project.to_owned(),
        lease_root: Some(lease_root),
        prefer_git_worktree: Some(false),
        code_index: Some(code_index.clone()),
        ..Default::default()
    };
    let (first_root, restart_root) = (
        native(temp.join("leases")),
        native(temp.join("leases-after-restart")),
    );
    std::fs::create_dir_all(&restart_root).unwrap();
    run(async move {
        let first = WorkspaceLeaseManager::new(options(&project, first_root)).unwrap();
        let lease = first.acquire_lease(request("worker")).await.unwrap();
        put(&lease.path(), PROOFER, "ProofMinutes = 45");
        // The owner died without release(): its pid is gone. Salvage runs once per lease root
        // per process, so the orphan moves to a root this process has never built a manager for.
        let die = |file: &str| {
            let Ok(text) = std::fs::read_to_string(file) else {
                return;
            };
            let (before, from_pid) = text.split_once("\"pid\":").unwrap();
            let (_, after) = from_pid.split_once(',').unwrap();
            let dead = format!("{before}\"pid\":4194303,{after}");
            std::fs::write(file, dead).unwrap();
        };
        die(&format!("{}/.strada-lease-owner.json", lease.path()));
        die(&format!("{}.claim.json", lease.path()));
        let from = lease.path();
        let orphan = format!(
            "{restart_root}/{}",
            from.rsplit_once(std::path::MAIN_SEPARATOR).unwrap().1
        );
        std::fs::rename(&from, &orphan).unwrap();
        std::fs::rename(format!("{from}.seed.json"), format!("{orphan}.seed.json")).unwrap();
        let claim = format!("{from}.claim.json");
        if std::path::Path::new(&claim).exists() {
            std::fs::rename(claim, format!("{orphan}.claim.json")).unwrap();
        }

        let restarted = WorkspaceLeaseManager::new(options(&project, restart_root)).unwrap();
        // A lease is seeded only after the salvage the constructor started is over.
        let next = restarted
            .acquire_lease(WorkspaceLeaseRequest {
                force_temp_copy: true,
                ..Default::default()
            })
            .await
            .unwrap();
        next.release().await.unwrap();
        assert!(!std::path::Path::new(&orphan).exists());
        assert_eq!(read(&project, PROOFER), "ProofMinutes = 45");

        let keys: Vec<String> = index.files.borrow().keys().cloned().collect();
        let mut expected = [OVEN, MIXER, PROOFER].map(|rel| native(format!("{project}/{rel}")));
        expected.sort();
        assert_eq!(keys, expected);
        restarted.dispose().await;
    });
}

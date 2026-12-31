//! `src/campaign/campaign-manager-dispose.test.ts`.

use sb_contracts::tasks::types::TaskStatus;

use super::{Rig, run_test};

#[test]
fn detaches_from_task_events_and_closes_its_store() {
    run_test(async {
        let rig = Rig::new("");
        let manager = rig.manager();
        manager.attach_events();
        assert_eq!(rig.tasks.listener_count("task:failed"), 1);

        manager.dispose().unwrap();

        for status in [
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Blocked,
            TaskStatus::Cancelled,
        ] {
            let event = format!("task:{}", status.as_str());
            assert_eq!(rig.tasks.listener_count(&event), 0);
        }
        assert!(!rig.storage.is_open());
        // Idempotent, and a late attach does not resubscribe a disposed manager.
        manager.dispose().unwrap();
        manager.attach_events();
        assert_eq!(rig.tasks.listener_count("task:failed"), 0);
    });
}

#[test]
fn closes_the_project_databases_it_opened_on_first_use_and_does_not_reopen_them() {
    run_test(async {
        let rig = Rig::new("");
        let manager = rig.manager();
        let ledger = manager.ledger().unwrap();
        let packages = manager.package_store().unwrap();

        manager.dispose().unwrap();

        let error = ledger.for_milestone("c1", "m1").unwrap_err().to_string();
        assert!(error.to_lowercase().contains("not open"), "{error}");
        let error = packages.latest("c1").unwrap_err().to_string();
        assert!(error.to_lowercase().contains("not open"), "{error}");
        assert!(manager.ledger().is_none());
        assert!(manager.package_store().is_none());
    });
}

#[test]
fn stops_an_artifact_digest_still_reading_a_slow_build() {
    run_test(async {
        let rig = Rig::new("");
        let artifact = rig.path("Build/Game.bin");
        std::fs::create_dir_all(rig.path("Build")).unwrap();
        // Large enough that the digest is still reading when dispose() comes.
        std::fs::write(&artifact, vec![7u8; 64 * 1024 * 1024]).unwrap();
        let manager = rig.manager();
        let reading = manager.clone();
        let digest = sb_rt::start(async move { reading.digest_artifact(Some(artifact)).await });
        sb_rt::yield_now().await;

        manager.dispose().unwrap().await;

        // The read stopped and the file is closed before dispose() returns: nothing of it is
        // still running. A read cut short is not the artifact's digest.
        assert!(digest.is_settled());
        assert_eq!(digest.await, None);
    });
}

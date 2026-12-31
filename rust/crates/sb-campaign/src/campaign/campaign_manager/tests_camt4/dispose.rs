//! `src/campaign/campaign-manager-dispose.test.ts`.

use super::{Rig, run_test};

const ENDINGS: [&str; 4] = [
    "task:completed",
    "task:failed",
    "task:blocked",
    "task:cancelled",
];

#[test]
fn detaches_from_task_events_and_closes_its_store() {
    run_test(async {
        let rig = Rig::new("");
        let manager = rig.manager();
        manager.attach_events();
        // One listener on each way a task ends, and no other.
        for event in ENDINGS {
            assert_eq!(rig.tasks.listener_count(event), 1, "{event}");
        }
        assert_eq!(rig.tasks.listeners(), 4);

        let disposed = manager.dispose().unwrap();

        for event in ENDINGS {
            assert_eq!(rig.tasks.listener_count(event), 0);
        }
        assert_eq!(rig.tasks.listeners(), 0);
        assert!(!rig.storage.is_open());
        // Idempotent, and a late attach does not resubscribe a disposed manager.
        manager.dispose().unwrap();
        manager.attach_events();
        assert_eq!(rig.tasks.listener_count("task:failed"), 0);
        // Both disposals come to an end, and a third leaves it as it is.
        disposed.await;
        manager.dispose().unwrap().await;
        manager.attach_events();
        assert_eq!(rig.tasks.listeners(), 0);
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

/// Wait for a digest to end, and answer how many turns that took.
async fn turns_until_ended(digest: &sb_rt::Task<Option<String>>) -> usize {
    let mut turns = 0;
    while !digest.is_settled() {
        sb_rt::set_immediate().await;
        turns += 1;
    }
    turns
}

#[test]
fn stops_an_artifact_digest_still_reading_a_slow_build() {
    run_test(async {
        let rig = Rig::new("");
        std::fs::create_dir_all(rig.path("Build")).unwrap();
        let manager = rig.manager();
        let read = |name: &str| {
            let artifact = rig.path(&format!("Build/{name}"));
            // Read a piece a turn: many turns to read whole.
            std::fs::write(&artifact, vec![7u8; 32 * 1024 * 1024]).unwrap();
            let reading = manager.clone();
            sb_rt::start(async move { reading.digest_artifact(Some(artifact)).await })
        };
        let whole = read("Whole.bin");
        let turns = turns_until_ended(&whole).await;
        assert!(whole.await.is_some());

        let digest = read("Game.bin");
        for _ in 0..turns / 4 {
            sb_rt::set_immediate().await;
        }
        assert!(!digest.is_settled());

        let disposed = manager.dispose().unwrap();
        // The read in flight runs out and no other starts.
        let after = turns_until_ended(&digest).await;
        assert!(after < turns / 4, "{after} of {turns} turns");
        disposed.await;
        // A read cut short is not the artifact's digest.
        assert_eq!(digest.await, None);
    });
}

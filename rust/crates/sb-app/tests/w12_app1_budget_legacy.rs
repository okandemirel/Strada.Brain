//! W12-APP1, F3.15: a `budget_owners` table from before `registered_at` is migrated, and its
//! owner keeps its headroom under the wallet the composition builds
//! (`unified-budget-manager.adversarial.test.ts`, "a registry row from before this column exists
//! migrates, and still keeps its owner's headroom").
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_app::core::budget_storage::{BudgetBus, BudgetDaemonStorage};
use sb_budget::budget::budget_config_store::BudgetConfigUpdate;
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::owner::OWNER_HEARTBEAT_TTL_MS;
use sb_budget::budget::unified_budget_manager::{BudgetGateOptions, UnifiedBudgetManager};
use sb_records::daemon::daemon_storage::{BudgetReservationUpsert, DaemonStorage};
use sb_replay::TempDir;
use sb_sqlite::Db;

#[test]
fn a_registry_row_from_before_the_column_migrates_and_keeps_its_owners_headroom() {
    let dir = TempDir::new().unwrap();
    let path = format!("{}/legacy.db", dir.path());
    // As in the original: a process that is really running and is not this one, so the pid probe
    // proves nothing and the wallet's own heartbeat does not write over its row.
    let pid = std::os::unix::process::parent_id();
    let db = Db::spawn().unwrap();
    let raw = db.open(&path).unwrap();
    let heartbeat = sb_rt::date_now() - 2.0 * OWNER_HEARTBEAT_TTL_MS;
    db.with(&raw, move |c| {
        sb_sqlite::exec(
            c,
            "CREATE TABLE budget_owners (owner_pid INTEGER PRIMARY KEY, owner_generation TEXT \
             NOT NULL, heartbeat_at INTEGER NOT NULL)",
        )?;
        sb_sqlite::run(
            c,
            "INSERT INTO budget_owners VALUES (?, ?, ?)",
            &[f64::from(pid).into(), "gen-legacy".into(), heartbeat.into()],
        )?;
        Ok::<_, sb_sqlite::DbError>(())
    })
    .unwrap();
    db.close(&raw).unwrap();

    let legacy =
        Rc::new(DaemonStorage::new(db, path).with_strada_home(format!("{}/home", dir.path())));
    legacy.initialize().unwrap();
    legacy.migrate_agent_budget().unwrap();
    legacy.migrate_budget_source().unwrap();
    let owners = legacy.list_budget_owners().unwrap();
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].owner_pid, f64::from(pid));
    assert_eq!(owners[0].owner_generation, "gen-legacy");
    assert_eq!(owners[0].registered_at, None);

    sb_rt::run(async move {
        let manager = UnifiedBudgetManager::new(
            Rc::new(BudgetDaemonStorage(legacy.clone())),
            Rc::new(BudgetBus(sb_contracts::core::event_bus::typed_event_bus())),
            Some(Rc::new(|_: &str| None)),
            Default::default(),
        );
        manager
            .update_config(&BudgetConfigUpdate {
                daily_limit_usd: Some(1.0),
                ..BudgetConfigUpdate::default()
            })
            .unwrap();
        legacy
            .upsert_budget_reservation(&BudgetReservationUpsert {
                id: "claim".to_owned(),
                source: "chat".to_owned(),
                source_id: None,
                estimate_usd: 0.75,
                charged_usd: 0.0,
                owner_pid: f64::from(pid),
                owner_generation: Some("gen-a".to_owned()),
                owner_host: None,
                created_at: sb_rt::date_now(),
                last_activity_at: None,
            })
            .unwrap();
        assert_eq!(
            manager.reconcile_orphaned_reservations().unwrap().orphans,
            0
        );
        assert!(
            !manager
                .can_spend(0.5, BudgetSource::Chat, None, BudgetGateOptions::default())
                .unwrap()
        );
    })
    .unwrap();
}

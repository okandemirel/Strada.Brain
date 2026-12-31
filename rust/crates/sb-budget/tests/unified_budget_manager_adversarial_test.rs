//! `src/budget/unified-budget-manager.adversarial.test.ts`, over the SQLite stand-in for
//! `DaemonStorage`. The schema migration itself is the storage's, a later unit.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::daemon_storage::DaemonStorage;
use common::{Bus, TempDir, advance, close_to, no_env, on_virtual_time};
use sb_budget::budget::budget_config_store::{BudgetConfigUpdate, SubLimitsUpdate};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::owner::{OWNER_HEARTBEAT_TTL_MS, OwnerRow};
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::{
    BudgetGateOptions, BudgetProcessIdentity, BudgetProcessOptions, BudgetStorage,
    OutstandingFilter, OwnerProbe, UnifiedBudgetManager,
};
use sb_budget::daemon::budget::budget_tracker::TrackerStorage;
use sb_js::json::Value;
use sb_log::node_process::host_name;

use BudgetSource::{Agent, Chat, Daemon};

const HOUR: f64 = 60.0 * 60.0 * 1000.0;
const DAY: f64 = 24.0 * HOUR;
const FORTY_FIVE_DAYS: f64 = 45.0 * DAY;
const DEAD_PID: f64 = 99_999_999.0;
const OTHER_HOST: &str = "build-box-2";

fn own_pid() -> f64 {
    f64::from(std::process::id())
}

#[cfg(unix)]
fn other_pid() -> u32 {
    std::os::unix::process::parent_id()
}

/// The standard library names no parent here: a child that waits on a pipe of this process,
/// and so ends with it, is the other process that is running.
#[cfg(not(unix))]
fn other_pid() -> u32 {
    static OTHER: std::sync::OnceLock<std::process::Child> = std::sync::OnceLock::new();
    OTHER
        .get_or_init(|| {
            std::process::Command::new("cmd")
                .args(["/d", "/c", "pause"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .id()
}

/// A pid that is really running and is not ours, so the PID probe proves nothing.
fn parent_pid() -> f64 {
    f64::from(other_pid())
}

struct Fixture {
    dir: TempDir,
    storage: Rc<DaemonStorage>,
    manager: UnifiedBudgetManager,
}

fn open(path: &std::path::Path) -> Rc<DaemonStorage> {
    Rc::new(DaemonStorage::open(&path.to_string_lossy()))
}

fn manager_on(storage: Rc<DaemonStorage>, options: BudgetProcessOptions) -> UnifiedBudgetManager {
    UnifiedBudgetManager::new(storage, Rc::new(Bus::default()), Some(no_env()), options)
}

fn identified(pid: f64, generation: &str, host: Option<&str>) -> BudgetProcessOptions {
    BudgetProcessOptions {
        identity: Some(BudgetProcessIdentity {
            pid,
            generation: generation.to_owned(),
            host: host.map(str::to_owned),
        }),
        is_owner_alive: None,
    }
}

fn observed_by(probe: impl Fn(&BudgetProcessIdentity) -> bool + 'static) -> BudgetProcessOptions {
    let probe: OwnerProbe = Rc::new(probe);
    BudgetProcessOptions {
        identity: None,
        is_owner_alive: Some(probe),
    }
}

fn limits(daily: Option<f64>, monthly: Option<f64>) -> BudgetConfigUpdate {
    BudgetConfigUpdate {
        daily_limit_usd: daily,
        monthly_limit_usd: monthly,
        ..BudgetConfigUpdate::default()
    }
}

fn subs(update: BudgetConfigUpdate, daemon: f64, agent: f64) -> BudgetConfigUpdate {
    BudgetConfigUpdate {
        sub_limits: Some(SubLimitsUpdate {
            daemon_daily_usd: Some(daemon),
            agent_default_usd: Some(agent),
            verification_pct: Some(0.15),
        }),
        ..update
    }
}

/// `beforeEach`.
fn fixture() -> Fixture {
    let dir = TempDir::new("budget-r9");
    let storage = open(&dir.path().join("daemon.db"));
    let manager = manager_on(storage.clone(), BudgetProcessOptions::default());
    manager
        .update_config(&subs(limits(Some(1.0), None), 0.75, 0.75))
        .unwrap();
    Fixture {
        dir,
        storage,
        manager,
    }
}

fn row(id: &str, source: &str, estimate: f64, pid: f64, created_at: f64) -> ReservationRow {
    ReservationRow {
        id: id.to_owned(),
        source: source.to_owned(),
        estimate_usd: estimate,
        owner_pid: pid,
        created_at,
        ..ReservationRow::default()
    }
}

impl Fixture {
    fn connect(&self) -> Rc<DaemonStorage> {
        open(&self.dir.path().join("daemon.db"))
    }

    fn upsert(&self, row: ReservationRow) {
        self.storage.upsert_budget_reservation(row).unwrap();
    }

    fn orphan(&self) {
        self.upsert(ReservationRow {
            source_id: Some("alice".to_owned()),
            ..row("orphan", "agent", 0.75, DEAD_PID, sb_rt::date_now())
        });
    }

    /// A reservation of `pid`'s incarnation `generation` on the chat source.
    fn claim(&self, id: &str, pid: f64, generation: &str, host: Option<&str>, at: f64) {
        self.upsert(ReservationRow {
            owner_generation: Some(generation.to_owned()),
            owner_host: host.map(str::to_owned),
            ..row(id, "chat", 0.75, pid, at)
        });
    }

    fn touch(&self, pid: f64, generation: &str, at: f64, host: &str) {
        self.storage
            .touch_budget_owner(pid, generation, at, host)
            .unwrap();
    }

    /// `touchBudgetOwner` with its default host.
    fn touch_here(&self, pid: f64, generation: &str, at: f64) {
        self.touch(pid, generation, at, "");
    }

    fn rows(&self) -> Vec<ReservationRow> {
        self.storage.list_budget_reservations().unwrap()
    }

    fn owners_of(&self, pid: f64) -> Vec<OwnerRow> {
        let owners = self.storage.list_budget_owners().unwrap();
        owners.into_iter().filter(|o| o.owner_pid == pid).collect()
    }

    fn recorded(&self) -> f64 {
        TrackerStorage::sum_budget_since(&*self.storage, 0.0).unwrap()
    }

    fn orphans(&self) -> usize {
        orphans(&self.manager)
    }

    fn can(&self, usd: f64, source: BudgetSource) -> bool {
        can(&self.manager, usd, source)
    }

    fn set(&self, update: BudgetConfigUpdate) {
        self.manager.update_config(&update).unwrap();
    }

    /// Makes the owner of `id` a process that is not running, of an incarnation that is gone.
    fn crash(&self, id: &str) {
        self.storage
            .run(
                "UPDATE budget_reservations SET owner_generation = 'dead', owner_pid = 99999999 WHERE id = ?",
                vec![Value::from(id)],
            )
            .unwrap();
    }
}

fn orphans(manager: &UnifiedBudgetManager) -> usize {
    manager.reconcile_orphaned_reservations().unwrap().orphans
}

fn can(manager: &UnifiedBudgetManager, usd: f64, source: BudgetSource) -> bool {
    manager
        .can_spend(usd, source, None, BudgetGateOptions::default())
        .unwrap()
}

fn can_agent(manager: &UnifiedBudgetManager, usd: f64, id: &str) -> bool {
    manager
        .can_spend(usd, Agent, Some(id), BudgetGateOptions::default())
        .unwrap()
}

fn global(manager: &UnifiedBudgetManager) -> bool {
    manager
        .is_global_exceeded(BudgetGateOptions::default())
        .unwrap()
}

fn source_exceeded(manager: &UnifiedBudgetManager, source: BudgetSource, id: Option<&str>) -> bool {
    manager
        .is_source_exceeded(source, id, BudgetGateOptions::default())
        .unwrap()
}

fn admit(
    manager: &UnifiedBudgetManager,
    usd: f64,
    source: BudgetSource,
    id: Option<&str>,
) -> Option<String> {
    manager.reserve_if_affordable(usd, source, id)
}

fn outstanding(manager: &UnifiedBudgetManager) -> f64 {
    manager
        .outstanding_usd(OutstandingFilter::default())
        .unwrap()
}

fn daily_used(manager: &UnifiedBudgetManager) -> f64 {
    manager.get_snapshot().unwrap().global.daily.used_usd
}

fn reconciled(manager: &UnifiedBudgetManager) -> f64 {
    manager
        .get_snapshot()
        .unwrap()
        .estimates
        .unwrap()
        .reconciled_usd
}

fn charging(id: &str) -> CostMetadata {
    CostMetadata {
        reservation_id: Some(id.to_owned()),
        ..CostMetadata::default()
    }
}

fn alice(id: Option<&str>) -> CostMetadata {
    CostMetadata {
        agent_id: Some("alice".to_owned()),
        reservation_id: id.map(str::to_owned),
        ..CostMetadata::default()
    }
}

// ── round 9 bounded budget fixes ──

#[test]
fn n5_recovered_liability_consumes_the_originating_agent_limit() {
    let f = fixture();
    f.orphan();
    f.orphans();
    assert!(source_exceeded(&f.manager, Agent, Some("alice")));
    assert!(!f.can(0.3, Chat));
}

#[test]
fn n5_recovery_does_not_consume_another_agent_limit() {
    let f = fixture();
    f.orphan();
    f.orphans();
    assert!(!source_exceeded(&f.manager, Agent, Some("bob")));
    assert!(can_agent(&f.manager, 0.1, "bob"));
}

#[test]
fn n6_admits_exact_global_fits_and_rejects_proposals_above_source_headroom() {
    let f = fixture();
    assert!(admit(&f.manager, 1.0, Chat, None).is_some());
    for row in f.rows() {
        f.manager.release(&row.id);
    }
    assert_eq!(admit(&f.manager, 0.76, Agent, Some("alice")), None);
    assert_eq!(admit(&f.manager, 0.76, Daemon, None), None);
}

#[test]
fn n6_guards_one_cent_over_exact_source_fits_monthly_fits_and_explicit_zero_freezes() {
    let f = fixture();
    assert_eq!(admit(&f.manager, 1.01, Chat, None), None);
    assert!(can_agent(&f.manager, 0.75, "alice"));
    assert!(f.can(0.75, Daemon));
    f.set(limits(Some(-1.0), Some(1.0)));
    assert!(f.can(1.0, Chat));
    assert!(!f.can(1.01, Chat));
    for frozen in [limits(Some(0.0), Some(-1.0)), limits(Some(-1.0), Some(0.0))] {
        f.set(frozen);
        assert_eq!(admit(&f.manager, 0.0, Chat, None), None);
        assert_eq!(admit(&f.manager, 0.01, Daemon, None), None);
    }
}

#[test]
fn n4_failed_durable_admission_returns_no_authorization_and_no_local_reservation() {
    let f = fixture();
    *f.storage.fail_upsert.borrow_mut() = Some("disk full".to_owned());
    assert_eq!(admit(&f.manager, 0.25, Chat, None), None);
    assert_eq!(f.manager.reservation_count(), 0);
    assert!(f.rows().is_empty());
}

#[test]
fn n4_successful_durable_admission_authorizes_exactly_the_persisted_reservation() {
    let f = fixture();
    let id = admit(&f.manager, 0.25, Chat, None).unwrap();
    let rows = f.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].estimate_usd, 0.25);
    assert_eq!(f.manager.reservation_count(), 1);
}

#[test]
fn n2_cost_and_charged_amount_roll_back_together_on_reservation_update_failure() {
    let f = fixture();
    let id = f.manager.reserve(0.75, Chat, None).unwrap();
    f.storage
        .exec("CREATE TRIGGER fail_charge BEFORE UPDATE ON budget_reservations BEGIN SELECT RAISE(ABORT, 'injected charge failure'); END")
        .unwrap();
    let error = f
        .manager
        .record_cost(0.2, Chat, &charging(&id))
        .unwrap_err();
    assert!(error.to_string().contains("injected charge failure"));
    assert_eq!(f.recorded(), 0.0);
    assert_eq!(f.rows()[0].charged_usd, 0.0);
    assert_eq!(outstanding(&f.manager), 0.75);
}

#[test]
fn n2_interrupted_reconciliation_rolls_back_and_a_retry_books_only_once() {
    let f = fixture();
    f.orphan();
    *f.storage.fail_reconcile.borrow_mut() = Some("interrupted claim".to_owned());
    let error = f.manager.reconcile_orphaned_reservations().unwrap_err();
    assert!(error.to_string().contains("interrupted claim"));
    assert_eq!(f.recorded(), 0.0);
    let rows = f.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reconciled_at, None);
    f.orphans();
    f.orphans();
    assert_eq!(f.recorded(), 0.0);
    assert_eq!(reconciled(&f.manager), 0.75);
}

#[test]
fn n2_successful_charges_shrink_liability_and_competing_stale_reconcilers_cannot_duplicate_recovery()
 {
    let f = fixture();
    let id = f.manager.reserve(0.75, Chat, None).unwrap();
    f.manager.record_cost(0.2, Chat, &charging(&id)).unwrap();
    assert_eq!(f.recorded(), 0.2);
    assert_eq!(f.rows()[0].charged_usd, 0.2);
    f.manager.release(&id);
    f.orphan();
    let other = manager_on(f.connect(), BudgetProcessOptions::default());
    let competed = Rc::new(Cell::new(None));
    let seen = competed.clone();
    *f.storage.after_list.borrow_mut() = Some(Box::new(move |_| {
        seen.set(Some(orphans(&other)));
    }));
    assert_eq!(f.orphans(), 0);
    assert_eq!(competed.get(), Some(1));
    assert_eq!(f.recorded(), 0.2);
    assert_eq!(reconciled(&f.manager), 0.75);
}

#[test]
fn n2_a_released_row_in_a_stale_recovery_list_cannot_be_charged() {
    let f = fixture();
    f.orphan();
    let other = f.connect();
    *f.storage.after_list.borrow_mut() = Some(Box::new(move |_| {
        other.delete_budget_reservation("orphan").unwrap();
    }));
    assert_eq!(f.orphans(), 0);
    assert_eq!(f.recorded(), 0.0);
}

#[test]
fn n3_two_managers_sharing_sqlite_cannot_reserve_more_than_the_wallet() {
    let f = fixture();
    let other = manager_on(f.connect(), BudgetProcessOptions::default());
    assert!(admit(&f.manager, 0.75, Chat, None).is_some());
    assert_eq!(admit(&other, 0.75, Chat, None), None);
    assert_eq!(outstanding(&other), 0.75);
}

#[test]
fn n3_a_reused_pid_with_a_different_generation_is_recovered_after_boot() {
    let f = fixture();
    f.orphan();
    f.storage
        .run(
            "UPDATE budget_reservations SET owner_pid = ?, owner_generation = 'previous-incarnation', created_at = ?, claim_seq = 1 WHERE id = 'orphan'",
            vec![
                Value::Number(own_pid()),
                Value::Number(sb_rt::date_now() - 60_000.0),
            ],
        )
        .unwrap();
    assert_eq!(f.orphans(), 1);
}

#[test]
fn n3_admission_reconciles_owners_that_die_after_boot() {
    let f = fixture();
    let alive = Rc::new(Cell::new(true));
    let crashed = manager_on(f.connect(), identified(12345.0, "first-incarnation", None));
    let still = alive.clone();
    let observer = manager_on(
        f.storage.clone(),
        observed_by(move |o| still.get() && o.generation == "first-incarnation"),
    );
    let id = crashed.reserve(0.75, Chat, None).unwrap();
    assert_eq!(orphans(&observer), 0);
    alive.set(false);
    admit(&observer, 0.1, Chat, None);
    let row = f.rows().into_iter().find(|r| r.id == id).unwrap();
    assert!(row.reconciled_at.is_some());
}

#[test]
fn n3_live_generations_keep_durable_headroom_even_when_wedged_and_release_restores_exact_fit() {
    on_virtual_time(async {
        let f = fixture();
        let owner = manager_on(f.connect(), identified(12345.0, "still-live", None));
        let observer = manager_on(
            f.storage.clone(),
            observed_by(|o| o.pid == 12345.0 && o.generation == "still-live"),
        );
        let id = owner.reserve(0.75, Chat, None).unwrap();
        advance(40.0 * DAY).await;
        assert_eq!(orphans(&observer), 0);
        assert_eq!(admit(&observer, 0.26, Chat, None), None);
        let exact = admit(&observer, 0.25, Chat, None).unwrap();
        observer.release(&exact);
        owner.release(&id);
        assert!(admit(&observer, 1.0, Chat, None).is_some());
    });
}

#[test]
fn n3_admission_holds_sqlite_writer_ownership_during_check_and_reserve() {
    let f = fixture();
    let other = f.connect();
    other.exec("PRAGMA busy_timeout = 0").unwrap();
    let contended = Rc::new(Cell::new(false));
    let seen = contended.clone();
    *f.storage.before_upsert.borrow_mut() = Some(Box::new(move |_| {
        if other.budget_transaction(&mut || Ok(())).is_err() {
            seen.set(true);
        }
    }));
    assert!(admit(&f.manager, 0.25, Chat, None).is_some());
    assert!(contended.get());
}

#[test]
fn n1_recovery_reports_an_estimate_without_inventing_a_provider_charge() {
    let f = fixture();
    f.orphan();
    f.orphans();
    let snapshot = f.manager.get_snapshot().unwrap();
    assert_eq!(snapshot.global.daily.used_usd, 0.0);
    assert_eq!(snapshot.global.monthly.used_usd, 0.0);
    let entries = f
        .storage
        .all("SELECT * FROM budget_entries", Vec::new())
        .unwrap();
    assert!(entries.is_empty());
    let estimates = snapshot.estimates.unwrap();
    assert_eq!(estimates.outstanding_usd, 0.75);
    assert_eq!(estimates.reconciled_usd, 0.75);
    assert_eq!(estimates.by_agent.get("alice"), Some(&Value::Number(0.75)));
    assert!(!f.can(0.26, Chat));
}

#[test]
fn n1_partial_and_over_estimate_charges_stay_evidenced_while_old_uncertainty_protects_the_wallet() {
    on_virtual_time(async {
        let f = fixture();
        let id = f.manager.reserve(0.75, Agent, Some("alice")).unwrap();
        f.manager
            .record_cost(0.2, Agent, &alice(Some(&id)))
            .unwrap();
        f.crash(&id);
        f.orphans();
        assert_eq!(daily_used(&f.manager), 0.2);
        close_to(reconciled(&f.manager), 0.55, 2);
        advance(40.0 * DAY).await;
        assert_eq!(daily_used(&f.manager), 0.0);
        close_to(reconciled(&f.manager), 0.55, 2);
        assert!(f.can(0.46, Chat));
        f.manager
            .record_cost(0.8, Agent, &alice(Some(&id)))
            .unwrap();
        assert_eq!(daily_used(&f.manager), 0.8);
        let snapshot = f.manager.get_snapshot().unwrap();
        assert_eq!(snapshot.estimates.unwrap().outstanding_usd, 0.0);
        assert_eq!(f.recorded(), 1.0);
    });
}

#[test]
fn n1_a_live_owners_liability_never_ages_out_and_reconciled_crashes_do_not_accumulate_against_today()
 {
    on_virtual_time(async {
        let f = fixture();
        for _ in 0..3 {
            let id = f.manager.reserve(0.3, Chat, None).unwrap();
            f.crash(&id);
            f.orphans();
            advance(25.0 * HOUR).await;
        }
        close_to(reconciled(&f.manager), 0.9, 2);
        let today = admit(&f.manager, 1.0, Chat, None).unwrap();
        f.manager.release(&today);

        let owner = manager_on(f.connect(), identified(4242.0, "long-run", None));
        let observer = manager_on(
            f.storage.clone(),
            observed_by(|o| o.pid == 4242.0 && o.generation == "long-run"),
        );
        owner.reserve(0.8, Chat, None).unwrap();
        advance(40.0 * DAY).await;
        assert_eq!(orphans(&observer), 0);
        assert!(!can(&observer, 0.9, Chat));
    });
}

#[test]
fn n4_adapters_without_durable_admission_cannot_authorize_work() {
    let f = fixture();
    let mut operations = f.storage.capabilities.get();
    operations.upsert = false;
    f.storage.capabilities.set(operations);
    assert_eq!(admit(&f.manager, 0.25, Chat, None), None);
    assert_eq!(f.manager.reservation_count(), 0);
}

#[test]
fn n4_a_failed_commit_returns_no_authorization_or_local_reservation() {
    let f = fixture();
    *f.storage.fail_commit.borrow_mut() = Some("commit failed".to_owned());
    assert_eq!(admit(&f.manager, 0.25, Chat, None), None);
    // The fault was reached, so the refusal is the commit's.
    assert!(f.storage.fail_commit.borrow().is_none());
    assert!(f.rows().is_empty());
    assert_eq!(f.manager.reservation_count(), 0);
}

#[test]
fn n4_a_zero_estimate_still_requires_a_durable_admission_record() {
    let f = fixture();
    *f.storage.fail_upsert.borrow_mut() = Some("disk full".to_owned());
    assert_eq!(admit(&f.manager, 0.0, Chat, None), None);
    assert_eq!(f.manager.reservation_count(), 0);
}

#[test]
fn n4_durable_zero_estimates_authorize_work_without_consuming_headroom() {
    let f = fixture();
    let id = admit(&f.manager, 0.0, Chat, None).unwrap();
    let rows = f.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].estimate_usd, 0.0);
    assert_eq!(outstanding(&f.manager), 0.0);
}

#[test]
fn n6_fractional_exact_fits_survive_ordinary_dollar_floating_point_addition() {
    let f = fixture();
    f.set(subs(limits(Some(0.3), Some(0.3)), 0.3, 0.3));
    f.manager.record_cost(0.1, Agent, &alice(None)).unwrap();
    assert!(admit(&f.manager, 0.2, Agent, Some("alice")).is_some());
    assert_eq!(admit(&f.manager, 0.01, Chat, None), None);
}

#[test]
fn n6_fractional_source_headroom_still_rejects_one_cent_over() {
    let f = fixture();
    f.set(subs(limits(Some(-1.0), Some(-1.0)), 0.3, 0.3));
    f.manager.record_cost(0.1, Agent, &alice(None)).unwrap();
    f.manager
        .record_cost(0.1, Daemon, &CostMetadata::default())
        .unwrap();
    assert!(can_agent(&f.manager, 0.2, "alice"));
    assert!(!can_agent(&f.manager, 0.21, "alice"));
    assert!(f.can(0.2, Daemon));
    assert!(!f.can(0.21, Daemon));
}

// ── round 10: window consistency and foreign owner liveness ──

/// (admits, global gate open, source gate open).
fn verdicts(manager: &UnifiedBudgetManager) -> (bool, bool, bool) {
    (
        can_agent(manager, 0.25, "alice"),
        !global(manager),
        !source_exceeded(manager, Agent, Some("alice")),
    )
}

/// A reconciled liability owned by a generation that is provably gone. The source id is
/// "alice" throughout, as the TS default parameter makes it.
fn dead_liability(f: &Fixture, usd: f64, source: BudgetSource) {
    let id = f.manager.reserve(usd, source, Some("alice")).unwrap();
    f.storage
        .run(
            "UPDATE budget_reservations SET owner_generation = 'previous-incarnation', created_at = ?, claim_seq = 1 WHERE id = ?",
            vec![
                Value::Number(sb_rt::date_now() - 60_000.0),
                Value::from(id.as_str()),
            ],
        )
        .unwrap();
    assert_eq!(f.orphans(), 1);
}

#[test]
fn n6_admission_and_the_execution_gates_agree_after_a_daily_rollover() {
    on_virtual_time(async {
        let f = fixture();
        f.set(subs(limits(Some(1.0), Some(-1.0)), 1.0, 1.0));
        dead_liability(&f, 1.0, Agent);
        assert_eq!(verdicts(&f.manager), (false, false, false));
        advance(25.0 * HOUR).await;
        assert_eq!(verdicts(&f.manager), (true, true, true));
    });
}

#[test]
fn n6_the_daemon_sub_limit_gate_rolls_over_exactly_when_admission_does() {
    on_virtual_time(async {
        let f = fixture();
        f.set(subs(limits(Some(-1.0), Some(-1.0)), 1.0, 0.0));
        dead_liability(&f, 1.0, Daemon);
        assert!(!f.can(0.25, Daemon));
        assert!(source_exceeded(&f.manager, Daemon, None));
        advance(25.0 * HOUR).await;
        assert!(f.can(0.25, Daemon));
        assert!(!source_exceeded(&f.manager, Daemon, None));
    });
}

#[test]
fn n6_admission_and_the_execution_gates_agree_after_a_monthly_rollover() {
    on_virtual_time(async {
        let f = fixture();
        f.set(subs(limits(Some(10.0), Some(1.0)), 0.0, 0.0));
        dead_liability(&f, 1.0, Chat);
        advance(25.0 * HOUR).await;
        assert_eq!(verdicts(&f.manager), (false, false, true));
        advance(30.0 * DAY).await;
        assert_eq!(verdicts(&f.manager), (true, true, true));
    });
}

#[test]
fn n7_a_second_live_process_keeps_its_headroom_under_production_defaults_aged_or_not() {
    on_virtual_time(async {
        let f = fixture();
        let worker = manager_on(f.connect(), identified(parent_pid(), "live-worker", None));
        // Production defaults on the observer: no liveness callback.
        let observer = manager_on(f.storage.clone(), BudgetProcessOptions::default());
        let held = worker.reserve(0.75, Chat, None).unwrap();

        assert_eq!(orphans(&observer), 0);
        assert!(!can(&observer, 0.5, Chat));

        advance(25.0 * HOUR).await;
        assert_eq!(orphans(&observer), 0);
        assert!(!can(&observer, 0.5, Chat));
        assert_eq!(admit(&observer, 0.5, Chat, None), None);
        assert!(!global(&observer));
        let fits = admit(&observer, 0.25, Chat, None).unwrap();
        assert!(global(&observer));
        observer.release(&fits);

        worker.release(&held);
        assert!(admit(&observer, 1.0, Chat, None).is_some());
    });
}

// ── round 10: what the owner registry can and cannot prove ──

#[test]
fn n7_a_registered_owner_that_stopped_heartbeating_and_whose_pid_is_gone_is_reclaimed() {
    let f = fixture();
    f.touch_here(
        DEAD_PID,
        "crashed-worker",
        sb_rt::date_now() - 2.0 * OWNER_HEARTBEAT_TTL_MS,
    );
    f.claim(
        "foreign",
        DEAD_PID,
        "crashed-worker",
        None,
        sb_rt::date_now(),
    );
    assert_eq!(f.orphans(), 1);
}

#[test]
fn n7_a_fresh_heartbeat_outranks_a_pid_probe_a_just_registered_owner_keeps_its_headroom() {
    let f = fixture();
    f.touch_here(DEAD_PID, "just-registered", sb_rt::date_now() - 1000.0);
    f.claim(
        "foreign",
        DEAD_PID,
        "just-registered",
        None,
        sb_rt::date_now(),
    );
    assert_eq!(f.orphans(), 0);
    assert!(!f.can(0.5, Chat));
}

#[test]
fn n7_a_successor_incarnation_on_the_same_live_pid_proves_the_previous_one_exited() {
    let f = fixture();
    let pid = parent_pid();
    f.claim("foreign", pid, "gen-a", None, sb_rt::date_now());
    f.touch_here(pid, "gen-a", sb_rt::date_now());
    assert_eq!(f.orphans(), 0);
    f.touch_here(pid, "gen-b", sb_rt::date_now());
    let owners = f.owners_of(pid);
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].owner_generation, "gen-b");
    assert_eq!(f.orphans(), 1);
}

#[test]
fn n7_an_unregistered_owner_on_a_running_pid_is_unknown_not_dead() {
    let f = fixture();
    f.claim(
        "foreign",
        parent_pid(),
        "never-registered",
        None,
        sb_rt::date_now(),
    );
    assert_eq!(f.orphans(), 0);
    assert!(!f.can(0.5, Chat));
}

#[test]
fn n7_this_process_registers_itself_on_every_path_that_commits_liability() {
    on_virtual_time(async {
        let f = fixture();
        let mine = f.owners_of(own_pid());
        assert_eq!(mine.len(), 1);
        let before = mine[0].heartbeat_at;
        // The clock stands where the registration was made.
        assert_eq!(sb_rt::date_now(), before);
        advance(60_000.0).await;
        f.manager.reserve(0.1, Chat, None).unwrap();
        assert_eq!(f.owners_of(own_pid())[0].heartbeat_at, before + 60_000.0);
        advance(60_000.0).await;
        f.manager
            .record_cost(0.01, Chat, &CostMetadata::default())
            .unwrap();
        assert_eq!(f.owners_of(own_pid())[0].heartbeat_at, before + 120_000.0);
    });
}

#[test]
fn n7_a_legacy_row_with_no_owner_generation_is_still_reclaimable() {
    let f = fixture();
    f.orphan();
    f.storage
        .run(
            "UPDATE budget_reservations SET owner_pid = ? WHERE id = 'orphan'",
            vec![Value::Number(own_pid())],
        )
        .unwrap();
    assert_eq!(f.orphans(), 1);
}

#[test]
fn n7_owner_registrations_nobody_refreshed_for_a_month_are_pruned() {
    let f = fixture();
    f.touch_here(4242.0, "ancient", sb_rt::date_now() - 31.0 * DAY);
    f.orphan();
    f.orphans();
    assert!(f.owners_of(4242.0).is_empty());
    assert!(!f.owners_of(own_pid()).is_empty());
}

#[test]
fn plan_6_1_a_recorded_cost_carries_the_task_and_campaign_that_spent_it() {
    let f = fixture();
    let id = f.manager.reserve(0.5, Daemon, Some("task-cost")).unwrap();
    let named = CostMetadata {
        task_id: Some("task_9".to_owned()),
        campaign_id: Some("camp_9".to_owned()),
        ..charging(&id)
    };
    f.manager.record_cost(0.3, Daemon, &named).unwrap();
    assert_eq!(f.storage.sum_for("task_id", "task_9"), (0.3, 1.0));
    assert_eq!(f.storage.sum_for("campaign_id", "camp_9"), (0.3, 1.0));
    f.manager
        .record_cost(0.2, Chat, &CostMetadata::default())
        .unwrap();
    close_to(f.storage.sum_for("task_id", "task_9").0, 0.3, 6);
    close_to(f.recorded(), 0.5, 6);
}

// ── round 11 #5: owner-replacement evidence does not expire ──

#[test]
fn an_idle_replacement_still_proves_the_previous_incarnation_exited_a_month_later() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let t0 = sb_rt::date_now();
        f.claim("claim", pid, "gen-a", None, t0);
        f.touch_here(pid, "gen-a", t0);
        assert_eq!(f.orphans(), 0);
        f.touch_here(pid, "gen-b", t0 + 1000.0);
        advance(FORTY_FIVE_DAYS).await;
        assert_eq!(f.orphans(), 1);
        let owners = f.owners_of(pid);
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0].owner_generation, "gen-b");
    });
}

#[test]
fn a_stale_matching_incarnation_is_unknown_not_dead_its_headroom_stays() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let t0 = sb_rt::date_now();
        f.claim("claim", pid, "gen-a", None, t0);
        f.touch_here(pid, "gen-a", t0);
        advance(FORTY_FIVE_DAYS).await;
        assert_eq!(f.orphans(), 0);
        assert!(!f.can(0.5, Chat));
    });
}

/// The migration is `DaemonStorage`'s, a later unit: the row is written as it leaves a legacy
/// one, with no host, no order and no arrival time.
#[test]
fn a_registry_row_from_before_this_column_exists_migrates_and_still_keeps_its_owners_headroom() {
    let f = fixture();
    let pid = parent_pid();
    let legacy = open(&f.dir.path().join("legacy.db"));
    legacy
        .run(
            "INSERT INTO budget_owners (owner_pid, owner_generation, heartbeat_at) VALUES (?, ?, ?)",
            vec![
                Value::Number(pid),
                Value::from("gen-legacy"),
                Value::Number(sb_rt::date_now() - 2.0 * OWNER_HEARTBEAT_TTL_MS),
            ],
        )
        .unwrap();
    let owners = legacy.list_budget_owners().unwrap();
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].owner_pid, pid);
    assert_eq!(owners[0].owner_generation, "gen-legacy");
    assert_eq!(owners[0].registered_at, None);
    let on_legacy = manager_on(legacy.clone(), BudgetProcessOptions::default());
    on_legacy.update_config(&limits(Some(1.0), None)).unwrap();
    legacy
        .upsert_budget_reservation(ReservationRow {
            owner_generation: Some("gen-a".to_owned()),
            ..row("claim", "chat", 0.75, pid, sb_rt::date_now())
        })
        .unwrap();
    assert_eq!(orphans(&on_legacy), 0);
    assert!(!can(&on_legacy, 0.5, Chat));
}

#[test]
fn a_registration_older_than_the_claim_names_a_predecessor_and_proves_nothing() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let t0 = sb_rt::date_now();
        f.touch_here(pid, "gen-old", t0);
        f.claim("claim", pid, "gen-a", None, t0 + 10.0 * 60.0 * 1000.0);
        advance(FORTY_FIVE_DAYS).await;
        assert_eq!(f.orphans(), 0);
        assert!(!f.can(0.5, Chat));
    });
}

// ── round 12: only arrival order proves a pid changed hands ──

#[test]
fn n1_a_freshly_heartbeating_predecessor_does_not_condemn_the_live_owner() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let t0 = sb_rt::date_now();
        f.touch_here(pid, "gen-old", t0 - 1000.0);
        f.claim("live", pid, "gen-live", None, t0);
        assert_eq!(f.orphans(), 0);
        assert!(!f.can(0.5, Chat));
    });
}

#[test]
fn n3_late_accounting_against_a_dead_owners_reservation_does_not_erase_the_replacements_proof() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let t0 = sb_rt::date_now();
        f.claim("dead", pid, "gen-dead", None, t0);
        f.touch_here(pid, "gen-new", t0 + 1000.0);
        f.storage
            .charge_budget_reservation("dead", 0.1, t0 + 60_000.0)
            .unwrap();
        advance(FORTY_FIVE_DAYS).await;
        assert_eq!(f.orphans(), 1);
    });
}

// ── round 12 #2: a pid means nothing without its host ──

#[test]
fn a_reservation_from_another_host_is_never_reclaimed_from_a_local_pid_probe() {
    let f = fixture();
    f.claim(
        "remote",
        DEAD_PID,
        "remote-gen",
        Some(OTHER_HOST),
        sb_rt::date_now(),
    );
    assert_eq!(f.orphans(), 0);
    assert!(!f.can(0.5, Chat));
}

#[test]
fn another_hosts_registration_on_the_same_pid_number_proves_nothing_about_ours() {
    let f = fixture();
    let pid = parent_pid();
    let here = host_name();
    let t0 = sb_rt::date_now();
    f.claim("local", pid, "our-gen", Some(&here), t0);
    f.touch(pid, "their-gen", t0 + 1000.0, OTHER_HOST);
    assert_eq!(f.orphans(), 0);
    assert!(!f.can(0.5, Chat));
    f.touch(pid, "successor-gen", t0 + 2000.0, &here);
    assert_eq!(f.orphans(), 1);
}

#[test]
fn a_row_with_no_host_recorded_still_behaves_exactly_as_it_did_before_the_column() {
    let f = fixture();
    f.claim("legacy", DEAD_PID, "legacy-gen", None, sb_rt::date_now());
    assert_eq!(f.orphans(), 1);
}

#[test]
fn round_12_2_a_reservation_records_the_host_that_made_it_so_another_machine_reads_it_as_foreign() {
    let f = fixture();
    let id = f.manager.reserve(0.75, Chat, None).unwrap();
    let row = f.rows().into_iter().find(|r| r.id == id).unwrap();
    assert_eq!(row.owner_host, Some(host_name()));
    let elsewhere = manager_on(
        f.connect(),
        identified(own_pid(), "their-gen", Some(OTHER_HOST)),
    );
    elsewhere.update_config(&limits(Some(1.0), None)).unwrap();
    assert_eq!(orphans(&elsewhere), 0);
    assert!(!can(&elsewhere, 0.5, Chat));
}

// ── round 13: order is durable, identity is (host, pid) ──

#[test]
fn n1_a_clock_that_moved_backwards_cannot_make_a_predecessor_prove_death() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let here = host_name();
        let t0 = sb_rt::date_now();
        f.touch(pid, "gen-old", t0 + 5_000.0, &here);
        let older = f.owners_of(pid).remove(0);
        assert!(older.registered_seq.is_some());
        f.claim("live", pid, "gen-live", Some(&here), t0);
        let claim = f.rows().into_iter().find(|r| r.id == "live").unwrap();
        assert!(claim.claim_seq.unwrap() > older.registered_seq.unwrap());
        assert!(claim.created_at < older.heartbeat_at);
        assert_eq!(f.orphans(), 0);
        assert!(!f.can(0.5, Chat));
    });
}

#[test]
fn n1_a_registration_that_really_is_later_still_proves_the_claimant_exited_guard() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let here = host_name();
        let t0 = sb_rt::date_now();
        f.claim("dead", pid, "gen-dead", Some(&here), t0);
        f.touch(pid, "gen-new", t0 + 1_000.0, &here);
        assert_eq!(f.orphans(), 1);
    });
}

#[test]
fn n2_two_machines_on_one_wallet_keep_their_own_liveness_evidence() {
    on_virtual_time(async {
        let f = fixture();
        let here = host_name();
        let t0 = sb_rt::date_now();
        f.upsert(ReservationRow {
            owner_generation: Some("a-gen".to_owned()),
            owner_host: Some(here.clone()),
            ..row("a-dead", "chat", 0.5, 4242.0, t0)
        });
        f.touch(4242.0, "a-successor", t0 + 1_000.0, &here);
        f.touch(4242.0, "b-gen", t0 + 2_000.0, OTHER_HOST);
        assert_eq!(f.owners_of(4242.0).len(), 2);
        assert_eq!(f.orphans(), 1);
    });
}

#[test]
fn n2_another_machines_registration_is_not_evidence_about_our_pid() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let t0 = sb_rt::date_now();
        f.claim("ours", pid, "our-gen", Some(&host_name()), t0);
        f.touch(pid, "their-gen", t0 + 5_000.0, OTHER_HOST);
        assert_eq!(f.orphans(), 0);
        assert!(!f.can(0.5, Chat));
    });
}

#[test]
fn n2_a_legacy_row_with_no_host_recorded_still_answers_for_this_host() {
    on_virtual_time(async {
        let f = fixture();
        let pid = parent_pid();
        let t0 = sb_rt::date_now();
        f.storage
            .run(
                "INSERT INTO budget_owners (owner_host, owner_pid, owner_generation, heartbeat_at, registered_seq, registered_at) VALUES ('', ?, 'successor', ?, 99999, ?)",
                vec![
                    Value::Number(pid),
                    Value::Number(t0 + 1_000.0),
                    Value::Number(t0 + 1_000.0),
                ],
            )
            .unwrap();
        f.claim("legacy", pid, "gen-dead", None, t0);
        assert_eq!(f.orphans(), 1);
    });
}

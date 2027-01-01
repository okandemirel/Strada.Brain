//! `src/daemon/triggers/deploy-trigger.test.ts`. The checker and the executor are stood in for;
//! the approval queue and the circuit breaker are the real ones, judged by what they hold.
#![allow(clippy::unwrap_used)]

mod deploy_common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use deploy_common::{config, logs, world};
use sb_contracts::LocalFuture;
use sb_contracts::config::subsystem_config_types::{DeploymentConfig, UrgencyLevel};
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::{
    ApprovalStatus, CircuitState, ITrigger, TriggerState, TriggerType,
};
use sb_daemon::daemon::deployment::deployment_executor::Proposal;
use sb_daemon::daemon::deployment::deployment_types::{DeployError, DeployResult, ReadinessResult};
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::triggers::deploy_trigger::{
    DeployTrigger, DeploymentRunner, ReadinessSource,
};
use sb_js::json::Value;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;
use sb_rt::{Emit, date_now};

#[derive(Default)]
struct Checker {
    next: RefCell<Option<ReadinessResult>>,
    forced: RefCell<Vec<bool>>,
    invalidated: Cell<usize>,
}

impl ReadinessSource for Checker {
    fn check_readiness(
        &self,
        force_refresh: bool,
    ) -> LocalFuture<'static, Result<ReadinessResult, DeployError>> {
        self.forced.borrow_mut().push(force_refresh);
        let next = self.next.borrow_mut().take().unwrap();
        Box::pin(async move { Ok(next) })
    }
    fn invalidate_cache(&self) {
        self.invalidated.set(self.invalidated.get() + 1);
    }
}

#[derive(Default)]
struct Executor {
    next: RefCell<Option<Result<DeployResult, DeployError>>>,
    executed: RefCell<Vec<Proposal>>,
    proposals: Cell<usize>,
    in_progress: Cell<bool>,
}

fn result(success: bool) -> DeployResult {
    DeployResult {
        success,
        exit_code: Some(i64::from(!success)),
        signal: None,
        stdout: "Deployed!".into(),
        stderr: "".into(),
        duration_ms: 5000.0,
    }
}

impl DeploymentRunner for Executor {
    fn execute(
        &self,
        proposal: Proposal,
    ) -> LocalFuture<'static, Result<DeployResult, DeployError>> {
        self.executed.borrow_mut().push(proposal);
        let next = self
            .next
            .borrow_mut()
            .take()
            .unwrap_or_else(|| Ok(result(true)));
        Box::pin(async move { next })
    }
    fn is_in_progress(&self) -> bool {
        self.in_progress.get()
    }
    fn log_proposal(&self) -> Result<String, DeployError> {
        self.proposals.set(self.proposals.get() + 1);
        Ok("proposal-1".to_owned())
    }
}

#[derive(Default)]
struct Urgencies(RefCell<Vec<Option<UrgencyLevel>>>);

impl Emit<DaemonEvent> for Urgencies {
    fn emit(&self, event: &DaemonEvent) {
        if let DaemonEvent::DaemonApprovalRequested(event) = event {
            self.0.borrow_mut().push(event.urgency);
        }
    }
}

struct Case {
    trigger: DeployTrigger,
    checker: Rc<Checker>,
    queue: Rc<ApprovalQueue>,
    breaker: Rc<CircuitBreaker>,
    executor: Rc<Executor>,
    urgencies: Rc<Urgencies>,
    _dir: TempDir,
}

fn case_with(config: DeploymentConfig, breaker: CircuitBreaker) -> Case {
    let dir = TempDir::new().unwrap();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(DaemonStorage::new(db, dir.join("daemon.db")));
    storage.initialize().unwrap();
    let urgencies = Rc::new(Urgencies::default());
    let queue = Rc::new(ApprovalQueue::new(storage, 30.0, Some(urgencies.clone())));
    let checker = Rc::new(Checker::default());
    let breaker = Rc::new(breaker);
    let executor = Rc::new(Executor::default());
    let trigger = DeployTrigger::new(
        checker.clone(),
        queue.clone(),
        breaker.clone(),
        executor.clone(),
        config,
        logs(),
    );
    Case {
        trigger,
        checker,
        queue,
        breaker,
        executor,
        urgencies,
        _dir: dir,
    }
}

fn closed() -> CircuitBreaker {
    CircuitBreaker::new(5.0, 60_000.0, 60_000.0)
}

fn open() -> CircuitBreaker {
    let breaker = CircuitBreaker::new(1.0, 60_000.0, 60_000.0);
    breaker.record_failure();
    breaker
}

fn case() -> Case {
    case_with(config(), closed())
}

fn readiness(ready: bool) -> ReadinessResult {
    ReadinessResult {
        ready,
        reason: None,
        test_passed: true,
        git_clean: true,
        branch_match: true,
        timestamp: date_now(),
        cached: false,
    }
}

const LATER: f64 = 31.0 * 60_000.0;

impl Case {
    fn ready(&self) {
        self.trigger.set_cached_readiness(Some(readiness(true)));
    }
    fn fires_at(&self, now: f64) -> bool {
        self.trigger.should_fire(now).unwrap()
    }
    fn fires(&self) -> bool {
        self.fires_at(date_now())
    }
    async fn decide(&self, decision: ApprovalStatus, by: Option<&str>) -> Option<DeployResult> {
        self.trigger
            .on_approval_decided(decision, "proposal-1".to_owned(), by.map(str::to_owned))
            .await
            .unwrap()
    }
    async fn approve(&self) -> Option<DeployResult> {
        self.decide(ApprovalStatus::Approved, None).await
    }
    async fn deny(&self) -> Option<DeployResult> {
        self.decide(ApprovalStatus::Denied, None).await
    }
    fn failures(&self) -> f64 {
        self.breaker.serialize().consecutive_failures
    }
    /// The one pending request's parameter.
    fn param(&self, name: &str) -> Value {
        let pending = self.queue.get_pending().unwrap();
        assert_eq!(pending[0].tool_name, "deployment");
        assert_eq!(pending[0].trigger_name.as_deref(), Some("deploy-readiness"));
        pending[0].params.get(name).unwrap().clone()
    }
}

#[test]
fn has_correct_metadata() {
    world(async {
        let metadata = case().trigger.metadata();
        assert_eq!(metadata.name, "deploy-readiness");
        assert_eq!(metadata.r#type, TriggerType::Deploy);
    });
}

#[test]
fn returns_true_when_readiness_is_cached_as_ready_and_no_blockers() {
    world(async {
        let c = case();
        c.ready();
        assert!(c.fires());
    });
}

#[test]
fn returns_false_when_circuit_breaker_is_open() {
    world(async {
        let c = case_with(config(), open());
        c.ready();
        assert!(!c.fires());
    });
}

#[test]
fn returns_false_when_deployment_is_in_progress() {
    world(async {
        let c = case();
        c.executor.in_progress.set(true);
        c.ready();
        assert!(!c.fires());
    });
}

#[test]
fn returns_false_when_proposal_is_pending() {
    world(async {
        let c = case();
        c.ready();
        c.trigger.on_fired(date_now()).unwrap();
        assert!(!c.fires());
    });
}

#[test]
fn returns_false_when_in_cooldown_after_rejection() {
    world(async {
        let c = case();
        c.ready();
        c.deny().await;
        assert!(!c.fires());
    });
}

#[test]
fn returns_false_when_readiness_is_not_ready() {
    world(async {
        let c = case();
        c.trigger.set_cached_readiness(Some(readiness(false)));
        assert!(!c.fires());
    });
}

#[test]
fn returns_false_when_no_cached_readiness_exists() {
    world(async {
        assert!(!case().fires());
    });
}

#[test]
fn returns_true_after_cooldown_period_expires() {
    world(async {
        let mut none = config();
        none.cooldown_minutes = 0.0;
        let c = case_with(none, closed());
        c.ready();
        c.deny().await;
        c.ready();
        assert!(c.fires_at(date_now() + 1000.0));
    });
}

#[test]
fn logs_proposal_and_enqueues_in_approval_queue_announced_at_deploy_notification_urgency() {
    world(async {
        let c = case();
        c.ready();
        c.trigger.on_fired(date_now()).unwrap();
        assert_eq!(c.executor.proposals.get(), 1);
        assert_eq!(c.param("proposalId"), Value::String("proposal-1".into()));
        assert_eq!(c.param("testPassed"), Value::Bool(true));
        assert_eq!(c.param("gitClean"), Value::Bool(true));
        assert_eq!(*c.urgencies.0.borrow(), [Some(UrgencyLevel::High)]);
    });
}

#[test]
fn sets_proposal_pending_flag() {
    world(async {
        let c = case();
        c.ready();
        c.trigger.on_fired(date_now()).unwrap();
        assert!(!c.fires());
    });
}

#[test]
fn returns_null_event_driven() {
    world(async {
        assert_eq!(case().trigger.get_next_run().unwrap(), None);
    });
}

#[test]
fn returns_active_when_no_blockers() {
    world(async {
        assert_eq!(case().trigger.get_state(), TriggerState::Active);
    });
}

#[test]
fn returns_disabled_when_circuit_breaker_is_open() {
    world(async {
        let c = case_with(config(), open());
        assert_eq!(c.trigger.get_state(), TriggerState::Disabled);
    });
}

#[test]
fn returns_paused_when_in_cooldown() {
    world(async {
        let c = case();
        c.ready();
        c.deny().await;
        assert_eq!(c.trigger.get_state(), TriggerState::Paused);
    });
}

#[test]
fn executes_deployment_on_approval() {
    world(async {
        let c = case();
        let done = c.decide(ApprovalStatus::Approved, Some("admin")).await;
        assert_eq!(
            *c.executor.executed.borrow(),
            [Proposal {
                id: "proposal-1".to_owned(),
                approved_by: Some("admin".to_owned()),
                agent_id: None,
            }]
        );
        assert!(done.unwrap().success);
    });
}

#[test]
fn records_success_on_circuit_breaker_after_successful_deploy() {
    world(async {
        let c = case();
        c.breaker.record_failure();
        c.approve().await;
        assert_eq!(c.failures(), 0.0);
        assert_eq!(c.breaker.get_state(), CircuitState::Closed);
    });
}

#[test]
fn records_failure_on_circuit_breaker_after_failed_deploy() {
    world(async {
        let c = case();
        *c.executor.next.borrow_mut() = Some(Ok(result(false)));
        c.approve().await;
        assert_eq!(c.failures(), 1.0);
    });
}

#[test]
fn sets_cooldown_on_denial() {
    world(async {
        let c = case();
        assert_eq!(c.deny().await, None);
        assert!(c.checker.invalidated.get() > 0);
    });
}

#[test]
fn clears_proposal_pending_on_decision() {
    world(async {
        let c = case();
        c.ready();
        c.trigger.on_fired(date_now()).unwrap();
        assert!(!c.fires());
        c.approve().await;
        c.ready();
        assert!(c.fires_at(date_now() + LATER));
    });
}

#[test]
fn does_not_re_propose_on_the_next_tick_after_a_successful_deploy() {
    world(async {
        let c = case();
        c.ready();
        c.trigger.on_fired(date_now()).unwrap();
        c.decide(ApprovalStatus::Approved, Some("admin")).await;
        assert!(!c.fires());
        assert!(!c.fires_at(date_now() + LATER));
    });
}

#[test]
fn needs_a_fresh_readiness_check_after_a_failed_deploy() {
    world(async {
        let c = case();
        *c.executor.next.borrow_mut() = Some(Ok(result(false)));
        c.ready();
        c.trigger.on_fired(date_now()).unwrap();
        c.approve().await;
        assert!(!c.fires());
    });
}

#[test]
fn invalidates_readiness_cache_after_deployment() {
    world(async {
        let c = case();
        c.approve().await;
        assert!(c.checker.invalidated.get() > 0);
    });
}

#[test]
fn handles_execution_error_gracefully() {
    world(async {
        let c = case();
        *c.executor.next.borrow_mut() = Some(Err(DeployError::new("spawn error")));
        assert_eq!(c.approve().await, None);
        assert_eq!(c.failures(), 1.0);
        assert!(c.checker.invalidated.get() > 0);
    });
}

#[test]
fn forces_a_readiness_check_and_updates_cache() {
    world(async {
        let c = case();
        *c.checker.next.borrow_mut() = Some(readiness(true));
        let checked = c.trigger.trigger_readiness_check().await.unwrap();
        assert_eq!(*c.checker.forced.borrow(), [true]);
        assert!(checked.ready);
        assert!(c.fires());
    });
}

#[test]
fn caches_not_ready_result_so_should_fire_returns_false() {
    world(async {
        let c = case();
        *c.checker.next.borrow_mut() = Some(readiness(false));
        c.trigger.trigger_readiness_check().await.unwrap();
        assert!(!c.fires());
    });
}

#[test]
fn toggles_should_fire_based_on_readiness() {
    world(async {
        let c = case();
        c.ready();
        assert!(c.fires());
        c.trigger.set_cached_readiness(Some(readiness(false)));
        assert!(!c.fires());
    });
}

#[test]
fn clears_the_pending_flag_cools_down_and_waits_for_fresh_readiness_when_the_approval_expired() {
    world(async {
        let c = case();
        c.ready();
        c.trigger.on_fired(date_now()).unwrap();
        // The request leaves the pending list, as an expired one does.
        let id = c.queue.get_pending().unwrap()[0].id.clone();
        c.queue.deny(&id, None).unwrap();
        assert!(!c.fires());
        assert_eq!(c.trigger.get_state(), TriggerState::Paused);
        assert!(!c.fires_at(date_now() + LATER));
        c.ready();
        assert!(c.fires_at(date_now() + LATER));
    });
}

#[test]
fn defaults_payload_fields_when_cached_readiness_is_null() {
    world(async {
        let c = case();
        c.trigger.on_fired(date_now()).unwrap();
        assert_eq!(c.param("testPassed"), Value::Bool(false));
        assert_eq!(c.param("gitClean"), Value::Bool(false));
        assert_eq!(c.param("branchMatch"), Value::Bool(false));
        assert_eq!(c.param("readinessTimestamp"), Value::Number(0.0));
        assert_eq!(*c.urgencies.0.borrow(), [Some(UrgencyLevel::High)]);
    });
}

#[test]
fn does_not_invoke_executor_execute_on_denial() {
    world(async {
        let c = case();
        c.decide(ApprovalStatus::Denied, Some("reviewer")).await;
        assert!(c.executor.executed.borrow().is_empty());
    });
}

//! The timer, a tick's gates, the breakers, the ledgers and the readiness refresh.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::task::{Poll, Waker};

use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::{CircuitState, TaskOrigin};
use sb_contracts::tasks::types::TaskStatus;
use sb_contracts::traits::AgentCoreLoop;
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::heartbeat_loop::{DeployReadiness, DeployTrigger};
use sb_records::daemon::daemon_storage::{BudgetEntryInsert, CircuitSnapshot, NotificationInsert};

use super::support::*;
use crate::common::world::flush;
use crate::triggers_b::world;

/// A promise that the case settles.
#[derive(Clone, Default)]
pub struct Gate(Rc<(Cell<bool>, RefCell<Vec<Waker>>)>);

impl Gate {
    pub fn open(&self) {
        self.0.0.set(true);
        for waker in self.0.1.borrow_mut().drain(..) {
            waker.wake();
        }
    }

    pub fn wait(&self) -> impl Future<Output = ()> + 'static {
        let gate = self.clone();
        std::future::poll_fn(move |context| {
            if gate.0.0.get() {
                Poll::Ready(())
            } else {
                gate.0.1.borrow_mut().push(context.waker().clone());
                Poll::Pending
            }
        })
    }
}

fn circuit(rig: &Rig, name: &str) -> Option<CircuitSnapshot> {
    let all = rig.storage.get_all_circuit_states().unwrap();
    all.into_iter().find(|(n, _)| n == name).map(|(_, s)| s)
}

#[test]
fn tick_is_called_after_interval_ms() {
    world(async {
        let rig = Rig::new();
        let trigger = rig.trigger("t1", false);
        let heartbeat = rig.started();

        advance(INTERVAL_MS + 10.0).await;

        assert!(trigger.asked.get() > 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn ticks_once_per_configured_interval() {
    world(async {
        let rig = Rig::new();
        let trigger = rig.trigger("cadence", false);
        let heartbeat = rig.started();

        advance(INTERVAL_MS * 6.0 + 10.0).await;

        assert_eq!(rig.events.named("daemon:tick").len(), 6);
        assert_eq!(trigger.asked.get(), 6);
        heartbeat.stop().unwrap();
    });
}

/// An agent core whose tick waits for the case.
#[derive(Default)]
struct Core {
    gate: Gate,
    users: RefCell<Vec<Option<String>>>,
}

impl AgentCoreLoop for Core {
    fn tick(&self) -> LocalFuture<'static, Result<(), AppError>> {
        let wait = self.gate.wait();
        Box::pin(async move {
            wait.await;
            Ok(())
        })
    }
    fn on_user_activity(&self, chat_id: Option<&str>) {
        self.users.borrow_mut().push(chat_id.map(str::to_owned));
    }
}

#[test]
fn stop_then_start_during_an_in_flight_tick_leaves_exactly_one_timer_chain() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.heartbeat();
        let core = Rc::new(Core::default());
        heartbeat.set_agent_core(core.clone());
        let ticks = || rig.events.named("daemon:tick").len();

        heartbeat.start().unwrap();
        advance(INTERVAL_MS + 10.0).await; // first tick, now blocked
        assert_eq!(ticks(), 1);

        heartbeat.stop().unwrap();
        heartbeat.start().unwrap(); // arms a fresh chain while the old callback still waits
        core.gate.open();
        flush().await; // the stale callback resumes here

        let before = ticks();
        advance(INTERVAL_MS * 6.0 + 10.0).await;
        assert_eq!(ticks() - before, 6);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn user_activity_reaches_the_agent_core_with_the_chat_it_came_from() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.heartbeat();
        let core = Rc::new(Core::default());
        heartbeat.set_agent_core(core.clone());
        heartbeat.on_user_activity(Some("chat-9"));
        assert_eq!(*core.users.borrow(), [Some("chat-9".to_owned())]);
    });
}

#[test]
fn tick_iterates_over_registry_get_active_and_calls_should_fire() {
    world(async {
        let rig = Rig::new();
        let t1 = rig.trigger("t1", false);
        let t2 = rig.trigger("t2", false);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(t1.asked.get() > 0);
        assert!(t2.asked.get() > 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn when_should_fire_returns_true_on_fired_is_called_and_task_is_submitted() {
    world(async {
        let rig = Rig::new();
        let trigger = rig.trigger("fire-me", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(trigger.fired.get() > 0);
        assert_eq!(rig.submits("chatId"), ["daemon"]);
        assert_eq!(rig.submits("channelType"), ["daemon"]);
        assert_eq!(rig.submits("origin"), ["daemon"]);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn submitted_task_has_origin_daemon() {
    world(async {
        let rig = Rig::new();
        rig.trigger("daemon-origin", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(rig.submits("origin").first().unwrap(), "daemon");
        heartbeat.stop().unwrap();
    });
}

#[test]
fn when_circuit_breaker_is_open_trigger_is_skipped() {
    world(async {
        let rig = Rig::new();
        let trigger = rig.trigger("broken", true);
        rig.storage
            .upsert_circuit_state(
                "broken",
                CircuitState::Open,
                5.0,
                Some(sb_rt::date_now()),
                999_999_999.0, // Very long cooldown so it stays open
            )
            .unwrap();

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(rig.events.named("daemon:tick").len(), 1);
        assert_eq!(trigger.asked.get(), 0);
        assert_eq!(rig.submitted(), 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn when_budget_tracker_is_exceeded_tick_breaks_early() {
    world(async {
        let rig = Rig::new();
        rig.money.used_usd.set(15.0);
        let t1 = rig.trigger("t1", true);
        let t2 = rig.trigger("t2", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(rig.events.named("daemon:tick").len(), 1);
        assert_eq!(rig.submitted(), 0);
        assert_eq!((t1.asked.get(), t2.asked.get()), (0, 0));
        heartbeat.stop().unwrap();
    });
}

#[test]
fn on_trigger_task_completion_circuit_breaker_record_success_is_tracked() {
    world(async {
        let rig = Rig::new();
        rig.trigger("success-cb", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;
        assert_eq!(circuit(&rig, "success-cb"), None);

        rig.tasks.settle("task_1", "completed");

        let state = circuit(&rig, "success-cb").unwrap();
        assert_eq!(state.state, CircuitState::Closed);
        assert_eq!(state.consecutive_failures, 0.0);
        assert!(state.last_failure_time.is_some());
        heartbeat.stop().unwrap();
    });
}

#[test]
fn opens_a_triggers_circuit_after_its_tasks_fail_failure_threshold_times_in_a_row() {
    world(async {
        let rig = Rig::new();
        rig.trigger("always-fails", true);
        let heartbeat = rig.started();

        for i in 1..=3 {
            advance(INTERVAL_MS + 10.0).await;
            assert_eq!(rig.submitted(), i);
            rig.tasks.settle(&format!("task_{i}"), "failed");
        }

        let breaker = heartbeat.get_circuit_breaker("always-fails").unwrap();
        assert_eq!(breaker.get_state(), CircuitState::Open);
        // An open circuit stops the next fire.
        advance(INTERVAL_MS + 10.0).await;
        assert_eq!(rig.submitted(), 3);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn records_a_failure_for_a_task_that_failed_inside_submit() {
    world(async {
        let rig = Rig::new();
        rig.trigger("overflowing", true);
        *rig.tasks.submit_mode.borrow_mut() = "failed".to_owned();

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        let state = circuit(&rig, "overflowing").unwrap();
        assert_eq!(state.state, CircuitState::Closed);
        assert_eq!(state.consecutive_failures, 1.0);
        assert!(state.last_failure_time.is_some());
        heartbeat.stop().unwrap();
    });
}

fn old_notification(rig: &Rig, created_at: f64) {
    rig.storage
        .insert_notification_history(&NotificationInsert {
            urgency: sb_contracts::config::subsystem_config_types::UrgencyLevel::Low,
            title: "old".into(),
            message: "old".into(),
            delivered_to: Vec::new(),
            created_at,
        })
        .unwrap();
}

fn old_cost(rig: &Rig, timestamp: f64) {
    rig.storage
        .insert_budget_entry(&BudgetEntryInsert {
            cost_usd: 1.0,
            model: None,
            tokens_in: None,
            tokens_out: None,
            trigger_name: None,
            timestamp,
        })
        .unwrap();
}

fn times(rig: &Rig, sql: &'static str) -> Vec<f64> {
    rig.rows(sql)
        .iter()
        .map(|row| {
            row.get("at")
                .and_then(sb_js::json::Value::as_number)
                .unwrap()
        })
        .collect()
}

#[test]
fn prunes_the_daemon_ledgers_on_the_first_tick_and_then_at_most_daily() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.started();
        let notifications = "SELECT created_at AS at FROM notification_history ORDER BY 1";
        let costs = "SELECT timestamp AS at FROM budget_entries ORDER BY 1";
        // A second on either side of what the first tick keeps: 30 days, and 90.
        let first_tick = sb_rt::date_now() + INTERVAL_MS;
        let month = first_tick - 30.0 * DAY_MS;
        let quarter = first_tick - 90.0 * DAY_MS;
        old_notification(&rig, month - 1000.0);
        old_notification(&rig, month + 1000.0);
        old_cost(&rig, quarter - 1000.0);
        old_cost(&rig, quarter + 1000.0);

        advance(INTERVAL_MS + 10.0).await;
        assert_eq!(times(&rig, notifications), [month + 1000.0]);
        assert_eq!(times(&rig, costs), [quarter + 1000.0]);

        // The second tick does not prune again.
        old_notification(&rig, month - DAY_MS);
        advance(INTERVAL_MS).await;
        assert_eq!(rig.events.named("daemon:tick").len(), 2);
        assert_eq!(times(&rig, notifications).len(), 2);

        sb_rt::pass_virtual_time(DAY_MS as u64);
        advance(INTERVAL_MS).await;
        assert_eq!(times(&rig, notifications), Vec::<f64>::new());
        heartbeat.stop().unwrap();
    });
}

#[test]
fn on_trigger_fire_failure_circuit_breaker_record_failure_is_called() {
    world(async {
        let rig = Rig::new();
        let mut stub = Stub::new("fail-cb", true);
        stub.fire_error = Some("fire failed");
        rig.register(stub);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(matches!(
            rig.events.named("daemon:trigger_failed").as_slice(),
            [DaemonEvent::DaemonTriggerFailed(e)] if e.trigger_name == "fail-cb"
        ));
        assert_eq!(circuit(&rig, "fail-cb").unwrap().consecutive_failures, 1.0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn approval_queue_expire_stale_is_called_each_tick() {
    world(async {
        let mut rig = Rig::new();
        rig.config.security.approval_timeout_min = 0.5;
        let queue = rig.queue();
        let waiting = || queue.get_pending().unwrap().len();
        let heartbeat = rig.started();
        for _ in 0..2 {
            queue
                .enqueue("deployment", &Default::default(), None, None)
                .unwrap();
            assert_eq!(waiting(), 1);
            advance(INTERVAL_MS + 10.0).await;
            assert_eq!(waiting(), 0);
        }
        heartbeat.stop().unwrap();
    });
}

#[test]
fn no_log_output_on_idle_ticks() {
    world(async {
        let rig = Rig::new();
        // No triggers registered -- idle tick
        let heartbeat = rig.started();
        assert!(!logged("info").is_empty(), "the start logs are captured");
        clear_log();

        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(rig.events.named("daemon:tick").len(), 1);
        let info: Vec<String> = logged("info")
            .into_iter()
            .filter(|line| !line.split(" {").next().unwrap().contains("Daemon"))
            .collect();
        assert_eq!(info, Vec::<String>::new());
        heartbeat.stop().unwrap();
    });
}

#[test]
fn get_daemon_status_returns_correct_status() {
    world(async {
        let rig = Rig::new();
        rig.trigger("s1", false);
        let heartbeat = rig.started();

        let status = heartbeat.get_daemon_status().unwrap();
        assert!(status.running);
        assert_eq!(status.interval_ms, 60_000.0);
        assert_eq!(status.trigger_count, 1.0);
        assert_eq!(status.last_tick, None);
        assert_eq!(status.budget_usage.limit_usd, Some(10.0));
        assert_eq!(status.budget_usage.used_usd, 0.0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn is_running_returns_correct_state() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.heartbeat();
        assert!(!heartbeat.is_running());
        heartbeat.start().unwrap();
        assert!(heartbeat.is_running());
        heartbeat.stop().unwrap();
        assert!(!heartbeat.is_running());
    });
}

#[test]
fn trigger_with_pending_or_executing_task_is_skipped() {
    world(async {
        let rig = Rig::new();
        rig.trigger("overlap-test", true);
        let heartbeat = rig.started();

        // First tick: trigger fires, task submitted
        advance(INTERVAL_MS + 10.0).await;
        assert_eq!(rig.submitted(), 1);

        // Second tick: the task is still pending so trigger should be skipped
        advance(INTERVAL_MS + 10.0).await;
        assert_eq!(rig.events.named("daemon:tick").len(), 2);
        assert_eq!(rig.submitted(), 1);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn emits_daemon_tick_event_on_each_tick() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(matches!(
            rig.events.named("daemon:tick").as_slice(),
            [DaemonEvent::DaemonTick(e)] if e.trigger_count == 0.0
        ));
        heartbeat.stop().unwrap();
    });
}

#[test]
fn emits_daemon_trigger_fired_on_successful_fire() {
    world(async {
        let rig = Rig::new();
        rig.trigger("fire-event", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(
            rig.events
                .fired()
                .iter()
                .any(|e| e.trigger_name == "fire-event")
        );
        heartbeat.stop().unwrap();
    });
}

#[test]
fn emits_daemon_budget_exceeded_when_budget_is_exceeded() {
    world(async {
        let rig = Rig::new();
        rig.money.used_usd.set(15.0);
        rig.trigger("budget-test", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(!rig.events.exceeded().is_empty());
        heartbeat.stop().unwrap();
    });
}

#[test]
fn records_activity_on_trigger_fire() {
    world(async {
        let rig = Rig::new();
        rig.trigger("identity-test", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert!(rig.activity.0.get() > 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn works_without_identity_manager() {
    world(async {
        let mut rig = Rig::new();
        rig.identity = false;
        rig.trigger("no-identity", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        assert_eq!(rig.submitted(), 1);
        assert_eq!(rig.events.fired().len(), 1);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn get_circuit_breaker_returns_breaker_for_known_trigger() {
    world(async {
        let rig = Rig::new();
        rig.trigger("cb-lookup", true);

        let heartbeat = rig.started();
        advance(INTERVAL_MS + 10.0).await;

        let breaker = heartbeat.get_circuit_breaker("cb-lookup").unwrap();
        assert_eq!(breaker.get_state(), CircuitState::Closed);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn get_circuit_breaker_returns_undefined_for_unknown_trigger() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.started();
        assert!(heartbeat.get_circuit_breaker("nonexistent").is_none());
        heartbeat.stop().unwrap();
    });
}

/// `{ triggerReadinessCheck: vi.fn() }`; with a gate the promise waits for it.
#[derive(Default)]
struct Deploys {
    checks: Cell<u32>,
    gate: Option<Gate>,
}

impl DeployTrigger for Deploys {
    fn trigger_readiness_check(&self) -> LocalFuture<'static, Result<DeployReadiness, AppError>> {
        self.checks.set(self.checks.get() + 1);
        let wait = self.gate.as_ref().map(Gate::wait);
        Box::pin(async move {
            let ready = wait.is_none();
            if let Some(wait) = wait {
                wait.await;
            }
            Ok(DeployReadiness { ready })
        })
    }
}

#[test]
fn refreshes_deployment_readiness_when_a_user_task_settles() {
    world(async {
        let rig = Rig::new();
        let deploy = Rc::new(Deploys::default());
        rig.tasks.add("user-task", Some("user"));

        let heartbeat = rig.heartbeat();
        heartbeat.set_deploy_trigger(deploy.clone());
        heartbeat.start().unwrap();
        heartbeat.on_task_settled("user-task").unwrap();
        flush().await;

        assert_eq!(deploy.checks.get(), 1);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn does_not_refresh_deployment_readiness_for_daemon_origin_tasks() {
    world(async {
        let rig = Rig::new();
        let deploy = Rc::new(Deploys::default());
        rig.tasks.add("daemon-task", Some("daemon"));
        let known = rig.tasks.known.borrow()[0].origin;
        assert_eq!(known, Some(TaskOrigin::Daemon));
        assert_eq!(rig.tasks.known.borrow()[0].status, TaskStatus::Completed);

        let heartbeat = rig.heartbeat();
        heartbeat.set_deploy_trigger(deploy.clone());
        heartbeat.start().unwrap();
        heartbeat.on_task_settled("daemon-task").unwrap();
        flush().await;

        assert_eq!(deploy.checks.get(), 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn deduplicates_concurrent_deployment_readiness_refreshes() {
    world(async {
        let rig = Rig::new();
        let gate = Gate::default();
        let deploy = Rc::new(Deploys {
            checks: Cell::new(0),
            gate: Some(gate.clone()),
        });
        rig.tasks.add("first", Some("user"));
        rig.tasks.add("second", Some("user"));

        let heartbeat = rig.heartbeat();
        heartbeat.set_deploy_trigger(deploy.clone());
        heartbeat.start().unwrap();
        heartbeat.on_task_settled("first").unwrap();
        heartbeat.on_task_settled("second").unwrap();

        assert_eq!(deploy.checks.get(), 1);

        gate.open();
        flush().await;
        heartbeat.stop().unwrap();
    });
}

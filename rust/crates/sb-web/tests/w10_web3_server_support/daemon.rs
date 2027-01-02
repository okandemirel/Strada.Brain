//! The running daemon's handles: the calls the routes make, counted.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_budget::daemon::budget::budget_tracker::{BudgetTracker, TrackerEntry, TrackerStorage};
use sb_contracts::config::subsystem_config_types::{
    DaemonBackoffConfig, DaemonBudgetConfig, DaemonConfig, DaemonHeartbeatConfig,
    DaemonSecurityConfig, DaemonTriggersConfig, DeploymentConfig, DeploymentUrgency, ModelTier,
};
use sb_contracts::daemon::reporting::notification_types::{
    NotificationHistoryEntry, NotificationOutcome, NotificationPayload, UrgencyLevel,
};
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::deployment::deployment_executor::Proposal;
use sb_daemon::daemon::deployment::deployment_types::{DeployError, DeployResult, ReadinessResult};
use sb_daemon::daemon::deployment::logger::{DeployLogger, Logged};
use sb_daemon::daemon::heartbeat_loop::{DaemonStatus, TriggerFireOutcome};
use sb_daemon::daemon::propose_deployment::DeployProposalOutcome;
use sb_daemon::daemon::reporting::digest_reporter::DigestDelivery;
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::triggers::deploy_trigger::{
    DeployTrigger, DeploymentRunner, ReadinessSource,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_web::daemon::daemon_cli::{
    DaemonAgents, DaemonConsolidation, DaemonContext, DaemonDigest, DaemonHeartbeat,
    DaemonNotifications, DaemonReadiness,
};
use sb_web::dashboard::server::{ConsolidationServices, DaemonWiring, DashboardServer};

use super::fakes::{js, registry};
use crate::common::TempDir;

fn done<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

/// What the stand-ins were asked, one line a call, and what some of them are to answer.
#[derive(Default)]
pub struct Calls {
    pub log: RefCell<Vec<String>>,
    /// What the next fire answers instead of the usual.
    pub refuse_next: RefCell<Option<String>>,
    /// What the next consolidation cycle does.
    pub next_cycle: RefCell<Option<LocalFuture<'static, Result<Value, AppError>>>>,
    /// The next readiness check never settles.
    pub readiness_hangs: Cell<bool>,
    pub running: Cell<bool>,
}

impl Calls {
    pub fn note(&self, line: impl Into<String>) {
        self.log.borrow_mut().push(line.into());
    }

    /// The calls whose line starts with `name`.
    pub fn of(&self, name: &str) -> Vec<String> {
        self.log
            .borrow()
            .iter()
            .filter(|line| line.split(' ').next() == Some(name))
            .cloned()
            .collect()
    }

    pub fn count(&self, name: &str) -> usize {
        self.of(name).len()
    }
}

pub struct Heartbeat {
    pub calls: Rc<Calls>,
    pub breaker: Rc<CircuitBreaker>,
}

impl DaemonHeartbeat for Heartbeat {
    fn is_running(&self) -> bool {
        self.calls.running.get()
    }
    fn start(&self) -> Result<(), AppError> {
        self.calls.note("start");
        Ok(())
    }
    fn stop(&self) -> Result<(), AppError> {
        self.calls.note("stop");
        Ok(())
    }
    fn get_daemon_status(&self) -> Result<DaemonStatus, AppError> {
        Ok(DaemonStatus {
            running: true,
            interval_ms: 60_000.0,
            trigger_count: 0.0,
            last_tick: None,
            budget_usage: sb_budget::daemon::budget::budget_tracker::BudgetUsage {
                used_usd: 0.5,
                limit_usd: Some(10.0),
                pct: 5.0,
                scope: sb_contracts::config::subsystem_config_types::DaemonBudgetScope::System,
            },
        })
    }
    fn get_circuit_breaker(&self, name: &sb_js::JsString) -> Option<Rc<CircuitBreaker>> {
        let name = name.to_string_lossy();
        (name == "nightly").then(|| self.breaker.clone())
    }
    fn fire_now(&self, name: &sb_js::JsString) -> Result<TriggerFireOutcome, AppError> {
        let name = name.to_string_lossy();
        self.calls.note(format!("fire_now {name}"));
        if let Some(reason) = self.calls.refuse_next.borrow_mut().take() {
            return Ok(TriggerFireOutcome::Refused {
                gate: sb_daemon::daemon::heartbeat_loop::TriggerFireGate::NotDue,
                reason,
            });
        }
        Ok(match name.as_str() {
            "nightly" => TriggerFireOutcome::Submitted {
                task_id: "task_1".into(),
            },
            "deploy-readiness" => TriggerFireOutcome::Approval,
            _ => TriggerFireOutcome::NotFound,
        })
    }
    /// The loop's own is `sb_daemon::daemon::propose_deployment`; this one keeps what the
    /// route handed over and fires the trigger by its name.
    fn propose_deployment(
        &self,
        trigger: Option<&DeployTrigger>,
        readiness: ReadinessResult,
    ) -> Result<DeployProposalOutcome, AppError> {
        let name = trigger.map(|t| sb_contracts::daemon::daemon_types::ITrigger::metadata(t).name);
        let name = name.unwrap_or_default();
        self.calls
            .note(format!("propose {name} ready={}", readiness.ready));
        Ok(match self.fire_now(&name.as_str().into())? {
            TriggerFireOutcome::Refused { reason, .. } => DeployProposalOutcome::NotProposed {
                reason: reason.to_string(),
            },
            _ => DeployProposalOutcome::Proposed,
        })
    }
}

/// The budget's ledger, in memory.
pub struct Ledger {
    pub calls: Rc<Calls>,
    state: RefCell<HashMap<String, String>>,
}

impl TrackerStorage for Ledger {
    fn insert_budget_entry(&self, _: TrackerEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn sum_budget_since(&self, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn sum_budget_for_source(&self, _: &str, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn set_daemon_state(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.calls.note("reset_budget");
        self.state
            .borrow_mut()
            .insert(key.to_owned(), value.to_owned());
        Ok(())
    }
    fn get_daemon_state(&self, key: &str) -> Result<Option<String>, AppError> {
        Ok(self.state.borrow().get(key).cloned())
    }
}

struct Other(Rc<Calls>);

impl DaemonDigest for Other {
    fn preview_digest(&self) -> Result<JsString, AppError> {
        Ok("**preview**".into())
    }
    fn send_digest(&self) -> LocalFuture<'static, Result<DigestDelivery, AppError>> {
        self.0.note("send_digest");
        done(Ok(DigestDelivery {
            markdown: "**digest**".into(),
            delivered: true,
            reason: None,
        }))
    }
}

impl DaemonNotifications for Other {
    fn get_history(
        &self,
        limit: f64,
        level: Option<UrgencyLevel>,
    ) -> Result<Vec<NotificationHistoryEntry>, AppError> {
        let level = level.map_or("-", UrgencyLevel::as_str);
        self.0.note(format!("history {limit} {level}"));
        Ok(Vec::new())
    }
    fn notify(
        &self,
        payload: NotificationPayload,
    ) -> LocalFuture<'static, Result<NotificationOutcome, AppError>> {
        self.0.note(format!(
            "notify {} {} {}",
            payload.level.as_str(),
            payload.title.to_string_lossy(),
            payload.message.to_string_lossy()
        ));
        done(Ok(NotificationOutcome {
            delivered_to: vec!["dashboard".to_owned()],
            missed: None,
        }))
    }
}

impl DaemonAgents for Other {
    fn stop_agent(
        self: Rc<Self>,
        id: String,
        force: bool,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.0.note(format!("stop_agent {id} {force}"));
        done(Ok(()))
    }
    fn start_agent(self: Rc<Self>, id: String) -> LocalFuture<'static, Result<(), AppError>> {
        self.0.note(format!("start_agent {id}"));
        done(Ok(()))
    }
    fn set_budget_cap(&self, id: &str, cap_usd: f64) -> Result<(), AppError> {
        self.0.note(format!("set_budget_cap {id} {cap_usd}"));
        Ok(())
    }
}

fn completed_cycle() -> Value {
    js(&serde_json::json!({
        "status": "completed", "processed": 2, "remaining": 0, "clustersFound": 2,
        "costUsd": 0.01
    }))
}

impl DaemonConsolidation for Other {
    fn get_stats(&self) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn preview(&self) -> LocalFuture<'static, Result<Object, AppError>> {
        let preview = js(&serde_json::json!({
            "clusters": [], "estimatedCostPerCluster": 0, "totalEstimatedCost": 0
        }));
        done(Ok(preview.as_object().unwrap().clone()))
    }
    fn run_cycle(&self) -> LocalFuture<'static, Result<Value, AppError>> {
        self.0.note("run_cycle");
        let next = self.0.next_cycle.borrow_mut().take();
        next.unwrap_or_else(|| done(Ok(completed_cycle())))
    }
    fn undo(&self, log_id: sb_js::JsString) -> LocalFuture<'static, Result<(), AppError>> {
        let log_id = log_id.to_string_lossy();
        self.0.note(format!("undo {log_id}"));
        done(if log_id == "log-1" {
            Ok(())
        } else {
            Err(AppError::new(format!(
                "Consolidation log entry not found: {log_id}"
            )))
        })
    }
}

impl DaemonReadiness for Other {
    fn check_readiness(&self, _: bool) -> LocalFuture<'static, Result<ReadinessResult, AppError>> {
        self.0.note("check_readiness");
        if self.0.readiness_hangs.replace(false) {
            return Box::pin(std::future::pending());
        }
        done(Ok(ReadinessResult {
            ready: true,
            reason: None,
            test_passed: true,
            git_clean: true,
            branch_match: true,
            timestamp: 1.0,
            cached: false,
        }))
    }
}

/// What the deploy trigger of the context holds: none of it is to be asked.
struct Unused(Rc<Calls>);

impl ReadinessSource for Unused {
    fn check_readiness(
        &self,
        _: bool,
    ) -> LocalFuture<'static, Result<ReadinessResult, DeployError>> {
        self.0.note("trigger_readiness_check");
        Box::pin(std::future::pending())
    }
    fn invalidate_cache(&self) {}
}

impl DeploymentRunner for Unused {
    fn execute(&self, _: Proposal) -> LocalFuture<'static, Result<DeployResult, DeployError>> {
        self.0.note("execute");
        Box::pin(std::future::pending())
    }
    fn is_in_progress(&self) -> bool {
        false
    }
    fn log_proposal(&self) -> Result<String, DeployError> {
        Ok("proposal".to_owned())
    }
}

impl DeployLogger for Unused {
    fn debug(&self, _: &str, _: Option<sb_log::Meta>) -> Logged {
        Ok(())
    }
    fn info(&self, _: &str, _: Option<sb_log::Meta>) -> Logged {
        Ok(())
    }
    fn warn(&self, _: &str, _: Option<sb_log::Meta>) -> Logged {
        Ok(())
    }
    fn error(&self, _: &str, _: Option<sb_log::Meta>) -> Logged {
        Ok(())
    }
    fn warn_units(&self, _: JsString) -> Logged {
        Ok(())
    }
}

pub fn config() -> DaemonConfig {
    DaemonConfig {
        heartbeat: DaemonHeartbeatConfig {
            interval_ms: 60_000.0,
            heartbeat_file: "HEARTBEAT.md".to_owned(),
            idle_pause: false,
        },
        security: DaemonSecurityConfig {
            approval_timeout_min: 30.0,
            auto_approve_tools: Vec::new(),
        },
        budget: DaemonBudgetConfig {
            daily_budget_usd: Some(10.0),
            warn_pct: 0.8,
            limit_scope: None,
        },
        backoff: DaemonBackoffConfig {
            base_cooldown_ms: 1000.0,
            max_cooldown_ms: 3000.0,
            failure_threshold: 1.0,
        },
        timezone: String::new(),
        triggers: DaemonTriggersConfig {
            webhook_secret: None,
            webhook_rate_limit: "10/min".to_owned(),
            dedup_window_ms: 0.0,
            default_debounce_ms: 0.0,
            checklist_morning_hour: 9.0,
            checklist_afternoon_hour: 14.0,
            checklist_evening_hour: 18.0,
        },
        trigger_fire_retention_days: 30.0,
    }
}

pub struct Daemon {
    pub calls: Rc<Calls>,
    pub context: Rc<DaemonContext>,
    pub queue: Rc<ApprovalQueue>,
    pub storage: Rc<DaemonStorage>,
    pub tiers: Rc<TierRouter>,
    pub breaker: Rc<CircuitBreaker>,
    _dir: TempDir,
}

impl Daemon {
    pub fn new() -> Self {
        let dir = TempDir::new("web3-daemon-");
        let calls = Rc::new(Calls::default());
        calls.running.set(true);
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = Rc::new(DaemonStorage::new(db, dir.join("daemon.db")));
        storage.initialize().unwrap();
        let queue = Rc::new(ApprovalQueue::new(storage.clone(), 30.0, None));
        let breaker = Rc::new(CircuitBreaker::new(1.0, 1000.0, 3000.0));
        let tiers = Rc::new(TierRouter::new(&[], None).unwrap());
        let ledger = Rc::new(Ledger {
            calls: calls.clone(),
            state: RefCell::default(),
        });
        let config = config();
        let unused = Rc::new(Unused(calls.clone()));
        let deployment = DeploymentConfig {
            enabled: true,
            script_path: None,
            test_command: "true".to_owned(),
            target_branch: "main".to_owned(),
            require_clean_git: true,
            test_timeout_ms: 1000.0,
            execution_timeout_ms: 1000.0,
            cooldown_minutes: 1.0,
            notification_urgency: DeploymentUrgency::Low,
            post_script_path: None,
            rollback_script_path: None,
        };
        let deploy_trigger = DeployTrigger::new(
            unused.clone(),
            queue.clone(),
            breaker.clone(),
            unused.clone(),
            deployment,
            unused,
        );
        let other = Rc::new(Other(calls.clone()));
        let context = Rc::new(DaemonContext {
            heartbeat_loop: Rc::new(Heartbeat {
                calls: calls.clone(),
                breaker: breaker.clone(),
            }),
            registry: registry(Vec::new()),
            budget_tracker: Rc::new(BudgetTracker::new(ledger, config.budget.clone())),
            approval_queue: queue.clone(),
            storage: storage.clone(),
            config: Rc::new(config),
            digest_reporter: Some(other.clone()),
            notification_router: Some(other.clone()),
            memory_manager: None,
            learning_storage: None,
            chain_resilience_config: None,
            agent_manager: Some(other.clone()),
            agent_budget_tracker: None,
            delegation_manager: None,
            delegation_log: None,
            tier_router: Some(tiers.clone()),
            consolidation_engine: Some(other.clone()),
            deployment_executor: None,
            readiness_checker: Some(other),
            deploy_trigger: Some(deploy_trigger),
        });
        Daemon {
            calls,
            context,
            queue,
            storage,
            tiers,
            breaker,
            _dir: dir,
        }
    }

    pub fn wire(&self, server: &DashboardServer) {
        server.set_daemon_context(DaemonWiring {
            cli_context: Some(self.context.clone()),
            approval_queue: Some(self.queue.clone()),
            ..DaemonWiring::default()
        });
        server.register_consolidation_deployment_services(ConsolidationServices {
            readiness_checker: self.context.readiness_checker.clone(),
            ..ConsolidationServices::default()
        });
    }

    /// A pending request of the queue.
    pub fn approval(&self) -> String {
        let mut params = Object::new();
        params.insert("proposalId", Value::from("proposal-1"));
        self.queue
            .enqueue("deployment", &params, Some("deploy-readiness"), None)
            .unwrap()
            .id
    }

    pub fn pending(&self, id: &str) -> bool {
        self.queue.get_by_id(id).unwrap().unwrap().status.as_str() == "pending"
    }

    pub fn tier(&self, task: &str) -> Option<ModelTier> {
        self.tiers.get_override(task)
    }
}

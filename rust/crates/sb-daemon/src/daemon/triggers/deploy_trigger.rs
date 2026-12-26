//! `src/daemon/triggers/deploy-trigger.ts`. On the owner list (automatic deployment).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::{DeploymentUrgency, UrgencyLevel};
use sb_contracts::daemon::daemon_types::{
    ApprovalStatus, ITrigger, TriggerMetadata, TriggerState, TriggerType,
};
use sb_contracts::LocalFuture;
use sb_js::json::{Object, Value};
use sb_rt::{date_now, start};

use crate::daemon::deployment::deployment_executor::{DeploymentExecutor, Proposal};
use crate::daemon::deployment::deployment_types::{
    DeployError, DeployResult, DeploymentConfig, ReadinessResult,
};
use crate::daemon::deployment::logger::{DeployLogger, meta};
use crate::daemon::deployment::readiness_checker::ReadinessChecker;
use crate::daemon::heartbeat_loop::{DeployReadiness, DeployTrigger as LoopDeployTrigger};
use crate::daemon::resilience::circuit_breaker::CircuitBreaker;
use crate::daemon::security::approval_queue::ApprovalQueue;
use crate::daemon::triggers::deploy_approval_bridge::DeployApprovalHandler;

const NAME: &str = "deploy-readiness";

/// What the trigger takes from the readiness checker.
pub trait ReadinessSource {
    fn check_readiness(
        &self,
        force_refresh: bool,
    ) -> LocalFuture<'static, Result<ReadinessResult, DeployError>>;
    fn invalidate_cache(&self);
}

impl ReadinessSource for ReadinessChecker {
    fn check_readiness(
        &self,
        force_refresh: bool,
    ) -> LocalFuture<'static, Result<ReadinessResult, DeployError>> {
        ReadinessChecker::check_readiness(self, force_refresh)
    }
    fn invalidate_cache(&self) {
        ReadinessChecker::invalidate_cache(self);
    }
}

/// What the trigger takes from the executor.
pub trait DeploymentRunner {
    fn execute(
        &self,
        proposal: Proposal,
    ) -> LocalFuture<'static, Result<DeployResult, DeployError>>;
    fn is_in_progress(&self) -> bool;
    fn log_proposal(&self) -> Result<String, DeployError>;
}

impl DeploymentRunner for DeploymentExecutor {
    fn execute(
        &self,
        proposal: Proposal,
    ) -> LocalFuture<'static, Result<DeployResult, DeployError>> {
        DeploymentExecutor::execute(self, proposal)
    }
    fn is_in_progress(&self) -> bool {
        DeploymentExecutor::is_in_progress(self)
    }
    fn log_proposal(&self) -> Result<String, DeployError> {
        DeploymentExecutor::log_proposal(self, None)
    }
}

struct Inner {
    checker: Rc<dyn ReadinessSource>,
    approval_queue: Rc<ApprovalQueue>,
    circuit_breaker: Rc<CircuitBreaker>,
    executor: Rc<dyn DeploymentRunner>,
    config: DeploymentConfig,
    logger: Rc<dyn DeployLogger>,
    proposal_pending: Cell<bool>,
    /// When the last proposal settled; starts the cooldown.
    cooldown_started_at: Cell<f64>,
    cached_readiness: RefCell<Option<ReadinessResult>>,
}

#[derive(Clone)]
pub struct DeployTrigger(Rc<Inner>);

fn urgency(level: DeploymentUrgency) -> UrgencyLevel {
    match level {
        DeploymentUrgency::Low => UrgencyLevel::Low,
        DeploymentUrgency::Medium => UrgencyLevel::Medium,
        DeploymentUrgency::High => UrgencyLevel::High,
        DeploymentUrgency::Critical => UrgencyLevel::Critical,
    }
}

fn text(value: &str) -> Value {
    Value::String(value.into())
}

impl DeployTrigger {
    pub fn new(
        checker: Rc<dyn ReadinessSource>,
        approval_queue: Rc<ApprovalQueue>,
        circuit_breaker: Rc<CircuitBreaker>,
        executor: Rc<dyn DeploymentRunner>,
        config: DeploymentConfig,
        logger: Rc<dyn DeployLogger>,
    ) -> Self {
        DeployTrigger(Rc::new(Inner {
            checker,
            approval_queue,
            circuit_breaker,
            executor,
            config,
            logger,
            proposal_pending: Cell::new(false),
            cooldown_started_at: Cell::new(0.0),
            cached_readiness: RefCell::new(None),
        }))
    }

    fn cooling_down(&self, now: f64) -> bool {
        let started = self.0.cooldown_started_at.get();
        started > 0.0 && now < started + self.0.config.cooldown_minutes * 60_000.0
    }

    /// Executes an approved proposal or cools down after a denied one. Either way the
    /// readiness the proposal was built on is spent.
    pub fn on_approval_decided(
        &self,
        decision: ApprovalStatus,
        proposal_id: String,
        decided_by: Option<String>,
    ) -> LocalFuture<'static, Option<DeployResult>> {
        let this = self.clone();
        Box::pin(async move {
            let inner = &this.0;
            inner.proposal_pending.set(false);
            let decided = |id: &str| {
                meta([
                    ("proposalId", text(id)),
                    (
                        "decidedBy",
                        decided_by.as_deref().map_or(Value::Undefined, text),
                    ),
                ])
            };

            if decision == ApprovalStatus::Denied {
                this.settle_proposal(date_now());
                inner
                    .logger
                    .info("Deployment denied", decided(&proposal_id));
                return None;
            }

            inner
                .logger
                .info("Deployment approved, executing", decided(&proposal_id));

            let executed = start(inner.executor.execute(Proposal {
                id: proposal_id.clone(),
                approved_by: decided_by.clone(),
                agent_id: None,
            }))
            .await;
            match executed {
                Ok(result) => {
                    if result.success {
                        inner.circuit_breaker.record_success();
                        this.settle_proposal(date_now());
                    } else {
                        inner.circuit_breaker.record_failure();
                    }
                    this.spend_readiness();
                    Some(result)
                }
                Err(error) => {
                    inner.circuit_breaker.record_failure();
                    this.spend_readiness();
                    inner.logger.error(
                        "Deployment execution error",
                        meta([
                            ("proposalId", text(&proposal_id)),
                            ("error", text(&error.to_js_string())),
                        ]),
                    );
                    None
                }
            }
        })
    }

    fn spend_readiness(&self) {
        self.0.cached_readiness.borrow_mut().take();
        self.0.checker.invalidate_cache();
    }

    fn settle_proposal(&self, now: f64) {
        self.0.cooldown_started_at.set(now);
        self.spend_readiness();
    }

    /// Forces a readiness check and keeps its result.
    pub fn trigger_readiness_check(
        &self,
    ) -> LocalFuture<'static, Result<ReadinessResult, DeployError>> {
        let this = self.clone();
        Box::pin(async move {
            let result = start(this.0.checker.check_readiness(true)).await?;
            *this.0.cached_readiness.borrow_mut() = Some(result.clone());
            Ok(result)
        })
    }

    /// `None` forgets the readiness.
    pub fn set_cached_readiness(&self, result: Option<ReadinessResult>) {
        *self.0.cached_readiness.borrow_mut() = result;
    }
}

impl ITrigger for DeployTrigger {
    fn metadata(&self) -> TriggerMetadata {
        TriggerMetadata {
            name: NAME.to_owned(),
            description: "Deployment readiness detection".into(),
            r#type: TriggerType::Deploy,
            cooldown_seconds: None,
        }
    }

    fn should_fire(&self, now: f64) -> Result<bool, AppError> {
        let inner = &self.0;
        if inner.circuit_breaker.is_open() || inner.executor.is_in_progress() {
            return Ok(false);
        }
        if inner.proposal_pending.get() {
            let pending = inner.approval_queue.get_pending()?;
            if pending
                .iter()
                .any(|entry| entry.trigger_name.as_deref() == Some(NAME))
            {
                return Ok(false);
            }
            // Expired or decided without a callback: cool down and wait for a fresh check.
            inner.proposal_pending.set(false);
            self.settle_proposal(now);
            return Ok(false);
        }
        if self.cooling_down(now) {
            return Ok(false);
        }
        Ok(inner
            .cached_readiness
            .borrow()
            .as_ref()
            .is_some_and(|readiness| readiness.ready))
    }

    fn on_fired(&self, _now: f64) -> Result<(), AppError> {
        let inner = &self.0;
        let proposal_id = inner
            .executor
            .log_proposal()
            .map_err(|error| AppError::new(error.message))?;
        let readiness = inner.cached_readiness.borrow().clone();
        let readiness = readiness.as_ref();
        let mut params = Object::new();
        params.insert("proposalId", proposal_id.as_str());
        params.insert("testPassed", readiness.is_some_and(|r| r.test_passed));
        params.insert("gitClean", readiness.is_some_and(|r| r.git_clean));
        params.insert("branchMatch", readiness.is_some_and(|r| r.branch_match));
        params.insert(
            "readinessTimestamp",
            readiness.map_or(0.0, |r| r.timestamp),
        );
        inner.approval_queue.enqueue(
            "deployment",
            &params,
            Some(NAME),
            Some(urgency(inner.config.notification_urgency)),
        )?;
        inner.proposal_pending.set(true);
        inner.logger.info(
            "Deployment proposed",
            meta([("proposalId", text(&proposal_id))]),
        );
        Ok(())
    }

    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }

    fn get_state(&self) -> TriggerState {
        if self.0.circuit_breaker.is_open() {
            TriggerState::Disabled
        } else if self.cooling_down(date_now()) {
            TriggerState::Paused
        } else {
            TriggerState::Active
        }
    }
}

impl LoopDeployTrigger for DeployTrigger {
    fn trigger_readiness_check(&self) -> LocalFuture<'static, Result<DeployReadiness, AppError>> {
        let check = DeployTrigger::trigger_readiness_check(self);
        Box::pin(async move {
            match check.await {
                Ok(result) => Ok(DeployReadiness {
                    ready: result.ready,
                }),
                Err(error) => Err(AppError::new(error.message)),
            }
        })
    }
}

impl DeployApprovalHandler for DeployTrigger {
    fn on_approval_decided(
        &self,
        decision: ApprovalStatus,
        proposal_id: String,
        decided_by: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let decided = DeployTrigger::on_approval_decided(self, decision, proposal_id, decided_by);
        Box::pin(async move {
            decided.await;
            Ok(())
        })
    }
}

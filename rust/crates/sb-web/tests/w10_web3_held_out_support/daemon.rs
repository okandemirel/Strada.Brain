//! What the daemon's context holds, and the budget's rows.

use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::owner::OwnerRow;
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::{
    BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities,
};
use sb_budget::daemon::budget::budget_tracker::{BudgetUsage, TrackerEntry, TrackerStorage};
use sb_contracts::config::subsystem_config_types::DaemonBudgetScope;
use sb_contracts::core::auto_updater::UpdateCheckResult;
use sb_contracts::daemon::daemon_types::*;
use sb_contracts::daemon::reporting::notification_types::*;
use sb_contracts::traits::UpdateControl;
use sb_daemon::daemon::deployment::deployment_types::ReadinessResult;
use sb_daemon::daemon::heartbeat_loop::{DaemonStatus, TriggerFireGate, TriggerFireOutcome};
use sb_daemon::daemon::propose_deployment::DeployProposalOutcome;
use sb_daemon::daemon::reporting::digest_reporter::DigestDelivery;
use sb_daemon::daemon::triggers::deploy_trigger::DeployTrigger;
use sb_web::daemon::daemon_cli::*;

use super::dashboard::Told;
use super::*;

type Answer<T> = Result<T, AppError>;
type Later<T> = LocalFuture<'static, Answer<T>>;

impl DaemonHeartbeat for Told {
    fn is_running(&self) -> bool {
        self.0.ask("heartbeat.isRunning", Vec::new()).unwrap() == Value::Bool(true)
    }
    fn start(&self) -> Answer<()> {
        self.0.ask("heartbeat.start", Vec::new()).map(|_| ())
    }
    fn stop(&self) -> Answer<()> {
        self.0.ask("heartbeat.stop", Vec::new()).map(|_| ())
    }
    fn get_daemon_status(&self) -> Answer<DaemonStatus> {
        let status = self.0.ask("heartbeat.getDaemonStatus", Vec::new())?;
        let usage = get(&status, "budgetUsage").unwrap();
        Ok(DaemonStatus {
            running: flag(&status, "running"),
            interval_ms: number(&status, "intervalMs").unwrap(),
            trigger_count: number(&status, "triggerCount").unwrap(),
            last_tick: None,
            budget_usage: BudgetUsage {
                used_usd: number(usage, "usedUsd").unwrap(),
                limit_usd: number(usage, "limitUsd"),
                pct: number(usage, "pct").unwrap(),
                scope: DaemonBudgetScope::System,
            },
        })
    }
    fn get_circuit_breaker(&self, name: &sb_js::JsString) -> Option<Rc<CircuitBreaker>> {
        self.0.breakers.get(&name.to_utf8()?).cloned()
    }
    fn fire_now(&self, name: &sb_js::JsString) -> Answer<TriggerFireOutcome> {
        let outcome = self.0.ask("heartbeat.fireNow", vec![name.clone().into()])?;
        Ok(match text(&outcome, "status").unwrap().as_str() {
            "submitted" => TriggerFireOutcome::Submitted {
                task_id: text(&outcome, "taskId").unwrap(),
            },
            "approval" => TriggerFireOutcome::Approval,
            "refused" => TriggerFireOutcome::Refused {
                gate: TriggerFireGate::NotDue,
                reason: text(&outcome, "reason").unwrap(),
            },
            _ => TriggerFireOutcome::NotFound,
        })
    }
    fn propose_deployment(
        &self,
        trigger: Option<&DeployTrigger>,
        _: ReadinessResult,
    ) -> Answer<DeployProposalOutcome> {
        assert!(trigger.is_none(), "these contexts have no deploy trigger");
        Ok(DeployProposalOutcome::NotProposed {
            reason: "the deploy trigger is not running in this Strada".to_owned(),
        })
    }
}

impl DaemonDigest for Told {
    fn preview_digest(&self) -> Answer<JsString> {
        let preview = self.0.ask("digest.previewDigest", Vec::new())?;
        Ok(preview.as_str().unwrap().clone())
    }
    fn send_digest(&self) -> Later<DigestDelivery> {
        let read = |v: &Value| DigestDelivery {
            markdown: js(v, "markdown").unwrap(),
            delivered: flag(v, "delivered"),
            reason: text(v, "reason"),
        };
        self.0.later("digest.sendDigest", Vec::new(), read)
    }
}

impl DaemonNotifications for Told {
    fn get_history(
        &self,
        limit: f64,
        level: Option<UrgencyLevel>,
    ) -> Answer<Vec<NotificationHistoryEntry>> {
        let args = vec![limit.into(), or_null(level.map(UrgencyLevel::as_str))];
        let entries = items(self.0.ask("notifications.getHistory", args)?);
        let entries = entries.iter().map(|e| NotificationHistoryEntry {
            id: number(e, "id").unwrap(),
            urgency: UrgencyLevel::parse(&text(e, "urgency").unwrap()).unwrap(),
            title: js(e, "title").unwrap(),
            message: js(e, "message").unwrap(),
            delivered_to: texts(e, "deliveredTo"),
            created_at: number(e, "createdAt").unwrap(),
        });
        Ok(entries.collect())
    }
    fn notify(&self, payload: NotificationPayload) -> Later<NotificationOutcome> {
        let mut given = Object::new();
        given.insert("level", payload.level.as_str());
        given.insert("title", payload.title);
        given.insert("message", payload.message);
        given.insert("timestamp", payload.timestamp);
        let read = |v: &Value| NotificationOutcome {
            delivered_to: texts(v, "deliveredTo"),
            missed: js(v, "missed"),
        };
        let args = vec![Value::Object(given)];
        self.0.later("notifications.notify", args, read)
    }
}

impl DaemonAgents for Told {
    fn stop_agent(self: Rc<Self>, id: String, force: bool) -> Later<()> {
        // The trait has no "not said": it stands for `undefined`, which the original hands on.
        let force = if force {
            Value::Bool(true)
        } else {
            Value::Null
        };
        self.0
            .later("control.stopAgent", vec![id.into(), force], |_| ())
    }
    fn start_agent(self: Rc<Self>, id: String) -> Later<()> {
        self.0.later("control.startAgent", vec![id.into()], |_| ())
    }
    fn set_budget_cap(&self, id: &str, cap_usd: f64) -> Answer<()> {
        let args = vec![id.into(), cap_usd.into()];
        self.0.ask("control.setBudgetCap", args).map(|_| ())
    }
}

impl DaemonConsolidation for Told {
    fn get_stats(&self) -> Answer<Value> {
        unreachable!("no route asks the daemon's engine for its statistics")
    }
    fn preview(&self) -> Later<Object> {
        let read = |v: &Value| v.as_object().cloned().unwrap_or_default();
        self.0.later("engine.preview", Vec::new(), read)
    }
    fn run_cycle(&self) -> Later<Value> {
        self.0.later("engine.runCycle", Vec::new(), Value::clone)
    }
    fn undo(&self, log_id: sb_js::JsString) -> Later<()> {
        self.0.later("engine.undo", vec![log_id.into()], |_| ())
    }
}

impl DaemonReadiness for Told {
    fn check_readiness(&self, force: bool) -> Later<ReadinessResult> {
        let read = |v: &Value| ReadinessResult {
            ready: flag(v, "ready"),
            reason: text(v, "reason"),
            test_passed: flag(v, "testPassed"),
            git_clean: flag(v, "gitClean"),
            branch_match: flag(v, "branchMatch"),
            timestamp: number(v, "timestamp").unwrap(),
            cached: flag(v, "cached"),
        };
        let args = vec![Value::Bool(force)];
        self.0.later("readiness.checkReadiness", args, read)
    }
}

#[async_trait::async_trait(?Send)]
impl UpdateControl for Told {
    async fn request_immediate_check(&self) -> Answer<UpdateCheckResult> {
        let result = self.0.ask("updater.requestImmediateCheck", Vec::new())?;
        Ok(UpdateCheckResult {
            available: flag(&result, "available"),
            current_version: text(&result, "currentVersion").unwrap(),
            latest_version: get(&result, "latestVersion").cloned(),
            latest_revision: None,
            held_back: text(&result, "heldBack"),
            error: text(&result, "error"),
        })
    }
}

/// A trigger with the state and the next run it was given.
pub struct Scheduled {
    pub name: String,
    pub r#type: TriggerType,
    pub state: TriggerState,
    pub next_run: Option<f64>,
}

impl ITrigger for Scheduled {
    fn metadata(&self) -> TriggerMetadata {
        TriggerMetadata {
            name: self.name.clone(),
            description: self.name.as_str().into(),
            r#type: self.r#type,
            cooldown_seconds: None,
        }
    }
    fn should_fire(&self, _: f64) -> Answer<bool> {
        Ok(false)
    }
    fn on_fired(&self, _: f64) -> Answer<()> {
        Ok(())
    }
    fn get_next_run(&self) -> Answer<Option<f64>> {
        Ok(self.next_run)
    }
    fn get_state(&self) -> TriggerState {
        self.state
    }
}

pub struct Silent;

impl BudgetEventBus for Silent {
    fn emit(&self, _: BudgetEvent) -> Answer<()> {
        Ok(())
    }
}

impl TrackerStorage for Ledger {
    fn insert_budget_entry(&self, _: TrackerEntry) -> Answer<()> {
        Ok(())
    }
    fn sum_budget_since(&self, _: f64) -> Answer<f64> {
        Ok(0.0)
    }
    fn sum_budget_for_source(&self, _: &str, _: f64) -> Answer<f64> {
        Ok(0.0)
    }
    fn set_daemon_state(&self, key: &str, _: &str) -> Answer<()> {
        self.table.calls.borrow_mut().push(format!("state {key}"));
        Ok(())
    }
    fn get_daemon_state(&self, _: &str) -> Answer<Option<String>> {
        Ok(None)
    }
}

impl BudgetConfigStorage for Ledger {
    fn set_budget_config(&self, key: &str, value: &str) -> Answer<()> {
        let line = format!("ledger {key}={value}");
        self.table.calls.borrow_mut().push(line);
        self.rows.borrow_mut().insert(key, value);
        Ok(())
    }
    fn get_all_budget_config(&self) -> Answer<Object> {
        Ok(self.rows.borrow().clone())
    }
}

impl BudgetStorage for Ledger {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::default()
    }
    fn budget_transaction(&self, work: &mut dyn FnMut() -> Answer<()>) -> Answer<()> {
        work()
    }
    fn insert_budget_entry(&self, _: BudgetEntry) -> Answer<()> {
        Ok(())
    }
    fn insert_budget_entry_with_source(&self, _: BudgetEntry) -> Answer<()> {
        Ok(())
    }
    fn sum_budget_since(&self, _: f64) -> Answer<f64> {
        Ok(0.0)
    }
    fn sum_budget_by_source(&self, _: f64) -> Answer<Object> {
        Ok(Object::new())
    }
    fn sum_budget_for_source(&self, _: &str, _: f64) -> Answer<f64> {
        Ok(0.0)
    }
    fn sum_budget_since_for_agent(&self, _: f64, _: &str) -> Answer<f64> {
        Ok(0.0)
    }
    fn get_daily_history(&self, since: f64) -> Answer<Vec<DailyHistoryRow>> {
        let days = ((sb_rt::date_now() - since) / 86_400_000.0).round();
        let line = format!("ledger.getDailyHistory {days}d");
        self.table.calls.borrow_mut().push(line);
        Ok(Vec::new())
    }
    fn upsert_budget_reservation(&self, _: ReservationRow) -> Answer<()> {
        Ok(())
    }
    fn charge_budget_reservation(&self, _: &str, _: f64, _: f64) -> Answer<()> {
        Ok(())
    }
    fn delete_budget_reservation(&self, _: &str) -> Answer<()> {
        Ok(())
    }
    fn reconcile_budget_reservation(&self, _: &str, _: f64) -> Answer<bool> {
        Ok(false)
    }
    fn list_budget_reservations(&self) -> Answer<Vec<ReservationRow>> {
        Ok(Vec::new())
    }
    fn touch_budget_owner(&self, _: f64, _: &str, _: f64, _: &str) -> Answer<()> {
        Ok(())
    }
    fn list_budget_owners(&self) -> Answer<Vec<OwnerRow>> {
        Ok(Vec::new())
    }
    fn prune_budget_owners(&self, _: f64) -> Answer<()> {
        Ok(())
    }
}

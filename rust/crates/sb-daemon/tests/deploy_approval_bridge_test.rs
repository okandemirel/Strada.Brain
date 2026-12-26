//! `src/daemon/triggers/deploy-approval-bridge.test.ts`. The original mocks the queue's
//! `getById`; here the requests are in a real queue.
#![allow(clippy::unwrap_used)]

mod deploy_common;

use std::cell::RefCell;
use std::rc::Rc;

use deploy_common::{Logs, logs, text, world};
use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::daemon::daemon_events::{ApprovalDecidedEvent, DaemonEvent};
use sb_contracts::daemon::daemon_types::ApprovalStatus;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::triggers::deploy_approval_bridge::{
    DeployApprovalHandler, register_deploy_approval_bridge,
};
use sb_js::json::{Object, Value};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;
use sb_rt::{Bus, sleep};

type Call = (ApprovalStatus, String, Option<String>);

#[derive(Default)]
struct Trigger {
    calls: RefCell<Vec<Call>>,
    rejects: Option<&'static str>,
}

impl DeployApprovalHandler for Trigger {
    fn on_approval_decided(
        &self,
        decision: ApprovalStatus,
        proposal_id: String,
        decided_by: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.calls
            .borrow_mut()
            .push((decision, proposal_id, decided_by));
        let rejects = self.rejects;
        Box::pin(async move { rejects.map_or(Ok(()), |message| Err(AppError::new(message))) })
    }
}

struct Case {
    bus: Rc<Bus<DaemonEvent>>,
    queue: Rc<ApprovalQueue>,
    trigger: Rc<Trigger>,
    logs: Rc<Logs>,
    /// What the bus says its listeners threw.
    reported: Rc<RefCell<Vec<String>>>,
    _dir: TempDir,
}

fn case(rejects: Option<&'static str>) -> (Case, impl Fn()) {
    let dir = TempDir::new().unwrap();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(DaemonStorage::new(db, dir.join("daemon.db")));
    storage.initialize().unwrap();
    let queue = Rc::new(ApprovalQueue::new(storage, 30.0, None));
    let reported: Rc<RefCell<Vec<String>>> = Rc::default();
    let report = Rc::clone(&reported);
    let bus = Rc::new(Bus::new(
        move |error| report.borrow_mut().push(error.message.to_owned()),
        sb_rt::date_now,
    ));
    let trigger = Rc::new(Trigger {
        calls: RefCell::default(),
        rejects,
    });
    let log = logs();
    let unsubscribe =
        register_deploy_approval_bridge(bus.clone(), queue.clone(), trigger.clone(), log.clone());
    let case = Case {
        bus,
        queue,
        trigger,
        logs: log,
        reported,
        _dir: dir,
    };
    (case, unsubscribe)
}

impl Case {
    fn request(&self, tool: &str, trigger: &str, proposal_id: Value) -> String {
        let mut params = Object::new();
        params.insert("proposalId", proposal_id);
        self.queue
            .enqueue(tool, &params, Some(trigger), None)
            .unwrap()
            .id
    }

    fn deployment(&self) -> String {
        self.request("deployment", "deploy-readiness", text("proposal-1"))
    }

    fn decide(&self, approval_id: &str, decision: ApprovalStatus, by: Option<&str>) {
        self.bus
            .emit(&DaemonEvent::DaemonApprovalDecided(ApprovalDecidedEvent {
                approval_id: approval_id.to_owned(),
                decision,
                decided_by: by.map(str::to_owned),
                timestamp: 0.0,
            }));
    }

    fn calls(&self) -> Vec<Call> {
        self.trigger.calls.borrow().clone()
    }

    fn missing_id_warned(&self, approval_id: &str) {
        let meta = self
            .logs
            .meta("warn", "Deployment approval decision missing proposalId");
        assert_eq!(
            meta,
            Some(vec![("approvalId".to_owned(), text(approval_id))])
        );
    }
}

#[test]
fn forwards_deployment_approval_decisions_to_the_deploy_trigger() {
    world(async {
        let (c, unsubscribe) = case(None);
        let id = c.deployment();
        c.decide(&id, ApprovalStatus::Approved, Some("admin"));
        assert_eq!(
            c.calls(),
            [(
                ApprovalStatus::Approved,
                "proposal-1".to_owned(),
                Some("admin".to_owned())
            )]
        );
        unsubscribe();
    });
}

#[test]
fn ignores_non_deployment_approvals() {
    world(async {
        let (c, _) = case(None);
        let id = c.request("file_write", "daily-sync", text("proposal-1"));
        c.decide(&id, ApprovalStatus::Approved, Some("admin"));
        assert!(c.calls().is_empty());
    });
}

#[test]
fn warns_and_skips_deployment_approvals_without_a_proposal_id() {
    world(async {
        let (c, _) = case(None);
        let id = c.request("deployment", "deploy-readiness", Value::Undefined);
        c.decide(&id, ApprovalStatus::Approved, None);
        c.missing_id_warned(&id);
        assert!(c.calls().is_empty());
    });
}

#[test]
fn a_logger_that_throws_at_the_missing_id_fails_the_listener() {
    world(async {
        let (c, _) = case(None);
        c.logs.refuses.borrow_mut().push("missing".to_owned());
        let id = c.request("deployment", "deploy-readiness", Value::Undefined);
        c.decide(&id, ApprovalStatus::Approved, None);
        assert_eq!(*c.reported.borrow(), ["the log is full"]);
    });
}

#[test]
fn ignores_expired_approval_decisions() {
    world(async {
        let (c, _) = case(None);
        let id = c.deployment();
        c.decide(&id, ApprovalStatus::Expired, None);
        assert!(c.calls().is_empty());
    });
}

#[test]
fn ignores_events_when_get_by_id_returns_null() {
    world(async {
        let (c, _) = case(None);
        c.decide("no-such-approval", ApprovalStatus::Approved, None);
        assert!(c.calls().is_empty());
    });
}

#[test]
fn correctly_forwards_denied_decisions() {
    world(async {
        let (c, _) = case(None);
        let id = c.deployment();
        c.decide(&id, ApprovalStatus::Denied, Some("reviewer"));
        assert_eq!(
            c.calls(),
            [(
                ApprovalStatus::Denied,
                "proposal-1".to_owned(),
                Some("reviewer".to_owned())
            )]
        );
    });
}

#[test]
fn ignores_deployment_tool_with_wrong_trigger_name() {
    world(async {
        let (c, _) = case(None);
        let id = c.request("deployment", "other-trigger", text("proposal-1"));
        c.decide(&id, ApprovalStatus::Approved, None);
        assert!(c.calls().is_empty());
    });
}

#[test]
fn logs_error_when_on_approval_decided_rejects() {
    world(async {
        let (c, _) = case(Some("exec boom"));
        let id = c.request("deployment", "deploy-readiness", text("proposal-err"));
        c.decide(&id, ApprovalStatus::Approved, None);
        sleep(50.0).await;
        assert_eq!(
            c.logs
                .meta("error", "Failed to process deployment approval decision"),
            Some(vec![
                ("approvalId".to_owned(), text(&id)),
                ("proposalId".to_owned(), text("proposal-err")),
                ("error".to_owned(), text("exec boom")),
            ])
        );
    });
}

#[test]
fn unsubscribe_prevents_future_event_handling() {
    world(async {
        let (c, unsubscribe) = case(None);
        let id = c.deployment();
        unsubscribe();
        c.decide(&id, ApprovalStatus::Approved, None);
        assert!(c.calls().is_empty());
    });
}

#[test]
fn handles_non_string_proposal_id_by_warning() {
    world(async {
        let (c, _) = case(None);
        let id = c.request("deployment", "deploy-readiness", Value::Number(12345.0));
        c.decide(&id, ApprovalStatus::Approved, None);
        c.missing_id_warned(&id);
        assert!(c.calls().is_empty());
    });
}

//! `src/daemon/triggers/deploy-approval-bridge.ts`. On the owner list (automatic deployment).

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::ApprovalStatus;
use sb_js::json::Value;
use sb_rt::{Bus, BusListener, Handled, Thrown, detach, start};

use crate::daemon::deployment::deployment_types::DeployError;
use crate::daemon::deployment::logger::{DeployLogger, meta};
use crate::daemon::security::approval_queue::ApprovalQueue;

/// What decides a deployment proposal (`onApprovalDecided`).
pub trait DeployApprovalHandler {
    fn on_approval_decided(
        &self,
        decision: ApprovalStatus,
        proposal_id: String,
        decided_by: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>>;
}

fn thrown(error: DeployError) -> Thrown {
    Thrown(error.message)
}

/// Forwards decisions on deployment approvals to `trigger`; the returned function takes the
/// listener off again.
pub fn register_deploy_approval_bridge(
    event_bus: Rc<Bus<DaemonEvent>>,
    approval_queue: Rc<ApprovalQueue>,
    trigger: Rc<dyn DeployApprovalHandler>,
    logger: Rc<dyn DeployLogger>,
) -> impl Fn() {
    let listener: BusListener<DaemonEvent> = Rc::new(move |event| {
        let DaemonEvent::DaemonApprovalDecided(event) = event else {
            return Handled::Done(Ok(()));
        };
        let approval = match approval_queue.get_by_id(&event.approval_id) {
            Ok(approval) => approval,
            Err(error) => return Handled::Done(Err(Thrown(error.to_string()))),
        };
        let Some(approval) = approval.filter(|approval| {
            approval.tool_name == "deployment"
                && approval.trigger_name.as_deref() == Some("deploy-readiness")
        }) else {
            return Handled::Done(Ok(()));
        };
        if !matches!(
            event.decision,
            ApprovalStatus::Approved | ApprovalStatus::Denied
        ) {
            return Handled::Done(Ok(()));
        }

        let proposal_id = match approval.params.get("proposalId") {
            Some(Value::String(id)) if !id.is_empty() => id.to_string_lossy(),
            _ => {
                let warned = logger.warn(
                    "Deployment approval decision missing proposalId",
                    meta([(
                        "approvalId",
                        Value::String(event.approval_id.as_str().into()),
                    )]),
                );
                return Handled::Done(warned.map_err(thrown));
            }
        };

        let decided = start(trigger.on_approval_decided(
            event.decision,
            proposal_id.clone(),
            event.decided_by.clone(),
        ));
        let approval_id = event.approval_id.clone();
        let logger = Rc::clone(&logger);
        detach("deployment approval decision", async move {
            if let Err(error) = decided.await {
                return logger
                    .error(
                        "Failed to process deployment approval decision",
                        meta([
                            ("approvalId", Value::String(approval_id.as_str().into())),
                            ("proposalId", Value::String(proposal_id.as_str().into())),
                            ("error", Value::String(error.message.as_str().into())),
                        ]),
                    )
                    .map_err(thrown);
            }
            Ok(())
        });
        Handled::Done(Ok(()))
    });

    event_bus.on("daemon:approval_decided", &listener);
    move || event_bus.off("daemon:approval_decided", &listener)
}

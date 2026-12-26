//! `proposeDeployment` of `src/daemon/daemon-cli.ts`, which the CLI and the dashboard share. On
//! the owner list (automatic deployment).

use sb_contracts::daemon::daemon_types::ITrigger;

use crate::daemon::deployment::deployment_types::ReadinessResult;
use crate::daemon::error::DaemonError;
use crate::daemon::heartbeat_loop::{HeartbeatLoop, TriggerFireOutcome};
use crate::daemon::triggers::deploy_trigger::DeployTrigger;

/// What `deploy:check --execute --force` did about a ready project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeployProposalOutcome {
    Proposed,
    NotProposed { reason: String },
}

/// Proposes the deployment `readiness` found ready: the deploy trigger's fire, through every
/// gate of a heartbeat tick.
pub fn propose_deployment(
    heartbeat_loop: &HeartbeatLoop,
    deploy_trigger: Option<&DeployTrigger>,
    readiness: ReadinessResult,
) -> Result<DeployProposalOutcome, DaemonError> {
    let not_proposed = |reason: String| Ok(DeployProposalOutcome::NotProposed { reason });
    let Some(trigger) = deploy_trigger else {
        return not_proposed("the deploy trigger is not running in this Strada".to_owned());
    };
    trigger.set_cached_readiness(Some(readiness));
    let name = trigger.metadata().name;
    let outcome = heartbeat_loop.fire_now(&name, None)?;
    // Refused, the readiness handed over must not stay armed.
    if outcome != TriggerFireOutcome::Approval {
        trigger.set_cached_readiness(None);
    }
    match outcome {
        TriggerFireOutcome::Approval => Ok(DeployProposalOutcome::Proposed),
        TriggerFireOutcome::Refused { reason, .. } => not_proposed(reason),
        TriggerFireOutcome::NotFound => not_proposed(format!(
            "the deploy trigger '{name}' is not registered with the heartbeat"
        )),
        TriggerFireOutcome::Submitted { task_id } => not_proposed(format!(
            "the deploy trigger submitted task {task_id} instead of an approval"
        )),
    }
}

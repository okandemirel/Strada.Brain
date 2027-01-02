//! `daemon-cli.manual-fire.test.ts`: what `deploy:check --execute --force` leaves behind when it
//! said the deployment was not proposed. The real heartbeat loop, deploy trigger and approval
//! queue; the readiness checker and the executor are stood in for.
#![allow(clippy::unwrap_used)]

mod common;
mod deploy_common;
#[path = "heartbeat/support.rs"]
mod support;
mod triggers_b;

use std::cell::Cell;
use std::rc::Rc;

use deploy_common::{config, logs};
use sb_contracts::LocalFuture;
use sb_daemon::daemon::deployment::deployment_executor::Proposal;
use sb_daemon::daemon::deployment::deployment_types::{DeployError, DeployResult, ReadinessResult};
use sb_daemon::daemon::propose_deployment::{DeployProposalOutcome, propose_deployment};
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::triggers::deploy_trigger::{
    DeployTrigger, DeploymentRunner, ReadinessSource,
};
use sb_rt::date_now;
use support::Rig;
use triggers_b::world;

struct Checker;

impl ReadinessSource for Checker {
    fn check_readiness(
        &self,
        _: bool,
    ) -> LocalFuture<'static, Result<ReadinessResult, DeployError>> {
        Box::pin(async { Ok(ready()) })
    }
    fn invalidate_cache(&self) {}
}

#[derive(Default)]
struct Executor(Cell<usize>);

impl DeploymentRunner for Executor {
    fn execute(&self, _: Proposal) -> LocalFuture<'static, Result<DeployResult, DeployError>> {
        unreachable!("nothing is approved")
    }
    fn is_in_progress(&self) -> bool {
        false
    }
    fn log_proposal(&self) -> Result<String, DeployError> {
        self.0.set(self.0.get() + 1);
        Ok("proposal-1".to_owned())
    }
}

fn ready() -> ReadinessResult {
    ReadinessResult {
        ready: true,
        reason: None,
        test_passed: true,
        git_clean: true,
        branch_match: true,
        timestamp: date_now(),
        cached: false,
    }
}

#[test]
fn leaves_nothing_a_later_tick_proposes_once_it_said_the_deployment_was_not_proposed() {
    world(async {
        let rig = Rig::new();
        let queue = rig.queue();
        let executor = Rc::new(Executor::default());
        let trigger = Rc::new(DeployTrigger::new(
            Rc::new(Checker),
            queue.clone(),
            Rc::new(CircuitBreaker::new(5.0, 60_000.0, 60_000.0)),
            executor.clone(),
            config(),
            logs(),
        ));
        rig.registry.register(trigger.clone()).unwrap();
        let heartbeat = rig.heartbeat();
        heartbeat.set_deploy_trigger(trigger.clone());
        heartbeat.start().unwrap();
        heartbeat.stop().unwrap();

        let outcome = propose_deployment(&heartbeat, Some(&trigger), ready()).unwrap();

        let DeployProposalOutcome::NotProposed { reason } = outcome else {
            panic!("proposed while the heartbeat is stopped");
        };
        assert_eq!(
            reason,
            "the daemon heartbeat is stopped (resume it with /daemon start)"
        );

        heartbeat.start().unwrap();
        heartbeat.clone().tick().await.unwrap();

        assert!(queue.get_pending().unwrap().is_empty());
        assert_eq!(executor.0.get(), 0);
        heartbeat.stop().unwrap();
    });
}

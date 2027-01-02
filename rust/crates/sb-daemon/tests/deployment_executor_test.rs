//! `src/daemon/deployment/deployment-executor.test.ts`. The original mocks the database; here
//! it is a real SQLite database in memory, and the script files are there to be found.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod deploy_common;

use std::rc::Rc;

use deploy_common::{FakeHost, Project, Script, config, exits, logs, says, world};
use sb_daemon::daemon::deployment::deployment_executor::{
    DeploymentExecutor, DeploymentExecutorOptions, Proposal,
};
use sb_daemon::daemon::deployment::deployment_types::{CircuitState, DeploymentConfig};
use sb_js::json::Value;
use sb_rt::{sleep, start};

struct Case {
    executor: DeploymentExecutor,
    host: Rc<FakeHost>,
    _project: Project,
}

fn case(config: DeploymentConfig, scripts: Vec<Script>) -> Case {
    let project = Project::new();
    for name in ["deploy.sh", "verify.sh", "rollback.sh"] {
        project.script(name, "exit 0", true);
    }
    let host = FakeHost::with(scripts);
    let db = sb_sqlite::Db::spawn().unwrap();
    let connection = db.open(":memory:").unwrap();
    let executor = DeploymentExecutor::new(
        config,
        &project.root(),
        logs(),
        db,
        connection,
        DeploymentExecutorOptions::default(),
        host.clone(),
        Rc::new(Default::default),
    )
    .unwrap();
    Case {
        executor,
        host,
        _project: project,
    }
}

fn approved(id: &str, by: Option<&str>) -> Proposal {
    Proposal {
        id: id.to_owned(),
        approved_by: by.map(str::to_owned),
        agent_id: None,
    }
}

#[test]
fn executes_deployment_script_and_returns_success_result() {
    world(async {
        let c = case(config(), vec![says("Deployed!", "", 0)]);
        let id = c.executor.log_proposal(None).unwrap();
        let result = c
            .executor
            .execute(approved(&id, Some("admin")))
            .await
            .unwrap();
        assert!(result.success);
        assert_eq!(result.exit_code, Some(0));
        assert!(result.stdout.to_string_lossy().contains("Deployed!"));
        assert!(result.duration_ms >= 0.0);
    });
}

#[test]
fn returns_failure_when_script_exits_non_zero() {
    world(async {
        let c = case(config(), vec![says("", "Error occurred", 1)]);
        let id = c.executor.log_proposal(None).unwrap();
        let result = c.executor.execute(approved(&id, None)).await.unwrap();
        assert!(!result.success);
        assert_eq!(result.exit_code, Some(1));
        assert!(result.stderr.to_string_lossy().contains("Error occurred"));
    });
}

#[test]
fn returns_failure_when_no_script_path_configured() {
    world(async {
        let mut without = config();
        without.script_path = None;
        let c = case(without, vec![]);
        let result = c.executor.execute(approved("test-id", None)).await.unwrap();
        assert!(!result.success);
        assert!(
            result
                .stderr
                .to_string_lossy()
                .contains("No deployment script configured")
        );
    });
}

#[test]
fn prevents_concurrent_deployments() {
    world(async {
        let c = case(config(), vec![Script::Hold]);
        let id = c.executor.log_proposal(None).unwrap();
        let first = start(c.executor.execute(approved(&id, None)));
        let second = c
            .executor
            .execute(approved("second-id", None))
            .await
            .unwrap();
        assert!(!second.success);
        assert!(
            second
                .stderr
                .to_string_lossy()
                .contains("already in progress")
        );
        c.host.close(0, Some(0), None);
        first.await.unwrap();
    });
}

#[test]
fn runs_post_verify_script_on_success_when_configured() {
    world(async {
        let mut with = config();
        with.post_script_path = Some("scripts/verify.sh".to_owned());
        let c = case(with, vec![exits(0), exits(0)]);
        let id = c.executor.log_proposal(None).unwrap();
        let result = c.executor.execute(approved(&id, None)).await.unwrap();
        assert!(result.success);
        assert_eq!(c.host.spawned.borrow().len(), 2);
    });
}

#[test]
fn returns_post_verify_failed_when_post_verify_script_fails() {
    world(async {
        let mut with = config();
        with.post_script_path = Some("scripts/verify.sh".to_owned());
        let c = case(with, vec![exits(0), says("", "Verify failed", 1)]);
        let id = c.executor.log_proposal(None).unwrap();
        let result = c.executor.execute(approved(&id, None)).await.unwrap();
        assert!(!result.success);
    });
}

#[test]
fn rolls_back_when_the_post_verify_script_fails() {
    world(async {
        let mut with = config();
        with.post_script_path = Some("scripts/verify.sh".to_owned());
        with.rollback_script_path = Some("scripts/rollback.sh".to_owned());
        let c = case(
            with,
            vec![
                exits(0),
                says("", "Verify failed", 1),
                says("rolled back", "", 0),
            ],
        );
        let id = c.executor.log_proposal(None).unwrap();
        let result = c.executor.execute(approved(&id, None)).await.unwrap();
        assert!(!result.success);
        assert_eq!(c.host.spawned.borrow().len(), 3);
        assert!(c.host.spawned.borrow()[2].file.contains("rollback.sh"));
        let history = c.executor.get_history(Some(1.0)).unwrap();
        assert_eq!(
            history[0].status,
            Value::String("rollback_completed".into())
        );
    });
}

#[test]
fn handles_spawn_error_gracefully() {
    world(async {
        let c = case(config(), vec![Script::Fail("spawn ENOENT".to_owned())]);
        let id = c.executor.log_proposal(None).unwrap();
        let result = c.executor.execute(approved(&id, None)).await.unwrap();
        assert!(!result.success);
        assert!(result.stderr.to_string_lossy().contains("spawn ENOENT"));
    });
}

#[test]
fn caps_stdout_stderr_at_10kb() {
    world(async {
        let big = "x".repeat(20_000);
        let c = case(config(), vec![says(&big, &big, 0)]);
        let id = c.executor.log_proposal(None).unwrap();
        let result = c.executor.execute(approved(&id, None)).await.unwrap();
        assert!(result.stdout.len() <= 10_240);
        assert!(result.stderr.len() <= 10_240);
    });
}

#[test]
fn sets_deployment_environment_variables() {
    world(async {
        let c = case(config(), vec![exits(0)]);
        let id = c.executor.log_proposal(None).unwrap();
        c.executor
            .execute(approved(&id, Some("admin")))
            .await
            .unwrap();
        let env = c.host.spawned.borrow()[0].env.clone().unwrap();
        let value = |name: &str| {
            env.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(value("DEPLOY_TRIGGER"), Some("auto".to_owned()));
        assert_eq!(value("DEPLOY_PROPOSAL_ID"), Some(id));
        assert_eq!(value("DEPLOY_APPROVED_BY"), Some("admin".to_owned()));
    });
}

#[test]
fn sends_sigterm_to_active_process() {
    world(async {
        let c = case(config(), vec![Script::Hold]);
        let id = c.executor.log_proposal(None).unwrap();
        let running = start(c.executor.execute(approved(&id, None)));
        sleep(2.0).await;
        c.executor.cancel().unwrap();
        assert!(c.host.killed.borrow().contains(&"SIGTERM".to_owned()));
        c.host.close(0, None, Some("SIGTERM"));
        running.await.unwrap();
    });
}

#[test]
fn returns_false_when_no_deployment_running() {
    world(async {
        assert!(!case(config(), vec![]).executor.is_in_progress());
    });
}

#[test]
fn creates_a_proposed_entry_and_returns_uuid() {
    world(async {
        let c = case(config(), vec![]);
        let id = c.executor.log_proposal(Some("agent-1")).unwrap();
        assert_eq!(sb_js::len16(&id), 36);
        assert!(
            id.chars()
                .all(|ch| ch == '-' || ch.is_ascii_digit() || ('a'..='f').contains(&ch))
        );
    });
}

#[test]
fn returns_deployment_log_entries() {
    world(async {
        let c = case(config(), vec![]);
        c.executor.log_proposal(None).unwrap();
        c.executor.log_proposal(None).unwrap();
        assert_eq!(c.executor.get_history(Some(10.0)).unwrap().len(), 2);
    });
}

#[test]
fn returns_aggregate_statistics() {
    world(async {
        let c = case(config(), vec![]);
        let stats = c.executor.get_stats(Some(CircuitState::Closed)).unwrap();
        assert_eq!(stats.total_deployments, 0.0);
        assert_eq!(stats.successful, 0.0);
        assert_eq!(stats.failed, 0.0);
        assert_eq!(stats.circuit_breaker_state, CircuitState::Closed);
    });
}

//! `src/daemon/deployment/deployment-executor.realfs.test.ts`: real scripts, real SQLite. The
//! original skips the cases that need a `#!` script on Windows, which cannot start one. Here
//! they run there through a program laid beside the script (`deploy_common::win_sh`).
#![allow(clippy::unwrap_used)]

mod deploy_common;

use std::rc::Rc;

use deploy_common::{Project, logs, real};
use sb_daemon::daemon::deployment::deployment_executor::{
    DeploymentExecutor, DeploymentExecutorOptions, Proposal,
};
use sb_daemon::daemon::deployment::deployment_types::{
    CircuitState, DeploymentConfig, DeploymentLogEntry,
};
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_js::json::Value;
use sb_proc::host::SystemHost;
use sb_rt::start;
use sb_sqlite::{Db, Handle};

/// The configured path of a script a case runs. On Windows it has no extension, so that a
/// spawn of it finds the program beside it.
fn runnable(name: &str) -> String {
    let name = if cfg!(windows) {
        name.trim_end_matches(".sh")
    } else {
        name
    };
    format!("scripts/{name}")
}

/// A script the system can run.
fn script(project: &Project, name: &str, body: &str) {
    #[cfg(unix)]
    project.script(name, body, true);
    #[cfg(windows)]
    {
        let file = project.script(name.trim_end_matches(".sh"), body, true);
        deploy_common::win_sh::beside(std::path::Path::new(&file));
    }
}

fn config() -> DeploymentConfig {
    let mut config = deploy_common::config();
    config.script_path = Some(runnable("deploy.sh"));
    config
}

fn database() -> (Db, Handle) {
    let db = Db::spawn().unwrap();
    let connection = db.open(":memory:").unwrap();
    (db, connection)
}

fn executor_on(
    root: &str,
    config: DeploymentConfig,
    database: &(Db, Handle),
    options: DeploymentExecutorOptions,
) -> DeploymentExecutor {
    DeploymentExecutor::new(
        config,
        root,
        logs(),
        database.0.clone(),
        database.1.clone(),
        options,
        Rc::new(SystemHost::default()),
        Rc::new(std::env::vars().collect()),
    )
    .unwrap()
}

fn executor_for(project: &Project, config: DeploymentConfig) -> DeploymentExecutor {
    executor_on(
        &project.root(),
        config,
        &database(),
        DeploymentExecutorOptions::default(),
    )
}

fn approved(id: &str, by: Option<&str>) -> Proposal {
    Proposal {
        id: id.to_owned(),
        approved_by: by.map(str::to_owned),
        agent_id: None,
    }
}

fn said(value: &Value) -> String {
    match value {
        Value::String(text) => text.to_string_lossy(),
        _ => String::new(),
    }
}

fn row(executor: &DeploymentExecutor, id: &str) -> DeploymentLogEntry {
    let history = executor.get_history(Some(5.0)).unwrap();
    history.into_iter().find(|r| said(&r.id) == id).unwrap()
}

fn rolled_back_config() -> DeploymentConfig {
    let mut with = config();
    with.rollback_script_path = Some(runnable("rollback.sh"));
    with
}

#[test]
fn counts_as_failed_keeps_why_the_deploy_failed_and_records_who_approved_it() {
    real(async {
        let p = Project::new();
        script(&p, "deploy.sh", "echo 'migration 42 failed' >&2\nexit 3");
        script(&p, "rollback.sh", "echo 'rolled back'");
        let executor = executor_for(&p, rolled_back_config());
        let id = executor.log_proposal(None).unwrap();
        let result = executor
            .execute(approved(&id, Some("alice")))
            .await
            .unwrap();
        assert!(!result.success);
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "rollback_completed");
        assert!(said(&row.error).contains("migration 42 failed"));
        assert!(said(&row.script_output).contains("rolled back"));
        assert_eq!(said(&row.approved_by), "alice");
        assert!(matches!(row.approved_at, Value::Number(_)));
        let stats = executor.get_stats(None).unwrap();
        assert_eq!(
            (stats.total_deployments, stats.successful, stats.failed),
            (1.0, 0.0, 1.0)
        );
    });
}

#[test]
fn keeps_the_deploys_error_and_adds_the_rollbacks_when_the_rollback_fails_too() {
    real(async {
        let p = Project::new();
        script(&p, "deploy.sh", "echo 'deploy broke' >&2\nexit 1");
        script(&p, "rollback.sh", "echo 'rollback broke' >&2\nexit 1");
        let executor = executor_for(&p, rolled_back_config());
        let id = executor.log_proposal(None).unwrap();
        executor.execute(approved(&id, None)).await.unwrap();
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "rollback_failed");
        assert!(said(&row.error).contains("deploy broke"));
        assert!(said(&row.error).contains("rollback broke"));
        assert_eq!(executor.get_stats(None).unwrap().failed, 1.0);
    });
}

#[test]
fn is_the_deploy_breakers_not_a_constant_closed() {
    real(async {
        let p = Project::new();
        let breaker = Rc::new(CircuitBreaker::new(1.0, 60_000.0, 60_000.0));
        let read = Rc::clone(&breaker);
        let executor = executor_on(
            &p.root(),
            config(),
            &database(),
            DeploymentExecutorOptions {
                circuit_state: Some(Box::new(move || read.get_state())),
            },
        );
        let state = || executor.get_stats(None).unwrap().circuit_breaker_state;
        assert_eq!(state(), CircuitState::Closed);
        breaker.record_failure();
        assert_eq!(state(), CircuitState::Open);
    });
}

#[test]
fn with_no_deployment_script_configured_ends_as_failed_with_the_reason_and_the_approver() {
    real(async {
        let p = Project::new();
        let mut without = config();
        without.script_path = None;
        let executor = executor_for(&p, without);
        let id = executor.log_proposal(None).unwrap();
        let result = executor
            .execute(approved(&id, Some("carol")))
            .await
            .unwrap();
        assert!(!result.success);
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "failed");
        assert!(said(&row.error).contains("DEPLOY_SCRIPT_PATH"));
        assert_eq!(said(&row.approved_by), "carol");
        let stats = executor.get_stats(None).unwrap();
        assert_eq!((stats.total_deployments, stats.failed), (1.0, 1.0));
    });
}

#[test]
fn while_another_deploy_runs_ends_as_failed_and_leaves_the_running_deploys_row_alone() {
    real(async {
        let p = Project::new();
        script(&p, "deploy.sh", "exit 0");
        let executor = executor_for(&p, config());
        let running = executor.log_proposal(None).unwrap();
        let second = executor.log_proposal(None).unwrap();
        let first = start(executor.execute(approved(&running, None)));
        let refused = executor
            .execute(approved(&second, Some("dave")))
            .await
            .unwrap();
        let again = executor
            .execute(approved(&running, Some("dave")))
            .await
            .unwrap();
        let _ = first.await;
        assert!(!refused.success);
        assert!(!again.success);
        let other = row(&executor, &second);
        assert_eq!(said(&other.status), "failed");
        assert_eq!(said(&other.approved_by), "dave");
        assert!(said(&other.error).contains("already in progress"));
        let own = row(&executor, &running);
        assert!(!said(&own.error).contains("already in progress"));
        assert_eq!(own.approved_by, Value::Undefined);
    });
}

#[test]
fn ends_as_failed_when_the_next_runtime_builds_its_executor_and_counts_as_one() {
    real(async {
        let p = Project::new();
        let database = database();
        let options = DeploymentExecutorOptions::default;
        let before = executor_on(&p.root(), config(), &database, options());
        let interrupted = before.log_proposal(None).unwrap();
        let untouched = before.log_proposal(None).unwrap();
        let sql = format!(
            "UPDATE deployment_log SET status = 'executing', approved_at = 1, approved_by = 'erin' WHERE id = '{interrupted}'"
        );
        database
            .0
            .with(&database.1, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
        let after = executor_on(&p.root(), config(), &database, options());
        let ended = row(&after, &interrupted);
        assert_eq!(said(&ended.status), "failed");
        assert_eq!(said(&ended.approved_by), "erin");
        assert!(said(&ended.error).contains("stopped while this deployment ran"));
        assert_eq!(said(&row(&after, &untouched).status), "proposed");
        let stats = after.get_stats(None).unwrap();
        assert_eq!((stats.total_deployments, stats.failed), (2.0, 1.0));
    });
}

// Mode bits; Windows has the `on_windows_` cases below in their place.
#[cfg(unix)]
#[test]
fn an_unrunnable_post_verify_script_fails_verification_and_rolls_the_live_release_back() {
    real(async {
        let p = Project::new();
        script(&p, "deploy.sh", "touch deployed");
        p.script("verify.sh", "exit 0", false);
        script(&p, "rollback.sh", "touch rolledback");
        let mut with = rolled_back_config();
        with.post_script_path = Some("scripts/verify.sh".to_owned());
        let executor = executor_for(&p, with);
        let id = executor.log_proposal(None).unwrap();
        let result = executor.execute(approved(&id, None)).await.unwrap();
        assert!(!result.success);
        assert!(p.has("deployed"));
        assert!(p.has("rolledback"));
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "rollback_completed");
        assert!(said(&row.error).contains("verify.sh"));
        assert_eq!(executor.get_stats(None).unwrap().failed, 1.0);
        assert!(!executor.is_in_progress());
    });
}

// Mode bits; Windows has the `on_windows_` cases below in their place.
#[cfg(unix)]
#[test]
fn an_unrunnable_post_verify_script_with_no_rollback_ends_the_row_as_post_verify_failed() {
    real(async {
        let p = Project::new();
        script(&p, "deploy.sh", "exit 0");
        p.script("verify.sh", "exit 0", false);
        let mut with = config();
        with.post_script_path = Some("scripts/verify.sh".to_owned());
        let executor = executor_for(&p, with);
        let id = executor.log_proposal(None).unwrap();
        executor.execute(approved(&id, None)).await.unwrap();
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "post_verify_failed");
        assert!(said(&row.error).contains("not executable"));
    });
}

// Mode bits; Windows has the `on_windows_` cases below in their place.
#[cfg(unix)]
#[test]
fn an_unrunnable_deploy_script_ends_the_approved_row_as_failed_with_the_reason() {
    real(async {
        let p = Project::new();
        p.script("deploy.sh", "exit 0", false);
        let executor = executor_for(&p, config());
        let id = executor.log_proposal(None).unwrap();
        let error = executor
            .execute(approved(&id, Some("bob")))
            .await
            .unwrap_err();
        assert!(error.message.contains("not executable"));
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "failed");
        assert!(said(&row.error).contains("not executable"));
        assert_eq!(said(&row.approved_by), "bob");
        assert_eq!(executor.get_stats(None).unwrap().failed, 1.0);
        assert!(!executor.is_in_progress());
    });
}

/// Without a program beside it a `.sh` file passes validation there and cannot be started.
#[cfg(windows)]
#[test]
fn on_windows_a_deploy_script_that_cannot_start_ends_the_approved_row_as_failed() {
    real(async {
        let p = Project::new();
        p.script("deploy.sh", "exit 0", true);
        let mut with = config();
        with.script_path = Some("scripts/deploy.sh".to_owned());
        let executor = executor_for(&p, with);
        let id = executor.log_proposal(None).unwrap();
        let result = executor.execute(approved(&id, Some("bob"))).await.unwrap();
        assert!(!result.success);
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "failed");
        assert!(said(&row.error).contains("spawn"));
        assert_eq!(said(&row.approved_by), "bob");
        assert_eq!(executor.get_stats(None).unwrap().failed, 1.0);
        assert!(!executor.is_in_progress());
    });
}

#[cfg(windows)]
#[test]
fn on_windows_a_post_verify_script_that_cannot_start_rolls_the_live_release_back() {
    real(async {
        let p = Project::new();
        script(&p, "deploy.sh", "touch deployed");
        p.script("verify.sh", "exit 0", true);
        script(&p, "rollback.sh", "touch rolledback");
        let mut with = rolled_back_config();
        with.post_script_path = Some("scripts/verify.sh".to_owned());
        let executor = executor_for(&p, with);
        let id = executor.log_proposal(None).unwrap();
        let result = executor.execute(approved(&id, None)).await.unwrap();
        assert!(!result.success);
        assert!(p.has("deployed"));
        assert!(p.has("rolledback"));
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "rollback_completed");
        assert!(said(&row.error).contains("spawn"));
        assert_eq!(executor.get_stats(None).unwrap().failed, 1.0);
        assert!(!executor.is_in_progress());
    });
}

#[cfg(windows)]
#[test]
fn on_windows_a_post_verify_script_that_cannot_start_with_no_rollback_ends_as_post_verify_failed() {
    real(async {
        let p = Project::new();
        script(&p, "deploy.sh", "exit 0");
        p.script("verify.sh", "exit 0", true);
        let mut with = config();
        with.post_script_path = Some("scripts/verify.sh".to_owned());
        let executor = executor_for(&p, with);
        let id = executor.log_proposal(None).unwrap();
        executor.execute(approved(&id, None)).await.unwrap();
        let row = row(&executor, &id);
        assert_eq!(said(&row.status), "post_verify_failed");
        assert!(said(&row.error).contains("spawn"));
    });
}

//! What the other readers of `process.env` see of the variables a skill sets, against the
//! original's recorded answers. The environment here is the process's own, so this program holds
//! this test and no other.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::config::subsystem_config_types::{DeploymentConfig, DeploymentUrgency};
use sb_daemon::daemon::deployment::deployment_executor::{
    DeploymentExecutor, DeploymentExecutorOptions, Proposal,
};
use sb_daemon::daemon::deployment::logger::{DeployLogger, Logged};
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::skill_env_injector::SkillEnvInjector;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::runtime_paths;
use sb_proc::agents::tools::shell_env_policy::build_shell_env;
use sb_proc::host::Host;
use sb_replay::{Outcome, TempDir};

const NAMES: [&str; 5] = [
    "W12_SKILL_VALUE",
    "W12_KEPT",
    "BROWSER_HEADLESS",
    "NODE_ENV",
    "OPENAI_API_KEY",
];

fn text(value: Option<String>) -> Value {
    value.map_or(Value::Null, |v| Value::from(v.as_str()))
}

fn object(value: &Value, key: &str) -> Object {
    value
        .as_object()
        .and_then(|o| o.get(key))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn word(value: &Value, key: &str) -> String {
    value
        .as_object()
        .and_then(|o| o.get(key))
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

struct Quiet;

impl DeployLogger for Quiet {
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

/// The skills' host is the one the deploy stage asks, as in `compose/daemon.rs`.
fn seen(host: &Rc<EnvHost>, executor: &DeploymentExecutor) -> impl Future<Output = Value> {
    let source: Vec<(String, Option<String>)> =
        host.env().into_iter().map(|(k, v)| (k, Some(v))).collect();
    let shell = build_shell_env(&source, &[]).env;
    let read = NAMES
        .iter()
        .map(|n| text(runtime_paths::env_var(n)))
        .collect();
    let shell = ["W12_SKILL_VALUE", "W12_KEPT"]
        .iter()
        .map(|n| text(shell.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone())))
        .collect();
    // `browser_automation/session.rs`.
    let headless = runtime_paths::env_var_os("BROWSER_HEADLESS").is_none_or(|v| v != "false");
    let deployed = executor.execute(Proposal {
        id: "p".to_owned(),
        approved_by: None,
        agent_id: None,
    });
    async move {
        let result = deployed.await.unwrap();
        assert!(result.success, "{}", result.stderr.to_string_lossy());
        Value::Object(
            [
                (JsString::from("read"), Value::Array(read)),
                (JsString::from("shell"), Value::Array(shell)),
                (JsString::from("headless"), Value::Bool(headless)),
                (JsString::from("deploy"), Value::String(result.stdout)),
            ]
            .into_iter()
            .collect(),
        )
    }
}

#[test]
fn skill_variables_reach_the_other_readers_and_go_again() {
    let dir = TempDir::new().unwrap();
    let project = std::fs::canonicalize(dir.join("")).unwrap();
    let script = project.join("deploy.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf \"%s|%s\" \"$PATH\" \"$NODE_ENV\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let cases = sb_replay::load(&std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W12-APP1/env.json"
    )))
    .unwrap();
    sb_rt::run(async move {
        let db = sb_sqlite::Db::spawn().unwrap();
        let connection = db.open(":memory:").unwrap();
        for name in NAMES {
            runtime_paths::remove_env_var(name);
        }
        let skills = ProcessEnv::process();
        let host = EnvHost::system(skills.clone());
        let machine = host.clone();
        let executor = DeploymentExecutor::new(
            DeploymentConfig {
                enabled: true,
                script_path: Some("deploy.sh".to_owned()),
                test_command: String::new(),
                target_branch: "main".to_owned(),
                require_clean_git: false,
                test_timeout_ms: 60_000.0,
                execution_timeout_ms: 60_000.0,
                cooldown_minutes: 0.0,
                notification_urgency: DeploymentUrgency::High,
                post_script_path: None,
                rollback_script_path: None,
            },
            &project.to_string_lossy(),
            Rc::new(Quiet),
            db,
            connection,
            DeploymentExecutorOptions::default(),
            host.clone(),
            Rc::new(move || machine.env().into_iter().collect()),
        )
        .unwrap();
        let mut injector = SkillEnvInjector::new(skills);
        for case in &cases {
            let step = word(&case.input, "step");
            let owner = word(&case.input, "owner");
            match step.as_str() {
                "start" => {
                    for (name, value) in object(&case.input, "start").iter() {
                        runtime_paths::set_env_var(
                            &name.to_string_lossy(),
                            &value.as_str().unwrap().to_string_lossy(),
                        );
                    }
                }
                "inject" => injector
                    .inject(&owner, &object(&case.input, "env"))
                    .unwrap(),
                _ => injector.restore(&owner),
            }
            let got = seen(&host, &executor).await;
            assert_eq!(Outcome::Ok(got), case.expect, "{}", case.name);
        }
    })
    .unwrap();
}

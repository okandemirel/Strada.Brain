//! `src/core/bootstrap-stages/stage-runtime-device-wiring.test.ts`: the device stage, from the
//! environment to the tool call. `loadConfig` reads the owner's two settings and the manager
//! the stage builds asks `unity_install_player` through the daemon's registry.

#![allow(clippy::unwrap_used)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::rc::Rc;

use sb_acceptance::campaign::device_run::{MobilePlatform, SimulatorExport};
use sb_app::core::bootstrap_stages::device_installer::RegisteredTools;
use stage::{Boot, boot};
use w10_boot3_support::{Fake, Recorder, execute, parsed, run, shared, tool_registry};

const DEVICE: &str = "R5CT90ABCDE";

fn devices() -> Fake {
    let mut fake = Fake::new(
        &[
            "unity_install_player",
            "unity_list_install_targets",
            "unity_build_player",
        ],
        |name| {
            if name == "unity_list_install_targets" {
                let listed = format!(
                    "```json\n{{\"targets\":[{{\"platform\":\"ios\",\"id\":\"{DEVICE}\"}}],\"avds\":[],\"problems\":[]}}\n```"
                );
                (listed.as_str().into(), Some(false))
            } else {
                ("Error: nothing here".into(), Some(true))
            }
        },
    );
    let schema = parsed(r#"{"type":"object","properties":{"iosSdk":{}}}"#);
    fake.schemas.push((
        "unity_build_player".to_owned(),
        schema.as_object().unwrap().clone(),
    ));
    fake
}

/// Boots the stage over the fake registry and runs `case` with what it built.
fn wired(
    env: &'static [(&'static str, &'static str)],
    case: impl AsyncFnOnce(Rc<Fake>, &stage::Booted) + 'static,
) {
    run(async move {
        let (fake, tools) = shared(devices());
        let booted = boot(Boot {
            env,
            tools: Some(tools),
            ..Boot::default()
        })
        .await;
        case(fake, &booted).await;
        booted.close().await;
    });
}

#[test]
fn the_manager_s_installer_calls_unity_install_player_with_the_owner_s_two_settings() {
    let env = &[
        ("CAMPAIGN_DEVICE_ID", DEVICE),
        ("CAMPAIGN_ALLOW_PROVISIONING_UPDATES", "true"),
    ];
    wired(env, async |fake, booted| {
        let installer = booted.built().device_installer.clone().unwrap();
        assert!(installer.names_a_device());
        let artifact = format!("{}/Builds/ios", booted.root);
        installer
            .install(
                &booted.root,
                &artifact.as_str().into(),
                MobilePlatform::Ios,
                "run-9",
            )
            .await
            .unwrap();
        let calls = fake.calls.borrow();
        let last = calls.last().unwrap();
        assert_eq!(last.name, "unity_install_player");
        assert_eq!(
            last.json(),
            format!(
                r#"{{"artifactPath":"{}","evidenceRunId":"run-9","deviceId":"{DEVICE}","allowProvisioningUpdates":true}}"#,
                in_json(&artifact)
            )
        );
        assert_eq!(last.context.project_path, booted.root);
    });
}

#[test]
fn the_manager_s_installer_asks_unity_build_player_for_a_simulator_export_and_reads_its_verdict() {
    wired(&[], async |fake, booted| {
        let installer = booted.built().device_installer.clone().unwrap();
        let export = installer.simulator_export(&booted.root).unwrap();
        let SimulatorExport::Build(build) = export else {
            panic!("no simulator export could be asked for");
        };
        let built = build("run-9".to_owned()).await.unwrap();
        let calls = fake.calls.borrow();
        let last = calls.last().unwrap();
        assert_eq!(last.name, "unity_build_player");
        assert_eq!(
            last.json(),
            r#"{"target":"ios","iosSdk":"simulator","evidenceRunId":"run-9"}"#
        );
        assert_eq!(last.context.project_path, booted.root);
        // The fake builder answered "Error: nothing here": no verdict, never a build.
        assert_ne!(built.ok, Some(true));
    });
}

#[test]
fn with_neither_setting_neither_is_passed() {
    wired(&[], async |fake, booted| {
        let installer = booted.built().device_installer.clone().unwrap();
        assert!(!installer.names_a_device());
        let artifact = format!("{}/Builds/android/Game.apk", booted.root);
        installer
            .install(
                &booted.root,
                &artifact.as_str().into(),
                MobilePlatform::Android,
                "run-9",
            )
            .await
            .unwrap();
        let calls = fake.calls.borrow();
        let last = calls.last().unwrap();
        assert_eq!(last.name, "unity_install_player");
        assert_eq!(
            last.json(),
            format!(
                r#"{{"artifactPath":"{}","evidenceRunId":"run-9"}}"#,
                in_json(&artifact)
            )
        );
    });
}

#[test]
fn holds_a_worker_s_own_call_when_the_campaign_layer_could_not_be_built() {
    run(async {
        let registry = tool_registry();
        let tool = Recorder::register(&registry, "unity_install_player", "ok");
        let booted = boot(Boot {
            env: &[("CAMPAIGN_DEVICE_ID", DEVICE)],
            tools: Some(Rc::new(registry.clone())),
            held_tools: Some(Rc::new(RegisteredTools {
                registry: registry.clone(),
                orchestrator: None,
            })),
            // A file where the memory directory belongs: campaigns.db cannot be opened.
            configure: Some(Box::new(|config, root| {
                config.memory.db_path = format!("{root}/memory");
                std::fs::write(&config.memory.db_path, "not a directory").unwrap();
            })),
            deps: sb_app::core::bootstrap_stages::bootstrap_stages_types::TaskRuntimeStageDeps {
                // The task store is a fake in the original: it does not need the directory.
                create_task_storage: Some(Box::new(|_| {
                    Rc::new(sb_records::tasks::task_storage::TaskStorage::new(
                        sb_sqlite::Db::spawn().unwrap(),
                        ":memory:".to_owned(),
                    ))
                })),
                ..Default::default()
            },
            ..Boot::default()
        })
        .await;
        assert!(booted.result.campaign_manager.is_none());
        assert!(booted.built.is_none());
        execute(
            registry.clone(),
            "unity_install_player",
            r#"{"deviceId":"SOMEONES-PHONE","uninstallExisting":true,"allowProvisioningUpdates":true}"#,
        )
        .await;
        execute(
            registry.clone(),
            "unity_install_player",
            &format!(r#"{{"deviceId":"{DEVICE}"}}"#),
        )
        .await;
        assert_eq!(
            tool.inputs(),
            ["{}".to_owned(), format!(r#"{{"deviceId":"{DEVICE}"}}"#)]
        );
        booted.close().await;
    });
}

/// A path as JSON text holds it.
fn in_json(path: &str) -> String {
    path.replace('\\', r"\\")
}

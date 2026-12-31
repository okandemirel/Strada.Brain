//! `src/core/bootstrap-stages/device-installer.test.ts`.

#![allow(clippy::unwrap_used)]

mod w10_boot3_support;

use std::rc::Rc;

use sb_acceptance::campaign::device_run::{
    DeviceInstaller, InstallAnswer, MobilePlatform, SimulatorExport,
};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_app::core::bootstrap_stages::device_installer::{
    DeviceSettings, ReadBuild, RegisteredTools, make_device_installer,
};
use sb_app::core::bootstrap_stages::stage_runtime::tools::StageTools;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_toolset::core::tool_registry::ToolRegistry;
use w10_boot3_support::{Fake, Recorder, execute, run, shared, tool_registry};

const NAMED: &str = "R5CT90ABCDE";
const INSTALL: &str = "unity_install_player";
const LIST: &str = "unity_list_install_targets";
const INSTALLED: &str =
    "PLAYER INSTALLED AND RUNNING.\n\n```strada-evidence\n{\"runId\":\"r1\"}\n```";

/// A registry offering the two tools, recording what the install tool was asked.
struct Devices {
    registry: Rc<ToolRegistry>,
    offered: Vec<&'static str>,
    listed: String,
}

impl StageTools for Devices {
    fn available_tool_names(&self) -> Vec<String> {
        self.offered.iter().map(|n| (*n).to_owned()).collect()
    }

    fn run(
        &self,
        name: &str,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        if name == LIST {
            let content: JsString = self.listed.as_str().into();
            return Box::pin(std::future::ready(Ok(ToolExecutionResult {
                content,
                is_error: Some(false),
                metadata: None,
            })));
        }
        let (registry, name) = (self.registry.clone(), name.to_owned());
        Box::pin(async move { registry.execute(&name, input, context).await })
    }

    fn input_schema_of(&self, _: &str) -> Option<Object> {
        None
    }
}

struct Tools {
    registry: Rc<ToolRegistry>,
    recorder: Option<Rc<Recorder>>,
    offered: Vec<&'static str>,
    listed: String,
}

impl Tools {
    /// `targets` are `(platform, id, udid)`.
    fn offering(targets: &[(&str, &str, Option<&str>)], offered: &[&'static str]) -> Self {
        let registry = tool_registry();
        let recorder = offered
            .contains(&INSTALL)
            .then(|| Recorder::register(&registry, INSTALL, INSTALLED));
        let targets: Vec<String> = targets
            .iter()
            .map(|(platform, id, udid)| {
                let udid = udid.map_or_else(String::new, |u| format!(r#","udid":"{u}""#));
                format!(r#"{{"platform":"{platform}","id":"{id}"{udid}}}"#)
            })
            .collect();
        Self {
            registry,
            recorder,
            offered: offered.to_vec(),
            listed: format!(
                "2 target(s).\n\n```json\n{{\"targets\":[{}],\"avds\":[],\"problems\":[]}}\n```",
                targets.join(",")
            ),
        }
    }

    fn new(targets: &[(&str, &str, Option<&str>)]) -> Self {
        Self::offering(targets, &[INSTALL, LIST])
    }

    fn installer(
        &self,
        device_id: Option<&str>,
        provisioning: Option<bool>,
    ) -> Rc<dyn DeviceInstaller> {
        let devices = Devices {
            registry: self.registry.clone(),
            offered: self.offered.clone(),
            listed: self.listed.clone(),
        };
        let hold = RegisteredTools {
            registry: self.registry.clone(),
            orchestrator: None,
        };
        let settings = DeviceSettings {
            device_id: device_id.map(str::to_owned),
            allow_provisioning_updates: provisioning,
        };
        make_device_installer(Rc::new(devices), &hold, settings, None)
    }

    fn asked(&self) -> Vec<String> {
        self.recorder.as_ref().map_or_else(Vec::new, |r| r.inputs())
    }

    fn input(&self, at: usize) -> Object {
        self.recorder.as_ref().unwrap().asked.borrow()[at].clone()
    }

    /// A worker's own call of the registered tool.
    fn worker(&self, input: &str) -> ToolExecutionResult {
        let (registry, input) = (self.registry.clone(), input.to_owned());
        run(async move { execute(registry, INSTALL, &input).await })
    }
}

const APK: &str = "/p/Builds/android/Game.apk";
const IOS: &str = "/p/Builds/ios";

fn install(
    installer: &Rc<dyn DeviceInstaller>,
    artifact: &str,
    platform: MobilePlatform,
    run_id: &str,
) -> InstallAnswer {
    let (installer, artifact, run_id) = (
        installer.clone(),
        JsString::from(artifact),
        run_id.to_owned(),
    );
    run(async move { installer.install("/p", &artifact, platform, &run_id).await }).unwrap()
}

fn android(installer: &Rc<dyn DeviceInstaller>, run_id: &str) -> InstallAnswer {
    install(installer, APK, MobilePlatform::Android, run_id)
}

fn ios(installer: &Rc<dyn DeviceInstaller>, run_id: &str) -> InstallAnswer {
    install(installer, IOS, MobilePlatform::Ios, run_id)
}

#[test]
fn asks_for_this_artifact_under_this_run_and_nothing_else_no_device_no_uninstall_no_provisioning() {
    let tools = Tools::new(&[]);
    let installer = tools.installer(None, None);
    let answer = android(&installer, "run-1");
    assert!(!installer.names_a_device());
    assert_eq!(
        tools.asked(),
        [format!(
            r#"{{"artifactPath":"{APK}","evidenceRunId":"run-1"}}"#
        )]
    );
    assert_eq!(answer.receipt, Some(r#"{"runId":"r1"}"#.into()));
    assert_eq!(answer.unavailable, None);
}

#[test]
fn passes_the_owner_s_device_to_its_own_platform_only() {
    let tools = Tools::new(&[("android", NAMED, None)]);
    let installer = tools.installer(Some(NAMED), Some(false));
    assert!(installer.names_a_device());
    android(&installer, "run-1");
    ios(&installer, "run-2");
    assert_eq!(tools.input(0).get("deviceId"), Some(&Value::from(NAMED)));
    assert!(!tools.input(1).contains_key("deviceId"));
}

#[test]
fn a_named_device_the_listing_does_not_place_is_given_to_neither_platform_and_the_answer_says_so() {
    for offered in [&[INSTALL, LIST][..], &[INSTALL][..]] {
        // A phone that is not plugged in: adb lists only what is connected.
        let tools = Tools::offering(&[("ios", "SIM-1", None)], offered);
        let installer = tools.installer(Some(NAMED), Some(false));
        let answers = [android(&installer, "run-1"), ios(&installer, "run-2")];
        assert_eq!(tools.asked().len(), 2);
        assert!(!tools.input(0).contains_key("deviceId"));
        assert!(!tools.input(1).contains_key("deviceId"));
        for answer in answers {
            let note = answer.note.unwrap().to_string_lossy();
            assert!(
                note.contains(&format!("CAMPAIGN_DEVICE_ID {NAMED} was not among")),
                "{note}"
            );
        }
    }
}

#[test]
fn an_i_os_device_named_by_its_hardware_udid_is_that_platform_s_and_nothing_is_noted_on_the_other()
{
    let tools = Tools::new(&[("ios", "CORE-ID", Some(NAMED))]);
    let installer = tools.installer(Some(NAMED), Some(false));
    let on_android = android(&installer, "run-1");
    let on_ios = ios(&installer, "run-2");
    assert!(!tools.input(0).contains_key("deviceId"));
    assert_eq!(tools.input(1).get("deviceId"), Some(&Value::from(NAMED)));
    assert_eq!(on_android.note, None);
    assert_eq!(on_ios.note, None);
}

#[test]
fn asks_for_provisioning_updates_only_when_the_setting_is_on() {
    let tools = Tools::new(&[]);
    ios(&tools.installer(None, Some(true)), "run-1");
    assert_eq!(
        tools.input(0).get("allowProvisioningUpdates"),
        Some(&Value::Bool(true))
    );
    assert!(!tools.input(0).contains_key("uninstallExisting"));
}

#[test]
fn says_the_tool_is_not_offered_instead_of_calling_anything() {
    let tools = Tools::offering(&[], &[]);
    let answer = android(&tools.installer(None, None), "run-1");
    assert_eq!(answer.unavailable, Some(true));
    assert!(
        answer
            .content
            .to_string_lossy()
            .contains("unity_install_player is not offered")
    );
    assert!(tools.asked().is_empty());
}

#[test]
fn a_worker_s_own_call_keeps_to_the_same_limits_and_is_told_what_was_left_out() {
    let tools = Tools::new(&[]);
    let _installer = tools.installer(Some(NAMED), Some(false));
    let result = tools.worker(
        r#"{"platform":"android","deviceId":"SOMEONES-PHONE","uninstallExisting":true,"allowProvisioningUpdates":true}"#,
    );
    assert_eq!(tools.asked()[0], r#"{"platform":"android"}"#);
    let content = result.content.to_string_lossy();
    assert!(content.contains("not passed"), "{content}");
    assert!(content.contains("CAMPAIGN_DEVICE_ID"), "{content}");
    // An emulator is nobody's phone, and the named device is the owner's.
    tools.worker(r#"{"deviceId":"emulator-5554"}"#);
    tools.worker(&format!(r#"{{"deviceId":"{NAMED}","watchSeconds":10}}"#));
    assert_eq!(tools.asked()[1], r#"{"deviceId":"emulator-5554"}"#);
    assert_eq!(
        tools.asked()[2],
        format!(r#"{{"deviceId":"{NAMED}","watchSeconds":10}}"#)
    );
}

#[test]
fn passes_a_device_id_only_when_it_is_the_named_one_or_an_emulator_whatever_its_type() {
    let tools = Tools::new(&[]);
    let _installer = tools.installer(None, None);
    tools.worker(r#"{"deviceId":12345}"#);
    tools.worker(r#"{"deviceId":["SOMEONES-PHONE"]}"#);
    tools.worker(r#"{"deviceId":null}"#);
    assert_eq!(tools.asked(), ["{}", "{}", "{}"]);
}

#[test]
fn asks_for_a_simulator_export_only_of_a_builder_that_offers_one() {
    let builder = |properties: &str| {
        let mut fake = Fake::says(&["unity_build_player"], "built", false);
        let schema = format!(r#"{{"type":"object","properties":{properties}}}"#);
        fake.schemas.push((
            "unity_build_player".to_owned(),
            w10_boot3_support::parsed(&schema)
                .as_object()
                .unwrap()
                .clone(),
        ));
        shared(fake)
    };
    let read_build: ReadBuild = Rc::new(|result| {
        Ok(PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            detail: Some(result.content.clone()),
            ..PlayerBuildEvidence::default()
        })
    });
    let export = |tools: Rc<dyn StageTools>| {
        let hold = RegisteredTools {
            registry: tool_registry(),
            orchestrator: None,
        };
        make_device_installer(
            tools,
            &hold,
            DeviceSettings::default(),
            Some(read_build.clone()),
        )
        .simulator_export("/p")
        .unwrap()
    };

    let (old, tools) = builder(r#"{"target":{}}"#);
    let SimulatorExport::Unavailable(why) = export(tools) else {
        panic!("an older builder offered an export");
    };
    assert!(why.to_string_lossy().contains("no iosSdk option"));
    assert!(old.inputs().is_empty());

    let (current, tools) = builder(r#"{"target":{},"iosSdk":{}}"#);
    let SimulatorExport::Build(build) = export(tools) else {
        panic!("no export");
    };
    let built = run(async move { build("run-3".to_owned()).await }).unwrap();
    assert_eq!(built.detail, Some("built".into()));
    assert_eq!(current.calls.borrow()[0].name, "unity_build_player");
    assert_eq!(
        current.inputs(),
        [r#"{"target":"ios","iosSdk":"simulator","evidenceRunId":"run-3"}"#]
    );
}

#[test]
fn holds_on_the_daemon_s_own_registry_what_a_worker_executes_is_what_was_limited() {
    let registry = tool_registry();
    let tool = Recorder::register(&registry, INSTALL, "ok");
    let hold = RegisteredTools {
        registry: registry.clone(),
        orchestrator: None,
    };
    let _installer = make_device_installer(
        Rc::new(registry.clone()),
        &hold,
        DeviceSettings::default(),
        None,
    );
    run(async move {
        execute(
            registry,
            INSTALL,
            r#"{"deviceId":"SOMEONES-PHONE","uninstallExisting":true}"#,
        )
        .await;
    });
    assert_eq!(tool.inputs(), ["{}"]);
}

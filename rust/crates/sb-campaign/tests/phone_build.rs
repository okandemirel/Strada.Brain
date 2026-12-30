//! `src/campaign/phone-build.test.ts`.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_acceptance::campaign::device_run::{
    DeviceInstaller, DeviceRunEvidence, DeviceStage, InstallAnswer, MobilePlatform, Ticketed,
    device_artifacts_of, device_defect_clause, device_report_lines, run_device_stage,
};
use sb_acceptance::campaign::gdd_platform::{BuildTarget, refused_targets};
use sb_acceptance::campaign::types::{
    BuildArtifact, PhoneBuildOutcome, PhoneBuildRecord, PhonePlatform, PlayerBuildEvidence,
};
use sb_campaign::campaign::phone_build::{PhoneBuildContext, phone_candidates, with_phone_build};
use sb_contracts::AppError;
use sb_js::JsString;
use sb_rt::{Task, start};

const ANDROID: MobilePlatform = MobilePlatform::Android;
const IOS: MobilePlatform = MobilePlatform::Ios;

const PHONE: &str = "A tide-pool sorting game for tablets.";

fn candidates(gdd: &str, host: &str) -> Vec<MobilePlatform> {
    phone_candidates(Some(&JsString::from(gdd)), host).unwrap()
}

#[test]
fn is_ios_on_macos_and_android_elsewhere_the_other_one_second() {
    assert_eq!(candidates(PHONE, "darwin"), [IOS, ANDROID]);
    assert_eq!(candidates(PHONE, "win32"), [ANDROID, IOS]);
    assert_eq!(candidates(PHONE, "linux"), [ANDROID, IOS]);
}

#[test]
fn is_never_one_the_document_refuses() {
    let no_ios = format!("{PHONE} No iOS version.");
    assert_eq!(
        refused_targets(Some(no_ios.as_str())).unwrap(),
        [BuildTarget::Ios]
    );
    assert_eq!(candidates(&no_ios, "darwin"), [ANDROID]);
    assert_eq!(
        candidates(&format!("{PHONE} Not on Android."), "linux"),
        [IOS]
    );
}

struct Installer(&'static str);

impl DeviceInstaller for Installer {
    fn names_a_device(&self) -> bool {
        false
    }

    fn install(
        &self,
        _: &str,
        _: &JsString,
        _: MobilePlatform,
        _: &str,
    ) -> Task<Result<InstallAnswer, AppError>> {
        let content = JsString::from(self.0);
        start(async move {
            Ok(InstallAnswer {
                content,
                ..InstallAnswer::default()
            })
        })
    }
}

fn context(installer: Option<Rc<dyn DeviceInstaller>>) -> PhoneBuildContext {
    PhoneBuildContext {
        gdd_text: Some(PHONE.into()),
        project_root: "/p".to_owned(),
        installer,
        build: Rc::new(|_, _| panic!("not to be built")),
        ticketed: Rc::new(|_, _| panic!("not to be asked")),
        host: "linux",
    }
}

#[test]
fn is_not_built_when_nothing_could_try_it_or_when_the_projects_build_did_not_prove() {
    sb_rt::run(async {
        let proven = PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            target: Some("StandaloneOSX".into()),
            artifact_path: Some("/p/Game.app".into()),
            ..PlayerBuildEvidence::default()
        };
        let out = with_phone_build(proven.clone(), None, context(None)).await;
        assert_eq!(out.unwrap(), proven);
        let broken = PlayerBuildEvidence {
            ran: true,
            ok: Some(false),
            reasons: Some(vec!["CS0103".into()]),
            ..PlayerBuildEvidence::default()
        };
        let installer: Rc<dyn DeviceInstaller> = Rc::new(Installer(""));
        let out = with_phone_build(broken.clone(), None, context(Some(installer))).await;
        assert_eq!(out.unwrap(), broken);
    })
    .unwrap();
}

/// A run of the chosen phone build whose installer answers `verdict`.
async fn run(
    platform: PhonePlatform,
    ios_sdk: Option<&str>,
    verdict: &str,
) -> Vec<DeviceRunEvidence> {
    let artifact_path = if platform == IOS {
        "/p/Builds/ios-simulator"
    } else {
        "/p/Builds/android/Game.apk"
    };
    let build = PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some("StandaloneOSX".into()),
        artifact_path: Some("/p/Game.app".into()),
        artifacts: Some(vec![BuildArtifact {
            target: Some(platform.as_str().into()),
            artifact_path: artifact_path.into(),
            ios_sdk: ios_sdk.map(JsString::from),
        }]),
        phone_build: Some(PhoneBuildRecord {
            platform,
            outcome: PhoneBuildOutcome::Built,
            missing: None,
            why: None,
            simulator_sdk: None,
        }),
        ..PlayerBuildEvidence::default()
    };
    let gdd = JsString::from(PHONE);
    let content = Box::leak(format!("```json\n{verdict}\n```").into_boxed_str());
    let ticketed: Ticketed = Rc::new(|_, dispatch, _| {
        start(async move { Ok(dispatch("run-1".to_owned()).await?.value) })
    });
    run_device_stage(DeviceStage {
        project_root: "/p".to_owned(),
        installer: Rc::new(Installer(content)),
        artifacts: device_artifacts_of(Some(&gdd), Some(&build)).unwrap(),
        ticketed,
    })
    .await
    .unwrap()
}

const CRASHED: &str = r#"{"installed":true,"launched":true,"stillRunning":false}"#;
const ABSENT: &str = r#"{"installed":false,"launched":false,"reasons":["nothing is booted."]}"#;

#[test]
fn names_the_platform_to_rebuild_when_it_crashes() {
    sb_rt::run(async {
        let android = device_defect_clause(Some(&run(ANDROID, None, CRASHED).await));
        assert!(
            android
                .to_string_lossy()
                .contains("unity_build_player (target \"android\")")
        );
        let ios = device_defect_clause(Some(&run(IOS, Some("simulator"), CRASHED).await));
        assert!(
            ios.to_string_lossy()
                .contains("unity_build_player (target \"ios\", iosSdk \"simulator\")")
        );
    })
    .unwrap();
}

#[test]
fn says_how_to_try_a_simulator_export_as_one() {
    sb_rt::run(async {
        let runs = run(IOS, Some("simulator"), ABSENT).await;
        let gdd = JsString::from(PHONE);
        let lines = device_report_lines(Some(&gdd), Some(&runs)).unwrap();
        let line = lines.first().unwrap().to_string_lossy();
        assert!(line.contains("choose a simulator and press Run"));
        assert!(!line.contains("Device-SDK export"));
    })
    .unwrap();
}

//! `src/campaign/device-run.test.ts`: reading what unity_install_player answered, and choosing
//! what to hand it.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sb_acceptance::campaign::device_run::*;
use sb_acceptance::campaign::producer_evidence::{
    EvidenceDecision, EvidenceKind, EvidenceMedium, EvidenceRefusal, ProducerEvidence,
};
use sb_acceptance::campaign::types::{BuildArtifact, PhonePlatform, PlayerBuildEvidence};
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Task, start};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "sb-device-run-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(sb_log::node_fs::canonicalize(&path).unwrap())
    }

    fn text(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn js(text: &str) -> JsString {
    text.into()
}

fn under(root: &Path, rest: &str) -> JsString {
    root.join(rest).to_string_lossy().into_owned().into()
}

/// The folder unity_build_player leaves for iOS.
fn xcode_export(root: &Path) -> JsString {
    let out = root.join("Builds/ios");
    std::fs::create_dir_all(out.join("Unity-iPhone.xcodeproj")).unwrap();
    std::fs::write(
        out.join("Unity-iPhone.xcodeproj/project.pbxproj"),
        "SDKROOT = iphoneos;\n",
    )
    .unwrap();
    std::fs::create_dir_all(out.join("Data")).unwrap();
    std::fs::write(out.join("Data/globalgamemanagers"), vec![1_u8; 8 * 1024]).unwrap();
    out.to_string_lossy().into_owned().into()
}

struct Fixed(bool);

impl DeviceInstaller for Fixed {
    fn names_a_device(&self) -> bool {
        self.0
    }
    fn install(
        &self,
        _: &str,
        _: &JsString,
        _: MobilePlatform,
        _: &str,
    ) -> Task<Result<InstallAnswer, AppError>> {
        start(async { Ok(InstallAnswer::default()) })
    }
}

fn json(text: &str) -> Value {
    sb_js::json::parse(text).unwrap()
}

fn object(text: &str) -> Object {
    json(text).as_object().unwrap().clone()
}

fn admitted_saying(payload: &str) -> EvidenceDecision {
    EvidenceDecision::Admitted {
        record_sha256: "a".repeat(64),
        record: Box::new(ProducerEvidence {
            run_id: js("run"),
            kind: EvidenceKind::PlayerInstall,
            medium: EvidenceMedium::Simulator,
            revision: None,
            target: None,
            artifact_sha256: None,
            execution: sb_acceptance::campaign::producer_evidence::ExecutionObservation {
                completed: true,
                exit_code: Some(0.0),
                timed_out: false,
            },
            sessions: None,
            session_count: None,
            payload: Some(object(payload)),
        }),
    }
}

fn admitted() -> EvidenceDecision {
    admitted_saying(r#"{"ok":true,"installed":true,"launched":true,"stillRunning":true}"#)
}

fn refused(refusal: EvidenceRefusal) -> EvidenceDecision {
    EvidenceDecision::Refused {
        refusal,
        detail: js("invented"),
    }
}

/// The producer's answer: the defaults of the original's helper with `over` on top.
fn verdict(over: &str) -> String {
    let mut all = object(
        r#"{"ok":true,"installed":true,"launched":true,"stillRunning":true,"crashLines":[],
        "exceptionLines":[],"reasons":[],"watchSeconds":30,"screenshotPath":null,
        "target":{"kind":"simulator","name":"iPhone 16","id":"ABCD"}}"#,
    );
    for (key, value) in object(over).iter() {
        all.insert(key.clone(), value.clone());
    }
    let text = sb_js::json::stringify(&Value::Object(all)).unwrap();
    format!("PLAYER\n\n```json\n{text}\n```")
}

fn answer(content: &str, receipt: bool, note: Option<&str>) -> InstallAnswer {
    InstallAnswer {
        content: content.into(),
        receipt: receipt.then(|| js("r")),
        unavailable: None,
        note: note.map(js),
    }
}

fn read(content: &str, decision: Option<EvidenceDecision>, root: &Dir) -> DeviceRunEvidence {
    read_install(
        &root.text(),
        PhonePlatform::Ios,
        &under(&root.0, "Builds/ios"),
        &answer(content, true, None),
        decision.as_ref(),
    )
    .unwrap()
}

fn build(target: &str, path: &str) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some(target.into()),
        artifact_path: Some(path.into()),
        ..PlayerBuildEvidence::default()
    }
}

fn artifacts(gdd: &str, build: &PlayerBuildEvidence) -> Vec<MobileArtifact> {
    device_artifacts_of(Some(&js(gdd)), Some(build)).unwrap()
}

fn lines(gdd: &str, runs: Option<&[DeviceRunEvidence]>) -> Vec<String> {
    device_report_lines(Some(&js(gdd)), runs)
        .unwrap()
        .iter()
        .map(JsString::to_string_lossy)
        .collect()
}

fn mobile(platform: MobilePlatform, path: JsString) -> MobileArtifact {
    MobileArtifact {
        platform,
        artifact_path: path,
        simulator_sdk: false,
        chosen_platform: false,
    }
}

// ── what goes on a device ──

#[test]
fn an_ios_export_is_a_proven_player_and_the_ios_artifact_of_a_handheld_design() {
    let dir = Dir::new();
    let out = xcode_export(&dir.0);
    let made = build("iOS", &out.to_string_lossy());
    assert_eq!(
        artifacts("Ships on iOS.", &made),
        [mobile(PhonePlatform::Ios, out)]
    );
}

#[test]
fn nothing_for_a_desktop_design_a_failed_build_or_a_desktop_artifact() {
    let apk = build("Android", "/b/Game.apk");
    assert!(artifacts("Ships on Windows.", &apk).is_empty());
    let failed = PlayerBuildEvidence {
        ok: Some(false),
        ..apk
    };
    assert!(artifacts("Ships on Android.", &failed).is_empty());
    assert!(artifacts("Ships on Android.", &build("StandaloneOSX", "/b/Game.app")).is_empty());
    let both = PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        artifacts: Some(vec![
            BuildArtifact {
                target: Some(js("Android")),
                artifact_path: js("/b/Game.apk"),
                ios_sdk: None,
            },
            BuildArtifact {
                target: Some(js("iOS")),
                artifact_path: js("/b/ios"),
                ios_sdk: None,
            },
        ]),
        ..PlayerBuildEvidence::default()
    };
    let platforms: Vec<_> = artifacts("Ships on Android and iOS.", &both)
        .iter()
        .map(|a| a.platform)
        .collect();
    assert_eq!(platforms, [PhonePlatform::Android, PhonePlatform::Ios]);
}

#[test]
fn takes_each_build_that_was_proven_whatever_the_first_platforms_build_did() {
    let listed = Some(vec![BuildArtifact {
        target: Some(js("android")),
        artifact_path: js("/b/Game.apk"),
        ios_sdk: None,
    }]);
    for made in [
        PlayerBuildEvidence {
            ran: true,
            ok: Some(false),
            target: Some(js("StandaloneWindows64")),
            artifacts: listed.clone(),
            ..PlayerBuildEvidence::default()
        },
        PlayerBuildEvidence {
            ran: false,
            detail: Some(js("the player-build receipt was refused")),
            artifacts: listed.clone(),
            ..PlayerBuildEvidence::default()
        },
    ] {
        assert_eq!(
            artifacts("Ships on Windows and Android.", &made),
            [mobile(PhonePlatform::Android, js("/b/Game.apk"))]
        );
    }
}

#[test]
fn says_the_stage_did_not_run_when_there_is_no_record_of_it_not_that_nothing_was_built() {
    let line = &lines("Ships on Android.", None)[0];
    assert!(line.contains("NOT TRIED ON A DEVICE: the device stage did not run"));
    assert!(!line.contains("no proven"));
}

#[test]
fn admits_a_physical_device_only_when_one_was_named_and_lets_an_xcode_export_change_while_it_is_built()
 {
    let dir = Dir::new();
    let out = xcode_export(&dir.0);
    let ios = install_binding(&Fixed(false), PhonePlatform::Ios, &out).unwrap();
    assert_eq!(
        ios.medium,
        [EvidenceMedium::Emulator, EvidenceMedium::Simulator]
    );
    assert!(ios.artifact_built_in_place && !ios.process_owned);
    let android =
        install_binding(&Fixed(true), PhonePlatform::Android, &js("/b/Game.apk")).unwrap();
    assert_eq!(
        android.medium,
        [
            EvidenceMedium::Emulator,
            EvidenceMedium::Simulator,
            EvidenceMedium::Device
        ]
    );
    assert!(!android.artifact_built_in_place);
}

// ── what the answer is taken to mean ──

#[test]
fn a_crash_is_a_defect_even_when_the_receipt_was_refused_for_the_tree() {
    let got = read(
        &verdict(r#"{"ok":false,"stillRunning":false}"#),
        Some(refused(EvidenceRefusal::SourceDirty)),
        &Dir::new(),
    );
    assert_eq!(got.status, DeviceRunStatus::Defect);
}

#[test]
fn a_record_about_other_bytes_is_neither_a_pass_nor_a_crash() {
    let got = read(
        &verdict(r#"{"ok":false,"stillRunning":false}"#),
        Some(refused(EvidenceRefusal::ArtifactMismatch)),
        &Dir::new(),
    );
    assert_eq!(got.status, DeviceRunStatus::Unverified);
}

#[test]
fn a_pass_needs_an_admitted_receipt_and_an_app_still_running() {
    let dir = Dir::new();
    assert_eq!(
        read(&verdict("{}"), Some(admitted()), &dir).status,
        DeviceRunStatus::Ran
    );
    assert_eq!(
        read(&verdict("{}"), None, &dir).status,
        DeviceRunStatus::Unverified
    );
    let got = read(
        &verdict(r#"{"ok":false,"stillRunning":null,"reasons":["could not be measured."]}"#),
        Some(admitted()),
        &dir,
    );
    assert_eq!(got.status, DeviceRunStatus::Unverified);
    assert_eq!(got.detail, "could not be measured.");
}

#[test]
fn a_pass_is_what_the_admitted_record_says_not_the_text_beside_it() {
    let dir = Dir::new();
    for payload in [
        r#"{"ok":false,"stillRunning":true}"#,
        r#"{"ok":true,"stillRunning":null}"#,
    ] {
        let got = read(&verdict("{}"), Some(admitted_saying(payload)), &dir);
        assert_eq!(got.status, DeviceRunStatus::Unverified);
    }
}

#[test]
fn a_refusal_before_anything_was_measured_is_not_tried_in_the_producers_words() {
    let run = read(
        "Error: no build at /p/Builds/ios: run unity_build_player first.",
        None,
        &Dir::new(),
    );
    assert_eq!(run.status, DeviceRunStatus::NotTried);
    assert_eq!(
        run.detail,
        "no build at /p/Builds/ios: run unity_build_player first."
    );
}

#[test]
fn says_why_a_device_sdk_export_was_not_tried_on_a_simulator_and_how_to_try_it() {
    let dir = Dir::new();
    let out = xcode_export(&dir.0);
    let why = "this build is for the Device SDK and iPhone 16 is a simulator: set Player Settings > iOS > Target SDK to Simulator SDK and rebuild.";
    let content = verdict(&format!(
        r#"{{"ok":false,"installed":false,"launched":false,"reasons":["{why}"]}}"#
    ));
    let run = read_install(
        &dir.text(),
        PhonePlatform::Ios,
        &out,
        &answer(&content, false, None),
        None,
    )
    .unwrap();
    let line = &lines("Ships on iOS.", Some(&[run]))[0];
    assert!(line.contains("NOT TRIED ON A DEVICE (ios): this build is for the Device SDK"));
    assert!(line.contains("CAMPAIGN_DEVICE_ID"));
    assert!(line.contains("Target SDK set to Simulator SDK"));
}

#[test]
fn carries_the_installers_note_into_the_delivery_line() {
    let dir = Dir::new();
    let note = "the device named in CAMPAIGN_DEVICE_ID R5CT90ABCDE was not among the targets listed, so it was not used";
    let run = read_install(
        &dir.text(),
        PhonePlatform::Ios,
        &under(&dir.0, "Builds/ios"),
        &answer(&verdict("{}"), true, Some(note)),
        Some(&admitted()),
    )
    .unwrap();
    assert!(lines("Ships on iOS.", Some(&[run]))[0].contains(note));
}

#[test]
fn a_desktop_or_web_design_that_only_mentions_a_phone_is_untouched() {
    let apk = build("Android", "/b/Game.apk");
    for gdd in [
        "Platform: Windows. There is no mobile version.",
        "Ships on Windows. The hero answers ringing phones.",
        "A WebGL game in the web browser. Not for tablets.",
        "A desktop puzzle game. Not for phones.",
    ] {
        assert!(lines(gdd, Some(&[])).is_empty(), "{gdd}");
        assert!(artifacts(gdd, &apk).is_empty(), "{gdd}");
    }
}

#[test]
fn a_design_that_asks_for_a_phone_or_tablet_build_still_hears_that_it_was_not_tried() {
    for gdd in [
        "A mobile puzzle game.",
        "Played on phones.",
        "Ships on Windows and mobile.",
        "Platforms: PC, tablets.",
        "Ships on Windows. A mobile version follows.",
    ] {
        assert!(
            lines(gdd, Some(&[]))[0].contains("NOT TRIED ON A DEVICE"),
            "{gdd}"
        );
    }
}

#[test]
fn caps_the_devices_log_lines_and_takes_a_screenshot_only_from_inside_the_project() {
    let root = Dir::new();
    let other = Dir::new();
    let outside = other.0.join("screen.png");
    std::fs::write(&outside, "png").unwrap();
    let long = format!("Exception: a\\u0007 {}", "x".repeat(900));
    let over = format!(
        r#"{{"ok":false,"exceptionLines":["{long}"],"screenshotPath":{}}}"#,
        sb_js::json::stringify(&Value::from(outside.to_string_lossy().as_ref())).unwrap()
    );
    let run = read(&verdict(&over), Some(admitted()), &root);
    assert_eq!(run.screenshot, None);
    let line = &run.lines.unwrap()[0];
    assert!(line.len() <= 300);
    assert!(!line.to_string_lossy().contains('\u{7}'));
}

#[test]
fn a_handheld_design_with_nothing_to_install_says_so_a_desktop_one_says_nothing() {
    assert!(lines("Ships on Android.", Some(&[]))[0].contains("NOT TRIED ON A DEVICE"));
    assert!(lines("Ships on Windows.", None).is_empty());
}

// ── an iOS export the simulator will not take ──

const WHY: &str = r#"this build is for the Device SDK and iPhone 16 is a simulator: build again with unity_build_player iosSdk \"simulator\" (Simulator SDK)."#;

fn refusal() -> String {
    verdict(&format!(
        r#"{{"ok":false,"installed":false,"launched":false,"stillRunning":null,"reasons":["{WHY}"]}}"#
    ))
}

struct Scripted {
    answers: Vec<String>,
    installed: Rc<RefCell<Vec<JsString>>>,
    source: Option<SimulatorExport>,
}

impl DeviceInstaller for Scripted {
    fn names_a_device(&self) -> bool {
        false
    }
    fn install(
        &self,
        _: &str,
        artifact: &JsString,
        _: MobilePlatform,
        _: &str,
    ) -> Task<Result<InstallAnswer, AppError>> {
        self.installed.borrow_mut().push(artifact.clone());
        let content = self.answers[self.installed.borrow().len() - 1].clone();
        start(async move { Ok(answer(&content, true, None)) })
    }
    fn simulator_export(&self, _: &str) -> Option<SimulatorExport> {
        self.source.clone()
    }
}

struct Staged {
    runs: Vec<DeviceRunEvidence>,
    installed: Vec<JsString>,
    asked: Vec<&'static str>,
    delivered: JsString,
}

/// The stage on one iOS export; `answers` are what each install says, in order.
fn stage(
    source: Option<SimulatorExport>,
    answers: Option<Vec<String>>,
    build_decision: Option<EvidenceDecision>,
    ios_sdk: Option<&str>,
) -> Staged {
    let dir = Dir::new();
    let delivered = xcode_export(&dir.0);
    let installed: Rc<RefCell<Vec<JsString>>> = Rc::default();
    let asked: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let made = PlayerBuildEvidence {
        ios_sdk: ios_sdk.map(js),
        ..build("ios", &delivered.to_string_lossy())
    };
    let installer = Rc::new(Scripted {
        answers: answers.unwrap_or_else(|| vec![refusal(), verdict("{}")]),
        installed: installed.clone(),
        source,
    });
    let ticketed: Ticketed = {
        let asked = asked.clone();
        Rc::new(move |binding, run, on_decision| {
            let asked = asked.clone();
            let build_decision = build_decision.clone();
            start(async move {
                let is_build = binding == TicketRequest::SimulatorBuild;
                asked.borrow_mut().push(if is_build {
                    "player-build"
                } else {
                    "player-install"
                });
                let id = format!("run-{}", asked.borrow().len());
                let got = run(id).await?;
                on_decision(if is_build {
                    build_decision.unwrap_or_else(admitted)
                } else {
                    admitted()
                });
                Ok(got.value)
            })
        })
    };
    let params = DeviceStage {
        project_root: dir.text(),
        installer,
        artifacts: artifacts("Ships on iOS.", &made),
        ticketed,
    };
    let runs: Rc<RefCell<Vec<DeviceRunEvidence>>> = Rc::default();
    let out = runs.clone();
    sb_rt::run(async move {
        *out.borrow_mut() = start(run_device_stage(params)).await.unwrap();
    })
    .unwrap();
    let runs = runs.borrow().clone();
    let installed = installed.borrow().clone();
    let asked = asked.borrow().clone();
    Staged {
        runs,
        installed,
        asked,
        delivered,
    }
}

fn export_of(evidence: PlayerBuildEvidence) -> SimulatorExport {
    SimulatorExport::Build(Rc::new(move |_| {
        let evidence = evidence.clone();
        start(async move { Ok(evidence) })
    }))
}

fn export_at(path: &str) -> SimulatorExport {
    export_of(build("iOS", path))
}

#[test]
fn is_tried_as_a_simulator_export_under_its_own_build_ticket_and_the_line_says_which_ran() {
    let out = "/p/Builds/ios-simulator";
    let got = stage(Some(export_at(out)), None, None, None);
    assert_eq!(got.installed, [got.delivered.clone(), js(out)]);
    assert_eq!(
        got.asked,
        ["player-install", "player-build", "player-install"]
    );
    assert_eq!(got.runs.len(), 1);
    assert_eq!(got.runs[0].status, DeviceRunStatus::Ran);
    assert_eq!(got.runs[0].artifact_path, js(out));
    assert_eq!(got.runs[0].on_simulator_export, Some(true));
    let line = &lines("Ships on iOS.", Some(&got.runs))[0];
    assert!(line.contains("ON A DEVICE (ios): installed and ran"));
    assert!(line.contains(&format!(
        "a simulator export built for this trial ({out}), not the delivered build ({})",
        got.delivered
    )));
}

#[test]
fn a_crash_in_it_goes_back_into_work_saying_how_that_build_is_made() {
    let crashed = verdict(r#"{"ok":false,"stillRunning":false,"crashLines":["Terminating app"]}"#);
    let got = stage(
        Some(export_at("/p/Builds/ios-simulator")),
        Some(vec![refusal(), crashed]),
        None,
        None,
    );
    assert_eq!(got.runs.len(), 1);
    assert_eq!(got.runs[0].status, DeviceRunStatus::Defect);
    let clause = device_defect_clause(Some(&got.runs));
    assert!(clause.to_string_lossy().contains("iosSdk \"simulator\""));
}

#[test]
fn a_strada_core_too_old_to_export_for_it_leaves_the_delivered_run_with_the_producers_words() {
    let said = "the build result does not state the iOS SDK: the Strada.Core in this project is too old to know -stradaIosSdk. Update Strada.Core.";
    let old = PlayerBuildEvidence {
        ok: Some(false),
        reasons: Some(vec![js(said)]),
        ..build("iOS", "/p/Builds/ios-simulator")
    };
    let got = stage(Some(export_of(old)), None, None, None);
    assert_eq!(got.installed, std::slice::from_ref(&got.delivered));
    assert_eq!(got.runs.len(), 1);
    assert_eq!(got.runs[0].status, DeviceRunStatus::NotTried);
    assert_eq!(got.runs[0].artifact_path, got.delivered);
    let line = &lines("Ships on iOS.", Some(&got.runs))[0];
    assert!(line.contains("NOT TRIED ON A DEVICE (ios): this build is for the Device SDK"));
    assert!(line.contains("Update Strada.Core"));
}

#[test]
fn an_export_whose_build_receipt_is_missing_or_refused_is_not_installed() {
    for code in [
        EvidenceRefusal::EvidenceMissing,
        EvidenceRefusal::SourceDirty,
    ] {
        let got = stage(
            Some(export_at("/p/Builds/ios-simulator")),
            None,
            Some(refused(code)),
            None,
        );
        assert_eq!(got.installed, std::slice::from_ref(&got.delivered));
        assert_eq!(got.runs[0].status, DeviceRunStatus::NotTried);
        let note = got.runs[0].note.as_ref().unwrap().to_string_lossy();
        assert!(note.contains(code.as_str()), "{note}");
    }
}

#[test]
fn builds_nothing_more_when_the_delivered_build_already_states_the_simulator_sdk() {
    let got = stage(
        Some(export_at("/x")),
        Some(vec![refusal()]),
        None,
        Some("simulator"),
    );
    assert_eq!(got.asked, ["player-install"]);
}

#[test]
fn a_server_whose_builder_has_no_such_option_is_named_in_the_line() {
    let got = stage(
        Some(SimulatorExport::Unavailable(js(
            "unity_build_player offered here has no iosSdk option (update Strada.MCP)",
        ))),
        None,
        None,
        None,
    );
    assert_eq!(got.asked, ["player-install"]);
    assert!(
        lines("Ships on iOS.", Some(&got.runs))[0].contains("no iosSdk option (update Strada.MCP)")
    );
}

#[test]
fn no_export_is_asked_for_when_the_refusal_came_from_a_phone_or_from_no_target_at_all() {
    for target in [r#"{"kind":"device","name":"Phone","id":"P1"}"#, "null"] {
        let locked = verdict(&format!(
            r#"{{"ok":false,"installed":false,"launched":false,"reasons":["locked."],"target":{target}}}"#
        ));
        let got = stage(Some(export_at("/x")), Some(vec![locked]), None, None);
        assert_eq!(got.asked, ["player-install"]);
    }
}

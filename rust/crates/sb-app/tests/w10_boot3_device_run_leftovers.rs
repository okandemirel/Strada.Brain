//! The stage-runtime halves of two cases of `src/campaign/device-run.test.ts`, which
//! `sb-acceptance/tests/device_run.rs` left to this unit: `looksLikePlayer` and
//! `parsePlayerBuildOutput`. Each case is whole here, over that file's helpers.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sb_acceptance::campaign::device_run::*;
use sb_acceptance::campaign::producer_evidence::{
    EvidenceDecision, EvidenceKind, EvidenceMedium, ProducerEvidence,
};
use sb_acceptance::campaign::types::{PhonePlatform, PlayerBuildEvidence};
use sb_app::core::bootstrap_stages::stage_runtime::evidence::player_artifact::looks_like_player;
use sb_app::core::bootstrap_stages::stage_runtime::evidence::verdicts::parse_player_build_output;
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

fn mobile(platform: MobilePlatform, path: JsString) -> MobileArtifact {
    MobileArtifact {
        platform,
        artifact_path: path,
        simulator_sdk: false,
        chosen_platform: false,
    }
}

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
    asked: Vec<&'static str>,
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
    let asked = asked.borrow().clone();
    Staged { asked }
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
fn an_ios_export_is_a_proven_player_and_the_ios_artifact_of_a_handheld_design() {
    let dir = Dir::new();
    let out = xcode_export(&dir.0);
    assert!(looks_like_player(&out.to_string_lossy(), "darwin"));
    let made = build("iOS", &out.to_string_lossy());
    assert_eq!(
        artifacts("Ships on iOS.", &made),
        [mobile(PhonePlatform::Ios, out)]
    );
}

#[test]
fn builds_nothing_more_when_the_delivered_build_already_states_the_simulator_sdk() {
    let built = parse_player_build_output(&js(
        "```json\n{\"ok\":true,\"result\":{\"target\":\"ios\",\"iosSdk\":\"simulator\"},\"artifact\":null}\n```",
    ))
    .unwrap();
    assert_eq!(built.ios_sdk, Some(js("simulator")));
    let sdk = built.ios_sdk.unwrap().to_string_lossy();
    let got = stage(
        Some(export_at("/x")),
        Some(vec![refusal()]),
        None,
        Some(&sdk),
    );
    assert_eq!(got.asked, ["player-install"]);
}

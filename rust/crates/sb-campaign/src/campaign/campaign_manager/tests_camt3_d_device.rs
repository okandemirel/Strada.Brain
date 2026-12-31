//! THE DEVICE STAGE (`campaign-manager.test.ts` from line 11404). A handheld design's proven
//! build is installed, launched and watched. What the game did goes back into work; what the
//! machine could not do is said and does not stop the delivery.
//!
//! The cases of a phone build that failed are in `failed_builds`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::device_run::{
    DeviceInstaller, DeviceRunStatus, InstallAnswer, MobilePlatform, SimulatorExport,
};
use sb_acceptance::campaign::evidence_ledger::{EvidenceLedger, artifact_digest};
use sb_acceptance::campaign::model::{CampaignMilestone, CampaignState};
use sb_contracts::AppError;
use sb_js::JsString;

use super::super::manager::{BuildPlayer, PlayerFailure, RunAnswer, RunPlayer};
use super::super::tests_camt3_support::*;
use super::text_of;

#[path = "tests_camt3_d_failed_builds.rs"]
mod failed_builds;

const CRASH: &str = "E AndroidRuntime: FATAL EXCEPTION: UnityMain";

type Installs = Rc<RefCell<Vec<(String, String)>>>;
/// `(runId, artifactPath, platform)`.
type Answer = Rc<dyn Fn(&str, &str, &str) -> InstallAnswer>;
/// `(target, apk, runId)`.
type BuildOf = Rc<dyn Fn(Option<&str>, &str, Option<&str>) -> PlayerBuildEvidence>;
type Simulator = Rc<dyn Fn() -> SimulatorExport>;

struct Device {
    names_a_device: bool,
    installs: Installs,
    answer: Answer,
    simulator: Option<Simulator>,
}

impl DeviceInstaller for Device {
    fn names_a_device(&self) -> bool {
        self.names_a_device
    }

    fn install(
        &self,
        _: &str,
        artifact: &JsString,
        platform: MobilePlatform,
        run_id: &str,
    ) -> sb_rt::Task<Result<InstallAnswer, AppError>> {
        let artifact = artifact.to_string_lossy();
        self.installs
            .borrow_mut()
            .push((artifact.clone(), platform.as_str().to_owned()));
        let answer = (self.answer)(run_id, &artifact, platform.as_str());
        sb_rt::start(async move { Ok(answer) })
    }

    fn simulator_export(&self, _: &str) -> Option<SimulatorExport> {
        self.simulator.as_ref().map(|simulator| simulator())
    }
}

/// The producer's answer, in its own shape: its verdict and, with a target, its receipt.
/// `over` is an object's JSON text.
fn install_answer(
    root: &str,
    run_id: &str,
    artifact_path: &str,
    platform: &str,
    over: &str,
) -> InstallAnswer {
    let shot = format!("{root}/Recordings/device-install/{platform}/screen.png");
    write(&shot, "png");
    let kind = if platform == "ios" {
        "simulator"
    } else {
        "emulator"
    };
    let base = format!(
        r#"{{"ok":true,"installed":true,"launched":true,"stillRunning":true,"logObserved":true,"crashLines":[],"exceptionLines":[],"reasons":[],"notes":[],"watchSeconds":30,"screenshotPath":{},"target":{{"platform":"{platform}","kind":"{kind}","id":"emulator-5554","name":"Pixel_API"}}}}"#,
        quoted(&shot)
    );
    let verdict = spread(&base, over);
    let parsed = json(&verdict);
    let parsed = parsed.as_object().unwrap();
    let field = |key: &str| sb_js::json::stringify(parsed.get(key).unwrap()).unwrap();
    let receipt = parsed
        .get("target")
        .and_then(|target| target.as_object())
        .map(|target| {
            let medium = sb_js::json::stringify(target.get("kind").unwrap()).unwrap();
            let digest = artifact_digest(Some(artifact_path))
                .map(|d| format!(r#""artifactSha256":"{d}","#))
                .unwrap_or_default();
            JsString::from(format!(
                r#"{{"schemaVersion":1,"runId":"{run_id}","kind":"player-install","medium":{medium},"revision":"","target":"{platform}",{digest}"execution":{{"completed":{},"exitCode":null,"timedOut":false}},"payload":{{"ok":{},"installed":{},"launched":{},"stillRunning":{}}}}}"#,
                field("installed"),
                field("ok"),
                field("installed"),
                field("launched"),
                field("stillRunning"),
            ))
        });
    InstallAnswer {
        content: format!("PLAYER INSTALL\n\n```json\n{verdict}\n```")
            .as_str()
            .into(),
        receipt,
        ..InstallAnswer::default()
    }
}

/// `JSON.stringify` of a string.
fn quoted(text: &str) -> String {
    sb_js::json::stringify(&sb_js::json::Value::from(text)).unwrap()
}

/// `installAnswer` itself, as the `answer` of a final sprint.
fn answering(h: &Harness, over: &'static str) -> Answer {
    let root = h.project_root.clone();
    Rc::new(move |run_id, artifact, platform| {
        install_answer(&root, run_id, artifact, platform, over)
    })
}

#[derive(Default)]
struct Final {
    /// `{ target, artifactPath }` over the default build.
    built: Option<(&'static str, String)>,
    build_of: Option<BuildOf>,
    simulator: Option<Simulator>,
    names_a_device: bool,
    run_player: Option<RunPlayer>,
}

struct Walked {
    id: String,
    apk: String,
    installs: Installs,
}

/// A campaign walked to its final sprint, with an .apk this machine cannot run.
async fn to_final_sprint(h: &Harness, gdd: &str, answer: Answer, over: Final) -> Walked {
    let installs: Installs = Rc::default();
    let apk = format!("{}/Builds/android/Game.apk", h.project_root);
    write(&apk, "PK-built-player");
    h.fresh("campaigns-device.db");
    h.set_planner(FakePlanner::auditing(&[]));
    let build_player: BuildPlayer = {
        let (apk, built, build_of) = (apk.clone(), over.built, over.build_of);
        Rc::new(move |_, target, run_id| {
            let evidence = build_of.as_ref().map_or_else(
                || {
                    let (named, artifact) =
                        built.clone().unwrap_or_else(|| ("Android", apk.clone()));
                    PlayerBuildEvidence {
                        ran: true,
                        ok: Some(true),
                        target: Some(named.into()),
                        artifact_path: Some(artifact.as_str().into()),
                        size_bytes: Some(60_000_000.0),
                        duration_ms: Some(90_000.0),
                        scenes: Some(2.0),
                        ..PlayerBuildEvidence::default()
                    }
                },
                |build_of| build_of(target.as_deref(), &apk, run_id.as_deref()),
            );
            Box::pin(async move { Ok(evidence) })
        })
    };
    let run_player = over.run_player.unwrap_or_else(|| {
        let apk = apk.clone();
        Rc::new(move |_, _, _, _| {
            let failure = PlayerFailure::from(AppError::new(format!(
                "Error: {apk} is not a player this machine can run (an .apk, WebGL folder or missing executable) — nothing was played."
            )));
            Box::pin(async move { Err(failure) })
        })
    });
    let device = Device {
        names_a_device: over.names_a_device,
        installs: installs.clone(),
        answer,
        simulator: over.simulator,
    };
    h.build(|o| {
        o.delivery_resume_delay_ms = Some(20.0);
        h.with_suite(o);
        o.verify_compile = Some(Rc::new(|_, _| {
            let verdict = super::CompileVerdict {
                errors: Some(0.0),
                ..compile(true, true)
            };
            Box::pin(async move { Ok(verdict) })
        }));
        o.build_player = Some(build_player);
        o.run_player = Some(run_player);
        o.device_installer = Some(Rc::new(device));
    })
    .attach_events();
    let id = h.start(gdd).with(|c| c.id.clone());
    h.wait_submitted(1).await;
    h.settle("sprint A done");
    h.wait_submitted(2).await;
    h.settle("sprint B done");
    h.wait_submitted(3).await;
    Walked { id, apk, installs }
}

fn last_milestone(h: &Harness, id: &str) -> CampaignMilestone {
    h.stored(id).campaign.milestones[2].clone()
}

fn state(h: &Harness, id: &str) -> CampaignState {
    h.stored(id).campaign.state
}

/// Settle the final sprint's current task and wait for the gate's answer.
async fn settle_final(h: &Harness, id: &str) {
    let task_id = last_milestone(h, id).evidence.task_id.unwrap();
    h.tasks().set_verification(
        &task_id,
        verdict(
            Some(true),
            "PlayMode verification passed: 42 of 42 tests passed (unfiltered — the whole PlayMode suite)",
            Some(true),
        ),
    );
    h.tasks()
        .emit("task:completed", &task_id, "green, shipping");
    h.wait_for(|| {
        state(h, id) != CampaignState::Executing
            || last_milestone(h, id).evidence.task_id.as_deref() != Some(task_id.as_str())
    })
    .await;
}

/// Up to twelve rounds of the final sprint, while it is still executing.
async fn settle_while_executing(h: &Harness, id: &str) {
    for _ in 0..12 {
        if state(h, id) != CampaignState::Executing {
            break;
        }
        settle_final(h, id).await;
    }
}

fn report(h: &Harness) -> String {
    h.texts().join("\n")
}

async fn delivered(h: &Harness, id: &str) -> String {
    h.wait_for(|| state(h, id) == CampaignState::Done).await;
    h.wait_for(|| report(h).contains("ON A DEVICE")).await;
    report(h)
}

fn installed(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(a, p)| ((*a).to_owned(), (*p).to_owned()))
        .collect()
}

fn platforms(installs: &Installs) -> Vec<String> {
    installs.borrow().iter().map(|(_, p)| p.clone()).collect()
}

fn artifact_of(h: &Harness, id: &str) -> Option<String> {
    last_milestone(h, id)
        .evidence
        .build_verdict
        .and_then(|b| text_of(&b.artifact_path))
}

fn xcode(out: &str, sdk: &str) {
    write(
        format!("{out}/Unity-iPhone.xcodeproj/project.pbxproj"),
        format!("SDKROOT = {sdk};"),
    );
}

const ANDROID: &str = "# GDD\n\nShips on Android.";

/// CampaignManager > the delivered build on a device (unity_install_player) > ran: the delivery names the target, the time it was watched and the screenshot
#[test]
fn ran_the_delivery_names_the_target_the_time_and_the_screenshot() {
    run_case(|h| async move {
        let w = to_final_sprint(&h, ANDROID, answering(&h, "{}"), Final::default()).await;
        settle_final(&h, &w.id).await;
        let text = delivered(&h, &w.id).await;
        assert_eq!(*w.installs.borrow(), installed(&[(&w.apk, "android")]));
        assert!(text.contains(
            "ON A DEVICE (android): installed and ran on emulator Pixel_API (emulator-5554) for 30 s"
        ));
        assert!(text.contains("Screenshot: Recordings/device-install/android/screen.png"));
        let runs = last_milestone(&h, &w.id).evidence.device_runs.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].platform.as_str(), "android");
        assert_eq!(runs[0].status, DeviceRunStatus::Ran);
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a crash is a defect: it goes back into work with the lines, and a fixed build delivers
#[test]
fn a_crash_is_a_defect_and_a_fixed_build_delivers() {
    run_case(|h| async move {
        let crashing = Rc::new(Cell::new(true));
        let (root, broken) = (h.project_root.clone(), crashing.clone());
        let answer: Answer = Rc::new(move |run_id, artifact, platform| {
            let over = if broken.get() {
                format!(
                    r#"{{"ok":false,"stillRunning":false,"crashLines":[{}],"reasons":["the app was not running 30 s after launch: it crashed or quit."]}}"#,
                    quoted(CRASH)
                )
            } else {
                "{}".to_owned()
            };
            install_answer(&root, run_id, artifact, platform, &over)
        });
        let w = to_final_sprint(&h, ANDROID, answer, Final::default()).await;
        settle_final(&h, &w.id).await;
        h.wait_submitted(4).await;
        assert!(h.tasks().prompt(3).contains("DEVICE RUN FAILED"));
        assert!(h.tasks().prompt(3).contains(CRASH));
        assert_eq!(state(&h, &w.id), CampaignState::Executing);
        assert!(
            last_milestone(&h, &w.id)
                .evidence
                .delivery_failure_kinds
                .unwrap()
                .iter()
                .any(|k| k == "deviceBroken")
        );
        crashing.set(false);
        settle_final(&h, &w.id).await;
        assert!(
            delivered(&h, &w.id)
                .await
                .contains("ON A DEVICE (android): installed and ran")
        );
    });
}

fn proofs_missing(h: &Harness, id: &str) -> String {
    last_milestone(h, id)
        .evidence
        .delivery_proofs_missing
        .unwrap()
        .iter()
        .map(JsString::to_string_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a game that keeps crashing is not delivered: the rounds are bounded like the other gates
#[test]
fn a_game_that_keeps_crashing_is_not_delivered() {
    run_case(|h| async move {
        let answer = answering(
            &h,
            r#"{"ok":false,"exceptionLines":["NullReferenceException: Object reference not set"]}"#,
        );
        let w = to_final_sprint(&h, ANDROID, answer, Final::default()).await;
        settle_while_executing(&h, &w.id).await;
        assert_ne!(state(&h, &w.id), CampaignState::Done);
        assert!(proofs_missing(&h, &w.id).contains("the game failed on the android target"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > no emulator is a missing means: the campaign finishes and says it was not tried, why and how to
#[test]
fn no_emulator_is_a_missing_means() {
    run_case(|h| async move {
        let answer = answering(
            &h,
            r#"{"ok":false,"installed":false,"launched":false,"stillRunning":null,"logObserved":false,"target":null,"screenshotPath":null,"reasons":["no Android emulator is running (start one: emulator -avd Pixel_API)."]}"#,
        );
        let w = to_final_sprint(&h, ANDROID, answer, Final::default()).await;
        settle_final(&h, &w.id).await;
        let text = delivered(&h, &w.id).await;
        assert!(text.contains("NOT TRIED ON A DEVICE (android): no Android emulator is running"));
        assert!(text.contains(&format!("adb install -r \"{}\"", w.apk)));
        // Said under the headline, not buried at the end of a sprint's line.
        assert!(text.contains("• ✅ Sprint A"));
        assert!(
            text.split("• ✅ Sprint A")
                .next()
                .unwrap()
                .contains("NOT TRIED ON A DEVICE")
        );
        assert!(!text.contains("installed and ran"));
        // The host still cannot run an .apk: that is now the device stage's to answer.
        assert!(!text.contains("never run on a machine that can run it"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a server without the tool is a missing means too
#[test]
fn a_server_without_the_tool_is_a_missing_means_too() {
    run_case(|h| async move {
        let answer: Answer = Rc::new(|_, _, _| InstallAnswer {
            content:
                "unity_install_player is not offered by this Strada.MCP server (update Strada.MCP)."
                    .into(),
            unavailable: Some(true),
            ..InstallAnswer::default()
        });
        let w = to_final_sprint(&h, ANDROID, answer, Final::default()).await;
        settle_final(&h, &w.id).await;
        assert!(delivered(&h, &w.id).await.contains(
            "NOT TRIED ON A DEVICE (android): unity_install_player is not offered by this Strada.MCP server"
        ));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > an app launched whose log nobody could read is neither a pass nor a defect
#[test]
fn an_app_whose_log_nobody_could_read_is_neither_a_pass_nor_a_defect() {
    run_case(|h| async move {
        let answer = answering(
            &h,
            r#"{"ok":false,"logObserved":false,"reasons":["the app's log could not be read, so no crash or exception check was made."]}"#,
        );
        let w = to_final_sprint(&h, ANDROID, answer, Final::default()).await;
        settle_final(&h, &w.id).await;
        let text = delivered(&h, &w.id).await;
        assert!(text.contains("but NOT VERIFIED: the app's log could not be read"));
        assert!(!text.contains("installed and ran"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > an Xcode export the install builds into is still the artifact that was proven
#[test]
fn an_xcode_export_the_install_builds_into_is_still_the_proven_artifact() {
    run_case(|h| async move {
        let out = format!("{}/Builds/ios", h.project_root);
        xcode(&out, "iphonesimulator");
        let root = h.project_root.clone();
        let answer: Answer = Rc::new(move |run_id, artifact, platform| {
            let answer = install_answer(&root, run_id, artifact, platform, "{}");
            write(format!("{artifact}/written-by-xcodebuild"), "x");
            answer
        });
        let over = Final {
            built: Some(("iOS", out)),
            ..Final::default()
        };
        let w = to_final_sprint(&h, "# GDD\n\nShips on iOS.", answer, over).await;
        settle_final(&h, &w.id).await;
        assert!(
            delivered(&h, &w.id)
                .await
                .contains("ON A DEVICE (ios): installed and ran")
        );
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a proven Android build is installed although the first platform named failed to build
#[test]
fn a_proven_android_build_is_installed_although_another_failed() {
    run_case(|h| async move {
        let over = Final {
            build_of: Some(Rc::new(|target, apk, _| {
                if target == Some("android") {
                    PlayerBuildEvidence {
                        ran: true,
                        ok: Some(true),
                        target: Some("Android".into()),
                        artifact_path: Some(apk.into()),
                        size_bytes: Some(60_000_000.0),
                        scenes: Some(2.0),
                        ..PlayerBuildEvidence::default()
                    }
                } else {
                    PlayerBuildEvidence {
                        ran: true,
                        ok: Some(false),
                        target: Some("StandaloneWindows64".into()),
                        reasons: Some(vec!["no Windows build support module".into()]),
                        ..PlayerBuildEvidence::default()
                    }
                }
            })),
            ..Final::default()
        };
        let w = to_final_sprint(
            &h,
            "# GDD\n\nShips on Windows and Android.",
            answering(&h, "{}"),
            over,
        )
        .await;
        settle_while_executing(&h, &w.id).await;
        assert_ne!(state(&h, &w.id), CampaignState::Done);
        h.wait_for(|| report(&h).contains("ON A DEVICE (android): installed and ran"))
            .await;
        assert_eq!(
            w.installs.borrow().first().cloned(),
            Some((w.apk.clone(), "android".to_owned()))
        );
        assert!(!report(&h).contains("no proven Android or iOS build"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a Device-SDK export is tried as a simulator export of its own, and the delivered build stays
#[test]
fn a_device_sdk_export_is_tried_as_a_simulator_export_of_its_own() {
    run_case(|h| async move {
        let exported = |root: &str, dir: &str, sdk: &str| {
            let out = format!("{root}/Builds/{dir}");
            xcode(&out, sdk);
            out
        };
        let device = exported(&h.project_root, "ios", "iphoneos");
        let (root, device_build) = (h.project_root.clone(), device.clone());
        let answer: Answer = Rc::new(move |run_id, artifact, platform| {
            let over = if artifact == device_build {
                r#"{"ok":false,"installed":false,"launched":false,"stillRunning":null,"screenshotPath":null,"reasons":["this build is for the Device SDK."]}"#
            } else {
                "{}"
            };
            install_answer(&root, run_id, artifact, platform, over)
        });
        // The builder's answer as the producer stamps it: a receipt for THIS run.
        let root = h.project_root.clone();
        let simulator: Simulator = Rc::new(move || {
            let root = root.clone();
            SimulatorExport::Build(Rc::new(move |run_id| {
                let out = exported(&root, "ios-simulator", "iphonesimulator");
                let receipt = format!(
                    r#"{{"schemaVersion":1,"runId":"{run_id}","kind":"player-build","medium":"builder","revision":"","target":"ios","artifactSha256":"{}","execution":{{"completed":true,"exitCode":0,"timedOut":false}},"payload":{{"iosSdk":"simulator"}}}}"#,
                    artifact_digest(Some(&out)).unwrap()
                );
                let evidence = PlayerBuildEvidence {
                    ran: true,
                    ok: Some(true),
                    target: Some("ios".into()),
                    artifact_path: Some(out.as_str().into()),
                    ios_sdk: Some("simulator".into()),
                    receipt: Some(receipt.as_str().into()),
                    ..PlayerBuildEvidence::default()
                };
                sb_rt::start(async move { Ok(evidence) })
            }))
        });
        let over = Final {
            built: Some(("iOS", device.clone())),
            simulator: Some(simulator),
            ..Final::default()
        };
        let w = to_final_sprint(&h, "# GDD\n\nShips on iOS.", answer, over).await;
        settle_final(&h, &w.id).await;
        let text = delivered(&h, &w.id).await;
        let ledger = EvidenceLedger::new(
            &h.db,
            &format!("{}/.strada/campaign-evidence.db", h.project_root),
        )
        .unwrap();
        let records = ledger
            .for_milestone(&w.id, &last_milestone(&h, &w.id).spec.id)
            .unwrap();
        let export_build: Vec<String> = records
            .iter()
            .filter(|r| {
                r.kind == "player-build" && r.record_sha256.as_ref().is_some_and(|s| !s.is_empty())
            })
            .map(|r| r.refusal.clone().unwrap_or_else(|| "admitted".to_owned()))
            .collect();
        ledger.close().unwrap();
        assert_eq!(export_build, ["admitted"]);
        assert!(text.contains("ON A DEVICE (ios): installed and ran"));
        assert!(text.contains("a simulator export built for this trial"));
        let paths: Vec<String> = w.installs.borrow().iter().map(|(a, _)| a.clone()).collect();
        assert_eq!(
            paths,
            [
                device.clone(),
                format!("{}/Builds/ios-simulator", h.project_root)
            ]
        );
        assert_eq!(artifact_of(&h, &w.id), Some(device));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > builds no second export when the delivery build already states the Simulator SDK
#[test]
fn builds_no_second_export_when_the_build_already_states_the_simulator_sdk() {
    run_case(|h| async move {
        let out = format!("{}/Builds/ios", h.project_root);
        xcode(&out, "iphonesimulator");
        let exports_asked: Rc<Cell<usize>> = Rc::default();
        let asked = exports_asked.clone();
        let answer = answering(
            &h,
            r#"{"ok":false,"installed":false,"launched":false,"stillRunning":null,"screenshotPath":null,"reasons":["xcodebuild failed."]}"#,
        );
        let over = Final {
            build_of: Some(Rc::new(move |_, _, _| PlayerBuildEvidence {
                ran: true,
                ok: Some(true),
                target: Some("iOS".into()),
                artifact_path: Some(out.as_str().into()),
                ios_sdk: Some("simulator".into()),
                ..PlayerBuildEvidence::default()
            })),
            simulator: Some(Rc::new(move || {
                asked.set(asked.get() + 1);
                SimulatorExport::Unavailable("not to be asked".into())
            })),
            ..Final::default()
        };
        let w = to_final_sprint(&h, "# GDD\n\nShips on iOS.", answer, over).await;
        settle_final(&h, &w.id).await;
        assert!(
            delivered(&h, &w.id)
                .await
                .contains("NOT TRIED ON A DEVICE (ios): xcodebuild failed.")
        );
        assert_eq!(exports_asked.get(), 0);
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a desktop design is untouched: nothing is installed and the report does not mention a device
#[test]
fn a_desktop_design_is_untouched() {
    run_case(|h| async move {
        let w = to_final_sprint(
            &h,
            "# GDD\n\nShips on Windows.",
            answering(&h, "{}"),
            Final::default(),
        )
        .await;
        settle_final(&h, &w.id).await;
        assert!(w.installs.borrow().is_empty());
        assert!(!report(&h).contains("ON A DEVICE"));
    });
}

/// `/GDD: `[^`]*`\n\n\n/`.
fn has_an_empty_slot(report: &str) -> bool {
    report.split("GDD: `").skip(1).any(|rest| {
        rest.split_once('`')
            .is_some_and(|(_, after)| after.starts_with("\n\n\n"))
    })
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a desktop design that only mentions a phone is untouched too: %j
#[test]
fn a_desktop_design_that_only_mentions_a_phone_is_untouched_too() {
    for gdd in [
        "# GDD\n\nPlatform: Windows. There is no mobile version.",
        "# GDD\n\nShips on Windows. The hero answers ringing phones.",
    ] {
        run_case(move |h| async move {
            let exe = format!("{}/Builds/windows/Game.exe", h.project_root);
            write(&exe, "MZ");
            let over = Final {
                built: Some(("StandaloneWindows64", exe)),
                ..Final::default()
            };
            let w = to_final_sprint(&h, gdd, answering(&h, "{}"), over).await;
            settle_while_executing(&h, &w.id).await;
            // The report that carries the sprint ladder, delivered or not.
            h.wait_for(|| report(&h).contains("• ✅ Sprint A")).await;
            assert!(w.installs.borrow().is_empty(), "{gdd}");
            assert!(!report(&h).contains("ON A DEVICE"), "{gdd}");
            // No empty slot where the device lines would have gone.
            assert!(!has_an_empty_slot(&report(&h)), "{gdd}");
        });
    }
}

// ---------------------------------------------------------------- a phone design that names no system

const NO_SYSTEM: &str = "# GDD\n\nA tide-pool sorting game for tablets.";
/// "No Android version" leaves ios as the one to choose, on every host.
const IOS_ONLY: &str = "# GDD\n\nA tide-pool sorting game for tablets. No Android version.";
const PREFERRED: &str = if cfg!(target_os = "macos") {
    "ios"
} else {
    "android"
};

fn desktop(root: &str) -> PlayerBuildEvidence {
    let app = format!("{root}/Builds/desktop/Game.app");
    write(format!("{app}/Contents/MacOS/Game"), "binary");
    PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some("StandaloneOSX".into()),
        artifact_path: Some(app.as_str().into()),
        size_bytes: Some(88_000_000.0),
        scenes: Some(2.0),
        ..PlayerBuildEvidence::default()
    }
}

fn phone(root: &str, platform: &str, sdk: Option<&str>) -> PlayerBuildEvidence {
    let named = match platform {
        "android" => "android/Game.apk",
        "ios" if sdk == Some("simulator") => "ios-simulator",
        "ios" => "ios",
        "windows" => "windows/Game.exe",
        "webgl" => "webgl/index.html",
        other => panic!("no phone build for {other}"),
    };
    let out = format!("{root}/Builds/{named}");
    if platform == "windows" || platform == "webgl" {
        write(&out, "MZ");
    }
    if platform == "ios" {
        xcode(&out, sdk.unwrap_or("iphoneos"));
    }
    PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some(platform.into()),
        artifact_path: Some(out.as_str().into()),
        size_bytes: Some(60_000_000.0),
        scenes: Some(2.0),
        ios_sdk: sdk.map(Into::into),
        ..PlayerBuildEvidence::default()
    }
}

/// `answers`: what one platform's build says, `(platform, sdk, runId)`; `None` = the usual build.
type Answers = Rc<dyn Fn(&str, Option<&str>, &str) -> Option<PlayerBuildEvidence>>;

fn usual() -> Answers {
    Rc::new(|_, _, _| None)
}

#[derive(Default)]
struct Route {
    names_a_device: bool,
    install: Option<Answer>,
    project: Option<Rc<dyn Fn() -> PlayerBuildEvidence>>,
}

struct Routed {
    w: Walked,
    asked: Rc<RefCell<Vec<String>>>,
}

/// The route with a desktop project build that plays, and a builder for the phone platforms.
async fn phone_route(h: &Harness, gdd: &str, answers: Answers, opts: Route) -> Routed {
    let asked: Rc<RefCell<Vec<String>>> = Rc::default();
    let root = h.project_root.clone();
    let answer = {
        let root = root.clone();
        Rc::new(move |platform: &str, sdk: Option<&str>, run_id: &str| {
            answers(platform, sdk, run_id).unwrap_or_else(|| {
                if platform == "macos" {
                    desktop(&root)
                } else {
                    phone(&root, platform, sdk)
                }
            })
        })
    };
    let project = opts.project.unwrap_or_else(|| {
        let root = root.clone();
        Rc::new(move || desktop(&root))
    });
    let build_of: BuildOf = {
        let (asked, answer) = (asked.clone(), answer.clone());
        Rc::new(move |target, _, run_id| {
            asked
                .borrow_mut()
                .push(target.unwrap_or("project").to_owned());
            match target {
                None => project(),
                Some(target) => answer(target, None, run_id.unwrap()),
            }
        })
    };
    let simulator: Simulator = {
        let (asked, answer) = (asked.clone(), answer.clone());
        Rc::new(move || {
            let (asked, answer) = (asked.clone(), answer.clone());
            SimulatorExport::Build(Rc::new(move |run_id| {
                asked.borrow_mut().push("ios-simulator".to_owned());
                let evidence = answer("ios", Some("simulator"), &run_id);
                sb_rt::start(async move { Ok(evidence) })
            }))
        })
    };
    let run_player: RunPlayer = Rc::new(move |root, artifact, _, _| {
        let artifact = artifact.to_string_lossy();
        let played = if artifact.ends_with(".app") {
            write_player_verdict(&root, true, "{}");
            Ok(Some(RunAnswer {
                receipt: None,
                detail: None,
            }))
        } else {
            Err(PlayerFailure::from(AppError::new(format!(
                "Error: {artifact} is not a player this machine can run (an .apk, WebGL folder or missing executable) — nothing was played."
            ))))
        };
        Box::pin(async move { played })
    });
    let install = opts.install.unwrap_or_else(|| answering(h, "{}"));
    let over = Final {
        built: None,
        build_of: Some(build_of),
        simulator: Some(simulator),
        names_a_device: opts.names_a_device,
        run_player: Some(run_player),
    };
    let w = to_final_sprint(h, gdd, install, over).await;
    Routed { w, asked }
}

fn asked_of(route: &Routed) -> Vec<String> {
    route.asked.borrow().clone()
}

/// What the builder is asked, in order, for one platform on a machine with no named device.
fn asked_for(platform: &str) -> &str {
    if platform == "ios" {
        "ios-simulator"
    } else {
        platform
    }
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > builds a phone player beside the project's own, installs it and delivers
#[test]
fn builds_a_phone_player_beside_the_projects_own() {
    run_case(|h| async move {
        let r = phone_route(&h, NO_SYSTEM, usual(), Route::default()).await;
        let id = r.w.id.clone();
        settle_final(&h, &id).await;
        let text = delivered(&h, &id).await;
        assert_eq!(asked_of(&r), ["project", asked_for(PREFERRED)]);
        assert_eq!(platforms(&r.w.installs), [PREFERRED]);
        assert!(text.contains(&format!("names no system, so {PREFERRED} was chosen")));
        assert!(text.contains(&format!("ON A DEVICE ({PREFERRED}): installed and ran")));
        assert!(!text.contains("no proven Android or iOS build"));
        assert!(!text.contains("never run on a machine that can run it"));
        // The project's own build stays the primary.
        assert!(artifact_of(&h, &id).unwrap().contains("Game.app"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > asks for the simulator export straight away when no device is named
#[test]
fn asks_for_the_simulator_export_when_no_device_is_named() {
    run_case(|h| async move {
        let r = phone_route(&h, IOS_ONLY, usual(), Route::default()).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert_eq!(asked_of(&r), ["project", "ios-simulator"]);
        let out = format!("{}/Builds/ios-simulator", h.project_root);
        assert_eq!(*r.w.installs.borrow(), installed(&[(&out, "ios")]));
        assert!(text.contains("It is a simulator export"));
        assert!(text.contains("CAMPAIGN_DEVICE_ID"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > makes the ordinary iOS build when the owner named a device
#[test]
fn makes_the_ordinary_ios_build_when_the_owner_named_a_device() {
    run_case(|h| async move {
        let opts = Route {
            names_a_device: true,
            ..Route::default()
        };
        let r = phone_route(&h, IOS_ONLY, usual(), opts).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert_eq!(asked_of(&r), ["project", "ios"]);
        let out = format!("{}/Builds/ios", h.project_root);
        assert_eq!(*r.w.installs.borrow(), installed(&[(&out, "ios")]));
        assert!(!text.contains("It is a simulator export"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > delivers when the phone build could not run here at all, and says why
#[test]
fn delivers_when_the_phone_build_could_not_run_here_at_all() {
    run_case(|h| async move {
        let answers: Answers = Rc::new(|platform, _, _| {
            (platform == "ios").then(|| PlayerBuildEvidence {
                ran: false,
                detail: Some("Error: no Unity editor found for this project.".into()),
                ..PlayerBuildEvidence::default()
            })
        });
        let r = phone_route(&h, IOS_ONLY, answers, Route::default()).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert!(text.contains("NO PHONE BUILD was made"));
        assert!(text.contains("no Unity editor found"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > does not install a phone build whose receipt is refused, and still delivers
#[test]
fn does_not_install_a_phone_build_whose_receipt_is_refused() {
    run_case(|h| async move {
        let root = h.project_root.clone();
        let answers: Answers = Rc::new(move |platform, sdk, _| {
            (platform == "ios").then(|| PlayerBuildEvidence {
                receipt: Some(
                    r#"{"schemaVersion":1,"runId":"another run","kind":"player-build","medium":"builder","revision":"","target":"ios","execution":{"completed":true,"exitCode":0,"timedOut":false}}"#.into(),
                ),
                ..phone(&root, "ios", sdk)
            })
        });
        let r = phone_route(&h, IOS_ONLY, answers, Route::default()).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert!(r.w.installs.borrow().is_empty());
        assert!(text.contains("NO PHONE BUILD was made"));
        assert!(text.contains("receipt was refused"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > does not take a phone build that produced another platform for one
#[test]
fn does_not_take_a_build_of_another_platform_for_a_phone_build() {
    run_case(|h| async move {
        let root = h.project_root.clone();
        let answers: Answers =
            Rc::new(move |platform, _, _| (platform == "ios").then(|| desktop(&root)));
        let r = phone_route(&h, IOS_ONLY, answers, Route::default()).await;
        settle_final(&h, &r.w.id).await;
        h.wait_submitted(4).await;
        assert!(
            h.tasks()
                .prompt(3)
                .contains("the build asked for ios and produced StandaloneOSX")
        );
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > still asks for the project's own target after a phone build switched the Editor
#[test]
fn still_asks_for_the_projects_own_target_after_a_phone_build_switched_the_editor() {
    run_case(|h| async move {
        // The builder leaves the Editor on what it last built: from here on, "no target"
        // means the phone.
        let editor_on = Rc::new(Cell::new("desktop"));
        let crashing = Rc::new(Cell::new(true));
        let answers: Answers = {
            let (root, editor) = (h.project_root.clone(), editor_on.clone());
            Rc::new(move |platform, sdk, _| match platform {
                "ios" => {
                    editor.set("ios");
                    Some(phone(&root, "ios", sdk))
                }
                "macos" => {
                    editor.set("desktop");
                    Some(desktop(&root))
                }
                _ => None,
            })
        };
        let (root, broken) = (h.project_root.clone(), crashing.clone());
        let install: Answer = Rc::new(move |run_id, artifact, platform| {
            let over = if broken.get() {
                format!(
                    r#"{{"ok":false,"stillRunning":false,"crashLines":[{}]}}"#,
                    quoted(CRASH)
                )
            } else {
                "{}".to_owned()
            };
            install_answer(&root, run_id, artifact, platform, &over)
        });
        let (root, editor) = (h.project_root.clone(), editor_on.clone());
        let opts = Route {
            project: Some(Rc::new(move || {
                if editor.get() == "ios" {
                    phone(&root, "ios", None)
                } else {
                    desktop(&root)
                }
            })),
            install: Some(install),
            ..Route::default()
        };
        let r = phone_route(&h, IOS_ONLY, answers, opts).await;
        let id = r.w.id.clone();
        settle_final(&h, &id).await;
        h.wait_submitted(4).await;
        assert!(
            h.tasks()
                .prompt(3)
                .contains("unity_build_player (target \"ios\", iosSdk \"simulator\")")
        );
        crashing.set(false);
        settle_final(&h, &id).await;
        delivered(&h, &id).await;
        assert_eq!(
            asked_of(&r),
            ["project", "ios-simulator", "macos", "ios-simulator"]
        );
        assert!(artifact_of(&h, &id).unwrap().contains("Game.app"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > a phone build that was not tried on a device still delivers
#[test]
fn a_phone_build_that_was_not_tried_on_a_device_still_delivers() {
    run_case(|h| async move {
        let opts = Route {
            install: Some(answering(
                &h,
                r#"{"ok":false,"installed":false,"launched":false,"stillRunning":null,"logObserved":false,"target":null,"screenshotPath":null,"reasons":["nothing is booted."]}"#,
            )),
            ..Route::default()
        };
        let r = phone_route(&h, NO_SYSTEM, usual(), opts).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert!(text.contains(&format!(
            "NOT TRIED ON A DEVICE ({PREFERRED}): nothing is booted."
        )));
        assert!(!text.contains("never run on a machine that can run it"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > adds no second build when the project's own build is already for a phone
#[test]
fn adds_no_second_build_when_the_projects_own_is_for_a_phone() {
    run_case(|h| async move {
        let root = h.project_root.clone();
        let opts = Route {
            project: Some(Rc::new(move || phone(&root, "android", None))),
            ..Route::default()
        };
        let r = phone_route(&h, NO_SYSTEM, usual(), opts).await;
        settle_final(&h, &r.w.id).await;
        let text = delivered(&h, &r.w.id).await;
        assert_eq!(asked_of(&r), ["project"]);
        assert_eq!(platforms(&r.w.installs), ["android"]);
        assert!(text.contains("names no system; the project's own build is already for android"));
    });
}

/// CampaignManager > the delivered build on a device (unity_install_player) > a phone design that names no system > any other design asks the builder exactly as before: %j
#[test]
fn any_other_design_asks_the_builder_exactly_as_before() {
    for (gdd, expected) in [
        ("# GDD\n\nA tide-pool sorting game.", "project"),
        (
            "# GDD\n\nA tide-pool sorting game for tablets. Ships on Android.",
            "android",
        ),
        (
            "# GDD\n\nShips on Windows. There is no mobile version.",
            "windows",
        ),
        (
            "# GDD\n\nA tide-pool sorting game for the web browser. Not for tablets.",
            "webgl",
        ),
    ] {
        run_case(move |h| async move {
            let r = phone_route(&h, gdd, usual(), Route::default()).await;
            settle_final(&h, &r.w.id).await;
            assert_eq!(asked_of(&r), [expected], "{gdd}");
            assert!(!report(&h).contains("names no system"), "{gdd}");
        });
    }
}

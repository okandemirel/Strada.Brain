//! `campaign-manager.test.ts`, the cases from line 1500 to line 2673 (`W9-CAMT1`).

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_acceptance::campaign::delivery_package::{
    DELIVERY_PIECE_ORDER, DeliveryCampaignFacts, DeliveryPackageFacts, DeliveryPackageStore,
    assemble_delivery_package,
};
use sb_acceptance::campaign::file_freshness::FILE_MTIME_TOLERANCE_MS;
use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_acceptance::campaign::types::{PlayerBuildEvidence, PlaythroughEvidence, RuntimeSceneDump};
use sb_budget::campaign::campaign_billing::{campaign_billing, visual_conformance_billing};
use sb_contracts::channels::channel_messages_interface::AttachmentType;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_js::json::Value;

use super::CampaignCell;
use super::scope_service::CompileVerdict;
use super::tests_camt1_support::{
    FakeTasks, H, case, iso_now, js, json, object_of, planned, set_mtime, wait_for, write,
};

const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const FINAL_GREEN: &str =
    "PlayMode verification passed: 83 of 83 tests passed (unfiltered — the whole PlayMode suite)";
const ALL_42: &str = "All 42 tests passed (unfiltered — the whole PlayMode suite)";

fn write_png(path: &str) {
    write(path, "");
    std::fs::write(path, PNG_MAGIC).unwrap();
}

fn verdict(detail: &str, unfiltered: bool) -> TaskTestVerdict {
    TaskTestVerdict {
        tests_green: Some(true),
        detail: js(detail),
        unfiltered: Some(unfiltered),
        failed_tests: None,
        failed_tests_omitted: None,
        asset_sourcing_blind: None,
        run_integrity: None,
    }
}

/// `verifications.set(id, green)` and `emit("task:completed", id, result)`.
fn complete(h: &H, task_id: &str, detail: &str, result: &str) {
    h.tasks.set_verification(task_id, verdict(detail, true));
    h.tasks.emit("task:completed", task_id, Some(result));
}

async fn more_than(h: &H, n: usize) {
    wait_for(&format!("more than {n} submissions"), || {
        h.tasks.submitted() > n
    })
    .await;
}

/// `runLadderToDelivery(gdd)` and `reachFinalSprint(gdd)`: the same walk.
async fn reach_final_sprint(h: &H, gdd: &str) -> String {
    let id = h.id(&h.start_gdd(gdd));
    h.submitted(1).await;
    h.settle("sprint A done");
    h.submitted(2).await;
    h.settle("sprint B done");
    h.submitted(3).await;
    id
}

async fn delivery_report(h: &H) -> String {
    wait_for("the delivery report", || h.ctl.told("Campaign delivery")).await;
    h.ctl
        .messages
        .borrow()
        .iter()
        .map(|(_, text)| text.clone())
        .find(|text| text.contains("Campaign delivery"))
        .unwrap()
}

/// `buildSettings(scenes, disabled)`.
fn build_settings(h: &H, scenes: &[(&str, usize)], disabled: &[&str]) {
    std::fs::create_dir_all(h.path("ProjectSettings")).unwrap();
    let mut lines = vec![
        "%YAML 1.1".to_owned(),
        "EditorBuildSettings:".to_owned(),
        "  m_Scenes:".to_owned(),
    ];
    for (rel, objects) in scenes {
        h.write_project(rel, &vec!["GameObject:\n  m_Name: X"; *objects].join("\n"));
        lines.push("  - enabled: 1".to_owned());
        lines.push(format!("    path: {rel}"));
    }
    for rel in disabled {
        lines.push("  - enabled: 0".to_owned());
        lines.push(format!("    path: {rel}"));
    }
    h.write_project(
        "ProjectSettings/EditorBuildSettings.asset",
        &lines.join("\n"),
    );
}

const UNTIDY_DELIVERED_BUILD: &[(&str, usize)] = &[
    ("Assets/Scenes/Gatehouse.unity", 4),
    ("Assets/Scenes/Ledger.unity", 7),
    ("Assets/Scenes/RootstockSandbox.unity", 9),
    ("Assets/InitTestScene3f90b6d1.unity", 6),
    ("Assets/Scenes/Trellis.unity", 2),
    ("Assets/Scenes/HedgeTestScene.unity", 8),
    ("Assets/Scenes/Cellar.unity", 1),
    ("Assets/Scenes/WholeOrchard.unity", 21),
];

fn read_project(h: &H, relative: &str) -> String {
    std::fs::read_to_string(h.path(relative)).unwrap()
}

fn run_record(h: &H, record: &str) {
    *h.ctl.run_record.borrow_mut() = Some(object_of(record));
}

fn missing_proofs(h: &H, id: &str) -> String {
    h.stored(id).milestones[2]
        .evidence
        .delivery_proofs_missing
        .as_ref()
        .map(|all| {
            all.iter()
                .map(|p| p.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

fn text_of(value: Option<&sb_js::JsString>) -> String {
    value.map(|v| v.to_string_lossy()).unwrap_or_default()
}

fn list_of(value: Option<&Vec<sb_js::JsString>>) -> Option<Vec<String>> {
    value.map(|all| all.iter().map(|v| v.to_string_lossy()).collect())
}

fn has_gap(gap: Option<&sb_js::JsString>, tool: &str) -> bool {
    gap.is_some_and(|g| g.to_string_lossy().contains(tool))
}

fn executing(h: &H, id: &str) -> bool {
    h.stored(id).state == CampaignState::Executing
}

/// The next submission, or the campaign leaving `executing`.
async fn moved(h: &H, id: &str, before: usize) {
    wait_for("the next submission or a stop", || {
        h.tasks.submitted() > before || !executing(h, id)
    })
    .await;
}

/// `writePlaythroughVerdict(ok)` and `utimesSync` of the fake's completion hook, and the run
/// record, for a task manager a case made itself.
fn install_completion_hook(h: &H) {
    let ctl = h.ctl.clone();
    h.tasks.on_task_completed(move || {
        let verdict = format!(
            "{}/Recordings/playthrough/playthrough-verdict.json",
            ctl.project_root
        );
        if std::path::Path::new(&verdict).exists() {
            set_mtime(&verdict, sb_rt::date_now());
        }
        let Some(said) = ctl.run_record.borrow().clone() else {
            return;
        };
        let mut record = object_of(&format!(r#"{{"measuredAt":"{}"}}"#, iso_now()));
        for (key, value) in said.iter() {
            record.insert(key.to_string_lossy(), value.clone());
        }
        if matches!(record.get("measuredAt"), Some(Value::Null)) {
            record.remove("measuredAt");
        }
        write(
            &format!("{}/Recordings/tests/playmode-last.json", ctl.project_root),
            &sb_js::json::stringify(&Value::Object(record)).unwrap(),
        );
    });
}

/// hands the newest gameplay frame to the chat with the delivery report (portal file delivery 2026-09-10)
#[test]
fn hands_the_newest_gameplay_frame_to_the_chat_with_the_delivery_report() {
    case(async |h| {
        let id = reach_final_sprint(h, "# GDD").await;
        // Captured by the final sprint: the frame the report is about.
        let frame = h.path("Recordings/playthrough/frame_00012.png");
        write_png(&frame);
        complete(
            h,
            "task_3",
            "83 of 83 tests passed (unfiltered — the whole PlayMode suite)",
            "green, shipping",
        );
        h.state(&id, CampaignState::Done).await;
        wait_for("the attachment", || h.ctl.attached.borrow().len() == 1).await;
        let attached = h.ctl.attached.borrow()[0].clone();
        assert_eq!(attached.chat_id, "cli-local");
        assert_eq!(attached.attachment.name, "frame_00012.png");
        assert_eq!(attached.attachment.r#type, AttachmentType::Image);
        assert_eq!(attached.attachment.url.as_deref(), Some(frame.as_str()));
    });
}

/// never hands over a frame an earlier run captured as this delivery's picture (audit campaign#7)
#[test]
fn never_hands_over_a_frame_an_earlier_run_captured_as_this_deliverys_picture() {
    case(async |h| {
        // Recordings/ keeps every earlier run's frames. With no frame from the
        // final sprint, the newest file anywhere under it went out right after
        // the report, uncaptioned, as "the game the sentences describe".
        let stale = h.path("Recordings/old-campaign/frame_00001.png");
        write_png(&stale);
        set_mtime(&stale, sb_rt::date_now() - 60.0 * 60_000.0);
        let id = reach_final_sprint(h, "# GDD").await;
        complete(
            h,
            "task_3",
            "83 of 83 tests passed (unfiltered — the whole PlayMode suite)",
            "green, shipping",
        );
        h.state(&id, CampaignState::Done).await;
        wait_for("the report", || {
            h.stored(&id).delivery.delivery_reported == Some(true)
        })
        .await;
        // The handler's own attachment has no signal of its own to wait on, so
        // the same call is awaited here against the delivered row.
        let delivered = h.stored(&id);
        let milestone = delivered.milestones[2].spec.id.clone();
        let cell = CampaignCell::new(delivered);
        h.manager.attach_delivery_evidence(&cell, &milestone).await;
        assert!(h.ctl.attached.borrow().is_empty());
        // A frame the final sprint did capture still goes out.
        let fresh = h.path("Recordings/playthrough/frame_00002.png");
        write_png(&fresh);
        h.manager.attach_delivery_evidence(&cell, &milestone).await;
        let urls: Vec<String> = h
            .ctl
            .attached
            .borrow()
            .iter()
            .map(|a| a.attachment.url.clone().unwrap_or_default())
            .collect();
        assert_eq!(urls, [fresh]);
    });
}

/// plays the built player at delivery: its frame rate answers the GDD, and a failed run bounces (2026-09-10)
#[test]
fn plays_the_built_player_at_delivery_its_frame_rate_answers_the_gdd_and_a_failed_run_bounces() {
    case(async |h| {
        let gdd = "# GDD\n\nHold 53 fps in the orchard view. Ships on Android.";
        // The campaign builds for the platform the GDD names, so the frame rate
        // it measures answers the claim (Codex 2026-09-11 B#11).
        *h.ctl.build_verdict.borrow_mut() = PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            target: Some("Android".into()),
            artifact_path: Some("/tmp/Builds/Android/Game.apk".into()),
            size_bytes: Some(88_000_000.0),
            duration_ms: Some(120_000.0),
            scenes: Some(2.0),
            ..PlayerBuildEvidence::default()
        };
        *h.ctl.player_verdict_on_run.borrow_mut() = Some((
            true,
            json(
                r#"{"perf":{"medium":"player","bootSeconds":1.1,"playSeconds":10,"playFrames":420,"avgFps":42,"worstFrameMs":70}}"#,
            ),
        ));
        let id = reach_final_sprint(h, gdd).await;
        complete(h, "task_3", FINAL_GREEN, "green, shipping");
        h.submitted(4).await;
        assert_eq!(
            *h.ctl.player_runs.borrow(),
            ["/tmp/Builds/Android/Game.apk"]
        );
        assert!(
            h.ctl
                .build_targets_asked
                .borrow()
                .iter()
                .any(|t| t.as_deref() == Some("android"))
        );
        assert!(
            h.tasks
                .prompt(3)
                .contains("THE GDD'S OWN NUMBERS ARE NOT MET: frame rate ≥ 53 fps measured 42 fps")
        );
        let player = h.stored(&id).milestones[2]
            .evidence
            .player_playthrough
            .clone()
            .unwrap();
        assert!(player.found);
        assert_eq!(player.ok, Some(true));
        let perf = player.perf.unwrap();
        assert_eq!(perf.medium.to_string_lossy(), "player");
        assert_eq!(perf.avg_fps, Some(42.0));

        // The player runs but the session never ends: the run itself blocks.
        *h.ctl.player_verdict_on_run.borrow_mut() = Some((false, json("{}")));
        complete(h, "task_4", FINAL_GREEN, "green, shipping");
        h.submitted(5).await;
        assert!(h.tasks.prompt(4).contains("PLAYER PLAY-THROUGH FAILED: the campaign built the player and played it (unity_run_player); play-through FAILED in Entry: session 1 never ended"));

        // Fast enough and played to an outcome: delivered, with the player line in the report.
        *h.ctl.player_verdict_on_run.borrow_mut() = Some((true, json("{}")));
        complete(h, "task_5", FINAL_GREEN, "green, shipping");
        h.state(&id, CampaignState::Done).await;
        delivery_report(h).await;
        let report = h.ctl.all_messages();
        assert!(report.contains("GDD frame rate ≥ 53 fps: MET — 60.0 fps average over 600 frames in the built player (real rendering)"), "{report}");
        assert!(
            report.contains("inside the built player: play-through OK in Entry"),
            "{report}"
        );
    });
}

/// a measurement that could NOT run is a missing proof at delivery, never a pass (Codex 2026-09-11 B#2)
#[test]
fn a_measurement_that_could_not_run_is_a_missing_proof_at_delivery_never_a_pass() {
    case(async |h| {
        let green = "PlayMode verification passed: 42 of 42 tests passed (unfiltered — the whole PlayMode suite)";
        *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
            ok: false,
            receipt: None,
            ran: false,
            errors: None,
            detail: Some("the Unity bridge is not connected".into()),
            refused: None,
        };
        let id = reach_final_sprint(h, "# GDD\n\nA small game.").await;
        complete(h, "task_3", green, "green, shipping");

        h.submitted(4).await;
        assert!(missing_proofs(h, &id).contains("the compile check did not run"));
        assert_ne!(h.stored(&id).state, CampaignState::Done);
        // …and the builder that cannot run is named too, once the compile stands.
        *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
            ok: true,
            receipt: None,
            ran: true,
            errors: Some(0.0),
            detail: None,
            refused: None,
        };
        *h.ctl.build_verdict.borrow_mut() = PlayerBuildEvidence {
            ran: false,
            detail: Some("no player builder is configured".into()),
            ..PlayerBuildEvidence::default()
        };
        complete(h, "task_4", green, "green, shipping");
        wait_for("the build named as missing", || {
            missing_proofs(h, &id).contains("the player build did not run")
        })
        .await;
        assert_ne!(h.stored(&id).state, CampaignState::Done);
    });
}

/// a non-final sprint that does not compile is bounced, then fails — it does not advance the ladder (Codex 2026-09-11 B#14)
#[test]
fn a_non_final_sprint_that_does_not_compile_is_bounced_then_fails_it_does_not_advance_the_ladder() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
            ok: false,
            receipt: None,
            ran: true,
            errors: Some(12.0),
            detail: Some("Headless compile failed with 12 error(s).".into()),
            refused: None,
        };
        h.settle("sprint A done");
        h.submitted(2).await;
        // Still sprint 1: the tree does not build, so the ladder did not move on.
        assert_eq!(h.stored(&id).current_milestone, 0.0);
        assert!(h.tasks.prompt(1).contains("THE PROJECT DOES NOT COMPILE"));
        assert_ne!(h.stored(&id).milestones[0].status, MilestoneStatus::Green);
        h.settle("sprint A done again");
        more_than(h, 2).await;
        assert_eq!(h.stored(&id).current_milestone, 0.0);
        *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
            ok: true,
            receipt: None,
            ran: true,
            errors: Some(0.0),
            detail: None,
            refused: None,
        };
    });
}

/// a verdict earned BEFORE a delivery bounce is stale for the attempt after it (Codex 2026-09-11 B#4)
#[test]
fn a_verdict_earned_before_a_delivery_bounce_is_stale_for_the_attempt_after_it() {
    case(async |h| {
        let green = "PlayMode verification passed: 42 of 42 tests passed (unfiltered — the whole PlayMode suite)";
        // The completion hook stops touching the verdict: nothing re-plays the game.
        h.tasks.on_task_completed(|| {});
        h.ctl.write_playthrough_verdict(true, &Value::Null);
        let id = reach_final_sprint(h, "# GDD\n\nA small game.").await;
        // A verdict earned during the FIRST attempt at the final sprint: written
        // one millisecond after that attempt began, and never renewed.
        let first = h.stored(&id).milestones[2]
            .evidence
            .attempt_started_at_ms
            .unwrap();
        assert!(first > 0.0);
        let path = h.ctl.write_playthrough_verdict(true, &Value::Null);
        let earned = first + 1.0;
        set_mtime(&path, earned);
        // A real bounce comes minutes after the verdict (a player build and run);
        // here it can come within the file-clock allowance, which would read the
        // old verdict as a tick-late fresh one. Let the clock pass the allowance.
        let past_allowance = earned + FILE_MTIME_TOLERANCE_MS + 10.0 - sb_rt::date_now();
        if past_allowance > 0.0 {
            sb_rt::sleep(past_allowance).await;
        }
        // The player run fails, so the sprint bounces with the verdict still on disk.
        *h.ctl.player_verdict_on_run.borrow_mut() = Some((false, json("{}")));
        complete(h, "task_3", green, "green, shipping");
        h.submitted(4).await;

        // Second attempt: the game was NOT replayed, and the old verdict no longer
        // counts — the attempt clock moved even though the milestone clock did not.
        let second = h.stored(&id).milestones[2]
            .evidence
            .attempt_started_at_ms
            .unwrap();
        assert!(second > first);
        *h.ctl.player_verdict_on_run.borrow_mut() = Some((true, json("{}")));
        complete(h, "task_4", green, "green, shipping");
        wait_for("a stale or missing verdict", || {
            h.stored(&id).milestones[2]
                .evidence
                .playthrough_verdict
                .as_ref()
                .is_some_and(|v| v.stale == Some(true) || !v.found)
        })
        .await;
        assert_ne!(h.stored(&id).state, CampaignState::Done);
    });
}

/// the runtime dump that withdraws a structural refusal is THIS sprint's, and only from an ok play-through (Codex 2026-09-11 B#5)
#[test]
fn the_runtime_dump_that_withdraws_a_structural_refusal_is_this_sprints_and_only_from_an_ok_play_through()
 {
    case(async |h| {
        let runtime = RuntimeSceneDump {
            renderers: 13.0,
            world_renderers: 12.0,
            sprite_renderers: 9.0,
            mesh_renderers: 3.0,
            canvases: 1.0,
            particle_systems: 0.0,
            audio_sources: 2.0,
            audio_playing: 1.0,
            sprites: vec![js("Hero")],
            meshes: Vec::new(),
            primitive_meshes: 0.0,
        };
        // A campaign to hang the milestones on; only they and the index are read.
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        let base = h.stored(&id);
        let with_milestones = |verdicts: &[(bool, Option<&RuntimeSceneDump>)], current: f64| {
            let mut campaign = base.campaign.clone();
            campaign.milestones = verdicts
                .iter()
                .map(|(ok, dump)| {
                    let mut m = base.milestones[0].clone();
                    m.evidence.playthrough_verdict = Some(PlaythroughEvidence {
                        found: true,
                        ok: Some(*ok),
                        runtime: dump.cloned(),
                        ..PlaythroughEvidence::default()
                    });
                    m
                })
                .collect();
            campaign.current_milestone = current;
            campaign
        };
        let latest = |c| h.manager.latest_runtime_evidence(&c);
        // An earlier sprint's dump does not speak for the sprint being delivered.
        assert!(
            latest(with_milestones(
                &[(true, Some(&runtime)), (true, None)],
                1.0
            ))
            .is_none()
        );
        // A current verdict that is not ok proves nothing either.
        assert!(latest(with_milestones(&[(false, Some(&runtime))], 0.0)).is_none());
        // This sprint, played to an outcome: the dump counts.
        let found = latest(with_milestones(&[(true, Some(&runtime))], 0.0)).unwrap();
        assert_eq!(found.world_renderers, 12.0);
    });
}

/// records how the plan covers the GDD's sections and says what stayed unplanned (structural planner 2026-09-10)
#[test]
fn records_how_the_plan_covers_the_gdds_sections_and_says_what_stayed_unplanned() {
    case(async |h| {
        let mut structured = planned(&[
            (
                "Sprint A — Foundations",
                "build the foundations, verify compile",
            ),
            ("Sprint B — Orchards", "build the orchards, PlayMode green"),
            (
                "Sprint C — Delivery",
                "integrate, full suite, DELIVERY REPORT",
            ),
        ]);
        let milestones = &mut structured.ladder.milestones;
        milestones[0].covered_sections = vec![js("1. Core Loop")];
        milestones[0].deliverables = vec![js("Main scene")];
        milestones[1].covered_sections = vec![js("3. Varieties by year")];
        milestones[2].deliverables = vec![js("player build")];
        structured.ladder.excluded = vec![js("leaderboards: the GDD says none in v1")];
        structured.uncovered_sections = vec![js("6. Audio")];
        structured.total_sections = 3.0;
        structured.min_milestones = 3.0;
        structured.max_milestones = 6.0;
        *h.planner.ladder.borrow_mut() = structured;
        h.manager = h.new_manager(|o| {
            o.vision_provider = None;
            o.attach = None;
            o.retry_adoption_grace_ms = None;
            o.completed_settle_delay_ms = None;
            o.milestone_time_box_ms = None;
            o.implementation_revive_delay_ms = None;
        });
        h.manager.attach_events();
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        let stored = h.stored(&id);
        let coverage = stored.plan_coverage.clone().unwrap();
        assert_eq!(coverage.covered, 2.0);
        assert_eq!(coverage.total, 3.0);
        assert_eq!(list_of(Some(&coverage.uncovered)).unwrap(), ["6. Audio"]);
        assert_eq!(
            list_of(Some(&coverage.excluded)).unwrap(),
            ["leaderboards: the GDD says none in v1"]
        );
        assert_eq!(coverage.min_milestones, 3.0);
        assert_eq!(coverage.max_milestones, 6.0);
        let spec = |at: usize| &stored.milestones[at].spec;
        assert_eq!(
            list_of(spec(0).covered_sections.as_ref()).unwrap(),
            ["1. Core Loop"]
        );
        assert_eq!(
            list_of(spec(0).deliverables.as_ref()).unwrap(),
            ["Main scene"]
        );
        assert_eq!(spec(2).covered_sections, None);
        wait_for("the ladder message", || {
            h.ctl.told("Milestone ladder ready")
        })
        .await;
        let ladder_msg = h
            .ctl
            .messages
            .borrow()
            .iter()
            .map(|(_, t)| t.clone())
            .find(|t| t.contains("Milestone ladder ready"))
            .unwrap();
        assert!(
            ladder_msg.contains("Sprint A — Foundations — 1. Core Loop"),
            "{ladder_msg}"
        );
        assert!(ladder_msg.contains("Plan covers 2/3 GDD sections (ladder sized 3–6 from the measured scope); UNPLANNED: 6. Audio; excluded by the GDD: leaderboards: the GDD says none in v1."), "{ladder_msg}");
    });
}

/// the NUnit run record outranks the tool's prose: a red file bounces a 'green' sentence, an unfiltered file delivers a 'filtered' one (2026-09-10)
#[test]
fn the_nunit_run_record_outranks_the_tools_prose() {
    case(async |h| {
        let id = reach_final_sprint(h, "# GDD").await;
        // Prose says green and unfiltered; the file says 3 failed.
        run_record(
            h,
            r#"{"total":76,"passed":73,"failed":3,"failedNames":["Game.Tests.SlowCooling_KeepsGlazeIntact"],"filter":null,"categories":null,"unfiltered":true}"#,
        );
        complete(
            h,
            "task_3",
            "PlayMode verification passed: 76 of 76 tests passed (unfiltered — the whole PlayMode suite)",
            "green, shipping",
        );
        h.submitted(4).await;
        let m = h.stored(&id).milestones[2].clone();
        // A red record at completion is a FAILED attempt (Codex 2026-09-11 B#14), not a green sprint bounced later.
        assert_eq!(m.evidence.test_verdict, None);
        assert_ne!(m.status, MilestoneStatus::Green);
        assert_eq!(
            m.evidence.test_run_source.map(|s| s.as_str()),
            Some("nunit")
        );
        assert_eq!(
            list_of(m.evidence.test_failures.as_ref()).unwrap(),
            ["Game.Tests.SlowCooling_KeepsGlazeIntact"]
        );
        assert_eq!(h.stored(&id).state, CampaignState::Executing);

        // Prose says filtered; the file says the whole suite passed with no filter.
        run_record(
            h,
            r#"{"total":76,"passed":76,"failed":0,"failedNames":[],"filter":null,"categories":null,"unfiltered":true}"#,
        );
        h.tasks.set_verification(
            "task_4",
            verdict(
                "PlayMode verification passed: 12 of 12 tests passed (filter: Something)",
                false,
            ),
        );
        h.tasks
            .emit("task:completed", "task_4", Some("green, shipping"));
        h.state(&id, CampaignState::Done).await;
        assert_eq!(
            text_of(h.stored(&id).milestones[2].evidence.test_verdict.as_ref()),
            "PlayMode verification passed: 76 of 76 tests passed (unfiltered — the whole PlayMode suite)"
        );
    });
}

/// a record the reader calls RED for any reason stops the sprint (Codex 2026-09-12 V)
#[test]
fn a_record_the_reader_calls_red_for_any_reason_stops_the_sprint() {
    // The gate asked only whether `failed > 0`, so a run whose own result was
    // "Failed", or that threw, or whose counts did not add up, advanced the
    // ladder as green. And a malformed failure name threw inside the reader,
    // where a best-effort catch swallowed the whole red record.
    case(async |h| {
        let reds = [
            // The runner's own verdict is a failure while every counter looks fine.
            r#"{"total":1,"passed":1,"failed":0,"skipped":0,"result":"Failed","unfiltered":true}"#,
            // A runtime exception during the run.
            r#"{"total":42,"passed":42,"failed":0,"skipped":0,"exceptions":1,"unfiltered":true}"#,
            // Counts that do not add up.
            r#"{"total":42,"passed":40,"failed":0,"skipped":0,"unfiltered":true}"#,
            // A suite most of which never ran.
            r#"{"total":100,"passed":1,"failed":0,"skipped":99,"unfiltered":true}"#,
            // A failed test whose NAME is malformed — the reader used to throw here.
            r#"{"total":1,"passed":0,"failed":1,"failedNames":[{"toString":null}],"unfiltered":true}"#,
        ];
        *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
            ok: true,
            receipt: None,
            ran: true,
            errors: Some(0.0),
            detail: None,
            refused: None,
        };

        for (at, red) in reds.iter().enumerate() {
            h.tasks = Rc::new(FakeTasks::default());
            install_completion_hook(h);
            h.storage.close().unwrap();
            h.storage = Rc::new(
                CampaignStorage::new(
                    h.db.clone(),
                    &format!("{}/campaigns-red-{at}.db", h.dir),
                    CampaignStorageOptions::default(),
                )
                .unwrap(),
            );
            h.manager = h.new_manager(|o| {
                o.build_player = None;
                o.run_player = None;
                o.vision_provider = None;
                o.attach = None;
                o.implementation_revive_delay_ms = None;
            });
            h.manager.attach_events();
            let id = h.id(&h.start_gdd("# GDD"));
            h.submitted(1).await;
            run_record(h, red);
            h.settle("all green, shipping");
            // The sprint does not advance: the attempt is retried instead.
            more_than(h, 1).await;
            let after = h.stored(&id);
            assert_ne!(after.milestones[0].status, MilestoneStatus::Green, "{red}");
            assert_eq!(after.current_milestone, 0.0, "{red}");
        }

        // …and a genuinely green record still advances the ladder.
        run_record(
            h,
            r#"{"total":42,"passed":42,"failed":0,"skipped":0,"unfiltered":true}"#,
        );
    });
}

/// the final sprint's vision judgement is made for its campaign: its call is booked to that campaign (task #73)
#[test]
fn the_final_sprints_vision_judgement_is_made_for_its_campaign() {
    case(async |h| {
        let gdd = [
            "# GDD",
            "## Look and feel",
            "Hand-cut felt clouds drifting over a quilted valley, seen from a slow side-scrolling camera. ",
            "Warm wool colours (cream, rose and sage) under a low evening light, with stitched outlines.",
        ]
        .join("\n");
        let in_scope: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
        let seen = in_scope.clone();
        *h.ctl.vision_chat.borrow_mut() = Some(Rc::new(move || {
            seen.borrow_mut()
                .push(campaign_billing(visual_conformance_billing()).campaign_id);
            Ok("Felt clouds over a quilted valley.\nMATCH: yes".to_owned())
        }));
        let id = reach_final_sprint(h, &gdd).await;
        write_png(&h.path("Recordings/playthrough/frame_00040.png"));
        complete(h, "task_3", FINAL_GREEN, "green, shipping");
        wait_for("the judgement", || in_scope.borrow().len() == 1).await;
        assert_eq!(*in_scope.borrow(), [Some(id)]);
    });
}

/// a vision model's explicit NO bounces the final sprint once; a YES delivers with the match in the report (2026-09-10)
#[test]
fn a_vision_models_explicit_no_bounces_the_final_sprint_once_a_yes_delivers() {
    case(async |h| {
        let gdd = [
            "# GDD",
            "## Look and feel",
            "Matte papier-mache trees modelled in true 3D, seen from a high top-down camera over a walled ",
            "orchard grid. Muted autumn colours (rust, ochre, moss and slate) under soft daylight, with no ",
            "outlines; each tree's growth stage reads from its leaf density and the height of its crown.",
        ]
        .join("\n");
        let asked = Rc::new(Cell::new(0));
        let count = asked.clone();
        *h.ctl.vision_chat.borrow_mut() = Some(Rc::new(move || {
            count.set(count.get() + 1);
            Ok(match count.get() {
                1 => "The frame shows a flat grey grid and no trees.\nMATCH: no",
                2 => {
                    "Matte papier-mache trees on an autumn orchard grid, as described.\nMATCH: yes"
                }
                _ => "MATCH: yes",
            }
            .to_owned())
        }));
        let id = reach_final_sprint(h, &gdd).await;
        // A frame of the running game captured during the final sprint.
        write_png(&h.path("Recordings/playthrough/frame_00040.png"));
        complete(h, "task_3", FINAL_GREEN, "green, shipping");
        h.submitted(4).await;
        assert_eq!(asked.get(), 1);
        assert!(h.tasks.prompt(3).contains(
            "LOOK DOES NOT MATCH THE GDD: a vision model judged the newest captured frame"
        ));
        assert!(h.tasks.prompt(3).contains("flat grey grid and no trees"));
        assert_eq!(
            h.stored(&id).milestones[2].budgets.visual_mismatch_bounces,
            Some(1.0)
        );

        // The retry captures its OWN frame: the judgement is of the game as it is
        // now, not of the screenshot the bounced attempt left (Codex 2026-09-11 C#28).
        write_png(&h.path("Recordings/playthrough/frame_00041.png"));
        complete(h, "task_4", FINAL_GREEN, "look fixed, shipping");
        h.state(&id, CampaignState::Done).await;
        // The REPORT, not the state: `done` is persisted before the report is
        // gathered and sent, so asserting on the state alone races the delivery
        // message (green locally, red in CI).
        wait_for("the match in the report", || {
            h.ctl.all_messages().contains(
                "MATCH — Matte papier-mache trees on an autumn orchard grid, as described.",
            )
        })
        .await;
    });
}

/// measures what the shipped scenes hold at EVERY sprint end, not only at delivery (2026-09-10)
#[test]
fn measures_what_the_shipped_scenes_hold_at_every_sprint_end_not_only_at_delivery() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        h.settle("sprint A done");
        h.submitted(2).await;
        let first = h.stored(&id).milestones[0].clone();
        assert_eq!(first.status, MilestoneStatus::Green);
        assert!(
            first
                .evidence
                .structure_findings
                .as_ref()
                .map_or(0, Vec::len)
                > 0
        );
        assert_ne!(first.evidence.structure_refused, Some(true));
    });
}

/// delivers on an UNFILTERED green
#[test]
fn delivers_on_an_unfiltered_green() {
    case(async |h| {
        let id = reach_final_sprint(h, "# GDD").await;
        complete(h, "task_3", FINAL_GREEN, "green, shipping");
        h.state(&id, CampaignState::Done).await;
    });
}

/// the FINAL sprint is told which scene opens the game, and to disable scaffolding (Codex 2026-09-11 B#15)
#[test]
fn the_final_sprint_is_told_which_scene_opens_the_game_and_to_disable_scaffolding() {
    case(async |h| {
        reach_final_sprint(h, "# GDD").await;

        assert!(!h.tasks.prompt(0).contains("BUILD HYGIENE"));
        let prompt = h.tasks.prompt(2);
        assert!(prompt.contains("BUILD HYGIENE"));
        // A boot/menu/level build needs several enabled scenes; what matters is
        // which one is FIRST and that scaffolding is disabled.
        assert!(prompt.contains("the FIRST enabled scene in Build Settings"));
        assert!(!prompt.contains("EXACTLY ONE"));
        // The write-back declines deletions of files the system did not write
        // (measured 2026-09-08: the scene deletes asked for, none applied), so the
        // instruction is to disable, and says why deleting is wasted.
        assert!(prompt.contains("must be DISABLED in Build Settings"));
        assert!(prompt.contains("Do NOT delete scene files that existed before this sprint"));
        assert!(!prompt.contains("deleted or disabled"));
        assert!(prompt.contains("name the entry scene"));
    });
}

/// the FINAL sprint carries the CURRENT structural measurement, not just a gate bounce
#[test]
fn the_final_sprint_carries_the_current_structural_measurement_not_just_a_gate_bounce() {
    case(async |h| {
        // Measured live 2026-09-04 10:32: the refusal was computed only inside
        // the delivery-gate bounce, so the persisted final-sprint prompt held no "render
        // NOTHING", no unbound-art list and no CreatePrimitive line. Every sprint
        // resubmitted by an outage, a revival or a restart ran blind.
        build_settings(h, &[("Assets/Scenes/Main.unity", 1)], &[]);
        h.write_project(
            "Assets/Prefabs/Sapling.prefab",
            "%YAML 1.1\n--- !u!1 &7\nGameObject:\n  m_Name: Sapling\n--- !u!212 &8\nSpriteRenderer:\n  m_Sprite: {fileID: 21300000, guid: 22222222222222222222222222222222, type: 3}\n",
        );
        h.write_project(
            "Assets/Prefabs/Sapling.prefab.meta",
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\n",
        );

        reach_final_sprint(h, "# GDD").await;

        let prompt = h.tasks.prompt(2);
        assert!(prompt.contains("MEASURED NOW"));
        assert!(prompt.contains("render NOTHING"));
        assert!(prompt.contains("Assets/Prefabs/Sapling.prefab"));
        // Earlier sprints are not judged on the whole tree's delivery shape.
        assert!(!h.tasks.prompt(0).contains("MEASURED NOW"));
    });
}

/// delivers an untidy delivered shape and discloses every enabled scene
#[test]
fn delivers_an_untidy_delivered_shape_and_discloses_every_enabled_scene() {
    case(async |h| {
        build_settings(h, UNTIDY_DELIVERED_BUILD, &["Assets/Scenes/Unused.unity"]);
        let id = reach_final_sprint(h, "# GDD").await;

        h.settle("green, shipping");
        h.state(&id, CampaignState::Done).await;
        // `done` is persisted BEFORE the report is gathered and sent, so waiting
        // on the state alone races the delivery message (green locally, red in CI).
        let report = delivery_report(h).await;
        // The build's FIRST enabled scene is what a person opens; the richest is
        // named beside it (Codex 2026-09-11 C#26).
        assert!(report.contains("FIRST enabled scene"), "{report}");
        assert!(report.contains("WholeOrchard.unity"), "{report}");
        assert!(report.contains("7 other scenes are enabled"), "{report}");
        assert!(report.contains("5 of them"), "{report}");
        assert!(report.contains("RootstockSandbox.unity"), "{report}");
        // The two that match neither rule are NOT called scaffolding.
        assert!(report.contains("2 match neither rule"), "{report}");
        // Untidy is disclosed, never refused — deleting a user's scenes is not
        // this system's call.
        assert_eq!(
            h.stored(&id).milestones[2]
                .evidence
                .scene_hygiene_unresolved,
            None
        );
    });
}

/// a clean single-scene build discloses no scaffolding at all
#[test]
fn a_clean_single_scene_build_discloses_no_scaffolding_at_all() {
    case(async |h| {
        build_settings(h, &[("Assets/Scenes/Main.unity", 24)], &[]);
        let id = reach_final_sprint(h, "# GDD").await;

        h.settle("green, shipping");
        h.state(&id, CampaignState::Done).await;
        // `done` is persisted BEFORE the report is gathered and sent, so waiting
        // on the state alone races the delivery message (green locally, red in CI).
        let report = delivery_report(h).await;
        assert!(report.contains("Assets/Scenes/Main.unity"), "{report}");
        assert!(!report.contains("scaffolding"), "{report}");
        assert!(!report.contains("other scenes are enabled"), "{report}");
    });
}

/// refuses delivery when the build has no enabled scene at all
#[test]
fn refuses_delivery_when_the_build_has_no_enabled_scene_at_all() {
    case(async |h| {
        build_settings(h, &[], &["Assets/Scenes/Main.unity"]);
        let id = reach_final_sprint(h, "# GDD").await;

        h.settle("green, shipping");
        h.submitted(4).await;

        assert_eq!(h.stored(&id).state, CampaignState::Executing);
        assert_eq!(
            h.stored(&id).milestones[2].budgets.scene_hygiene_bounces,
            Some(1.0)
        );
        assert!(h.tasks.prompt(3).contains("NO ENTRY SCENE"));
        assert!(h.tasks.prompt(3).contains("no scene is enabled"));
        assert!(!h.ctl.told("Campaign delivery"));
    });
}

/// a build with NO scene a person can open is not delivered (Codex 2026-09-12 R#7)
#[test]
fn a_build_with_no_scene_a_person_can_open_is_not_delivered() {
    case(async |h| {
        // This used to deliver with the refusal as a footnote: "🏁 Campaign
        // delivery" above "NO scene a person can open". The gate's own sentence is
        // "a delivery nobody can open is not a delivery", and the campaign is held
        // to it — the same rule the structural check and the compiler get. It is
        // not a wedge: the campaign revives its final sprint by itself.
        build_settings(h, &[], &["Assets/Scenes/Main.unity"]);
        let id = reach_final_sprint(h, "# GDD").await;

        let mut task_no = 3;
        while executing(h, &id) && task_no < 9 {
            let before = h.tasks.submitted();
            complete(h, &format!("task_{task_no}"), ALL_42, "shipping it, honest");
            moved(h, &id, before).await;
            task_no += 1;
        }

        let after = h.stored(&id);
        assert_ne!(after.state, CampaignState::Done);
        assert_eq!(after.milestones[2].budgets.scene_hygiene_bounces, Some(2.0));
        assert!(text_of(after.last_error.as_ref()).contains("no scene a person can open"));
        // …and every finding still travels with it.
        assert!(h.ctl.all_messages().contains("NO ENTRY SCENE"));
    });
}

/// writes HOW_TO_RUN.md from measured facts and links it from the report
#[test]
fn writes_how_to_run_md_from_measured_facts_and_links_it_from_the_report() {
    case(async |h| {
        run_record(
            h,
            r#"{"total":83,"passed":83,"failed":0,"skipped":0,"unfiltered":true}"#,
        );
        // Measured 2026-09-03: the delivered project had no README at all, and
        // the report — a chat message — was the only thing that ever named the
        // entry scene.
        build_settings(h, UNTIDY_DELIVERED_BUILD, &[]);
        h.write_project(
            "ProjectSettings/ProjectVersion.txt",
            "m_EditorVersion: 6000.2.41f1\nm_EditorVersionWithRevision: 6000.2.41f1 (4b8e19d07c35)\n",
        );
        let gdd = "# GDD\n\nCore loop: plan a growing season on the walled orchard grid, then end the turn and weigh the harvest.\n";
        h.write_project("docs/Game_GDD.md", gdd);

        // The document on disk is the approved one (plan 1.9): the intake is given the same text.
        let id = reach_final_sprint(h, gdd).await;
        complete(h, "task_3", FINAL_GREEN, "green, shipping");
        h.state(&id, CampaignState::Done).await;
        let report = delivery_report(h).await;

        let readme = read_project(h, "HOW_TO_RUN.md");
        assert!(readme.contains("6000.2.41f1"), "{readme}");
        assert!(
            readme.contains("Assets/Scenes/WholeOrchard.unity"),
            "{readme}"
        );
        assert!(
            readme.contains("plan a growing season on the walled orchard grid"),
            "{readme}"
        );
        assert!(readme.contains("83 of 83"), "{readme}");
        assert!(readme.contains("-testPlatform PlayMode"), "{readme}");
        assert!(readme.contains("RootstockSandbox.unity"), "{readme}");
        assert!(!readme.contains("Unknown"), "{readme}");

        assert!(report.contains("HOW_TO_RUN.md"), "{report}");
    });
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key)
}

fn string(value: Option<&Value>) -> String {
    text_of(value.and_then(Value::as_str))
}

fn array(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(all)) => all.to_vec(),
        _ => Vec::new(),
    }
}

/// stores a delivery package a LATER PROCESS reads — the chat message is no longer the only copy
#[test]
fn stores_a_delivery_package_a_later_process_reads() {
    case(async |h| {
        // plan 6.1. Everything a reviewer needs lived in one chat message: after a
        // restart, or in another browser, the portal had milestone titles and
        // nothing else. The package is a row keyed by the campaign.
        run_record(
            h,
            r#"{"total":83,"passed":83,"failed":0,"skipped":0,"unfiltered":true}"#,
        );
        build_settings(h, UNTIDY_DELIVERED_BUILD, &[]);
        h.write_project(
            "ProjectSettings/ProjectVersion.txt",
            "m_EditorVersion: 6000.2.41f1\n",
        );
        let gdd = "# GDD\n\nCore loop: plan a growing season on the walled orchard grid, then end the turn and weigh the harvest.\n";
        h.write_project("docs/Game_GDD.md", gdd);
        let id = reach_final_sprint(h, gdd).await;
        complete(h, "task_3", FINAL_GREEN, "green, shipping");
        h.state(&id, CampaignState::Done).await;

        // The report POINTS AT the package rather than being it.
        let report = delivery_report(h).await;
        assert!(report.contains("Delivery package"), "{report}");
        assert!(report.contains(&id), "{report}");

        // A DIFFERENT PROCESS, reading the same row: this is the restart case.
        let store =
            DeliveryPackageStore::new(&h.db, &h.path(".strada/delivery-packages.db")).unwrap();
        let latest = store.latest(&id).unwrap().unwrap();
        assert_eq!(latest.revision, 1.0);
        // Every piece is a row, in order — including the ones nothing measured.
        let package = latest.package.to_value();
        let pieces = array(field(&package, "pieces"));
        let ids: Vec<String> = pieces.iter().map(|p| string(field(p, "id"))).collect();
        let order: Vec<&str> = DELIVERY_PIECE_ORDER.iter().map(|p| p.as_str()).collect();
        assert_eq!(ids, order);
        let piece = |id: &str| {
            pieces
                .iter()
                .find(|p| string(field(p, "id")) == id)
                .unwrap()
        };
        let run = piece("run-command");
        assert_eq!(string(field(run, "state")), "present");
        let locators: Vec<String> = array(field(run, "locators"))
            .iter()
            .map(|l| string(field(l, "value")))
            .collect();
        assert!(
            locators.iter().any(|v| v == "HOW_TO_RUN.md"),
            "{locators:?}"
        );
        assert!(
            locators
                .iter()
                .any(|v| v.contains("-testPlatform PlayMode")),
            "{locators:?}"
        );
        // The checklist is the ladder as the campaign recorded it.
        assert!(!array(field(piece("checklist"), "items")).is_empty());
        // Nothing here claims a cost the budget ledger cannot key to this work.
        assert!(string(field(piece("cost"), "summary")).contains("cost NOT MEASURED"));

        // …and what the portal is served is that row, not what a page assembled.
        let view = h.manager.describe_delivery_packages(None, None);
        let served = view.latest.as_ref().unwrap().to_value();
        assert_eq!(string(field(&served, "campaignId")), id);
        assert_eq!(view.index[0].campaign_id.to_string(), id);
        assert_eq!(view.index[0].revision, 1.0);
        assert_eq!(view.note, None);
    });
}

/// never serves another campaign's package for the campaign the card is showing
#[test]
fn never_serves_another_campaigns_package_for_the_campaign_the_card_is_showing() {
    case(async |h| {
        let id = reach_final_sprint(h, "# GDD").await;
        // Some earlier campaign's package is the newest one on the machine.
        let store =
            DeliveryPackageStore::new(&h.db, &h.path(".strada/delivery-packages.db")).unwrap();
        let facts = DeliveryPackageFacts::new(DeliveryCampaignFacts {
            id: "campaign_earlier".into(),
            project_root: h.project_root.clone(),
            state: CampaignState::Done,
            milestones: Vec::new(),
            created_at: 1.0,
            updated_at: 2.0,
            gdd_path: None,
            pending_coverage_gaps: None,
            coverage_audit_note: None,
            last_error: None,
            plan_coverage: None,
            delivery_rounds_total: None,
        });
        store
            .put(&assemble_delivery_package(&facts).unwrap(), None)
            .unwrap();
        drop(store);

        let view = h.manager.describe_delivery_packages(None, None);
        // The card shows THIS campaign's ladder, so it is told this campaign has no
        // package — not handed the other one, which would need an explanation.
        assert!(view.latest.is_none());
        let note = view.note.clone().unwrap();
        assert!(note.contains(&id), "{note}");
        assert!(note.contains("no stored delivery package yet"), "{note}");
        let ids: Vec<String> = view
            .index
            .iter()
            .map(|r| r.campaign_id.to_string())
            .collect();
        assert_eq!(ids, ["campaign_earlier"]);
    });
}

/// HOW_TO_RUN.md says Unknown, with the reason, for what nothing measured
#[test]
fn how_to_run_md_says_unknown_with_the_reason_for_what_nothing_measured() {
    case(async |h| {
        run_record(
            h,
            r#"{"total":83,"passed":83,"failed":0,"skipped":0,"unfiltered":true}"#,
        );
        // No ProjectVersion.txt, no core-mechanic field in the GDD, and a final
        // sprint whose verdict named no suite: three unmeasured fields that must
        // read as unmeasured, not be quietly dropped.
        build_settings(h, &[("Assets/Scenes/Main.unity", 9)], &[]);
        let id = reach_final_sprint(h, "# GDD").await;
        complete(
            h,
            "task_3",
            "All 42 tests passed (unfiltered)",
            "green, shipping",
        );
        h.state(&id, CampaignState::Done).await;
        delivery_report(h).await;

        let readme = read_project(h, "HOW_TO_RUN.md");
        assert!(
            readme.contains("Unknown — ProjectSettings/ProjectVersion.txt could not be read"),
            "{readme}"
        );
        assert!(readme.contains("names no core-mechanic field"), "{readme}");
        // (A delivered campaign now always carries an unfiltered run record, so the
        // "which suite ran" field can no longer be Unknown at delivery — Codex
        // 2026-09-11 D#13.)
        // What WAS measured is still stated.
        assert!(readme.contains("Assets/Scenes/Main.unity"), "{readme}");
        // The record is the source of the suite line now (Codex 2026-09-11 D#13).
        assert!(readme.contains("83 of 83 tests passed"), "{readme}");
    });
}

/// keeps refusing delivery while the final sprint has attempts left
#[test]
fn keeps_refusing_delivery_while_the_final_sprint_has_attempts_left() {
    case(async |h| {
        *h.ctl.run_record.borrow_mut() = None; // this sprint leaves no NUnit record
        // Measured live 2026-09-03 08:33: the gate bounced once, the second
        // attempt also ran no tests, the single bounce was spent, and the ladder
        // delivered a game whose suite was never seen to pass.
        let id = reach_final_sprint(h, "# GDD").await;

        // Final sprint completes with NO test verdict — twice.
        h.tasks
            .emit("task:completed", "task_3", Some("shipping it"));
        h.submitted(4).await;
        assert!(h.tasks.prompt(3).contains("DELIVERY VERIFICATION REQUIRED"));

        // Other gates (visual evidence, no-work) can bounce a settle first, so
        // keep settling until the delivery gate has spent its budget.
        let mut task_no = 4;
        while h.stored(&id).milestones[2]
            .budgets
            .delivery_verification_bounces
            .unwrap_or(0.0)
            < 2.0
            && task_no < 9
        {
            let before = h.tasks.submitted();
            h.tasks.emit(
                "task:completed",
                &format!("task_{task_no}"),
                Some("shipping it, honest"),
            );
            more_than(h, before).await;
            task_no += 1;
        }

        let after = h.stored(&id);
        assert_eq!(after.state, CampaignState::Executing);
        assert_eq!(
            after.milestones[2].budgets.delivery_verification_bounces,
            Some(2.0)
        );
        // The repeat is charged, so the milestone's attempt budget bounds it.
        assert!(after.milestones[2].budgets.attempts > 1.0);
        assert!(!h.ctl.told("Campaign delivery"));
    });
}

/// refuses delivery when the FINAL sprint never ran its tests (one bounce)
#[test]
fn refuses_delivery_when_the_final_sprint_never_ran_its_tests() {
    case(async |h| {
        *h.ctl.run_record.borrow_mut() = None; // this sprint leaves no NUnit record
        // Audited 2026-09-01: "full unfiltered suite" was only prose in the
        // planner prompt — a final sprint whose task printed no test result
        // carried no verdict and delivery was declared anyway.
        let id = reach_final_sprint(h, "# GDD").await;

        // Final sprint completes with NO observed test verdict.
        h.tasks.emit(
            "task:completed",
            "task_3",
            Some("everything works, shipping it"),
        );
        h.submitted(4).await;

        assert_eq!(h.stored(&id).state, CampaignState::Executing);
        assert!(h.tasks.prompt(3).contains("DELIVERY VERIFICATION REQUIRED"));
        assert!(!h.ctl.told("Campaign delivery"));
    });
}

/// tells the channel ONCE when the Unity link is dead, and the report carries it
#[test]
fn tells_the_channel_once_when_the_unity_link_is_dead_and_the_report_carries_it() {
    case(async |h| {
        // Audited 2026-09-06: three dead-link failures in one campaign, zero words
        // to the person who alone can re-link. The purchased library is the only
        // real-art source; its death is news.
        let dead = "The Unity account link expired or was revoked — re-run the Unity Link step. Detail: token refresh returned HTTP 412";
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;

        // settle() overwrites the verification with its own green; set ours and
        // emit directly, green AND blind, so the ladder still walks.
        let blind = || TaskTestVerdict {
            asset_sourcing_blind: Some(js(dead)),
            ..verdict(ALL_42, true)
        };
        h.tasks.set_verification("task_1", blind());
        h.tasks
            .emit("task:completed", "task_1", Some("sprint A done"));
        h.submitted(2).await;
        let told = || -> Vec<String> {
            h.ctl
                .messages
                .borrow()
                .iter()
                .map(|(_, t)| t.clone())
                .filter(|t| t.contains("Asset sourcing is BLIND"))
                .collect()
        };
        assert_eq!(told().len(), 1);
        assert!(told()[0].contains("strada unity-link"));
        assert!(
            text_of(
                h.stored(&id).milestones[0]
                    .evidence
                    .asset_sourcing_blind
                    .as_ref()
            )
            .contains("HTTP 412")
        );

        // A second affected sprint does not repeat the alarm…
        h.tasks.set_verification("task_2", blind());
        h.tasks
            .emit("task:completed", "task_2", Some("sprint B done"));
        h.submitted(3).await;
        assert_eq!(told().len(), 1);

        // …but the delivery report names every sprint it happened to.
        *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
            ok: true,
            receipt: None,
            ran: true,
            errors: Some(0.0),
            detail: None,
            refused: None,
        };
        complete(h, "task_3", FINAL_GREEN, "shipping it");
        h.state(&id, CampaignState::Done).await;
        // `done` is persisted BEFORE the report is gathered and sent, so waiting
        // on the state alone races the delivery message (green locally, red in CI).
        let report = delivery_report(h).await;
        assert!(report.contains("asset sourcing BLIND"), "{report}");
        assert_eq!(
            report.matches("purchased library was unreachable").count(),
            2,
            "{report}"
        );
    });
}

/// refuses to deliver a tree that does not compile, and says so first
#[test]
fn refuses_to_deliver_a_tree_that_does_not_compile_and_says_so_first() {
    case(async |h| {
        // Measured live 2026-09-04 21:37: the final sprint was committed green
        // and the campaign delivered while the tree carried dozens of compile
        // errors — found seconds later by the real-tree guardian, and by no gate
        // at all. Every other gate reads what a run REPORTED; none asked
        // the compiler.
        let id = reach_final_sprint(h, "# GDD").await;

        *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
            ok: false,
            receipt: None,
            ran: true,
            errors: Some(47.0),
            detail: Some("Headless compile failed with 47 error(s).".into()),
            refused: None,
        };
        // An UNFILTERED green — the strongest evidence a sprint can bring. It is
        // still not delivery while the project does not build.
        complete(h, "task_3", FINAL_GREEN, "shipping it");

        h.submitted(4).await;
        assert_eq!(h.stored(&id).state, CampaignState::Executing);
        // The compiler leads the bounce: a suite run means nothing until it builds.
        let prompt = h.tasks.prompt(3);
        assert!(prompt.contains("THE PROJECT DOES NOT COMPILE"));
        assert!(prompt.contains("47 error(s)"));
        // `indexOf` of an absent part is -1.
        let at = |part: &str| prompt.find(part).map_or(-1, |i| i as isize);
        assert!(at("THE PROJECT DOES NOT COMPILE") < at("DELIVERY VERIFICATION REQUIRED"));
    });
}

/// delivers on an unfiltered green once the project compiles
#[test]
fn delivers_on_an_unfiltered_green_once_the_project_compiles() {
    case(async |h| {
        // The other half of the same gate: it must not become a wall.
        let id = reach_final_sprint(h, "# GDD").await;

        *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
            ok: true,
            receipt: None,
            ran: true,
            errors: Some(0.0),
            detail: None,
            refused: None,
        };
        complete(h, "task_3", FINAL_GREEN, "shipping it");

        h.state(&id, CampaignState::Done).await;
        // `done` is persisted BEFORE the report is gathered and sent, so waiting
        // on the state alone races the delivery message (green locally, red in CI).
        let report = delivery_report(h).await;
        assert!(report.contains("compiles"), "{report}");
    });
}

const NO_SCENE_TOOL: &str = "EVIDENCE UNAVAILABLE — no tool for it in this run: unity_create_scene (the Unity bridge is not connected). ";
const NO_AUDIO_GAP: &str = "EVIDENCE UNAVAILABLE — no tool for it in this run: unity_generate_audio (the Unity bridge is not connected). That work is NOT done.";

fn gap_sprints(h: &H, id: &str, tool: &str) -> usize {
    h.stored(id)
        .milestones
        .iter()
        .filter(|m| has_gap(m.spec.coverage_gap.as_ref(), tool))
        .count()
}

/// a sprint that FAILED still records the gap it reported (Codex 2026-09-12 T#3)
#[test]
fn a_sprint_that_failed_still_records_the_gap_it_reported() {
    case(async |h| {
        // The gap was recorded beside each excerpt, and the paths that return
        // early never reached one: a sprint could fail with a capability marker in
        // its output and leave nothing for the delivery gate to see.
        let id = reach_final_sprint(h, "# GDD").await;
        let failing = h.stored(&id).milestones[2]
            .evidence
            .task_id
            .clone()
            .unwrap();
        h.tasks.emit(
            "task:failed",
            &failing,
            Some(&format!(
                "{NO_SCENE_TOOL}That work is NOT done.\n\nthe sprint could not finish"
            )),
        );

        wait_for("the gap", || {
            has_gap(
                h.stored(&id).milestones[2].evidence.capability_gap.as_ref(),
                "unity_create_scene",
            )
        })
        .await;
    });
}

/// a capability gap is THIS run's, not a permanent mark (Codex 2026-09-12 T#2)
#[test]
fn a_capability_gap_is_this_runs_not_a_permanent_mark() {
    case(async |h| {
        // Merging the new gap with the old made it permanent, and the delivery
        // gate scans every milestone: one report of a missing tool meant the
        // campaign could never deliver again, however many clean runs followed.
        let id = reach_final_sprint(h, "# GDD").await;
        // The final sprint reports a gap and bounces…
        h.settle(&format!(
            "{NO_SCENE_TOOL}That work is NOT done.\n\nintegrated, all 42 tests pass"
        ));
        wait_for("the gap", || {
            h.stored(&id).milestones[2]
                .evidence
                .capability_gap
                .is_some()
        })
        .await;

        // …a sprint is scheduled for the work, and the next attempt of the sprint
        // that reported it starts with NO gap: the tool may be back by then, and
        // the old mark must not decide for it.
        more_than(h, 3).await;
        h.settle("the scene is built now, all 42 tests pass");

        let repair = || {
            h.stored(&id)
                .milestones
                .iter()
                .find(|m| has_gap(m.spec.coverage_gap.as_ref(), "unity_create_scene"))
                .cloned()
        };
        wait_for("the gap sprint green or running", || {
            repair().is_some_and(|m| {
                matches!(m.status, MilestoneStatus::Green | MilestoneStatus::Running)
            })
        })
        .await;
        assert_eq!(repair().unwrap().evidence.capability_gap, None);
    });
}

/// a capability gap its repair CLOSED is not scheduled again (Codex 2026-09-12 U#F1)
#[test]
fn a_capability_gap_its_repair_closed_is_not_scheduled_again() {
    case(async |h| {
        // Scheduling the gap as work made it satisfiable (T#2), but nothing ever
        // cleared the field on the sprint that reported it — and capability work
        // reopens completed sprints, because a fresh audit outranks a finished
        // one. So a SUCCESSFUL repair was scheduled again on every settlement:
        // an endless series of coverage sprints instead of a delivery.
        // Since 2026-09-17 every coverage sprint is asked about at closure (audit
        // 06.1), this one included: the audit says the repaired capability IS
        // delivered, so the campaign delivers. (A green sprint's own word is not
        // evidence; the audit's answer is.)
        *h.planner.resolve.borrow_mut() = Rc::new(|reqs| {
            Ok(crate::campaign::campaign_planner::CoverageGaps {
                closed: reqs.to_vec(),
                open: Vec::new(),
                unasked: Vec::new(),
            })
        });
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        // The FIRST sprint reports the gap — a historical mark on a milestone the
        // ladder never revisits, unlike the final sprint's own per-attempt read.
        h.settle(&format!("{NO_AUDIO_GAP}\n\nsprint A done"));
        h.submitted(2).await;
        wait_for("the gap", || {
            has_gap(
                h.stored(&id).milestones[0].evidence.capability_gap.as_ref(),
                "unity_generate_audio",
            )
        })
        .await;
        h.settle("sprint B done");
        h.submitted(3).await;

        // Delivery appends the repair sprint for it…
        h.settle("integrated, all 42 tests pass");
        h.submitted(4).await;
        assert!(gap_sprints(h, &id, "unity_generate_audio") > 0);

        // …the repair succeeds, and the campaign DELIVERS: no second round for
        // work that is done, and the mark it closed is gone.
        // …the repair succeeds, and every sprint after it reports success too. A
        // bounded walk: the defect is unbounded, so running out of settles IS the
        // failure this test is looking for.
        for _ in 0..12 {
            if !executing(h, &id) {
                break;
            }
            let before = h.tasks.submitted();
            h.settle(
                "the missing audio is generated and bound, a frame is captured, all 42 tests pass",
            );
            moved(h, &id, before).await;
        }

        let after = h.stored(&id);
        assert_eq!(after.state, CampaignState::Done);
        // The mark its repair closed is gone, and the work was scheduled ONCE.
        assert_eq!(after.milestones[0].evidence.capability_gap, None);
        assert_eq!(gap_sprints(h, &id, "unity_generate_audio"), 1);
    });
}

/// a capability requirement is repaired TWICE, then reported (Codex 2026-09-12 V#1)
#[test]
fn a_capability_requirement_is_repaired_twice_then_reported() {
    case(async |h| {
        // Capability work reopens completed sprints, and every round minted a new
        // sprint identity with a fresh attempt budget for the same requirement —
        // while this path returns before any delivery counter is charged. Codex
        // ran twenty cycles: twenty-three sprints, forty submissions, all three
        // revival counters still at zero, campaign still `executing`.
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        h.settle(&format!("{NO_AUDIO_GAP}\n\nsprint A done"));
        h.submitted(2).await;
        h.settle("sprint B done");
        h.submitted(3).await;
        h.settle("integrated, all 42 tests pass");
        h.submitted(4).await;

        // Every repair for it fails; every other sprint reports success. The walk
        // is bounded, so a ladder that keeps growing IS the failure here.
        for _ in 0..40 {
            if !executing(h, &id) {
                break;
            }
            let live = h.stored(&id);
            let current = &live.milestones[live.current_milestone as usize];
            let before = h.tasks.submitted();
            if current.spec.id.starts_with("mcov") {
                h.tasks.emit(
                    "task:failed",
                    &format!("task_{before}"),
                    Some("still no tool for the audio work"),
                );
            } else {
                h.settle("the proofs are green");
            }
            moved(h, &id, before).await;
        }

        let end = h.stored(&id);
        assert_ne!(end.state, CampaignState::Executing);
        assert_ne!(end.state, CampaignState::Done);
        // Two repairs for the requirement, and then it is REPORTED, not repaired.
        assert_eq!(gap_sprints(h, &id, "unity_generate_audio"), 2);
        let error = text_of(end.last_error.as_ref());
        assert!(
            error.contains("unity_generate_audio") || error.contains("no sprint closed"),
            "{error}"
        );
    });
}

/// a GREEN repair that still reports the gap closes nothing, and the budget still stops (Codex 2026-09-12 V#3)
#[test]
fn a_green_repair_that_still_reports_the_gap_closes_nothing_and_the_budget_still_stops() {
    case(async |h| {
        // A milestone can go green and carry a fresh capability gap of its own,
        // and reconciliation treated every green repair as closure — so the
        // repair reconciled the very gap it was reporting, both marks vanished,
        // and the campaign delivered with the work never done.
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        h.settle(&format!("{NO_AUDIO_GAP}\n\nsprint A done"));
        h.submitted(2).await;
        h.settle("sprint B done");
        h.submitted(3).await;
        h.settle("integrated, all 42 tests pass");
        h.submitted(4).await;

        // Every repair reports SUCCESS and reports the missing tool in the same
        // breath — the exact shape that erased both marks.
        for _ in 0..40 {
            if !executing(h, &id) {
                break;
            }
            let live = h.stored(&id);
            let current = &live.milestones[live.current_milestone as usize];
            let before = h.tasks.submitted();
            if current.spec.id.starts_with("mcov") {
                h.settle(&format!(
                    "{NO_AUDIO_GAP}\n\ndid what I could, all 42 tests pass"
                ));
            } else {
                h.settle("the proofs are green");
            }
            moved(h, &id, before).await;
        }

        let end = h.stored(&id);
        assert_ne!(end.state, CampaignState::Done);
        assert_eq!(gap_sprints(h, &id, "unity_generate_audio"), 2);
        let error = text_of(end.last_error.as_ref());
        assert!(
            error.contains("unity_generate_audio") || error.contains("no sprint closed"),
            "{error}"
        );
        // The mark on the sprint that reported it is still there: nothing proved
        // the work.
        assert!(has_gap(
            end.milestones[0].evidence.capability_gap.as_ref(),
            "unity_generate_audio"
        ));
    });
}

/// the capability gap survives a long report (Codex 2026-09-12 S#10)
#[test]
fn the_capability_gap_survives_a_long_report() {
    case(async |h| {
        // The gap is reported at the TOP of a node's output and the milestone
        // keeps the last 500 characters, so a long report pushed it out of the
        // excerpt and the delivery gate found nothing to block on.
        let id = reach_final_sprint(h, "# GDD").await;
        h.settle(&format!(
            "{NO_SCENE_TOOL}That work is NOT done.\n\n{}\nintegrated, all 42 tests pass",
            "x".repeat(2_000)
        ));

        wait_for("a fourth milestone", || h.stored(&id).milestones.len() > 3).await;

        let after = h.stored(&id);
        assert!(
            !text_of(after.milestones[2].evidence.result_excerpt.as_ref())
                .contains("EVIDENCE UNAVAILABLE")
        );
        assert!(has_gap(
            after.milestones[2].evidence.capability_gap.as_ref(),
            "unity_create_scene"
        ));
        assert_ne!(after.state, CampaignState::Done);
        assert!(gap_sprints(h, &id, "unity_create_scene") > 0);
    });
}

/// a sprint with no tool for part of its work blocks delivery (Codex 2026-09-12 R#1)
#[test]
fn a_sprint_with_no_tool_for_part_of_its_work_blocks_delivery() {
    case(async |h| {
        // Measured live 2026-09-12: the Unity Editor was down, unity_create_scene
        // was hidden, and the node reported the gap. Delivery may not step over a
        // piece of work nothing in the run could even attempt.
        let id = reach_final_sprint(h, "# GDD").await;
        h.settle(&format!(
            "{NO_SCENE_TOOL}That work is NOT done and nothing in this report should be read as proof of it.\n\nintegrated, all 42 tests pass"
        ));

        wait_for("a fourth milestone", || h.stored(&id).milestones.len() > 3).await;

        let after = h.stored(&id);
        assert_ne!(after.state, CampaignState::Done);
        // The work nothing could attempt is SCHEDULED, not marked forever: a
        // sprint carries it, and delivery waits for that sprint.
        let gap_sprint = after
            .milestones
            .iter()
            .find(|m| has_gap(m.spec.coverage_gap.as_ref(), "unity_create_scene"))
            .unwrap();
        // Scheduled, and possibly already picked up — either way delivery waits
        // for it. (CI caught this as "running" where the local run saw "pending".)
        assert!(matches!(
            gap_sprint.status,
            MilestoneStatus::Pending | MilestoneStatus::Running
        ));
    });
}

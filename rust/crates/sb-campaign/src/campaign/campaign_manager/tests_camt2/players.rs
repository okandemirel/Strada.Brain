//! Lines 5896-6744: the art gate, the envelope's lock, the player run's request, and every
//! target the build produced.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::model::{
    CampaignState, MilestoneStatus, PlayerRun, VerifiedSessions,
};
use sb_acceptance::campaign::types::{PlayerBuildEvidence, PlaythroughEvidence};
use sb_contracts::AppError;
use sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec;

use super::receipts::digest;
use super::support::*;
use crate::campaign::campaign_manager::delivery::PLACEHOLDER_ART_STAND_IN;
use crate::campaign::campaign_manager::manager::{
    BuildPlayer, CampaignManagerOptions, PlayerFailure, RunPlayer,
};
use crate::campaign::campaign_manager::player_verification::{unmeasurable_proof, unrunnable_here};
use crate::campaign::campaign_manager::scope_service::CompileVerdict;
use crate::campaign::campaign_manager::settle::classify::{
    has_unmeasurable_proof, proofs_span_two_revisions,
};

const PASSES: &str = "integrated, all 42 tests pass";

#[test]
fn bounces_a_remediation_sprint_once_when_the_placeholder_art_count_did_not_drop_then_accepts_a_drop()
 {
    case(async |fx| {
        fx.fresh("campaigns-art-gate.db");
        let planner = Planner::new()
            .audits(&["Blossom sprites: the flowering stage has no sprite sheet"]);
        PLACEHOLDER_ART_STAND_IN.set(Some((100.0, 95.0)));
        fx.start(fx.gated_options(planner));

        let id = fx.start_gdd("# GDD text", Some("docs/Game_GDD.md"));
        fx.wait_submitted(1).await;
        fx.settle("sprint A done");
        fx.wait_submitted(2).await;
        fx.settle("sprint B done");
        fx.wait_submitted(3).await;
        fx.settle("final report");
        fx.wait_submitted(4).await; // mcov1, baseline 95/100 recorded

        // The art is unchanged. Earlier one-shot gates may bounce first.
        for _ in 0..3 {
            if fx.get(&id).milestones.last().unwrap().budgets.art_bounced == Some(true) {
                break;
            }
            let before = fx.submitted();
            fx.settle("blossom sprites implemented and verified");
            wait!(fx.submitted() > before);
        }
        let all = fx.get(&id).milestones.clone();
        let bounced = all.last().unwrap();
        assert_eq!(bounced.budgets.art_bounced, Some(true));
        let start = bounced.evidence.placeholder_art_at_start.as_ref().unwrap();
        assert_eq!((start.sprites, start.placeholders), (100.0, 95.0));
        // Every milestone carries the count it started from.
        assert!(
            all.iter()
                .all(|m| m.evidence.placeholder_art_at_start.is_some())
        );
        let prompt = fx.tasks().last_prompt();
        assert!(prompt.contains("ART NOT PRODUCED: when this sprint began, 95 of 100"));
        assert!(prompt.contains("unity_generate_sprite"));
        assert!(prompt.contains("SAME name and the SAME path as the placeholder"));
        assert_eq!(bounced.budgets.attempts, 1.0); // a bounce is not a spent attempt

        // Eight real sprites added under new names; placeholders untouched.
        PLACEHOLDER_ART_STAND_IN.set(Some((103.0, 95.0)));
        let mcov1 = || {
            let stored = fx.get(&id);
            let found = stored.milestones.iter().find(|m| m.spec.id == "mcov1");
            found.unwrap().status
        };
        for _ in 0..3 {
            if mcov1() != MilestoneStatus::Running {
                break;
            }
            let before = fx.submitted();
            fx.settle("blossom sprites drawn with the local model and bound");
            wait!(mcov1() != MilestoneStatus::Running || fx.submitted() > before);
        }
        assert_eq!(mcov1(), MilestoneStatus::Green);
        assert_eq!(fx.tasks().prompts_holding("ART NOT PRODUCED"), 1);
        PLACEHOLDER_ART_STAND_IN.set(None);
    });
}

fn unmeasurable(message: &str) -> bool {
    unmeasurable_proof(js(message).units()).unwrap()
}

fn any_unmeasurable(proofs: &[&str]) -> bool {
    let proofs: Vec<_> = proofs.iter().map(|p| js(p)).collect();
    has_unmeasurable_proof(&proofs).unwrap()
}

#[test]
fn a_game_defect_that_merely_sounds_like_missing_tooling_still_revives_only_the_campaigns_own_tooling_wording_stops_the_loop()
 {
    assert!(unmeasurable(
        "the compile check did not run: no compile verifier is configured"
    ));
    assert!(unmeasurable("no test verifier is configured"));
    // A suite nobody ran is missing work, not missing tooling.
    assert!(!unmeasurable("no test run was observed"));
    assert!(unmeasurable(
        "the player build did not run: unity_build_player is not registered"
    ));
    // A game defect, whatever words it uses.
    assert!(!unmeasurable(
        "play-through: IPlaythroughDriver is not registered in the service container"
    ));
    assert!(!unmeasurable("the project does not compile (12 error(s))"));
    assert!(!unmeasurable(
        "inside the built player: session 1 never ended"
    ));
    assert!(unmeasurable(
        "a sprint could not do part of its work — no tool for it in this run: unity_create_scene (the Unity bridge is not connected)"
    ));
    // Any unmeasurable proof counts.
    assert!(any_unmeasurable(&[
        "no test verifier is configured",
        "the project does not compile (3 error(s))"
    ]));
    assert!(!any_unmeasurable(&[
        "no test run was observed",
        "the project does not compile (3 error(s))"
    ]));
    assert!(!any_unmeasurable(&[
        "the project does not compile (3 error(s))"
    ]));
    assert!(!any_unmeasurable(&[]));
}

#[test]
fn the_envelope_does_not_commit_without_the_project_write_lock() {
    case(async |fx| {
        let repo = join(&[&fx.dir.path(), "envelope-lock"]);
        mkdirs(&repo);
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &[
                "-c",
                "user.email=a@b",
                "-c",
                "user.name=t",
                "commit",
                "-qm",
                "first",
                "--allow-empty",
            ],
        );
        write(&join(&[&repo, "work.cs"]), "the sprint's work");
        let held = join(&[&repo, ".strada", "locks", "project-write.lock"]);
        mkdirs(&held);
        let owner = format!(
            r#"{{"pid":{},"host":"{}","token":"someone-else","at":"{}"}}"#,
            std::process::id(),
            sb_log::node_process::host_name(),
            iso(now())
        );
        write(&join(&[&held, "owner"]), &owner);

        let mut options = fx.options(Planner::new());
        options.project_root = repo.clone();
        options.project_lock_timeout_ms = Some(50.0);
        let manager = fx.build(options);
        let mut row = campaign("c1", "chat", &repo);
        row.milestones = vec![milestone("m1", "t", "p", MilestoneStatus::Running, 1.0)];
        let note = manager
            .commit_milestone_work(&cell(row), "m1")
            .await
            .unwrap();

        assert!(text(&note).contains("SKIPPED"), "{}", text(&note));
        // Nothing was committed: the tree still holds the sprint's work.
        assert!(git(&repo, &["status", "--porcelain"]).contains("work.cs"));
        assert_eq!(git(&repo, &["log", "--oneline"]).trim().lines().count(), 1);
    });
}

#[test]
fn proofs_that_span_two_revisions_are_not_a_verdict() {
    let (a, b) = ("a".repeat(40), "b".repeat(40));
    assert!(proofs_span_two_revisions(&a, &b));
    assert!(!proofs_span_two_revisions(&a, &a));
    // A project that is not a git tree is measured exactly as before.
    assert!(!proofs_span_two_revisions("", &b));
    assert!(!proofs_span_two_revisions(&a, ""));
    assert!(!proofs_span_two_revisions("", ""));
}

#[test]
fn only_a_host_incapability_exempts_the_player_run_a_broken_bundle_still_blocks() {
    let here = |message: &str| unrunnable_here(js(message).units()).unwrap();
    assert!(here("exec format error"));
    assert!(here("unsupported artifact on this host"));
    assert!(here("requires a device"));
    // A corrupt build is not a host limitation.
    assert!(!here("Cannot run player: Game_Data is missing"));
    assert!(!here("the player crashed on launch"));
    // …and neither is our own missing tool.
    assert!(!here("no player runner is configured"));
    assert!(unmeasurable("no player runner is configured"));
    // A host that cannot run the artifact does not exempt the proof either.
    assert!(unmeasurable(
        "the built player was never run on a machine that can run it: exec format error"
    ));
}

/// The managers these cases build: the timed one with the suite, a green compile and a
/// resume delay of 20 ms.
fn lane(fx: &Fx, run: RunPlayer) -> CampaignManagerOptions {
    let mut options = fx.timed_options(Planner::new());
    options.delivery_resume_delay_ms = Some(20.0);
    options.run_playmode_suite = Some(fx.suite_runner());
    *fx.compile_verdict.borrow_mut() = CompileVerdict {
        ok: true,
        ran: true,
        errors: Some(0.0),
        detail: None,
        receipt: None,
        refused: None,
    };
    options.verify_compile = Some(fx.compiler());
    options.build_player = Some(fx.builder());
    options.run_player = Some(run);
    options
}

fn failed(message: &str) -> PlayerFailure {
    PlayerFailure::from(AppError::new(message))
}

/// A player: `play` gets the project root, the artifact and the request, and what it
/// returns is the error the run throws after that.
fn player(
    play: impl Fn(&str, &str, Option<PlayerRunSpec>) -> Option<String> + 'static,
) -> RunPlayer {
    Rc::new(move |root, artifact, spec, _| {
        let thrown = play(&root, &text(&artifact), spec);
        Box::pin(async move {
            match thrown {
                Some(message) => Err(failed(&message)),
                None => Ok(None),
            }
        })
    })
}

fn green_player() -> RunPlayer {
    player(|root, _, _| {
        write_player_verdict(root, true, &[]);
        None
    })
}

async fn to_the_proofs(fx: &Fx, gdd: &str) -> String {
    let id = fx.start_gdd(gdd, Some("docs/Game_GDD.md"));
    fx.wait_submitted(1).await;
    fx.settle("sprint A done");
    fx.wait_submitted(2).await;
    fx.settle("sprint B done");
    fx.wait_submitted(3).await;
    id
}

async fn drive_to_the_end(fx: &Fx, id: &str, result: &str) {
    for _ in 0..12 {
        if fx.state(id) != CampaignState::Executing {
            break;
        }
        let before = fx.submitted();
        fx.settle(result);
        wait!(fx.submitted() > before || fx.state(id) != CampaignState::Executing);
    }
}

fn last_error(fx: &Fx, id: &str) -> String {
    fx.get(id).last_error.as_ref().map(text).unwrap_or_default()
}

fn runs_of(fx: &Fx, id: &str) -> Vec<PlayerRun> {
    let stored = fx.get(id);
    let runs = stored.milestones[2].evidence.player_runs_by_target.clone();
    runs.unwrap_or_default()
}

#[test]
fn the_player_run_is_allowed_what_the_document_asks_for() {
    case(async |fx| {
        fx.fresh("campaigns-run-spec.db");
        let specs: Rc<RefCell<Vec<Option<PlayerRunSpec>>>> = Rc::default();
        let into = specs.clone();
        fx.start(lane(
            &fx,
            player(move |root, _, spec| {
                into.borrow_mut().push(spec);
                write_player_verdict(root, true, &[]);
                None
            }),
        ));
        let gdd = "# GDD\n\nThe game ships 3 levels. A round lasts 60-90 seconds. It loads in under 4 seconds. Up to 40 taps per session.";
        to_the_proofs(&fx, gdd).await;
        fx.settle(PASSES);
        wait!(!specs.borrow().is_empty());

        let first = specs.borrow()[0].clone().unwrap();
        // 90 s with headroom, the boot budget never below the tool's own 30 s, and the
        // unknown catalogue discovered with one session.
        assert_eq!(first.deadline_seconds, Some(150.0));
        assert_eq!(first.boot_deadline_seconds, Some(30.0));
        assert_eq!(first.sessions.as_deref(), Some("1"));
        assert_eq!(first.outcome_required, None);
        assert_eq!(first.max_actions, Some(75.0));

        let spec_of = |row| {
            let manager = fx.manager();
            manager.player_run_spec(Some(&cell(row)), None).unwrap()
        };
        let row_of = |gdd: &str| {
            let mut row = campaign("c_spec", "chat", &fx.root);
            row.gdd_text = Some(js(gdd));
            row
        };
        // A document that states a win condition does ask for an outcome.
        let with_win = spec_of(row_of(
            "# GDD\n\nWin condition: harvest every tree. A round lasts 60-90 seconds.",
        ));
        assert_eq!(with_win.outcome_required, Some(true));

        // Only a catalogue a run reported changes the request.
        let runs_row = |gdd: &str, runs: &[(bool, Option<f64>)]| {
            let mut row = row_of(gdd);
            row.milestones = runs
                .iter()
                .enumerate()
                .map(|(i, (found, count))| {
                    let mut m =
                        milestone(&format!("m{i}"), "t", "p", MilestoneStatus::Green, 1.0);
                    m.evidence.player_playthrough = Some(PlaythroughEvidence {
                        found: *found,
                        ok: Some(true),
                        session_count: *count,
                        ..PlaythroughEvidence::default()
                    });
                    m
                })
                .collect();
            row
        };
        let asked_for = |count: Option<f64>| {
            let runs: Vec<(bool, Option<f64>)> =
                count.map(|c| vec![(true, Some(c))]).unwrap_or_default();
            spec_of(runs_row(gdd, &runs)).sessions.unwrap()
        };
        assert_eq!(asked_for(None), "1");
        assert_eq!(asked_for(Some(3.0)), "1-3");
        assert_eq!(asked_for(Some(12.0)), "1-12");
        assert_eq!(asked_for(Some(13.0)), "1-12");
        assert_eq!(asked_for(Some(517.0)), "1-12");

        // Long rounds fit fewer sessions in one run.
        let long_rounds = spec_of(row_of(
            "# G\nThe game ships 517 levels. Each round lasts 260 seconds.",
        ));
        assert_eq!(long_rounds.deadline_seconds, Some(405.0));
        assert_eq!(long_rounds.sessions.as_deref(), Some("1"));
        // …and never more levels than the game has.
        let four = spec_of(runs_row(
            "# G\nThe game ships 4 levels. Each round lasts 260 seconds.",
            &[(true, Some(4.0))],
        ));
        assert_eq!(four.sessions.as_deref(), Some("1-4"));

        // The next sessions nobody has played yet, on this build.
        let artifact = fx.path(&["Builds", "cursor", "Game.app"]);
        mkdirs(&fx.path(&["Builds", "cursor"]));
        write(&artifact, "the bytes that were built");
        let digest = digest(&artifact);
        let cursor_for = |verified: Option<(String, Vec<u32>)>| {
            let mut row = runs_row(gdd, &[(true, Some(13.0))]);
            row.milestones[0].evidence.build_verdict = Some(PlayerBuildEvidence {
                ran: true,
                ok: Some(true),
                artifact_path: Some(js(&artifact)),
                ..PlayerBuildEvidence::default()
            });
            row.delivery.verified_sessions = verified.map(|(artifact, indices)| VerifiedSessions {
                artifact,
                indices: indices.into_iter().map(f64::from).collect(),
                by_artifact: None,
                catalogue_by_artifact: None,
                perf_by_artifact: None,
            });
            spec_of(row).sessions.unwrap()
        };
        let twelve: Vec<u32> = (1..=12).collect();
        assert_eq!(cursor_for(None), "1-12");
        assert_eq!(cursor_for(Some((digest.clone(), twelve.clone()))), "13");
        assert_eq!(
            cursor_for(Some((digest.clone(), vec![1, 3]))),
            "2,4,5,6,7,8,9,10,11,12,13"
        );
        // Coverage of another artifact is not coverage of this one.
        assert_eq!(cursor_for(Some(("f".repeat(64), twelve))), "1-12");
        assert_eq!(cursor_for(Some((digest, (1..=13).collect()))), "1-12");

        // The latest measurement that reports a catalogue is the one that counts.
        let asked = |runs: &[(bool, Option<f64>)]| spec_of(runs_row(gdd, runs)).sessions.unwrap();
        assert_eq!(asked(&[(true, Some(13.0)), (true, Some(0.0))]), "1-12");
        assert_eq!(asked(&[(true, Some(3.0)), (true, Some(13.0))]), "1-12");
        assert_eq!(asked(&[(true, Some(13.0)), (true, Some(3.0))]), "1-3");
        assert_eq!(asked(&[(false, Some(13.0))]), "1");
        assert_eq!(asked(&[(true, None)]), "1");
    });
}

fn verdict_path(fx: &Fx) -> String {
    fx.path(&[
        "Recordings",
        "player-playthrough",
        "playthrough-verdict.json",
    ])
}

#[test]
fn a_verdict_file_that_cannot_be_cleared_stops_the_run_rather_than_measuring_the_old_one() {
    case(async |fx| {
        fx.fresh("campaigns-unclearable.db");
        fx.start(lane(&fx, fx.player()));
        fx.player_verdict_on_run
            .borrow_mut()
            .replace((true, Vec::new()));
        // The verdict path is a directory: it cannot be removed as a file.
        mkdirs(&verdict_path(&fx));

        let id = to_the_proofs(&fx, "# GDD\n\nRelease on macOS. The game ships 3 levels.").await;
        fx.settle(PASSES);
        drive_to_the_end(&fx, &id, PASSES).await;
        assert_eq!(fx.player_runs.borrow().len(), 0);
        assert_ne!(fx.state(&id), CampaignState::Done);
        assert!(last_error(&fx, &id).contains("the player was not run"));
        remove_tree(&verdict_path(&fx));
    });
}

/// A builder of two targets: `linux` and everything else.
fn two_targets(linux: &'static str, windows: &'static str) -> BuildPlayer {
    Rc::new(move |_, target, _| {
        let is_linux = target.as_deref() == Some("linux");
        let (name, artifact) = if is_linux {
            ("StandaloneLinux64", linux)
        } else {
            ("StandaloneWindows64", windows)
        };
        let built = PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            target: Some(js(name)),
            artifact_path: Some(js(artifact)),
            size_bytes: Some(70_000_000.0),
            duration_ms: Some(90_000.0),
            scenes: Some(2.0),
            ..PlayerBuildEvidence::default()
        };
        Box::pin(async move { Ok(built) })
    })
}

const LINUX: &str = "/tmp/Builds/Linux/Game.x86_64";
const WINDOWS: &str = "/tmp/Builds/Windows/Game.exe";

#[test]
fn the_gdds_numbers_are_held_against_every_target_that_ran() {
    case(async |fx| {
        fx.fresh("campaigns-per-target-fps.db");
        // Both players play to a clean outcome; the Linux one runs at 10 fps.
        let mut options = lane(
            &fx,
            player(|root, artifact, _| {
                let fps = if artifact.contains("Linux") { 10 } else { 60 };
                let perf = format!(
                    r#"{{"perf":{{"medium":"player","bootSeconds":1.1,"playSeconds":10,"playFrames":600,"avgFps":{fps},"worstFrameMs":40}}}}"#
                );
                write_player_verdict(root, true, &extra(&perf));
                None
            }),
        );
        options.build_player = Some(two_targets(LINUX, WINDOWS));
        fx.start(options);
        let gdd = "# GDD\n\nRelease on Windows and Linux. Target 60 fps. The game ships 3 levels.";
        let id = to_the_proofs(&fx, gdd).await;
        fx.settle(PASSES);
        drive_to_the_end(&fx, &id, PASSES).await;

        assert_ne!(fx.state(&id), CampaignState::Done);
        let error = last_error(&fx, &id);
        assert!(error.contains("in the built player for"), "{error}");
        assert!(error.contains("frame rate"));
        // The secondary's own evidence is kept.
        let runs = runs_of(&fx, &id);
        let perf = runs[1].evidence.as_ref().unwrap().perf.as_ref().unwrap();
        assert_eq!(perf.avg_fps, Some(10.0));
    });
}

#[test]
fn two_targets_cannot_own_one_artifact() {
    case(async |fx| {
        fx.fresh("campaigns-shared-artifact.db");
        let mut options = lane(&fx, fx.player());
        fx.player_verdict_on_run
            .borrow_mut()
            .replace((true, Vec::new()));
        // Both targets report the same artifact path.
        options.build_player = Some(two_targets(
            "/tmp/Builds/shared/Game",
            "/tmp/Builds/shared/Game",
        ));
        fx.start(options);
        let id = to_the_proofs(
            &fx,
            "# GDD\n\nRelease on Windows and Linux. The game ships 3 levels.",
        )
        .await;
        fx.settle(PASSES);

        wait!(!fx.player_runs.borrow().is_empty());
        // One product, one run, and the second target counts as unbuilt.
        assert_eq!(fx.player_runs.borrow().len(), 1);
        wait!(
            fx.get(&id).milestones[2]
                .evidence
                .build_verdict
                .as_ref()
                .and_then(|b| b.unbuilt_targets.clone())
                .is_some_and(|t| t.contains(&js("linux")))
        );
        assert_ne!(fx.state(&id), CampaignState::Done);
    });
}

#[test]
fn a_per_target_result_from_a_previous_round_does_not_survive_a_round_without_it() {
    case(async |fx| {
        fx.fresh("campaigns-stale-targets.db");
        fx.start(lane(&fx, fx.player()));
        fx.player_verdict_on_run
            .borrow_mut()
            .replace((true, Vec::new()));
        let id = to_the_proofs(&fx, "# GDD\n\nRelease on macOS. The game ships 3 levels.").await;

        let mut seeded = fx.get(&id);
        seeded.campaign.milestones[2].evidence.player_runs_by_target = Some(vec![PlayerRun {
            target: Some(js("a target that is gone")),
            artifact_path: None,
            ok: false,
            detail: js("stale"),
            evidence: None,
        }]);
        fx.save(&seeded);

        fx.settle(PASSES);
        wait!(!fx.player_runs.borrow().is_empty());
        wait!(
            fx.get(&id).milestones[2]
                .evidence
                .player_runs_by_target
                .is_none()
        );
    });
}

#[test]
fn a_duration_table_is_an_allowance_too() {
    case(async |fx| {
        fx.fresh("campaigns-run-floor.db");
        let specs: Rc<RefCell<Vec<Option<PlayerRunSpec>>>> = Rc::default();
        let into = specs.clone();
        fx.start(lane(
            &fx,
            player(move |root, _, spec| {
                into.borrow_mut().push(spec);
                write_player_verdict(root, true, &[]);
                None
            }),
        ));
        // The durations in a label/value table.
        let gdd = [
            "# GDD",
            "",
            "The game ships 3 levels.",
            "",
            "Season timing",
            "Round length",
            "about 5 min, and up to 8 min when a storm arrives",
        ]
        .join("\n");
        let id = to_the_proofs(&fx, &gdd).await;
        fx.settle(PASSES);

        wait!(!specs.borrow().is_empty());
        // 480 s with the same headroom every allowance gets.
        let first = specs.borrow()[0].clone().unwrap();
        assert_eq!(first.deadline_seconds, Some(735.0));
        assert_eq!(fx.get(&id).id, id);
    });
}

/// One completed session out of a catalogue of one.
fn one_session() -> Vec<(String, sb_js::json::Value)> {
    extra(
        r#"{"record":{"medium":"player","scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"Won","reachedOutcome":true,"sessionCount":1,"sessions":[{"index":1,"observedIndex":1,"identityVerified":true,"identitySource":"start-acceptance","actions":12,"outcome":"Won","reachedOutcome":true}]}}"#,
    )
}

fn build_of(target: &str, artifact: &str, size: f64) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some(js(target)),
        artifact_path: Some(js(artifact)),
        size_bytes: Some(size),
        duration_ms: Some(1.0),
        scenes: Some(1.0),
        ..PlayerBuildEvidence::default()
    }
}

#[test]
fn a_run_that_wrote_a_green_verdict_and_then_failed_is_a_missing_proof_not_a_pass() {
    case(async |fx| {
        let throw_after_write = Rc::new(Cell::new(false));
        let throws = throw_after_write.clone();
        let mut options = fx.options(Planner::new());
        options.run_player = Some(player(move |root, _, _| {
            write_player_verdict(root, true, &one_session());
            throws
                .get()
                .then(|| "the player adapter timed out after 30000ms".to_owned())
        }));
        let manager = fx.build(options);
        let artifact = fx.path(&["Builds", "Game.x86_64"]);
        mkdirs(&fx.path(&["Builds"]));
        write(&artifact, "binary");
        let build = build_of("StandaloneLinux64", &artifact, 6.0);
        let row = cell(campaign("c_green_then_throw", "chat", &fx.root));
        let verified = || row.with(|c| c.delivery.verified_sessions.clone());

        // Guard: the same green file from a run that finished is a pass.
        let honest = manager
            .measure_player_run(Some(&row), "m_honest", &build)
            .await
            .unwrap();
        assert!(honest.verdict.found);
        assert_eq!(honest.verdict.ok, Some(true));
        assert!(verified().is_some());

        throw_after_write.set(true);
        row.with(|c| c.delivery.verified_sessions = None);
        let after = manager
            .measure_player_run(Some(&row), "m_green_then_throw", &build)
            .await
            .unwrap();
        assert!(!after.verdict.found);
        let missing = text(after.missing_runner.as_ref().unwrap());
        assert!(missing.contains("reported failure after writing a passing verdict"));
        assert!(missing.contains("timed out"));
        // …and the coverage did not learn from it.
        assert_eq!(verified(), None);
    });
}

#[test]
fn a_red_verdict_after_a_reported_failure_does_not_feed_the_coverage_and_a_foreign_host_failure_keeps_its_classification()
 {
    case(async |fx| {
        let verdict_ok = Rc::new(Cell::new(false));
        let fail_with = Rc::new(RefCell::new(
            "the player adapter timed out after 30000ms".to_owned(),
        ));
        let (ok, fail) = (verdict_ok.clone(), fail_with.clone());
        let mut options = fx.options(Planner::new());
        options.run_player = Some(player(move |root, _, _| {
            write_player_verdict(root, ok.get(), &one_session());
            Some(fail.borrow().clone())
        }));
        let manager = fx.build(options);
        let artifact = fx.path(&["Builds", "Game2.x86_64"]);
        mkdirs(&fx.path(&["Builds"]));
        write(&artifact, "binary2");
        let row = cell(campaign("c_red_then_throw", "chat", &fx.root));
        let verified = || row.with(|c| c.delivery.verified_sessions.clone());

        // A red verdict with a completed session, then the wrapper fails: the red stays
        // red, and the session is not remembered.
        let build = build_of("StandaloneLinux64", &artifact, 7.0);
        let red = manager
            .measure_player_run(Some(&row), "m_red_then_throw", &build)
            .await
            .unwrap();
        assert!(red.verdict.found);
        assert_eq!(red.verdict.ok, Some(false));
        assert_eq!(verified(), None);

        // A green file and "not a player this machine can run" on a foreign artifact is
        // this host's limit, not missing work.
        verdict_ok.set(true);
        *fail_with.borrow_mut() =
            "Game.apk is not a player this machine can run — nothing was played".to_owned();
        let apk = fx.path(&["Builds", "Game.apk"]);
        write(&apk, "apk-bytes");
        let build = build_of("Android", &apk, 7.0);
        let foreign = manager
            .measure_player_run(Some(&row), "m_apk_green", &build)
            .await
            .unwrap();
        assert!(!foreign.verdict.found);
        let unrunnable = text(foreign.unrunnable_here.as_ref().unwrap());
        assert!(unrunnable.contains("not a player this machine can run"));
        assert_eq!(foreign.missing_runner, None);
        assert_eq!(verified(), None);
    });
}

#[test]
fn and_a_secondary_target_that_wrote_green_and_then_failed_is_not_ok_either() {
    case(async |fx| {
        fx.fresh("campaigns-secondary-green-throw.db");
        // Both write a green verdict; the Linux wrapper then fails.
        let mut options = lane(
            &fx,
            player(|root, artifact, _| {
                write_player_verdict(root, true, &[]);
                artifact
                    .contains("Linux")
                    .then(|| "transport closed before the run acknowledged".to_owned())
            }),
        );
        options.build_player = Some(two_targets(LINUX, WINDOWS));
        fx.start(options);
        let id = to_the_proofs(
            &fx,
            "# GDD\n\nRelease on Windows and Linux. The game ships 3 levels.",
        )
        .await;
        fx.settle(PASSES);
        wait!(runs_of(&fx, &id).len() == 2);
        let runs = runs_of(&fx, &id);
        assert!(runs[0].ok);
        assert!(!runs[1].ok);
        assert!(text(&runs[1].detail).contains("reported failure after writing a passing verdict"));
    });
}

#[test]
fn every_target_the_build_produced_is_played_not_just_the_first() {
    case(async |fx| {
        fx.fresh("campaigns-two-targets.db");
        let played: Rc<RefCell<Vec<String>>> = Rc::default();
        let into = played.clone();
        // The Windows player plays; the Linux one dies at launch.
        let mut options = lane(
            &fx,
            player(move |root, artifact, _| {
                into.borrow_mut().push(artifact.to_owned());
                if artifact.contains("Linux") {
                    return Some("the player exited immediately with code 139".to_owned());
                }
                write_player_verdict(root, true, &[]);
                None
            }),
        );
        options.build_player = Some(two_targets(LINUX, WINDOWS));
        fx.start(options);
        let gdd = "# GDD\n\nRelease on Windows and Linux. The game ships 3 levels.";
        let id = to_the_proofs(&fx, gdd).await;
        fx.settle(PASSES);

        wait!(played.borrow().len() > 1);
        assert!(played.borrow().iter().any(|p| p.contains("Windows")));
        assert!(played.borrow().iter().any(|p| p.contains("Linux")));
        // The second target's failure is recorded per target…
        wait!(runs_of(&fx, &id).len() == 2);
        // …and it keeps the campaign from delivering.
        drive_to_the_end(&fx, &id, "everything is green now").await;
        assert_ne!(fx.state(&id), CampaignState::Done);
        assert!(last_error(&fx, &id).contains("built player for"));
        let runs = runs_of(&fx, &id);
        assert_eq!(runs.len(), 2);
        assert!(runs[0].ok);
        assert!(!runs[1].ok);
        assert!(text(&runs[1].detail).contains("code 139"));
        // One run per artifact in a measurement.
        let first: Vec<String> = played.borrow().iter().take(2).cloned().collect();
        assert_eq!(first.iter().filter(|p| p.contains("Linux")).count(), 1);
        assert_eq!(first.iter().filter(|p| p.contains("Windows")).count(), 1);
    });
}

#[test]
fn a_target_this_machine_cannot_run_is_pending_not_waived() {
    case(async |fx| {
        fx.fresh("campaigns-foreign-host.db");
        // The producer's own refusal, word for word.
        let mut options = lane(
            &fx,
            player(|_, _, _| {
                Some(
                    "Error: /tmp/Builds/Android/Game.apk is not a player this machine can run (an .apk, WebGL folder or missing executable) — nothing was played."
                        .to_owned(),
                )
            }),
        );
        // An .apk on this machine: built, and not executable here.
        *fx.build_verdict.borrow_mut() = PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            target: Some(js("Android")),
            artifact_path: Some(js("/tmp/Builds/Android/Game.apk")),
            size_bytes: Some(60_000_000.0),
            duration_ms: Some(90_000.0),
            scenes: Some(2.0),
            ..PlayerBuildEvidence::default()
        };
        options.build_player = Some(fx.builder());
        fx.start(options);
        let id = to_the_proofs(&fx, "# GDD").await;

        for _ in 0..12 {
            let stored = fx.get(&id);
            if stored.state != CampaignState::Executing {
                break;
            }
            let task = stored.milestones[2].evidence.task_id.clone().unwrap();
            fx.tasks().set_verification(
                &task,
                "PlayMode verification passed: 42 of 42 tests passed (unfiltered — the whole PlayMode suite)",
                true,
            );
            fx.tasks().emit("task:completed", &task, "green, shipping");
            // The gate answered.
            wait!(
                fx.state(&id) != CampaignState::Executing
                    || fx.task_of(&id, 2).as_deref() != Some(task.as_str())
            );
        }

        assert_ne!(fx.state(&id), CampaignState::Done);
        // The row is saved before the report leaves: wait for the report itself.
        wait!(
            fx.messages_text("\n")
                .contains("never run on a machine that can run it")
        );
    });
}

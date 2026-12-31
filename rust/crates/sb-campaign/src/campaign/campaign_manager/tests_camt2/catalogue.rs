//! Lines 4653-4830: the catalogue is covered in one gate, per artifact.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::model::{Campaign, MilestoneStatus};
use sb_acceptance::campaign::types::{BuildArtifact, PlayerBuildEvidence, PlaythroughEvidence};
use sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec;

use super::receipts::digest;
use super::support::*;
use crate::campaign::campaign_manager::CampaignCell;
use crate::campaign::campaign_manager::manager::{
    CampaignManager, PlayerFailure, RunAnswer, RunPlayer,
};

/// Each run's artifact and the sessions it was asked for.
type Asked = Rc<RefCell<Vec<(String, Option<String>)>>>;

const GDD: &str = "# GDD\n\nThe game ships 13 levels. You win a level by clearing it.";

fn range(sessions: Option<&str>, catalogue: u32) -> Vec<u32> {
    let sessions = match sessions {
        None | Some("all") => return (1..=catalogue.min(12)).collect(),
        Some(s) => s,
    };
    let mut out = Vec::new();
    for part in sessions.split(',') {
        let part = part.trim();
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) else {
            continue;
        };
        out.extend(a..=b);
    }
    out
}

/// `record(indices, catalogue)`, as the members of an object.
fn record(indices: &[u32], catalogue: u32) -> String {
    let sessions: Vec<String> = indices
        .iter()
        .map(|i| {
            format!(
                r#"{{"index":{i},"requestedIndex":{i},"identityVerified":true,"identitySource":"start-acceptance","outcome":"Won","reachedOutcome":true,"actions":12,"seconds":9}}"#
            )
        })
        .collect();
    format!(
        r#""record":{{"medium":"player","scene":"Entry","session":{},"autoStarted":false,"actions":12,"outcome":"Won","reachedOutcome":true,"sessionCount":{catalogue},"sessions":[{}]}}"#,
        indices.first().copied().unwrap_or(1),
        sessions.join(",")
    )
}

/// A player that writes what `verdict(artifact, sessions)` says and notes what it was asked.
fn runs(
    verdict: impl Fn(&str, Option<&str>) -> (bool, String) + 'static,
    asked: Asked,
) -> RunPlayer {
    Rc::new(move |root, artifact, spec: Option<PlayerRunSpec>, _| {
        let sessions = spec.and_then(|s| s.sessions);
        let artifact = text(&artifact);
        asked
            .borrow_mut()
            .push((artifact.clone(), sessions.clone()));
        let (ok, members) = verdict(&artifact, sessions.as_deref());
        write_player_verdict(&root, ok, &extra(&format!("{{{members}}}")));
        Box::pin(async { Ok::<_, PlayerFailure>(Some(RunAnswer::default())) })
    })
}

fn player_manager(fx: &Fx, run: RunPlayer) -> Rc<CampaignManager> {
    let mut options = fx.options(FakePlanner::auditing(&[]));
    options.run_player = Some(run);
    fx.build(options)
}

fn executing(fx: &Fx, id: &str) -> Campaign {
    let mut c = campaign(id, "chat", &fx.root);
    c.gdd_text = Some(js(GDD));
    c
}

fn built(artifact: &str, others: &[(&str, &str)]) -> PlayerBuildEvidence {
    let artifacts: Vec<BuildArtifact> = others
        .iter()
        .map(|(target, path)| BuildArtifact {
            target: Some(js(target)),
            artifact_path: js(path),
            ios_sdk: None,
        })
        .collect();
    PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some(js("StandaloneOSX")),
        artifact_path: Some(js(artifact)),
        size_bytes: Some(25.0),
        duration_ms: Some(1.0),
        scenes: Some(1.0),
        artifacts: (!artifacts.is_empty()).then_some(artifacts),
        ..PlayerBuildEvidence::default()
    }
}

async fn measure(
    manager: &CampaignManager,
    campaign: &CampaignCell,
    milestone: &str,
    build: &PlayerBuildEvidence,
) -> PlaythroughEvidence {
    let measured = manager
        .measure_player_run(Some(campaign), milestone, build)
        .await
        .unwrap();
    (*measured.verdict).clone()
}

fn covered(manager: &CampaignManager, campaign: &CampaignCell, artifact: &str) -> Vec<f64> {
    manager.verified_sessions_for(Some(campaign), Some(artifact))
}

fn whole() -> Vec<f64> {
    (1..=13).map(f64::from).collect()
}

#[test]
fn a_13_level_game_the_gate_asks_for_session_13_itself_and_the_whole_catalogue_is_covered() {
    case(async |fx| {
        let artifact = fx.path(&["Builds", "gate", "Game.app"]);
        mkdirs(&fx.path(&["Builds", "gate"]));
        write(&artifact, "the bytes that were built");
        let asked: Asked = Rc::default();
        let manager = player_manager(
            &fx,
            runs(
                |_, sessions| (true, record(&range(sessions, 13), 13)),
                asked.clone(),
            ),
        );
        let campaign = cell(executing(&fx, "c_gate13"));
        let build = built(&artifact, &[]);
        let sessions = || -> Vec<Option<String>> {
            let asked = asked.borrow();
            asked.iter().map(|(_, s)| s.clone()).collect()
        };
        let named = |s: &str| Some(s.to_owned());
        let measured = measure(&manager, &campaign, "m_gate", &build).await;
        assert!(measured.found);
        // Discovery with one session, then the rest of the catalogue.
        assert_eq!(sessions(), [named("1"), named("2-13")]);
        assert_eq!(covered(&manager, &campaign, &artifact), whole());
        // A second measurement re-measures rather than looping.
        let mut green = milestone("m_gate", "Delivery", "p", MilestoneStatus::Green, 1.0);
        green.evidence.player_playthrough = Some(PlaythroughEvidence {
            found: true,
            ok: Some(true),
            session_count: Some(13.0),
            ..PlaythroughEvidence::default()
        });
        campaign.with(|c| c.milestones = vec![green]);
        asked.borrow_mut().clear();
        measure(&manager, &campaign, "m_gate2", &build).await;
        assert_eq!(sessions(), [named("1-12")]);
    });
}

#[test]
fn a_red_round_feeds_no_coverage_and_the_claims_see_the_worst_rounds_timing() {
    case(async |fx| {
        let artifact = fx.path(&["Builds", "worst", "Game.app"]);
        mkdirs(&fx.path(&["Builds", "worst"]));
        write(&artifact, "the bytes that were built");
        let red_first = Rc::new(Cell::new(true));
        let slow_first = Rc::new(Cell::new(true));
        let (red, slow) = (red_first.clone(), slow_first.clone());
        let manager = player_manager(
            &fx,
            runs(
                move |_, sessions| {
                    let indices = range(sessions, 13);
                    let first = indices.first() == Some(&1);
                    let (fps, frame) = if slow.get() && first {
                        (10, 200)
                    } else {
                        (60, 40)
                    };
                    let perf = format!(
                        r#""perf":{{"medium":"player","bootSeconds":1.1,"playSeconds":10,"playFrames":600,"avgFps":{fps},"worstFrameMs":{frame}}}"#
                    );
                    (
                        !(red.get() && first),
                        format!("{},{perf}", record(&indices, 13)),
                    )
                },
                Rc::default(),
            ),
        );
        let campaign = cell(executing(&fx, "c_worst"));
        let build = built(&artifact, &[]);
        // Round 1 is red: nothing is remembered, and the gate does not walk on.
        let red = measure(&manager, &campaign, "m_red", &build).await;
        assert_eq!(red.ok, Some(false));
        assert_eq!(covered(&manager, &campaign, &artifact), Vec::<f64>::new());
        // Now green: session 1 at 10 fps, then 2-13 at 60 fps; the claims must see 10.
        red_first.set(false);
        let green = measure(&manager, &campaign, "m_green", &build).await;
        assert_eq!(green.ok, Some(true));
        assert_eq!(covered(&manager, &campaign, &artifact), whole());
        let perf = green.perf.clone().unwrap();
        assert_eq!(perf.avg_fps, Some(10.0));
        assert_eq!(perf.worst_frame_ms, Some(200.0));
        // Every round's sessions survive, and play time is the longest round's.
        let indices: Vec<Option<f64>> = green.sessions.iter().flatten().map(|s| s.index).collect();
        let all: Vec<Option<f64>> = whole().into_iter().map(Some).collect();
        assert_eq!(indices, all);
        assert_eq!(perf.play_seconds, 10.0);
        // The worst timing is remembered against the artifact across gates.
        slow_first.set(false);
        let later = measure(&manager, &campaign, "m_later", &build).await;
        assert_eq!(later.perf.unwrap().avg_fps, Some(10.0));
        let key = digest(&artifact);
        let remembered = campaign.with(|c| {
            let sessions = c.delivery.verified_sessions.as_ref()?;
            let by_artifact = sessions.perf_by_artifact.as_ref()?;
            by_artifact.iter().find(|(k, _)| *k == key)?.1.avg_fps
        });
        assert_eq!(remembered, Some(10.0));
    });
}

fn two_artifacts(fx: &Fx, folder: &str) -> (String, String) {
    mkdirs(&fx.path(&["Builds", folder]));
    let a = fx.path(&["Builds", folder, "GameA.app"]);
    let b = fx.path(&["Builds", folder, "GameB.app"]);
    write(&a, "artifact A");
    write(&b, "artifact B");
    (a, b)
}

#[test]
fn a_secondary_target_walks_its_own_catalogue_and_answers_for_its_own_coverage() {
    case(async |fx| {
        let (a, b) = two_artifacts(&fx, "sec");
        let asked: Asked = Rc::default();
        let manager = player_manager(
            &fx,
            runs(
                |_, sessions| (true, record(&range(sessions, 13), 13)),
                asked.clone(),
            ),
        );
        let mut row = executing(&fx, "c_sec");
        // The port finds the milestone by id on the campaign.
        row.milestones = vec![milestone(
            "m_sec",
            "Delivery",
            "p",
            MilestoneStatus::Running,
            1.0,
        )];
        let campaign = cell(row);
        let build = built(&a, &[("StandaloneOSX", &a), ("StandaloneLinux64", &b)]);
        measure(&manager, &campaign, "m_sec", &build).await;
        let asked_b: Vec<Option<String>> = asked
            .borrow()
            .iter()
            .filter(|(artifact, _)| *artifact == b)
            .map(|(_, s)| s.clone())
            .collect();
        assert_eq!(asked_b, [Some("1".to_owned()), Some("2-13".to_owned())]);
        assert_eq!(covered(&manager, &campaign, &b), whole());
        // The per-target record names the artifact its claims are judged against.
        let named: Vec<Option<String>> = campaign.with(|c| {
            let runs = c.milestones[0].evidence.player_runs_by_target.iter();
            runs.flatten()
                .map(|r| r.artifact_path.as_ref().map(text))
                .collect()
        });
        assert_eq!(named, [Some(a.clone()), Some(b.clone())]);
    });
}

#[test]
fn guard_two_targets_keep_their_own_coverage_the_sessions_one_played_are_not_the_others() {
    case(async |fx| {
        let (a, b) = two_artifacts(&fx, "two");
        let other = b.clone();
        // B only ever manages three levels; A plays whatever it is asked.
        let manager = player_manager(
            &fx,
            runs(
                move |artifact, sessions| {
                    let indices = if artifact == other {
                        vec![1, 2, 3]
                    } else {
                        range(sessions, 13)
                    };
                    (true, record(&indices, 13))
                },
                Rc::default(),
            ),
        );
        let campaign = cell(executing(&fx, "c_two_targets"));
        let build = built(&a, &[("StandaloneOSX", &a), ("StandaloneLinux64", &b)]);
        measure(&manager, &campaign, "m_two", &build).await;
        assert_eq!(covered(&manager, &campaign, &a), whole());
        assert_eq!(covered(&manager, &campaign, &b), [1.0, 2.0, 3.0]);
        let remembered = campaign.with(|c| {
            let sessions = c.delivery.verified_sessions.as_ref()?;
            Some(sessions.by_artifact.as_ref()?.len())
        });
        assert_eq!(remembered, Some(2));
    });
}

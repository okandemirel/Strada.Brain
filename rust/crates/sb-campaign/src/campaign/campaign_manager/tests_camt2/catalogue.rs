//! Lines 4653-4830: the catalogue is covered in one gate, per artifact.

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::model::Campaign;
use sb_acceptance::campaign::types::{BuildArtifact, PlayerBuildEvidence, PlaythroughEvidence};
use sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec;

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

fn two_artifacts(fx: &Fx, folder: &str) -> (String, String) {
    mkdirs(&fx.path(&["Builds", folder]));
    let a = fx.path(&["Builds", folder, "GameA.app"]);
    let b = fx.path(&["Builds", folder, "GameB.app"]);
    write(&a, "artifact A");
    write(&b, "artifact B");
    (a, b)
}

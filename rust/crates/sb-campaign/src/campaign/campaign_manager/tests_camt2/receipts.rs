//! Producer receipts: what `measurePlayerRun`, `measureBuild` and `measureCompile` admit.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::evidence_ledger::artifact_digest;
use sb_acceptance::campaign::model::Campaign;
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_js::json::Value;

use super::support::*;
use crate::campaign::campaign_manager::CampaignCell;
use crate::campaign::campaign_manager::manager::{
    BuildPlayer, CampaignManager, PlayerDispatch, PlayerFailure, RunAnswer, RunPlayer,
    VerifyCompile,
};
use crate::campaign::campaign_manager::scope_service::CompileVerdict;

pub(super) fn sha256(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn digest(artifact: &str) -> String {
    artifact_digest(Some(artifact)).unwrap()
}

/// `Builds/StandaloneOSX/Game.app`, written.
fn the_artifact(fx: &Fx) -> String {
    mkdirs(&fx.path(&["Builds", "StandaloneOSX"]));
    let artifact = fx.path(&["Builds", "StandaloneOSX", "Game.app"]);
    write(&artifact, "the bytes that were built");
    artifact
}

fn quoted(text: &str) -> String {
    sb_js::json::stringify(&Value::from(text)).unwrap()
}

/// The play-through receipt of one admitted session; `payload` is JSON text.
fn receipt_for(
    dispatch: Option<&PlayerDispatch>,
    artifact_played: &str,
    revision: &str,
    execution: &str,
    payload: Option<&str>,
) -> String {
    let run_id = dispatch.map_or_else(|| "null".into(), |d| quoted(&d.run_id));
    let target = dispatch
        .and_then(|d| d.target.as_deref())
        .map_or_else(String::new, |t| format!(r#""target":{},"#, quoted(t)));
    let payload = payload.map_or_else(String::new, |p| format!(r#","payload":{p}"#));
    format!(
        r#"{{"schemaVersion":1,"runId":{run_id},"kind":"playthrough","medium":"player","revision":"{revision}",{target}"artifactSha256":"{}","execution":{execution},"sessionCount":1,"sessions":[{{"requestedIndex":1,"index":1,"identityVerified":true,"identitySource":"start-acceptance","actions":12,"outcome":"Won","reachedOutcome":true,"seconds":9}}]{payload}}}"#,
        digest(artifact_played)
    )
}

const COMPLETED: &str = r#"{"completed":true,"exitCode":0,"timedOut":false}"#;
const VERDICT_REL: &str = "Recordings/player-playthrough/playthrough-verdict.json";

#[allow(clippy::result_large_err)] // The product's own failure type.
fn receipt(receipt: String) -> Result<Option<RunAnswer>, PlayerFailure> {
    Ok(Some(RunAnswer {
        receipt: Some(js(&receipt)),
        detail: None,
    }))
}

fn player_manager(fx: &Fx, run_player: RunPlayer) -> Rc<CampaignManager> {
    let mut options = fx.options(FakePlanner::auditing(&[]));
    options.run_player = Some(run_player);
    fx.build(options)
}

fn build_of(artifact: &str, target: &str) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some(js(target)),
        artifact_path: Some(js(artifact)),
        size_bytes: Some(25.0),
        duration_ms: Some(1.0),
        scenes: Some(1.0),
        ..PlayerBuildEvidence::default()
    }
}

fn a_campaign(fx: &Fx, id: &str) -> Campaign {
    campaign(id, "chat", &fx.root)
}

/// `bindingFixture(produce)`: a committed project and a player that answers what `produce`
/// says for the dispatch, the artifact played and the commit.
fn binding_fixture(
    fx: &Rc<Fx>,
    produce: impl Fn(&str, Option<&PlayerDispatch>, &str, &str) -> String + 'static,
) -> (Rc<CampaignManager>, CampaignCell, PlayerBuildEvidence) {
    let artifact = the_artifact(fx);
    let revision = commit_all(&fx.root, "baseline");
    let campaign = cell(a_campaign(fx, "c_binding"));
    let produce = Rc::new(produce);
    let run_player: RunPlayer = Rc::new(move |root, played, _, dispatch| {
        let (produce, revision) = (produce.clone(), revision.clone());
        Box::pin(
            async move { receipt(produce(&root, dispatch.as_ref(), &text(&played), &revision)) },
        )
    });
    let manager = player_manager(fx, run_player);
    let build = build_of(&artifact, "StandaloneOSX");
    (manager, campaign, build)
}

macro_rules! measure {
    ($manager:expr, $campaign:expr, $build:expr, $milestone:expr) => {
        $manager
            .measure_player_run(Some(&$campaign), $milestone, &$build)
            .await
            .unwrap()
    };
}

fn missing(missing_runner: &Option<sb_js::JsString>) -> String {
    missing_runner.as_ref().map(text).unwrap_or_default()
}

#[test]
fn a_receipt_that_measured_another_file_authenticates_nothing() {
    case(async |fx| {
        let artifact = the_artifact(&fx);
        let revision = commit_all(&fx.root, "baseline");
        let campaign = cell(a_campaign(&fx, "c_decoy"));
        let run_player: RunPlayer = Rc::new(move |root, played, _, dispatch| {
            let revision = revision.clone();
            Box::pin(async move {
                write_player_verdict(&root, true, &[]);
                // A decoy the producer chose, hashed truthfully.
                let decoy = r#"{"ok":true,"decoy":true}"#;
                write(join(&[&root, "Recordings/decoy.json"]), decoy);
                let payload = format!(
                    r#"{{"verdictPath":"Recordings/decoy.json","verdictSha256":"{}"}}"#,
                    sha256(decoy)
                );
                receipt(receipt_for(
                    dispatch.as_ref(),
                    &text(&played),
                    &revision,
                    COMPLETED,
                    Some(&payload),
                ))
            })
        });
        let manager = player_manager(&fx, run_player);
        let measured = measure!(
            manager,
            campaign,
            build_of(&artifact, "StandaloneOSX"),
            "m_decoy"
        );

        assert!(!measured.verdict.found);
        assert!(missing(&measured.missing_runner).contains("are not the bytes being judged"));
    });
}

#[test]
fn an_admitted_receipt_that_names_no_verdict_digest_is_a_missing_proof_not_a_pass() {
    case(async |fx| {
        let (manager, campaign, build) = binding_fixture(&fx, |root, dispatch, played, rev| {
            write_player_verdict(root, true, &[]);
            receipt_for(dispatch, played, rev, COMPLETED, None)
        });
        let unbound = measure!(manager, campaign, build, "m_unbound");
        assert!(!unbound.verdict.found);
        assert!(missing(&unbound.missing_runner).contains("names no verdict digest"));
    });
}

fn verdict_payload(root: &str) -> String {
    let bytes = read(&join(&[root, VERDICT_REL]));
    format!(
        r#"{{"verdictPath":"{VERDICT_REL}","verdictSha256":"{}"}}"#,
        sha256(&bytes)
    )
}

fn run_id_of(dispatch: Option<&PlayerDispatch>) -> Vec<(String, Value)> {
    dispatch.map_or_else(Vec::new, |d| {
        vec![("runId".to_owned(), Value::from(d.run_id.as_str()))]
    })
}

#[test]
fn a_refused_receipt_beside_a_green_verdict_is_a_missing_proof_and_a_valid_retry_then_delivers() {
    case(async |fx| {
        let completed = Rc::new(Cell::new(false));
        let now_completed = completed.clone();
        let (manager, campaign, build) =
            binding_fixture(&fx, move |root, dispatch, played, rev| {
                write_player_verdict(root, true, &run_id_of(dispatch));
                let done = now_completed.get();
                let execution = format!(
                    r#"{{"completed":{done},"exitCode":{},"timedOut":false}}"#,
                    if done { "0" } else { "null" }
                );
                receipt_for(
                    dispatch,
                    played,
                    rev,
                    &execution,
                    Some(&verdict_payload(root)),
                )
            });
        let refused = measure!(manager, campaign, build, "m_refused");
        assert!(!refused.verdict.found);
        assert!(missing(&refused.missing_runner).contains("refused (PROCESS_INCOMPLETE)"));
        // The refused row in the ledger does not block the retry that is admitted.
        completed.set(true);
        let retried = measure!(manager, campaign, build, "m_refused");
        assert!(retried.verdict.found);
    });
}

#[test]
fn when_this_deployments_producers_emit_receipts_a_producer_that_returns_none_is_refused() {
    case(async |fx| {
        let artifact = the_artifact(&fx);
        let campaign = cell(a_campaign(&fx, "c_no_receipt"));
        let mut options = fx.options(FakePlanner::auditing(&[]));
        options.receipts_expected = Some(true);
        options.run_player = Some(Rc::new(|root, _, _, _| {
            Box::pin(async move {
                write_player_verdict(&root, true, &[]);
                Ok(Some(RunAnswer::default()))
            })
        }));
        let strict = fx.build(options);
        let measured = measure!(
            strict,
            campaign,
            build_of(&artifact, "StandaloneOSX"),
            "m_none"
        );
        assert!(!measured.verdict.found);
        assert!(missing(&measured.missing_runner).contains("returned no receipt"));
    });
}

/// A trigger in the evidence ledger's own database.
fn ledger_sql(fx: &Fx, sql: &'static str) {
    let handle = fx
        .db
        .open(&fx.path(&[".strada", "campaign-evidence.db"]))
        .unwrap();
    fx.db
        .with(&handle, move |c| sb_sqlite::exec(c, sql))
        .unwrap();
}

#[test]
fn a_refused_build_receipt_ships_no_artifact_and_a_refused_compile_receipt_measured_nothing() {
    case(async |fx| {
        let artifact = the_artifact(&fx);
        let revision = commit_all(&fx.root, "baseline");
        // A receipt for the wrong kind of work: KIND_MISMATCH.
        let build_kind = Rc::new(RefCell::new("compile"));
        let compile_kind = Rc::new(RefCell::new("player-build"));
        let mut row = a_campaign(&fx, "c_slots");
        row.gdd_text = Some(js("# GDD"));
        row.milestones = vec![milestone(
            "m1",
            "t",
            "p",
            sb_acceptance::campaign::model::MilestoneStatus::Running,
            1.0,
        )];
        let campaign = cell(row);
        let mut options = fx.options(FakePlanner::auditing(&[]));
        let (kind, rev, built) = (build_kind.clone(), revision.clone(), artifact.clone());
        let build_player: BuildPlayer = Rc::new(move |_, target, run_id| {
            let (kind, rev, built) = (*kind.borrow(), rev.clone(), built.clone());
            Box::pin(async move {
                let target_field = target
                    .as_deref()
                    .map_or_else(String::new, |t| format!(r#""target":{},"#, quoted(t)));
                let run = run_id.as_deref().map_or_else(|| "null".into(), quoted);
                let receipt = format!(
                    r#"{{"schemaVersion":1,"runId":{run},"kind":"{kind}","medium":"builder","revision":"{rev}",{target_field}"artifactSha256":"{}","execution":{COMPLETED}}}"#,
                    digest(&built)
                );
                Ok(PlayerBuildEvidence {
                    receipt: Some(js(&receipt)),
                    ..build_of(&built, "StandaloneOSX")
                })
            })
        });
        options.build_player = Some(build_player);
        options.run_playmode_suite = Some(fx.suite_runner());
        let kind = compile_kind.clone();
        let verify: VerifyCompile = Rc::new(move |_, run_id| {
            let (kind, rev) = (*kind.borrow(), revision.clone());
            Box::pin(async move {
                let run = run_id.as_deref().map_or_else(|| "null".into(), quoted);
                Ok(CompileVerdict {
                    ok: true,
                    ran: true,
                    errors: None,
                    detail: None,
                    receipt: Some(js(&format!(
                        r#"{{"schemaVersion":1,"runId":{run},"kind":"{kind}","medium":"compiler","revision":"{rev}","execution":{COMPLETED}}}"#
                    ))),
                    refused: None,
                })
            })
        });
        options.verify_compile = Some(verify);
        let gated = fx.build(options);

        let refused_build = gated.measure_build(Some(&campaign)).await.unwrap();
        assert!(!refused_build.ran);
        assert!(text(&refused_build.detail.unwrap()).contains("refused (KIND_MISMATCH)"));
        let refused_compile = gated.measure_compile(Some(&campaign), Some("m1")).await;
        // Refused is neither a pass nor "not run": the verifier's answer stays, the refusal
        // rides with it.
        assert!(refused_compile.ran);
        assert!(!refused_compile.ok);
        assert!(text(&refused_compile.refused.unwrap()).contains("refused (KIND_MISMATCH)"));
        assert!(text(&refused_compile.detail.unwrap()).contains("refused (KIND_MISMATCH)"));
        // The same producers, answering for the work they were asked for, are admitted.
        *build_kind.borrow_mut() = "player-build";
        *compile_kind.borrow_mut() = "compile";
        assert_eq!(
            gated.measure_build(Some(&campaign)).await.unwrap().ok,
            Some(true)
        );
        assert!(gated.measure_compile(Some(&campaign), Some("m1")).await.ok);
        // A ledger that cannot record the ticket is an explicit failure.
        ledger_sql(
            &fx,
            "CREATE TRIGGER no_issue BEFORE INSERT ON campaign_evidence_runs \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        );
        let unrecorded = gated.measure_compile(Some(&campaign), Some("m1")).await;
        ledger_sql(&fx, "DROP TRIGGER no_issue");
        assert!(!unrecorded.ran);
        assert!(text(&unrecorded.refused.unwrap()).contains("could not record the ticket"));
        // A settlement that did not settle is a refusal too: the row is no longer pending.
        ledger_sql(
            &fx,
            "CREATE TRIGGER no_settle AFTER INSERT ON campaign_evidence_runs BEGIN \
             UPDATE campaign_evidence_runs SET state = 'admitted', receipt_sha256 = 'other' \
             WHERE run_id = NEW.run_id; END",
        );
        let conflicted = gated.measure_compile(Some(&campaign), Some("m1")).await;
        ledger_sql(&fx, "DROP TRIGGER no_settle");
        assert!(
            text(&conflicted.refused.unwrap()).contains("could not record the receipt (conflict)")
        );
    });
}

#[test]
fn the_run_id_the_producer_stamps_is_the_id_it_was_given_the_tickets_one_namespace() {
    case(async |fx| {
        let foreign = Rc::new(Cell::new(false));
        let stamp = foreign.clone();
        let (manager, campaign, build) =
            binding_fixture(&fx, move |root, dispatch, played, rev| {
                let run_id = if stamp.get() {
                    vec![("runId".to_owned(), Value::from("another-run"))]
                } else {
                    run_id_of(dispatch)
                };
                write_player_verdict(root, true, &run_id);
                receipt_for(
                    dispatch,
                    played,
                    rev,
                    COMPLETED,
                    Some(&verdict_payload(root)),
                )
            });
        // A producer that echoes the ticket's run id is this run's proof.
        let honest = measure!(manager, campaign, build, "m_ticket_id");
        assert!(honest.verdict.found);
        // A verdict stamped with another run's id is not this run's.
        foreign.set(true);
        let other = measure!(manager, campaign, build, "m_other_id");
        assert!(!other.verdict.found);
    });
}

//! `src/campaign/review-gate.test.ts`: the independent review as a gate. With a ledger that
//! decides, a weak check on a known row reopens it, a verbatim GDD quote becomes a queued row,
//! and everything else is disclosed. It never closes a row. The GDD wording here is invented.

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::codec::{decode_ledger, decode_milestone};
use sb_acceptance::campaign::model::{Campaign, CampaignState, IndependentReview, ReviewGate};
use sb_acceptance::campaign::producer_evidence::EvidenceDecision;
use sb_acceptance::campaign::requirement_identity::{RequirementIdentity, encode_requirement};
use sb_acceptance::campaign::review_findings::ReviewGateOutcome;
use sb_acceptance::campaign::scope_types::{
    AcceptanceCheckRef, AcceptanceSource, AcceptanceTestRef, AcceptanceWriter, RequirementLedger,
    RequirementRow, RequirementSource, RequirementStatus, RowWaiver, WriterIndependence,
};
use sb_acceptance::campaign::scope_verdict::closes_by_ledger;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::review::codex_second_opinion::SecondOpinion;
use sha2::{Digest as _, Sha256};

use super::super::delivery::{Cam4Parts, LedgerRead, RepoState, set_cam4_parts};
use super::super::ledger_sync::open_ledger_rows;
use super::super::manager::IndependentReviewer;
use super::{CampaignCell, CampaignManager, Rig, cell, js, lossy, matches, run_test};
use crate::Error;

const RID_1: &str = "req-1-aaaaaaaa";
const RID_2: &str = "req-2-bbbbbbbb";
const TEST_2: &str = "Strada.Acceptance.M1.Acceptance_M1.R2_bbbbbb";
const FILE: &str = "Assets/StradaAcceptance/Acceptance_M1.cs";
const WEAK_BODY_MARKER: &str =
    "global::NUnit.Framework.Assert.That(true, global::NUnit.Framework.Is.True);";
const MISSING_QUOTE: &str =
    "The harbour gate stays shut until every parcel of the shift has been delivered.";
const ROW_1: &str = "RC-01 The courier loses one oxygen bubble every 3 seconds underwater.";
const ROW_2: &str =
    "RC-02 A parcel counts as delivered only when the courier docks at its matching buoy.";

fn rev_now() -> String {
    "c".repeat(40)
}

fn gdd_text() -> String {
    [
        "# Reef Courier",
        "## 2 Rules",
        ROW_1,
        ROW_2,
        "## 4 Harbour",
        MISSING_QUOTE,
    ]
    .join("\n")
}

fn sha_of(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn quoted(text: &str) -> String {
    sb_js::json::stringify(&Value::from(text)).unwrap()
}

fn row(rid: &str, label: &str, text: &str, check: Option<(&str, &str)>) -> String {
    let gdd = gdd_text();
    let (before, _) = gdd.split_once(text).unwrap();
    let start = sb_js::len16(before);
    let line = before.split('\n').count();
    let sha = sha_of(&gdd);
    let encoded = lossy(
        &encode_requirement(&RequirementIdentity {
            id: rid.into(),
            text: js(text),
            lineage: rid.into(),
            gdd_sha256: Some(sha.clone()),
            gdd_revision: Some(1.0),
            supersedes: None,
            evidence_carried: None,
            carried_at_revision: None,
            reopened: None,
        })
        .unwrap(),
    );
    let tail: String = rid.chars().skip(rid.chars().count() - 6).collect();
    let default_test = format!("Strada.Acceptance.M1.Acceptance_M1.R1_{tail}");
    let default_body = "f".repeat(64);
    let (test, body) = check.unwrap_or((&default_test, &default_body));
    format!(
        r#"{{"rid":"{rid}","encoded":{},"label":"{label}","text":{},"section":"2 Rules","sectionPath":["2 Rules"],"sectionNumber":"2","line":{line},"span":{{"start":{start},"end":{}}},"kind":"rule","source":"extracted","owner":"m1","ownership":[{{"milestoneId":"m1","reason":"covered-section","atMs":1}}],"status":"passing","checks":[{{"kind":"test","testName":"{test}","path":"{FILE}","bodySha":"{body}"}}],"last":{{"revision":"{}","atMs":5,"outcome":"pass","detail":"passed in run r1"}},"gddSha256":"{sha}","gddRevision":1}}"#,
        quoted(&encoded),
        quoted(text),
        start + sb_js::len16(text),
        rev_now(),
    )
}

fn ledger() -> RequirementLedger {
    let body = "e".repeat(64);
    let rows = [
        row(RID_1, "RC-01", ROW_1, None),
        row(RID_2, "RC-02", ROW_2, Some((TEST_2, &body))),
    ];
    let text = format!(
        r#"{{"version":1,"gddSha256":"{}","gddRevision":1,"extractedAtMs":1,"rows":[{}],"overflow":{{"count":0,"sections":[]}},"numberingGaps":[],"llmAdded":0}}"#,
        sha_of(&gdd_text()),
        rows.join(",")
    );
    decode_ledger(&sb_js::json::parse(&text).unwrap())
}

fn source() -> AcceptanceSource {
    let marker = format!("        {WEAK_BODY_MARKER}");
    let text = [
        "namespace Strada.Acceptance.M1",
        "{",
        "    // REQ req-2-bbbbbbbb — RC-02 A parcel counts as delivered only when the courier docks at its matching buoy.",
        "    public System.Collections.IEnumerator R2_bbbbbb()",
        "    {",
        "        yield return Boot();",
        &marker,
        "    }",
        "}",
    ]
    .join("\n");
    AcceptanceSource {
        milestone_id: "m1".into(),
        path: FILE.into(),
        // The store refuses a hash that is not its source's.
        sha256: sha_of(&text),
        source: js(&text),
        writer: AcceptanceWriter {
            provider: "fake".into(),
            model: "writer-model".into(),
            independence: WriterIndependence::DifferentModel,
        },
        revisions: 1.0,
        tests: vec![AcceptanceTestRef {
            rid: RID_2.into(),
            test_name: TEST_2.into(),
            body_sha: "e".repeat(64),
            constructs: None,
            writer: None,
            check: None,
        }],
    }
}

/// The tree the closure paths read: a clean repository at `REV_NOW`.
struct Tree;

#[async_trait::async_trait(?Send)]
impl Cam4Parts for Tree {
    fn project_fingerprint(&self) -> Result<String, Error> {
        Ok(String::new())
    }

    async fn project_revision_async(&self) -> Result<String, Error> {
        Ok(rev_now())
    }

    async fn project_is_dirty_async(&self) -> Result<bool, Error> {
        Ok(false)
    }

    async fn project_repo_state_async(&self) -> Result<RepoState, Error> {
        Ok(RepoState::Revision)
    }

    async fn digest_artifact(&self, _: Option<&JsString>) -> Result<Option<String>, Error> {
        unreachable!()
    }

    fn sprint_start_ms(
        &self,
        _: &sb_acceptance::campaign::model::CampaignMilestone,
    ) -> Result<f64, Error> {
        unreachable!()
    }

    fn verified_sessions_for(&self, _: &Campaign, _: Option<&JsString>) -> Result<Vec<f64>, Error> {
        unreachable!()
    }

    fn sessions_one_run_asks_for(&self, _: &Campaign) -> Result<f64, Error> {
        unreachable!()
    }

    fn refused_proof(&self, _: Option<&EvidenceDecision>, _: &str) -> Option<JsString> {
        unreachable!()
    }

    fn awaiting_prompt_note(&self, _: &CampaignCell) -> Result<Option<JsString>, Error> {
        unreachable!()
    }

    fn read_ledger(&self, _: &CampaignCell) -> Result<LedgerRead, Error> {
        unreachable!()
    }
}

fn campaign_with(rig: &Rig, requirements: RequirementLedger) -> Campaign {
    let mut campaign = rig.campaign("c-w13", CampaignState::Executing);
    campaign.chat_id = "chat".into();
    campaign.gdd_text = Some(js(&gdd_text()));
    campaign.gdd_sha256 = Some(sha_of(&gdd_text()));
    campaign.gdd_revision = Some(1.0);
    campaign.milestones = vec![decode_milestone(
        &sb_js::json::parse(
            r#"{"id":"m1","title":"Sprint 1 — Parcels","prompt":"build the parcels","status":"green","attempts":1}"#,
        )
        .unwrap(),
    )];
    campaign.requirements = Some(requirements);
    campaign
}

/// What the reviewer answers, or throws.
type Answer = Result<SecondOpinion, AppError>;

fn said(text: &str) -> Answer {
    Ok(SecondOpinion {
        ok: true,
        model: "fake-astra".into(),
        text: js(text),
        ms: 1.0,
        error: None,
    })
}

/// A reviewer that runs `answer` with the prompt it was asked.
fn reviewer(answer: impl Fn(&str) -> Answer + 'static) -> IndependentReviewer {
    Rc::new(move |_, prompt| {
        let answer = answer(&lossy(&prompt));
        Box::pin(async move { answer })
    })
}

/// The manager's review and closure paths over `rig`'s store, which holds the checks.
fn review_paths(
    rig: &Rig,
    mode: ScopeGateMode,
    reviewer: Option<IndependentReviewer>,
) -> Rc<CampaignManager> {
    set_cam4_parts(Some(Rc::new(Tree)));
    rig.storage.put_acceptance("c-w13", &source(), 1.0).unwrap();
    let mut options = rig.options();
    options.scope_gate_mode = Some(mode);
    options.independent_reviewer = reviewer;
    CampaignManager::new(options)
}

fn findings_tail() -> String {
    format!(
        r#"{{"weakChecks":[{{"rid":"{RID_2}","why":"it asserts a literal, so it passes whether or not a parcel was ever docked"}}],"missing":[{{"gddQuote":{},"why":"the harbour gate opens at the start of the shift"}}]}}"#,
        quoted(MISSING_QUOTE)
    )
}

fn review_text() -> String {
    [
        "VERDICT: NOT DELIVERABLE",
        "BLOCKERS: 1. the harbour gate is never closed (Assets/Scripts/Harbour.cs)",
        "DISAGREEMENTS: none",
        "NEXT: close the gate; make RC-02's check dock a parcel; rerun",
        &findings_tail(),
    ]
    .join("\n")
}

fn rows(campaign: &Campaign) -> &[RequirementRow] {
    &campaign.requirements.as_ref().unwrap().rows
}

fn find<'a>(campaign: &'a Campaign, rid: &str) -> &'a RequirementRow {
    rows(campaign).iter().find(|r| r.rid == rid).unwrap()
}

fn joined(texts: &[JsString]) -> String {
    texts.iter().map(lossy).collect::<Vec<_>>().join("\n")
}

fn snapshot(held: &CampaignCell) -> Campaign {
    held.with(|c| c.campaign.clone())
}

fn review(campaign: &Campaign) -> IndependentReview {
    campaign.delivery.independent_review.clone().unwrap()
}

fn gate(campaign: &Campaign) -> Option<ReviewGate> {
    campaign
        .delivery
        .independent_review
        .clone()
        .and_then(|r| r.gate)
}

async fn open(manager: &CampaignManager, held: &CampaignCell) -> Vec<JsString> {
    manager.open_requirements(held).await.unwrap().open
}

async fn gather(manager: &CampaignManager, held: &CampaignCell) -> ReviewGateOutcome {
    manager.gather_independent_review(held).await.unwrap()
}

#[test]
fn a_weak_check_reopens_its_row_and_a_verbatim_quote_adds_a_queued_row() {
    run_test(async {
        let rig = Rig::new("");
        let prompts: Rc<RefCell<Vec<String>>> = Rc::default();
        let asked = prompts.clone();
        let manager = review_paths(
            &rig,
            ScopeGateMode::On,
            Some(reviewer(move |prompt| {
                asked.borrow_mut().push(prompt.to_owned());
                said(&review_text())
            })),
        );
        let campaign = campaign_with(&rig, ledger());
        // Before the review both rows close: their checks passed on this revision.
        assert!(open_ledger_rows(campaign.requirements.as_ref().unwrap(), &rev_now()).is_empty());
        let held = cell(campaign);

        let outcome = gather(&manager, &held).await;

        // The reviewer argued against the rows and the checks the system wrote.
        let prompts = prompts.borrow().clone();
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains(ROW_2));
        assert!(prompts[0].contains(WEAK_BODY_MARKER));
        assert!(prompts[0].contains(RID_2));
        assert!(prompts[0].contains("\"weakChecks\""));

        assert_eq!(outcome.reopened, [RID_2]);
        assert_eq!(outcome.added.len(), 1);
        assert_eq!(outcome.changed, 2);

        let campaign = snapshot(&held);
        let reopened = find(&campaign, RID_2);
        assert_eq!(reopened.status, RequirementStatus::Open);
        // A re-measure is required: the weak check's pass no longer speaks for the row.
        assert!(reopened.last.is_none());
        let weak = reopened.checks.iter().find_map(|c| match c {
            AcceptanceCheckRef::Test {
                test_name,
                weak,
                superseded_at_ms,
                ..
            } if test_name == TEST_2 => Some((weak.clone(), *superseded_at_ms)),
            _ => None,
        });
        let (weak, superseded) = weak.unwrap();
        assert!(lossy(&weak.unwrap()).contains("asserts a literal"));
        assert!(superseded.is_some());
        assert!(!closes_by_ledger(reopened, &rev_now()));

        let added = find(&campaign, &outcome.added[0]);
        assert_eq!(added.source, RequirementSource::ReviewAdded);
        assert_eq!(added.status, RequirementStatus::Open);
        assert_eq!(lossy(&added.text), MISSING_QUOTE);
        assert!(added.checks.is_empty());
        assert!(added.owner.is_none());

        // The row the review did not name is untouched.
        assert_eq!(*find(&campaign, RID_1), ledger().rows[0]);

        // At the delivery gate both are open GDD rows: missing proofs.
        let still_open = open(&manager, &held).await;
        assert!(still_open.contains(&reopened.encoded));
        assert!(still_open.contains(&added.encoded));
        assert!(!still_open.contains(&find(&campaign, RID_1).encoded));

        // Persisted, with what the gate did recorded beside the verbatim opinion.
        let saved = rig.get("c-w13");
        assert!(rows(&saved).iter().any(|r| r.rid == outcome.added[0]));
        let review = review(&campaign);
        assert!(review.ok);
        assert_eq!(lossy(&review.text), review_text());
        let gate = review.gate.unwrap();
        assert_eq!(gate.mode.unwrap().as_str(), "on");
        assert_eq!(gate.reopened.len(), 1);
        assert!(matches(
            &lossy(&gate.reopened[0]),
            r"^RC-02 \(§2\) — it asserts a literal",
            ""
        ));
        assert_eq!(gate.added.len(), 1);
        assert!(lossy(&gate.added[0]).contains(MISSING_QUOTE));
        set_cam4_parts(None);
    });
}

#[test]
fn a_paraphrase_an_unknown_row_id_and_a_verdict_are_disclosed_only() {
    run_test(async {
        let rig = Rig::new("");
        let answer = [
            "VERDICT: DELIVERABLE".to_owned(),
            "BLOCKERS: none".to_owned(),
            format!(
                r#"{{"weakChecks":[{{"rid":"req-9-zzzzzzzz","why":"no such row"}}],"missing":[{{"gddQuote":"the gate at the harbour must be locked during a shift","why":"paraphrased"}}],"closed":["{RID_1}"]}}"#
            ),
        ]
        .join("\n");
        let manager = review_paths(
            &rig,
            ScopeGateMode::On,
            Some(reviewer(move |_| said(&answer))),
        );
        let mut failing = ledger();
        failing.rows[0].status = RequirementStatus::Failing;
        let last = failing.rows[0].last.as_mut().unwrap();
        last.outcome = sb_acceptance::campaign::scope_types::RowOutcome::Fail;
        last.detail = js("Expected 3 But was 5");
        let held = cell(campaign_with(&rig, failing.clone()));

        let outcome = gather(&manager, &held).await;

        assert_eq!(outcome.changed, 0);
        assert!(outcome.reopened.is_empty());
        assert!(outcome.added.is_empty());
        assert!(joined(&outcome.disclosed).contains("req-9-zzzzzzzz"));
        assert!(joined(&outcome.disclosed).contains("not verbatim in the approved GDD"));
        // A DELIVERABLE verdict and a "closed" list close nothing.
        assert_eq!(snapshot(&held).requirements.unwrap(), failing);
        assert_eq!(
            open(&manager, &held).await,
            [failing.rows[0].encoded.clone()]
        );
        set_cam4_parts(None);
    });
}

#[test]
fn a_reviewer_that_throws_or_times_out_blocks_nothing_and_is_disclosed() {
    run_test(async {
        let throws = reviewer(|_| Err(AppError::new("spawn codex ENOENT")));
        let times_out = reviewer(|_| {
            Ok(SecondOpinion {
                ok: false,
                model: "fake-astra".into(),
                text: JsString::new(),
                ms: 900_000.0,
                error: Some(js("codex timed out after 900s")),
            })
        });
        for reviewer in [throws, times_out] {
            let rig = Rig::new("");
            let manager = review_paths(&rig, ScopeGateMode::On, Some(reviewer));
            let held = cell(campaign_with(&rig, ledger()));
            let outcome = gather(&manager, &held).await;
            assert_eq!(outcome.changed, 0);
            assert!(joined(&outcome.disclosed).contains("did not run"));
            let campaign = snapshot(&held);
            assert_eq!(campaign.requirements, Some(ledger()));
            assert!(!review(&campaign).ok);
            assert!(open(&manager, &held).await.is_empty());
        }
        set_cam4_parts(None);
    });
}

#[test]
fn with_no_reviewer_configured_it_blocks_nothing() {
    run_test(async {
        let rig = Rig::new("");
        let held = cell(campaign_with(&rig, ledger()));
        let manager = review_paths(&rig, ScopeGateMode::On, None);
        let outcome = gather(&manager, &held).await;
        assert_eq!(outcome.changed, 0);
        let campaign = snapshot(&held);
        let review = review(&campaign);
        assert!(!review.ok);
        assert_eq!(
            review.error.as_ref().map(lossy).as_deref(),
            Some("disabled by configuration")
        );
        assert_eq!(campaign.requirements, Some(ledger()));
        set_cam4_parts(None);
    });
}

#[test]
fn shadow_records_what_the_findings_would_do_and_the_resolver_still_decides() {
    run_test(async {
        let rig = Rig::new("");
        let manager = review_paths(
            &rig,
            ScopeGateMode::Shadow,
            Some(reviewer(|_| said(&review_text()))),
        );
        let held = cell(campaign_with(&rig, ledger()));
        let outcome = gather(&manager, &held).await;
        assert_eq!(outcome.reopened, [RID_2]);
        assert_eq!(outcome.added.len(), 1);
        let campaign = snapshot(&held);
        assert_eq!(find(&campaign, RID_2).status, RequirementStatus::Open);
        // The report says it decided nothing.
        assert_eq!(gate(&campaign).unwrap().mode.unwrap().as_str(), "shadow");
        // The closure the delivery decision reads in shadow is not the ledger's: the resolver,
        // asked about no coverage sprint, answers nothing open although the ledger holds two
        // open rows.
        assert_eq!(
            open_ledger_rows(campaign.requirements.as_ref().unwrap(), &rev_now()).len(),
            2
        );
        let left = manager.open_requirements(&held).await.unwrap();
        assert!(left.open.is_empty());
        // The planner here fails any real question, so an empty list is all it can have had.
        assert_eq!(left.audit_failed, None);
        set_cam4_parts(None);
    });
}

#[test]
fn off_mode_is_todays_advice() {
    run_test(async {
        let rig = Rig::new("");
        let prompts: Rc<RefCell<Vec<String>>> = Rc::default();
        let asked = prompts.clone();
        let manager = review_paths(
            &rig,
            ScopeGateMode::Off,
            Some(reviewer(move |prompt| {
                asked.borrow_mut().push(prompt.to_owned());
                said(&review_text())
            })),
        );
        let held = cell(campaign_with(&rig, ledger()));
        let outcome = gather(&manager, &held).await;
        assert_eq!(outcome.changed, 0);
        assert!(!prompts.borrow()[0].contains("weakChecks"));
        assert!(!prompts.borrow()[0].contains(WEAK_BODY_MARKER));
        let campaign = snapshot(&held);
        assert_eq!(campaign.requirements, Some(ledger()));
        assert_eq!(
            review(&campaign),
            IndependentReview {
                ok: true,
                model: "fake-astra".into(),
                text: js(&review_text()),
                ms: 1.0,
                error: None,
                gate: None,
            }
        );
        set_cam4_parts(None);
    });
}

/// A stored campaign, and a reviewer during whose run another copy is loaded, changed and saved,
/// as a command handler would.
fn over_store(
    rig: &Rig,
    change: impl Fn(&mut Campaign) + 'static,
) -> (Rc<CampaignManager>, CampaignCell) {
    let campaign = campaign_with(rig, ledger());
    rig.save(&campaign);
    let storage = rig.storage.clone();
    let manager = review_paths(
        rig,
        ScopeGateMode::On,
        Some(reviewer(move |_| {
            let mut other = storage.get("c-w13").unwrap().unwrap();
            change(&mut other);
            storage.save(&other).unwrap();
            said(&review_text())
        })),
    );
    (manager, cell(campaign))
}

/// Every row the outcome names is in the store, in the state the outcome claims.
fn expect_outcome_stored(outcome: &ReviewGateOutcome, saved: &Campaign) {
    for rid in &outcome.reopened {
        let row = find(saved, rid);
        assert!(
            row.checks
                .iter()
                .any(|c| std::matches!(c, AcceptanceCheckRef::Test { weak: Some(_), .. }))
        );
        assert!(!closes_by_ledger(row, &rev_now()));
    }
    for rid in &outcome.added {
        let row = find(saved, rid);
        assert_eq!(row.source, RequirementSource::ReviewAdded);
        assert_eq!(row.status, RequirementStatus::Open);
    }
    let gate = gate(saved);
    let count = |list: fn(&ReviewGate) -> usize| gate.as_ref().map_or(0, list);
    assert_eq!(count(|g| g.reopened.len()), outcome.reopened.len());
    assert_eq!(count(|g| g.added.len()), outcome.added.len());
}

#[test]
fn a_waiver_saved_while_the_reviewer_ran_is_honoured() {
    run_test(async {
        let rig = Rig::new("");
        let (manager, held) = over_store(&rig, |other| {
            let ledger = other.requirements.as_mut().unwrap();
            let waived = ledger.rows.iter_mut().find(|r| r.rid == RID_2).unwrap();
            waived.status = RequirementStatus::Waived;
            waived.waiver = Some(RowWaiver {
                user_id: "owner".into(),
                at_ms: 7.0,
                reason: js("cut from this release"),
            });
        });

        let outcome = gather(&manager, &held).await;

        let saved = rig.get("c-w13");
        let waived = find(&saved, RID_2);
        assert_eq!(waived.status, RequirementStatus::Waived);
        assert_eq!(waived.checks, ledger().rows[1].checks);
        assert!(outcome.reopened.is_empty());
        assert!(joined(&outcome.disclosed).contains("a person waived it"));
        expect_outcome_stored(&outcome, &saved);
        set_cam4_parts(None);
    });
}

#[test]
fn an_amendment_saved_while_the_reviewer_ran_keeps_its_rows_and_the_findings_land_on_them() {
    run_test(async {
        let rig = Rig::new("");
        let amended_text = format!(
            "{}\n## 6 Tides\nThe tide chart appears on the pause screen during every shift.",
            gdd_text()
        );
        let amended_sha = sha_of(&amended_text);
        let (text, sha) = (amended_text.clone(), amended_sha.clone());
        let (manager, held) = over_store(&rig, move |other| {
            other.gdd_text = Some(js(&text));
            other.gdd_sha256 = Some(sha.clone());
            other.gdd_revision = Some(2.0);
            let reread = other.requirements.as_mut().unwrap();
            reread.gdd_sha256 = sha.clone();
            reread.gdd_revision = 2.0;
            for row in &mut reread.rows {
                row.gdd_sha256 = sha.clone();
                row.gdd_revision = 2.0;
            }
        });

        let outcome = gather(&manager, &held).await;

        let saved = rig.get("c-w13");
        // The amendment is not undone by the older copy…
        assert_eq!(saved.gdd_text, Some(js(&amended_text)));
        assert_eq!(saved.gdd_revision, Some(2.0));
        assert_eq!(saved.requirements.as_ref().unwrap().gdd_revision, 2.0);
        // …and the review's findings are not dropped by it.
        assert_eq!(outcome.reopened, [RID_2]);
        assert_eq!(outcome.added.len(), 1);
        expect_outcome_stored(&outcome, &saved);
        set_cam4_parts(None);
    });
}

#[test]
fn a_revive_saved_while_the_reviewer_ran_refuses_this_copys_save() {
    run_test(async {
        let rig = Rig::new("");
        let (manager, held) = over_store(&rig, |other| other.stop_generation = Some(1.0));

        let outcome = gather(&manager, &held).await;

        assert_eq!(outcome.changed, 0);
        assert!(outcome.reopened.is_empty());
        assert!(outcome.added.is_empty());
        assert!(matches(
            &joined(&outcome.disclosed),
            "revived .*not saved",
            ""
        ));
        // The store holds the revived campaign, untouched by the review.
        let saved = rig.get("c-w13");
        assert_eq!(saved.stop_generation, Some(1.0));
        assert_eq!(saved.requirements, Some(ledger()));
        // Nor does the copy the caller still holds claim what was never saved.
        assert!(gate(&snapshot(&held)).is_none_or(|g| g.reopened.is_empty()));
        set_cam4_parts(None);
    });
}

#[test]
fn the_gates_record_survives_a_reload_beside_the_verbatim_opinion() {
    run_test(async {
        let rig = Rig::new("");
        let mut campaign = campaign_with(&rig, ledger());
        campaign.user_id = "u1".into();
        campaign.created_at = 1.0;
        campaign.updated_at = 1.0;
        let opinion = IndependentReview {
            ok: true,
            model: "fake-astra".into(),
            text: js(&review_text()),
            ms: 1.0,
            error: None,
            gate: None,
        };
        campaign.delivery.independent_review = Some(IndependentReview {
            gate: Some(ReviewGate {
                reopened: vec![js("RC-02 (§2) — asserts a literal")],
                added: vec![js("(§4) — \"The harbour gate…\"")],
                mode_first: false,
                disclosed: vec![js("a paraphrase")],
                mode: Some(sb_acceptance::campaign::model::GateMode::On),
            }),
            ..opinion.clone()
        });
        rig.save(&campaign);
        assert_eq!(
            rig.get("c-w13").delivery.independent_review,
            campaign.delivery.independent_review
        );
        // A damaged record is dropped whole; the verbatim opinion stays. The type cannot hold
        // one, so it is written into the column.
        let handle = rig
            .db
            .open(&format!("{}/campaigns.db", rig.dir.path()))
            .unwrap();
        rig.db
            .with(&handle, |c| {
                sb_sqlite::exec(
                    c,
                    r#"UPDATE campaigns SET independent_review = json_set(independent_review, '$.gate', json('{"reopened":"x"}'))"#,
                )
            })
            .unwrap();
        assert_eq!(rig.get("c-w13").delivery.independent_review, Some(opinion));
    });
}

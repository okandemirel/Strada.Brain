//! `src/campaign/ledger-closure.test.ts`: closure by the ledger. With a readable requirement
//! ledger under the scope gate's `on` mode, a GDD row is closed only by a check of its own that
//! passed on the revision being judged, and the resolver never sees a row. A campaign without a
//! ledger, with an unreadable one, or with the gate off or in shadow keeps the resolver.
//!
//! The GDD wording here is invented. (The repair budget case of the file is replayed elsewhere.)

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::model::{CampaignMilestone, CampaignState};
use sb_acceptance::campaign::producer_evidence::EvidenceDecision;
use sb_acceptance::campaign::requirement_identity::{
    RequirementIdentity, encode_requirement, requirement_text,
};
use sb_acceptance::campaign::scope_types::{
    AcceptanceCheckRef, RequirementKind, RequirementLedger, RequirementOverflow, RequirementRow,
    RequirementSource, RequirementStatus, RowOutcome, RowResult, RowSpan, RowWaiver, StoredRow,
};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;

use super::super::delivery::{Cam4Parts, LedgerRead, RepoState, set_cam4_parts};
use super::super::ledger_sync::closing_ledger;
use super::{CampaignCell, CampaignManager, Rig, js, lossy, milestone, run_test};
use crate::Error;
use crate::campaign::campaign_planner::{
    CampaignPlanner, CoverageGaps, EvidenceBearingMilestone, closing_fact, quotable_facts_of,
};

const REV_NOW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REV_OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CLEARS: &str = "A signal clears to green only after the block ahead is empty.";
const TURNS_RED: &str = "A signal turns red when a train enters its block.";
const HOLDS: &str = "The dispatcher can hold a train at any platform.";

fn gdd_sha() -> String {
    "e".repeat(64)
}

fn gdd_text() -> String {
    [
        "# Signal Box",
        "## 2 Rules",
        "SG-01 A signal turns red when a train enters its block.",
        "SG-02 A signal clears to green only after the block ahead is empty.",
        "SG-03 The dispatcher can hold a train at any platform.",
    ]
    .join("\n")
}

fn encoded(id: &str, text: &str, lineage: &str, revision: f64) -> JsString {
    encode_requirement(&RequirementIdentity {
        id: id.into(),
        text: js(text),
        lineage: lineage.into(),
        gdd_sha256: Some(gdd_sha()),
        gdd_revision: Some(revision),
        supersedes: None,
        evidence_carried: None,
        carried_at_revision: None,
        reopened: None,
    })
    .unwrap()
}

fn test_name(rid: &str) -> String {
    format!("Strada.Acceptance.M1.Acceptance_M1.R1_{rid}")
}

fn test_check(rid: &str, superseded_at_ms: Option<f64>, weak: Option<&str>) -> AcceptanceCheckRef {
    AcceptanceCheckRef::Test {
        test_name: test_name(rid),
        path: "Assets/StradaAcceptance/M1/Acceptance_M1.cs".into(),
        body_sha: "f".repeat(64),
        constructs: None,
        superseded_at_ms,
        weak: weak.map(js),
    }
}

fn row(rid: &str, text: &str) -> RequirementRow {
    RequirementRow {
        rid: rid.into(),
        encoded: encoded(rid, text, rid, 1.0),
        label: None,
        text: js(text),
        section: js("2 Rules"),
        section_path: None,
        section_number: Some(js("2")),
        line: 3.0,
        span: RowSpan {
            start: 0.0,
            end: js(text).len() as f64,
        },
        kind: RequirementKind::Rule,
        source: RequirementSource::Extracted,
        bounds: None,
        owner: Some("m1".into()),
        ownership: Vec::new(),
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: vec![test_check(rid, None, None)],
        last: None,
        gdd_sha256: gdd_sha(),
        gdd_revision: 1.0,
        stored: StoredRow::default(),
    }
}

fn judged(rid: &str, text: &str, status: RequirementStatus, last: RowResult) -> RequirementRow {
    RequirementRow {
        status,
        last: Some(last),
        ..row(rid, text)
    }
}

fn result(revision: &str, outcome: RowOutcome, detail: &str) -> RowResult {
    RowResult {
        revision: revision.into(),
        run_id: None,
        at_ms: 5.0,
        outcome,
        detail: js(detail),
        compiled_before: None,
        check_sha: None,
        passed_with: None,
    }
}

fn pass(revision: &str) -> RowResult {
    result(revision, RowOutcome::Pass, "passed in run r1")
}

fn fail(revision: &str) -> RowResult {
    result(revision, RowOutcome::Fail, "Expected: True But was: False")
}

/// The row of the original's `refill` cases that fails on this revision.
fn refill_failing() -> RequirementRow {
    judged(
        "req-002-aaaa",
        CLEARS,
        RequirementStatus::Failing,
        fail(REV_NOW),
    )
}

fn refill_passing() -> RequirementRow {
    judged(
        "req-002-aaaa",
        CLEARS,
        RequirementStatus::Passing,
        pass(REV_NOW),
    )
}

fn ledger_of(rows: Vec<RequirementRow>) -> RequirementLedger {
    RequirementLedger {
        version: 1.0,
        gdd_sha256: gdd_sha(),
        gdd_revision: 1.0,
        extracted_at_ms: 1.0,
        rows,
        overflow: RequirementOverflow {
            count: 0.0,
            sections: Vec::new(),
        },
        numbering_gaps: Vec::new(),
        llm_added: 0.0,
        model_pass_revision: None,
    }
}

fn quoted(text: &str) -> String {
    sb_js::json::stringify(&sb_js::json::Value::String(js(text))).unwrap()
}

fn coverage_sprint(id: &str, gap: &JsString, extra: &str) -> CampaignMilestone {
    let text = lossy(&requirement_text(gap.clone()).unwrap());
    let title: String = text.chars().take(60).collect();
    let gap = sb_js::json::stringify(&sb_js::json::Value::String(gap.clone())).unwrap();
    milestone(&format!(
        r#"{{"id":"{id}","title":{},"prompt":{},"coverageGap":{gap},"status":"failed","attempts":2{extra}}}"#,
        quoted(&format!("Coverage completion — {title}")),
        quoted(&format!("- {text}\n")),
    ))
}

const BUILT_NOTE: &str = "2 commit(s): Assets/Scripts/Signals/SignalSystem.cs";

fn built() -> CampaignMilestone {
    milestone(&format!(
        r#"{{"id":"m1","title":"Sprint 1 — Signals","prompt":"build the signals","status":"green","attempts":1,"commitNote":"{BUILT_NOTE}"}}"#
    ))
}

/// The tree the original stubs on the object: a revision, a repository state, a dirty flag.
struct Tree {
    dirty: bool,
}

#[async_trait::async_trait(?Send)]
impl Cam4Parts for Tree {
    fn project_fingerprint(&self) -> Result<String, Error> {
        Ok(String::new())
    }
    async fn project_revision_async(&self) -> Result<String, Error> {
        Ok(REV_NOW.into())
    }
    async fn project_is_dirty_async(&self) -> Result<bool, Error> {
        Ok(self.dirty)
    }
    async fn project_repo_state_async(&self) -> Result<RepoState, Error> {
        Ok(RepoState::Revision)
    }
    async fn digest_artifact(&self, _path: Option<&JsString>) -> Result<Option<String>, Error> {
        unreachable!("not a closure path")
    }
    fn sprint_start_ms(&self, _milestone: &CampaignMilestone) -> Result<f64, Error> {
        unreachable!("not a closure path")
    }
    fn verified_sessions_for(
        &self,
        _campaign: &sb_acceptance::campaign::model::Campaign,
        _artifact_path: Option<&JsString>,
    ) -> Result<Vec<f64>, Error> {
        unreachable!("not a closure path")
    }
    fn sessions_one_run_asks_for(
        &self,
        _campaign: &sb_acceptance::campaign::model::Campaign,
    ) -> Result<f64, Error> {
        unreachable!("not a closure path")
    }
    fn refused_proof(&self, _decision: Option<&EvidenceDecision>, _what: &str) -> Option<JsString> {
        unreachable!("not a closure path")
    }
    fn awaiting_prompt_note(&self, _campaign: &CampaignCell) -> Result<Option<JsString>, Error> {
        unreachable!("not a closure path")
    }
    fn read_ledger(&self, _campaign: &CampaignCell) -> Result<LedgerRead, Error> {
        unreachable!("not a closure path")
    }
}

/// `coveragePaths(mode, overrides)`: the manager's coverage paths, the tree and the gate stubbed,
/// and a resolver that closes everything it is asked about.
struct Paths {
    rig: Rig,
    manager: Rc<CampaignManager>,
    /// The requirements of each call the resolver had.
    asked: Rc<RefCell<Vec<Vec<JsString>>>>,
}

fn paths(mode: Option<ScopeGateMode>, dirty: bool) -> Paths {
    set_cam4_parts(Some(Rc::new(Tree { dirty })));
    let rig = Rig::new("project");
    let asked: Rc<RefCell<Vec<Vec<JsString>>>> = Rc::default();
    let seen = asked.clone();
    *rig.planner.resolve.borrow_mut() = Some(Box::new(move |_, requirements| {
        seen.borrow_mut().push(requirements.to_vec());
        Ok(CoverageGaps {
            closed: requirements.to_vec(),
            open: Vec::new(),
            unasked: Vec::new(),
        })
    }));
    let mut options = rig.options();
    options.scope_gate_mode = mode;
    let manager = CampaignManager::new(options);
    Paths {
        rig,
        manager,
        asked,
    }
}

/// `campaignWith(fields)`, stored so the manager's own write has a row.
fn campaign_with(
    paths: &Paths,
    ledger: Option<RequirementLedger>,
    milestones: Vec<CampaignMilestone>,
    unreadable: Option<bool>,
) -> CampaignCell {
    let mut campaign = paths.rig.campaign("c-w12", CampaignState::Executing);
    campaign.chat_id = "chat".into();
    campaign.gdd_text = Some(js(&gdd_text()));
    campaign.gdd_path = Some("docs/gdd.md".into());
    campaign.gdd_sha256 = Some(gdd_sha());
    campaign.gdd_revision = Some(1.0);
    campaign.milestones = milestones;
    campaign.requirements = ledger;
    paths.rig.save(&campaign);
    let mut held = paths.rig.get("c-w12");
    // Set on the copy that is judged: a save does not keep the flag, a read derives it.
    held.requirements_unreadable = unreadable;
    CampaignCell::new(held)
}

fn sprint_of(campaign: &CampaignCell) -> CampaignMilestone {
    campaign.with(|c| c.milestones[1].clone())
}

#[test]
fn a_row_that_passed_on_the_current_revision_closes_with_no_resolver_call() {
    run_test(async {
        let refill = refill_passing();
        let paths = paths(Some(ScopeGateMode::On), false);
        let campaign = campaign_with(
            &paths,
            Some(ledger_of(vec![refill.clone()])),
            vec![built(), coverage_sprint("mcov1", &refill.encoded, "")],
            None,
        );

        let result = paths.manager.open_requirements(&campaign).await.unwrap();
        set_cam4_parts(None);

        assert!(paths.asked.borrow().is_empty());
        assert!(result.open.is_empty());
        assert_eq!(result.audit_failed, None);
        // The sprint's closure is its row's, bound to the revision it was read on.
        let sprint = sprint_of(&campaign);
        assert_eq!(sprint.evidence.coverage_closed, Some(true));
        assert_eq!(
            sprint.evidence.coverage_closed_revision.as_deref(),
            Some(REV_NOW)
        );
    });
}

/// A model that says the row was delivered, naming a landed file.
struct Delivered {
    chats: Rc<Cell<usize>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Delivered {
    fn name(&self) -> String {
        "test".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chats.set(self.chats.get() + 1);
        Ok(ProviderResponse {
            text: js(
                r#"{"verdicts":[{"id":1,"delivered":true,"evidence":"Assets/Scripts/Signals/SignalSystem.cs"}]}"#,
            ),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

#[test]
fn a_failing_row_stays_open_although_a_landed_line_satisfies_the_word_match() {
    run_test(async {
        let refill = judged(
            "req-002-aaaa",
            CLEARS,
            RequirementStatus::Failing,
            result(
                REV_NOW,
                RowOutcome::Fail,
                "R2: signal aspect after the block cleared — Expected: Green But was: Red",
            ),
        );
        // The precondition that made this a false closure: the word matcher finds a measured
        // line ABOUT the row (they share "signal").
        let facts = quotable_facts_of(&[EvidenceBearingMilestone {
            status: Some("green".into()),
            test_verdict: None,
            test_verdict_unfiltered: None,
            commit_note: Some(js(BUILT_NOTE)),
            structure_findings: None,
            gdd_claims: None,
        }])
        .unwrap();
        assert!(closing_fact(&refill.text, &facts).unwrap().is_some());

        let paths = paths(Some(ScopeGateMode::On), false);
        let chats: Rc<Cell<usize>> = Rc::default();
        let mut options = paths.rig.options();
        options.scope_gate_mode = Some(ScopeGateMode::On);
        options.planner = Rc::new(CampaignPlanner::new(
            Some(Rc::new(Delivered {
                chats: chats.clone(),
            })),
            None,
            paths.rig.health.clone(),
        ));
        let manager = CampaignManager::new(options);
        let campaign = campaign_with(
            &paths,
            Some(ledger_of(vec![refill.clone()])),
            vec![
                built(),
                coverage_sprint(
                    "mcov1",
                    &refill.encoded,
                    &format!(r#","coverageClosed":true,"coverageClosedRevision":"{REV_NOW}""#),
                ),
            ],
            None,
        );

        let result = manager.open_requirements(&campaign).await.unwrap();
        set_cam4_parts(None);

        assert_eq!(chats.get(), 0);
        assert_eq!(result.open, [refill.encoded]);
        // …and a closure stamped earlier by the word match is withdrawn, so the report cannot
        // call the row delivered beside a NOT DELIVERED headline.
        let sprint = sprint_of(&campaign);
        assert_ne!(sprint.evidence.coverage_closed, Some(true));
        assert_eq!(sprint.evidence.coverage_closed_revision, None);
    });
}

#[test]
fn a_pass_on_another_revision_a_superseded_check_or_a_weak_one_closes_nothing() {
    run_test(async {
        let old = judged(
            "req-001-aaaa",
            TURNS_RED,
            RequirementStatus::Passing,
            pass(REV_OLD),
        );
        let mut superseded = judged(
            "req-002-bbbb",
            CLEARS,
            RequirementStatus::Passing,
            pass(REV_NOW),
        );
        superseded.checks = vec![test_check("req-002-bbbb", Some(9.0), None)];
        let mut weak = judged(
            "req-003-cccc",
            HOLDS,
            RequirementStatus::Passing,
            pass(REV_NOW),
        );
        weak.checks = vec![test_check("req-003-cccc", None, Some("asserts a literal"))];
        let paths = paths(Some(ScopeGateMode::On), false);
        let campaign = campaign_with(
            &paths,
            Some(ledger_of(vec![
                old.clone(),
                superseded.clone(),
                weak.clone(),
            ])),
            vec![built()],
            None,
        );

        let result = paths.manager.open_requirements(&campaign).await.unwrap();
        set_cam4_parts(None);

        assert!(paths.asked.borrow().is_empty());
        assert_eq!(result.open, [old.encoded, superseded.encoded, weak.encoded]);
    });
}

#[test]
fn holds_every_blocking_row_not_only_those_a_coverage_sprint_carries() {
    run_test(async {
        let fault = judged(
            "req-004-fault",
            "A held train shows a hold marker until released.",
            RequirementStatus::CheckFault,
            pass(REV_NOW),
        );
        let mut none = row("req-003-none", HOLDS);
        none.owner = None;
        let mut waived = row("req-005-waived", "Signals must never sit inside a tunnel.");
        waived.status = RequirementStatus::Waived;
        waived.waiver = Some(RowWaiver {
            user_id: "owner".into(),
            at_ms: 1.0,
            reason: js("deferred"),
        });
        let mut excluded = row(
            "req-006-excluded",
            "Networked dispatch is shared between players.",
        );
        excluded.status = RequirementStatus::Excluded;
        excluded.excluded_because = Some(js("excluded by the plan"));
        let mut kpi = row(
            "req-007-kpi",
            "Week-5 returners must exceed 38% of installs.",
        );
        kpi.kind = RequirementKind::Aspiration;
        let mut look = row("req-008-look", "The signal lamps should feel vintage.");
        look.kind = RequirementKind::Judgement;
        let rows = vec![
            judged(
                "req-001-pass",
                TURNS_RED,
                RequirementStatus::Passing,
                pass(REV_NOW),
            ),
            judged(
                "req-002-fail",
                CLEARS,
                RequirementStatus::Failing,
                fail(REV_NOW),
            ),
            none,
            fault,
            waived,
            excluded,
            kpi,
            look,
        ];
        let paths = paths(Some(ScopeGateMode::On), false);
        let campaign = campaign_with(&paths, Some(ledger_of(rows)), vec![built()], None);

        let result = paths.manager.open_requirements(&campaign).await.unwrap();
        set_cam4_parts(None);

        let open: Vec<String> = result
            .open
            .iter()
            .map(|e| lossy(&requirement_text(e.clone()).unwrap()))
            .collect();
        assert_eq!(
            open,
            [
                CLEARS,
                HOLDS,
                "A held train shows a hold marker until released."
            ]
        );
    });
}

#[test]
fn a_coverage_sprint_that_carries_no_row_still_goes_to_the_resolver_and_only_that_one() {
    run_test(async {
        let refill = refill_failing();
        let capability = js("work no tool was available for: audio generator unavailable");
        let paths = paths(Some(ScopeGateMode::On), false);
        let campaign = campaign_with(
            &paths,
            Some(ledger_of(vec![refill.clone()])),
            vec![
                built(),
                coverage_sprint("mcov1", &refill.encoded, ""),
                coverage_sprint("mcov2", &capability, ""),
            ],
            None,
        );

        let result = paths.manager.open_requirements(&campaign).await.unwrap();
        set_cam4_parts(None);

        assert_eq!(paths.asked.borrow().concat(), [capability]);
        assert_eq!(result.open, [refill.encoded]);
        assert_ne!(sprint_of(&campaign).evidence.coverage_closed, Some(true));
    });
}

#[test]
fn binds_a_sprint_to_its_row_by_the_rows_lineage() {
    run_test(async {
        let mut current = judged(
            "req-002-new",
            CLEARS,
            RequirementStatus::Failing,
            fail(REV_NOW),
        );
        current.encoded = encoded("req-002-new", CLEARS, "req-002-old", 2.0);
        let older_wording = encoded(
            "req-002-old",
            "A signal clears only when the next block is empty.",
            "req-002-old",
            1.0,
        );
        let paths = paths(Some(ScopeGateMode::On), false);
        let campaign = campaign_with(
            &paths,
            Some(ledger_of(vec![current.clone()])),
            vec![built(), coverage_sprint("mcov1", &older_wording, "")],
            None,
        );

        let result = paths.manager.open_requirements(&campaign).await.unwrap();
        set_cam4_parts(None);

        assert!(paths.asked.borrow().is_empty());
        assert_eq!(result.open, [current.encoded]);
    });
}

#[test]
fn on_a_tree_with_uncommitted_changes_no_row_closes_and_the_reason_is_given() {
    run_test(async {
        let refill = refill_passing();
        let paths = paths(Some(ScopeGateMode::On), true);
        let campaign = campaign_with(
            &paths,
            Some(ledger_of(vec![refill.clone()])),
            vec![built(), coverage_sprint("mcov1", &refill.encoded, "")],
            None,
        );

        let result = paths.manager.open_requirements(&campaign).await.unwrap();
        set_cam4_parts(None);

        assert_eq!(result.open, [refill.encoded]);
        assert!(lossy(&result.audit_failed.unwrap()).contains("uncommitted changes"));
        assert_ne!(sprint_of(&campaign).evidence.coverage_closed, Some(true));
    });
}

/// `it.each(cases)`: without an enforced ledger the resolver decides exactly as before.
fn the_resolver_decides(mode: Option<ScopeGateMode>, with_ledger: bool, unreadable: Option<bool>) {
    run_test(async move {
        let refill = refill_failing();
        let paths = paths(mode, false);
        let campaign = campaign_with(
            &paths,
            with_ledger.then(|| ledger_of(vec![refill.clone()])),
            vec![built(), coverage_sprint("mcov1", &refill.encoded, "")],
            unreadable,
        );
        // The case is the one it names: the flag is still on the copy that is judged, and with no
        // gate given the ledger closes nothing either.
        assert_eq!(campaign.with(|c| c.requirements_unreadable), unreadable);
        if mode.is_none() {
            assert!(campaign.with(|c| closing_ledger(&c.campaign, None).is_none()));
        }

        let result = paths.manager.open_requirements(&campaign).await.unwrap();
        set_cam4_parts(None);

        assert_eq!(paths.asked.borrow().len(), 1);
        assert!(result.open.is_empty());
        assert_eq!(sprint_of(&campaign).evidence.coverage_closed, Some(true));
    });
}

#[test]
fn the_resolver_decides_with_no_ledger_and_the_gate_on() {
    the_resolver_decides(Some(ScopeGateMode::On), false, None);
}

#[test]
fn the_resolver_decides_with_an_unreadable_ledger_and_the_gate_on() {
    the_resolver_decides(Some(ScopeGateMode::On), false, Some(true));
}

#[test]
fn the_resolver_decides_with_a_ledger_and_the_gate_off() {
    the_resolver_decides(Some(ScopeGateMode::Off), true, None);
}

#[test]
fn the_resolver_decides_with_a_ledger_and_the_gate_in_shadow() {
    the_resolver_decides(Some(ScopeGateMode::Shadow), true, None);
}

#[test]
fn the_resolver_decides_with_a_ledger_and_no_gate_wired() {
    the_resolver_decides(None, true, None);
}

#[test]
fn a_coverage_sprint_for_a_row_records_the_row_and_shows_its_words_check_and_last_result() {
    run_test(async {
        let mut refill = judged(
            "req-002-aaaa",
            CLEARS,
            RequirementStatus::Failing,
            result(
                REV_NOW,
                RowOutcome::Fail,
                "R2: signal aspect after the block cleared — Expected: Green But was: Red",
            ),
        );
        refill.label = Some(js("SG-02"));
        let paths = paths(Some(ScopeGateMode::On), false);
        let campaign = campaign_with(
            &paths,
            Some(ledger_of(vec![refill.clone()])),
            vec![built()],
            None,
        );

        let sprint = campaign
            .with(|c| {
                paths
                    .manager
                    .gap_sprint(&c.campaign, 1.0, 0, &refill.encoded)
            })
            .unwrap();
        set_cam4_parts(None);

        assert_eq!(sprint.spec.requirement_ids, Some(vec![refill.rid.clone()]));
        assert_eq!(sprint.spec.coverage_gap, Some(refill.encoded.clone()));
        let prompt = lossy(&sprint.spec.prompt);
        assert!(prompt.contains("SG-02"));
        assert!(prompt.contains(CLEARS));
        assert!(prompt.contains(&test_name("req-002-aaaa")));
        assert!(prompt.contains("Expected: Green But was: Red"));
        assert!(!prompt.contains('⟦'));
    });
}

#[test]
fn a_requirement_that_is_not_a_ledger_row_gets_the_same_sprint_as_before() {
    run_test(async {
        let paths = paths(Some(ScopeGateMode::On), false);
        let item = js("Shop: absent");
        let sprint = |ledger: Option<RequirementLedger>| {
            campaign_with(&paths, ledger, vec![built()], None)
                .with(|c| paths.manager.gap_sprint(&c.campaign, 1.0, 0, &item))
                .unwrap()
        };

        let with_ledger = sprint(Some(ledger_of(Vec::new())));
        let without = sprint(None);
        set_cam4_parts(None);

        assert_eq!(with_ledger.spec.requirement_ids, None);
        assert_eq!(with_ledger, without);
    });
}

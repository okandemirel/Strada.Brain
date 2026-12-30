//! Original cases earlier units left for this file, each under its original name:
//! `requirement-identity-closure.test.ts`, `requirement-identity-wiring.test.ts`,
//! `delivery-identity-wiring.test.ts` and the report cases of `visual-acceptance.test.ts`.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::model::{
    AttemptEvidence, Campaign, CampaignMilestone, CampaignState, DeliveryState, GateBudgets,
    MilestoneSpec, MilestoneStatus,
};
use sb_acceptance::campaign::requirement_identity::{
    GddRevision, ReconcileInput, RequirementIdentity, content_fingerprint, encode_requirement,
    identify_requirements, requirement_text,
};
use sb_acceptance::campaign::types::PlannedLadder;
use sb_acceptance::campaign::visual_conformance::{
    AcceptanceOptions, FrameSelection, VisualCheckStatus, VisualConformance, visual_acceptance,
};
use sb_budget::campaign::campaign_billing::{campaign_billing, planning_billing};
use sb_js::JsString;
use sb_replay::TempDir;

use super::super::CampaignCell;
use super::super::CampaignManager;
use super::super::ledger_sync::{requirement_key, restore_legacy_wordings};
use super::super::planning::CampaignPlanning;
use super::tests::{bare_manager, fixed_tree};
use crate::Error;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};

/// The planner the cases fake: every requirement stays open (but those naming `closes`), the
/// audit answers `audit`.
#[derive(Default)]
struct Planner {
    closes: &'static str,
    audit: Vec<JsString>,
    asked: RefCell<Vec<Vec<String>>>,
    revisions: RefCell<Vec<Option<String>>>,
    billed: RefCell<Vec<Option<String>>>,
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for Planner {
    async fn plan_milestones(
        &self,
        _: &JsString,
        _: Option<&JsString>,
        _: Option<&JsString>,
        _: Option<sb_config::config::scope_gate_mode::ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        unimplemented!()
    }
    async fn complete(&self, _: &str, _: &JsString) -> Result<JsString, Error> {
        unimplemented!()
    }
    async fn resolve_coverage_gaps(
        &self,
        _: &JsString,
        requirements: &[JsString],
        _: &[CoverageMilestone],
        options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        self.billed
            .borrow_mut()
            .push(campaign_billing(planning_billing()).campaign_id);
        let texts: Vec<String> = requirements.iter().map(shown).collect();
        let (closed, open) = requirements
            .iter()
            .cloned()
            .partition(|r| !self.closes.is_empty() && shown(r).contains(self.closes));
        self.asked.borrow_mut().push(texts);
        self.revisions
            .borrow_mut()
            .push(options.and_then(|o| o.revision.clone()));
        Ok(CoverageGaps {
            closed,
            open,
            unasked: Vec::new(),
        })
    }
    async fn audit_coverage(
        &self,
        _: &JsString,
        _: &[CoverageMilestone],
        _: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        Ok(self.audit.clone())
    }
}

const REV_NOW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn shown(text: &JsString) -> String {
    requirement_text(text).unwrap().to_string_lossy()
}

struct Case {
    _dir: TempDir,
    manager: Rc<CampaignManager>,
    planner: Rc<Planner>,
}

fn case(planner: Planner) -> Case {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_owned();
    let planner = Rc::new(planner);
    let manager = bare_manager(&root, "/nonexistent-project-root", planner.clone());
    fixed_tree(&manager, REV_NOW);
    Case {
        _dir: dir,
        manager,
        planner,
    }
}

fn campaign(id: &str, gdd: &str, milestones: Vec<CampaignMilestone>) -> Campaign {
    Campaign {
        id: id.to_owned(),
        chat_id: "chat".into(),
        channel_type: "cli".into(),
        user_id: "u1".into(),
        conversation_id: None,
        project_root: "/nonexistent-project-root".into(),
        state: CampaignState::Executing,
        idea_text: None,
        started_from: None,
        gdd_path: None,
        gdd_to_confirm: None,
        plan_coverage: None,
        gdd_text: Some(gdd.into()),
        gdd_sha256: None,
        gdd_revision: None,
        draft_task_id: None,
        draft_attempts: 0.0,
        draft_deferred_since: None,
        milestones,
        current_milestone: 0.0,
        created_at: 1.0,
        updated_at: 1.0,
        last_error: None,
        auto_revive_at: None,
        stop_requested_at: None,
        stop_generation: None,
        requirements: None,
        requirements_unreadable: None,
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState::default(),
    }
}

fn row(
    id: &str,
    title: &str,
    prompt: &str,
    gap: Option<&JsString>,
    status: MilestoneStatus,
) -> CampaignMilestone {
    CampaignMilestone {
        spec: MilestoneSpec {
            id: id.to_owned(),
            title: title.into(),
            prompt: prompt.into(),
            coverage_gap: gap.cloned(),
            ..MilestoneSpec::default()
        },
        status,
        evidence: AttemptEvidence::default(),
        budgets: GateBudgets {
            attempts: 2.0,
            ..GateBudgets::default()
        },
    }
}

fn document(sha: char, revision: f64) -> GddRevision {
    GddRevision {
        sha256: Some(std::iter::repeat_n(sha, 64).collect()),
        revision: Some(revision),
    }
}

fn identified(
    previous: Option<&[RequirementIdentity]>,
    text: &str,
    gdd: &GddRevision,
) -> (Vec<RequirementIdentity>, JsString) {
    let mut out = identify_requirements(&ReconcileInput {
        previous: previous.unwrap_or_default().to_vec(),
        texts: vec![text.into()],
        gdd: Some(gdd.clone()),
        ..ReconcileInput::default()
    })
    .unwrap();
    (out.result.identities, out.encoded.remove(0))
}

/// `levelCountPair`: the requirement closed at 13 levels and reopened at 20.
fn level_count_pair() -> (JsString, JsString) {
    let (before, closed) = identified(None, "Level count: 13 levels", &document('c', 1.0));
    let (_, reopened) = identified(Some(&before), "Level count: 20 levels", &document('d', 2.0));
    (closed, reopened)
}

fn key(text: &JsString) -> String {
    requirement_key(text).unwrap().to_string_lossy()
}

#[test]
fn a_reopened_requirement_does_not_share_its_closed_predecessors_key() {
    let (closed, reopened) = level_count_pair();
    assert_ne!(key(&reopened), key(&closed));
}

#[test]
fn a_cosmetic_rewording_still_shares_the_key_so_the_repair_budget_survives_it() {
    let (before, first) = identified(
        None,
        "The player can save and load progress",
        &document('c', 1.0),
    );
    let (_, reworded) = identified(
        Some(&before),
        "the player can save and load progress.",
        &document('d', 2.0),
    );
    assert_eq!(key(&reworded), key(&first));
}

#[test]
fn keys_scheduling_and_the_repair_budget_on_the_id_not_the_wording() {
    let gdd = document('a', 3.0);
    let (before, first) = identified(None, "The player can save and load progress", &gdd);
    let (_, reworded) = identified(
        Some(&before),
        "the player can save and load progress.",
        &document('b', 4.0),
    );
    assert_eq!(key(&first), key(&reworded));
    let (_, other) = identified(None, "The player can save and load settings", &gdd);
    assert_ne!(key(&other), key(&first));
    assert_eq!(
        key(&"Plain old requirement, attempt 1".into()),
        key(&"Plain old requirement, attempt 2".into())
    );
}

#[test]
fn never_shows_the_id_to_a_worker_or_a_person() {
    let c = case(Planner::default());
    let mut held = campaign("c", "", Vec::new());
    held.gdd_path = Some("docs/GDD.md".into());
    let (_, encoded) = identified(None, "The player can win a session", &document('a', 3.0));
    assert!(encoded.to_string_lossy().contains("rid:"));
    let sprint = c.manager.gap_sprint(&held, 2.0, 0, &encoded).unwrap();
    assert_eq!(sprint.spec.coverage_gap.as_ref(), Some(&encoded));
    assert!(!sprint.spec.title.to_string_lossy().contains("rid:"));
    assert!(!sprint.spec.prompt.to_string_lossy().contains("rid:"));
    assert!(
        sprint
            .spec
            .prompt
            .to_string_lossy()
            .contains(&shown(&encoded))
    );
}

#[test]
fn a_legacy_plain_requirement_is_shown_and_stored_exactly_as_it_was() {
    let c = case(Planner::default());
    let mut held = campaign("c", "", Vec::new());
    held.gdd_path = Some("docs/GDD.md".into());
    let plain: JsString = "A plain requirement nobody stamped".into();
    let sprint = c.manager.gap_sprint(&held, 2.0, 0, &plain).unwrap();
    assert_eq!(sprint.spec.coverage_gap.as_ref(), Some(&plain));
    for text in [&sprint.spec.title, &sprint.spec.prompt] {
        assert!(
            text.to_string_lossy()
                .contains("A plain requirement nobody stamped")
        );
    }
}

#[test]
fn keys_on_the_lineage_and_this_wordings_content_deterministically() {
    let identity = |id: &str, text: &str| {
        encode_requirement(&RequirementIdentity {
            id: id.to_owned(),
            lineage: "req-1-abcdef".to_owned(),
            text: text.into(),
            ..RequirementIdentity::default()
        })
        .unwrap()
    };
    let encoded = identity("req-1-abcdef", "Hand-built identity");
    let fingerprint = content_fingerprint("Hand-built identity").unwrap();
    assert_eq!(key(&encoded), format!("req:req-1-abcdef#{fingerprint}"));
    let changed = identity("req-2-fedcba", "Hand-built identity, twice");
    assert_ne!(key(&changed), key(&encoded));
    let cosmetic = identity("req-2-fedcba", "**hand-built identity.**");
    assert_eq!(key(&cosmetic), key(&encoded));
}

#[test]
fn the_resolver_is_asked_for_the_campaign_its_calls_are_booked_to_that_campaign() {
    let (_, reopened) = level_count_pair();
    let c = case(Planner::default());
    let held = CampaignCell::new(
        campaign(
            "c-73",
            "# GDD",
            vec![row(
                "mcov1",
                "Coverage completion 1.1 — Level count",
                "- Level count: 20 levels\n",
                Some(&reopened),
                MilestoneStatus::Failed,
            )],
        )
        .into(),
    );
    sb_rt::run(async move {
        c.manager.open_requirements(&held).await.unwrap();
        assert_eq!(*c.planner.billed.borrow(), [Some("c-73".to_owned())]);
    })
    .unwrap();
}

#[test]
fn closure_asks_about_the_wording_the_document_asks_for_now_and_closes_only_that_one() {
    let (closed, reopened) = level_count_pair();
    let c = case(Planner {
        closes: "13 levels",
        ..Planner::default()
    });
    let mut first = row(
        "mcov1",
        "Coverage completion 1.1 — Level count",
        "- Level count: 13 levels\n",
        Some(&closed),
        MilestoneStatus::Green,
    );
    first.evidence.coverage_closed = Some(true);
    first.evidence.coverage_closed_revision = Some(REV_NOW.to_owned());
    let second = row(
        "mcov2",
        "Coverage completion 2.1 — Level count",
        "- Level count: 20 levels\n",
        Some(&reopened),
        MilestoneStatus::Failed,
    );
    let held = CampaignCell::new(campaign("c-28", "# GDD", vec![first, second]).into());
    sb_rt::run(async move {
        let result = c.manager.open_requirements(&held).await.unwrap();
        assert!(
            c.planner
                .asked
                .borrow()
                .concat()
                .join(" | ")
                .contains("20 levels")
        );
        let open: Vec<String> = result.open.iter().map(shown).collect();
        assert!(
            open.contains(&"Level count: 20 levels".to_owned()),
            "{open:?}"
        );
        held.with(|s| {
            assert_ne!(s.milestones[1].evidence.coverage_closed, Some(true));
            assert_eq!(s.milestones[0].evidence.coverage_closed, Some(true));
        });
    })
    .unwrap();
}

#[test]
fn asks_with_the_newest_wording_when_one_requirement_has_several_sprints() {
    let (first, one) = identified(None, "Shop: absent", &document('c', 1.0));
    let (_, tidied) = identified(Some(&first), "- **Shop**", &document('d', 2.0));
    let c = case(Planner::default());
    let sprint = |id: &str, gap: &JsString| {
        let text = shown(gap);
        row(
            id,
            &format!("Coverage completion — {text}"),
            &format!("- {text}\n"),
            Some(gap),
            MilestoneStatus::Failed,
        )
    };
    let held = CampaignCell::new(
        campaign(
            "c-28d",
            "# GDD",
            vec![sprint("mcov1", &one), sprint("mcov2", &tidied)],
        )
        .into(),
    );
    sb_rt::run(async move {
        c.manager.open_requirements(&held).await.unwrap();
        assert_eq!(*c.planner.asked.borrow(), [vec!["- **Shop**".to_owned()]]);
    })
    .unwrap();
}

#[test]
fn tells_the_resolver_which_tree_it_is_judging_so_carried_evidence_can_be_held_against_it() {
    let (_, encoded) = identified(None, "Shop: absent", &document('c', 1.0));
    let c = case(Planner::default());
    let held = CampaignCell::new(
        campaign(
            "c-28c",
            "# GDD",
            vec![row(
                "mcov1",
                "Coverage completion 1.1 — Shop",
                "- Shop: absent\n",
                Some(&encoded),
                MilestoneStatus::Failed,
            )],
        )
        .into(),
    );
    sb_rt::run(async move {
        c.manager.open_requirements(&held).await.unwrap();
        assert_eq!(*c.planner.revisions.borrow(), [Some(REV_NOW.to_owned())]);
    })
    .unwrap();
}

#[test]
fn an_unchanged_requirement_closed_on_this_tree_is_never_re_asked() {
    let (_, encoded) = identified(
        None,
        "Save progress across restarts: absent",
        &document('c', 1.0),
    );
    let c = case(Planner::default());
    let mut closed = row(
        "mcov1",
        "Coverage completion 1.1 — Save",
        "- Save progress across restarts\n",
        Some(&encoded),
        MilestoneStatus::Failed,
    );
    closed.evidence.coverage_closed = Some(true);
    closed.evidence.coverage_closed_revision = Some(REV_NOW.to_owned());
    let held = CampaignCell::new(campaign("c-28b", "# GDD", vec![closed]).into());
    sb_rt::run(async move {
        let result = c.manager.open_requirements(&held).await.unwrap();
        assert!(c.planner.asked.borrow().is_empty());
        assert!(result.open.is_empty());
        assert_eq!(
            held.with(|s| s.milestones[0].evidence.coverage_closed),
            Some(true)
        );
    })
    .unwrap();
}

/// The audit lists `legacy` again, as a stamped requirement, while `sprint` runs for it.
fn relisted(id: &str, gdd: &str, legacy: &str, sprint: CampaignMilestone) {
    let (_, stamped) = identified(None, legacy, &document('e', 1.0));
    let c = case(Planner {
        audit: vec![stamped],
        ..Planner::default()
    });
    let done = row("m1", "Sprint A", "build it", None, MilestoneStatus::Green);
    let mut held = campaign(id, gdd, vec![done, sprint.clone()]);
    held.gdd_sha256 = document('e', 1.0).sha256;
    held.gdd_revision = Some(1.0);
    let held = CampaignCell::new(held.into());
    sb_rt::run(async move {
        let sprints = c.manager.build_coverage_remediation(&held).await.unwrap();
        assert!(sprints.unwrap_or_default().is_empty());
        held.with(|s| {
            let note = s.delivery.coverage_audit_note.clone().unwrap_or_default();
            assert!(note.to_string_lossy().contains("already have sprints"));
            assert_eq!(s.milestones[1].spec.coverage_gap, sprint.spec.coverage_gap);
        });
    })
    .unwrap();
}

const LEGACY: &str = "Save system: no milestone implemented it";

#[test]
fn the_audits_re_listing_of_a_running_legacy_gap_is_not_a_second_sprint() {
    let sprint = row(
        "mcov1",
        &format!("Coverage completion 1.1 — {LEGACY}"),
        &format!("- {LEGACY}\n"),
        Some(&LEGACY.into()),
        MilestoneStatus::Running,
    );
    relisted("c-29", "# GDD\n\nThe game saves progress.", LEGACY, sprint);
}

#[test]
fn the_audits_re_listing_of_a_prompt_only_requirement_is_not_a_second_sprint() {
    let legacy = "Audio: no milestone implemented it";
    let sprint = row(
        "mcov1",
        "Coverage completion 1.1 — Audio",
        &format!(
            "The build's milestone ladder finished, but auditing it found this undelivered:\n- {legacy}\n\nImplement it."
        ),
        None,
        MilestoneStatus::Running,
    );
    relisted("c-r14-9", "# GDD\n\nThe game has music.", legacy, sprint);
}

fn restore(held: &Campaign, named: JsString) -> Vec<JsString> {
    let pending = held.delivery.pending_coverage_gaps.as_deref();
    restore_legacy_wordings(&held.milestones, pending, &[named]).unwrap()
}

#[test]
fn the_queue_is_held_to_the_same_rule_as_the_milestones_in_the_same_pass() {
    let queued: JsString = "Shop: absent".into();
    let mut held = campaign(
        "c-29",
        "# GDD",
        vec![row(
            "mcov1",
            "Coverage completion 1.1 — Save",
            &format!("- {LEGACY}\n"),
            Some(&LEGACY.into()),
            MilestoneStatus::Running,
        )],
    );
    held.delivery.pending_coverage_gaps = Some(vec![queued.clone()]);
    let (_, stamped) = identified(None, "Shop: absent", &document('c', 1.0));
    assert!(stamped.to_string_lossy().contains("rid:"));
    let restored = restore(&held, stamped);
    assert_eq!(restored, std::slice::from_ref(&queued));
    assert_eq!(key(&restored[0]), key(&queued));
    let (_, other) = identified(None, "Boss: absent", &document('c', 1.0));
    let kept = restore(&held, other);
    assert!(kept[0].to_string_lossy().contains("rid:"));
}

/// `gate(project(settings), gddText)`: the structure measurement over a made-up project.
fn gate(settings: Option<&[&str]>, gdd: &str) -> (String, String, Vec<(String, String)>) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_owned();
    std::fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
    std::fs::create_dir_all(dir.join("Assets/Scripts")).unwrap();
    std::fs::write(dir.join("Assets/Scripts/Beam.cs"), "public class Beam {}").unwrap();
    if let Some(settings) = settings {
        std::fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            settings.join("\n"),
        )
        .unwrap();
    }
    let manager = bare_manager(&root, &root, Rc::new(Planner::default()));
    let held = campaign("c_identity", gdd, Vec::new());
    let verdict = manager.measure_delivery_structure(&held).unwrap();
    let lines: Vec<String> = verdict
        .lines
        .iter()
        .map(JsString::to_string_lossy)
        .collect();
    let assumed = manager
        .storage
        .list_assumptions("c_identity")
        .unwrap()
        .into_iter()
        .map(|a| (a.kind, a.what.to_string_lossy()))
        .collect();
    (
        verdict.refusal.unwrap_or_default(),
        lines.join("\n"),
        assumed,
    )
}

const HANDHELD_GDD: &str =
    "# Harbor Light\n\nAn Android game, portrait only. The player taps a buoy.\n";

#[test]
fn refuses_a_handheld_delivery_whose_project_has_no_identity() {
    let (refusal, _, _) = gate(
        Some(&[
            "PlayerSettings:",
            "  companyName: DefaultCompany",
            "  productName: Harbor Light",
            "  defaultScreenOrientation: 1",
            "  applicationIdentifier: {}",
        ]),
        HANDHELD_GDD,
    );
    assert!(refusal.contains("handheld"), "{refusal}");
    assert!(refusal.contains("ProjectSettings/ProjectSettings.asset"));
}

#[test]
fn lets_an_identified_project_past_and_says_what_it_measured() {
    let (refusal, lines, _) = gate(
        Some(&[
            "PlayerSettings:",
            "  companyName: Harbor Works",
            "  productName: Harbor Light",
            "  defaultScreenOrientation: 1",
            "  applicationIdentifier:",
            "    Android: com.harborworks.harborlight",
        ]),
        HANDHELD_GDD,
    );
    assert!(!refusal.contains("handheld"), "{refusal}");
    assert!(lines.contains("com.harborworks.harborlight"), "{lines}");
    assert!(lines.contains("Orientation: portrait"), "{lines}");
}

#[test]
fn adds_no_line_at_all_when_the_project_has_no_settings_file_to_read() {
    let (refusal, lines, _) = gate(None, HANDHELD_GDD);
    assert!(!refusal.contains("handheld"), "{refusal}");
    assert!(!lines.contains("app identity"), "{lines}");
}

#[test]
fn records_the_choice_the_document_never_made_with_what_measured_it() {
    let (_, _, assumed) = gate(
        Some(&[
            "PlayerSettings:",
            "  companyName: Harbor Works",
            "  defaultScreenOrientation: 2",
            "  applicationIdentifier:",
            "    Android: com.harborworks.harborlight",
        ]),
        "# Harbor Light\n\nAn Android game. The player taps a buoy.\n",
    );
    assert_eq!(
        assumed,
        [("platform".to_owned(), "screen orientation".to_owned())]
    );
}

// `visual-acceptance.test.ts`, "the delivery report the user reads".

/// A look the model judged, or none.
fn report_for(look: Option<(bool, &str, AcceptanceOptions)>) -> String {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_owned();
    let manager = bare_manager(&root, &root, Rc::new(Planner::default()));
    fixed_tree(&manager, REV_NOW);
    let mut sprint = row("m0", "Sprint 0", "p", None, MilestoneStatus::Green);
    sprint.budgets.attempts = 1.0;
    sprint.evidence.visual_verdict = look.map(|(matches, detail, opts)| {
        let frame = FrameSelection {
            path: Some("/proj/Recordings/f.png".into()),
            captured_at_ms: Some(10.0),
            reason: None,
            truncated: None,
        };
        let checked = VisualConformance {
            status: VisualCheckStatus::Checked,
            detail: detail.into(),
            matches: Some(matches),
            frame_path: frame.path.clone(),
            provider: Some("anthropic".into()),
            reason: None,
        };
        visual_acceptance(&checked, &frame, opts)
    });
    let mut held = campaign("c1", "", vec![sprint]);
    held.gdd_text = None;
    held.state = CampaignState::Done;
    let held = CampaignCell::new(held.into());
    sb_rt::run(async move {
        manager
            .build_delivery_report(&held, false)
            .await
            .unwrap()
            .to_string_lossy()
    })
    .unwrap()
}

#[test]
fn a_delivery_nobody_looked_at_says_so() {
    let report = report_for(None);
    for said in [
        "Does it look like the GDD?",
        "VISUAL ACCEPTANCE NOT MEASURED",
        "NEVER judged against the GDD",
    ] {
        assert!(report.contains(said), "{report}");
    }
}

#[test]
fn a_refused_look_that_outlived_its_bounce_is_delivered_with_the_refusal_in_the_report() {
    let report = report_for(Some((
        false,
        "grey boxes, not the painted village",
        AcceptanceOptions {
            unresolved: true,
            bounces: Some(1.0),
        },
    )));
    for said in ["NO MATCH", "grey boxes", "refusal STANDS", "REFUSED it"] {
        assert!(report.contains(said), "{report}");
    }
    assert!(!report.contains("VISUAL ACCEPTANCE NOT MEASURED"));
}

#[test]
fn an_accepted_look_neither_hides_nor_caveats_itself() {
    let report = report_for(Some((
        true,
        "low-poly cliffs in grey-blue, as described",
        AcceptanceOptions::default(),
    )));
    assert!(report.contains("VISUAL ACCEPTANCE: MATCH"), "{report}");
    assert!(!report.contains("NOT MEASURED"), "{report}");
    assert!(!report.contains("REFUSED"), "{report}");
}

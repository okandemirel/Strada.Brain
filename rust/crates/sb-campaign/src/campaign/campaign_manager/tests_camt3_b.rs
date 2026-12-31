//! `campaign-manager.test.ts`, lines 8145 to 9822 (8246 and 8257 are in part a).

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::model::{
    AttemptEvidence, Campaign, CampaignMilestone, CampaignState, DeliveryState, GateBudgets,
    MilestoneSpec, MilestoneStatus, PlaceholderArt, TestRunSource, VisualEvidence,
};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, IncomingMessage,
};
use sb_contracts::tasks::types::TaskStatus;
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
use sb_providers::agents::review::codex_second_opinion::SecondOpinion;
use sb_values::tasks::interruption::SYSTEM_INTERRUPTION_MARKER;

use super::manager::{CampaignManagerOptions, IndependentReviewer};
use super::settle::time_box::strip_time_box_directives;
use super::tests_camt3_support::*;
use crate::Error;
use crate::campaign::campaign_planner::GDD_AUDIT_FULL_CHARS;

// ---------------------------------------------------------------- helpers

const UNITY_HEADER: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const CAMERA_DOC: &str = "--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: 0\n";
const GREEN_DETAIL_83: &str =
    "PlayMode verification passed: 83 of 83 tests passed (unfiltered — the whole PlayMode suite)";

/// What this part adds to the harness; a trait, so that the names stay this file's own.
trait PartB {
    fn campaign(&self, id: &str) -> Campaign;
    fn state(&self, id: &str) -> CampaignState;
    fn error(&self, id: &str) -> String;
    fn milestone(&self, id: &str, i: usize) -> CampaignMilestone;
    fn edit(&self, id: &str, change: impl FnOnce(&mut Campaign));
    fn begin(&self, gdd: &str) -> String;
    fn idea(&self, text: &str) -> String;
    async fn wait_state(&self, id: &str, state: CampaignState);
    async fn to_final_sprint(&self);
    fn prompt_of(&self, i: usize) -> String;
    fn first_text(&self, part: &str) -> String;
    fn count_told(&self, part: &str) -> usize;
    async fn revive(&self) -> bool;
    fn with_gate(&self, o: &mut CampaignManagerOptions);
    fn with_slow_messenger(&self, o: &mut CampaignManagerOptions);
    fn put_asset(&self, rel: &str, body: &str, guid: Option<&str>);
    fn write_slop_project(&self);
    fn write_built_project(&self);
    async fn run_ladder_to_delivery(&self) -> String;
}

impl PartB for Harness {
    /// `storage.get(id)!`.
    fn campaign(&self, id: &str) -> Campaign {
        self.stored(id).campaign
    }

    fn state(&self, id: &str) -> CampaignState {
        self.campaign(id).state
    }

    fn error(&self, id: &str) -> String {
        self.campaign(id).last_error.unwrap().to_string_lossy()
    }

    fn milestone(&self, id: &str, i: usize) -> CampaignMilestone {
        self.campaign(id).milestones[i].clone()
    }

    /// `storage.get(id)`, changed and saved.
    fn edit(&self, id: &str, change: impl FnOnce(&mut Campaign)) {
        let mut stored = self.stored(id);
        change(&mut stored.campaign);
        self.save(&stored);
    }

    fn begin(&self, gdd: &str) -> String {
        self.start(gdd).with(|c| c.id.clone())
    }

    fn idea(&self, text: &str) -> String {
        self.manager()
            .start_from_idea(&ctx(), &text.into())
            .unwrap()
            .with(|c| c.id.clone())
    }

    async fn wait_state(&self, id: &str, state: CampaignState) {
        self.wait_for(|| self.state(id) == state).await;
    }

    async fn to_final_sprint(&self) {
        self.wait_submitted(1).await;
        self.settle("sprint A done");
        self.wait_submitted(2).await;
        self.settle("sprint B done");
        self.wait_submitted(3).await;
    }

    fn prompt_of(&self, i: usize) -> String {
        self.tasks().prompt(i)
    }

    /// The first message that includes `part`.
    fn first_text(&self, part: &str) -> String {
        self.texts().into_iter().find(|t| t.contains(part)).unwrap()
    }

    fn count_told(&self, part: &str) -> usize {
        self.texts().iter().filter(|t| t.contains(part)).count()
    }

    async fn revive(&self) -> bool {
        self.manager()
            .try_handle_revive("cli-local", &"kampanya devam".into(), None, None)
            .await
            .unwrap()
    }

    /// The four collaborators most of the tests' own managers are given.
    fn with_gate(&self, o: &mut CampaignManagerOptions) {
        self.with_suite(o);
        self.with_compile(o);
        self.with_builder(o);
        self.with_player(o);
    }

    /// A messenger whose send takes a real channel round trip of 5 ms.
    fn with_slow_messenger(&self, o: &mut CampaignManagerOptions) {
        let knobs = self.knobs.clone();
        o.messenger = Rc::new(move |chat_id, text| {
            let knobs = knobs.clone();
            Box::pin(async move {
                knobs.messages.borrow_mut().push(Told {
                    chat_id,
                    text: text.to_string_lossy(),
                });
                sleep(5.0).await;
                Ok(())
            })
        });
    }

    /// `writeFileSync` of a file and the `.meta` sidecar Unity addresses it by.
    fn put_asset(&self, rel: &str, body: &str, guid: Option<&str>) {
        let path = format!("{}/{rel}", self.project_root);
        write(&path, body);
        if let Some(guid) = guid {
            write(
                format!("{path}.meta"),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            );
        }
    }

    /// The delivered test-game shape: a scene with a camera and nothing else.
    fn write_slop_project(&self) {
        self.put_asset(
            "ProjectSettings/EditorBuildSettings.asset",
            &format!(
                "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Grove.unity\n    guid: {}0\n",
                "a".repeat(31)
            ),
            None,
        );
        self.put_asset(
            "Assets/Scenes/Grove.unity",
            &format!("{UNITY_HEADER}{CAMERA_DOC}"),
            Some("5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5"),
        );
        let sapling = format!(
            "{UNITY_HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Sapling\n--- !u!212 &8\nSpriteRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 2100000, guid: aaaabbbbccccddddeeeeffff00001111, type: 2}}\n  m_Sprite: {{fileID: 21300000, guid: 22222222222222222222222222222222, type: 3}}\n"
        );
        self.put_asset(
            "Assets/Prefabs/Sapling.prefab",
            &sapling,
            Some("11111111111111111111111111111111"),
        );
        self.put_asset(
            "Assets/Art/sapling.png",
            "pixels",
            Some("22222222222222222222222222222222"),
        );
        self.put_asset(
            "Assets/Scripts/OrchardBuilder.cs",
            "class OrchardBuilder { void B() { GameObject.CreatePrimitive(PrimitiveType.Capsule); } }",
            Some("66666666666666666666666666666666"),
        );
    }

    /// The same project with the prefab actually placed in the shipped scene.
    fn write_built_project(&self) {
        self.write_slop_project();
        self.put_asset(
            "Assets/Scenes/Grove.unity",
            &format!(
                "{UNITY_HEADER}{CAMERA_DOC}--- !u!1001 &1001\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: 11111111111111111111111111111111, type: 3}}\n"
            ),
            Some("5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5"),
        );
    }

    async fn run_ladder_to_delivery(&self) -> String {
        let id = self.begin("# GDD");
        self.to_final_sprint().await;
        id
    }
}

/// `vi.waitFor(..).catch(() => undefined)`: gives up after 60 s without failing.
async fn wait_quietly(what: impl Fn() -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !what() && std::time::Instant::now() < until {
        sleep(50.0).await;
    }
}

/// The `try`/`finally` of an outage test: `name` is down for the chain that is `[name]`.
struct Chain {
    registry: ProviderHealthRegistry,
    name: &'static str,
}

impl Chain {
    fn declare(h: &Harness, name: &'static str) -> Self {
        h.health.clear_provider_state(name);
        set_live_chain_member_names(&[name.to_owned()]);
        Self {
            registry: h.health.clone(),
            name,
        }
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        set_live_chain_member_names(&[]);
        self.registry.clear_provider_state(self.name);
    }
}

fn milestone_literal(
    id: &str,
    title: &str,
    prompt: &str,
    status: MilestoneStatus,
    attempts: f64,
) -> CampaignMilestone {
    CampaignMilestone {
        spec: MilestoneSpec {
            id: id.to_owned(),
            title: title.into(),
            prompt: prompt.into(),
            ..MilestoneSpec::default()
        },
        status,
        evidence: AttemptEvidence::default(),
        budgets: GateBudgets {
            attempts,
            ..GateBudgets::default()
        },
    }
}

/// An object literal of a campaign: what it does not name is absent.
fn campaign_literal(id: &str, state: CampaignState, root: &str) -> Campaign {
    let now = now_ms();
    Campaign {
        id: id.to_owned(),
        chat_id: "cli-local".into(),
        channel_type: "cli".into(),
        user_id: "u1".into(),
        conversation_id: None,
        project_root: root.to_owned(),
        state,
        idea_text: None,
        started_from: None,
        gdd_path: None,
        gdd_to_confirm: None,
        plan_coverage: None,
        gdd_text: None,
        gdd_sha256: None,
        gdd_revision: None,
        draft_task_id: None,
        draft_attempts: 0.0,
        draft_deferred_since: None,
        milestones: Vec::new(),
        current_milestone: 0.0,
        created_at: now,
        updated_at: now,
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

/// `auditCoverage: vi.fn().mockResolvedValueOnce(first).mockResolvedValue([])`.
fn audit_once(first: Vec<String>) -> Rc<FakePlanner> {
    let planner = FakePlanner::bare(default_ladder());
    let once = RefCell::new(Some(first));
    *planner.audit.borrow_mut() = Some(Rc::new(move |_, _| {
        ready(once.borrow_mut().take().unwrap_or_default())
    }));
    planner
}

/// `tasks = new FakeTaskManager()`, a new storage, the planner and a manager of the test's own
/// with the suite, compiler, builder and player; `add` puts what else it names.
fn own_manager(
    h: &Harness,
    db: &str,
    planner: Rc<FakePlanner>,
    add: impl FnOnce(&mut CampaignManagerOptions),
) {
    h.fresh(db);
    h.set_planner(planner);
    h.build(|o| {
        h.with_gate(o);
        add(o);
    });
}

fn frame(h: &Harness, name: &str, len: usize, byte: u8) {
    write(
        format!("{}/Recordings/{name}", h.project_root),
        vec![byte; len],
    );
}

// ---------------------------------------------------------------- cases

/// CampaignManager > an upgraded signature FORMAT is not progress (Codex 2026-09-11 L#9)
///
/// The same reads on the Rust source. The port has no `formatChanged` binding: the comparison
/// is inside `repeating`, and the structural refusal is read from the milestone where the
/// round's kinds are gathered, well before the store of the kinds.
#[test]
fn an_upgraded_signature_format_is_not_progress() {
    let source = include_str!("settle/verdict.rs");
    let at = source
        .find("let prefix = units::units(STRUCTURED_SIGNATURE_PREFIX);")
        .unwrap();
    assert!(at > 0);
    let window: String = source.split_at(at).1.chars().take(600).collect();
    assert!(window.contains("STRUCTURED_SIGNATURE_PREFIX"));
    assert!(window.contains("stored.units().starts_with(&prefix)"));
    assert!(window.contains("!= signature.units().starts_with(&prefix)"));
    let repeating_at = source.find("*stored == signature").unwrap();
    assert!(repeating_at > at);
    // …and the identity is built from THIS round's structural measurement.
    let kinds_at = source
        .find("m.evidence.delivery_failure_kinds = Some(stored_kinds);")
        .unwrap();
    assert!(kinds_at > 0);
    let head: Vec<char> = source.split_at(kinds_at).0.chars().collect();
    let before: String = head[head.len() - 900..].iter().collect();
    assert!(before.contains("(found.structure_refused, \"structureRefused\")"));
    assert!(before.contains("(found.unclosed, \"unclosedGaps\")"));
    let read_at = source
        .find("milestone.evidence.structure_refused == Some(true)")
        .unwrap();
    let unclosed_at = source.find("unclosed: !unclosed.is_empty(),").unwrap();
    assert!(read_at < kinds_at);
    assert!(unclosed_at < kinds_at);
}

/// CampaignManager > at the final sprint a record with no timestamp of its own is not proof (Codex 2026-09-11 G#4)
#[test]
fn a_record_with_no_timestamp_of_its_own_is_not_proof() {
    run_case(|h| async move {
        *h.settling.run_record.borrow_mut() = Some(
            r#"{"total":42,"passed":42,"failed":0,"skipped":0,"unfiltered":true,"measuredAt":null}"#
                .to_owned(),
        );
        let campaign = h.begin("# GDD");
        h.to_final_sprint().await;
        h.settle("green, shipping");
        h.wait_for(|| h.submitted() > 3).await;
        assert_eq!(h.milestone(&campaign, 2).evidence.test_verdict, None);
        assert_ne!(h.state(&campaign), CampaignState::Done);

        // The same record WITH its stamp delivers.
        *h.settling.run_record.borrow_mut() = Some(GREEN_RECORD.to_owned());
        h.settle("green, shipping");
        h.wait_for(|| h.milestone(&campaign, 2).evidence.test_verdict.is_some())
            .await;
    });
}

/// CampaignManager > a STALE NUnit record cannot be laundered into fresh proof by the prose fallback (Codex 2026-09-11 C#10)
#[test]
fn a_stale_nunit_record_cannot_be_laundered_by_the_prose_fallback() {
    run_case(|h| async move {
        *h.settling.run_record.borrow_mut() = None; // this sprint leaves no NUnit record
        let record = format!("{}/Recordings/tests/playmode-last.json", h.project_root);
        write(
            &record,
            format!(
                r#"{{"total":76,"passed":76,"failed":0,"skipped":0,"unfiltered":true,"measuredAt":"{}"}}"#,
                iso_now()
            ),
        );
        set_mtime(&record, now_ms() - 6.0 * 60.0 * 60_000.0);
        let campaign = h.begin("# GDD");
        h.to_final_sprint().await;
        // The worker read the OLD result and reports it as green prose.
        h.tasks().set_verification(
            "task_3",
            verdict(
                Some(true),
                "PlayMode verification passed: 76 of 76 tests passed (unfiltered — the whole PlayMode suite)",
                Some(true),
            ),
        );
        h.tasks()
            .emit("task:completed", "task_3", "green, shipping");
        h.wait_submitted(4).await;
        let m = h.milestone(&campaign, 2);
        assert_eq!(m.evidence.test_verdict, None);
        assert_eq!(m.evidence.test_run_source, Some(TestRunSource::Nunit));
        assert_ne!(h.state(&campaign), CampaignState::Done);
    });
}

/// CampaignManager > a CANCELLED coverage sprint does not start a final proof sprint (Codex 2026-09-11 C#1)
#[test]
fn a_cancelled_coverage_sprint_does_not_start_a_final_proof_sprint() {
    run_case(|h| async move {
        // A manager of its own: two managers on one emitter double-handle every event.
        own_manager(
            &h,
            "campaigns-cancel.db",
            FakePlanner::auditing(&["Frost night: no milestone implemented it"]),
            |_| {},
        );
        h.manager().attach_events();
        let campaign = h.begin("# GDD text");
        h.to_final_sprint().await;
        h.settle("final report");
        h.wait_submitted(4).await;
        h.tasks()
            .emit("task:failed", "task_4", "the boss scene will not compile");
        h.wait_submitted(5).await;
        // A person stops it: no new sprint is started on that.
        h.tasks()
            .emit("task:cancelled", "task_5", "stopped by the operator");
        sleep(300.0).await;
        assert_eq!(h.submitted(), 5);
        assert!(
            !h.campaign(&campaign)
                .milestones
                .iter()
                .any(|m| m.spec.id.starts_with("mfinal"))
        );
    });
}

/// CampaignManager > the art bounce does not fight a GDD that ASKED for flat art (Codex 2026-09-11 B#17)
#[test]
fn the_art_bounce_does_not_fight_a_gdd_that_asked_for_flat_art() {
    run_case(|h| async move {
        let flat_gdd = [
            "# GDD",
            "## Art Direction",
            "A minimalist geometric look: solid colour shapes, no gradients, no texture detail anywhere.",
            "Shapes stay crisp at 44 px, and the palette is limited to three colours.",
            "Nothing is shaded; the whole game is flat colour on flat colour, deliberately.",
        ]
        .join("\n");
        let mut milestone =
            milestone_literal("mcov1", "Art", "make art", MilestoneStatus::Running, 1.0);
        milestone.evidence.placeholder_art_at_start = Some(PlaceholderArt {
            sprites: 20.0,
            placeholders: 19.0,
        });
        let mut with_flat = campaign_literal("c1", CampaignState::Executing, &h.project_root);
        with_flat.milestones = vec![milestone.clone()];
        let mut without_flat = with_flat.clone();
        with_flat.gdd_text = Some(flat_gdd.as_str().into());
        let painted = format!(
            "# GDD\n\n## Art Direction\n{}",
            "Lush painted scenes with deep shading and hand-drawn detail everywhere you look, warm and textured. "
                .repeat(3)
        );
        without_flat.gdd_text = Some(painted.as_str().into());
        // The art did NOT drop, so the gate would fire on its own terms.
        *h.manager().probes.placeholder_art.borrow_mut() = Some(Rc::new(|| (20.0, 19.0)));
        let bounce = |c: &Campaign| h.manager().placeholder_art_gate(c, &milestone).unwrap();
        // The pixels are identical; only the document differs.
        assert_eq!(bounce(&with_flat), None);
        // …and a document that asked for painted art still gets the bounce.
        assert!(bounce(&without_flat).unwrap().contains("ART NOT PRODUCED"));
    });
}

/// CampaignManager > a failed remediation attempt retries with the art directive when the placeholder count did not drop
#[test]
fn a_failed_remediation_attempt_retries_with_the_art_directive() {
    run_case(|h| async move {
        own_manager(
            &h,
            "campaigns-art-retry.db",
            FakePlanner::auditing(&["Blossom sprites: the flowering stage has no sprite sheet"]),
            |_| {},
        );
        *h.manager().probes.placeholder_art.borrow_mut() = Some(Rc::new(|| (100.0, 95.0)));
        h.manager().attach_events();

        let campaign = h.begin("# GDD text");
        h.to_final_sprint().await;
        h.settle("final report");
        h.wait_submitted(4).await;

        h.tasks().emit("task:failed", "task_4", "compile still red");
        h.wait_submitted(5).await;
        let retry = h.prompt_of(4);
        assert!(retry.contains("The previous attempt ended"));
        assert!(retry.contains("ART NOT PRODUCED: when this sprint began, 95 of 100"));
        assert_eq!(retry.matches("ART NOT PRODUCED").count(), 1);
        // A directive, not a bounce.
        let last = h.campaign(&campaign).milestones.pop().unwrap();
        assert_eq!(last.budgets.art_bounced, None);
    });
}

/// CampaignManager > real sprites added under new names satisfy the art gate — no directive on the retry
#[test]
fn real_sprites_added_under_new_names_satisfy_the_art_gate() {
    run_case(|h| async move {
        own_manager(
            &h,
            "campaigns-art-added.db",
            FakePlanner::auditing(&["Blossom sprites: the flowering stage has no sprite sheet"]),
            |_| {},
        );
        let art = Rc::new(Cell::new((100.0, 95.0)));
        let read = art.clone();
        *h.manager().probes.placeholder_art.borrow_mut() = Some(Rc::new(move || read.get()));
        h.manager().attach_events();

        h.begin("# GDD text");
        h.to_final_sprint().await;
        h.settle("final report");
        h.wait_submitted(4).await;

        art.set((103.0, 95.0)); // three real sprites added, placeholders untouched
        h.tasks().emit("task:failed", "task_4", "compile still red");
        h.wait_submitted(5).await;
        assert!(!h.prompt_of(4).contains("ART NOT PRODUCED"));
    });
}

/// CampaignManager > the delivery report carries the independent reviewer's verdict verbatim, or says it did not run
#[test]
fn the_delivery_report_carries_the_independent_reviewers_verdict() {
    run_case(|h| async move {
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let prompts = seen.clone();
        let reviewer: IndependentReviewer = Rc::new(move |_, prompt: JsString| {
            prompts.borrow_mut().push(prompt.to_string_lossy());
            Box::pin(async move {
                Ok(SecondOpinion {
                    ok: true,
                    model: "fake-astra".into(),
                    text: "VERDICT: NOT DELIVERABLE\nBLOCKERS: 1. no saplings".into(),
                    ms: 1234.0,
                    error: None,
                })
            })
        });
        own_manager(&h, "campaigns-review.db", FakePlanner::auditing(&[]), |o| {
            o.independent_reviewer = Some(reviewer)
        });
        h.manager().attach_events();
        let campaign = h.begin("# GDD text");
        h.to_final_sprint().await;
        h.settle("final report");
        h.wait_for(|| h.campaign(&campaign).delivery.delivery_reported == Some(true))
            .await;
        let report = h.last_text();
        assert!(report.contains("Independent review (fake-astra via Codex, read-only, 1s)"));
        assert!(report.contains("> VERDICT: NOT DELIVERABLE"));
        assert!(seen.borrow()[0].contains("VERDICT: DELIVERABLE | NOT DELIVERABLE"));
        assert!(seen.borrow()[0].contains("docs/Game_GDD.md"));
    });
}

/// CampaignManager > withholds the report when the campaign moves on WHILE the review is gathered (Codex 2026-09-13 AF#6)
#[test]
fn withholds_the_report_when_the_campaign_moves_on_while_the_review_is_gathered() {
    run_case(|h| async move {
        let db = format!("campaigns-review-race-{}.db", h.texts().len());
        let campaign_id: Rc<RefCell<Option<String>>> = Rc::default();
        let (asked, weak) = (campaign_id.clone(), Rc::downgrade(&h));
        let reviewer: IndependentReviewer = Rc::new(move |_, _| {
            // A person revives the campaign while the opinion is being gathered.
            let h = weak.upgrade().unwrap();
            h.edit(asked.borrow().as_deref().unwrap(), |live| {
                live.stop_generation = Some(live.stop_generation.unwrap_or(0.0) + 1.0);
                live.state = CampaignState::Executing;
            });
            Box::pin(async move {
                Ok(SecondOpinion {
                    ok: true,
                    model: "fake-astra".into(),
                    text: "VERDICT: DELIVERABLE".into(),
                    ms: 5.0,
                    error: None,
                })
            })
        });
        own_manager(&h, &db, FakePlanner::auditing(&[]), |o| {
            o.independent_reviewer = Some(reviewer);
        });
        h.manager().attach_events();
        let campaign = h.begin("# GDD text");
        *campaign_id.borrow_mut() = Some(campaign.clone());
        h.to_final_sprint().await;
        let before = h.texts().len();
        h.settle("final report");

        sleep(1500.0).await;
        assert_eq!(h.campaign(&campaign).stop_generation, Some(1.0));
        assert!(
            !h.texts()[before..]
                .iter()
                .any(|t| t.contains("game build complete"))
        );
        assert_ne!(h.campaign(&campaign).delivery.delivery_reported, Some(true));
    });
}

/// CampaignManager > a spent coverage-remediation sprint is NOT a delivery when the measured tree is refused
#[test]
fn a_spent_coverage_remediation_sprint_is_not_a_delivery_when_the_tree_is_refused() {
    run_case(|h| async move {
        own_manager(
            &h,
            "campaigns-partial-refused.db",
            FakePlanner::auditing(&["Blossom sprites: no milestone made them"]),
            |_| {},
        );
        // The planned ladder passes its own delivery gate; the tree is refused only when
        // measured again at the partial delivery.
        *h.manager().probes.structure.borrow_mut() = Some(Rc::new(|c: &Campaign| {
            if c.milestones.iter().any(|m| m.spec.id.starts_with("mcov")) {
                (
                    Some("The shipped scenes render NOTHING: 0 renderer components".to_owned()),
                    vec![
                        "Project art: 137 sprite textures — 121 of them placeholder-grade"
                            .to_owned(),
                    ],
                )
            } else {
                (None, vec!["Project art: 137 sprite textures".to_owned()])
            }
        }));
        h.manager().attach_events();

        let campaign = h.begin("# GDD text");
        h.to_final_sprint().await;
        h.settle("final report");
        h.wait_submitted(4).await;
        h.tasks().emit("task:failed", "task_4", "no art was made");
        h.wait_submitted(5).await;
        h.tasks().emit("task:failed", "task_5", "no art was made");

        // The final proof sprint measures the tree as it is.
        h.wait_submitted(6).await;
        assert!(h.prompt_of(5).contains("FINAL DELIVERY PROOFS"));
        let mut round = 0;
        while round < 4 && h.state(&campaign) != CampaignState::Failed {
            let before = h.submitted();
            let mut png = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
            png.extend(vec![7 + round as u8; 4096]);
            write(
                format!(
                    "{}/Recordings/playthrough/frame_0009{round}.png",
                    h.project_root
                ),
                png,
            );
            h.settle("final proofs green");
            h.wait_for(|| h.state(&campaign) == CampaignState::Failed || h.submitted() > before)
                .await;
            round += 1;
        }
        h.wait_state(&campaign, CampaignState::Failed).await;
        let delivered = h.campaign(&campaign);
        assert!(
            h.error(&campaign)
                .contains("do not render the project's own art")
        );
        assert!(delivered.auto_revive_at.unwrap() > now_ms());
        let report = h.first_text("NOT DELIVERED");
        assert!(report.contains("NOT DELIVERED"));
        assert!(report.contains("121 of them placeholder-grade"));
    });
}

/// CampaignManager > bounces a completion once when the sprint demanded a capture and none exists
#[test]
fn bounces_a_completion_once_when_the_sprint_demanded_a_capture_and_none_exists() {
    run_case(|h| async move {
        let planner = FakePlanner::bare(ladder(&[
            (
                "Sprint A — Visual",
                "build it; end with a captured frame proving something renders",
            ),
            ("Sprint B — Next", "continue the work with more building"),
        ]));
        own_manager(&h, "campaigns-capture.db", planner, |_| {});
        h.manager().attach_events();

        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;

        h.settle("done, everything renders (it says)");
        // Bounced: resubmitted with the missing-evidence demand, attempts NOT burned.
        h.wait_submitted(2).await;
        assert!(h.prompt_of(1).contains("VISUAL EVIDENCE MISSING"));
        let fresh = h.milestone(&campaign, 0);
        assert_eq!(fresh.status, MilestoneStatus::Running);
        assert_eq!(fresh.budgets.attempts, 1.0);

        // Second completion stands (one-shot bounce) and the ladder advances.
        h.settle("done again");
        h.wait_for(|| h.milestone(&campaign, 0).status == MilestoneStatus::Green)
            .await;
    });
}

/// CampaignManager > a completion whose last test run was red is not green (mechanical test gate)
#[test]
fn a_completion_whose_last_test_run_was_red_is_not_green() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;

        h.tasks().set_verification(
            "task_1",
            verdict(
                Some(false),
                "PlayMode verification FAILED: 4 of 58 tests failed",
                None,
            ),
        );
        h.tasks().emit(
            "task:completed",
            "task_1",
            "sprint A complete, everything works great",
        );

        // Routed to the retry path with the red run named — not green.
        h.wait_submitted(2).await;
        assert_ne!(h.milestone(&campaign, 0).status, MilestoneStatus::Green);
        assert!(h.prompt_of(1).contains("Tests were RED at completion"));

        // A green-verdict completion passes.
        h.tasks()
            .set_verification("task_2", verdict(Some(true), "All 58 tests passed", None));
        h.tasks()
            .emit("task:completed", "task_2", "sprint A complete for real");
        h.wait_for(|| h.milestone(&campaign, 0).status == MilestoneStatus::Green)
            .await;
    });
}

/// CampaignManager > capture evidence demands meaningful, non-identical frames
#[test]
fn capture_evidence_demands_meaningful_non_identical_frames() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        let mut milestone = h.milestone(&campaign, 0);
        milestone.evidence.task_id = Some("task_1".into());
        let gate = || h.manager().fresh_capture_evidence(&milestone).unwrap();

        // A tiny file is not evidence.
        frame(&h, "frame_000.png", 300, 7);
        assert!(!gate());

        // Several byte-identical "frames" are not evidence (unchanging screen).
        frame(&h, "frame_000.png", 4096, 7);
        frame(&h, "frame_001.png", 4096, 7);
        assert!(!gate());

        // Distinct meaningful frames pass.
        frame(&h, "frame_001.png", 4096, 9);
        assert!(gate());
    });
}

/// CampaignManager > reconcile judges outcomes INSIDE the per-campaign settle chain: a doubled settle cannot judge the final sprint twice
#[test]
fn a_doubled_settle_cannot_judge_the_final_sprint_twice() {
    run_case(|h| async move {
        let audit_calls: Rc<Cell<usize>> = Rc::default();
        let planner = FakePlanner::bare(default_ladder());
        let calls = audit_calls.clone();
        *planner.audit.borrow_mut() = Some(Rc::new(move |_, _| {
            let calls = calls.clone();
            Box::pin(async move {
                calls.set(calls.get() + 1);
                sleep(40.0).await;
                Ok(Vec::new())
            })
        }));
        own_manager(&h, "campaigns-reconcile.db", planner, |_| {});
        h.manager().attach_events();

        let campaign = h.begin("# GDD");
        h.to_final_sprint().await;

        // Final sprint: the executor parks task_3 (emitted twice) and its own retry lands
        // completed inside the grace window.
        write_playthrough_verdict(&h.project_root, true, "{}");
        let retry_id = h.tasks().add_retry("task_3", TaskStatus::Completed);
        h.tasks().mark_terminal(
            &retry_id,
            TaskStatus::Completed,
            Some("final report via retry"),
        );
        h.tasks().set_verification(
            &retry_id,
            verdict(
                Some(true),
                "All 42 tests passed (unfiltered — the whole PlayMode suite)",
                Some(true),
            ),
        );
        // The retry ran the suite: its record is on disk before the settle.
        write_run_record(&h.project_root, GREEN_RECORD, None);
        for _ in 0..2 {
            h.tasks().emit(
                "task:blocked",
                "task_3",
                "Transient failure — worker crashed mid-epoch.",
            );
        }

        h.wait_state(&campaign, CampaignState::Done).await;
        sleep(120.0).await;
        assert_eq!(audit_calls.get(), 1);
        assert_eq!(h.count_told("Campaign delivery"), 1);
        assert_eq!(h.submitted(), 3);
    });
}

/// CampaignManager > proofs still missing after the bounce budget: NOT DELIVERED, named, and the final sprint resumes by itself (non-waivable 2026-09-10)
#[test]
fn proofs_still_missing_after_the_bounce_budget_are_not_delivered() {
    run_case(|h| async move {
        std::fs::remove_dir_all(format!("{}/Recordings", h.project_root)).unwrap();
        let campaign = h.begin("# GDD");
        h.to_final_sprint().await;
        let green = || verdict(Some(true), GREEN_DETAIL_83, Some(true));
        // Green suite, no play-through, every time: the gate bounces while the budget lasts…
        let mut round = 0;
        while round < 6 && h.state(&campaign) == CampaignState::Executing {
            let before = h.submitted();
            h.tasks()
                .set_verification(&format!("task_{before}"), green());
            h.tasks()
                .emit("task:completed", &format!("task_{before}"), "shipping it");
            h.wait_for(|| h.state(&campaign) != CampaignState::Executing || h.submitted() > before)
                .await;
            round += 1;
        }
        // …and then it does NOT deliver.
        let after = h.campaign(&campaign);
        assert_eq!(after.state, CampaignState::Failed);
        assert_ne!(after.delivery.delivery_reported, Some(true));
        assert!(h.error(&campaign).starts_with(
            "delivery proofs still missing after the bounce budget: play-through: NOT observed"
        ));
        let missing = after.milestones[2]
            .evidence
            .delivery_proofs_missing
            .clone()
            .unwrap();
        assert_eq!(missing.len(), 1);
        assert!(
            missing[0]
                .to_string_lossy()
                .starts_with("play-through: NOT observed")
        );
        let report = h.first_text("NOT DELIVERED");
        assert!(report.split('\n').next().unwrap().contains(
            "NOT DELIVERED — the final sprint's proofs are missing: play-through: NOT observed"
        ));
        assert!(report.contains("resumes by itself in 15 min"));
        assert!(report.contains("kampanya devam"));
        // Resumes on its own: the revive is armed.
        assert!(after.auto_revive_at.unwrap() > now_ms() + 10.0 * 60_000.0);
        assert!(!h.told("Campaign delivery — game build"));
    });
}

/// CampaignManager > a final sprint that never ran a test is NOT delivered (was: delivered with a caveat)
#[test]
fn a_final_sprint_that_never_ran_a_test_is_not_delivered() {
    run_case(|h| async move {
        *h.settling.run_record.borrow_mut() = None; // this sprint leaves no NUnit record
        let campaign = h.begin("# GDD");
        h.to_final_sprint().await;
        let mut round = 0;
        while round < 8 && h.state(&campaign) == CampaignState::Executing {
            let before = h.submitted();
            h.tasks().emit(
                "task:completed",
                &format!("task_{before}"),
                "shipping it again",
            );
            h.wait_for(|| h.state(&campaign) != CampaignState::Executing || h.submitted() > before)
                .await;
            round += 1;
        }
        assert_eq!(h.state(&campaign), CampaignState::Failed);
        assert!(h.error(&campaign).contains("no test run was observed"));
        let report = h.first_text("NOT DELIVERED");
        assert!(report.contains("no test run was observed"));
        assert!(report.contains("NO observed test run"));
    });
}

/// CampaignManager > revival resets the bounce COUNTERS the gates read, not just the booleans
#[test]
fn revival_resets_the_bounce_counters_the_gates_read() {
    run_case(|h| async move {
        *h.settling.run_record.borrow_mut() = None; // this sprint leaves no NUnit record
        let campaign = h.begin("# GDD");
        h.to_final_sprint().await;

        // Spend both delivery bounces on the final sprint.
        h.tasks().emit("task:completed", "task_3", "shipping it");
        h.wait_submitted(4).await;
        h.tasks()
            .emit("task:completed", "task_4", "shipping it again");
        h.wait_submitted(5).await;
        assert_eq!(
            h.milestone(&campaign, 2)
                .budgets
                .delivery_verification_bounces,
            Some(2.0)
        );

        h.fail_until_stopped(&campaign, "boom").await;
        let before_revive = h.submitted();
        assert!(h.revive().await);
        h.wait_for(|| h.submitted() > before_revive).await;

        let revived = h.milestone(&campaign, 2).budgets;
        assert_eq!(revived.delivery_verification_bounces.unwrap_or(0.0), 0.0);
        assert_eq!(revived.scene_hygiene_bounces.unwrap_or(0.0), 0.0);

        // And the gate can actually fire again.
        let before_bounce = h.submitted();
        h.tasks().emit(
            "task:completed",
            &format!("task_{before_bounce}"),
            "shipping it after revive",
        );
        h.wait_for(|| h.submitted() > before_bounce).await;
        assert_eq!(h.state(&campaign), CampaignState::Executing);
    });
}

/// CampaignManager > revival restores the delivery-verification gate along with the other evidence gates
#[test]
fn revival_restores_the_delivery_verification_gate() {
    run_case(|h| async move {
        *h.settling.run_record.borrow_mut() = None; // this sprint leaves no NUnit record
        let campaign = h.begin("# GDD");
        h.to_final_sprint().await;

        h.tasks().emit("task:completed", "task_3", "shipping it"); // delivery bounce spent
        h.wait_submitted(4).await;
        assert_eq!(
            h.milestone(&campaign, 2)
                .budgets
                .delivery_verification_bounced,
            Some(true)
        );
        h.tasks().emit("task:failed", "task_4", "boom");
        h.wait_submitted(5).await;
        h.fail_until_stopped(&campaign, "boom again").await;

        let submitted_before_revive = h.submitted();
        assert!(h.revive().await);
        h.wait_for(|| h.submitted() > submitted_before_revive).await;
        let revived = h.milestone(&campaign, 2).budgets;
        assert_eq!(revived.delivery_verification_bounced, Some(false));
        assert_eq!(revived.visual_evidence_bounced, Some(false));

        // The revived sprint completes with no test run, so the delivery gate must bounce it
        // again instead of declaring delivery.
        let before_bounce = h.submitted();
        h.tasks().emit(
            "task:completed",
            &format!("task_{before_bounce}"),
            "shipping it after revive",
        );
        h.wait_for(|| h.submitted() > before_bounce).await;
        assert_eq!(h.state(&campaign), CampaignState::Executing);
        assert_eq!(
            h.milestone(&campaign, 2)
                .budgets
                .delivery_verification_bounced,
            Some(true)
        );
    });
}

/// CampaignManager > a provider outage during PLANNING parks with self-revival and replans when the chain recovers
#[test]
fn a_provider_outage_during_planning_parks_and_replans_on_recovery() {
    run_case(|h| async move {
        let chain = Chain::declare(&h, "claude");
        h.health.record_overloaded("claude", "quota wall");

        let planner = FakePlanner::bare(default_ladder());
        let rejected = Cell::new(false);
        *planner.plan.borrow_mut() = Rc::new(move |_| {
            if rejected.replace(true) {
                ready(default_ladder())
            } else {
                Box::pin(async move {
                    Err(Error::new(
                        "All providers are in cooldown (quota exhausted)",
                    ))
                })
            }
        });
        own_manager(&h, "campaigns-plan-outage.db", planner, |_| {});
        h.manager().attach_events();

        let campaign = h.begin("# GDD");
        h.wait_state(&campaign, CampaignState::Failed).await;
        let parked = h.campaign(&campaign);
        assert!(parked.auto_revive_at.unwrap() > now_ms());
        assert!(
            h.storage()
                .list_awaiting_auto_revive()
                .unwrap()
                .iter()
                .any(|c| c.id == campaign)
        );
        assert!(h.last_text().contains("Self-revival armed"));
        assert_eq!(h.submitted(), 0);

        // The chain recovers; the appointment fires and must REPLAN, then start sprint 1.
        h.health.clear_provider_state("claude");
        h.manager().schedule_auto_revive(&campaign, 20.0, None);
        h.wait_state(&campaign, CampaignState::Executing).await;
        assert_eq!(h.submitted(), 1);
        assert_eq!(h.campaign(&campaign).auto_revive_at, None);
        drop(chain);
    });
}

/// CampaignManager > a transiently blocked GDD draft is ADOPTED from the executor's retry, not redrafted and charged
#[test]
fn a_transiently_blocked_gdd_draft_is_adopted_from_the_executors_retry() {
    run_case(|h| async move {
        let campaign = h.idea("an orchard game where pears ripen in winter");
        assert_eq!(h.submitted(), 1);

        let retry_id = h.tasks().add_retry("task_1", TaskStatus::Executing);
        h.tasks().emit(
            "task:blocked",
            "task_1",
            "Transient failure — provider hiccup. Auto-retry 1/10 in ~30s.",
        );

        h.wait_for(|| h.campaign(&campaign).draft_task_id.as_deref() == Some(retry_id.as_str()))
            .await;
        assert_eq!(h.submitted(), 1); // no second drafter
        assert_eq!(h.campaign(&campaign).draft_attempts, 0.0); // no revision round spent

        // The adopted retry lands the GDD → the approval gate opens normally.
        h.tasks()
            .emit("task:completed", &retry_id, "wrote docs/Game_GDD.md");
        h.wait_state(&campaign, CampaignState::AwaitingApproval)
            .await;
    });
}

/// CampaignManager > an outage-caused draft settle PARKS with self-revival instead of redrafting into the wall
#[test]
fn an_outage_caused_draft_settle_parks_with_self_revival() {
    run_case(|h| async move {
        let chain = Chain::declare(&h, "cm-draft");
        h.health.record_overloaded("cm-draft", "quota wall");
        let campaign = h.idea("an orchard game where pears ripen in winter");
        // Dead retry promise (tip idle past its horizon) so the settle is judged.
        h.tasks()
            .set_updated_at("task_1", now_ms() - 30.0 * 60_000.0);
        h.tasks().emit(
            "task:failed",
            "task_1",
            "Task execution failed: All providers are in cooldown. Auto-retry 1/10 in ~30s.",
        );
        h.wait_state(&campaign, CampaignState::Failed).await;

        let parked = h.campaign(&campaign);
        assert_eq!(h.submitted(), 1); // no redraft into the cooling chain
        assert_eq!(parked.draft_attempts, 0.0); // outage charges no revision round
        assert!(parked.auto_revive_at.unwrap() > now_ms());
        assert!(h.last_text().contains("Self-revival armed"));
        drop(chain);
    });
}

/// CampaignManager > draft deferral is time-bounded: a tip that keeps promising a retry cannot defer forever
#[test]
fn draft_deferral_is_time_bounded() {
    run_case(|h| async move {
        let campaign = h.idea("an orchard game where pears ripen in winter");
        assert_eq!(h.submitted(), 1);
        const REAPED: &str = "Reaped: no progress for 15m. Auto-retry 1/10 in ~600s.";
        // A live promise: the tip was touched just now, so it is not dead.
        h.tasks().set_updated_at("task_1", now_ms());
        h.tasks().emit("task:blocked", "task_1", REAPED);
        h.wait_for(|| {
            h.campaign(&campaign)
                .draft_deferred_since
                .is_some_and(|at| at > 0.0)
        })
        .await;
        assert_eq!(h.submitted(), 1); // deferred, nothing redrafted

        // 25 hours of exactly this — the tip still promises a retry that never lands.
        h.edit(&campaign, |c| {
            c.draft_deferred_since = Some(now_ms() - 25.0 * 60.0 * 60_000.0);
        });
        h.tasks().set_updated_at("task_1", now_ms());
        h.tasks().emit("task:blocked", "task_1", REAPED);

        // Past the bound the outcome is judged.
        h.wait_submitted(2).await;
        let judged = h.campaign(&campaign);
        assert_eq!(judged.draft_attempts, 1.0);
        assert_eq!(judged.draft_deferred_since, None);
        assert!(h.prompt_of(1).contains("The previous draft attempt"));
    });
}

/// CampaignManager > a GDD draft that completed while the process was down is judged on restart, not redrafted
#[test]
fn a_gdd_draft_that_completed_while_down_is_judged_on_restart() {
    run_case(|h| async move {
        let campaign = h.idea("an orchard game where pears ripen in winter");
        assert_eq!(h.submitted(), 1);
        // The draft completed, but its settlement event died with the process.
        h.tasks().mark_terminal(
            "task_1",
            TaskStatus::Completed,
            Some("wrote docs/Game_GDD.md"),
        );

        h.manager().resume_active().await.unwrap();
        h.wait_state(&campaign, CampaignState::AwaitingApproval)
            .await;
        assert_eq!(h.submitted(), 1); // no redraft
        assert_eq!(
            h.campaign(&campaign).gdd_path.as_deref(),
            Some("docs/Game_GDD.md")
        );
        assert!(h.last_text().contains("GDD drafted"));
    });
}

/// CampaignManager > finds a GDD the draft wrote in a docs/ subfolder instead of redrafting
#[test]
fn finds_a_gdd_the_draft_wrote_in_a_docs_subfolder() {
    run_case(|h| async move {
        std::fs::remove_file(format!("{}/docs/Game_GDD.md", h.project_root)).unwrap();
        write(
            format!("{}/docs/design/Ashen_GDD.md", h.project_root),
            "# Ashen GDD\n\nUnlock table: ...",
        );
        let campaign = h.idea("a roguelike about ash");

        h.tasks()
            .emit("task:completed", "task_1", "wrote docs/design/Ashen_GDD.md");
        h.wait_state(&campaign, CampaignState::AwaitingApproval)
            .await;
        assert_eq!(
            h.campaign(&campaign).gdd_path.as_deref(),
            Some("docs/design/Ashen_GDD.md")
        );
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > a draft that keeps completing without a discoverable GDD is bounded by the draft budget
#[test]
fn a_draft_that_keeps_completing_without_a_gdd_is_bounded() {
    run_case(|h| async move {
        std::fs::remove_file(format!("{}/docs/Game_GDD.md", h.project_root)).unwrap();
        let campaign = h.idea("a puzzle game about nothing");

        for n in 1..=3 {
            h.tasks().emit(
                "task:completed",
                &format!("task_{n}"),
                "I described the GDD in chat",
            );
            h.wait_submitted(n + 1).await;
            assert_eq!(h.campaign(&campaign).draft_attempts, n as f64);
            assert!(h.prompt_of(n).contains("never wrote the GDD file"));
        }
        // The fourth landing without a file exhausts the budget: stop loudly.
        h.tasks()
            .emit("task:completed", "task_4", "I described the GDD in chat");
        h.wait_state(&campaign, CampaignState::Failed).await;
        assert_eq!(h.submitted(), 4);
        assert!(
            h.error(&campaign)
                .contains("no *GDD*.md was found under docs/ (searched recursively)")
        );
        assert!(h.last_text().contains("kampanya devam"));
    });
}

/// CampaignManager > a fresh attempt starts with a fresh deferral clock: a stale reconcileDeferredSince cannot charge its first reap
#[test]
fn a_fresh_attempt_starts_with_a_fresh_deferral_clock() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        h.tasks().emit("task:failed", "task_1", "boom");
        h.wait_submitted(2).await;
        h.fail_until_stopped(&campaign, "boom again").await;

        // The parked milestone carries a deferral clock from a long-ago wall.
        h.edit(&campaign, |c| {
            c.milestones[0].budgets.reconcile_deferred_since =
                Some(now_ms() - 25.0 * 60.0 * 60_000.0);
        });

        let before_revive = h.submitted();
        assert!(h.revive().await);
        h.wait_for(|| h.submitted() > before_revive).await;
        assert_eq!(h.milestone(&campaign, 0).budgets.attempts, 1.0);

        // The revived attempt's very first reap: the executor promises a retry.
        h.tasks().emit(
            "task:blocked",
            &format!("task_{}", h.submitted() - 1),
            "Reaped: no progress for 15m. Auto-retry 2/10 in ~600s.",
        );
        sleep(250.0).await;

        let fresh = h.campaign(&campaign);
        assert_eq!(h.submitted(), before_revive + 1); // deferred, not resubmitted
        assert_eq!(fresh.state, CampaignState::Executing);
        assert_eq!(fresh.milestones[0].budgets.attempts, 1.0); // not charged
        let clock = fresh.milestones[0].budgets.reconcile_deferred_since;
        assert!(clock.unwrap_or_else(now_ms) > now_ms() - 60_000.0);
    });
}

/// CampaignManager > a double-tapped approval plans ONE ladder and starts ONE sprint
#[test]
fn a_double_tapped_approval_plans_one_ladder_and_starts_one_sprint() {
    run_case(|h| async move {
        own_manager(
            &h,
            "campaigns-approve.db",
            FakePlanner::bare(default_ladder()),
            |o| h.with_slow_messenger(o),
        );
        h.manager().attach_events();

        let campaign = h.idea("an orchard game where pears ripen in winter");
        h.tasks()
            .emit("task:completed", "task_1", "wrote docs/Game_GDD.md");
        h.wait_state(&campaign, CampaignState::AwaitingApproval)
            .await;

        let consumed = both(&h, "evet", "evet").await;
        h.wait_state(&campaign, CampaignState::Executing).await;
        sleep(60.0).await;

        assert_eq!(consumed.iter().filter(|c| **c).count(), 1);
        assert_eq!(h.planner().plan_calls.borrow().len(), 1);
        assert_eq!(h.submitted(), 2); // the draft + exactly one sprint 1
        assert_eq!(h.count_told("Milestone ladder ready"), 1);
    });
}

/// `Promise.all` of two `tryHandleApproval` calls on `cli-local`.
async fn both(h: &Harness, first: &'static str, second: &'static str) -> [bool; 2] {
    let call = |text: &'static str| {
        let manager = h.manager();
        sb_rt::start(async move {
            manager
                .try_handle_approval("cli-local", &text.into(), None)
                .await
        })
    };
    let (a, b) = (call(first), call(second));
    [a.await.unwrap(), b.await.unwrap()]
}

/// CampaignManager > two concurrent REVISION replies draft once (Codex 2026-09-12 X)
#[test]
fn two_concurrent_revision_replies_draft_once() {
    run_case(|h| async move {
        h.fresh("campaigns-revise.db");
        h.set_planner(FakePlanner::bare(default_ladder()));
        h.build(|o| h.with_slow_messenger(o));
        h.manager().attach_events();

        let campaign = h.idea("an orchard game where pears ripen in winter");
        h.tasks()
            .emit("task:completed", "task_1", "wrote docs/Game_GDD.md");
        h.wait_state(&campaign, CampaignState::AwaitingApproval)
            .await;
        let before = h.submitted();

        let consumed = both(&h, "daha fazla bölüm ekle", "ve bir boss ekle").await;

        // One reply is handled, one draft is submitted, and the campaign owns it.
        assert_eq!(consumed.iter().filter(|c| **c).count(), 1);
        assert_eq!(h.submitted() - before, 1);
        let after = h.campaign(&campaign);
        assert_eq!(after.draft_attempts, 1.0);
        assert_eq!(after.draft_task_id, Some(format!("task_{}", h.submitted())));
        assert_eq!(after.state, CampaignState::DraftingGdd);
    });
}

/// CampaignManager > re-sharing a revised GDD under the same filename rewrites docs/ so sprints build the new design
#[test]
fn re_sharing_a_revised_gdd_under_the_same_filename_rewrites_docs() {
    run_case(|h| async move {
        let v1 = format!(
            "# GDD v1\n{}",
            "core loop: row the ferry across and moor at the far bank. ".repeat(8)
        );
        let v2 = format!(
            "# GDD v2 REVISED\n{}",
            "core loop: row TWO ferries; a hail storm strikes in season 5. ".repeat(8)
        );
        let share = |text: &str| IncomingMessage {
            attachments: Some(vec![Attachment {
                r#type: AttachmentType::Document,
                name: "GDD.md".into(),
                url: None,
                data: Some(text.as_bytes().to_vec()),
                mime_type: None,
                size: None,
            }]),
            ..message("cli-local", "u1", "")
        };
        let written =
            || std::fs::read_to_string(format!("{}/docs/GDD.md", h.project_root)).unwrap();

        assert!(h.manager().try_handle_incoming(&share(&v1)).await.unwrap());
        h.wait_submitted(1).await;
        assert_eq!(written(), v1);

        // The first build ends; the designer revises the document and re-shares it.
        let mut first = h.storage().list_active().unwrap().remove(0);
        first.campaign.state = CampaignState::Cancelled;
        h.save(&first);

        assert!(h.manager().try_handle_incoming(&share(&v2)).await.unwrap());
        h.wait_submitted(2).await;
        assert_eq!(written(), v2);
        assert_eq!(
            h.storage().list_active().unwrap()[0].gdd_path.as_deref(),
            Some("docs/GDD.md")
        );
    });
}

/// CampaignManager > the failure tail is REPLACED across revives — exactly one tail, the latest
#[test]
fn the_failure_tail_is_replaced_across_revives() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        h.tasks()
            .emit("task:failed", "task_1", "compile exploded in Grove.cs");
        h.wait_submitted(2).await;
        h.fail_until_stopped(&campaign, "compile exploded in Grove.cs again")
            .await;

        let before_revive = h.submitted();
        assert!(h.revive().await);
        h.wait_for(|| h.submitted() > before_revive).await;
        let before_red = h.submitted();
        h.tasks().emit(
            "task:failed",
            &format!("task_{before_red}"),
            "PlayMode red: 3 of 9 tests failed",
        );
        h.wait_for(|| h.submitted() > before_red).await;

        let prompt = h.milestone(&campaign, 0).spec.prompt.to_string_lossy();
        assert_eq!(prompt.matches("The previous attempt ended").count(), 1);
        // …and the self-revival's own tail is kept to one copy too (F#1).
        assert_eq!(prompt.matches("A ROUND OF ATTEMPTS ENDED").count(), 1);
        assert!(prompt.contains("PlayMode red: 3 of 9 tests failed"));
        // The ATTEMPT tail is the latest failure only.
        let attempt_tail = prompt.split_once("The previous attempt ended").unwrap().1;
        assert!(!attempt_tail.contains("compile exploded"));
        assert!(prompt.contains("build the foundations")); // the sprint body survives the strip
    });
}

/// CampaignManager > every gap the audit NAMED gets a sprint, past the round budget (Codex 2026-09-11 F#9)
#[test]
fn every_gap_the_audit_named_gets_a_sprint_past_the_round_budget() {
    run_case(|h| async move {
        let gaps: Vec<String> = (1..=9)
            .map(|i| format!("Mechanic {i}: no milestone implemented it"))
            .collect();
        own_manager(&h, "campaigns-gap-queue.db", audit_once(gaps), |o| {
            o.implementation_revive_delay_ms = Some(10.0);
        });
        h.manager().attach_events();

        let campaign = h.begin("# GDD text");
        h.to_final_sprint().await;
        h.settle("final report");
        h.wait_submitted(4).await;

        // Round 1 schedules four and QUEUES five.
        let queued = |c: &Campaign| c.delivery.pending_coverage_gaps.as_ref().map(Vec::len);
        assert_eq!(queued(&h.campaign(&campaign)), Some(5));

        // Drive every scheduled gap sprint to completion; the queue must empty.
        let mut i = 0;
        while i < 20 && h.state(&campaign) == CampaignState::Executing {
            let before = h.submitted();
            h.settle(&format!("gap {i} implemented, all 42 tests pass"));
            wait_quietly(|| h.submitted() > before).await;
            if h.submitted() == before {
                break;
            }
            i += 1;
        }
        let finished = h.campaign(&campaign);
        assert_eq!(queued(&finished).unwrap_or(0), 0);
        // One sprint per named gap, all nine of them.
        let gap_sprints: Vec<_> = finished
            .milestones
            .iter()
            .filter(|m| m.spec.id.starts_with("mcov"))
            .collect();
        assert_eq!(gap_sprints.len(), 9);
        for i in 1..=9 {
            assert!(gap_sprints.iter().any(|m| {
                m.spec
                    .title
                    .to_string_lossy()
                    .contains(&format!("Mechanic {i}:"))
            }));
        }
    });
}

/// CampaignManager > a clean coverage verdict from a WINDOWED audit is caveated, not reported as audited clean
#[test]
fn a_clean_coverage_verdict_from_a_windowed_audit_is_caveated() {
    run_case(|h| async move {
        own_manager(
            &h,
            "campaigns-windowed-audit.db",
            FakePlanner::standard(),
            |_| {},
        );
        h.manager().attach_events();

        let lines = (GDD_AUDIT_FULL_CHARS / 15.0).ceil() as usize + 100;
        let huge_gdd = format!("# GDD\n{}", "core loop line\n".repeat(lines));
        assert!(huge_gdd.encode_utf16().count() as f64 > GDD_AUDIT_FULL_CHARS);
        let campaign = h.begin(&huge_gdd);
        h.to_final_sprint().await;
        h.settle("final report");
        h.wait_state(&campaign, CampaignState::Done).await;

        let note = h.campaign(&campaign).delivery.coverage_audit_note.unwrap();
        assert!(note.to_string_lossy().contains("WINDOWED GDD"));
        assert!(h.last_text().contains("WINDOWED GDD"));
    });
}

/// CampaignManager > a green whose visual gate never ran SAYS so in the delivery report
#[test]
fn a_green_whose_visual_gate_never_ran_says_so() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        h.settle("sprint A done"); // LADDER prompts never demand a capture; no Recordings/
        h.wait_submitted(2).await;
        h.settle("sprint B done");
        h.wait_submitted(3).await;
        h.settle("final report");
        h.wait_state(&campaign, CampaignState::Done).await;

        let seen: Vec<_> = h
            .campaign(&campaign)
            .milestones
            .iter()
            .map(|m| m.evidence.visual_evidence)
            .collect();
        assert_eq!(seen, vec![Some(VisualEvidence::NoneGateNotDemanded); 3]);
        let report = h.last_text();
        // `/A — .*B/`: both on one line, in that order.
        let line_with = |head: &str, tail: &str| {
            report
                .split(['\n', '\r', '\u{2028}', '\u{2029}'])
                .any(|line| {
                    line.split_once(head)
                        .is_some_and(|(_, rest)| rest.contains(tail))
                })
        };
        assert!(line_with(
            "Sprint A — Foundations — ",
            "visual gate NOT run"
        ));
        assert!(line_with(
            "Sprint A — Foundations: no fresh captured frame ",
            "never demanded a capture"
        ));
    });
}

/// CampaignManager > a delivery report lost in the crash window is re-sent on the next boot, once
#[test]
fn a_delivery_report_lost_in_the_crash_window_is_re_sent_once() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD text");
        h.to_final_sprint().await;

        *h.knobs.messenger_down_for.borrow_mut() =
            Some(Rc::new(|text: &str| text.contains("Campaign delivery")));
        h.settle("final sprint done, all tests green");
        h.wait_state(&campaign, CampaignState::Done).await;
        assert!(!h.told("Campaign delivery"));
        assert_eq!(
            h.campaign(&campaign).delivery.delivery_reported,
            Some(false)
        );

        // Next boot: the messenger is back and the unreported delivery is re-sent.
        *h.knobs.messenger_down_for.borrow_mut() = None;
        h.manager().resume_active().await.unwrap();
        h.wait_for(|| h.count_told("Campaign delivery") == 1).await;
        assert_eq!(h.campaign(&campaign).delivery.delivery_reported, Some(true));

        // And only once — a later boot must not re-announce a delivered game.
        h.manager().resume_active().await.unwrap();
        assert_eq!(h.count_told("Campaign delivery"), 1);
    });
}

/// CampaignManager > a boot that finds a FAILED tip past its time box escalates instead of silently resubmitting
#[test]
fn a_boot_that_finds_a_failed_tip_past_its_time_box_escalates() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;

        // The sprint died with the process after running well past its 1h box.
        h.edit(&campaign, |c| {
            c.milestones[0].evidence.started_at_ms = Some(now_ms() - 2.0 * 60.0 * 60_000.0);
        });
        h.tasks().mark_terminal(
            "task_1",
            TaskStatus::Failed,
            Some("worker died: compile error CS0246"),
        );

        h.manager().resume_active().await.unwrap();
        h.wait_submitted(2).await;

        let after = h.milestone(&campaign, 0);
        assert_eq!(after.budgets.time_box_escalations, Some(1.0));
        assert!(
            after
                .spec
                .prompt
                .to_string_lossy()
                .contains("NARROW THE SCOPE NOW")
        );
        assert!(h.last_text().contains("narrowing scope"));
    });
}

/// CampaignManager > a boot that finds a FAILED tip charges the attempt, and a spent budget stops the campaign
#[test]
fn a_boot_that_finds_a_failed_tip_charges_the_attempt() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        assert_eq!(h.milestone(&campaign, 0).budgets.attempts, 1.0);

        h.tasks()
            .mark_terminal("task_1", TaskStatus::Failed, Some("compile error CS0246"));
        h.manager().resume_active().await.unwrap();
        h.wait_submitted(2).await;
        assert_eq!(h.milestone(&campaign, 0).budgets.attempts, 2.0); // charged
        assert!(h.prompt_of(1).contains("The previous attempt ended failed"));

        // A second restart on a second dead tip.
        h.tasks().mark_terminal(
            "task_2",
            TaskStatus::Failed,
            Some("compile error CS0246 again"),
        );
        h.manager().resume_active().await.unwrap();
        // The spent budget self-revives with a changed approach first (F#1).
        h.wait_for(|| h.told("Retrying with a changed approach"))
            .await;
        h.fail_until_stopped(&campaign, "compile error CS0246 again")
            .await;
        assert_eq!(h.state(&campaign), CampaignState::Failed);
        assert!(h.last_text().contains("Campaign stopped"));
    });
}

/// CampaignManager > a boot during a provider outage parks the dead tip WITHOUT charging an attempt, and recovery resubmits
#[test]
fn a_boot_during_a_provider_outage_parks_the_dead_tip() {
    run_case(|h| async move {
        let chain = Chain::declare(&h, "cm-boot");
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        h.health.record_overloaded("cm-boot", "quota wall");
        h.tasks().mark_terminal(
            "task_1",
            TaskStatus::Failed,
            Some("All providers are in cooldown"),
        );

        h.manager().resume_active().await.unwrap();
        h.wait_state(&campaign, CampaignState::Failed).await;
        assert_eq!(h.submitted(), 1);
        assert!(h.campaign(&campaign).auto_revive_at.unwrap() > now_ms());
        assert_eq!(h.milestone(&campaign, 0).budgets.attempts, 1.0); // not charged
        h.health.clear_provider_state("cm-boot");
        h.manager().schedule_auto_revive(&campaign, 20.0, None);
        h.wait_submitted(2).await;
        drop(chain);
    });
}

/// CampaignManager > a restart while state='planning' resumes the persisted ladder instead of replanning
#[test]
fn a_restart_while_planning_resumes_the_persisted_ladder() {
    run_case(|h| async move {
        own_manager(
            &h,
            "campaigns-planning.db",
            FakePlanner::bare(default_ladder()),
            |_| {},
        );
        h.manager().attach_events();

        let mut saved = campaign_literal(
            "campaign_planning_1",
            CampaignState::Planning,
            &h.project_root,
        );
        saved.gdd_path = Some("docs/Game_GDD.md".into());
        saved.milestones = default_ladder()
            .ladder
            .milestones
            .iter()
            .enumerate()
            .map(|(i, m)| CampaignMilestone {
                spec: MilestoneSpec {
                    id: format!("m{}", i + 1),
                    title: m.title.clone(),
                    prompt: m.prompt.clone(),
                    ..MilestoneSpec::default()
                },
                status: MilestoneStatus::Pending,
                evidence: AttemptEvidence::default(),
                budgets: GateBudgets::default(),
            })
            .collect();
        h.save(&saved.into());

        h.manager().resume_active().await.unwrap();
        h.wait_submitted(1).await;

        assert!(h.planner().plan_calls.borrow().is_empty());
        assert!(h.prompt_of(0).contains("foundations"));
        let fresh = h.campaign("campaign_planning_1");
        assert_eq!(fresh.state, CampaignState::Executing);
        assert_eq!(fresh.milestones.len(), 3);
        assert_eq!(fresh.milestones[0].budgets.attempts, 1.0);
    });
}

/// CampaignManager > an idea-mode restart before the draft was submitted re-drafts, never plans from another game's GDD
#[test]
fn an_idea_mode_restart_before_the_draft_was_submitted_redrafts() {
    run_case(|h| async move {
        own_manager(
            &h,
            "campaigns-idea.db",
            FakePlanner::bare(default_ladder()),
            |_| {},
        );
        h.manager().attach_events();

        let mut saved =
            campaign_literal("campaign_idea_1", CampaignState::Planning, &h.project_root);
        saved.idea_text = Some("an orchard game where pears ripen in winter".into());
        h.save(&saved.into());

        h.manager().resume_active().await.unwrap();
        h.wait_submitted(1).await;

        assert!(h.planner().plan_calls.borrow().is_empty());
        assert!(
            h.prompt_of(0)
                .contains("an orchard game where pears ripen in winter")
        );
        let fresh = h.campaign("campaign_idea_1");
        assert_eq!(fresh.state, CampaignState::DraftingGdd);
        assert_eq!(fresh.gdd_path, None); // the other game's GDD was not adopted
    });
}

/// CampaignManager > a draft parked by an outage self-revives by re-drafting, not by planning from an unrelated GDD
#[test]
fn a_draft_parked_by_an_outage_self_revives_by_redrafting() {
    run_case(|h| async move {
        let chain = Chain::declare(&h, "cm-revive-draft");
        h.health.record_overloaded("cm-revive-draft", "quota wall");
        let campaign = h.idea("a roguelike about ash");
        h.tasks()
            .set_updated_at("task_1", now_ms() - 30.0 * 60_000.0);
        h.tasks().emit(
            "task:failed",
            "task_1",
            "Task execution failed: All providers are in cooldown.",
        );
        h.wait_state(&campaign, CampaignState::Failed).await;

        h.health.clear_provider_state("cm-revive-draft");
        h.manager().schedule_auto_revive(&campaign, 20.0, None);

        h.wait_state(&campaign, CampaignState::DraftingGdd).await;
        assert_eq!(h.submitted(), 2);
        assert!(h.prompt_of(1).contains("a roguelike about ash"));
        let revived = h.campaign(&campaign);
        assert_eq!(revived.gdd_path, None); // docs/Game_GDD.md belongs to another game
        assert_eq!(revived.auto_revive_at, None);
        assert_eq!(revived.draft_attempts, 0.0); // the outage still charges no round
        drop(chain);
    });
}

/// CampaignManager > resumeActive leaves a still-running task alone
#[test]
fn resume_active_leaves_a_still_running_task_alone() {
    run_case(|h| async move {
        h.begin("# GDD");
        h.wait_submitted(1).await;

        h.manager().resume_active().await.unwrap(); // task_1 still 'executing' in the fake
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > a structural bounce followed by a tree that passes DELIVERS, and the headline follows the newest measurement
#[test]
fn a_structural_bounce_followed_by_a_passing_tree_delivers() {
    run_case(|h| async move {
        h.write_slop_project();
        let campaign = h.run_ladder_to_delivery().await;
        h.settle("integrated, all 42 tests pass");
        h.wait_submitted(4).await;
        assert_eq!(
            h.milestone(&campaign, 2).evidence.structure_refused,
            Some(true)
        );
        // The sprint places the prefab; the flag must follow the re-measure.
        h.write_built_project();
        h.settle("prefabs placed, all 42 tests pass");
        h.wait_for(|| h.state(&campaign) != CampaignState::Executing)
            .await;
        assert_eq!(h.state(&campaign), CampaignState::Done);
        assert_eq!(
            h.milestone(&campaign, 2).evidence.structure_refused,
            Some(false)
        );
        let report = h.first_text("Campaign delivery");
        assert!(!report.split('\n').next().unwrap().contains("NOT DELIVERED"));
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > a terminal failure that merely MENTIONS a provider on a healthy chain stops — no self-revival
#[test]
fn a_terminal_failure_that_merely_mentions_a_provider_stops() {
    run_case(|h| async move {
        h.health.clear_provider_state("claude");
        set_live_chain_member_names(&["claude".to_owned()]);
        const FAILURE: &str = "sprite provider 'local' returned PLACEHOLDER";
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        h.tasks().emit("task:failed", "task_1", FAILURE);
        h.wait_submitted(2).await;
        // It self-revives with a CHANGED APPROACH, a bounded number of times.
        h.fail_until_stopped(&campaign, FAILURE).await;
        assert_eq!(h.campaign(&campaign).auto_revive_at, None);
        assert!(h.last_text().contains("Campaign stopped"));
        assert!(!h.told("Self-revival armed"));
        assert!(!h.told("paused by a provider outage"));
        // Bounded: exactly the revive budget, not a round per failure forever.
        assert_eq!(
            h.campaign(&campaign).delivery.implementation_revives,
            Some(2.0)
        );
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > a tree that still does not compile after the delivery bounces is NOT delivered
#[test]
fn a_tree_that_still_does_not_compile_after_the_bounces_is_not_delivered() {
    run_case(|h| async move {
        h.write_built_project();
        let campaign = h.run_ladder_to_delivery().await;
        let mut broken = compile(false, true);
        broken.errors = Some(47.0);
        broken.detail = Some("47 error(s)".into());
        *h.knobs.compile_verdict.borrow_mut() = broken;
        let mut i = 0;
        while i < 4 && h.state(&campaign) == CampaignState::Executing {
            let before = h.submitted();
            h.settle(&format!("shipping it (round {i})"));
            h.wait_for(|| h.submitted() > before || h.state(&campaign) != CampaignState::Executing)
                .await;
            if h.submitted() == before {
                break;
            }
            i += 1;
        }
        h.wait_for(|| h.state(&campaign) != CampaignState::Executing)
            .await;
        assert_eq!(h.state(&campaign), CampaignState::Failed);
        assert!(h.error(&campaign).contains("does not compile"));
        let report = h.first_text("NOT DELIVERED");
        let headline = report.split('\n').next().unwrap();
        assert!(headline.contains("does not compile"));
        assert!(headline.contains("47 error(s)"));
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > the second delivery bounce carries the CURRENT reason, not the first one
#[test]
fn the_second_delivery_bounce_carries_the_current_reason() {
    run_case(|h| async move {
        h.write_built_project();
        let campaign = h.run_ladder_to_delivery().await;
        // Bounce 1: no verdict at all (compiles) — the sprint ran no suite.
        *h.settling.run_record.borrow_mut() = None;
        // Sprint B's record is still on disk; a real previous sprint's record is minutes old.
        let sprint_b = format!("{}/Recordings/tests/playmode-last.json", h.project_root);
        if std::path::Path::new(&sprint_b).exists() {
            set_mtime(&sprint_b, now_ms() - 60_000.0);
        }
        h.tasks().emit("task:completed", "task_3", "done, trust me");
        h.wait_submitted(4).await;
        assert!(h.prompt_of(3).contains("no test run was observed"));
        assert!(!h.prompt_of(3).contains("DOES NOT COMPILE"));
        // Bounce 2: an unfiltered green, but the compile is now broken.
        *h.settling.run_record.borrow_mut() = Some(GREEN_RECORD.to_owned());
        let mut broken = compile(false, true);
        broken.errors = Some(3.0);
        *h.knobs.compile_verdict.borrow_mut() = broken;
        h.settle("suite green");
        h.wait_submitted(5).await;
        let prompt = h.prompt_of(4);
        assert!(prompt.contains("THE PROJECT DOES NOT COMPILE"));
        assert!(!prompt.contains("no test run was observed"));
        assert_eq!(prompt.split("DELIVERY VERIFICATION REQUIRED").count(), 2);
        assert_eq!(h.state(&campaign), CampaignState::Executing);
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > an AUDIO remediation sprint is not judged by the sprite count
#[test]
fn an_audio_remediation_sprint_is_not_judged_by_the_sprite_count() {
    run_case(|h| async move {
        own_manager(
            &h,
            "campaigns-audio-gap.db",
            audit_once(vec![
                "Orchard sound: no wind or graft cue list implemented".to_owned(),
            ]),
            |_| {},
        );
        *h.manager().probes.placeholder_art.borrow_mut() = Some(Rc::new(|| (100.0, 95.0)));
        h.manager().attach_events();
        let campaign = h.begin("# GDD text");
        h.to_final_sprint().await;
        h.settle("final report");
        h.wait_submitted(4).await; // mcov1 (audio)
        let mcov1 = || {
            h.campaign(&campaign)
                .milestones
                .into_iter()
                .find(|m| m.spec.id == "mcov1")
                .unwrap()
        };
        let mut i = 0;
        while i < 4 && mcov1().status == MilestoneStatus::Running {
            let before = h.submitted();
            h.settle("SFX cue list generated with unity_generate_audio and wired");
            h.wait_for(|| mcov1().status != MilestoneStatus::Running || h.submitted() > before)
                .await;
            i += 1;
        }
        assert_eq!(mcov1().status, MilestoneStatus::Green);
        assert_ne!(mcov1().budgets.art_bounced, Some(true));
        assert!(
            !h.tasks()
                .submitted
                .borrow()
                .iter()
                .any(|t| t.prompt.contains("ART NOT PRODUCED"))
        );
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > revival resets the art and prose one-shots and strips stale time-box directives
#[test]
fn revival_resets_the_art_and_prose_one_shots_and_strips_time_box_directives() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        h.edit(&campaign, |c| {
            let m = &mut c.milestones[0];
            m.budgets.art_bounced = Some(true);
            m.budgets.pros_only_bounced = Some(true);
            m.evidence.structure_refused = Some(true);
            let prompt = format!(
                "{}\n\nTIME BOX (6h elapsed, escalation 1/2): this sprint has run far past its budget. NARROW THE SCOPE NOW: x beats another broad attempt.\n\nTIME BOX EXHAUSTED (9h after two scope narrowings): this attempt is charged. Deliver ONLY the single smallest verifiable increment and stop.",
                m.spec.prompt.to_string_lossy()
            );
            m.spec.prompt = prompt.as_str().into();
            c.state = CampaignState::Failed;
        });
        assert!(h.revive().await);
        h.wait_submitted(2).await;
        let revived = h.milestone(&campaign, 0);
        assert_eq!(revived.budgets.art_bounced, Some(false));
        assert_eq!(revived.budgets.pros_only_bounced, Some(false));
        assert_eq!(revived.evidence.structure_refused, Some(false));
        assert!(!h.prompt_of(1).contains("TIME BOX"));
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > stripTimeBoxDirectives removes both the narrowing blocks and the exhausted line
#[test]
fn strip_time_box_directives_removes_both_blocks() {
    let p = "base\n\nTIME BOX (6h elapsed, escalation 1/2): blah beats another broad attempt.\n\nTIME BOX EXHAUSTED (9h after two scope narrowings): this attempt is charged. Deliver ONLY x and stop.";
    assert_eq!(
        strip_time_box_directives(&p.into()).unwrap(),
        JsString::from("base")
    );
}

/// CampaignManager > defects the gate review found (2026-09-07) > a shutdown-caused tip found at boot is resubmitted even when the time box is past its last narrowing
#[test]
fn a_shutdown_caused_tip_found_at_boot_is_resubmitted() {
    run_case(|h| async move {
        let campaign = h.begin("# GDD");
        h.wait_submitted(1).await;
        h.edit(&campaign, |c| {
            let m = &mut c.milestones[0];
            m.budgets.time_box_escalations = Some(2.0);
            m.budgets.attempts = 2.0;
            m.evidence.started_at_ms = Some(now_ms() - 7.0 * 3_600_000.0);
        });
        h.tasks().mark_terminal(
            "task_1",
            TaskStatus::Blocked,
            Some(&format!(
                "{SYSTEM_INTERRUPTION_MARKER} Task durduruldu (shutting down)"
            )),
        );
        h.manager().resume_active().await.unwrap();
        h.wait_submitted(2).await;
        assert_eq!(h.state(&campaign), CampaignState::Executing);
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > a campaign started while every provider is cooling parks before submitting anything
#[test]
fn a_campaign_started_while_every_provider_is_cooling_parks() {
    run_case(|h| async move {
        let chain = Chain::declare(&h, "cm-start");
        h.health.record_overloaded("cm-start", "quota wall");
        let campaign = h.begin("# GDD");
        h.wait_state(&campaign, CampaignState::Failed).await;
        assert_eq!(h.submitted(), 0);
        assert!(h.campaign(&campaign).auto_revive_at.unwrap() > now_ms());
        assert!(h.last_text().contains("every provider is in cooldown"));
        h.health.clear_provider_state("cm-start");
        h.manager().schedule_auto_revive(&campaign, 20.0, None);
        h.wait_submitted(1).await;
        drop(chain);
    });
}

/// CampaignManager > defects the gate review found (2026-09-07) > a partial delivery that stopped on a refusal is re-sent after a restart; a plain failure is not
#[test]
fn a_partial_delivery_that_stopped_on_a_refusal_is_re_sent_a_plain_failure_is_not() {
    run_case(|h| async move {
        let a = h.begin("# GDD");
        h.edit(&a, |c| {
            c.state = CampaignState::Failed;
            c.last_error = Some("NOT DELIVERED — The shipped scenes render NOTHING".into());
            c.delivery.delivery_reported = Some(false);
        });
        let b = h
            .manager()
            .start_from_gdd(&ctx(), &"# GDD 2".into(), Some("docs/Game2_GDD.md"))
            .unwrap()
            .with(|c| c.id.clone());
        h.edit(&b, |c| {
            c.state = CampaignState::Failed;
            c.last_error = Some("m1 failed after 2 attempts: compile exploded".into());
            c.delivery.delivery_reported = Some(false);
        });
        let unreported: Vec<String> = h
            .storage()
            .list_unreported_deliveries()
            .unwrap()
            .iter()
            .map(|c| c.id.clone())
            .collect();
        assert_eq!(unreported, vec![a]);
    });
}

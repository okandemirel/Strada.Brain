//! `campaign-manager.test.ts`, the cases starting in lines 2674-4004 (`W9-CAMT1`).
//!
//! The `it.each` at line 3349 (the envelope commit, eleven layouts) is one loop here.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::process::Command;
use std::rc::Rc;

use sb_acceptance::campaign::evidence_ledger::{EvidenceLedger, LedgerRow, artifact_digest};
use sb_acceptance::campaign::model::{
    Campaign, CampaignMilestone, CampaignState, DeliveryState, GateBudgets, MilestoneSpec,
    MilestoneStatus,
};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::types::{TaskCommand, TaskStatus};
use sb_js::json::Value;
use sb_replay::object;
use sb_rt::{Owned, date_now, sleep};
use sb_values::tasks::interruption::SYSTEM_INTERRUPTION_MARKER;
use sha2::{Digest, Sha256};

use super::manager::{PlayerFailure, RunAnswer};
use super::tests_camt1_support::{
    Ctl, FakePlanner, FakeTasks, H, case, iso_now, js, set_mtime, wait_for, write,
};
use super::{CampaignCell, CampaignManagerOptions};
use crate::Error;
use crate::campaign::campaign_planner::CoverageGaps;
use crate::re::{Rx, js_regex};

js_regex!(
    COMMIT_NOTE_RE,
    r"Committed \d+ file\(s\) as `[0-9a-f]+`:",
    ""
);
js_regex!(
    ENVELOPE_NOTE_RE,
    r"^ Committed \d+ file\(s\) as `[0-9a-f]+`: .*SprintWork\.cs",
    ""
);

const HOUR_MS: f64 = 60.0 * 60_000.0;
const VERDICT_REL: &str = "Recordings/player-playthrough/playthrough-verdict.json";

// ---- git ----

/// `execFileSync("git", ["-C", root, ...args])`, with more environment for this one call.
fn git_with(root: &str, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let out = Command::new("git")
        .args(["-C", root])
        .args(args)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn git(root: &str, args: &[&str]) -> String {
    git_with(root, args, &[]).unwrap_or_else(|error| panic!("git {args:?}: {error}"))
}

/// `git init` and the identity of the case.
fn init_repo(root: &str, email: &str, name: &str) {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", email]);
    git(root, &["config", "user.name", name]);
}

fn commit_all(root: &str, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

// ---- the projects of the structural delivery gate ----

/// `putAsset`: a file plus the `.meta` sidecar Unity uses to address it by guid.
fn put_asset(h: &H, rel: &str, body: &str, guid: Option<&str>) {
    h.write_project(rel, body);
    if let Some(guid) = guid {
        h.write_project(
            &format!("{rel}.meta"),
            &format!("fileFormatVersion: 2\nguid: {guid}\n"),
        );
    }
}

const UNITY_HEADER: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const CAMERA_DOC: &str = "--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: 0\n";

fn write_slop_project(h: &H) {
    let guid = format!("{:a>32}", 0);
    put_asset(
        h,
        "ProjectSettings/EditorBuildSettings.asset",
        &format!(
            "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Grove.unity\n    guid: {guid}\n"
        ),
        None,
    );
    put_asset(
        h,
        "Assets/Scenes/Grove.unity",
        &format!("{UNITY_HEADER}{CAMERA_DOC}"),
        Some("5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5"),
    );
    put_asset(
        h,
        "Assets/Prefabs/Sapling.prefab",
        &format!(
            "{UNITY_HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Sapling\n--- !u!212 &8\nSpriteRenderer:\n  m_Enabled: 1\n  m_Materials:\n  - {{fileID: 2100000, guid: aaaabbbbccccddddeeeeffff00001111, type: 2}}\n  m_Sprite: {{fileID: 21300000, guid: 22222222222222222222222222222222, type: 3}}\n"
        ),
        Some("11111111111111111111111111111111"),
    );
    put_asset(
        h,
        "Assets/Art/sapling.png",
        "pixels",
        Some("22222222222222222222222222222222"),
    );
    put_asset(
        h,
        "Assets/Scripts/OrchardBuilder.cs",
        "class OrchardBuilder { void B() { GameObject.CreatePrimitive(PrimitiveType.Capsule); } }",
        Some("66666666666666666666666666666666"),
    );
}

/// The same project with the prefab actually placed in the shipped scene.
fn write_built_project(h: &H) {
    write_slop_project(h);
    put_asset(
        h,
        "Assets/Scenes/Grove.unity",
        &format!(
            "{UNITY_HEADER}{CAMERA_DOC}--- !u!1001 &1001\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: 11111111111111111111111111111111, type: 3}}\n"
        ),
        Some("5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5"),
    );
}

async fn run_ladder_to_delivery(h: &H, gdd: &str) -> String {
    let id = h.id(&h.start_gdd(gdd));
    h.submitted(1).await;
    h.settle("sprint A done");
    h.submitted(2).await;
    h.settle("sprint B done");
    h.submitted(3).await;
    id
}

/// The delivery message is sent after `done` is persisted.
async fn delivery_sent(h: &H) {
    wait_for("the delivery message", || h.ctl.told("Campaign delivery")).await;
}

/// `/first.*then/`: both on one line, in this order.
fn line_has(text: &str, first: &str, then: &str) -> bool {
    text.lines().any(|line| {
        line.split_once(first)
            .is_some_and(|(_, rest)| rest.contains(then))
    })
}

fn matches(key: &'static crate::re::Key, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    key.test(&units).unwrap()
}

// ---- cases that build a manager of their own ----

/// `onTaskCompleted`, which in the original is one variable for every fake task manager.
fn on_task_completed(ctl: &Ctl) {
    let verdict = format!(
        "{}/Recordings/playthrough/playthrough-verdict.json",
        ctl.project_root
    );
    if std::path::Path::new(&verdict).exists() {
        set_mtime(&verdict, date_now());
    }
    let Some(said) = ctl.run_record.borrow().clone() else {
        return;
    };
    let mut record = sb_js::json::Object::default();
    record.insert("measuredAt", Value::from(iso_now().as_str()));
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
}

/// `tasks = new FakeTaskManager()`.
fn fresh_tasks(h: &mut H) {
    let tasks = Rc::new(FakeTasks::default());
    let ctl = h.ctl.clone();
    tasks.on_task_completed(move || on_task_completed(&ctl));
    h.tasks = tasks;
}

/// `storage.close(); storage = new CampaignStorage(join(dir, name))`.
fn fresh_storage(h: &mut H, name: &str) {
    use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
    h.storage.close().unwrap();
    h.storage = Rc::new(
        CampaignStorage::new(
            h.db.clone(),
            &format!("{}/{name}", h.dir),
            CampaignStorageOptions::default(),
        )
        .unwrap(),
    );
}

/// The options a case writes itself: storage, planner, task manager, messenger and project root,
/// without what `beforeEach` adds.
fn bare(options: &mut CampaignManagerOptions) {
    options.implementation_revive_delay_ms = None;
    options.vision_provider = None;
    options.verify_compile = None;
    options.build_player = None;
    options.run_playmode_suite = None;
    options.run_player = None;
    options.attach = None;
    options.retry_adoption_grace_ms = None;
    options.completed_settle_delay_ms = None;
    options.milestone_time_box_ms = None;
}

/// `planner: { planMilestones, auditCoverage }`: there is no `resolveCoverageGaps`.
fn planner_without_resolve() -> Rc<FakePlanner> {
    let planner = FakePlanner::default();
    *planner.resolve.borrow_mut() = Rc::new(|_| {
        Err(Error::new(
            "this.planner.resolveCoverageGaps is not a function",
        ))
    });
    Rc::new(planner)
}

/// A campaign literal of a case, with the milestones the case passes beside it.
fn campaign_of(h: &H, id: &str, milestones: &[&str]) -> CampaignCell {
    let now = date_now();
    let campaign = Campaign {
        id: id.to_owned(),
        chat_id: "chat".into(),
        channel_type: "cli".into(),
        user_id: "u".into(),
        conversation_id: None,
        project_root: h.project_root.clone(),
        state: CampaignState::Executing,
        gdd_sha256: None,
        idea_text: None,
        started_from: None,
        gdd_path: None,
        gdd_to_confirm: None,
        plan_coverage: None,
        gdd_text: None,
        gdd_revision: None,
        draft_task_id: None,
        draft_attempts: 0.0,
        draft_deferred_since: None,
        milestones: milestones
            .iter()
            .map(|milestone| CampaignMilestone {
                spec: MilestoneSpec {
                    id: (*milestone).to_owned(),
                    title: js("Delivery"),
                    prompt: js("p"),
                    ..MilestoneSpec::default()
                },
                status: MilestoneStatus::Running,
                evidence: Default::default(),
                budgets: GateBudgets {
                    attempts: 1.0,
                    ..GateBudgets::default()
                },
            })
            .collect(),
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
    };
    Owned::new(campaign.into())
}

// ---- receipts and the ledger ----

/// `JSON.stringify` of a receipt; `target` is left out where the original's is `undefined`.
fn receipt(fields: Vec<(&str, Value)>, target: Option<&str>) -> String {
    let mut record = sb_js::json::Object::default();
    for (key, value) in fields {
        record.insert(key, value);
    }
    if let Some(target) = target {
        record.insert("target", Value::from(target));
    }
    sb_js::json::stringify(&Value::Object(record)).unwrap()
}

fn execution(completed: bool, exit_code: Option<f64>, timed_out: bool) -> Value {
    object([
        ("completed", completed.into()),
        ("exitCode", exit_code.map_or(Value::Null, Value::from)),
        ("timedOut", timed_out.into()),
    ])
}

/// The one session a receipt answers with.
fn session(source: &str, observed: bool) -> Value {
    let mut fields = vec![
        ("requestedIndex", Value::from(1.0)),
        ("index", Value::from(1.0)),
        ("identityVerified", Value::from(true)),
        ("identitySource", Value::from(source)),
        ("actions", Value::from(12.0)),
        ("outcome", Value::from("Won")),
        ("reachedOutcome", Value::from(true)),
        ("seconds", Value::from(9.0)),
    ];
    if observed {
        fields.push(("observedIndex", Value::from(1.0)));
    }
    let record: sb_js::json::Object = fields.into_iter().collect();
    Value::Array(vec![Value::Object(record)])
}

/// The fields every play-through receipt of these cases carries.
fn play_fields(run_id: &str, revision: &str, artifact: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("schemaVersion", 1.0.into()),
        ("runId", run_id.into()),
        ("kind", "playthrough".into()),
        ("medium", "player".into()),
        ("revision", revision.into()),
        ("artifactSha256", digest_of(artifact).as_str().into()),
    ]
}

fn digest_of(artifact: &str) -> String {
    artifact_digest(Some(artifact)).unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn answer(receipt: String) -> Option<RunAnswer> {
    Some(RunAnswer {
        receipt: Some(js(&receipt)),
        detail: None,
    })
}

/// The rows of one milestone in the project's ledger.
fn ledger_rows(h: &H, campaign_id: &str, milestone_id: &str) -> Vec<LedgerRow> {
    let ledger = EvidenceLedger::new(
        &h.db,
        &format!("{}/.strada/campaign-evidence.db", h.project_root),
    )
    .unwrap();
    let rows = ledger.for_milestone(campaign_id, milestone_id).unwrap();
    ledger.close().unwrap();
    rows
}

fn last_milestone_id(h: &H, id: &str) -> String {
    h.stored(id).milestones.last().unwrap().spec.id.clone()
}

/// `r.refusal ?? "admitted"` of each row.
fn decisions(rows: &[LedgerRow]) -> Vec<String> {
    rows.iter()
        .map(|r| r.refusal.clone().unwrap_or_else(|| "admitted".into()))
        .collect()
}

fn record_sha_length(row: &LedgerRow) -> usize {
    row.record_sha256
        .as_deref()
        .map_or(0, |sha| sha.encode_utf16().count())
}

/// The artifact the receipt cases play; its path.
fn put_artifact(h: &H) -> String {
    let artifact = h.path("Builds/StandaloneOSX/Game.app");
    write(&artifact, "the bytes that were built");
    artifact
}

fn build_of(artifact: &str) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some("StandaloneOSX".into()),
        artifact_path: Some(artifact.into()),
        size_bytes: Some(25.0),
        duration_ms: Some(1.0),
        scenes: Some(1.0),
        ..PlayerBuildEvidence::default()
    }
}

// ---- structural delivery gate ----

/// does NOT declare delivery once the structural refusal has outlasted its budget
#[test]
fn does_not_declare_delivery_once_the_structural_refusal_has_outlasted_its_budget() {
    case(async |h| {
        write_slop_project(h);
        let id = run_ladder_to_delivery(h, "# GDD").await;

        for i in 0..8 {
            if h.stored(&id).state != CampaignState::Executing {
                break;
            }
            let before = h.tasks.submitted();
            h.settle(&format!("integrated, all 42 tests pass (round {i})"));
            wait_for("a bounce or the end", || {
                h.tasks.submitted() > before || h.stored(&id).state != CampaignState::Executing
            })
            .await;
            if h.tasks.submitted() == before {
                break;
            }
        }

        wait_for("the campaign settled", || {
            h.stored(&id).state != CampaignState::Executing
        })
        .await;
        assert_eq!(h.stored(&id).state, CampaignState::Failed);
        let report = h
            .ctl
            .messages
            .borrow()
            .iter()
            .map(|(_, t)| t.clone())
            .find(|t| t.contains("NOT DELIVERED"))
            .expect("a NOT DELIVERED report");
        assert!(report.split('\n').next().unwrap().contains("NOT DELIVERED"));
        assert!(report.contains("render NOTHING"));
        assert!(report.contains("kampanya devam"));
        assert_ne!(h.stored(&id).state, CampaignState::Done);
        assert_ne!(h.stored(&id).delivery.delivery_reported, Some(true));
    });
}

/// refuses delivery when the shipped scenes render nothing and the art sits unbound
#[test]
fn refuses_delivery_when_the_shipped_scenes_render_nothing_and_the_art_sits_unbound() {
    case(async |h| {
        write_slop_project(h);
        let id = run_ladder_to_delivery(h, "# GDD").await;

        h.settle("integrated, all 42 tests pass");
        h.submitted(4).await;

        let after = h.stored(&id);
        assert_eq!(after.state, CampaignState::Executing);
        assert_eq!(after.milestones[2].evidence.structure_refused, Some(true));
        assert_eq!(
            after.milestones[2].budgets.delivery_verification_bounces,
            Some(1.0)
        );
        let prompt = h.tasks.prompt(3);
        assert!(prompt.contains("DELIVERY REFUSED — THE GAME IS NOT BUILT AS THE GDD SPECIFIES"));
        assert!(prompt.contains("Assets/Scenes/Grove.unity"));
        assert!(prompt.contains("0 renderer components"));
        assert!(prompt.contains("Assets/Prefabs/Sapling.prefab"));
        assert!(prompt.contains("GameObject.CreatePrimitive"));
        assert!(!h.ctl.told("Campaign delivery"));
    });
}

/// delivers a scene that places real prefabs, and the report says what it measured
#[test]
fn delivers_a_scene_that_places_real_prefabs_and_the_report_says_what_it_measured() {
    case(async |h| {
        write_built_project(h);
        h.write_project(
            "ProjectSettings/ProjectSettings.asset",
            "PlayerSettings:\n  companyName: DefaultCompany\n  productName: Grove\n  defaultScreenOrientation: 2",
        );
        let id = run_ladder_to_delivery(h, "# GDD").await;

        h.settle("integrated, all 42 tests pass");
        h.state(&id, CampaignState::Done).await;

        assert_ne!(
            h.stored(&id).milestones[2].evidence.structure_refused,
            Some(true)
        );
        let report = h.ctl.last_message();
        assert!(report.contains("What the shipped scenes actually contain"));
        assert!(report.contains("Shipped scenes PLACE 1 renderer component"));
        assert!(report.contains("Assets/Scenes/Grove.unity"));
        assert!(report.contains("What this build assumed, because the document does not say"));
        assert!(report.contains("application identity"));
        assert!(report.contains("Negative controls:"));
    });
}

/// discloses the GDD's own dimensionality against the shipped scenes, without refusing
#[test]
fn discloses_the_gdds_own_dimensionality_against_the_shipped_scenes_without_refusing() {
    case(async |h| {
        write_built_project(h);
        let id = run_ladder_to_delivery(
            h,
            "# GDD\n\n## Look and feel\nMatte papier-mache 3D trees in muted autumn colours, seen from a top-down camera with no outlines.",
        )
        .await;

        h.settle("integrated, all 42 tests pass");
        h.state(&id, CampaignState::Done).await;
        delivery_sent(h).await;

        let report = h.ctl.last_message();
        assert!(report.contains("The GDD asks for 3D"));
        assert!(report.contains("0 mesh renderer(s)"));
        assert!(report.contains("1 sprite renderer(s)"));
        assert!(
            report
                .contains("Camera projection in the shipped scenes: 0 orthographic, 1 perspective")
        );
        assert_ne!(
            h.stored(&id).milestones[2].evidence.structure_refused,
            Some(true)
        );
    });
}

/// says the shipped scenes were NOT structurally checked rather than passing silently
#[test]
fn says_the_shipped_scenes_were_not_structurally_checked_rather_than_passing_silently() {
    case(async |h| {
        let id = run_ladder_to_delivery(h, "# GDD").await;
        h.settle("integrated, all 42 tests pass");
        h.state(&id, CampaignState::Done).await;
        delivery_sent(h).await;

        let report = h.ctl.last_message();
        assert!(report.contains("NOT measured: no Assets/ directory"));
        assert_ne!(
            h.stored(&id).milestones[2].evidence.structure_refused,
            Some(true)
        );
    });
}

// ---- retries, time box, outages, revival ----

/// a milestone retry carries the previous attempt's progress without persisting it
#[test]
fn a_milestone_retry_carries_the_previous_attempts_progress_without_persisting_it() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;

        h.tasks.state.borrow_mut().progress_blocks.insert(
            "task_1".into(),
            js("\n\nPREVIOUS ATTEMPT PROGRESS (verify before redoing any of it):\n- Assets/Scripts/Grove.cs"),
        );
        h.tasks
            .emit("task:failed", "task_1", Some("compile exploded"));
        h.submitted(2).await;

        assert!(h.tasks.prompt(1).contains("PREVIOUS ATTEMPT PROGRESS"));
        assert!(h.tasks.prompt(1).contains("Assets/Scripts/Grove.cs"));
        let fresh = h.stored(&id);
        assert!(
            !fresh.milestones[0]
                .spec
                .prompt
                .to_string_lossy()
                .contains("PREVIOUS ATTEMPT PROGRESS")
        );
    });
}

/// strips retry-machinery noise from the failure tail and keeps only one tail
#[test]
fn strips_retry_machinery_noise_from_the_failure_tail_and_keeps_only_one_tail() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;

        h.tasks.emit(
            "task:failed",
            "task_1",
            Some("Transient failure — worker crashed mid-epoch. Grove.cs does not compile"),
        );
        h.submitted(2).await;
        let prompt = h.stored(&id).milestones[0].spec.prompt.to_string_lossy();
        assert!(prompt.contains("Grove.cs does not compile"));
        assert!(!prompt.contains("Transient failure —"));
    });
}

/// rejects a completion that left the repository untouched (one no-work bounce)
#[test]
fn rejects_a_completion_that_left_the_repository_untouched_one_no_work_bounce() {
    case(async |h| {
        init_repo(&h.project_root, "t@t", "t");
        commit_all(&h.project_root, "baseline");
        // Commit times are second-granular.
        sleep(1100.0).await;

        let gdd = std::fs::read_to_string(h.path("docs/Game_GDD.md")).unwrap();
        let id = h.id(&h.start_gdd(&gdd));
        h.submitted(1).await;

        h.settle("sprint A done (allegedly)");
        h.submitted(2).await;
        let bounced = h.stored(&id);
        assert_eq!(bounced.milestones[0].status, MilestoneStatus::Running);
        assert!(
            bounced.milestones[0]
                .spec
                .prompt
                .to_string_lossy()
                .contains("NO WORK DETECTED")
        );
        assert_eq!(bounced.milestones[0].budgets.attempts, 1.0);

        h.settle("sprint A done again");
        wait_for("sprint A green", || {
            h.stored(&id).milestones[0].status == MilestoneStatus::Green
        })
        .await;
    });
}

/// time-box forces scope narrowing when a sprint spins past its budget
#[test]
fn time_box_forces_scope_narrowing_when_a_sprint_spins_past_its_budget() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;

        backdate(h, &id, 3.0);
        h.tasks
            .emit("task:failed", "task_1", Some("compile still red"));
        h.submitted(2).await;

        let fresh = h.stored(&id);
        assert!(h.tasks.prompt(1).contains("TIME BOX"));
        assert!(h.tasks.prompt(1).contains("NARROW THE SCOPE"));
        assert_eq!(fresh.milestones[0].budgets.time_box_escalations, Some(1.0));
        assert_eq!(fresh.milestones[0].budgets.attempts, 1.0);

        // A second overrun replaces the directive instead of stacking it.
        backdate(h, &id, 3.0);
        h.tasks
            .emit("task:failed", "task_2", Some("compile still red"));
        h.submitted(3).await;
        let prompt = h.tasks.prompt(2);
        assert_eq!(prompt.matches("TIME BOX (").count(), 1);
        assert!(prompt.contains("escalation 2/2"));
        assert!(h.ctl.told("narrowing scope"));
    });
}

/// `milestones[0].startedAtMs = Date.now() - hours`, saved.
fn backdate(h: &H, id: &str, hours: f64) {
    let mut stored = h.stored(id);
    stored.milestones[0].evidence.started_at_ms = Some(date_now() - hours * HOUR_MS);
    h.save(&stored);
}

/// the time box does not supersede an attempt that finished while it warned (Codex 2026-09-13 AK#7)
#[test]
fn the_time_box_does_not_supersede_an_attempt_that_finished_while_it_warned() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        backdate(h, &id, 3.0);

        let tasks = h.tasks.clone();
        *h.ctl.messenger_hook.borrow_mut() = Some(Rc::new(move || {
            tasks.mark_terminal("task_1", TaskStatus::Completed);
        }));
        let campaign = Owned::new(h.stored(&id));
        let milestone = h.stored(&id).milestones[0].spec.id.clone();
        let escalated = h
            .manager
            .escalate_if_past_time_box(&campaign, &milestone)
            .await
            .unwrap();
        *h.ctl.messenger_hook.borrow_mut() = None;

        assert!(escalated);
        assert_eq!(h.tasks.submitted(), 1);
        assert!(!h.tasks.cancelled("task_1"));
    });
}

/// the time-box binds the ADOPTION path too (a sprint cannot spin forever unadjudicated)
#[test]
fn the_time_box_binds_the_adoption_path_too() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        backdate(h, &id, 4.0);

        h.tasks.add_retry("task_1", TaskStatus::Executing);
        h.tasks.emit(
            "task:blocked",
            "task_1",
            Some("Reaped: no progress signal for 60 minutes."),
        );

        h.submitted(2).await;
        let fresh = h.stored(&id);
        assert_eq!(fresh.milestones[0].budgets.time_box_escalations, Some(1.0));
        assert!(h.tasks.prompt(1).contains("NARROW THE SCOPE"));
    });
}

/// an outage-caused settle parks the campaign WITHOUT charging an attempt, and recovery resubmits
#[test]
fn an_outage_caused_settle_parks_the_campaign_without_charging_an_attempt() {
    use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
    case(async |h| {
        h.health.clear_provider_state("cm-cool");
        set_live_chain_member_names(&["cm-cool".to_owned()]);

        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        assert_eq!(h.stored(&id).milestones[0].budgets.attempts, 1.0);

        h.health.record_overloaded("cm-cool", "quota wall");
        h.tasks
            .set_updated_at("task_1", date_now() - 30.0 * 60_000.0);
        h.tasks.emit(
            "task:failed",
            "task_1",
            Some("Task execution failed: All providers are in cooldown. Auto-retry 1/10 in ~30s."),
        );
        h.state(&id, CampaignState::Failed).await;
        assert_eq!(h.tasks.submitted(), 1);
        assert!(h.stored(&id).auto_revive_at.unwrap() > date_now());
        assert_eq!(h.stored(&id).milestones[0].budgets.attempts, 1.0);

        h.health.clear_provider_state("cm-cool");
        h.manager.schedule_auto_revive(&id, 20.0, None);
        h.submitted(2).await;

        set_live_chain_member_names(&[]);
        h.health.clear_provider_state("cm-cool");
    });
}

/// does not wait for a retry nobody promised when the chain is healthy
#[test]
fn does_not_wait_for_a_retry_nobody_promised_when_the_chain_is_healthy() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        h.tasks.emit(
            "task:blocked",
            "task_1",
            Some(
                "Completed:\nI got stuck on this task after multiple approaches.\n\nBlocked:\n[goal_x] provider_unavailable",
            ),
        );
        h.submitted(2).await;
        assert_eq!(
            h.stored(&id).milestones[0].budgets.reconcile_deferred_since,
            None
        );
    });
}

fn shutdown_message() -> String {
    format!(
        "{SYSTEM_INTERRUPTION_MARKER} The task was stopped before it finished (shutting down). Any changes it made have been kept."
    )
}

/// a graceful shutdown does not charge the milestone an attempt
#[test]
fn a_graceful_shutdown_does_not_charge_the_milestone_an_attempt() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        h.tasks
            .set_updated_at("task_1", date_now() - 30.0 * 60_000.0);
        h.tasks
            .emit("task:blocked", "task_1", Some(&shutdown_message()));
        h.submitted(2).await;

        assert_eq!(h.stored(&id).milestones[0].budgets.attempts, 1.0);
        assert_eq!(h.stored(&id).state, CampaignState::Executing);
    });
}

/// a game defect that MENTIONS shutdown is charged like any other failure
#[test]
fn a_game_defect_that_mentions_shutdown_is_charged_like_any_other_failure() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        backdate(h, &id, 4.0);

        h.tasks.emit(
            "task:blocked",
            "task_1",
            Some("The shutdown menu does not save progress."),
        );
        h.submitted(2).await;
        assert_eq!(
            h.stored(&id).milestones[0].budgets.time_box_escalations,
            Some(1.0)
        );

        // A marker quoted inside the worker's prose gets no exemption either.
        let mut second = h.stored(&id);
        second.milestones[0].evidence.started_at_ms = Some(date_now() - 4.0 * HOUR_MS);
        second.milestones[0].budgets.time_box_escalations = Some(0.0);
        h.save(&second);
        h.tasks.emit(
            "task:blocked",
            "task_2",
            Some(&format!(
                "The log said {SYSTEM_INTERRUPTION_MARKER} but the sprint simply failed."
            )),
        );
        h.submitted(3).await;
        assert_eq!(
            h.stored(&id).milestones[0].budgets.time_box_escalations,
            Some(1.0)
        );
    });
}

/// a shutdown never ends a sprint, even at its last attempt
#[test]
fn a_shutdown_never_ends_a_sprint_even_at_its_last_attempt() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        let mut stored = h.stored(&id);
        stored.milestones[0].budgets.attempts = 2.0;
        h.save(&stored);
        h.tasks
            .set_updated_at("task_1", date_now() - 30.0 * 60_000.0);

        h.tasks
            .emit("task:blocked", "task_1", Some(&shutdown_message()));
        h.submitted(2).await;

        let after = h.stored(&id);
        assert_eq!(after.state, CampaignState::Executing);
        assert_eq!(after.milestones[0].budgets.attempts, 2.0);
    });
}

/// a BLOCKED outage settle also parks without charging an attempt
#[test]
fn a_blocked_outage_settle_also_parks_without_charging_an_attempt() {
    use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
    case(async |h| {
        h.health.clear_provider_state("cm-cool2");
        set_live_chain_member_names(&["cm-cool2".to_owned()]);

        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        h.health.record_overloaded("cm-cool2", "quota wall");
        h.tasks
            .set_updated_at("task_1", date_now() - 30.0 * 60_000.0);
        h.tasks.emit(
            "task:blocked",
            "task_1",
            Some("Blocked:\n[goal_1] blocked:provider_unavailable. Auto-retry 2/10 in ~30s."),
        );
        h.state(&id, CampaignState::Failed).await;
        assert_eq!(h.tasks.submitted(), 1);
        assert_eq!(h.stored(&id).milestones[0].budgets.attempts, 1.0);
        h.health.clear_provider_state("cm-cool2");
        h.manager.schedule_auto_revive(&id, 20.0, None);
        h.submitted(2).await;

        set_live_chain_member_names(&[]);
        h.health.clear_provider_state("cm-cool2");
    });
}

/// a dead retry promise stops the deferral loop (ghost keep-alive)
#[test]
fn a_dead_retry_promise_stops_the_deferral_loop() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;

        h.tasks
            .set_updated_at("task_1", date_now() - 10.0 * 60_000.0);
        h.tasks.emit(
            "task:blocked",
            "task_1",
            Some("Transient failure — worker crashed. Auto-retry 1/10 in ~1s."),
        );
        h.submitted(2).await;
        assert_eq!(h.stored(&id).milestones[0].status, MilestoneStatus::Running);
    });
}

/// doubled settle emissions cannot consume the deferral and burn an attempt
#[test]
fn doubled_settle_emissions_cannot_consume_the_deferral_and_burn_an_attempt() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;

        let park = "Transient failure — All providers are in cooldown. Auto-retry 2/10 in ~4105s.";
        h.tasks.emit("task:blocked", "task_1", Some(park));
        h.tasks.emit("task:blocked", "task_1", Some(park));

        sleep(250.0).await;
        assert_eq!(h.tasks.submitted(), 1);
        let fresh = h.stored(&id);
        assert_eq!(fresh.state, CampaignState::Executing);
        assert_eq!(fresh.milestones[0].budgets.attempts, 1.0);
        assert!(
            fresh.milestones[0]
                .budgets
                .reconcile_deferred_since
                .unwrap()
                > 0.0
        );
    });
}

/// a stop during a full provider outage arms self-revival and revives when the chain recovers
#[test]
fn a_stop_during_a_full_provider_outage_arms_self_revival_and_revives() {
    use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
    case(async |h| {
        h.health.clear_provider_state("claude");
        set_live_chain_member_names(&["claude".to_owned()]);

        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        h.health.record_overloaded("claude", "quota wall");
        h.tasks.emit(
            "task:failed",
            "task_1",
            Some("2 fresh plans produced nothing new"),
        );

        h.state(&id, CampaignState::Failed).await;
        assert_eq!(h.tasks.submitted(), 1);
        let parked = h.stored(&id);
        assert!(parked.auto_revive_at.unwrap() > date_now());
        // The state is persisted before the message goes out.
        wait_for("the armed message", || {
            h.ctl.last_message().contains("Self-revival armed")
        })
        .await;

        h.health.clear_provider_state("claude");
        h.manager.schedule_auto_revive(&id, 20.0, None);
        h.state(&id, CampaignState::Executing).await;
        assert_eq!(h.stored(&id).auto_revive_at, None);
        wait_for("the resubmission", || h.tasks.submitted() >= 2).await;

        set_live_chain_member_names(&[]);
        h.health.clear_provider_state("claude");
    });
}

/// A campaign with a spent budget, stopped and waiting for a person.
async fn stopped_campaign(h: &H) -> String {
    let id = h.id(&h.start_gdd("# GDD"));
    h.submitted(1).await;
    h.tasks.emit("task:failed", "task_1", Some("boom"));
    h.submitted(2).await;
    h.fail_until_stopped(&id, "boom again").await;
    id
}

/// 'kampanya devam' revives a failed campaign with a fresh attempt budget
#[test]
fn kampanya_devam_revives_a_failed_campaign_with_a_fresh_attempt_budget() {
    case(async |h| {
        let id = stopped_campaign(h).await;

        let before = h.tasks.submitted();
        let consumed = h
            .manager
            .try_handle_revive("cli-local", &js("kampanya devam"), None, None)
            .await
            .unwrap();
        assert!(consumed);
        wait_for("a new attempt", || h.tasks.submitted() > before).await;
        let fresh = h.stored(&id);
        assert_eq!(fresh.state, CampaignState::Executing);
        assert_eq!(fresh.milestones[0].budgets.attempts, 1.0);
    });
}

/// asks the command gate before a chat caller's sentence revives a campaign
#[test]
fn asks_the_command_gate_before_a_chat_callers_sentence_revives_a_campaign() {
    case(async |h| {
        let id = stopped_campaign(h).await;

        type Asked = (Option<String>, TaskCommand, Vec<String>);
        let asked: Rc<RefCell<Vec<Asked>>> = Rc::default();
        let heard = asked.clone();
        let owner = h.ctx().user_id;
        let gate_owner = owner.clone();
        h.manager
            .set_command_gate(Some(Rc::new(move |caller, command, args| {
                heard
                    .borrow_mut()
                    .push((caller.user_id.clone(), command, args));
                let refused = caller.user_id.as_deref() != Some(gate_owner.as_str());
                Box::pin(async move { Ok(refused) })
            })));
        let chat_id = h.ctx().chat_id;
        let say = |user_id: &str| {
            let manager = h.manager.clone();
            let message = IncomingMessage {
                channel_type: ChannelType::Telegram,
                chat_id: chat_id.clone(),
                conversation_id: None,
                monitor_scope: None,
                user_id: user_id.to_owned(),
                text: js("kampanya devam"),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: date_now(),
            };
            async move { manager.try_handle_incoming(&message).await.unwrap() }
        };
        let before = h.tasks.submitted();

        assert!(say("guest").await);
        assert_eq!(
            *asked.borrow(),
            vec![(
                Some("guest".to_owned()),
                TaskCommand::Campaign,
                vec!["revive".to_owned()]
            )]
        );
        assert_eq!(h.stored(&id).state, CampaignState::Failed);
        assert_eq!(h.tasks.submitted(), before);

        assert!(say(&owner).await);
        wait_for("the revived attempt", || h.tasks.submitted() > before).await;
        assert_eq!(h.stored(&id).state, CampaignState::Executing);
    });
}

// ---- the envelope commit ----

/// commits the working tree when a milestone goes green
#[test]
fn commits_the_working_tree_when_a_milestone_goes_green() {
    case(async |h| {
        std::fs::remove_dir_all(h.path("Recordings")).unwrap();
        init_repo(&h.project_root, "test@test.local", "Test");

        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;

        h.write_project("SprintWork.cs", "class SprintWork {}");
        h.tasks
            .emit("task:completed", "task_1", Some("sprint A done"));
        h.submitted(2).await;

        // Recordings/ and .strada/ are Strada's own and never committed.
        let status = git(&h.project_root, &["status", "--porcelain"]);
        let left: Vec<&str> = status
            .lines()
            .filter(|l| *l != "?? Recordings/" && *l != "?? .strada/")
            .collect();
        assert_eq!(left.join("\n").trim(), "");
        assert!(git(&h.project_root, &["log", "-1", "--pretty=%s"]).contains("milestone green"));
        assert_eq!(h.stored(&id).state, CampaignState::Executing);
        let note = h.stored(&id).milestones[0]
            .evidence
            .commit_note
            .clone()
            .map_or_else(String::new, |n| n.to_string_lossy());
        assert!(matches(&COMMIT_NOTE_RE, &note), "{note}");
        assert!(note.contains("SprintWork.cs"));
    });
}

/// keeps Recordings/ and .strada out of the envelope, and untracks what an earlier envelope swept in
#[test]
fn keeps_recordings_and_strada_out_of_the_envelope_and_untracks_what_was_swept_in() {
    case(async |h| {
        init_repo(&h.project_root, "test@test.local", "Test");
        h.write_project("Recordings/old-run/frame_0.png", "x");
        commit_all(&h.project_root, "an earlier envelope swept Recordings in");

        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        h.write_project("SprintWork.cs", "class SprintWork {}");
        h.write_project("Recordings/this-run/frame_0.png", "y");
        h.tasks
            .emit("task:completed", "task_1", Some("sprint A done"));
        h.submitted(2).await;

        let root = &h.project_root;
        assert!(git(root, &["log", "-1", "--pretty=%s"]).contains("milestone green"));
        assert_eq!(git(root, &["ls-files", "--", "Recordings"]).trim(), "");
        let shown = git(root, &["show", "--stat", "--format=", "HEAD"]);
        assert!(shown.contains("SprintWork.cs"));
        assert!(!shown.contains("this-run"));
        assert!(std::path::Path::new(&h.path("Recordings/old-run/frame_0.png")).exists());
        assert_eq!(h.stored(&id).state, CampaignState::Executing);
    });
}

struct Layout {
    name: &'static str,
    ignore: &'static str,
    info_exclude: Option<&'static str>,
    strada: bool,
    recordings: bool,
    tracked_before: bool,
}

const fn layout(
    name: &'static str,
    ignore: &'static str,
    strada: bool,
    recordings: bool,
) -> Layout {
    Layout {
        name,
        ignore,
        info_exclude: None,
        strada,
        recordings,
        tracked_before: false,
    }
}

fn layouts() -> Vec<Layout> {
    vec![
        layout(
            ".strada/ ignored, no Recordings/",
            ".strada/\n",
            true,
            false,
        ),
        layout(
            ".strada/ ignored, Recordings/ not",
            ".strada/\n",
            true,
            true,
        ),
        layout("both ignored", ".strada/\nRecordings/\n", true, true),
        layout("only Recordings/ ignored", "Recordings/\n", true, true),
        layout(
            "Recordings/ ignored by a bracketed, anchored pattern",
            "/[Rr]ecordings/\n",
            true,
            true,
        ),
        layout(
            "both ignored by anchored patterns without a slash",
            "/.strada\n/Recordings\n",
            true,
            true,
        ),
        Layout {
            info_exclude: Some(".strada/\n"),
            ..layout(
                ".strada/ ignored through .git/info/exclude, not .gitignore",
                "",
                true,
                true,
            )
        },
        layout(
            "their contents ignored, not the folders",
            ".strada/*\nRecordings/**\n",
            true,
            true,
        ),
        layout("nothing ignored", "", true, true),
        layout(
            "both ignored, the sprint wrote to neither",
            ".strada/\nRecordings/\n",
            false,
            false,
        ),
        Layout {
            tracked_before: true,
            ..layout(
                "both ignored after an earlier envelope tracked them",
                ".strada/\nRecordings/\n",
                true,
                true,
            )
        },
    ]
}

async fn envelope_commit(h: &mut H, layout: &Layout) {
    let name = layout.name;
    let root = h.project_root.clone();
    let ledger = h.path(".strada/ledger.json");
    let old_frame = h.path("Recordings/old-run/frame_0.png");
    if !layout.recordings {
        std::fs::remove_dir_all(h.path("Recordings")).unwrap();
    }
    init_repo(&root, "test@test.local", "Test");
    if let Some(exclude) = layout.info_exclude {
        h.write_project(".git/info/exclude", exclude);
    }
    if layout.tracked_before {
        write(&ledger, "{\"v\":1}");
        write(&old_frame, "x");
        commit_all(&root, "an earlier envelope swept them in");
    }
    h.write_project(".gitignore", layout.ignore);
    commit_all(&root, "seed");

    h.write_project("SprintWork.cs", "class SprintWork {}");
    if layout.strada {
        write(&ledger, "{\"v\":2}");
    }
    if layout.recordings {
        h.write_project("Recordings/this-run/frame_0.png", "y");
    }

    let campaign = campaign_of(h, "c1", &["m1"]);
    campaign.with(|c| c.milestones[0].spec.title = js("Sprint one"));
    let note = h
        .manager
        .commit_milestone_work(&campaign, "m1")
        .await
        .unwrap()
        .to_string_lossy();

    assert!(matches(&ENVELOPE_NOTE_RE, &note), "{name}: {note}");
    assert!(
        git(&root, &["log", "-1", "--pretty=%s"]).contains("milestone green"),
        "{name}"
    );
    assert!(
        git(&root, &["show", "--name-only", "--format=", "HEAD"]).contains("SprintWork.cs"),
        "{name}"
    );
    assert_eq!(
        git(&root, &["ls-files", "--", ".strada", "Recordings"]).trim(),
        "",
        "{name}"
    );
    assert_eq!(
        campaign.with(|c| c.milestones[0].evidence.commits.clone()),
        Some(vec![git(&root, &["rev-parse", "HEAD"]).trim().to_owned()]),
        "{name}"
    );
    if layout.recordings {
        // Excluded or ignored, a capture frame is never even hashed.
        let blob = git(
            &root,
            &["hash-object", "--", "Recordings/this-run/frame_0.png"],
        );
        assert!(
            git_with(&root, &["cat-file", "-e", blob.trim()], &[]).is_err(),
            "{name}"
        );
    }
    if layout.tracked_before {
        assert!(std::path::Path::new(&ledger).exists(), "{name}");
        assert!(std::path::Path::new(&old_frame).exists(), "{name}");
    }
}

/// commits the sprint's work: %s
///
/// commits the sprint's work: .strada/ ignored, no Recordings/
/// commits the sprint's work: .strada/ ignored, Recordings/ not
/// commits the sprint's work: both ignored
/// commits the sprint's work: only Recordings/ ignored
/// commits the sprint's work: Recordings/ ignored by a bracketed, anchored pattern
/// commits the sprint's work: both ignored by anchored patterns without a slash
/// commits the sprint's work: .strada/ ignored through .git/info/exclude, not .gitignore
/// commits the sprint's work: their contents ignored, not the folders
/// commits the sprint's work: nothing ignored
/// commits the sprint's work: both ignored, the sprint wrote to neither
/// commits the sprint's work: both ignored after an earlier envelope tracked them
#[test]
fn commits_the_sprints_work_whatever_the_project_ignores() {
    for layout in layouts() {
        println!("layout: {}", layout.name);
        case(async move |h| envelope_commit(h, &layout).await);
    }
}

// ---- coverage and receipts ----

/// appends a coverage-remediation sprint when the audit finds GDD gaps
#[test]
fn appends_a_coverage_remediation_sprint_when_the_audit_finds_gdd_gaps() {
    case(async |h| {
        fresh_tasks(h);
        fresh_storage(h, "campaigns-coverage.db");
        h.planner
            .audit_once
            .borrow_mut()
            .push_back(Ok(vec![js("Frost night: no milestone implemented it")]));
        *h.planner.resolve.borrow_mut() = Rc::new(|reqs| {
            Ok(CoverageGaps {
                closed: reqs.to_vec(),
                open: Vec::new(),
                unasked: Vec::new(),
            })
        });
        let manager = h.new_manager(|o| {
            o.implementation_revive_delay_ms = None;
            o.vision_provider = None;
            o.attach = None;
        });
        manager.attach_events();
        h.manager = manager;

        let id = run_ladder_to_delivery(h, "# GDD text").await;

        h.settle("final report");
        h.submitted(4).await;
        assert!(h.tasks.prompt(3).contains("Frost night"));
        assert_eq!(h.stored(&id).state, CampaignState::Executing);

        h.settle("storm implemented");
        h.submitted(5).await;
        assert!(h.tasks.prompt(4).contains("VISUAL EVIDENCE MISSING"));

        h.settle("storm implemented, frames captured");
        h.state(&id, CampaignState::Done).await;
    });
}

/// issues a TICKET for every producer dispatch and discloses its receipt (Codex 2026-09-12 AC Job 2)
#[test]
fn issues_a_ticket_for_every_producer_dispatch_and_discloses_its_receipt() {
    case(async |h| {
        let id = run_ladder_to_delivery(h, "# GDD").await;
        h.settle("green, shipping");
        h.state(&id, CampaignState::Done).await;
        delivery_sent(h).await;

        let report = h.ctl.all_messages();
        assert!(report.contains("**Producer receipts**"));
        assert!(report.contains("Receipt checks are informational in this version"));
        assert!(line_has(
            &report,
            "player-build receipt",
            "REFUSED (EVIDENCE_MISSING)"
        ));
        assert!(line_has(
            &report,
            "playthrough receipt",
            "REFUSED (EVIDENCE_MISSING)"
        ));

        let rows = ledger_rows(h, &id, &last_milestone_id(h, &id));
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| r.state != "pending"));
        assert!(rows.iter().any(|r| r.kind == "player-build"));
    });
}

/// JUDGES a receipt a producer actually stamped (Codex 2026-09-12 AC Job 2)
#[test]
fn judges_a_receipt_a_producer_actually_stamped() {
    case(async |h| {
        fresh_tasks(h);
        let name = format!("campaigns-receipt-{}.db", h.ctl.messages.borrow().len());
        fresh_storage(h, &name);
        h.planner = planner_without_resolve();
        let ctl = h.ctl.clone();
        let manager = h.new_manager(|o| {
            o.implementation_revive_delay_ms = None;
            o.vision_provider = None;
            o.attach = None;
            o.build_player = Some(Rc::new(move |root, target, run_id| {
                ctl.build_targets_asked.borrow_mut().push(target.clone());
                let revision = git_with(&root, &["rev-parse", "HEAD"], &[])
                    .map_or_else(|_| String::new(), |out| out.trim().to_owned());
                let receipt = receipt(
                    vec![
                        ("schemaVersion", 1.0.into()),
                        ("runId", run_id.unwrap().as_str().into()),
                        ("kind", "player-build".into()),
                        ("medium", "builder".into()),
                        ("revision", revision.as_str().into()),
                        ("execution", execution(true, Some(0.0), false)),
                    ],
                    target.as_deref(),
                );
                let verdict = PlayerBuildEvidence {
                    receipt: Some(js(&receipt)),
                    ..ctl.build_verdict.borrow().clone()
                };
                Box::pin(async move { Ok(verdict) })
            }));
        });
        manager.attach_events();
        h.manager = manager;

        let id = run_ladder_to_delivery(h, "# GDD").await;
        h.settle("green, shipping");
        h.state(&id, CampaignState::Done).await;

        let last = last_milestone_id(h, &id);
        let builds: Vec<LedgerRow> = ledger_rows(h, &id, &last)
            .into_iter()
            .filter(|r| r.kind == "player-build")
            .collect();
        assert!(!builds.is_empty());
        assert!(builds.iter().all(|r| record_sha_length(r) == 64));
        assert!(
            builds
                .iter()
                .all(|r| r.refusal.as_deref() != Some("EVIDENCE_MISSING"))
        );
        assert!(decisions(&builds).contains(&"admitted".to_owned()));
        // The report goes out after `done` is persisted.
        wait_for("the admitted build in the report", || {
            line_has(
                &h.ctl.all_messages(),
                "player-build receipt",
                "admitted (run ",
            )
        })
        .await;
    });
}

/// One sprint's committed work, strictly after the second the sprint began in.
async fn did_work(h: &H, n: u32) {
    sleep(1100.0).await;
    // Code, not a note: the prose-only gate reads the files committed since the sprint began.
    h.write_project(
        &format!("Assets/Scripts/Sprint{n}.cs"),
        &format!("public static class Sprint{n} {{ }}\n"),
    );
    commit_all(&h.project_root, &format!("sprint {n}"));
}

/// ADMITS a complete play-through receipt through the production path (Codex 2026-09-13 AH#6)
#[test]
fn admits_a_complete_play_through_receipt_through_the_production_path() {
    case(async |h| {
        fresh_tasks(h);
        let name = format!("campaigns-admit-{}.db", h.ctl.messages.borrow().len());
        fresh_storage(h, &name);
        let artifact = put_artifact(h);
        let root = h.project_root.clone();
        init_repo(&root, "t@t", "t");
        git(&root, &["add", "-A"]);
        // Dated an hour before the campaign, so no sprint's `git log --since` window reaches it.
        let past = sb_js::date::to_iso_string(date_now() - HOUR_MS).unwrap();
        git_with(
            &root,
            &["commit", "-qm", "baseline"],
            &[("GIT_AUTHOR_DATE", &past), ("GIT_COMMITTER_DATE", &past)],
        )
        .unwrap();
        *h.ctl.build_verdict.borrow_mut() = PlayerBuildEvidence {
            size_bytes: Some(25.0),
            scenes: Some(2.0),
            duration_ms: Some(120_000.0),
            ..build_of(&artifact)
        };
        let sessions_asked: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
        h.planner = planner_without_resolve();

        let ctl = h.ctl.clone();
        let player = h.ctl.clone();
        let asked = sessions_asked.clone();
        let built = artifact.clone();
        let manager = h.new_manager(|o| {
            o.implementation_revive_delay_ms = None;
            o.vision_provider = None;
            o.attach = None;
            o.build_player = Some(Rc::new(move |root, target, run_id| {
                ctl.build_targets_asked.borrow_mut().push(target.clone());
                let head = git(&root, &["rev-parse", "HEAD"]);
                let receipt = receipt(
                    vec![
                        ("schemaVersion", 1.0.into()),
                        ("runId", run_id.unwrap().as_str().into()),
                        ("kind", "player-build".into()),
                        ("medium", "builder".into()),
                        ("revision", head.trim().into()),
                        ("artifactSha256", digest_of(&built).as_str().into()),
                        ("execution", execution(true, Some(0.0), false)),
                    ],
                    target.as_deref(),
                );
                let verdict = PlayerBuildEvidence {
                    receipt: Some(js(&receipt)),
                    ..ctl.build_verdict.borrow().clone()
                };
                Box::pin(async move { Ok(verdict) })
            }));
            // What Strada.MCP's unity_run_player stamps for the run it was given.
            o.run_player = Some(Rc::new(move |root, played, spec, dispatch| {
                let played = played.to_string_lossy();
                player.player_runs.borrow_mut().push(played.clone());
                asked
                    .borrow_mut()
                    .push(spec.and_then(|s| s.sessions).map(|s| format!("{s:?}")));
                let dispatch = dispatch.unwrap();
                player.write_player_verdict(
                    true,
                    &object([("runId", dispatch.run_id.as_str().into())]),
                    &root,
                );
                let verdict_bytes = std::fs::read(format!("{root}/{VERDICT_REL}")).unwrap();
                let head = git(&root, &["rev-parse", "HEAD"]);
                let mut fields = play_fields(&dispatch.run_id, head.trim(), &played);
                fields.extend([
                    ("execution", execution(true, Some(0.0), false)),
                    ("sessionCount", 1.0.into()),
                    ("sessions", session("active-session", true)),
                    (
                        "payload",
                        object([
                            ("verdictPath", VERDICT_REL.into()),
                            ("verdictSha256", sha256_hex(&verdict_bytes).as_str().into()),
                        ]),
                    ),
                ]);
                let said = answer(receipt(fields, dispatch.target.as_deref()));
                Box::pin(async move { Ok(said) })
            }));
        });
        manager.attach_events();
        h.manager = manager;

        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;
        did_work(h, 1).await;
        h.settle("sprint A done");
        h.submitted(2).await;
        // Each settle advanced the ladder; a bounced sprint fails here, by name.
        assert!(h.tasks.prompt(1).contains("build the orchards"));
        did_work(h, 2).await;
        h.settle("sprint B done");
        h.submitted(3).await;
        assert!(h.tasks.prompt(2).contains("DELIVERY REPORT"));
        did_work(h, 3).await;
        h.settle("green, shipping");
        h.state(&id, CampaignState::Done).await;
        assert_eq!(h.tasks.submitted(), 3);

        let last = last_milestone_id(h, &id);
        let plays: Vec<LedgerRow> = ledger_rows(h, &id, &last)
            .into_iter()
            .filter(|r| r.kind == "playthrough")
            .collect();
        assert!(!plays.is_empty());
        assert!(decisions(&plays).contains(&"admitted".to_owned()));
        assert!(plays.iter().any(|r| record_sha_length(r) == 64));
        assert!(!sessions_asked.borrow().is_empty());
        wait_for("the admitted play-through in the report", || {
            line_has(
                &h.ctl.all_messages(),
                "playthrough receipt",
                "admitted (run ",
            )
        })
        .await;
    });
}

/// The manager of the cases that call a measurement directly, with this player.
fn player_manager(h: &mut H, run_player: super::manager::RunPlayer) -> Rc<super::CampaignManager> {
    h.planner = planner_without_resolve();
    h.new_manager(|o| {
        bare(o);
        o.run_player = Some(run_player);
        o.messenger = Rc::new(|_, _| Box::pin(async { Ok(()) }));
    })
}

/// the play-through ticket names the sessions the run was asked for (Codex 2026-09-12 AC J1)
#[test]
fn the_play_through_ticket_names_the_sessions_the_run_was_asked_for() {
    case(async |h| {
        let artifact = put_artifact(h);
        let root = h.project_root.clone();
        init_repo(&root, "t@t", "t");
        commit_all(&root, "baseline");
        let revision = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();

        let with_sessions = Rc::new(Cell::new(true));
        let campaign = campaign_of(h, "c_ticket", &["m_play", "m_play_empty"]);
        let ctl = h.ctl.clone();
        let answering = with_sessions.clone();
        let player = player_manager(
            h,
            Rc::new(move |root, played, _, dispatch| {
                ctl.write_player_verdict(true, &Value::Null, &root);
                let dispatch = dispatch.unwrap();
                let mut fields =
                    play_fields(&dispatch.run_id, &revision, &played.to_string_lossy());
                fields.extend([
                    ("execution", execution(true, Some(0.0), false)),
                    ("sessionCount", 1.0.into()),
                ]);
                if answering.get() {
                    fields.push(("sessions", session("active-session", true)));
                }
                let said = answer(receipt(fields, dispatch.target.as_deref()));
                Box::pin(async move { Ok(said) })
            }),
        );
        let build = build_of(&artifact);

        player
            .measure_player_run(Some(&campaign), "m_play", &build)
            .await
            .unwrap();
        with_sessions.set(false);
        player
            .measure_player_run(Some(&campaign), "m_play_empty", &build)
            .await
            .unwrap();

        let played = ledger_rows(h, "c_ticket", "m_play");
        assert_eq!(decisions(&played), ["admitted"]);
        let empty = ledger_rows(h, "c_ticket", "m_play_empty");
        let refusals: Vec<Option<&str>> = empty.iter().map(|r| r.refusal.as_deref()).collect();
        assert_eq!(refusals, [Some("SESSION_MISSING")]);
        assert!(
            empty[0]
                .detail
                .as_deref()
                .unwrap_or("")
                .contains("session 1 was asked for")
        );
    });
}

/// a play-through that FAILED still settles on the receipt that explains it (Codex 2026-09-13 AI#11)
#[test]
fn a_play_through_that_failed_still_settles_on_the_receipt_that_explains_it() {
    case(async |h| {
        let artifact = put_artifact(h);
        let root = h.project_root.clone();
        init_repo(&root, "t@t", "t");
        commit_all(&root, "baseline");
        let revision = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();

        let campaign = campaign_of(h, "c_failed_play", &["m_killed"]);
        let player = player_manager(
            h,
            Rc::new(move |_, played, _, dispatch| {
                let dispatch = dispatch.unwrap();
                let mut fields =
                    play_fields(&dispatch.run_id, &revision, &played.to_string_lossy());
                fields.push(("execution", execution(false, Some(-1.0), true)));
                let failure = PlayerFailure {
                    error: sb_contracts::AppError::new(
                        "Player: Game.app; exit -1 — the player was killed at its deadline",
                    ),
                    receipt: Some(js(&receipt(fields, dispatch.target.as_deref()))),
                };
                Box::pin(async move { Err(failure) })
            }),
        );

        let measured = player
            .measure_player_run(Some(&campaign), "m_killed", &build_of(&artifact))
            .await
            .unwrap();
        assert!(!measured.verdict.found);

        let rows = ledger_rows(h, "c_failed_play", "m_killed");
        let refusals: Vec<Option<&str>> = rows.iter().map(|r| r.refusal.as_deref()).collect();
        assert_eq!(refusals, [Some("PROCESS_INCOMPLETE")]);
        assert_eq!(record_sha_length(&rows[0]), 64);
    });
}

/// a project with NO repository is not a dirty one (Codex 2026-09-13 AI#6)
#[test]
fn a_project_with_no_repository_is_not_a_dirty_one() {
    case(async |h| {
        let artifact = put_artifact(h);
        assert!(!std::path::Path::new(&h.path(".git")).exists());

        let campaign = campaign_of(h, "c_no_git", &["m_nogit"]);
        let ctl = h.ctl.clone();
        let player = player_manager(
            h,
            Rc::new(move |root, played, _, dispatch| {
                ctl.write_player_verdict(true, &Value::Null, &root);
                let dispatch = dispatch.unwrap();
                // What a producer states for a tree it confirmed has no repository.
                let mut fields = play_fields(&dispatch.run_id, "", &played.to_string_lossy());
                fields.extend([
                    ("execution", execution(true, Some(0.0), false)),
                    ("sessionCount", 1.0.into()),
                    ("sessions", session("start-acceptance", false)),
                ]);
                let said = answer(receipt(fields, dispatch.target.as_deref()));
                Box::pin(async move { Ok(said) })
            }),
        );

        player
            .measure_player_run(Some(&campaign), "m_nogit", &build_of(&artifact))
            .await
            .unwrap();

        assert_eq!(
            decisions(&ledger_rows(h, "c_no_git", "m_nogit")),
            ["admitted"]
        );
    });
}

/// the compile dispatch runs under a ticket, and EITHER producer may answer it (Codex 2026-09-13 AI)
#[test]
fn the_compile_dispatch_runs_under_a_ticket_and_either_producer_may_answer_it() {
    case(async |h| {
        let campaign = campaign_of(h, "c_compile", &["m_editor", "m_compiler", "m_player"]);
        h.planner = planner_without_resolve();

        let measure = async |medium: &'static str, exit_code: Option<f64>, milestone: &str| {
            let manager = h.new_manager(|o| {
                let suite = o.run_playmode_suite.clone();
                bare(o);
                o.run_playmode_suite = suite;
                o.messenger = Rc::new(|_, _| Box::pin(async { Ok(()) }));
                o.verify_compile = Some(Rc::new(move |_, run_id| {
                    let receipt = run_id.map(|run_id| {
                        js(&receipt(
                            vec![
                                ("schemaVersion", 1.0.into()),
                                ("runId", run_id.as_str().into()),
                                ("kind", "compile".into()),
                                ("medium", medium.into()),
                                ("revision", "".into()),
                                ("execution", execution(true, exit_code, false)),
                            ],
                            None,
                        ))
                    });
                    Box::pin(async move {
                        Ok(super::scope_service::CompileVerdict {
                            ok: true,
                            receipt,
                            ran: true,
                            errors: Some(0.0),
                            detail: Some(js("compiles")),
                            refused: None,
                        })
                    })
                }));
            });
            manager
                .measure_compile(Some(&campaign), Some(milestone))
                .await;
        };

        // The live editor owns no process, so it states no exit code.
        measure("editor", None, "m_editor").await;
        measure("compiler", Some(0.0), "m_compiler").await;
        measure("player", Some(0.0), "m_player").await;

        let rows = |milestone: &str| ledger_rows(h, "c_compile", milestone);
        assert_eq!(decisions(&rows("m_editor")), ["admitted"]);
        assert_eq!(decisions(&rows("m_compiler")), ["admitted"]);
        let wrong = rows("m_player");
        let refusals: Vec<Option<&str>> = wrong.iter().map(|r| r.refusal.as_deref()).collect();
        assert_eq!(refusals, [Some("MEDIUM_MISMATCH")]);
        assert!(
            wrong[0]
                .detail
                .as_deref()
                .unwrap_or("")
                .contains("asked for compiler or editor, got player")
        );
        assert_eq!(wrong[0].medium, "compiler,editor");
    });
}

/// a verdict that is not the file the producer wrote is NOT MEASURED (Codex 2026-09-13 AJ#12)
#[test]
fn a_verdict_that_is_not_the_file_the_producer_wrote_is_not_measured() {
    case(async |h| {
        let artifact = put_artifact(h);
        let root = h.project_root.clone();
        init_repo(&root, "t@t", "t");
        commit_all(&root, "baseline");
        let revision = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();

        let campaign = campaign_of(h, "c_verdict_bind", &["m_bound", "m_swapped"]);
        let tamper = Rc::new(Cell::new(false));
        let ctl = h.ctl.clone();
        let tampering = tamper.clone();
        let player = player_manager(
            h,
            Rc::new(move |root, played, _, dispatch| {
                ctl.write_player_verdict(true, &Value::Null, &root);
                let path = format!("{root}/{VERDICT_REL}");
                let bytes = std::fs::read_to_string(&path).unwrap();
                let dispatch = dispatch.unwrap();
                let mut fields =
                    play_fields(&dispatch.run_id, &revision, &played.to_string_lossy());
                fields.extend([
                    ("execution", execution(true, Some(0.0), false)),
                    ("sessionCount", 1.0.into()),
                    ("sessions", session("start-acceptance", false)),
                    (
                        "payload",
                        object([
                            ("verdictPath", VERDICT_REL.into()),
                            (
                                "verdictSha256",
                                sha256_hex(bytes.as_bytes()).as_str().into(),
                            ),
                        ]),
                    ),
                ]);
                let said = answer(receipt(fields, dispatch.target.as_deref()));
                // Something replaces the verdict between the run and the read.
                if tampering.get() {
                    write(&path, &bytes.replacen("\"ok\":true", "\"ok\":false", 1));
                }
                Box::pin(async move { Ok(said) })
            }),
        );
        let build = build_of(&artifact);

        let honest = player
            .measure_player_run(Some(&campaign), "m_bound", &build)
            .await
            .unwrap();
        assert!(honest.verdict.found);

        tamper.set(true);
        let swapped = player
            .measure_player_run(Some(&campaign), "m_swapped", &build)
            .await
            .unwrap();
        assert!(!swapped.verdict.found);
        assert!(
            swapped
                .missing_runner
                .unwrap()
                .to_string_lossy()
                .contains("is not the file the producer wrote")
        );
    });
}

// ---- dispose and the running git probes ----

/// The original watches the process table through `ChildProcess.prototype.spawn`. Here a `git`
/// first on `PATH` writes down each call that names the project, and its end. No thread of this
/// process may change `PATH`, so the case runs itself again.
#[cfg(unix)]
mod probes {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    const DIR: &str = "STRADA_CAMT1_PROBE_GIT";

    /// Calls that started and have not ended, and how many started.
    fn calls(dir: &str) -> (Vec<String>, usize) {
        let log = std::fs::read_to_string(format!("{dir}/log")).unwrap_or_default();
        let mut running: Vec<(String, String)> = Vec::new();
        let mut started = 0;
        for line in log.lines() {
            let mut parts = line.splitn(3, ' ');
            let (what, pid) = (parts.next().unwrap(), parts.next().unwrap_or(""));
            if what == "start" {
                started += 1;
                running.push((pid.to_owned(), line.to_owned()));
            } else {
                running.retain(|(at, _)| at != pid);
            }
        }
        (running.into_iter().map(|(_, l)| l).collect(), started)
    }

    /// dispose() resolves once the git probes a settle left running in the project have exited, and none starts after it
    #[test]
    fn dispose_resolves_once_the_git_probes_have_exited_and_none_starts_after_it() {
        let Ok(dir) = std::env::var(DIR) else {
            return run_again(
                "dispose_resolves_once_the_git_probes_have_exited_and_none_starts_after_it",
            );
        };
        case(async move |h| {
            init_repo(&h.project_root, "t@t", "t");
            commit_all(&h.project_root, "baseline");
            let gdd = std::fs::read_to_string(h.path("docs/Game_GDD.md")).unwrap();
            let id = h.id(&h.start_gdd(&gdd));
            h.submitted(1).await;
            h.write_project("Grove.cs", "class Grove {}\n");

            // From here on the calls in the project are written down.
            let real = std::fs::canonicalize(&h.project_root).unwrap();
            write(&format!("{dir}/real"), real.to_str().unwrap());
            write(&format!("{dir}/root"), &h.project_root);
            h.settle("sprint A done");
            let deadline = date_now() + 60_000.0;
            while calls(&dir).0.is_empty() {
                assert!(date_now() < deadline, "no probe ever seen running");
                sleep(5.0).await;
            }
            assert!(!calls(&dir).0.is_empty());
            h.manager.dispose().unwrap().await;
            assert_eq!(calls(&dir).0, Vec::<String>::new());
            let before = calls(&dir).1;
            // The chain runs on to its end; nothing it does may start a process in the project.
            let chain = h.manager.settle_chains.borrow().get(&id).cloned();
            if let Some(chain) = chain {
                chain.await;
            }
            assert_eq!(calls(&dir).1, before);
        });
    }

    fn run_again(name: &str) {
        let dir = sb_replay::TempDir::new().unwrap();
        let found = Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(found.stdout).unwrap();
        let script = format!(
            r#"#!/bin/sh
dir=$(dirname "$0")
if [ -f "$dir/root" ]; then
  case "$(pwd -P) $(printf '%s ' "$@" | tr '\n' ' ')" in
    *"$(cat "$dir/root")"*|*"$(cat "$dir/real")"*)
      echo "start $$ $(printf '%s ' "$@" | tr '\n' ' ')" >> "$dir/log"
      sleep 0.2
      "{git}" "$@"
      code=$?
      echo "end $$" >> "$dir/log"
      exit $code ;;
  esac
fi
exec "{git}" "$@"
"#,
            git = real.trim()
        );
        let fake = format!("{}/git", dir.path());
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", dir.path(), std::env::var("PATH").unwrap());
        let name = format!("campaign::campaign_manager::tests_camt1_d::probes::{name}");
        let ran = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env("PATH", path)
            .env(DIR, dir.path())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        let complained = String::from_utf8_lossy(&ran.stderr);
        assert!(
            ran.status.success() && said.contains("1 passed"),
            "{said}\n{complained}"
        );
    }
}

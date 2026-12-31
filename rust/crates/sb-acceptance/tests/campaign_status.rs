//! `campaign/campaign-status.test.ts`.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
#[path = "w6e/inputs.rs"]
mod inputs;

use sb_acceptance::campaign::campaign_status::*;
use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::CampaignState;
use sb_contracts::daemon::real_tree_guardian::{
    PlayVerdict, RealTreeGuardianSnapshot, TreeVerdict,
};
use sb_contracts::tasks::types::{ProgressEntry, Task, TaskStatus};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_verify::agents::autonomy::built_as_specified::{
    ArtInventory, BuiltAsSpecifiedReport, SceneStructure,
};

const NOW: f64 = 1_800_000_000_000.0;
const HOUR: f64 = 3_600_000.0;
const MINUTE: f64 = 60_000.0;

fn value(text: &str) -> Value {
    json::parse(text).unwrap()
}

/// The object `text` with the members of `over` written over it, as a spread does.
fn with(text: &str, over: &str) -> Value {
    let base = value(text);
    let mut out = base.as_object().unwrap().clone();
    for (key, member) in value(over).as_object().unwrap().iter() {
        out.insert(key.clone(), member.clone());
    }
    Value::Object(out)
}

const M1: &str = r#"{"id":"m1","title":"Foundations","prompt":"p","status":"green","attempts":1,"resultExcerpt":"done"}"#;
const M2: &str = r#"{"id":"m2","title":"Core loop","prompt":"p","status":"running","attempts":1,"taskId":"task_9","startedAtMs":1799992800000,"timeBoxEscalations":1,"compileVerdict":{"ok":false,"ran":true,"errors":3},"placeholderArtAtStart":{"sprites":519,"placeholders":394}}"#;
const M3: &str = r#"{"id":"m3","title":"Polish","prompt":"p","status":"pending","attempts":0}"#;

fn campaign_with(milestones: [Value; 3], over: &str) -> StoredCampaign {
    let base = format!(
        r#"{{"id":"camp_1","chatId":"chat-a","channelType":"telegram","userId":"u","projectRoot":"/proj","state":"executing","gddPath":"docs/GDD.md","draftAttempts":0,"currentMilestone":1,"createdAt":{},"updatedAt":{}}}"#,
        NOW - 5.0 * HOUR,
        NOW - 10.0 * MINUTE
    );
    let Value::Object(ref whole) = with(&base, over) else {
        unreachable!()
    };
    let mut whole = whole.clone();
    whole.insert("milestones", Value::Array(milestones.to_vec()));
    inputs::campaign(&Value::Object(whole))
}

fn campaign(over: &str) -> StoredCampaign {
    campaign_with([value(M1), value(M2), value(M3)], over)
}

fn task(id: &str, status: TaskStatus, progress: &str, created_at: f64) -> Task {
    Task {
        estimated_cost_usd: None,
        id: id.to_owned(),
        chat_id: "chat-a".to_owned(),
        channel_type: "telegram".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: format!("Task {id}").into(),
        status,
        prompt: JsString::from(""),
        result: None,
        verification: None,
        error: None,
        progress: vec![ProgressEntry {
            timestamp: NOW - 3.0 * MINUTE,
            message: progress.into(),
        }],
        created_at,
        updated_at: NOW - MINUTE,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: None,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

fn editing() -> Task {
    task(
        "task_9",
        TaskStatus::Executing,
        "editing PlayerController.cs",
        NOW - HOUR,
    )
}

fn snapshot(
    campaign: &StoredCampaign,
    time_box: f64,
    get_task: &dyn Fn(&str) -> Option<Task>,
    list_tasks: &dyn Fn(&str) -> Vec<Task>,
) -> CampaignStatusSnapshot {
    build_campaign_status(
        campaign,
        &BuildCampaignStatusOptions {
            max_milestone_attempts: 2.0,
            milestone_time_box_ms: time_box,
            get_task,
            list_tasks,
            scope_gate: None,
        },
    )
}

fn bare(campaign: &StoredCampaign, time_box: f64) -> CampaignStatusSnapshot {
    snapshot(campaign, time_box, &|_| None, &|_| Vec::new())
}

fn text(snapshot: &CampaignStatusSnapshot) -> String {
    format_campaign_status(snapshot, Some(NOW)).to_string_lossy()
}

fn assert_has(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn copies_milestone_measurements_and_resolves_the_current_and_active_tasks() {
    let listed = || {
        vec![
            editing(),
            task(
                "task_12",
                TaskStatus::Executing,
                "placeholder mission node 3",
                NOW - HOUR,
            ),
            task("task_3", TaskStatus::Completed, "old", NOW - HOUR),
        ]
    };
    let s = snapshot(
        &campaign("{}"),
        6.0 * HOUR,
        &|id| (id == "task_9").then(editing),
        &|_| listed(),
    );
    let document = s.to_value();
    let m2 = &document.get("milestones").unwrap().as_array().unwrap()[1];
    for (key, expected) in value(
        r#"{"id":"m2","attempts":1,"maxAttempts":2,"timeBoxEscalations":1,"compileVerdict":{"ok":false,"ran":true,"errors":3},"placeholderArtAtStart":{"sprites":519,"placeholders":394}}"#,
    )
    .as_object()
    .unwrap()
    .iter()
    {
        assert_eq!(m2.get(&key.to_string_lossy()), Some(expected));
    }
    let current = document.get("currentTask").unwrap();
    assert_eq!(current.get("id"), Some(&Value::String("task_9".into())));
    assert_eq!(
        current.get("lastProgress"),
        Some(&Value::String("editing PlayerController.cs".into()))
    );
    let active: Vec<String> = document
        .get("activeTasks")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.get("id").unwrap().as_str().unwrap().to_string_lossy())
        .collect();
    assert_eq!(active, ["task_9", "task_12"]);
    assert!(!s.revivable);
}

#[test]
fn carries_a_requirements_closure() {
    let closed = value(&format!(
        r#"{{"id":"mcov1","title":"Coverage completion 1.1 — Greenhouse vents","prompt":"p","status":"failed","attempts":2,"coverageGap":"Greenhouse vents: absent","coverageClosed":true,"coverageClosedRevision":"{}"}}"#,
        "a".repeat(40)
    ));
    let s = bare(
        &campaign_with([closed, value(M2), value(M3)], "{}"),
        6.0 * HOUR,
    );
    let first = &s.milestones[0];
    assert_eq!(first.id, "mcov1");
    assert_eq!(first.status.as_str(), "failed");
    assert_eq!(first.coverage_closed, Some(true));
    assert_eq!(s.milestones[2].coverage_closed, None);
}

#[test]
fn marks_failed_cancelled_and_structurally_refused_campaigns_as_revivable() {
    let c = campaign("{}").campaign;
    assert!(is_revivable(CampaignState::Failed, &c.milestones));
    assert!(is_revivable(CampaignState::Cancelled, &c.milestones));
    assert!(!is_revivable(CampaignState::Done, &c.milestones));
    let refused = campaign_with(
        [
            value(M1),
            value(M2),
            with(M3, r#"{"structureRefused":true}"#),
        ],
        r#"{"state":"done"}"#,
    );
    assert!(is_revivable(
        CampaignState::Done,
        &refused.campaign.milestones
    ));
}

#[test]
fn renders_the_measured_numbers() {
    let s = snapshot(&campaign("{}"), 6.0 * HOUR, &|_| Some(editing()), &|_| {
        vec![editing()]
    });
    let t = text(&s);
    assert_has(
        &t,
        &[
            "camp_1",
            "executing",
            "1/3 green",
            "m2 Core loop — running, attempt 1/2 ◀",
            "m3 Polish — pending, attempt 0/2",
            "2h 0m elapsed, 4h 0m left, 1 scope narrowing(s)",
            "compile RED (3 errors)",
            "placeholder sprites at start: 394/519",
            "`task_9` — executing, running 1h 0m",
            "Last progress (3m ago): editing PlayerController.cs",
        ],
    );
    assert!(!t.contains("Revivable"));
}

#[test]
fn renders_the_delivery_evidence() {
    let evidence = r#"{"status":"failed","playthroughVerdict":{"found":true,"ok":false,"reasons":["session 1 never ended after 60 actions (phases seen: Playing)"],"scene":"Main","session":1,"actions":60,"autoStarted":false},"buildVerdict":{"ran":true,"ok":true,"target":"StandaloneOSX","artifactPath":"/p/Builds/StandaloneOSX/Game.app","sizeBytes":88000000,"durationMs":118000},"gddClaims":["GDD boot time ≤ 3 s: MET — scene load → services in 2.4 s (editor play mode, batch)","GDD level count = 12: NOT MET — the game's session catalog reports 3","GDD frame rate ≥ 60 fps: NOT MEASURED — 25.0 fps loop rate … (GDD: \"60 fps\")"],"deliveryProofsMissing":["play-through FAILED in Main: session 1 never ended after 60 actions (phases seen: Playing)","THE GDD'S OWN NUMBERS ARE NOT MET: level count = 12 measured 3"]}"#;
    let c = campaign_with(
        [value(M1), value(M2), with(M3, evidence)],
        r#"{"state":"failed","lastError":"delivery proofs still missing after the bounce budget: …"}"#,
    );
    let t = text(&bare(&c, 6.0 * HOUR));
    assert_has(
        &t,
        &[
            "🎮 play-through FAILED in Main: session 1 never ended after 60 actions",
            "📦 player built: /p/Builds/StandaloneOSX/Game.app (StandaloneOSX, 83.9 MB, 118 s)",
            "📐 GDD numbers: 1 met, 1 NOT met, 1 not measured — GDD level count = 12: NOT MET — the game's session catalog reports 3",
            "⛔ proofs still missing: play-through FAILED in Main",
        ],
    );
    let said = |v: &str| describe_build(&inputs::verdict(&value(v))).to_string_lossy();
    assert_eq!(
        said(r#"{"ran":false,"detail":"no player builder is configured"}"#),
        "player build NOT measured — no player builder is configured"
    );
    assert_eq!(
        said(r#"{"ran":true,"ok":false,"reasons":["build failed with exit code 21"]}"#),
        "player build FAILED — build failed with exit code 21"
    );
}

#[test]
fn says_when_the_compile_verdict_was_not_measured_and_when_revival_is_possible() {
    let c = campaign_with(
        [
            value(M1),
            with(
                M2,
                r#"{"compileVerdict":{"ok":true,"ran":false},"status":"failed"}"#,
            ),
            value(M3),
        ],
        &format!(
            r#"{{"state":"failed","lastError":"All providers failed or unavailable","autoReviveAt":{}}}"#,
            NOW + 30.0 * MINUTE
        ),
    );
    assert_has(
        &text(&bare(&c, 6.0 * HOUR)),
        &[
            "compile NOT MEASURED",
            "Last error: All providers failed or unavailable",
            "Self-revival armed in 30m",
            "/campaign revive",
        ],
    );
}

#[test]
fn a_settled_current_task_lasted_it_is_not_running() {
    let settled = |_: &str| {
        Some(Task {
            updated_at: NOW - 8.0 * HOUR,
            ..task(
                "task_9",
                TaskStatus::Cancelled,
                "planning done",
                NOW - 9.0 * HOUR,
            )
        })
    };
    let s = snapshot(&campaign(r#"{"state":"done"}"#), HOUR, &settled, &|_| {
        Vec::new()
    });
    let t = text(&s);
    assert_has(&t, &["`task_9` — cancelled, lasted 1h 0m"]);
    assert!(!t.contains("cancelled, running"));
}

#[test]
fn reports_whether_the_delivery_report_reached_the_channel() {
    let sent = campaign(r#"{"state":"done","deliveryReported":true}"#);
    assert_has(&text(&bare(&sent, HOUR)), &["Delivery report was sent"]);
    let pending = campaign(r#"{"state":"done"}"#);
    assert_has(
        &text(&bare(&pending, HOUR)),
        &["Delivery report is pending"],
    );
}

fn tree() -> RealTreeGuardianSnapshot {
    RealTreeGuardianSnapshot {
        project_root: "/proj".to_owned(),
        last_verdict: TreeVerdict::Unknown,
        last_checked_at: 0.0,
        last_error_count: None,
        last_detail: JsString::from(""),
        fix_task_id: None,
        fix_task_started_at: 0.0,
        fix_attempts: 0.0,
        max_fix_attempts: 3.0,
        best_error_count: None,
        attempts_without_progress: 0.0,
        escalated: false,
        blind_streak: 0.0,
        next_verify_at: 0.0,
        last_play_verdict: PlayVerdict::Unknown,
        last_play_detail: JsString::from(""),
        last_played_at: 0.0,
        play_fix_attempts: 0.0,
    }
}

fn guardian(g: &RealTreeGuardianSnapshot) -> String {
    format_guardian_status(g, Some(NOW)).to_string_lossy()
}

#[test]
fn never_calls_an_unverified_tree_green() {
    assert_has(&guardian(&tree()), &["tree unknown", "last verified never"]);
}

#[test]
fn shows_the_red_verdict_with_its_count_fix_task_and_escalation() {
    let red = RealTreeGuardianSnapshot {
        last_verdict: TreeVerdict::Red,
        last_checked_at: NOW - 4.0 * MINUTE,
        last_error_count: Some(3.0),
        best_error_count: Some(3.0),
        last_detail: "error CS0246: The type or namespace name 'Foo' could not be found".into(),
        fix_task_id: Some("task_fix".to_owned()),
        fix_task_started_at: NOW - 9.0 * MINUTE,
        fix_attempts: 2.0,
        next_verify_at: NOW + MINUTE,
        ..tree()
    };
    assert_has(
        &guardian(&red),
        &[
            "tree red, last verified 4m ago",
            "Errors: 3 (best this episode 3)",
            "Fix task `task_fix` running 9m (attempt 2/3)",
            "Next verification in 1m",
            "CS0246",
        ],
    );
    let escalated = RealTreeGuardianSnapshot {
        last_verdict: TreeVerdict::Red,
        escalated: true,
        ..tree()
    };
    assert_has(&guardian(&escalated), &["Escalated"]);
}

#[test]
fn states_a_blind_verifier_as_not_watching() {
    let blind = RealTreeGuardianSnapshot {
        last_verdict: TreeVerdict::Blind,
        blind_streak: 4.0,
        last_detail: "bridge down".into(),
        ..tree()
    };
    assert_has(
        &guardian(&blind),
        &[
            "tree blind",
            "could not run for 4 consecutive check(s): bridge down",
        ],
    );
}

fn report(measured: bool) -> BuiltAsSpecifiedReport {
    let scene = |name: &str| SceneStructure {
        scene: name.to_owned(),
        ..SceneStructure::default()
    };
    BuiltAsSpecifiedReport {
        measured,
        shipped_scenes: vec![
            scene("Assets/Scenes/Main.unity"),
            scene("Assets/Scenes/Menu.unity"),
        ],
        shipped_renderers: 27,
        shipped_world_renderers: 20,
        shipped_project_refs: 40,
        shipped_built_in_refs: 2,
        shipped_mesh_renderers: 5,
        shipped_sprite_renderers: 22,
        art_inventory: ArtInventory {
            prefabs: 31,
            sprites: 519,
            placeholder_sprites: 394,
            audio: 29,
            duplicate_audio: 4,
            short_audio: 19,
            ..ArtInventory::default()
        },
        unbound_prefabs: vec!["a".to_owned(), "b".to_owned()],
        unbound_sprites: vec!["s".to_owned(); 7],
        bound_placeholder_sprites: 12,
        primitive_scripts: vec!["Assets/Scripts/Gen.cs".to_owned()],
        primitive_call_sites: 3,
        refusal: Some("the shipped scene renders 0 project sprites".to_owned()),
        ..BuiltAsSpecifiedReport::default()
    }
}

fn measurement(measured: bool) -> String {
    format_measurement(&report(measured), "/proj", Some(NOW))
        .unwrap()
        .to_string_lossy()
}

#[test]
fn prints_every_gate_count_verbatim() {
    assert_has(
        &measurement(true),
        &[
            "Structural refusal: the shipped scene renders 0 project sprites",
            "Shipped scenes* (2): Assets/Scenes/Main.unity, Assets/Scenes/Menu.unity",
            "Renderers in shipped scenes: 27 (20 world, 22 sprite, 5 mesh)",
            "Prefabs 31 · models 0 · sprites 519",
            "Placeholder-grade sprites: 394 (12 bound in shipped scenes)",
            "Audio 29 (19 short, 4 duplicate)",
            "Unbound: 2 prefabs, 0 models, 7 sprites",
            "Geometry built in code: 3 call site(s) in 1 script(s)",
        ],
    );
}

#[test]
fn refuses_to_print_counts_for_an_unmeasured_project() {
    let t = measurement(false);
    assert_has(&t, &["Not measured"]);
    assert!(!t.contains("519"));
}

#[test]
fn rounds_down_to_minutes_hours_and_days() {
    assert_eq!(format_duration(59_000.0), "0m");
    assert_eq!(format_duration(HOUR + 5.0 * MINUTE), "1h 5m");
    assert_eq!(format_duration(26.0 * HOUR), "1d 2h");
    assert_eq!(format_duration(-5.0), "0m");
}

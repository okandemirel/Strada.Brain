//! Recorded JSON as the types the ported functions take.

use sb_acceptance::campaign::campaign_storage::codec::{decode_ledger, decode_milestone};
use sb_acceptance::campaign::campaign_storage::{StoredCampaign, StoredRaw};
use sb_acceptance::campaign::delivery_package::*;
use sb_acceptance::campaign::evidence_ledger::LedgerRow;
use sb_acceptance::campaign::model::{
    Campaign, CampaignMilestone, CampaignState, DeliveryState, IndependentReview, PlanCoverage,
    StoredEntry,
};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_verify::agents::autonomy::built_as_specified::{
    ArtInventory, BuiltAsSpecifiedReport, SceneStructure,
};

static NULL: Value = Value::Null;

pub fn at<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
pub fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or(&[])
}
pub fn js(v: &Value) -> JsString {
    v.as_str().cloned().unwrap_or_else(|| JsString::from(""))
}
pub fn text(v: &Value) -> String {
    js(v).to_string_lossy()
}
pub fn opt_js(v: &Value, key: &str) -> Option<JsString> {
    v.get(key).and_then(Value::as_str).cloned()
}
pub fn opt_text(v: &Value, key: &str) -> Option<String> {
    opt_js(v, key).map(|s| s.to_string_lossy())
}
pub fn opt_number(v: &Value, key: &str) -> Option<f64> {
    v.get(key).map(sb_replay::to_number)
}
pub fn number(v: &Value) -> f64 {
    sb_replay::to_number(v)
}
pub fn count(v: &Value) -> usize {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // recorded counts
    let n = number(v) as usize;
    n
}
pub fn flag(v: &Value) -> bool {
    v.as_bool() == Some(true)
}
pub fn opt_flag(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}
fn js_list(v: &Value) -> Vec<JsString> {
    list(v).iter().map(js).collect()
}
fn texts(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}

pub fn milestones(v: &Value) -> Vec<CampaignMilestone> {
    list(v).iter().map(decode_milestone).collect()
}

/// A build verdict, decoded as a stored milestone's is.
pub fn verdict(v: &Value) -> PlayerBuildEvidence {
    let mut m = Object::new();
    m.insert("buildVerdict", v.clone());
    decode_milestone(&Value::Object(m))
        .evidence
        .build_verdict
        .expect("a build verdict")
}

pub fn campaign(v: &Value) -> StoredCampaign {
    let coverage = v.get("planCoverage").map(|p| PlanCoverage {
        covered: number(at(p, "covered")),
        total: number(at(p, "total")),
        uncovered: js_list(at(p, "uncovered")),
        excluded: js_list(at(p, "excluded")),
        min_milestones: number(at(p, "minMilestones")),
        max_milestones: number(at(p, "maxMilestones")),
    });
    let review = v.get("independentReview").map(|r| IndependentReview {
        ok: flag(at(r, "ok")),
        model: text(at(r, "model")),
        text: js(at(r, "text")),
        ms: number(at(r, "ms")),
        error: opt_js(r, "error"),
        gate: None,
    });
    let campaign = Campaign {
        id: text(at(v, "id")),
        chat_id: text(at(v, "chatId")),
        channel_type: text(at(v, "channelType")),
        user_id: text(at(v, "userId")),
        conversation_id: None,
        project_root: text(at(v, "projectRoot")),
        state: CampaignState::parse(&text(at(v, "state"))).expect("a state"),
        idea_text: None,
        started_from: None,
        gdd_path: opt_text(v, "gddPath"),
        gdd_to_confirm: None,
        plan_coverage: coverage,
        gdd_text: None,
        gdd_sha256: None,
        gdd_revision: None,
        draft_task_id: None,
        draft_attempts: number(at(v, "draftAttempts")),
        draft_deferred_since: None,
        milestones: loaded(at(v, "milestones")),
        current_milestone: number(at(v, "currentMilestone")),
        created_at: number(at(v, "createdAt")),
        updated_at: number(at(v, "updatedAt")),
        last_error: opt_js(v, "lastError"),
        auto_revive_at: opt_number(v, "autoReviveAt"),
        stop_requested_at: None,
        stop_generation: None,
        requirements: v.get("requirements").map(decode_ledger),
        requirements_unreadable: opt_flag(v, "requirementsUnreadable"),
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState {
            delivery_reported: opt_flag(v, "deliveryReported"),
            pending_coverage_gaps: v.get("pendingCoverageGaps").map(js_list),
            coverage_audit_note: opt_js(v, "coverageAuditNote"),
            delivery_rounds_total: opt_number(v, "deliveryRoundsTotal"),
            independent_review: review,
            ..DeliveryState::default()
        },
    };
    StoredCampaign {
        campaign,
        raw: StoredRaw {
            requirements: v.get("requirements").cloned(),
            columns: Vec::new(),
        },
    }
}

/// The ladder as a loaded row holds it: each milestone keeps its stored entry.
fn loaded(v: &Value) -> Vec<CampaignMilestone> {
    let mut all = milestones(v);
    for (milestone, entry) in all.iter_mut().zip(v.as_array().into_iter().flatten()) {
        milestone.stored = StoredEntry(Some(std::sync::Arc::new(entry.clone())));
    }
    all
}

pub fn ledger_row(v: &Value) -> LedgerRow {
    LedgerRow {
        run_id: text(at(v, "runId")),
        campaign_id: text(at(v, "campaignId")),
        generation: number(at(v, "generation")),
        milestone_id: text(at(v, "milestoneId")),
        attempt_id: text(at(v, "attemptId")),
        kind: text(at(v, "kind")),
        medium: text(at(v, "medium")),
        target: opt_text(v, "target"),
        issued_at: number(at(v, "issuedAt")),
        state: text(at(v, "state")),
        received_at: None,
        refusal: opt_text(v, "refusal"),
        detail: opt_text(v, "detail"),
        record_sha256: opt_text(v, "recordSha256"),
    }
}

fn diff(v: &Value) -> DeliveryDiffFacts {
    DeliveryDiffFacts {
        unreadable: opt_flag(v, "unreadable"),
        range: opt_js(v, "range"),
        attribution: v.get("attribution").map(|a| {
            if text(a) == "campaign" {
                DeliveryDiffAttribution::Campaign
            } else {
                DeliveryDiffAttribution::TimeWindow
            }
        }),
        commits: list(at(v, "commits"))
            .iter()
            .map(|c| DeliveryCommit {
                sha: js(at(c, "sha")),
                subject: js(at(c, "subject")),
            })
            .collect(),
        files_changed: opt_number(v, "filesChanged"),
        insertions: opt_number(v, "insertions"),
        deletions: opt_number(v, "deletions"),
        command: opt_js(v, "command"),
        note: opt_js(v, "note"),
    }
}

pub fn facts(v: &Value) -> DeliveryPackageFacts {
    let mut facts = DeliveryPackageFacts::new(DeliveryCampaignFacts::from(
        &campaign(at(v, "campaign")).campaign,
    ));
    facts.now = opt_number(v, "now");
    facts.diff = v.get("diff").map(diff);
    facts.artifact = v.get("artifact").map(|a| DeliveryArtifactFacts {
        verdict: a.get("verdict").map(verdict),
        on_disk: opt_flag(a, "onDisk"),
        sha256: opt_js(a, "sha256"),
        run_command: opt_js(a, "runCommand"),
        note: opt_js(a, "note"),
    });
    facts.how_to_run = v.get("howToRun").map(|h| DeliveryHowToRunFacts {
        path: opt_js(h, "path"),
        written_at: opt_number(h, "writtenAt"),
        suite_command: opt_js(h, "suiteCommand"),
        note: opt_js(h, "note"),
    });
    facts.recording = v.get("recording").map(|r| DeliveryRecordingFacts {
        path: opt_js(r, "path"),
        size_bytes: opt_number(r, "sizeBytes"),
        kind: opt_js(r, "kind"),
        href: opt_js(r, "href"),
        note: opt_js(r, "note"),
    });
    facts.spend = v.get("spend").map(|s| DeliverySpendFacts {
        usd: opt_number(s, "usd"),
        usd_note: opt_js(s, "usdNote"),
        duration_ms: opt_number(s, "durationMs"),
        duration_note: opt_js(s, "durationNote"),
        source: opt_js(s, "source"),
    });
    facts.receipts = v
        .get("receipts")
        .map(|r| list(r).iter().map(ledger_row).collect());
    facts.receipts_note = opt_js(v, "receiptsNote");
    facts
}

pub fn report(v: &Value) -> BuiltAsSpecifiedReport {
    let art = at(v, "artInventory");
    BuiltAsSpecifiedReport {
        measured: flag(at(v, "measured")),
        shipped_scenes: list(at(v, "shippedScenes"))
            .iter()
            .map(|s| SceneStructure {
                scene: text(at(s, "scene")),
                ..SceneStructure::default()
            })
            .collect(),
        shipped_renderers: count(at(v, "shippedRenderers")),
        shipped_world_renderers: count(at(v, "shippedWorldRenderers")),
        shipped_project_refs: count(at(v, "shippedProjectRefs")),
        shipped_built_in_refs: count(at(v, "shippedBuiltInRefs")),
        shipped_mesh_renderers: count(at(v, "shippedMeshRenderers")),
        shipped_sprite_renderers: count(at(v, "shippedSpriteRenderers")),
        art_inventory: ArtInventory {
            prefabs: count(at(art, "prefabs")),
            models: count(at(art, "models")),
            sprites: count(at(art, "sprites")),
            placeholder_sprites: count(at(art, "placeholderSprites")),
            audio: count(at(art, "audio")),
            duplicate_audio: count(at(art, "duplicateAudio")),
            short_audio: count(at(art, "shortAudio")),
            procedural_models: art.get("proceduralModels").map(count),
            synthesized_audio: art.get("synthesizedAudio").map(count),
            synthesized_music: art.get("synthesizedMusic").map(count),
        },
        unbound_prefabs: texts(at(v, "unboundPrefabs")),
        unbound_models: texts(at(v, "unboundModels")),
        unbound_sprites: texts(at(v, "unboundSprites")),
        bound_placeholder_sprites: count(at(v, "boundPlaceholderSprites")),
        primitive_scripts: texts(at(v, "primitiveScripts")),
        primitive_call_sites: count(at(v, "primitiveCallSites")),
        refusal: opt_text(v, "refusal"),
        incomplete: texts(at(v, "incomplete")),
        ..BuiltAsSpecifiedReport::default()
    }
}

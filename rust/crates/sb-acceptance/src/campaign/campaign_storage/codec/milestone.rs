//! A milestone row of `milestones_json`, whose keys are flat: the spec, the status, what the
//! attempts left and the budgets the gates spent.

use sb_js::JsString;
use sb_js::json::Value;

use super::evidence::{
    decode_build, decode_device_run, decode_player_run, decode_playthrough, decode_visual,
    encode_build, encode_device_run, encode_player_run, encode_playthrough, encode_visual,
};
use super::judge::{decode_reason, encode_reason};
use super::merge::merge;
use super::{Obj, array, flag, js, js_strings, list, number, object, string, strings, word};
use crate::campaign::model::{
    AttemptEvidence, BudgetWait, CampaignMilestone, CompileVerdict, GateBudgets, MilestoneSpec,
    MilestoneStatus, PlaceholderArt, StoredEntry, TestRunSource, VisualEvidence,
};
use crate::campaign::scope_types::{
    GreenBasis, JudgementBasis, ParkedRecord, ReasonClass, ScopeGateMode, ScopeVerdictRecord,
    WriterRepairs,
};

pub fn decode_milestone(value: &Value) -> CampaignMilestone {
    CampaignMilestone {
        spec: MilestoneSpec {
            id: string(value, "id").unwrap_or_default(),
            title: printed(value, "title"),
            prompt: js(value, "prompt").unwrap_or_default(),
            coverage_gap: js(value, "coverageGap"),
            from_audit: flag(value, "fromAudit"),
            covered_sections: js_strings(value, "coveredSections"),
            deliverables: js_strings(value, "deliverables"),
            visual_gate_armed: flag(value, "visualGateArmed"),
            requirement_ids: strings(value, "requirementIds"),
        },
        status: word(value, "status", MilestoneStatus::parse).unwrap_or(MilestoneStatus::Pending),
        evidence: decode_evidence(value),
        budgets: decode_budgets(value),
        stored: StoredEntry::default(),
    }
}

/// The milestone as a save writes it: over its own stored entry where it has one.
pub fn write_milestone(milestone: &CampaignMilestone) -> Value {
    let mine = encode_milestone(milestone);
    match &milestone.stored.0 {
        Some(raw) => merge(raw, &encode_milestone(&decode_milestone(raw)), &mine),
        None => mine,
    }
}

/// A text the chat and the report print: `${value}` of whatever the row holds.
fn printed(value: &Value, key: &str) -> JsString {
    match value.get(key) {
        Some(Value::Number(n)) => sb_js::number::number_to_string(*n).as_str().into(),
        Some(Value::Bool(b)) => b.to_string().as_str().into(),
        Some(Value::Null) => "null".into(),
        None | Some(Value::Undefined) => "undefined".into(),
        _ => js(value, key).unwrap_or_default(),
    }
}

fn decode_evidence(value: &Value) -> AttemptEvidence {
    AttemptEvidence {
        task_id: string(value, "taskId"),
        task_ids: strings(value, "taskIds"),
        result_excerpt: js(value, "resultExcerpt"),
        commit_note: js(value, "commitNote"),
        commits: strings(value, "commits"),
        capability_gap: js(value, "capabilityGap"),
        test_verdict: js(value, "testVerdict"),
        test_verdict_unfiltered: flag(value, "testVerdictUnfiltered"),
        test_run_source: word(value, "testRunSource", TestRunSource::parse),
        suite_run_missing: js(value, "suiteRunMissing"),
        test_failures: js_strings(value, "testFailures"),
        test_failures_omitted: number(value, "testFailuresOmitted"),
        coverage_closed: flag(value, "coverageClosed"),
        coverage_closed_revision: string(value, "coverageClosedRevision"),
        coverage_judged_at_ms: number(value, "coverageJudgedAtMs"),
        delivery_failure_kinds: strings(value, "deliveryFailureKinds"),
        player_runs_by_target: list(value, "playerRunsByTarget", decode_player_run),
        placeholder_art_at_start: object(value, "placeholderArtAtStart").map(|a| PlaceholderArt {
            sprites: number(a, "sprites").unwrap_or_default(),
            placeholders: number(a, "placeholders").unwrap_or_default(),
        }),
        compile_verdict: object(value, "compileVerdict").map(|c| CompileVerdict {
            ok: flag(c, "ok") == Some(true),
            ran: flag(c, "ran") == Some(true),
            errors: number(c, "errors"),
            detail: js(c, "detail"),
            receipt: js(c, "receipt"),
            refused: js(c, "refused"),
        }),
        build_verdict: object(value, "buildVerdict").map(decode_build),
        project_build_target: js(value, "projectBuildTarget"),
        asset_sourcing_blind: js(value, "assetSourcingBlind"),
        asset_sourcing_blind_told: flag(value, "assetSourcingBlindTold"),
        visual_evidence: word(value, "visualEvidence", VisualEvidence::parse),
        delivery_proofs_missing: js_strings(value, "deliveryProofsMissing"),
        scene_hygiene_unresolved: js(value, "sceneHygieneUnresolved"),
        structure_findings: js_strings(value, "structureFindings"),
        structure_refused: flag(value, "structureRefused"),
        visual_conformance: js(value, "visualConformance"),
        visual_verdict: object(value, "visualVerdict").map(decode_visual),
        playthrough_verdict: object(value, "playthroughVerdict").map(decode_playthrough),
        device_runs: list(value, "deviceRuns", decode_device_run),
        player_playthrough: object(value, "playerPlaythrough").map(decode_playthrough),
        gdd_claims: js_strings(value, "gddClaims"),
        started_at_ms: number(value, "startedAtMs"),
        attempt_started_at_ms: number(value, "attemptStartedAtMs"),
        prompted_requirement_ids: strings(value, "promptedRequirementIds"),
        scope_verdict: object(value, "scopeVerdict").map(decode_scope_verdict),
        parked: object(value, "parked").map(|p| ParkedRecord {
            at_ms: number(p, "atMs").unwrap_or_default(),
            reasons: list(p, "reasons", decode_reason).unwrap_or_default(),
            queued: strings(p, "queued").unwrap_or_default(),
        }),
        judgement_basis: word(value, "judgementBasis", JudgementBasis::parse),
    }
}

fn decode_scope_verdict(value: &Value) -> ScopeVerdictRecord {
    ScopeVerdictRecord {
        green: flag(value, "green") == Some(true),
        state: word(value, "state", ReasonClass::parse),
        basis: word(value, "basis", |s| match s {
            "proven" => Some(GreenBasis::Proven),
            "vacuous" => Some(GreenBasis::Vacuous),
            _ => None,
        }),
        revision: string(value, "revision").unwrap_or_default(),
        run_id: string(value, "runId"),
        reasons: list(value, "reasons", decode_reason).unwrap_or_default(),
        caveats: js_strings(value, "caveats"),
        at_ms: number(value, "atMs").unwrap_or_default(),
        mode: word(value, "mode", |m| {
            [ScopeGateMode::Off, ScopeGateMode::Shadow, ScopeGateMode::On]
                .into_iter()
                .find(|k| k.as_str() == m)
        })
        .unwrap_or_default(),
    }
}

fn decode_budgets(value: &Value) -> GateBudgets {
    GateBudgets {
        attempts: number(value, "attempts").unwrap_or_default(),
        reconcile_deferred_since: number(value, "reconcileDeferredSince"),
        visual_evidence_bounced: flag(value, "visualEvidenceBounced"),
        art_bounced: flag(value, "artBounced"),
        no_work_bounced: flag(value, "noWorkBounced"),
        pros_only_bounced: flag(value, "prosOnlyBounced"),
        delivery_verification_bounced: flag(value, "deliveryVerificationBounced"),
        delivery_verification_bounces: number(value, "deliveryVerificationBounces"),
        scene_hygiene_bounces: number(value, "sceneHygieneBounces"),
        visual_mismatch_bounces: number(value, "visualMismatchBounces"),
        budget_wait: object(value, "budgetWait").map(|w| BudgetWait {
            clock: number(w, "clock").unwrap_or_default(),
            task_id: string(w, "taskId").unwrap_or_default(),
            seen_at: number(w, "seenAt").unwrap_or_default(),
            waited_ms: number(w, "waitedMs").unwrap_or_default(),
        }),
        time_box_escalations: number(value, "timeBoxEscalations"),
        scope_bounces: number(value, "scopeBounces"),
        writer_repairs: object(value, "writerRepairs").map(|w| WriterRepairs {
            compile: number(w, "compile").unwrap_or_default(),
            rebinds: number(w, "rebinds").unwrap_or_default(),
            disputes: number(w, "disputes").unwrap_or_default(),
        }),
        scope_resubmits: number(value, "scopeResubmits"),
    }
}

/// The verifier's answer, then the refusal of its proof. The refused detail repeats what the
/// verifier said where it said anything, and then keeps the place it had.
fn encode_compile(c: &CompileVerdict) -> Value {
    let refused = c.refused.as_ref().map(JsString::units).unwrap_or_default();
    let detail = c.detail.as_ref().map(JsString::units).unwrap_or_default();
    let reported: Vec<u16> = " — the verifier reported: ".encode_utf16().collect();
    let words = detail.strip_prefix(refused);
    let own = c.refused.is_none() || words.is_some_and(|w| w.starts_with(&reported));
    let detail = |now: bool| c.detail.clone().filter(|_| now);
    Obj::new()
        .put("ok", c.ok)
        .put("ran", c.ran)
        .opt("errors", c.errors)
        .opt("detail", detail(own))
        .opt("receipt", c.receipt.clone())
        .opt("refused", c.refused.clone())
        .opt("detail", detail(!own))
        .done()
}

pub fn encode_milestone(milestone: &CampaignMilestone) -> Value {
    let CampaignMilestone {
        spec,
        status,
        evidence,
        budgets,
        stored: _,
    } = milestone;
    let out = Obj::new()
        .put("id", spec.id.as_str())
        .put("title", spec.title.clone())
        .put("prompt", spec.prompt.clone())
        .put("status", status.as_str())
        .put("attempts", budgets.attempts)
        .opt("coveredSections", spec.covered_sections.clone())
        .opt("deliverables", spec.deliverables.clone())
        .opt("visualGateArmed", spec.visual_gate_armed)
        .opt("coverageGap", spec.coverage_gap.clone())
        .opt("fromAudit", spec.from_audit)
        .opt("requirementIds", spec.requirement_ids.clone());
    let out = encode_evidence(out, evidence);
    encode_budgets(out, budgets).done()
}

fn encode_evidence(out: Obj, e: &AttemptEvidence) -> Obj {
    out.opt("taskId", e.task_id.as_deref())
        .opt("taskIds", e.task_ids.clone())
        .opt("startedAtMs", e.started_at_ms)
        .opt("attemptStartedAtMs", e.attempt_started_at_ms)
        .opt("promptedRequirementIds", e.prompted_requirement_ids.clone())
        .opt(
            "placeholderArtAtStart",
            e.placeholder_art_at_start.as_ref().map(|a| {
                Obj::new()
                    .put("sprites", a.sprites)
                    .put("placeholders", a.placeholders)
                    .done()
            }),
        )
        .opt("resultExcerpt", e.result_excerpt.clone())
        .opt("commitNote", e.commit_note.clone())
        .opt("commits", e.commits.clone())
        .opt("capabilityGap", e.capability_gap.clone())
        .opt("testVerdict", e.test_verdict.clone())
        .opt("testVerdictUnfiltered", e.test_verdict_unfiltered)
        .opt(
            "testRunSource",
            e.test_run_source.map(TestRunSource::as_str),
        )
        .opt("suiteRunMissing", e.suite_run_missing.clone())
        .opt("testFailures", e.test_failures.clone())
        .opt("testFailuresOmitted", e.test_failures_omitted)
        .opt(
            "compileVerdict",
            e.compile_verdict.as_ref().map(encode_compile),
        )
        .opt("buildVerdict", e.build_verdict.as_ref().map(encode_build))
        .opt("projectBuildTarget", e.project_build_target.clone())
        .opt("assetSourcingBlind", e.asset_sourcing_blind.clone())
        .opt("assetSourcingBlindTold", e.asset_sourcing_blind_told)
        .opt(
            "visualEvidence",
            e.visual_evidence.map(VisualEvidence::as_str),
        )
        .opt(
            "playthroughVerdict",
            e.playthrough_verdict.as_ref().map(encode_playthrough),
        )
        .opt(
            "playerPlaythrough",
            e.player_playthrough.as_ref().map(encode_playthrough),
        )
        .opt(
            "playerRunsByTarget",
            e.player_runs_by_target
                .as_deref()
                .map(|runs| array(runs, encode_player_run)),
        )
        .opt(
            "deviceRuns",
            e.device_runs
                .as_deref()
                .map(|runs| array(runs, encode_device_run)),
        )
        .opt("gddClaims", e.gdd_claims.clone())
        .opt("visualConformance", e.visual_conformance.clone())
        .opt(
            "visualVerdict",
            e.visual_verdict.as_ref().map(encode_visual),
        )
        .opt("structureFindings", e.structure_findings.clone())
        .opt("structureRefused", e.structure_refused)
        .opt("sceneHygieneUnresolved", e.scene_hygiene_unresolved.clone())
        .opt("deliveryProofsMissing", e.delivery_proofs_missing.clone())
        .opt("deliveryFailureKinds", e.delivery_failure_kinds.clone())
        .opt("coverageClosed", e.coverage_closed)
        .opt(
            "coverageClosedRevision",
            e.coverage_closed_revision.as_deref(),
        )
        .opt("coverageJudgedAtMs", e.coverage_judged_at_ms)
        .opt(
            "scopeVerdict",
            e.scope_verdict.as_ref().map(encode_scope_verdict),
        )
        .opt(
            "judgementBasis",
            e.judgement_basis.map(JudgementBasis::as_str),
        )
        .opt(
            "parked",
            e.parked.as_ref().map(|p| {
                Obj::new()
                    .put("atMs", p.at_ms)
                    .put("reasons", array(&p.reasons, encode_reason))
                    .put("queued", p.queued.clone())
                    .done()
            }),
        )
}

fn encode_scope_verdict(v: &ScopeVerdictRecord) -> Value {
    let out = Obj::new()
        .put("green", v.green)
        .opt("basis", v.basis.map(GreenBasis::as_str))
        .opt("caveats", v.caveats.clone())
        .opt("state", v.state.map(ReasonClass::as_str));
    out.put("revision", v.revision.as_str())
        .opt("runId", v.run_id.as_deref())
        .put("reasons", array(&v.reasons, encode_reason))
        .put("atMs", v.at_ms)
        .put("mode", v.mode.as_str())
        .done()
}

fn encode_budgets(out: Obj, b: &GateBudgets) -> Obj {
    out.opt("reconcileDeferredSince", b.reconcile_deferred_since)
        .opt("visualEvidenceBounced", b.visual_evidence_bounced)
        .opt("artBounced", b.art_bounced)
        .opt("noWorkBounced", b.no_work_bounced)
        .opt("prosOnlyBounced", b.pros_only_bounced)
        .opt(
            "deliveryVerificationBounced",
            b.delivery_verification_bounced,
        )
        .opt(
            "deliveryVerificationBounces",
            b.delivery_verification_bounces,
        )
        .opt("sceneHygieneBounces", b.scene_hygiene_bounces)
        .opt("visualMismatchBounces", b.visual_mismatch_bounces)
        .opt(
            "budgetWait",
            b.budget_wait.as_ref().map(|w| {
                Obj::new()
                    .put("clock", w.clock)
                    .put("taskId", w.task_id.as_str())
                    .put("seenAt", w.seen_at)
                    .put("waitedMs", w.waited_ms)
                    .done()
            }),
        )
        .opt("timeBoxEscalations", b.time_box_escalations)
        .opt("scopeBounces", b.scope_bounces)
        .opt(
            "writerRepairs",
            b.writer_repairs.as_ref().map(|w| {
                Obj::new()
                    .put("compile", w.compile)
                    .put("rebinds", w.rebinds)
                    .put("disputes", w.disputes)
                    .done()
            }),
        )
        .opt("scopeResubmits", b.scope_resubmits)
}

//! The fixtures' JSON read into the port's types and written back as records, keys sorted.

#![allow(dead_code, clippy::unwrap_used)]

use sb_acceptance::campaign::model::*;
use sb_acceptance::campaign::playthrough_scenarios::*;
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::types::*;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{number, to_number};
use sb_values::agents::autonomy::terminal_key::{RunIntegritySource, TerminalKey};

static NULL: Value = Value::Null;

pub fn at<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
pub fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or(&[])
}
pub fn js(v: &Value) -> JsString {
    v.as_str().cloned().unwrap_or_default()
}
pub fn text(v: &Value) -> String {
    js(v).to_string_lossy()
}
pub fn num(v: &Value) -> f64 {
    to_number(v)
}
pub fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
pub fn opt<T>(v: &Value, key: &str, read: impl FnOnce(&Value) -> T) -> Option<T> {
    v.get(key).filter(|x| !matches!(x, Value::Null)).map(read)
}
pub fn words(v: &Value) -> Vec<JsString> {
    list(v).iter().map(js).collect()
}
pub fn strings(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}

// ---- reading -------------------------------------------------------------------------------------

pub fn bounds(v: &Value) -> RequirementBounds {
    if text(at(v, "kind")) == "exact" {
        RequirementBounds::Exact {
            value: num(at(v, "value")),
            tolerance: num(at(v, "tolerance")),
            unit: opt(v, "unit", js),
        }
    } else {
        RequirementBounds::Range {
            lo: opt(v, "lo", num),
            hi: opt(v, "hi", num),
            lo_exclusive: opt(v, "loExclusive", flag),
            hi_exclusive: opt(v, "hiExclusive", flag),
            unit: opt(v, "unit", js),
            hi_first: false,
        }
    }
}

pub fn check_ref(v: &Value) -> AcceptanceCheckRef {
    match text(at(v, "kind")).as_str() {
        "scenario" => AcceptanceCheckRef::Scenario {
            requirement: js(at(v, "requirement")),
        },
        "claim" => AcceptanceCheckRef::Claim {
            claim_kind: sb_acceptance::campaign::gdd_claims::ClaimKind::Fps,
        },
        _ => AcceptanceCheckRef::Test {
            test_name: text(at(v, "testName")),
            path: text(at(v, "path")),
            body_sha: text(at(v, "bodySha")),
            constructs: opt(v, "constructs", strings),
            superseded_at_ms: opt(v, "supersededAtMs", num),
            weak: opt(v, "weak", js),
        },
    }
}

pub fn row_result(v: &Value) -> RowResult {
    RowResult {
        revision: text(at(v, "revision")),
        run_id: opt(v, "runId", text),
        at_ms: num(at(v, "atMs")),
        outcome: RowOutcome::parse(&text(at(v, "outcome"))).unwrap(),
        detail: js(at(v, "detail")),
        compiled_before: opt(v, "compiledBefore", flag),
        check_sha: opt(v, "checkSha", text),
        passed_with: opt(v, "passedWith", text),
    }
}

pub fn row(v: &Value) -> RequirementRow {
    RequirementRow {
        rid: text(at(v, "rid")),
        encoded: js(at(v, "encoded")),
        label: opt(v, "label", js),
        text: js(at(v, "text")),
        section: js(at(v, "section")),
        section_path: opt(v, "sectionPath", words),
        section_number: opt(v, "sectionNumber", js),
        line: num(at(v, "line")),
        span: RowSpan {
            start: num(at(at(v, "span"), "start")),
            end: num(at(at(v, "span"), "end")),
        },
        kind: RequirementKind::parse(&text(at(v, "kind"))).unwrap(),
        source: RequirementSource::parse(&text(at(v, "source"))).unwrap(),
        bounds: opt(v, "bounds", bounds),
        owner: opt(v, "owner", text),
        ownership: list(at(v, "ownership"))
            .iter()
            .map(|o| RowOwnership {
                milestone_id: text(at(o, "milestoneId")),
                reason: OwnershipReason::parse(&text(at(o, "reason"))).unwrap(),
                detail: opt(o, "detail", js),
                at_ms: num(at(o, "atMs")),
            })
            .collect(),
        status: RequirementStatus::parse(&text(at(v, "status"))).unwrap(),
        excluded_because: opt(v, "excludedBecause", js),
        waiver: opt(v, "waiver", |w| RowWaiver {
            user_id: text(at(w, "userId")),
            at_ms: num(at(w, "atMs")),
            reason: js(at(w, "reason")),
        }),
        checks: list(at(v, "checks")).iter().map(check_ref).collect(),
        last: opt(v, "last", row_result),
        gdd_sha256: text(at(v, "gddSha256")),
        gdd_revision: num(at(v, "gddRevision")),
        stored: Default::default(),
    }
}

pub fn rows(v: &Value) -> Vec<RequirementRow> {
    list(v).iter().map(row).collect()
}

pub fn ledger(v: &Value) -> RequirementLedger {
    RequirementLedger {
        version: num(at(v, "version")),
        gdd_sha256: text(at(v, "gddSha256")),
        gdd_revision: num(at(v, "gddRevision")),
        extracted_at_ms: num(at(v, "extractedAtMs")),
        rows: rows(at(v, "rows")),
        overflow: RequirementOverflow {
            count: num(at(at(v, "overflow"), "count")),
            sections: words(at(at(v, "overflow"), "sections")),
        },
        numbering_gaps: list(at(v, "numberingGaps"))
            .iter()
            .map(|g| NumberingGap {
                series: js(at(g, "series")),
                missing: words(at(g, "missing")),
                detail: js(at(g, "detail")),
            })
            .collect(),
        llm_added: num(at(v, "llmAdded")),
        model_pass_revision: opt(v, "modelPassRevision", num),
    }
}

pub fn reason(v: &Value) -> GreenReason {
    GreenReason {
        reason_class: ReasonClass::parse(&text(at(v, "reasonClass"))).unwrap(),
        code: GreenReasonCode::parse(&text(at(v, "code"))).unwrap(),
        detail: js(at(v, "detail")),
        rid: opt(v, "rid", text),
        test_name: opt(v, "testName", text),
        terminal: opt(v, "terminal", |t| TerminalKey::parse(&text(t)).unwrap()),
    }
}

fn scope_verdict(v: &Value) -> ScopeVerdictRecord {
    ScopeVerdictRecord {
        green: flag(at(v, "green")),
        state: opt(v, "state", |s| ReasonClass::parse(&text(s)).unwrap()),
        basis: opt(v, "basis", |s| GreenBasis::parse(&text(s)).unwrap()),
        revision: text(at(v, "revision")),
        run_id: opt(v, "runId", text),
        reasons: list(at(v, "reasons")).iter().map(reason).collect(),
        caveats: opt(v, "caveats", words),
        at_ms: num(at(v, "atMs")),
        mode: parse_scope_gate_mode(Some(&text(at(v, "mode")))).mode,
    }
}

pub fn verdict_record(v: &Value) -> ScopeVerdictRecord {
    scope_verdict(v)
}

pub fn milestone(v: &Value) -> CampaignMilestone {
    let mut m = CampaignMilestone {
        spec: MilestoneSpec {
            id: text(at(v, "id")),
            title: js(at(v, "title")),
            prompt: js(at(v, "prompt")),
            covered_sections: opt(v, "coveredSections", words),
            requirement_ids: opt(v, "requirementIds", strings),
            ..MilestoneSpec::default()
        },
        status: opt(v, "status", |s| MilestoneStatus::parse(&text(s)).unwrap())
            .unwrap_or(MilestoneStatus::Pending),
        evidence: AttemptEvidence::default(),
        budgets: GateBudgets::default(),
        stored: Default::default(),
    };
    let e = &mut m.evidence;
    e.prompted_requirement_ids = opt(v, "promptedRequirementIds", strings);
    e.parked = opt(v, "parked", |p| ParkedRecord {
        at_ms: num(at(p, "atMs")),
        reasons: list(at(p, "reasons")).iter().map(reason).collect(),
        queued: strings(at(p, "queued")),
    });
    e.scope_verdict = opt(v, "scopeVerdict", scope_verdict);
    e.judgement_basis = opt(v, "judgementBasis", |s| {
        JudgementBasis::parse(&text(s)).unwrap()
    });
    e.compile_verdict = opt(v, "compileVerdict", |c| CompileVerdict {
        ok: flag(at(c, "ok")),
        ran: flag(at(c, "ran")),
        errors: opt(c, "errors", num),
        detail: opt(c, "detail", js),
        receipt: opt(c, "receipt", js),
        refused: opt(c, "refused", js),
    });
    e.visual_evidence = opt(v, "visualEvidence", |s| {
        VisualEvidence::parse(&text(s)).unwrap()
    });
    m.budgets.visual_evidence_bounced = opt(v, "visualEvidenceBounced", flag);
    m.budgets.no_work_bounced = opt(v, "noWorkBounced", flag);
    m.budgets.art_bounced = opt(v, "artBounced", flag);
    m.budgets.pros_only_bounced = opt(v, "prosOnlyBounced", flag);
    m
}

pub fn writer(v: &Value) -> AcceptanceWriter {
    AcceptanceWriter {
        provider: text(at(v, "provider")),
        model: text(at(v, "model")),
        independence: WriterIndependence::parse(&text(at(v, "independence"))).unwrap(),
    }
}

pub fn source(v: &Value) -> AcceptanceSource {
    AcceptanceSource {
        milestone_id: text(at(v, "milestoneId")),
        path: text(at(v, "path")),
        sha256: text(at(v, "sha256")),
        source: js(at(v, "source")),
        writer: writer(at(v, "writer")),
        revisions: num(at(v, "revisions")),
        tests: list(at(v, "tests"))
            .iter()
            .map(|t| AcceptanceTestRef {
                rid: text(at(t, "rid")),
                test_name: text(at(t, "testName")),
                body_sha: text(at(t, "bodySha")),
                constructs: None,
                writer: opt(t, "writer", writer),
                check: None,
            })
            .collect(),
    }
}

pub fn campaign(v: &Value) -> Campaign {
    Campaign {
        id: text(at(v, "id")),
        chat_id: String::new(),
        channel_type: String::new(),
        user_id: String::new(),
        conversation_id: None,
        project_root: String::new(),
        state: CampaignState::Executing,
        idea_text: None,
        started_from: None,
        gdd_path: None,
        gdd_to_confirm: None,
        plan_coverage: None,
        gdd_text: opt(v, "gddText", js),
        gdd_sha256: opt(v, "gddSha256", text),
        gdd_revision: opt(v, "gddRevision", num),
        draft_task_id: None,
        draft_attempts: 0.0,
        draft_deferred_since: None,
        milestones: list(at(v, "milestones")).iter().map(milestone).collect(),
        current_milestone: 0.0,
        created_at: 0.0,
        updated_at: 0.0,
        last_error: None,
        auto_revive_at: None,
        stop_requested_at: None,
        stop_generation: None,
        requirements: opt(v, "requirements", ledger),
        requirements_unreadable: opt(v, "requirementsUnreadable", flag),
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState {
            pending_coverage_gaps: opt(v, "pendingCoverageGaps", words),
            ..DeliveryState::default()
        },
    }
}

pub fn integrity(v: &Value) -> GreenIntegrity {
    GreenIntegrity {
        terminal_keys: list(at(v, "terminalKeys"))
            .iter()
            .filter_map(|k| TerminalKey::parse(&text(k)))
            .collect(),
        worst: TerminalKey::parse(&text(at(v, "worst"))),
        source: match text(at(v, "source")).as_str() {
            "spine" => Some(RunIntegritySource::Spine),
            "legacy-stamp" => Some(RunIntegritySource::LegacyStamp),
            _ => None,
        },
        worker_models: strings(at(v, "workerModels")),
        infrastructure_errors: None,
    }
}

// ---- writing -------------------------------------------------------------------------------------

/// `canon` of the recorder: keys sorted by UTF-16 units, what is not finite `null`.
pub fn canon(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(canon).collect()),
        Value::Object(o) => {
            let mut entries: Vec<(JsString, Value)> = o
                .iter()
                .filter(|(_, v)| !matches!(v, Value::Undefined))
                .map(|(k, v)| (k.clone(), canon(v)))
                .collect();
            entries.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            Value::Object(entries.into_iter().collect::<Object>())
        }
        Value::Number(n) if !n.is_finite() => Value::Null,
        Value::Number(n) if *n == 0.0 => number(0.0),
        Value::Number(n) => Value::Number(*n),
        other => other.clone(),
    }
}

/// An object of the properties that are there.
pub fn obj(fields: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .filter_map(|(k, v)| Some((JsString::from(k), v?)))
            .collect::<Object>(),
    )
}
pub fn s(v: &str) -> Option<Value> {
    Some(Value::from(v))
}
pub fn w(v: &JsString) -> Option<Value> {
    Some(Value::String(v.clone()))
}
pub fn so(v: Option<&JsString>) -> Option<Value> {
    v.map(|v| Value::String(v.clone()))
}
pub fn n(v: f64) -> Option<Value> {
    Some(Value::Number(v))
}
pub fn no(v: Option<f64>) -> Option<Value> {
    v.map(Value::Number)
}
pub fn b(v: bool) -> Option<Value> {
    Some(Value::Bool(v))
}
pub fn bo(v: Option<bool>) -> Option<Value> {
    v.map(Value::Bool)
}
pub fn count(v: usize) -> Option<Value> {
    Some(Value::Number(v as f64))
}
pub fn arr<T>(items: &[T], each: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(each).collect())
}
pub fn jsa(items: &[JsString]) -> Option<Value> {
    Some(arr(items, |x| Value::String(x.clone())))
}
pub fn sa(items: &[String]) -> Option<Value> {
    Some(arr(items, |x| Value::from(x.as_str())))
}

fn check_out(c: &AcceptanceCheckRef) -> Value {
    match c {
        AcceptanceCheckRef::Scenario { requirement } => obj(vec![
            ("kind", s("scenario")),
            ("requirement", w(requirement)),
        ]),
        AcceptanceCheckRef::Claim { claim_kind } => obj(vec![
            ("kind", s("claim")),
            ("claimKind", s(claim_kind.as_str())),
        ]),
        AcceptanceCheckRef::Test {
            test_name,
            path,
            body_sha,
            constructs,
            superseded_at_ms,
            weak,
        } => obj(vec![
            ("kind", s("test")),
            ("testName", s(test_name)),
            ("path", s(path)),
            ("bodySha", s(body_sha)),
            ("constructs", constructs.as_ref().and_then(|c| sa(c))),
            ("supersededAtMs", no(*superseded_at_ms)),
            ("weak", so(weak.as_ref())),
        ]),
    }
}

fn bounds_out(bounds: &RequirementBounds) -> Value {
    match bounds {
        RequirementBounds::Exact {
            value,
            tolerance,
            unit,
        } => obj(vec![
            ("kind", s("exact")),
            ("value", n(*value)),
            ("tolerance", n(*tolerance)),
            ("unit", so(unit.as_ref())),
        ]),
        RequirementBounds::Range {
            lo,
            hi,
            lo_exclusive,
            hi_exclusive,
            unit,
            ..
        } => obj(vec![
            ("kind", s("range")),
            ("lo", no(*lo)),
            ("hi", no(*hi)),
            ("loExclusive", bo(*lo_exclusive)),
            ("hiExclusive", bo(*hi_exclusive)),
            ("unit", so(unit.as_ref())),
        ]),
    }
}

pub fn row_out(r: &RequirementRow) -> Value {
    obj(vec![
        ("rid", s(&r.rid)),
        ("encoded", w(&r.encoded)),
        ("label", so(r.label.as_ref())),
        ("text", w(&r.text)),
        ("section", w(&r.section)),
        ("sectionPath", r.section_path.as_ref().and_then(|p| jsa(p))),
        ("sectionNumber", so(r.section_number.as_ref())),
        ("line", n(r.line)),
        (
            "span",
            Some(obj(vec![
                ("start", n(r.span.start)),
                ("end", n(r.span.end)),
            ])),
        ),
        ("kind", s(r.kind.as_str())),
        ("source", s(r.source.as_str())),
        ("bounds", r.bounds.as_ref().map(bounds_out)),
        ("owner", r.owner.as_deref().and_then(s)),
        (
            "ownership",
            Some(arr(&r.ownership, |o| {
                obj(vec![
                    ("milestoneId", s(&o.milestone_id)),
                    ("reason", s(o.reason.as_str())),
                    ("detail", so(o.detail.as_ref())),
                    ("atMs", n(o.at_ms)),
                ])
            })),
        ),
        ("status", s(r.status.as_str())),
        ("excludedBecause", so(r.excluded_because.as_ref())),
        (
            "waiver",
            r.waiver.as_ref().map(|x| {
                obj(vec![
                    ("userId", s(&x.user_id)),
                    ("atMs", n(x.at_ms)),
                    ("reason", w(&x.reason)),
                ])
            }),
        ),
        ("checks", Some(arr(&r.checks, check_out))),
        (
            "last",
            r.last.as_ref().map(|l| {
                obj(vec![
                    ("revision", s(&l.revision)),
                    ("atMs", n(l.at_ms)),
                    ("outcome", s(l.outcome.as_str())),
                    ("detail", w(&l.detail)),
                ])
            }),
        ),
        ("gddSha256", s(&r.gdd_sha256)),
        ("gddRevision", n(r.gdd_revision)),
    ])
}

pub fn rows_out(r: &[RequirementRow]) -> Option<Value> {
    Some(arr(r, row_out))
}

pub fn ledger_out(l: &RequirementLedger) -> Value {
    obj(vec![
        ("version", n(l.version)),
        ("gddSha256", s(&l.gdd_sha256)),
        ("gddRevision", n(l.gdd_revision)),
        ("extractedAtMs", n(l.extracted_at_ms)),
        ("rows", rows_out(&l.rows)),
        (
            "overflow",
            Some(obj(vec![
                ("count", n(l.overflow.count)),
                ("sections", jsa(&l.overflow.sections)),
            ])),
        ),
        (
            "numberingGaps",
            Some(arr(&l.numbering_gaps, |g| {
                obj(vec![
                    ("series", w(&g.series)),
                    ("missing", jsa(&g.missing)),
                    ("detail", w(&g.detail)),
                ])
            })),
        ),
        ("llmAdded", n(l.llm_added)),
        ("modelPassRevision", no(l.model_pass_revision)),
    ])
}

pub fn judgement_out(j: &Judgement) -> Value {
    match j {
        Judgement::Green { basis, caveats } => obj(vec![
            ("green", b(true)),
            ("basis", s(basis.as_str())),
            ("caveats", jsa(caveats)),
        ]),
        Judgement::NotGreen { state, reasons } => obj(vec![
            ("green", b(false)),
            ("state", s(state.as_str())),
            (
                "reasons",
                Some(arr(reasons, |r| {
                    obj(vec![
                        ("reasonClass", s(r.reason_class.as_str())),
                        ("code", s(r.code.as_str())),
                        ("detail", w(&r.detail)),
                        ("rid", r.rid.as_deref().and_then(s)),
                        ("testName", r.test_name.as_deref().and_then(s)),
                        ("terminal", r.terminal.and_then(|t| s(t.as_str()))),
                    ])
                })),
            ),
        ]),
    }
}

// ---- play-through --------------------------------------------------------------------------------

pub fn scenario_out(r: &PlaythroughScenarioResult) -> Value {
    obj(vec![
        ("id", s(r.id.as_str())),
        ("status", s(r.status.as_str())),
        (
            "evidence",
            r.evidence.as_ref().map(|e| {
                obj(vec![
                    ("reason", so(e.reason.as_ref())),
                    ("missing", so(e.missing.as_ref())),
                    ("outcome", so(e.outcome.as_ref())),
                    ("fromState", so(e.from_state.as_ref())),
                    ("toState", so(e.to_state.as_ref())),
                    ("fromScene", so(e.from_scene.as_ref())),
                    ("toScene", so(e.to_scene.as_ref())),
                    ("artifact", so(e.artifact.as_ref())),
                    ("saveId", so(e.save_id.as_ref())),
                    ("loadedSaveId", so(e.loaded_save_id.as_ref())),
                    ("savedStateHash", so(e.saved_state_hash.as_ref())),
                    ("loadedStateHash", so(e.loaded_state_hash.as_ref())),
                    ("startAccepted", bo(e.start_accepted)),
                    ("reached", bo(e.reached)),
                    ("reachedOutcome", bo(e.reached_outcome)),
                    ("transitionCompleted", bo(e.transition_completed)),
                    ("saveCompleted", bo(e.save_completed)),
                    ("loadCompleted", bo(e.load_completed)),
                    ("actions", no(e.actions)),
                    (
                        "frames",
                        e.frames
                            .map(|f| obj(vec![("before", no(f.before)), ("after", no(f.after))])),
                    ),
                ])
            }),
        ),
        ("reason", so(r.reason.as_ref())),
    ])
}

/// A recorded scenario result read back.
pub fn scenario(v: &Value) -> PlaythroughScenarioResult {
    let id = PLAYTHROUGH_SCENARIOS
        .iter()
        .map(|p| p.0)
        .find(|i| i.as_str() == text(at(v, "id")))
        .unwrap();
    let status = [
        PlaythroughScenarioStatus::Reached,
        PlaythroughScenarioStatus::Refused,
        PlaythroughScenarioStatus::NotMeasured,
        PlaythroughScenarioStatus::NotReached,
    ]
    .into_iter()
    .find(|x| x.as_str() == text(at(v, "status")))
    .unwrap();
    PlaythroughScenarioResult {
        id,
        status,
        evidence: opt(v, "evidence", |e| PlaythroughScenarioEvidence {
            frames: opt(e, "frames", |f| ScenarioFrames {
                before: opt(f, "before", num),
                after: opt(f, "after", num),
            }),
            ..PlaythroughScenarioEvidence::default()
        }),
        reason: opt(v, "reason", js),
    }
}

pub fn verdict_evidence(v: &Value) -> ScenarioPlaythroughEvidence {
    ScenarioPlaythroughEvidence {
        evidence: PlaythroughEvidence {
            found: flag(at(v, "found")),
            stale: opt(v, "stale", flag),
            unreadable: opt(v, "unreadable", flag),
            ok: opt(v, "ok", flag),
            ..PlaythroughEvidence::default()
        },
        scenarios: opt(v, "scenarios", |a| list(a).iter().map(scenario).collect()),
    }
}

pub fn evidence_out(e: &ScenarioPlaythroughEvidence) -> Value {
    obj(vec![
        ("found", b(e.found)),
        ("stale", bo(e.stale)),
        ("unreadable", bo(e.unreadable)),
        ("bytesSha256", e.bytes_sha256.as_deref().and_then(s)),
        ("ok", bo(e.ok)),
        ("reasons", e.reasons.as_ref().and_then(|r| jsa(r))),
        (
            "scenarios",
            e.scenarios.as_ref().map(|x| arr(x, scenario_out)),
        ),
        ("outcome", so(e.outcome.as_ref())),
        ("autoStarted", bo(e.auto_started)),
        ("actions", no(e.actions)),
        ("session", no(e.session)),
        ("scene", so(e.scene.as_ref())),
        ("missing", so(e.missing.as_ref())),
        ("sessionCount", no(e.session_count)),
        (
            "runtime",
            e.runtime.as_ref().map(|r| {
                obj(vec![
                    ("renderers", n(r.renderers)),
                    ("worldRenderers", n(r.world_renderers)),
                    ("spriteRenderers", n(r.sprite_renderers)),
                    ("meshRenderers", n(r.mesh_renderers)),
                    ("canvases", n(r.canvases)),
                    ("particleSystems", n(r.particle_systems)),
                    ("audioSources", n(r.audio_sources)),
                    ("audioPlaying", n(r.audio_playing)),
                    ("sprites", jsa(&r.sprites)),
                    ("meshes", jsa(&r.meshes)),
                    ("primitiveMeshes", n(r.primitive_meshes)),
                ])
            }),
        ),
        (
            "sessions",
            e.sessions.as_ref().map(|x| {
                arr(x, |q| {
                    obj(vec![
                        ("index", no(q.index)),
                        ("outcome", so(q.outcome.as_ref())),
                        ("actions", no(q.actions)),
                        ("reachedOutcome", bo(q.reached_outcome)),
                        ("identityVerified", bo(q.identity_verified)),
                        ("requestedIndex", no(q.requested_index)),
                        ("identitySource", so(q.identity_source.as_ref())),
                        ("observedIndex", no(q.observed_index)),
                        ("contentFingerprint", so(q.content_fingerprint.as_ref())),
                        ("seconds", no(q.seconds)),
                    ])
                })
            }),
        ),
        (
            "frames",
            e.frames.as_ref().map(|f| {
                obj(vec![
                    ("count", n(f.count)),
                    ("flat", n(f.flat)),
                    ("maxMotionShare", n(f.max_motion_share)),
                ])
            }),
        ),
        (
            "perf",
            e.perf.as_ref().map(|p| {
                obj(vec![
                    ("medium", w(&p.medium)),
                    ("bootSeconds", no(p.boot_seconds)),
                    ("playSeconds", n(p.play_seconds)),
                    ("playFrames", n(p.play_frames)),
                    ("avgFps", no(p.avg_fps)),
                    ("worstFrameMs", no(p.worst_frame_ms)),
                ])
            }),
        ),
        ("measuredAt", so(e.measured_at.as_ref())),
    ])
}

pub fn perf(v: &Value) -> PlaythroughPerf {
    PlaythroughPerf {
        medium: js(at(v, "medium")),
        boot_seconds: opt(v, "bootSeconds", num),
        play_seconds: num(at(v, "playSeconds")),
        play_frames: num(at(v, "playFrames")),
        avg_fps: opt(v, "avgFps", num),
        worst_frame_ms: opt(v, "worstFrameMs", num),
    }
}

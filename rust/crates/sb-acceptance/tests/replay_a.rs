//! Cases recorded from the original (`fixtures/sb-acceptance/W6-ACC1/record-a.ts`):
//! `cases-a.json`, and `heldout-a.json` of another seed, recorded after the port matched.
//! `SB_HELD_OUT_A` names one more.

#![allow(clippy::unwrap_used)]

mod check;

use std::path::Path;

use sb_acceptance::campaign::comparison_reader::{Bound, read_bound};
use sb_acceptance::campaign::gdd_claims::*;
use sb_acceptance::campaign::gdd_platform::*;
use sb_acceptance::campaign::gdd_scope::*;
use sb_acceptance::campaign::level_count::*;
use sb_acceptance::campaign::types::{PlaythroughEvidence, PlaythroughPerf, PlaythroughSession};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, number, object, to_number};

static NULL: Value = Value::Null;

// ---- values ----------------------------------------------------------------------------------------
fn s(v: &str) -> Value {
    Value::from(v)
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn b(v: bool) -> Value {
    Value::Bool(v)
}
fn count(v: usize) -> Value {
    number(v as f64)
}
fn arr<T>(items: &[T], each: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(each).collect())
}
fn opt<T>(v: Option<T>, each: impl FnOnce(T) -> Value) -> Value {
    v.map_or(Value::Null, each)
}
/// An object of the properties that are there.
fn some<const N: usize>(pairs: [(&str, Option<Value>); N]) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .filter_map(|(k, v)| Some((JsString::from(k), v?)))
            .collect::<Object>(),
    )
}
fn units(v: &Value) -> Vec<u16> {
    v.as_str().unwrap().units().to_vec()
}
fn whole(v: &Value) -> JsString {
    v.as_str().unwrap().clone()
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn maybe(v: &Value) -> Option<String> {
    v.as_str().map(JsString::to_string_lossy)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn numeric(v: &Value) -> Option<f64> {
    (!matches!(v, Value::Null)).then(|| to_number(v))
}
fn numbers(v: &Value) -> Vec<f64> {
    list(v).iter().map(to_number).collect()
}

// ---- the port's values ------------------------------------------------------------------------------
fn bound(v: &Bound) -> Value {
    object([("side", s(v.side.as_str())), ("strict", b(v.strict))])
}
fn target(t: BuildTarget) -> Value {
    s(t.as_str())
}
fn platform(p: &GddPlatform) -> Value {
    let targets = arr(&p.targets, |&t| target(t));
    match p.target {
        Some(first) => some([
            ("target", Some(target(first))),
            ("targets", Some(targets)),
            ("handheld", Some(b(p.handheld))),
            ("evidence", p.evidence.as_ref().map(js)),
        ]),
        None => some([
            ("handheld", Some(b(p.handheld))),
            ("targets", Some(targets)),
            ("evidence", p.evidence.as_ref().map(js)),
        ]),
    }
}
fn claim(c: &NumericClaim) -> Value {
    object([
        ("kind", s(c.kind.as_str())),
        ("comparator", s(c.comparator.as_str())),
        ("value", number(c.value)),
        ("text", js(&c.text)),
    ])
}
fn assessment(a: &ClaimAssessment) -> Value {
    some([
        ("claim", Some(claim(&a.claim))),
        ("status", Some(s(a.status.as_str()))),
        ("measured", a.measured.map(number)),
        ("note", Some(js(&a.note))),
        ("blocking", Some(b(a.blocking))),
    ])
}
fn shared(v: &SharedContent) -> Value {
    object([
        ("shared", b(true)),
        ("fingerprint", js(&v.fingerprint)),
        ("indices", arr(&v.indices, |&n| number(n))),
    ])
}
fn heading(h: &HeadingLine) -> Value {
    some([
        ("title", Some(js(&h.title))),
        ("number", h.number.as_deref().map(s)),
        ("level", Some(count(h.level))),
        ("titleAt", Some(count(h.title_at))),
    ])
}
fn scope(g: &GddScope) -> Value {
    some([
        ("headings", Some(arr(&g.headings, js))),
        ("elements", Some(count(g.elements))),
        ("levels", g.levels.map(number)),
        ("screens", Some(count(g.screens))),
        (
            "asks",
            Some(object([
                ("audio", b(g.asks.audio)),
                ("save", b(g.asks.save)),
                ("onboarding", b(g.asks.onboarding)),
                ("settings", b(g.asks.settings)),
                ("performance", b(g.asks.performance)),
                ("build", b(g.asks.build)),
                ("ui", b(g.asks.ui)),
            ])),
        ),
        ("minMilestones", Some(number(g.min_milestones))),
        ("maxMilestones", Some(number(g.max_milestones))),
    ])
}

// ---- inputs -----------------------------------------------------------------------------------------
fn in_claim(v: &Value) -> NumericClaim {
    let kind = match text(field(v, "kind")).as_str() {
        "fps" => ClaimKind::Fps,
        "boot_seconds" => ClaimKind::BootSeconds,
        "level_load_seconds" => ClaimKind::LevelLoadSeconds,
        "session_seconds" => ClaimKind::SessionSeconds,
        _ => ClaimKind::LevelCount,
    };
    let comparator = match text(field(v, "comparator")).as_str() {
        "min" => Comparator::Min,
        "max" => Comparator::Max,
        _ => Comparator::Eq,
    };
    NumericClaim {
        kind,
        comparator,
        value: to_number(field(v, "value")),
        text: field(v, "text").as_str().unwrap().clone(),
    }
}
fn in_session(v: &Value) -> PlaythroughSession {
    PlaythroughSession {
        index: numeric(field(v, "index")),
        outcome: field(v, "outcome").as_str().cloned(),
        actions: numeric(field(v, "actions")),
        seconds: numeric(field(v, "seconds")),
        reached_outcome: field(v, "reachedOutcome").as_bool(),
        identity_verified: field(v, "identityVerified").as_bool(),
        observed_index: numeric(field(v, "observedIndex")),
        content_fingerprint: field(v, "contentFingerprint").as_str().cloned(),
        ..PlaythroughSession::default()
    }
}
fn in_perf(v: &Value) -> PlaythroughPerf {
    PlaythroughPerf {
        medium: whole(field(v, "medium")),
        boot_seconds: numeric(field(v, "bootSeconds")),
        play_seconds: to_number(field(v, "playSeconds")),
        play_frames: to_number(field(v, "playFrames")),
        avg_fps: numeric(field(v, "avgFps")),
        worst_frame_ms: numeric(field(v, "worstFrameMs")),
    }
}
fn in_evidence(v: &Value) -> Option<PlaythroughEvidence> {
    v.as_object()?;
    Some(PlaythroughEvidence {
        found: field(v, "found").as_bool() == Some(true),
        ok: field(v, "ok").as_bool(),
        outcome: field(v, "outcome").as_str().cloned(),
        session: numeric(field(v, "session")),
        session_count: numeric(field(v, "sessionCount")),
        sessions: field(v, "sessions")
            .as_array()
            .map(|a| a.iter().map(in_session).collect()),
        perf: field(v, "perf")
            .as_object()
            .map(|_| in_perf(field(v, "perf"))),
        ..PlaythroughEvidence::default()
    })
}
fn in_platform(v: &Value) -> Option<GddPlatform> {
    v.as_object()?;
    let name = |v: &Value| {
        BUILD_TARGETS
            .into_iter()
            .find(|t| t.as_str() == text(v))
            .unwrap()
    };
    Some(GddPlatform {
        target: v.get("target").map(name),
        targets: list(field(v, "targets")).iter().map(name).collect(),
        handheld: field(v, "handheld").as_bool() == Some(true),
        evidence: field(v, "evidence").as_str().cloned(),
    })
}
fn in_options(v: &Value) -> Option<AssessOptions> {
    v.as_object()?;
    Some(AssessOptions {
        platform: in_platform(field(v, "platform")),
        built_target: field(v, "builtTarget").as_str().cloned(),
        outcome_required: field(v, "outcomeRequired").as_bool(),
        sessions_per_run: numeric(field(v, "sessionsPerRun")),
        verified_sessions: field(v, "verifiedSessions")
            .as_array()
            .map(|a| a.iter().map(to_number).collect()),
    })
}

struct Count(f64, usize);
impl LevelCount for Count {
    fn value(&self) -> f64 {
        self.0
    }
    fn at(&self) -> usize {
        self.1
    }
}

fn run(case: &Case) -> Outcome {
    let a = list(&case.input);
    match run_op(&case.op, a) {
        Ok(v) => Outcome::Ok(v),
        Err(e) => e.into(),
    }
}

fn run_op(op: &str, a: &[Value]) -> Result<Value, sb_js::JsError> {
    let arg = |i: usize| a.get(i).unwrap_or(&NULL);
    Ok(match op {
        "bound" => opt(read_bound(&units(arg(0)), &units(arg(1)))?, |v| bound(&v)),
        "holds" => Value::Array(vec![
            b(counts_what_one_holds(&units(arg(0)), &units(arg(1)))?),
            b(counts_a_subset(&units(arg(0)), &units(arg(1)))?),
            b(is_minor_unit(&units(arg(0)))?),
        ]),
        "count" => {
            let counts: Vec<Count> = list(arg(0))
                .iter()
                .map(|c| {
                    Count(
                        to_number(field(c, "value")),
                        to_number(field(c, "at")) as usize,
                    )
                })
                .collect();
            let chosen = game_level_count(&counts, &numbers(arg(1)), &numbers(arg(2)));
            opt(chosen, |c| {
                object([("value", number(c.0)), ("at", count(c.1))])
            })
        }
        "platform" => {
            let doc = whole(arg(0));
            let units = doc.units();
            object([
                ("platform", platform(&gdd_platform(Some(&doc))?)),
                (
                    "refused",
                    arr(&refused_targets(Some(&doc))?, |&t| target(t)),
                ),
                ("mobile", b(asks_for_mobile(Some(&doc))?)),
                ("opens", b(opens_with_platform_name(units)?)),
            ])
        }
        "build" => {
            let doc = whole(arg(0));
            let (wanted, built, artifact) = (maybe(arg(1)), maybe(arg(2)), maybe(arg(3)));
            let host = wanted
                .as_deref()
                .and_then(|w| BUILD_TARGETS.into_iter().find(|t| t.as_str() == w));
            // The recorder passes any text for a host, "" included.
            let foreign = match (&wanted, host) {
                (Some(_), None) => target_of_build(artifact.as_deref())?.is_some(),
                _ => artifact_is_foreign(artifact.as_deref(), host)?,
            };
            some([
                ("target", target_of_build(artifact.as_deref())?.map(target)),
                (
                    "satisfies",
                    Some(b(build_satisfies_target(
                        wanted.as_deref(),
                        built.as_deref(),
                        artifact.as_deref(),
                    )?)),
                ),
                (
                    "answers",
                    Some(b(frame_rate_answers_platform(
                        &gdd_platform(Some(&doc))?,
                        built.as_deref(),
                    )?)),
                ),
                ("foreign", Some(b(foreign))),
            ])
        }
        "host" => opt(host_target_of(&text(arg(0))), target),
        "claims" => {
            let doc = whole(arg(0));
            let found = extract_numeric_claims(&doc)?;
            some([
                (
                    "extracted",
                    Some(object([
                        ("claims", arr(&found.claims, claim)),
                        ("truncated", count(found.truncated)),
                        (
                            "otherLevelCounts",
                            arr(&found.other_level_counts, |&n| number(n)),
                        ),
                    ])),
                ),
                ("budget", extract_action_budget(&doc)?.map(number)),
                (
                    "allowance",
                    extract_session_allowance_seconds(&doc)?.map(number),
                ),
                ("ends", Some(b(document_requires_an_outcome(Some(&doc))?))),
            ])
        }
        "assess" => {
            let claims: Vec<NumericClaim> = list(arg(0)).iter().map(in_claim).collect();
            let playthrough = in_evidence(arg(1));
            let player = in_evidence(arg(2));
            let opts = in_options(arg(3));
            let done = assess_numeric_claims(
                &claims,
                playthrough.as_ref(),
                player.as_ref(),
                opts.as_ref(),
            )?;
            // The recorder's own choices of the report's extra arguments, by case.
            let (truncated, others) = report_extras();
            let outcome_required = opts.as_ref().and_then(|o| o.outcome_required);
            let finished =
                finished_session_indices(playthrough.as_ref(), OutcomeRule { outcome_required });
            let same_content = sessions_shared_content(
                playthrough.as_ref().and_then(|p| p.sessions.as_deref()),
                if CASE.with_borrow(|n| n == "assess-none") {
                    &[]
                } else {
                    &[1.0, 2.0, 3.0]
                },
            );
            some([
                ("assessments", Some(arr(&done, assessment))),
                (
                    "lines",
                    Some(arr(&describe_claims(&done, truncated, &others), js)),
                ),
                ("refusal", claims_refusal(&done).as_ref().map(js)),
                ("shared", same_content.as_ref().map(shared)),
                ("finished", Some(arr(&finished, |&n| number(n)))),
            ])
        }
        "bootclause" => {
            let t = text(arg(0));
            Value::Array(vec![
                opt(boot_clause_asks_beyond_services(&t, &text(arg(1)))?, |p| {
                    s(&p)
                }),
                b(is_mandatory_floor(&units(arg(0)))?),
            ])
        }
        "scope" => {
            let doc = whole(arg(0));
            let covered: Vec<JsString> = list(arg(1)).iter().map(whole).collect();
            let mut lines: Vec<JsString> = Vec::new();
            let mut rest = doc.units();
            while let Some(at) = rest.iter().position(|&u| u == 10) {
                let line = &rest[..at];
                let line = line.strip_suffix(&[13]).unwrap_or(line);
                lines.push(JsString::from_units(line.to_vec()));
                rest = &rest[at + 1..];
            }
            lines.push(JsString::from_units(rest.to_vec()));
            let headings = extract_headings(&doc)?;
            let mut claimed = Vec::new();
            for h in &headings {
                claimed.push(b(heading_claimed_by(h, &covered)?));
            }
            let mut asks = Vec::new();
            for at in 0..lines.len() {
                asks.push(b(section_asks_for_work(&lines, at)?));
            }
            some([
                ("scope", Some(scope(&measure_gdd_scope(&doc)?))),
                (
                    "entry",
                    entry_screen_in_document(Some(&doc))?.map(|e| s(&e)),
                ),
                (
                    "uncovered",
                    Some(arr(&uncovered_sections(&headings, &covered)?, js)),
                ),
                ("claimed", Some(Value::Array(claimed))),
                ("asks", Some(Value::Array(asks))),
            ])
        }
        "heading" => {
            let line = text(arg(0));
            let normal = normalize_heading(&line)?;
            let trivial = is_trivial_heading(&normal)?;
            some([
                (
                    "parsed",
                    parse_heading_line(whole(arg(0)))?.map(|h| heading(&h)),
                ),
                ("normal", Some(s(&normal))),
                ("trivial", Some(b(trivial))),
                ("demand", Some(b(demands_work(&line)?))),
                ("label", Some(b(is_duration_label(&units(arg(0)))?))),
            ])
        }
        other => panic!("no op {other}"),
    })
}

thread_local! {
    static CASE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// `truncated` and `otherLevelCounts` as record-a.ts chose them from the case's number.
fn report_extras() -> (usize, Vec<f64>) {
    let i: usize = CASE.with_borrow(|n| {
        n.strip_prefix("assess-")
            .and_then(|i| i.parse().ok())
            .unwrap_or(1)
    });
    let truncated = if i.is_multiple_of(7) { i % 3 } else { 0 };
    let others = if i.is_multiple_of(5) {
        [23.0, 137.0, 4.0, 3.0, 2.0, 1.0, 9.0]
            .into_iter()
            .take(i % 8)
            .collect()
    } else {
        Vec::new()
    };
    (truncated, others)
}

fn replay(path: &Path) {
    sb_replay::assert_replay(path, |case| {
        CASE.with_borrow_mut(|n| n.clone_from(&case.name));
        run(case)
    });
}

#[test]
fn check_cases_replay_equal() {
    check::replay("W6-ACC1", "a-", |case| {
        CASE.with_borrow_mut(|n| *n = case.name.replacen("a-", "", 1));
        run(case)
    });
}

#[test]
fn recorded_cases_replay_equal() {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-acceptance/W6-ACC1"
    );
    replay(&Path::new(dir).join("cases-a.json"));
    let held = Path::new(dir).join("heldout-a.json");
    if held.exists() {
        replay(&held);
    }
    if let Ok(more) = std::env::var("SB_HELD_OUT_A") {
        replay(Path::new(&more));
    }
}

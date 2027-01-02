//! Criterion G: the spec's own platform claims. Which orientation, frame rate and render
//! pipeline a project must have is the spec's to say; one it does not state is not measured,
//! never failed.

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre;

use super::cli::Context;
use super::criteria::{Proof, closed, made};
use super::csharp_census::FrameRate;
use super::db_readers::LedgerState;
use super::js::{ScoreError, exec, group, is_str, join, js, lossy, match_all, prop, regex, units};
use super::rungs::{measured, scanned};
use super::unity_readers::{Orientation, Packages, RENDER_PIPELINE_PACKAGES, Settings};
use super::verdict::{Check, Item, fail, holds, pass, unmeasured};

pub const OUT_OF_SCOPE_STATUSES: [&str; 2] = ["excluded", "waived"];

// "portrait and landscape", "either orientation": the spec allows both.
const ORIENTATION_BOTH_RE: &str = r"\b(?:portrait\s*(?:and|&)\s*landscape|landscape\s*(?:and|&)\s*portrait|(?:both|either|any|all)\s+(?:screen\s+)?orientations?)\b";
// One orientation, said as a setting rather than as a noun.
const ORIENTATION_ONE_RES: [&str; 3] = [
    r"\borientation\b[^.;\n]{0,24}?\b(portrait|landscape)\b",
    r"\b(portrait|landscape)[\s-]+(?:only|mode|orientation|locked|first|format)\b",
    r"\b(?:play(?:s|ed|ing)?|held|holds?|runs?|locked|locks?)\s+(?:in|to)\s+(?:the\s+)?(portrait|landscape)\b(?![\s-]+(?:frames?|images?|pictures?|art(?:work)?|photos?|icons?|panels?|shots?))",
];
const PIPELINE_RES: [(&str, &str); 3] = [
    (
        "urp",
        r"\b(?:URP|Universal\s+Render(?:ing)?\s+Pipeline|Universal\s+RP)\b",
    ),
    (
        "hdrp",
        r"\b(?:HDRP|High[\s-]+Definition\s+Render(?:ing)?\s+Pipeline|High[\s-]+Definition\s+RP)\b",
    ),
    (
        "built-in",
        r"\b(?:built[\s-]?in\s+(?:render(?:ing)?\s+)?pipeline|built[\s-]?in\s+RP|BiRP)\b",
    ),
];
const FPS_RE: &str = r"\b(\d{2,3})\s*(?:fps|frames?\s+per\s+second)\b";
const AT_MOST_RE: &str = r"(?:\b(?:up\s+to|at\s+most|no\s+more\s+than|not\s+more\s+than|max(?:imum)?(?:\s+of)?|capped\s+at|cap\s+of|limited\s+to|(?:never|not)\s+exceed(?:s|ing)?|fewer\s+than|less\s+than|under|below)\b|<=|≤|<)\s*$";
// The line describeClaims writes for a frame-rate claim ("GDD frame rate ≥ 45 fps: …").
const CLAIM_LINE_FPS_RE: &str = r"^GDD frame rate ([≥≤=])\s*(\d+(?:\.\d+)?)\s*fps\b";

/// `COMPARATOR_OF`.
#[must_use]
pub fn comparator_of(sign: &str) -> Option<&'static str> {
    match sign {
        "≥" | ">=" => Some("min"),
        "≤" | "<=" => Some("max"),
        "=" => Some("eq"),
        _ => None,
    }
}

/// `s.replace(/\s+/g, " ").trim()`.
fn squeezed(s: &[u16]) -> Result<Vec<u16>, ScoreError> {
    let mut gaps = regex(r"\s+", "g")?;
    let replaced = jsre::try_replace(s, &mut gaps, &units(" "))?;
    Ok(sb_js::trim_units(&replaced).to_vec())
}

fn quote_of(m: &[u16]) -> Result<JsString, ScoreError> {
    let mut quote = squeezed(m)?;
    quote.truncate(60);
    Ok(JsString::from_units(quote))
}

fn clause_before(text: &[u16], at: usize) -> Result<&[u16], ScoreError> {
    let before = text.get(at.saturating_sub(40)..at).unwrap_or_default();
    let last = |unit: u16| before.iter().rposition(|&u| u == unit);
    let mut dot = regex(r"\.\s[^.]*$", "")?;
    let dot = exec(&mut dot, before)?.map(|m| m.index);
    let cut = last(u16::from(b';')).max(last(u16::from(b'\n'))).max(dot);
    Ok(match cut {
        Some(cut) => before.get(cut + 1..).unwrap_or_default(),
        None => before,
    })
}

/// A value a spec mentions, and the words that did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub value: &'static str,
    pub quote: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub comparator: &'static str,
    pub value: f64,
}

impl Target {
    #[must_use]
    pub fn json(&self) -> Value {
        let mut out = Object::new();
        out.insert("comparator", self.comparator);
        out.insert("value", self.value);
        Value::Object(out)
    }
}

#[derive(Clone, Debug, Default)]
pub struct SpecPlatform {
    pub orientation: Vec<Mention>,
    pub pipeline: Vec<Mention>,
    pub fps: Vec<(Target, JsString)>,
}

impl SpecPlatform {
    /// The object `readSpecPlatform` answers.
    #[must_use]
    pub fn json(&self) -> Value {
        let mention = |m: &Mention| {
            let mut out = Object::new();
            out.insert("value", m.value);
            out.insert("quote", m.quote.clone());
            Value::Object(out)
        };
        let fps = |(target, quote): &(Target, JsString)| {
            let mut out = Object::new();
            out.insert("comparator", target.comparator);
            out.insert("value", target.value);
            out.insert("quote", quote.clone());
            Value::Object(out)
        };
        let mut out = Object::new();
        out.insert(
            "orientation",
            self.orientation.iter().map(mention).collect::<Vec<_>>(),
        );
        out.insert(
            "pipeline",
            self.pipeline.iter().map(mention).collect::<Vec<_>>(),
        );
        out.insert("fps", self.fps.iter().map(fps).collect::<Vec<_>>());
        Value::Object(out)
    }
}

/// `readSpecPlatform`: every mention of an orientation, a frame rate and a render pipeline.
pub fn read_spec_platform(src: &JsString) -> Result<SpecPlatform, ScoreError> {
    let src = src.units();
    let mut out = SpecPlatform::default();
    let mut both = regex(ORIENTATION_BOTH_RE, "gi")?;
    let mut rest = src.to_vec();
    for m in match_all(&both, src)? {
        out.orientation.push(Mention {
            value: "any",
            quote: JsString::from_units(squeezed(m.as_slice(src))?),
        });
        if let Some(blank) = rest.get_mut(m.index..m.end) {
            blank.fill(u16::from(b' '));
        }
    }
    both.last_index = 0;
    for source in ORIENTATION_ONE_RES {
        let re = regex(source, "gi")?;
        for m in match_all(&re, &rest)? {
            let word = lossy(group(&m, &rest, 1).units());
            let value = if sb_js::to_lower_case(&word) == "portrait" {
                "portrait"
            } else {
                "landscape"
            };
            out.orientation.push(Mention {
                value,
                quote: quote_of(m.as_slice(&rest))?,
            });
        }
    }
    for (value, source) in PIPELINE_RES {
        let re = regex(source, "gi")?;
        for m in match_all(&re, src)? {
            out.pipeline.push(Mention {
                value,
                quote: quote_of(m.as_slice(src))?,
            });
        }
    }
    let mut at_most = regex(AT_MOST_RE, "i")?;
    let re = regex(FPS_RE, "gi")?;
    for m in match_all(&re, src)? {
        let value = sb_js::number::to_number(&lossy(group(&m, src, 1).units()));
        if !(10.0..=240.0).contains(&value) {
            continue;
        }
        let capped = exec(&mut at_most, clause_before(src, m.index)?)?.is_some();
        let comparator = if capped { "max" } else { "min" };
        out.fps
            .push((Target { comparator, value }, quote_of(m.as_slice(src))?));
    }
    Ok(out)
}

/// The spec text of the campaign being judged and where it came from, or why there is none.
fn spec_text_of(proof: &Proof<'_>) -> Result<Result<(JsString, JsString), JsString>, ScoreError> {
    let Some(run) = proof.campaign else {
        return Ok(Err(js![
            "no proof campaign (",
            proof.chosen_by.as_str(),
            ")"
        ]));
    };
    if let Some(text) = &run.gdd_text {
        return Ok(Ok((text.clone(), js!["the approved GDD of ", run.name()?])));
    }
    let rows: Vec<JsString> = if run.ledger_state == LedgerState::Readable {
        run.rows
            .iter()
            .filter(|r| {
                !OUT_OF_SCOPE_STATUSES
                    .iter()
                    .any(|s| is_str(prop(r, "status"), s))
            })
            .filter_map(|r| super::js::as_string(prop(r, "text")).cloned())
            .collect()
    } else {
        Vec::new()
    };
    if !rows.is_empty() {
        let source = js!["the requirement ledger of ", run.name()?];
        return Ok(Ok((join(&rows, "\n"), source)));
    }
    Ok(Err(js![
        run.name()?,
        " stores no approved GDD text and no in-scope requirement row"
    ]))
}

/// What one of the three is asked to be.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Orientation,
    Fps,
    Pipeline,
}

impl Kind {
    fn subject(self) -> &'static str {
        match self {
            Kind::Orientation => "orientation",
            Kind::Fps => "frame-rate target",
            Kind::Pipeline => "render pipeline",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            Kind::Orientation => "--expect-orientation",
            Kind::Fps => "--expect-fps",
            Kind::Pipeline => "--expect-pipeline",
        }
    }
}

/// An expectation and its source, or the cause there is none.
pub type Expected<T> = Result<(T, JsString), JsString>;

fn unread(kind: Kind, cause: &JsString) -> JsString {
    js![
        "the spec could not be read: ",
        cause,
        " (or pass ",
        kind.flag(),
        ")"
    ]
}

fn unstated(kind: Kind, source: &JsString) -> JsString {
    js![
        "the spec states no ",
        kind.subject(),
        " (read ",
        source,
        "; or pass ",
        kind.flag(),
        ")"
    ]
}

/// One expectation: from its flag, else from the spec.
fn expectation_of(
    kind: Kind,
    flag: Option<&'static str>,
    spec: &Result<(JsString, JsString), JsString>,
    mentions: &[Mention],
) -> Expected<&'static str> {
    if let Some(flag) = flag {
        return Ok((flag, js![kind.flag()]));
    }
    let source = match spec {
        Ok((_, source)) => source,
        Err(cause) => return Err(unread(kind, cause)),
    };
    let mut values: Vec<&Mention> = Vec::new();
    for m in mentions {
        if !values.iter().any(|v| v.value == m.value) {
            values.push(m);
        }
    }
    let Some(first) = values.first() else {
        return Err(unstated(kind, source));
    };
    if values.len() > 1 {
        let quotes: Vec<JsString> = values.iter().map(|m| js!["\"", m.quote, "\""]).collect();
        return Err(js![
            "the spec states more than one ",
            kind.subject(),
            ": ",
            join(&quotes, " and "),
            " (read ",
            source,
            "; pass ",
            kind.flag(),
            " to choose)"
        ]);
    }
    Ok((first.value, js![source, ": \"", first.quote, "\""]))
}

fn unique_targets(targets: impl IntoIterator<Item = Target>) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for t in targets {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// Frame-rate targets: the flag, else production's own claim lines on the run, else the spec.
fn fps_expectation_of(
    flag: Option<&Target>,
    proof: &Proof<'_>,
    spec: &Result<(JsString, JsString), JsString>,
    mentions: &[(Target, JsString)],
) -> Result<Expected<Vec<Target>>, ScoreError> {
    if let Some(flag) = flag {
        return Ok(Ok((vec![flag.clone()], js![Kind::Fps.flag()])));
    }
    let lines = proof.campaign.and_then(|run| {
        run.milestones.iter().rev().find_map(|m| {
            prop(m, "gddClaims")
                .as_array()
                .filter(|claims| !claims.is_empty())
        })
    });
    let mut claim = regex(CLAIM_LINE_FPS_RE, "")?;
    let mut claimed = Vec::new();
    for line in lines.unwrap_or_default() {
        let Some(line) = super::js::as_string(line) else {
            continue;
        };
        let line = line.units();
        if let Some(m) = exec(&mut claim, line)?
            && let Some(comparator) = comparator_of(&lossy(group(&m, line, 1).units()))
        {
            let value = sb_js::number::to_number(&lossy(group(&m, line, 2).units()));
            claimed.push(Target { comparator, value });
        }
    }
    if !claimed.is_empty()
        && let Some(run) = proof.campaign
    {
        let source = js!["the delivery claims of ", run.name()?];
        return Ok(Ok((unique_targets(claimed), source)));
    }
    let source = match spec {
        Ok((_, source)) => source,
        Err(cause) => return Ok(Err(unread(Kind::Fps, cause))),
    };
    if mentions.is_empty() {
        return Ok(Err(unstated(Kind::Fps, source)));
    }
    let targets = unique_targets(mentions.iter().map(|(t, _)| t.clone()));
    Ok(Ok((targets, source.clone())))
}

struct Asked {
    orientation: Expected<&'static str>,
    pipeline: Expected<&'static str>,
    fps: Expected<Vec<Target>>,
}

fn spec_platform(ctx: &Context, proof: &Proof<'_>) -> Result<Asked, ScoreError> {
    let spec = spec_text_of(proof)?;
    let read = match &spec {
        Ok((text, _)) => read_spec_platform(text)?,
        Err(_) => SpecPlatform::default(),
    };
    Ok(Asked {
        orientation: expectation_of(
            Kind::Orientation,
            ctx.expect.orientation,
            &spec,
            &read.orientation,
        ),
        pipeline: expectation_of(Kind::Pipeline, ctx.expect.pipeline, &spec, &read.pipeline),
        fps: fps_expectation_of(ctx.expect.fps.as_ref(), proof, &spec, &read.fps)?,
    })
}

/// `ORIENTATION_LABEL`.
#[must_use]
pub fn orientation_label(value: &str) -> Option<&'static str> {
    match value {
        "portrait" => Some("portrait"),
        "landscape" => Some("landscape"),
        "any" => Some("portrait and landscape"),
        "none" => Some("no orientation"),
        _ => None,
    }
}

/// `PIPELINE_LABEL`.
#[must_use]
pub fn pipeline_label(value: &str) -> Option<&'static str> {
    match value {
        "urp" => Some("URP"),
        "hdrp" => Some("HDRP"),
        "built-in" => Some("the built-in pipeline"),
        _ => None,
    }
}

fn fps_text(t: &Target) -> JsString {
    let sign = match t.comparator {
        "min" => "≥",
        "max" => "≤",
        _ => "=",
    };
    js![sign, " ", t.value, " fps"]
}

// -1 and 0 hand the frame rate back to the platform's default: they answer no target.
fn answers_fps(t: &Target, v: f64) -> bool {
    v > 0.0
        && match t.comparator {
            "min" => v >= t.value,
            "max" => v <= t.value,
            _ => v == t.value,
        }
}

fn orientation_check(project: &Orientation, expected: &Expected<&'static str>) -> Check {
    let (value, source) = match expected {
        Ok(asked) => asked,
        Err(cause) => return unmeasured(js!["orientation: ", cause]),
    };
    let Some(have) = project.value else {
        let why = project.why.as_deref().unwrap_or("undefined");
        return unmeasured(js!["orientation: ", why]);
    };
    let label = |v| orientation_label(v).unwrap_or("undefined");
    let detail = project.detail.as_deref().unwrap_or("undefined");
    let shown = js![label(have), " (", detail, ")"];
    let want = js![label(value), " (", source, ")"];
    if have == *value {
        pass(js!["orientation ", shown, ", as the spec asks: ", want])
    } else {
        fail(js!["orientation ", shown, "; the spec asks for ", want])
    }
}

fn frame_rate_checks(assignments: &[FrameRate], expected: &Expected<Vec<Target>>) -> Vec<Check> {
    let (targets, source) = match expected {
        Ok(asked) => asked,
        Err(cause) => return vec![unmeasured(js!["frame rate: ", cause])],
    };
    let literal: Vec<(&FrameRate, f64)> = assignments
        .iter()
        .filter_map(|a| a.value.map(|v| (a, v)))
        .collect();
    let set: Vec<JsString> = literal
        .iter()
        .map(|(a, v)| js![v, " (", a.file, ")"])
        .collect();
    let set = join(&set, ", ");
    let opaque: Vec<JsString> = assignments
        .iter()
        .filter(|a| a.value.is_none())
        .map(|a| js!["`", a.expr, "` (", a.file, ")"])
        .collect();
    targets
        .iter()
        .map(|t| {
            let want = js!["the spec's ", fps_text(t), " (", source, ")"];
            if assignments.is_empty() {
                return fail(js![
                    "no game code sets Application.targetFrameRate, so ",
                    want,
                    " is left to the platform's default"
                ]);
            }
            if literal.iter().any(|(_, v)| answers_fps(t, *v)) {
                return pass(js![
                    "game code sets Application.targetFrameRate to ",
                    set,
                    ", which answers ",
                    want
                ]);
            }
            if !opaque.is_empty() {
                return unmeasured(js![
                    "frame rate: Application.targetFrameRate is set from ",
                    join(&opaque, ", "),
                    ", which this scorecard cannot evaluate, against ",
                    want
                ]);
            }
            fail(js![
                "game code sets Application.targetFrameRate to ",
                set,
                ", which does not answer ",
                want
            ])
        })
        .collect()
}

/// Whether the project renders through a scriptable pipeline: an asset on Graphics or on any
/// quality level.
fn pipeline_assets(s: &Settings) -> (bool, JsString) {
    let levels = if s.quality_found {
        js![
            s.quality_with_pipeline,
            " of ",
            s.quality_levels,
            " quality levels"
        ]
    } else {
        js!["QualitySettings.asset not found"]
    };
    let graphics = if s.graphics_pipeline {
        "on Graphics"
    } else {
        "not on Graphics"
    };
    (
        s.graphics_pipeline || s.quality_with_pipeline > 0,
        js![graphics, ", ", levels],
    )
}

fn pipeline_package(name: &str) -> &'static str {
    RENDER_PIPELINE_PACKAGES
        .iter()
        .find(|(n, _)| *n == name)
        .map_or("undefined", |(_, id)| id)
}

fn pipeline_check(s: &Settings, packages: &Packages, expected: &Expected<&'static str>) -> Check {
    let (value, source) = match expected {
        Ok(asked) => asked,
        Err(cause) => return unmeasured(js!["render pipeline: ", cause]),
    };
    if !s.graphics_found {
        return unmeasured("render pipeline: ProjectSettings/GraphicsSettings.asset not found");
    }
    let want = js![
        pipeline_label(value).unwrap_or("undefined"),
        " (",
        source,
        ")"
    ];
    let (in_use, at) = pipeline_assets(s);
    if *value == "built-in" {
        return if in_use {
            fail(js![
                "a render pipeline asset is assigned (",
                at,
                "); the spec asks for ",
                want
            ])
        } else {
            pass(js![
                "no render pipeline asset is assigned on Graphics or any quality level, so the project renders with the built-in pipeline, as the spec asks: ",
                want
            ])
        };
    }
    if !in_use {
        return fail(js![
            "no render pipeline asset is assigned on Graphics or any quality level (the built-in pipeline); the spec asks for ",
            want
        ]);
    }
    if !packages.manifest_found {
        return unmeasured("render pipeline: Packages/manifest.json not found");
    }
    let package = pipeline_package(value);
    let other = if *value == "urp" { "hdrp" } else { "urp" };
    if !packages.render_pipelines.contains(value) {
        return fail(js![
            package,
            " is not in Packages/manifest.json; the spec asks for ",
            want
        ]);
    }
    if packages.render_pipelines.contains(&other) {
        return unmeasured(js![
            "render pipeline: both ",
            package,
            " and ",
            pipeline_package(other),
            " are in Packages/manifest.json, so which one the assigned asset belongs to cannot be told"
        ]);
    }
    pass(js![
        package,
        " is in Packages/manifest.json and a render pipeline asset is assigned (",
        at,
        "), as the spec asks: ",
        want
    ])
}

/// Criterion G: the project held to its own spec's platform.
pub fn criterion_g(ctx: &Context, proof: &Proof<'_>) -> Result<Item, ScoreError> {
    let project = match scanned(ctx) {
        Ok(p) => p,
        Err(cause) => return Ok(closed("G", cause.as_str())),
    };
    let s = &project.settings;
    let (code, packages) = (&project.code, &project.packages);
    let spec = spec_platform(ctx, proof)?;
    let mut checks = Vec::new();
    if !s.found {
        checks.push(unmeasured(
            "ProjectSettings/ProjectSettings.asset not found",
        ));
    } else {
        checks.push(orientation_check(&s.orientation, &spec.orientation));
        let named = |ok: bool, yes: &str, no: &str| holds(ok, if ok { yes } else { no });
        checks.push(named(
            s.product_name,
            "product name set",
            "product name not set",
        ));
        checks.push(named(
            s.company_name,
            "company name set",
            "company name not set (empty or DefaultCompany)",
        ));
        checks.push(named(s.bundle_id, "bundle id set", "no bundle id set"));
    }
    checks.extend(frame_rate_checks(&code.target_frame_rates, &spec.fps));
    checks.push(pipeline_check(s, packages, &spec.pipeline));
    // A project on a scriptable pipeline assigns its asset everywhere.
    if s.graphics_found && pipeline_assets(s).0 {
        checks.push(if s.graphics_pipeline {
            pass("a render pipeline asset is assigned on Graphics")
        } else {
            fail(
                "no render pipeline asset is assigned on Graphics, though a quality level assigns one",
            )
        });
        if !s.quality_found {
            checks.push(unmeasured(
                "ProjectSettings/QualitySettings.asset not found",
            ));
        } else {
            checks.push(
                if s.quality_levels > 0 && s.quality_with_pipeline == s.quality_levels {
                    pass(js![
                        "all ",
                        s.quality_levels,
                        " quality levels assign a render pipeline asset"
                    ])
                } else {
                    fail(js![
                        s.quality_with_pipeline,
                        " of ",
                        s.quality_levels,
                        " quality levels assign a render pipeline asset"
                    ])
                },
            );
        }
    }
    let orientation = if s.found {
        let mut out = Object::new();
        out.insert(
            "code",
            s.orientation_code.map_or(Value::Null, Value::Number),
        );
        out.insert(
            "value",
            s.orientation.value.map_or(Value::Null, Value::from),
        );
        Value::Object(out)
    } else {
        Value::Null
    };
    let word = |e: &Expected<&'static str>| {
        e.as_ref()
            .map_or(Value::Null, |(value, _)| Value::from(*value))
    };
    let mut expected = Object::new();
    expected.insert("orientation", word(&spec.orientation));
    expected.insert(
        "fps",
        spec.fps.as_ref().map_or(Value::Null, |(targets, _)| {
            Value::Array(targets.iter().map(Target::json).collect())
        }),
    );
    expected.insert("pipeline", word(&spec.pipeline));
    let facts = measured(vec![
        ("orientation", orientation),
        (
            "targetFrameRates",
            Value::Array(
                code.target_frame_rates
                    .iter()
                    .map(FrameRate::json)
                    .collect(),
            ),
        ),
        (
            "renderPipelinePackages",
            Value::Array(
                packages
                    .render_pipelines
                    .iter()
                    .map(|p| Value::from(*p))
                    .collect(),
            ),
        ),
        (
            "pipelineAssetOnGraphics",
            if s.graphics_found {
                Value::Bool(s.graphics_pipeline)
            } else {
                Value::Null
            },
        ),
        (
            "qualityLevelsWithPipelineAsset",
            if s.quality_found {
                Value::String(js![s.quality_with_pipeline, " of ", s.quality_levels])
            } else {
                Value::Null
            },
        ),
        ("expected", Value::Object(expected)),
    ]);
    Ok(made("G", checks).with(Vec::new(), facts))
}

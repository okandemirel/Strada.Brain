//! The post-ladder coverage audit and the closure resolver.

use std::collections::HashSet;

use sb_acceptance::campaign::requirement_identity::{
    GddRevision, ReconcileInput, decode_identities, decode_requirement, identify_requirements,
    requirement_text,
};
use sb_js::json::{Value, parse_js};
use sb_js::{JsError, JsString, trim_units};
use sb_log::{Meta, get_logger_safe};
use sb_values::campaign::campaign_planner::{balanced_json_objects, extract_json_object};
use sha2::{Digest, Sha256};

use super::super::gdd_window::{GDD_AUDIT_FULL_CHARS, window_gdd};
use super::super::ladder::CampaignPlanner;
use super::super::prompts::{
    COVERAGE_SYSTEM, MAX_AUDIT_REQUIREMENTS, parse_coverage_resolution, parse_coverage_result,
};
use super::evidence::{
    EvidenceBearingMilestone, closing_fact, milestone_evidence, quotable_facts_of, quote_is_about,
    trimmed,
};
use crate::Error;
use crate::re::{Rx, js_regex};
use crate::units::{index_of, js, lossy, sl};

/// One verdict: delivered, and the evidence quoted for it.
type Verdict = (bool, Option<JsString>);

/// How many requirements one resolver call judges.
pub const COVERAGE_ASK_WINDOW: usize = 30;

/// One milestone of the ladder, as the audit and the resolver read it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoverageMilestone {
    pub title: JsString,
    pub result_excerpt: Option<JsString>,
    pub evidence: EvidenceBearingMilestone,
    pub coverage_gap: Option<JsString>,
    pub coverage_closed: Option<bool>,
    pub coverage_closed_revision: Option<String>,
}

/// How the audit stamps the requirements it names with their identities.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CoverageIdentityOptions {
    /// The approved document's sha256; defaults to a hash of the text audited.
    pub gdd_sha256: Option<String>,
    /// That document's revision number.
    pub gdd_revision: Option<f64>,
    /// The project revision this audit is reading. Absent: nothing binds a closure, so nothing
    /// carries evidence.
    pub tree_revision: Option<String>,
}

/// What the closure resolver needs beyond the requirements themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoverageResolutionOptions {
    /// The project revision the requirements are being judged against.
    pub revision: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoverageGaps {
    pub closed: Vec<JsString>,
    pub open: Vec<JsString>,
    pub unasked: Vec<JsString>,
}

js_regex!(WHITESPACE_RE, r"\s+", "g");
js_regex!(FENCE_OPEN_RE, r"^```(?:json)?\s*", "i");
js_regex!(FENCE_CLOSE_RE, r"```$", "");
js_regex!(MILESTONES_KEY_RE, r#""milestones"\s*:"#, "");

/// Is this reply the ladder JSON echoed back rather than an instruction?
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn looks_like_json_echo(text: &[u16]) -> Result<bool, JsError> {
    let text = FENCE_OPEN_RE.sub(trim_units(text), "")?;
    let text = FENCE_CLOSE_RE.sub(&text, "")?;
    let trimmed = trim_units(&text);
    let opens = |c: u8| trimmed.first() == Some(&u16::from(c));
    if !opens(b'{') && !opens(b'[') {
        return Ok(false);
    }
    let objects = balanced_json_objects(&js(trimmed.to_vec()));
    let Some(first) = objects.first() else {
        return Ok(opens(b'['));
    };
    // A whole reply that is one object, or that carries the ladder's own shape.
    Ok(first.len() as f64 >= trimmed.len() as f64 * 0.8 || MILESTONES_KEY_RE.test(trimmed)?)
}

fn summary(milestones: &[CoverageMilestone]) -> JsString {
    let mut out = JsString::new();
    for (i, m) in milestones.iter().enumerate() {
        if i > 0 {
            out.push_str("\n");
        }
        out.push_str(&format!("{}. ", i + 1));
        out.push(&m.title);
        out.push(&milestone_evidence(&m.evidence, m.result_excerpt.as_ref()));
    }
    out
}

fn flat(text: &[u16]) -> Result<Vec<u16>, JsError> {
    Ok(trimmed(&WHITESPACE_RE.sub(text, " ")?))
}

fn document(gdd_text: &JsString, ladder: &JsString) -> JsString {
    let mut out = JsString::from("<gdd>\n");
    out.push(&window_gdd(gdd_text, Some(GDD_AUDIT_FULL_CHARS)));
    out.push_str("\n</gdd>\n\n<completed-ladder>\n");
    out.push(ladder);
    out.push_str("\n</completed-ladder>\n\n");
    out
}

impl CampaignPlanner {
    /// Post-ladder coverage audit: the GDD-scheduled items no milestone delivered, each stamped
    /// with its identity; empty when coverage holds.
    ///
    /// # Errors
    ///
    /// No provider, a provider outage, or a reply that cannot be read after one more ask. The
    /// caller decides that a failed audit must not wedge delivery.
    pub async fn audit_coverage(
        &self,
        gdd_text: &JsString,
        milestones: &[CoverageMilestone],
        options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        let Some(provider) = self.provider() else {
            return Err(Error::new("coverage audit requires an LLM provider"));
        };
        let mut user_message = document(gdd_text, &summary(milestones));
        user_message.push_str("List the concrete items the GDD schedules (rules, entities, levels, screens, systems, assets) that the EVIDENCE above does not show implemented and shipped. Respond ONLY with JSON: {\"missing\": [\"<item>: <one-line what is missing>\", ...]} — an empty array when every scheduled item has evidence behind it.");

        // Retry the shape, not the judgement.
        let mut response = self
            .ask(provider.clone(), COVERAGE_SYSTEM, &user_message, None)
            .await?;
        let mut json_text = extract_json_object(&response.text);
        let try_parse = |text: &Option<JsString>| text.as_ref().and_then(|t| parse_js(t).ok());
        let mut parsed_once = try_parse(&json_text);
        if parsed_once.is_none() {
            let mut meta = Meta::new();
            meta.insert("replyLength", Value::Number(response.text.len() as f64));
            let _ = get_logger_safe().warn(
                "Coverage audit reply was not usable JSON — asking once more",
                Some(meta),
            );
            let mut again = user_message.clone();
            again.push_str("\n\nYour previous reply was not valid JSON. Reply with the JSON object ALONE — no prose, no code fence: {\"missing\": [...]}.");
            response = self.ask(provider, COVERAGE_SYSTEM, &again, None).await?;
            json_text = extract_json_object(&response.text);
            parsed_once = try_parse(&json_text);
        }
        if json_text.is_none() {
            return Err(Error::new("coverage audit returned no JSON object"));
        }
        let Some(parsed) = parsed_once else {
            return Err(Error::new("coverage audit returned malformed JSON"));
        };
        if let Ok(validated) = parse_coverage_result(parsed.clone()) {
            let missing: Vec<JsString> = validated
                .get("missing")
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .filter_map(|x| x.as_str().cloned())
                .collect();
            return identify_missing(&missing, gdd_text, milestones, options);
        }
        // Clamp instead of reject: the worse the build, the longer this list.
        if let Some(raw) = parsed.get("missing").and_then(Value::as_array) {
            let clamped: Vec<JsString> = raw
                .iter()
                .filter_map(Value::as_str)
                .filter(|x| !trim_units(x.units()).is_empty())
                .take(MAX_AUDIT_REQUIREMENTS)
                .map(|x| x.slice(0, Some(300)))
                .collect();
            if !clamped.is_empty() || raw.is_empty() {
                let mut meta = Meta::new();
                meta.insert("rawCount", Value::Number(raw.len() as f64));
                meta.insert("kept", Value::Number(clamped.len() as f64));
                let _ = get_logger_safe()
                    .warn("Coverage audit output clamped to schema bounds", Some(meta));
                return identify_missing(&clamped, gdd_text, milestones, options);
            }
        }
        Err(Error::new("coverage audit output failed schema validation"))
    }

    /// Of these named requirements, which the ladder's evidence now shows delivered and which it
    /// still does not. The default is open.
    ///
    /// # Errors
    ///
    /// No provider, a provider outage, or a reply that does not validate. The caller decides
    /// what an unrun audit means.
    pub async fn resolve_coverage_gaps(
        &self,
        gdd_text: &JsString,
        requirements: &[JsString],
        milestones: &[CoverageMilestone],
        options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        if requirements.is_empty() {
            return Ok(CoverageGaps::default());
        }
        let Some(provider) = self.provider() else {
            return Err(Error::new("coverage resolution requires an LLM provider"));
        };
        let asked = requirements
            .get(..requirements.len().min(COVERAGE_ASK_WINDOW))
            .unwrap_or_default();
        // The text, not the id tail.
        let asked_texts = asked
            .iter()
            .map(requirement_text)
            .collect::<Result<Vec<_>, _>>()?;
        let ladder = summary(milestones);
        let mut list = JsString::new();
        for (i, r) in asked_texts.iter().enumerate() {
            if i > 0 {
                list.push_str("\n");
            }
            list.push_str(&format!("{}. ", i + 1));
            list.push(&r.slice(0, Some(300)));
        }
        let mut user_message = document(gdd_text, &ladder);
        user_message.push_str("<requirements>\n");
        user_message.push(&list);
        user_message.push_str(concat!(
            "\n</requirements>\n\n",
            "For EACH numbered requirement, say whether the evidence above shows it implemented and shipped. ",
            "Respond ONLY with JSON: {\"verdicts\": [{\"id\": <number>, \"delivered\": true|false, \"evidence\": \"<the evidence line that shows it, when delivered>\"}, ...]}. ",
            "ONE verdict per id. When you answer delivered:true, copy VERBATIM — at least twelve characters — from one of the MEASURED lines of <completed-ladder>: ",
            "the lines beginning \"landed:\", \"shipped tree:\", \"document numbers:\", or a \"suite:\" line marked (unfiltered). ",
            "A \"status:\" line says how a sprint ended and nothing about this requirement; it closes nothing. ",
            "A paraphrase, a milestone title, a worker's own \"report:\" sentence, a plan or a promise is not evidence and closes nothing, and a requirement you cannot judge is delivered:false.",
        ));
        let response = self
            .ask(provider, COVERAGE_SYSTEM, &user_message, None)
            .await?;
        let parsed = balanced_json_objects(&response.text)
            .iter()
            .filter_map(|candidate| parse_js(candidate).ok())
            .find(|maybe| {
                maybe
                    .as_object()
                    .is_some_and(|o| o.get("verdicts").is_some())
            })
            .unwrap_or(Value::Undefined);
        let Ok(verdicts) = parse_coverage_resolution(parsed) else {
            return Err(Error::new(
                "coverage resolution output failed schema validation",
            ));
        };

        // Evidence that exists, or the requirement stays open. Case is part of the quote;
        // whitespace is not. Only the lines that say something about content are the record.
        let facts_as_shown = quotable_facts_of(milestones.iter().map(|m| &m.evidence))?;
        let mut joined = JsString::new();
        for (i, fact) in facts_as_shown.iter().enumerate() {
            if i > 0 {
                joined.push_str("\n");
            }
            joined.push(fact);
        }
        let record = flat(joined.units())?;
        let mut by_id: Vec<(f64, Vec<Verdict>)> = Vec::new();
        for v in verdicts
            .get("verdicts")
            .and_then(Value::as_array)
            .unwrap_or_default()
        {
            let id = v.get("id").and_then(Value::as_number).unwrap_or_default();
            let verdict = (
                v.get("delivered") == Some(&Value::Bool(true)),
                v.get("evidence").and_then(Value::as_str).cloned(),
            );
            match by_id.iter_mut().find(|(known, _)| *known == id) {
                Some((_, all)) => all.push(verdict),
                None => by_id.push((id, vec![verdict])),
            }
        }
        // And about this requirement: a verbatim quote of a measured line is necessary, not
        // sufficient.
        let facts = facts_as_shown
            .iter()
            .map(|f| Ok(js(flat(f.units())?)))
            .collect::<Result<Vec<JsString>, JsError>>()?;
        let mut closed_ids: HashSet<usize> = HashSet::new();
        for (id, list) in &by_id {
            let [(true, evidence)] = list.as_slice() else {
                continue;
            };
            let quote = flat(evidence.as_ref().map_or(&[], JsString::units))?;
            if quote.len() < 12 || index_of(&record, &quote, 0).is_none() {
                continue;
            }
            let id = *id as usize;
            let Some(requirement) = id.checked_sub(1).and_then(|i| asked_texts.get(i)) else {
                continue;
            };
            let Some(fact) = facts
                .iter()
                .find(|f| index_of(f.units(), &quote, 0).is_some())
            else {
                continue;
            };
            if quote_is_about(&requirement.to_string_lossy(), &fact.to_string_lossy())? {
                closed_ids.insert(id);
            }
        }
        // Inherited evidence, and only on the tree it was measured on.
        let revision_now = options.and_then(|o| o.revision.clone()).unwrap_or_default();
        for (i, (raw, text)) in asked.iter().zip(&asked_texts).enumerate() {
            if closed_ids.contains(&(i + 1)) {
                continue;
            }
            let Some(identity) = decode_requirement(raw)?.identity else {
                continue;
            };
            if identity.evidence_carried != Some(true) {
                continue;
            }
            let carried_at = identity.carried_at_revision.clone().unwrap_or_default();
            if carried_at.is_empty() || revision_now.is_empty() || carried_at != revision_now {
                let mut meta = Meta::new();
                meta.insert("id", identity.id.as_str());
                meta.insert("lineage", identity.lineage.as_str());
                meta.insert(
                    "carriedAt",
                    if carried_at.is_empty() {
                        "(no revision recorded)"
                    } else {
                        carried_at.as_str()
                    },
                );
                meta.insert(
                    "revision",
                    if revision_now.is_empty() {
                        "(none supplied)"
                    } else {
                        revision_now.as_str()
                    },
                );
                let _ = get_logger_safe().info(
                    "Carried evidence was measured on another tree — the requirement is judged on this one",
                    Some(meta),
                );
                continue;
            }
            let Some(fact) = closing_fact(text, &facts)? else {
                continue;
            };
            closed_ids.insert(i + 1);
            let mut meta = Meta::new();
            meta.insert("id", identity.id.as_str());
            meta.insert("lineage", identity.lineage.as_str());
            meta.insert(
                "supersedes",
                identity.supersedes.clone().unwrap_or_default().join(","),
            );
            meta.insert("revision", revision_now.as_str());
            meta.insert("fact", js(sl(fact.units(), 0, 160).to_vec()));
            let _ = get_logger_safe().info(
                "Requirement closed on a cosmetic rewording's inherited evidence",
                Some(meta),
            );
        }
        let mut gaps = CoverageGaps {
            // Anything past the ask is unasked, not open.
            unasked: requirements.get(asked.len()..).unwrap_or_default().to_vec(),
            ..CoverageGaps::default()
        };
        // The encoded requirement goes back, so the identity survives the round trip.
        for (i, req) in asked.iter().enumerate() {
            if closed_ids.contains(&(i + 1)) {
                gaps.closed.push(req.clone());
            } else {
                gaps.open.push(req.clone());
            }
        }
        Ok(gaps)
    }
}

/// Give the audit's list its identities, reconciled against what the campaign already holds.
fn identify_missing(
    missing: &[JsString],
    gdd_text: &JsString,
    milestones: &[CoverageMilestone],
    options: &CoverageIdentityOptions,
) -> Result<Vec<JsString>, Error> {
    let held: Vec<JsString> = milestones
        .iter()
        .filter_map(|m| m.coverage_gap.clone())
        .filter(|g| !g.is_empty())
        .collect();
    let previous = decode_identities(&held)?;
    let tree_revision = options.tree_revision.clone().unwrap_or_default();
    let mut proven = HashSet::new();
    for m in milestones {
        let (Some(true), Some(gap)) = (m.coverage_closed, &m.coverage_gap) else {
            continue;
        };
        if tree_revision.is_empty()
            || m.coverage_closed_revision.as_deref() != Some(tree_revision.as_str())
        {
            continue;
        }
        if let Some(identity) = decode_requirement(gap)?.identity {
            proven.insert(identity.id);
        }
    }
    let sha256 = options.gdd_sha256.clone().unwrap_or_else(|| {
        Sha256::digest(lossy(gdd_text.units()).as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    });
    let identified = identify_requirements(&ReconcileInput {
        previous,
        texts: missing.to_vec(),
        gdd: Some(GddRevision {
            sha256: Some(sha256),
            revision: options.gdd_revision,
        }),
        proven,
        proven_at_revision: (!tree_revision.is_empty()).then_some(tree_revision),
    })?;
    Ok(identified.encoded)
}

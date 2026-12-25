//! Rows that quote the document: the add-only model pass and a reviewer's quotes.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Value, parse_js};
use sb_js::{JsError, JsString};
use sb_rt::start;
use sb_values::campaign::campaign_planner::{balanced_json_objects, split_gdd_sections};

use super::assemble::{Item, to_row};
use super::classify::classify;
use super::document::{SectionRecord, read_document, section_at, verbatim};
use super::extract::Candidate;
use super::extract::claims::{FoldedText, fold_whitespace, locate};
use super::quantity::single_bounds;
use super::text::{collapse_space, index_of, js, lossy, slice, trim, units};
use super::{ADD_ONLY_MIN_OVERLAP, ADD_ONLY_MIN_QUOTE_CHARS, ADD_ONLY_ROWS_PER_CHUNK};
use crate::campaign::requirement_identity::{
    GddRevision, Identified, ReconcileInput, content_fingerprint, content_tokens,
    decode_identities, identify_requirements,
};
use crate::campaign::scope_types::{RequirementRow, RequirementSource};

/// One model call: system and user text in, the reply's text out (`CampaignPlanner.complete`).
pub type CompleteText =
    Rc<dyn Fn(&str, JsString) -> LocalFuture<'static, Result<JsString, AppError>>>;

#[derive(Clone, Debug, PartialEq)]
pub struct AddOnlyRejection {
    pub quote: JsString,
    pub reason: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AddOnlyResult {
    /// The rows passed in, unchanged and in order, then the accepted additions.
    pub rows: Vec<RequirementRow>,
    pub added: Vec<RequirementRow>,
    pub rejected: Vec<AddOnlyRejection>,
    pub calls: usize,
    pub failed_calls: usize,
}

#[derive(Clone, Debug, Default)]
pub struct AddOnlyOptions {
    pub gdd_sha256: String,
    pub gdd_revision: f64,
    pub chunk_chars: Option<f64>,
    pub max_chunks: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct RowsFromQuotesOptions {
    pub gdd_sha256: String,
    pub gdd_revision: f64,
    pub source: RequirementSource,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuotedRows {
    pub added: Vec<RequirementRow>,
    pub rejected: Vec<AddOnlyRejection>,
}

fn add_only_system() -> String {
    format!(
        r#"You check ONE section of a game design document for requirements a code reader missed.
You see the section and the rows already read from it. Name only rules the finished game must obey that no listed row states: behaviour, numbers, screens, inputs, outcomes. Not marketing, business goals or team process.
Every item must QUOTE the document verbatim — the exact words, at least 20 characters, copied from the section — and say in one line what the game must do. A paraphrase is discarded.
At most {ADD_ONLY_ROWS_PER_CHUNK} items. Respond ONLY with JSON: {{"rows":[{{"requirement":"<one line>","quote":"<the document's exact words>"}}]}} — an empty array when nothing is missing."#
    )
}

struct Proposal {
    quote: Option<JsString>,
    requirement: Option<JsString>,
}

fn parse_proposals(reply: &JsString) -> Vec<Proposal> {
    for candidate in balanced_json_objects(reply).into_iter().rev() {
        let Ok(parsed) = parse_js(&candidate) else {
            continue;
        };
        let Some(rows) = parsed.get("rows").and_then(Value::as_array) else {
            continue;
        };
        let text = |row: &Value, key: &str| row.get(key).and_then(Value::as_str).cloned();
        return rows
            .iter()
            .filter(|r| matches!(r, Value::Object(_) | Value::Array(_)))
            .map(|r| Proposal {
                quote: text(r, "quote"),
                requirement: text(r, "requirement"),
            })
            .collect();
    }
    Vec::new()
}

struct Accepted<'a> {
    candidate: Candidate,
    section: &'a SectionRecord,
}

fn fingerprint(text: &[u16]) -> Result<String, JsError> {
    content_fingerprint(&lossy(text))
}

fn folded_quote(quote: &[u16]) -> Vec<u16> {
    let collapsed = collapse_space(quote);
    trim(&collapsed).to_vec()
}

fn accept(
    text: Vec<u16>,
    span: (usize, usize),
    section: &SectionRecord,
) -> Result<Accepted<'_>, JsError> {
    let bounds = single_bounds(&text)?;
    Ok(Accepted {
        candidate: Candidate {
            bounds,
            ..Candidate::plain(text, span.0, span.1)
        },
        section,
    })
}

fn identify(
    rows: &[RequirementRow],
    accepted: &[Accepted<'_>],
    gdd_sha256: &str,
    gdd_revision: f64,
) -> Result<Identified, JsError> {
    let previous: Vec<JsString> = rows.iter().map(|r| r.encoded.clone()).collect();
    let mut texts: Vec<JsString> = rows.iter().map(|r| r.text.clone()).collect();
    texts.extend(accepted.iter().map(|a| js(&a.candidate.text)));
    identify_requirements(&ReconcileInput {
        previous: decode_identities(&previous)?,
        texts,
        gdd: Some(GddRevision {
            sha256: Some(gdd_sha256.to_owned()),
            revision: Some(gdd_revision),
        }),
        ..ReconcileInput::default()
    })
}

fn span_inside(spans: &[(f64, f64, String)], span: (usize, usize)) -> Option<&str> {
    spans
        .iter()
        .find(|s| span.0 as f64 >= s.0 && span.1 as f64 <= s.1)
        .map(|s| s.2.as_str())
}

/// One model pass that may only add rows. A proposal is accepted only when its quote is in the
/// approved text verbatim, the proposed requirement is about that quote, and it is not a row
/// already read. A failed call costs nothing but its own additions. The arguments are owned, so
/// that a caller can `start` the future.
pub async fn propose_rows_add_only(
    gdd_text: JsString,
    ask: CompleteText,
    rows: Vec<RequirementRow>,
    options: AddOnlyOptions,
) -> Result<AddOnlyResult, JsError> {
    let doc = read_document(gdd_text.units())?;
    let fold: FoldedText = fold_whitespace(&doc.text);
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    let mut known = HashSet::new();
    for row in &rows {
        known.insert(fingerprint(row.text.units())?);
    }
    let mut spans: Vec<(f64, f64, String)> = rows
        .iter()
        .map(|r| (r.span.start, r.span.end, String::new()))
        .collect();
    let mut calls = 0;
    let mut failed_calls = 0;
    let system = add_only_system();

    let chunks = split_gdd_sections(&js(&doc.text), options.chunk_chars, options.max_chunks)?;
    for chunk in chunks {
        let chunk_text = collapse_space(chunk.text.units());
        let already: Vec<Vec<u16>> = rows
            .iter()
            .filter(|r| index_of(&chunk_text, r.text.units()).is_some())
            .map(|r| {
                let mut line = units("- ");
                line.extend_from_slice(r.text.units());
                line
            })
            .collect();
        let already = already.join(&u16::from(b'\n'));
        let already = slice(&already, 0, 8_000);
        let heading: Vec<u16> = chunk
            .heading
            .units()
            .iter()
            .map(|&u| {
                if u == u16::from(b'"') {
                    u16::from(b'\'')
                } else {
                    u
                }
            })
            .collect();
        let mut user = units("<section heading=\"");
        user.extend(heading);
        user.extend(units("\">\n"));
        user.extend_from_slice(chunk.text.units());
        user.extend(units("\n</section>\n\n<rows-already-read>\n"));
        if already.is_empty() {
            user.extend(units("(none)"));
        } else {
            user.extend_from_slice(already);
        }
        user.extend(units("\n</rows-already-read>"));
        calls += 1;
        let Ok(reply) = start(ask(&system, JsString::from_units(user))).await else {
            failed_calls += 1;
            continue;
        };
        let mut taken_here = 0;
        for proposal in parse_proposals(&reply) {
            let quote = proposal.quote.map(JsString::into_units).unwrap_or_default();
            let mut reject = |reason: JsString| {
                rejected.push(AddOnlyRejection {
                    quote: js(slice(&quote, 0, 200)),
                    reason,
                });
            };
            let said = |reason: &str| js(&units(reason));
            if taken_here >= ADD_ONLY_ROWS_PER_CHUNK {
                reject(said(&format!(
                    "over the cap of {ADD_ONLY_ROWS_PER_CHUNK} rows per section"
                )));
                continue;
            }
            let folded = folded_quote(&quote);
            if folded.len() < ADD_ONLY_MIN_QUOTE_CHARS {
                reject(said(&format!(
                    "quote too short (under {ADD_ONLY_MIN_QUOTE_CHARS} characters)"
                )));
                continue;
            }
            let Some(span) = locate(&fold, &folded) else {
                reject(said("quote is not verbatim in the approved GDD"));
                continue;
            };
            let section = section_at(&doc, span.0);
            if section.apparatus {
                let mut reason = units("quote sits in document apparatus (");
                reason.extend_from_slice(section.section.units());
                reason.push(u16::from(b')'));
                reject(js(&reason));
                continue;
            }
            let requirement = proposal
                .requirement
                .map(JsString::into_units)
                .filter(|r| !trim(r).is_empty())
                .unwrap_or_else(|| folded.clone());
            let asked: HashSet<String> =
                content_tokens(&lossy(&requirement))?.into_iter().collect();
            let quoted: HashSet<String> = content_tokens(&lossy(&folded))?.into_iter().collect();
            let shared = asked.intersection(&quoted).count();
            if asked.is_empty() || (shared as f64 / asked.len() as f64) < ADD_ONLY_MIN_OVERLAP {
                reject(said("the requirement is not about its quote"));
                continue;
            }
            let text = verbatim(&doc, span.0, span.1);
            let key = fingerprint(&text)?;
            if known.contains(&key) || span_inside(&spans, span).is_some() {
                reject(said("duplicate of an existing row"));
                continue;
            }
            known.insert(key);
            spans.push((span.0 as f64, span.1 as f64, String::new()));
            taken_here += 1;
            accepted.push(accept(text, span, section)?);
        }
    }

    if accepted.is_empty() {
        return Ok(AddOnlyResult {
            rows: rows.to_vec(),
            added: Vec::new(),
            rejected,
            calls,
            failed_calls,
        });
    }
    let identified = identify(&rows, &accepted, &options.gdd_sha256, options.gdd_revision)?;
    let mut added = Vec::new();
    for ((a, identity), encoded) in accepted
        .into_iter()
        .zip(identified.result.identities.into_iter().skip(rows.len()))
        .zip(identified.encoded.into_iter().skip(rows.len()))
    {
        let classified = classify(&doc, &a.candidate, a.section)?;
        added.push(to_row(
            &doc,
            Item {
                candidate: a.candidate,
                section: a.section,
                classified,
            },
            identity.id,
            encoded,
            RequirementSource::LlmAdded,
            &options.gdd_sha256,
            options.gdd_revision,
        ));
    }
    let mut all = rows.to_vec();
    all.extend(added.iter().cloned());
    Ok(AddOnlyResult {
        rows: all,
        added,
        rejected,
        calls,
        failed_calls,
    })
}

/// Rows for passages a reviewer names as unmet. The add-only pass's rules for a quote, without
/// its model call; a duplicate is named by the row it repeats. `rows` is not changed.
pub fn rows_from_quotes(
    gdd_text: &JsString,
    quotes: &[JsString],
    rows: &[RequirementRow],
    options: &RowsFromQuotesOptions,
) -> Result<QuotedRows, JsError> {
    const ANOTHER: &str = "another quote in this list";
    let doc = read_document(gdd_text.units())?;
    let fold = fold_whitespace(&doc.text);
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    let mut known: HashMap<String, String> = HashMap::new();
    for row in rows {
        known.insert(fingerprint(row.text.units())?, row.rid.clone());
    }
    let mut spans: Vec<(f64, f64, String)> = rows
        .iter()
        .map(|r| (r.span.start, r.span.end, r.rid.clone()))
        .collect();
    for quote in quotes {
        let folded = folded_quote(quote.units());
        let mut reject = |reason: JsString| {
            rejected.push(AddOnlyRejection {
                quote: js(slice(&folded, 0, 200)),
                reason,
            });
        };
        let said = |reason: &str| js(&units(reason));
        if folded.len() < ADD_ONLY_MIN_QUOTE_CHARS {
            reject(said(&format!(
                "quote too short (under {ADD_ONLY_MIN_QUOTE_CHARS} characters)"
            )));
            continue;
        }
        let Some(span) = locate(&fold, &folded) else {
            reject(said("quote is not verbatim in the approved GDD"));
            continue;
        };
        let section = section_at(&doc, span.0);
        if section.apparatus {
            let mut reason = units("quote sits in document apparatus (");
            reason.extend_from_slice(section.section.units());
            reason.push(u16::from(b')'));
            reject(js(&reason));
            continue;
        }
        let text = verbatim(&doc, span.0, span.1);
        let key = fingerprint(&text)?;
        let same = known
            .get(&key)
            .map(String::as_str)
            .or_else(|| span_inside(&spans, span));
        if let Some(same) = same {
            reject(said(&format!("duplicate of an existing row ({same})")));
            continue;
        }
        known.insert(key, ANOTHER.to_owned());
        spans.push((span.0 as f64, span.1 as f64, ANOTHER.to_owned()));
        accepted.push(accept(text, span, section)?);
    }
    if accepted.is_empty() {
        return Ok(QuotedRows {
            added: Vec::new(),
            rejected,
        });
    }
    let identified = identify(rows, &accepted, &options.gdd_sha256, options.gdd_revision)?;
    let mut taken: HashSet<String> = rows.iter().map(|r| r.rid.clone()).collect();
    let mut added = Vec::new();
    for ((a, identity), encoded) in accepted
        .into_iter()
        .zip(identified.result.identities.into_iter().skip(rows.len()))
        .zip(identified.encoded.into_iter().skip(rows.len()))
    {
        let rid = identity.id;
        // Results, budgets and waivers are keyed by rid: a second row under one id is damage.
        if taken.contains(&rid) {
            rejected.push(AddOnlyRejection {
                quote: js(slice(&a.candidate.text, 0, 200)),
                reason: js(&units(&format!(
                    "its identity is an existing row's ({rid})"
                ))),
            });
            continue;
        }
        taken.insert(rid.clone());
        let classified = classify(&doc, &a.candidate, a.section)?;
        added.push(to_row(
            &doc,
            Item {
                candidate: a.candidate,
                section: a.section,
                classified,
            },
            rid,
            encoded,
            options.source,
            &options.gdd_sha256,
            options.gdd_revision,
        ));
    }
    Ok(QuotedRows { added, rejected })
}

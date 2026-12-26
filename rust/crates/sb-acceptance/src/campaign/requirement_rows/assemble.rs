//! Extraction: candidates into rows, under the caps, with identities.

use std::collections::{HashMap, HashSet};

use sha2::{Digest, Sha256};

use sb_js::{JsError, JsString};

use super::classify::{Classified, classify, numbering_gaps_of};
use super::document::{Document, SectionRecord, line_number_at, read_document, section_at};
use super::extract::Candidate;
use super::extract::claims::{claim_rows, fold_whitespace};
use super::extract::labels::{label_runs, label_value_pairs, labelled_lines};
use super::extract::screens::screen_rows;
use super::extract::sentences::sentence_rows;
use super::quantity::single_bounds;
use super::text::{lossy, slice, trim};
use super::{DEFAULT_MAX_REQUIREMENT_ROWS, DEFAULT_ROWS_PER_SECTION};
use crate::campaign::requirement_identity::{
    GddRevision, ReconcileInput, content_fingerprint, decode_identities, identify_requirements,
};
use crate::campaign::scope_types::{
    NumberingGap, RequirementKind, RequirementLedger, RequirementOverflow, RequirementRow,
    RequirementSource, RequirementStatus, RowSpan,
};
use crate::campaign::types::Campaign;

#[derive(Clone, Debug, Default)]
pub struct ExtractOptions {
    pub gdd_sha256: String,
    pub gdd_revision: f64,
    /// `CAMPAIGN_MAX_REQUIREMENT_ROWS`.
    pub max_rows: Option<f64>,
    pub per_section: Option<f64>,
    /// Rows of an earlier revision: their identities carry over.
    pub previous: Vec<RequirementRow>,
    /// Row ids proven closed.
    pub proven: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedRequirements {
    pub rows: Vec<RequirementRow>,
    pub overflow: RequirementOverflow,
    pub numbering_gaps: Vec<NumberingGap>,
}

/// The approved GDD's requirement rows, deterministically. Rows past the caps are counted in
/// `overflow` and never dropped silently.
pub fn extract_requirement_rows(
    gdd_text: &JsString,
    options: &ExtractOptions,
) -> Result<ExtractedRequirements, JsError> {
    let doc = read_document(gdd_text.units())?;
    let fold = fold_whitespace(&doc.text);
    let mut consumed = HashSet::new();
    let mut labelled = label_runs(&doc, &mut consumed)?;
    labelled.extend(labelled_lines(&doc, &mut consumed)?);
    labelled.retain(|c| !section_at(&doc, c.start).apparatus);
    let pairs = label_value_pairs(&doc, &mut consumed)?;
    let claims = claim_rows(&doc, &fold)?;
    let mut loose = pairs;
    loose.extend(sentence_rows(&doc, &consumed)?);
    loose.extend(screen_rows(&doc)?);
    loose.retain(|c| {
        !claims
            .iter()
            .any(|claim| c.start < claim.end && c.end > claim.start)
    });

    let labels: Vec<Vec<u16>> = labelled.iter().filter_map(|c| c.label.clone()).collect();
    // A labelled rule keeps the bounds of the one quantity it states, and stays a rule.
    for candidate in &mut labelled {
        let skip = candidate.label.as_ref().map_or(0, Vec::len);
        let cells = slice(&candidate.text, skip, candidate.text.len());
        if let Some(bounds) = single_bounds(cells)? {
            candidate.bounds = Some(bounds);
        }
    }
    for candidate in &mut loose {
        if candidate.bounds.is_some() || candidate.kind == Some(RequirementKind::Screen) {
            continue;
        }
        candidate.bounds = single_bounds(&candidate.text)?;
    }

    let mut candidates = labelled;
    candidates.extend(claims);
    candidates.extend(loose);
    candidates.sort_by_key(|c| (c.start, c.end));
    // Duplicates collapse by content, and the labelled statement of a rule wins.
    let mut kept: Vec<Candidate> = Vec::new();
    let mut by_content: HashMap<String, usize> = HashMap::new();
    for candidate in candidates {
        let key = content_fingerprint(&lossy(&candidate.text))?;
        match by_content.get(&key) {
            None => {
                by_content.insert(key, kept.len());
                kept.push(candidate);
            }
            Some(&at) => {
                if candidate.label.is_some() && kept[at].label.is_none() {
                    kept[at] = candidate;
                }
            }
        }
    }

    let mut items = Vec::new();
    for candidate in kept {
        let section = section_at(&doc, candidate.start);
        let classified = classify(&doc, &candidate, section)?;
        items.push(Item {
            candidate,
            section,
            classified,
        });
    }
    let (kept, overflow) = apply_caps(
        items,
        options.max_rows.unwrap_or(DEFAULT_MAX_REQUIREMENT_ROWS),
        options.per_section.unwrap_or(DEFAULT_ROWS_PER_SECTION),
    );

    let previous: Vec<JsString> = options.previous.iter().map(|r| r.encoded.clone()).collect();
    let identified = identify_requirements(&ReconcileInput {
        previous: decode_identities(&previous)?,
        texts: kept
            .iter()
            .map(|item| JsString::from_units(item.candidate.text.clone()))
            .collect(),
        gdd: Some(GddRevision {
            sha256: Some(options.gdd_sha256.clone()),
            revision: Some(options.gdd_revision),
        }),
        proven: options.proven.clone(),
        ..ReconcileInput::default()
    })?;
    let rows = kept
        .into_iter()
        .zip(identified.result.identities)
        .zip(identified.encoded)
        .map(|((item, identity), encoded)| {
            to_row(
                &doc,
                item,
                identity.id,
                encoded,
                RequirementSource::Extracted,
                &options.gdd_sha256,
                options.gdd_revision,
            )
        })
        .collect();
    let labels: Vec<&[u16]> = labels.iter().map(Vec::as_slice).collect();
    Ok(ExtractedRequirements {
        rows,
        overflow,
        numbering_gaps: numbering_gaps_of(&doc, &labels)?,
    })
}

pub(super) struct Item<'a> {
    pub candidate: Candidate,
    pub section: &'a SectionRecord,
    pub classified: Classified,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn to_row(
    doc: &Document,
    item: Item<'_>,
    rid: String,
    encoded: JsString,
    source: RequirementSource,
    gdd_sha256: &str,
    gdd_revision: f64,
) -> RequirementRow {
    let Item {
        candidate,
        section,
        classified,
    } = item;
    RequirementRow {
        rid,
        encoded,
        label: candidate.label.map(JsString::from_units),
        text: JsString::from_units(candidate.text),
        section: section.section.clone(),
        section_path: Some(section.path.clone()),
        section_number: section.number.as_deref().map(JsString::from),
        line: line_number_at(doc, candidate.start) as f64,
        span: RowSpan {
            start: candidate.start as f64,
            end: candidate.end as f64,
        },
        kind: classified.kind,
        source,
        bounds: candidate.bounds,
        owner: None,
        ownership: Vec::new(),
        status: if classified.excluded_because.is_none() {
            RequirementStatus::Open
        } else {
            RequirementStatus::Excluded
        },
        excluded_because: classified.excluded_because,
        waiver: None,
        checks: Vec::new(),
        last: None,
        gdd_sha256: gdd_sha256.to_owned(),
        gdd_revision,
        stored: Default::default(),
    }
}

/// The caps. Labelled rules and claims are taken first, then every other row a test decides,
/// then aspiration and judgement rows; within a tier the document's order.
fn apply_caps<'a>(
    items: Vec<Item<'a>>,
    max_rows: f64,
    per_section: f64,
) -> (Vec<Item<'a>>, RequirementOverflow) {
    let tier = |item: &Item| match (
        item.classified.kind,
        &item.candidate.label,
        item.candidate.kind,
    ) {
        (RequirementKind::Aspiration | RequirementKind::Judgement, ..) => 3,
        (_, Some(_), _) | (_, _, Some(RequirementKind::Claim)) => 0,
        (_, _, Some(RequirementKind::Screen)) => 1,
        _ => 2,
    };
    let mut ranked: Vec<usize> = (0..items.len()).collect();
    ranked.sort_by_key(|&order| (tier(&items[order]), order));
    let mut per_section_count: HashMap<(String, JsString), usize> = HashMap::new();
    let mut kept_orders = HashSet::new();
    let mut dropped = Vec::new();
    for order in ranked {
        let section = items[order].section;
        let key = (
            section.number.clone().unwrap_or_default(),
            section.section.clone(),
        );
        let count = per_section_count.get(&key).copied().unwrap_or(0);
        if count as f64 >= per_section || kept_orders.len() as f64 >= max_rows {
            dropped.push(section);
            continue;
        }
        per_section_count.insert(key, count + 1);
        kept_orders.insert(order);
    }
    let mut sections: Vec<JsString> = Vec::new();
    for section in &dropped {
        let name = if section.section.units().is_empty() {
            JsString::from("(before the first heading)")
        } else {
            section.section.clone()
        };
        if !sections.contains(&name) {
            sections.push(name);
        }
    }
    let kept = items
        .into_iter()
        .enumerate()
        .filter_map(|(order, item)| kept_orders.contains(&order).then_some(item))
        .collect();
    (
        kept,
        RequirementOverflow {
            count: dropped.len() as f64,
            sections,
        },
    )
}

/// What the ledger is read from: the approved text and nothing that leads to the disk copy.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApprovedDocument<'a> {
    pub gdd_text: Option<&'a JsString>,
    pub gdd_sha256: Option<&'a str>,
    pub gdd_revision: Option<f64>,
}

impl<'a> From<&'a Campaign> for ApprovedDocument<'a> {
    fn from(campaign: &'a Campaign) -> Self {
        ApprovedDocument {
            gdd_text: campaign.gdd_text.as_ref(),
            gdd_sha256: campaign.gdd_sha256.as_deref(),
            gdd_revision: campaign.gdd_revision,
        }
    }
}

/// The ledger for a campaign, from the approved text. A campaign from before the hash existed is
/// bound to the text it holds, at revision 1. `options`' hash and revision are not read.
pub fn requirement_ledger_from(
    campaign: ApprovedDocument<'_>,
    at_ms: f64,
    options: ExtractOptions,
) -> Result<Option<RequirementLedger>, JsError> {
    let Some(text) = campaign.gdd_text.filter(|t| !trim(t.units()).is_empty()) else {
        return Ok(None);
    };
    let gdd_sha256 = match campaign.gdd_sha256 {
        Some(sha) => sha.to_owned(),
        None => Sha256::digest(text.to_string_lossy().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    let gdd_revision = campaign.gdd_revision.unwrap_or(1.0);
    let extracted = extract_requirement_rows(
        text,
        &ExtractOptions {
            gdd_sha256: gdd_sha256.clone(),
            gdd_revision,
            ..options
        },
    )?;
    Ok(Some(RequirementLedger {
        version: 1.0,
        gdd_sha256,
        gdd_revision,
        extracted_at_ms: at_ms,
        rows: extracted.rows,
        overflow: extracted.overflow,
        numbering_gaps: extracted.numbering_gaps,
        llm_added: 0.0,
        model_pass_revision: None,
    }))
}

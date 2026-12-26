//! `campaign/requirement-ledger.ts`: a campaign's requirement ledger over its life: read once from
//! the APPROVED text, completed by the add-only model pass once per revision, and read again when a
//! person amends the GDD. Every function takes the text, the ladder and the clock from its caller.

use super::campaign_storage::codec::{carried_order, forget_key};
use std::collections::{HashMap, HashSet};

use sb_js::number::number_to_string;
use sb_js::{JsError, JsString, slice16};
use sb_rt::start;

use super::model::CampaignMilestone;
use super::requirement_identity::{
    RequirementIdentity, content_fingerprint, decode_requirement, encode_requirement,
};
use super::requirement_rows::{
    AddOnlyOptions, ApprovedDocument, AssignOptions, CompleteText, ExtractOptions, OwnerCandidate,
    PLAN_EXCLUSION_PREFIX, assign_owners, extract_requirement_rows, is_planned_milestone,
    propose_rows_add_only, requirement_ledger_from,
};
use super::scope::{cat, join};
use super::scope_report::{ledger_lines, row_ref};
use super::scope_types::{
    AcceptanceCheckRef, RequirementLedger, RequirementRow, RequirementSource, RequirementStatus,
    RowSpan,
};

#[derive(Clone, Debug, Default)]
pub struct LedgerReadOptions {
    pub at_ms: f64,
    /// `CAMPAIGN_MAX_REQUIREMENT_ROWS`.
    pub max_rows: Option<f64>,
    /// The planner's exclusions, "<item>: <the GDD's reason>".
    pub excluded: Vec<JsString>,
}

/// The document a ledger is bound to.
#[derive(Clone, Debug)]
pub struct GddRef {
    pub gdd_sha256: String,
    pub gdd_revision: f64,
}

fn own_rows(
    rows: &[RequirementRow],
    milestones: &[OwnerCandidate],
    options: &LedgerReadOptions,
) -> Result<Vec<RequirementRow>, JsError> {
    let assign = AssignOptions {
        excluded: options.excluded.clone(),
        final_id: None,
        at_ms: options.at_ms,
    };
    Ok(assign_owners(rows, milestones, &assign)?.rows)
}

/// Each planned milestone's rows, read off the rows' own `owner`.
pub fn sync_requirement_ids(milestones: &mut [CampaignMilestone], rows: &[RequirementRow]) {
    for milestone in milestones {
        if !is_planned_milestone(&milestone.spec.id) {
            continue;
        }
        milestone.spec.requirement_ids = Some(
            rows.iter()
                .filter(|r| r.owner.as_deref() == Some(milestone.spec.id.as_str()))
                .map(|r| r.rid.clone())
                .collect(),
        );
    }
}

/// A cosmetic rewording is the row a running prompt showed, under a new id.
pub fn carry_prompted_ids(milestones: &mut [CampaignMilestone], renamed: &[(String, String)]) {
    if renamed.is_empty() {
        return;
    }
    let renamed: HashMap<&str, &str> = renamed
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    for milestone in milestones {
        for rid in milestone
            .evidence
            .prompted_requirement_ids
            .iter_mut()
            .flatten()
        {
            if let Some(new) = renamed.get(rid.as_str()) {
                *rid = (*new).to_owned();
            }
        }
    }
}

/// The rows owned by a NEW ladder. Owners and the plan's exclusions are decided again.
pub fn reown_ledger(
    ledger: &RequirementLedger,
    milestones: &[OwnerCandidate],
    options: &LedgerReadOptions,
) -> Result<RequirementLedger, JsError> {
    let prefix: Vec<u16> = PLAN_EXCLUSION_PREFIX.encode_utf16().collect();
    let released: Vec<RequirementRow> = ledger
        .rows
        .iter()
        .map(|row| {
            let mut row = row.clone();
            forget_key(&mut row, "owner");
            row.owner = None;
            if row.status == RequirementStatus::Excluded
                && row
                    .excluded_because
                    .as_ref()
                    .is_some_and(|w| w.units().starts_with(&prefix))
            {
                forget_key(&mut row, "excludedBecause");
                row.excluded_because = None;
                row.status = RequirementStatus::Open;
            }
            row
        })
        .collect();
    let mut out = ledger.clone();
    out.rows = own_rows(&released, milestones, options)?;
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Adopted {
    pub rows: Vec<RequirementRow>,
    pub adopted: usize,
}

/// A row that IS a requirement the coverage queue already names takes that identity.
pub fn adopt_in_flight_identities(
    rows: &[RequirementRow],
    in_flight: &[JsString],
    gdd: &GddRef,
) -> Result<Adopted, JsError> {
    let mut known: HashMap<String, RequirementIdentity> = HashMap::new();
    for raw in in_flight {
        let Some(identity) = decode_requirement(raw)?.identity else {
            continue;
        };
        let key = content_fingerprint(&identity.text.to_string_lossy())?;
        known.entry(key).or_insert(identity);
    }
    if known.is_empty() {
        return Ok(Adopted {
            rows: rows.to_vec(),
            adopted: 0,
        });
    }
    let mut adopted = 0;
    let mut out = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let key = content_fingerprint(&row.text.to_string_lossy())?;
        let taken = |id: &str| {
            rows.iter()
                .enumerate()
                .any(|(k, other)| k != i && other.rid == id)
        };
        let mut row = row.clone();
        if let Some(identity) = known.get(&key)
            && !taken(&identity.id)
            && let Some(mut identity) = known.remove(&key)
        {
            adopted += 1;
            row.rid.clone_from(&identity.id);
            identity.text = row.text.clone();
            identity.gdd_sha256 = Some(gdd.gdd_sha256.clone());
            identity.gdd_revision = Some(gdd.gdd_revision);
            row.encoded = encode_requirement(&identity)?;
        }
        out.push(row);
    }
    Ok(Adopted { rows: out, adopted })
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuiltLedger {
    pub ledger: RequirementLedger,
    pub adopted: usize,
}

/// The first ledger of a campaign. `None` when the campaign holds no approved text.
pub fn build_ledger(
    campaign: ApprovedDocument<'_>,
    milestones: &[OwnerCandidate],
    options: &LedgerReadOptions,
    in_flight: &[JsString],
) -> Result<Option<BuiltLedger>, JsError> {
    let extract = ExtractOptions {
        max_rows: options.max_rows,
        ..ExtractOptions::default()
    };
    let Some(mut read) = requirement_ledger_from(campaign, options.at_ms, extract)? else {
        return Ok(None);
    };
    let gdd = GddRef {
        gdd_sha256: read.gdd_sha256.clone(),
        gdd_revision: read.gdd_revision,
    };
    let Adopted { rows, adopted } = adopt_in_flight_identities(&read.rows, in_flight, &gdd)?;
    read.rows = own_rows(&rows, milestones, options)?;
    Ok(Some(BuiltLedger {
        ledger: read,
        adopted,
    }))
}

#[derive(Clone, Debug, PartialEq)]
pub struct LedgerAmendment {
    pub ledger: RequirementLedger,
    /// The same wording: the same row.
    pub unchanged: usize,
    /// Reworded with the same content.
    pub cosmetic: usize,
    /// Each cosmetic rewording's old id and its new one, in the order met.
    pub renamed: Vec<(String, String)>,
    /// Reworded with a changed ask: open again.
    pub reopened: Vec<RequirementRow>,
    /// Changed but still excluded by the plan.
    pub changed_excluded: usize,
    /// Reopened rows a person had waived.
    pub waivers_dropped: Vec<RequirementRow>,
    pub added: usize,
    /// Rows no code reads whose quote the amended document still holds.
    pub kept: usize,
    /// Rows the amended document no longer has.
    pub retired: Vec<RequirementRow>,
}

fn headings_of(row: &RequirementRow) -> JsString {
    let parts: Vec<JsString> = row
        .section_path
        .iter()
        .flatten()
        .chain([&row.section])
        .cloned()
        .collect();
    join(&parts, "\u{0}")
}

/// The owner stays only where the row still sits.
fn owner_carried(row: &mut RequirementRow, previous: &RequirementRow) {
    if headings_of(row) == headings_of(previous) && previous.owner.is_some() {
        row.owner.clone_from(&previous.owner);
    }
    row.ownership.clone_from(&previous.ownership);
}

fn carried(mut row: RequirementRow, previous: &RequirementRow) -> RequirementRow {
    owner_carried(&mut row, previous);
    if row.status != RequirementStatus::Excluded && previous.status != RequirementStatus::Excluded {
        row.status = previous.status;
    }
    if previous.waiver.is_some() {
        row.waiver.clone_from(&previous.waiver);
    }
    row.checks.clone_from(&previous.checks);
    if previous.last.is_some() {
        row.last.clone_from(&previous.last);
    }
    row.stored = carried_order(&row, previous);
    row
}

fn reopened_from(mut row: RequirementRow, previous: &RequirementRow, at_ms: f64) -> RequirementRow {
    owner_carried(&mut row, previous);
    row.checks.clone_from(&previous.checks);
    for check in &mut row.checks {
        if let AcceptanceCheckRef::Test {
            superseded_at_ms: superseded @ None,
            ..
        } = check
        {
            *superseded = Some(at_ms);
        }
    }
    row.stored = carried_order(&row, previous);
    row
}

/// A row no code would read again whose quote is still in the document, bound to the new revision.
fn rebound(
    mut row: RequirementRow,
    text: &JsString,
    at: usize,
    gdd: &GddRef,
) -> Result<RequirementRow, JsError> {
    if let Some(mut identity) = decode_requirement(&row.encoded)?.identity {
        identity.text = row.text.clone();
        identity.gdd_sha256 = Some(gdd.gdd_sha256.clone());
        identity.gdd_revision = Some(gdd.gdd_revision);
        row.encoded = encode_requirement(&identity)?;
    }
    let lines = text
        .units()
        .iter()
        .take(at)
        .filter(|&&u| u == u16::from(b'\n'))
        .count()
        + 1;
    row.line = lines as f64;
    row.span = RowSpan {
        start: at as f64,
        end: (at + row.text.len()) as f64,
    };
    row.gdd_sha256.clone_from(&gdd.gdd_sha256);
    row.gdd_revision = gdd.gdd_revision;
    Ok(row)
}

/// The ledger read again from an amended document.
pub fn reread_ledger(
    previous: &RequirementLedger,
    gdd_text: &JsString,
    gdd: &GddRef,
    milestones: &[OwnerCandidate],
    options: &LedgerReadOptions,
) -> Result<LedgerAmendment, JsError> {
    let extracted = extract_requirement_rows(
        gdd_text,
        &ExtractOptions {
            gdd_sha256: gdd.gdd_sha256.clone(),
            gdd_revision: gdd.gdd_revision,
            max_rows: options.max_rows,
            per_section: None,
            previous: previous.rows.clone(),
            proven: previous
                .rows
                .iter()
                .filter(|r| r.status == RequirementStatus::Passing)
                .map(|r| r.rid.clone())
                .collect(),
        },
    )?;
    let before: HashMap<&str, &RequirementRow> =
        previous.rows.iter().map(|r| (r.rid.as_str(), r)).collect();
    let mut claimed: HashSet<&str> = HashSet::new();
    // The reopened row's id and the waived row it replaces.
    let mut waiver_lost: Vec<(String, &RequirementRow)> = Vec::new();
    let mut reopened_ids: Vec<String> = Vec::new();
    let mut renamed: Vec<(String, String)> = Vec::new();
    let (mut unchanged, mut cosmetic, mut added) = (0, 0, 0);
    let mut rows = Vec::with_capacity(extracted.rows.len());
    for row in extracted.rows {
        if let Some(&same) = before.get(row.rid.as_str()) {
            claimed.insert(same.rid.as_str());
            unchanged += 1;
            rows.push(carried(row, same));
            continue;
        }
        let predecessor = decode_requirement(&row.encoded)?
            .identity
            .and_then(|i| i.supersedes)
            .unwrap_or_default()
            .iter()
            .find_map(|id| before.get(id.as_str()).copied());
        let Some(predecessor) = predecessor else {
            added += 1;
            rows.push(row);
            continue;
        };
        claimed.insert(predecessor.rid.as_str());
        if content_fingerprint(&predecessor.text.to_string_lossy())?
            == content_fingerprint(&row.text.to_string_lossy())?
        {
            cosmetic += 1;
            match renamed.iter_mut().find(|(old, _)| *old == predecessor.rid) {
                Some(entry) => entry.1.clone_from(&row.rid),
                None => renamed.push((predecessor.rid.clone(), row.rid.clone())),
            }
            rows.push(carried(row, predecessor));
            continue;
        }
        let open = reopened_from(row, predecessor, options.at_ms);
        reopened_ids.push(open.rid.clone());
        if predecessor.status == RequirementStatus::Waived {
            match waiver_lost.iter_mut().find(|(rid, _)| *rid == open.rid) {
                Some(entry) => entry.1 = predecessor,
                None => waiver_lost.push((open.rid.clone(), predecessor)),
            }
        }
        rows.push(open);
    }

    let rids: HashSet<String> = rows.iter().map(|r| r.rid.clone()).collect();
    let mut kept = Vec::new();
    let mut retired = Vec::new();
    for old in &previous.rows {
        if claimed.contains(old.rid.as_str()) {
            continue;
        }
        let at = if old.source == RequirementSource::Extracted || rids.contains(&old.rid) {
            None
        } else {
            gdd_text.index_of(&old.text, 0)
        };
        match at {
            None => retired.push(old.clone()),
            Some(at) => kept.push(rebound(old.clone(), gdd_text, at, gdd)?),
        }
    }

    let kept_count = kept.len();
    let llm_added = kept
        .iter()
        .filter(|r| r.source == RequirementSource::LlmAdded)
        .count();
    rows.extend(kept);
    let owned = own_rows(&rows, milestones, options)?;
    // A changed row the plan still excludes stays out of judgement, not open again.
    let changed_ask: HashSet<&str> = reopened_ids.iter().map(String::as_str).collect();
    let still_excluded: HashSet<String> = owned
        .iter()
        .filter(|r| changed_ask.contains(r.rid.as_str()) && r.status == RequirementStatus::Excluded)
        .map(|r| r.rid.clone())
        .collect();
    let reopened = owned
        .iter()
        .filter(|r| changed_ask.contains(r.rid.as_str()) && !still_excluded.contains(&r.rid))
        .cloned()
        .collect();
    Ok(LedgerAmendment {
        ledger: RequirementLedger {
            version: 1.0,
            gdd_sha256: gdd.gdd_sha256.clone(),
            gdd_revision: gdd.gdd_revision,
            extracted_at_ms: options.at_ms,
            rows: owned,
            overflow: extracted.overflow,
            numbering_gaps: extracted.numbering_gaps,
            llm_added: llm_added as f64,
            model_pass_revision: previous.model_pass_revision,
        },
        unchanged,
        cosmetic,
        renamed,
        reopened,
        changed_excluded: still_excluded.len(),
        // A person decides again only where the new ask is judged.
        waivers_dropped: waiver_lost
            .into_iter()
            .filter(|(rid, _)| !still_excluded.contains(rid))
            .map(|(_, waived)| waived.clone())
            .collect(),
        added,
        kept: kept_count,
        retired,
    })
}

/// When an owed add-only pass runs, as the chat is told it.
pub const MODEL_PASS_RETRY: &str = "the next revive that starts a sprint asks the model again";

/// Whether the add-only pass is still owed for this ledger's revision.
pub fn model_pass_owed(ledger: &RequirementLedger) -> bool {
    ledger.model_pass_revision.unwrap_or(0.0) < ledger.gdd_revision
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelPass {
    pub ledger: RequirementLedger,
    pub added: usize,
    pub rejected: usize,
    pub calls: usize,
    pub failed_calls: usize,
    /// False when every call failed: nothing was read, and the pass stays owed.
    pub ran: bool,
}

/// The add-only pass over the approved text. The arguments are owned, so that a caller can
/// `start` the future.
pub async fn complete_ledger_by_model(
    ledger: RequirementLedger,
    gdd_text: JsString,
    ask: CompleteText,
    milestones: Vec<OwnerCandidate>,
    options: LedgerReadOptions,
) -> Result<ModelPass, JsError> {
    let add_only = AddOnlyOptions {
        gdd_sha256: ledger.gdd_sha256.clone(),
        gdd_revision: ledger.gdd_revision,
        ..AddOnlyOptions::default()
    };
    let pass = start(propose_rows_add_only(
        gdd_text,
        ask,
        ledger.rows.clone(),
        add_only,
    ))
    .await?;
    let ran = pass.calls == 0 || pass.failed_calls < pass.calls;
    let mut out = ModelPass {
        ledger,
        added: 0,
        rejected: pass.rejected.len(),
        calls: pass.calls,
        failed_calls: pass.failed_calls,
        ran,
    };
    if !ran {
        return Ok(out);
    }
    out.added = pass.added.len();
    let mut rows = std::mem::take(&mut out.ledger.rows);
    rows.extend(pass.added);
    out.ledger.rows = own_rows(&rows, &milestones, &options)?;
    out.ledger.llm_added += out.added as f64;
    out.ledger.model_pass_revision = Some(out.ledger.gdd_revision);
    Ok(out)
}

/// What a person is told when the ledger is first read.
pub fn describe_ledger_read(
    ledger: &RequirementLedger,
    milestone_ids: &[&str],
) -> Result<JsString, JsError> {
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for row in &ledger.rows {
        let kind = row.kind.as_str();
        match kinds.iter_mut().find(|(k, _)| *k == kind) {
            Some(entry) => entry.1 += 1,
            None => kinds.push((kind, 1)),
        }
    }
    let owners: Vec<String> = milestone_ids
        .iter()
        .filter(|id| is_planned_milestone(id))
        .map(|id| {
            let n = ledger
                .rows
                .iter()
                .filter(|r| r.owner.as_deref() == Some(*id))
                .count();
            format!("{id} {n}")
        })
        .collect();
    let mut lines = ledger_lines(ledger)?.into_iter();
    let head = lines.next().unwrap_or_default();
    let by_kind: Vec<String> = kinds
        .iter()
        .map(|(kind, n)| format!("{n} {kind}"))
        .collect();
    let or_none = |parts: Vec<String>| {
        let joined = parts.join(", ");
        if joined.is_empty() {
            "none".to_owned()
        } else {
            joined
        }
    };
    let mut out = vec![
        cat!("📋 GDD rows: ", head, "."),
        cat!(
            "By kind: ",
            or_none(by_kind),
            ". Owned: ",
            or_none(owners),
            "."
        ),
    ];
    out.extend(lines);
    Ok(join(&out, "\n"))
}

/// What a person is told when an amendment re-read the ledger.
pub fn describe_amendment(amendment: &LedgerAmendment) -> JsString {
    let LedgerAmendment {
        ledger,
        reopened,
        retired,
        waivers_dropped,
        ..
    } = amendment;
    let named = |rows: &[RequirementRow]| {
        let refs: Vec<JsString> = rows.iter().take(6).map(row_ref).collect();
        let more = if rows.len() > 6 {
            format!(", …and {} more", rows.len() - 6)
        } else {
            String::new()
        };
        cat!(join(&refs, ", "), more)
    };
    let excluded = if amendment.changed_excluded > 0 {
        format!(
            "{} changed but still excluded by the plan, ",
            amendment.changed_excluded
        )
    } else {
        String::new()
    };
    let kept = if amendment.kept > 0 {
        format!(
            "{} added earlier by the model or a review, still quoted, ",
            amendment.kept
        )
    } else {
        String::new()
    };
    let sha = slice16(&ledger.gdd_sha256, 0, Some(8));
    let mut lines = vec![cat!(
        "📋 GDD rows re-read from the amended document (",
        sha.as_ref(),
        ", revision ",
        number_to_string(ledger.gdd_revision),
        "): ",
        format!(
            "{} unchanged, {} reworded cosmetically (result and test kept), {} reopened because \
             what they ask changed, {excluded}{} new, {kept}{} retired.",
            amendment.unchanged,
            amendment.cosmetic,
            reopened.len(),
            amendment.added,
            retired.len()
        ),
    )];
    if !reopened.is_empty() {
        lines.push(cat!(
            "Reopened, their checks superseded: ",
            named(reopened),
            "."
        ));
    }
    if !waivers_dropped.is_empty() {
        lines.push(cat!(
            "A waiver no longer applies — the GDD changed what these ask, so a person decides \
             again: ",
            named(waivers_dropped),
            ".",
        ));
    }
    if !retired.is_empty() {
        lines.push(cat!("No longer in the GDD: ", named(retired), "."));
    }
    if model_pass_owed(ledger) {
        lines.push(cat!(
            "The add-only pass is owed for the amended document: ",
            MODEL_PASS_RETRY,
            "."
        ));
    }
    join(&lines, "\n")
}

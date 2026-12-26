//! The seven pieces.

use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string as n, round, to_fixed};
use sb_js::{JsError, JsString};

use super::model::{
    DeliveryCampaignFacts, DeliveryDiffAttribution, DeliveryPackageFacts, DeliveryPieceId,
    DeliveryPieceState, MAX_DELIVERY_ITEMS,
};
use crate::campaign::model::{CampaignMilestone, MilestoneStatus};
use crate::campaign::requirement_identity::requirement_text;
use crate::campaign::scope::{cat, join};
use crate::campaign::types::PlaythroughEvidence;

/// The first `max` items, and how many were left out.
pub(super) fn cap<T>(items: &[T], max: usize) -> (&[T], usize) {
    (
        &items[..items.len().min(max)],
        items.len().saturating_sub(max),
    )
}

pub(super) fn count(value: usize) -> Value {
    #[allow(clippy::cast_precision_loss)] // counts of lines and pieces
    Value::Number(value as f64)
}

/// An object literal: its properties in order, the `undefined` ones left out.
pub(super) fn object(properties: Vec<(&str, Value)>) -> Object {
    let mut object = Object::new();
    for (key, value) in properties {
        if !matches!(value, Value::Undefined) {
            object.insert(key, value);
        }
    }
    object
}

fn texts(items: Vec<JsString>) -> Value {
    Value::Array(items.into_iter().map(Value::String).collect())
}

/// A string that is there and not empty.
pub(super) fn filled(text: Option<&JsString>) -> Option<&JsString> {
    text.filter(|t| !t.is_empty())
}

pub(super) fn truthy_number(value: f64) -> bool {
    value != 0.0 && !value.is_nan()
}

fn or(text: Option<&JsString>, fallback: &str) -> JsString {
    text.cloned().unwrap_or_else(|| fallback.into())
}

fn plural(count: f64) -> &'static str {
    if count == 1.0 { "" } else { "s" }
}

fn fixed(value: f64, digits: u32) -> Result<String, JsError> {
    to_fixed(value, digits)
}

/// Something the reviewer can act on.
struct Locator {
    kind: &'static str,
    label: &'static str,
    value: JsString,
}

impl Locator {
    fn value(&self) -> Value {
        Value::Object(object(vec![
            ("kind", self.kind.into()),
            ("label", self.label.into()),
            ("value", self.value.clone().into()),
        ]))
    }
}

/// One line of the behaviour checklist, or one open gap.
#[derive(Clone)]
pub(super) struct Item {
    text: JsString,
    state: &'static str,
    source: JsString,
    cause: Option<JsString>,
}

impl Item {
    fn value(&self) -> Value {
        Value::Object(object(vec![
            ("text", self.text.clone().into()),
            ("state", self.state.into()),
            ("source", self.source.clone().into()),
            (
                "cause",
                self.cause.clone().map_or(Value::Undefined, Value::from),
            ),
        ]))
    }
}

#[derive(Default)]
struct Extra {
    locators: Vec<Locator>,
    lines: Vec<JsString>,
    items: Vec<Item>,
    missing: Vec<JsString>,
}

/// One assembled piece: its document and its state.
pub(super) struct AssembledPiece {
    pub state: DeliveryPieceState,
    pub document: Object,
}

fn piece(
    id: DeliveryPieceId,
    title: &str,
    state: DeliveryPieceState,
    summary: impl Into<JsString>,
    source: impl Into<JsString>,
    extra: Extra,
) -> AssembledPiece {
    let (kept, omitted) = cap(&extra.items, MAX_DELIVERY_ITEMS);
    let some = |empty: bool, value: Value| if empty { Value::Undefined } else { value };
    let document = object(vec![
        ("id", id.as_str().into()),
        ("title", title.into()),
        ("state", state.as_str().into()),
        ("summary", summary.into().into()),
        ("source", source.into().into()),
        (
            "locators",
            some(
                extra.locators.is_empty(),
                Value::Array(extra.locators.iter().map(Locator::value).collect()),
            ),
        ),
        ("lines", some(extra.lines.is_empty(), texts(extra.lines))),
        (
            "items",
            some(
                kept.is_empty(),
                Value::Array(kept.iter().map(Item::value).collect()),
            ),
        ),
        ("itemsOmitted", some(omitted == 0, count(omitted))),
        (
            "missing",
            some(extra.missing.is_empty(), texts(extra.missing)),
        ),
    ]);
    AssembledPiece { state, document }
}

fn words(items: &[&str]) -> Vec<JsString> {
    items.iter().map(|&s| s.into()).collect()
}

fn missing_only(items: &[&str]) -> Extra {
    Extra {
        missing: words(items),
        ..Extra::default()
    }
}

pub(super) fn diff_piece(facts: &DeliveryPackageFacts) -> AssembledPiece {
    use DeliveryPieceId::Diff as ID;
    const TITLE: &str = "The change";
    const UNSEEN: [&str; 3] = [
        "commits",
        "files changed",
        "the command that shows the diff",
    ];
    let Some(d) = &facts.diff else {
        return piece(
            ID,
            TITLE,
            DeliveryPieceState::NotMeasured,
            "NOT MEASURED — nothing read this delivery's commits, so the package cannot say what changed.",
            "no diff facts were gathered for this package",
            missing_only(&UNSEEN),
        );
    };
    if d.unreadable == Some(true) {
        return piece(
            ID,
            TITLE,
            DeliveryPieceState::NotMeasured,
            cat!(
                "NOT MEASURED — the commit history could not be read: ",
                or(d.note.as_ref(), "no reason recorded"),
                "."
            ),
            "git could not answer for this project",
            missing_only(&UNSEEN),
        );
    }
    let mut locators = Vec::new();
    if let Some(range) = filled(d.range.as_ref()) {
        locators.push(Locator {
            kind: "revision",
            label: "commit range",
            value: range.clone(),
        });
    }
    if let Some(command) = filled(d.command.as_ref()) {
        locators.push(Locator {
            kind: "command",
            label: "show the diff",
            value: command.clone(),
        });
    }
    let mut missing: Vec<JsString> = Vec::new();
    if d.files_changed.is_none() {
        missing.push("files changed".into());
    }
    if d.insertions.is_none() || d.deletions.is_none() {
        missing.push("lines added/removed".into());
    }
    if d.command.is_none() {
        missing.push("the command that shows the diff".into());
    }
    if d.commits.is_empty() {
        return piece(
            ID,
            TITLE,
            DeliveryPieceState::Missing,
            cat!(
                "NO COMMIT — the work left no commit in the recorded range. ",
                or(d.note.as_ref(), "Nothing recorded why.")
            ),
            or(d.note.as_ref(), "the campaign's own commit record"),
            Extra {
                locators,
                missing,
                ..Extra::default()
            },
        );
    }
    let (shown, omitted) = cap(&d.commits, 10);
    let counts = d.files_changed.map_or_else(String::new, |files| {
        let lines = match (d.insertions, d.deletions) {
            (Some(added), Some(removed)) => format!(" (+{}/-{})", n(added), n(removed)),
            _ => String::new(),
        };
        format!(", {} file{}{lines}", n(files), plural(files))
    });
    let own = d.attribution == Some(DeliveryDiffAttribution::Campaign);
    let unattributed = if own {
        ""
    } else {
        " UNATTRIBUTED: chosen by the sprint's clock, so this may include work the campaign did not do and miss work from an earlier attempt."
    };
    let note = filled(d.note.as_ref()).map_or_else(JsString::new, |note| cat!(" ", note));
    #[allow(clippy::cast_precision_loss)] // a count of commits
    let commits = d.commits.len() as f64;
    let summary = cat!(
        format!("{} commit{}{counts}.", d.commits.len(), plural(commits)),
        unattributed,
        note
    );
    if omitted > 0 {
        missing.push(format!("{omitted} earlier commit(s) not listed here").into());
    }
    let lines = shown
        .iter()
        .map(|c| cat!(c.sha.slice(0, Some(12)), " ", c.subject))
        .collect();
    piece(
        ID,
        TITLE,
        DeliveryPieceState::Present,
        summary,
        if own {
            "the commits the campaign itself recorded"
        } else {
            "every commit since the sprint's clock started — NOT attributed to the campaign"
        },
        Extra {
            locators,
            lines,
            missing,
            ..Extra::default()
        },
    )
}

pub(super) fn artifact_piece(facts: &DeliveryPackageFacts) -> Result<AssembledPiece, JsError> {
    use DeliveryPieceId::Artifact as ID;
    const TITLE: &str = "The build artifact";
    const UNSEEN: [&str; 4] = ["artifact path", "size", "target", "digest"];
    let a = facts.artifact.as_ref();
    // The verdict the delivery gate recorded, wherever the caller passed it.
    let verdict = a.and_then(|a| a.verdict.as_ref()).or_else(|| {
        facts
            .campaign
            .final_milestone()
            .and_then(|m| m.evidence.build_verdict.as_ref())
    });
    let Some(verdict) = verdict else {
        return Ok(piece(
            ID,
            TITLE,
            DeliveryPieceState::NotMeasured,
            "NOT MEASURED — no player build was recorded for this delivery, so there is no artifact to review.",
            or(
                a.and_then(|a| a.note.as_ref()),
                "the delivering sprint recorded no buildVerdict",
            ),
            missing_only(&UNSEEN),
        ));
    };
    if !verdict.ran {
        return Ok(piece(
            ID,
            TITLE,
            DeliveryPieceState::NotMeasured,
            cat!(
                "NOT MEASURED — the build never ran at the delivery gate: ",
                or(verdict.detail.as_ref(), "no builder"),
                "."
            ),
            "buildVerdict.ran = false",
            missing_only(&UNSEEN),
        ));
    }
    if verdict.ok != Some(true) {
        let reasons = verdict.reasons.as_deref().unwrap_or_default();
        let shown = join(&reasons[..reasons.len().min(3)], "; ");
        let why = filled(Some(&shown))
            .or_else(|| filled(verdict.detail.as_ref()))
            .cloned()
            .unwrap_or_else(|| "no reason recorded".into());
        return Ok(piece(
            ID,
            TITLE,
            DeliveryPieceState::Failed,
            cat!("THE BUILD FAILED — ", why, "."),
            "buildVerdict.ok = false",
            missing_only(&["a runnable artifact"]),
        ));
    }
    let mut locators = Vec::new();
    if let Some(path) = filled(verdict.artifact_path.as_ref()) {
        locators.push(Locator {
            kind: "path",
            label: "artifact",
            value: path.clone(),
        });
    }
    if let Some(sha) = filled(a.and_then(|a| a.sha256.as_ref())) {
        locators.push(Locator {
            kind: "sha256",
            label: "artifact digest",
            value: sha.clone(),
        });
    }
    let mut missing: Vec<JsString> = Vec::new();
    if a.and_then(|a| a.sha256.as_ref()).is_none() {
        missing.push("the artifact's digest".into());
    }
    let on_disk = a.and_then(|a| a.on_disk);
    if on_disk.is_none() {
        missing.push("whether the artifact is still on disk".into());
    }
    let size = match verdict.size_bytes {
        Some(bytes) => format!("{} MB", fixed(bytes / (1024.0 * 1024.0), 1)?),
        None => "size not recorded".to_owned(),
    };
    let path = or(verdict.artifact_path.as_ref(), "?");
    let target = or(verdict.target.as_ref(), "target not recorded");
    if on_disk == Some(false) {
        return Ok(piece(
            ID,
            TITLE,
            DeliveryPieceState::Missing,
            cat!(
                "GONE — the build reported `",
                path,
                "` (",
                target,
                ", ",
                size,
                ") and that path is no longer on disk."
            ),
            "the recorded artifactPath was probed and is absent",
            Extra {
                locators,
                missing,
                ..Extra::default()
            },
        ));
    }
    let took = verdict.duration_ms.map_or_else(String::new, |ms| {
        format!(", built in {} s", n(round(ms / 1000.0)))
    });
    let unbuilt = verdict.unbuilt_targets.as_deref().unwrap_or_default();
    let also = if unbuilt.is_empty() {
        JsString::new()
    } else {
        cat!(
            " The document also asks for ",
            join(unbuilt, ", "),
            " — NOT built here."
        )
    };
    Ok(piece(
        ID,
        TITLE,
        DeliveryPieceState::Present,
        cat!(
            "Built: `", path, "` (", target, ", ", size, took, ").", also
        ),
        "buildVerdict from the delivery gate",
        Extra {
            locators,
            missing,
            ..Extra::default()
        },
    ))
}

pub(super) fn run_command_piece(facts: &DeliveryPackageFacts) -> AssembledPiece {
    use DeliveryPieceId::RunCommand as ID;
    const TITLE: &str = "How to run it";
    let h = facts.how_to_run.as_ref();
    let run_command = facts.artifact.as_ref().and_then(|a| a.run_command.as_ref());
    let path = h.and_then(|h| h.path.as_ref());
    let suite = h.and_then(|h| h.suite_command.as_ref());
    let note = h.and_then(|h| h.note.as_ref());
    let mut locators = Vec::new();
    if let Some(path) = filled(path) {
        locators.push(Locator {
            kind: "path",
            label: "HOW_TO_RUN.md",
            value: path.clone(),
        });
    }
    if let Some(command) = filled(run_command) {
        locators.push(Locator {
            kind: "command",
            label: "run the artifact",
            value: command.clone(),
        });
    }
    if let Some(command) = filled(suite) {
        locators.push(Locator {
            kind: "command",
            label: "re-run the suite",
            value: command.clone(),
        });
    }
    let mut missing: Vec<JsString> = Vec::new();
    if run_command.is_none() {
        missing.push("the command that runs the built artifact".into());
    }
    if suite.is_none() {
        missing.push("the command that re-runs the suite".into());
    }
    let extra = Extra {
        locators,
        missing,
        ..Extra::default()
    };
    let Some(path) = path else {
        let command = filled(run_command).map_or_else(JsString::new, |c| {
            cat!(" The artifact command is recorded here: `", c, "`.")
        });
        return piece(
            ID,
            TITLE,
            DeliveryPieceState::Missing,
            cat!(
                "NO HOW_TO_RUN.md — ",
                or(note, "nothing wrote one for this delivery"),
                ".",
                command
            ),
            or(note, "no HOW_TO_RUN facts were gathered"),
            extra,
        );
    };
    let note = filled(note).map_or_else(JsString::new, |note| cat!(" ", note));
    piece(
        ID,
        TITLE,
        DeliveryPieceState::Present,
        cat!(
            "`",
            path,
            "` at the project root names the Unity version, the entry scene, how to play and the command that re-runs the suite.",
            note
        ),
        "HOW_TO_RUN.md, written at the delivery gate",
        extra,
    )
}

/// One sentence about a play-through evidence record, without judging it again.
fn describe_playthrough_for_package(e: &PlaythroughEvidence) -> JsString {
    if e.unreadable == Some(true) {
        return "the play-through record could not be read".into();
    }
    if e.stale == Some(true) {
        return "the play-through record predates the sprint — it describes an older game".into();
    }
    if !e.found {
        let why = filled(e.missing.as_ref()).map_or_else(JsString::new, |why| cat!(" — ", why));
        return cat!("no play-through record for this sprint", why);
    }
    let sessions = e.sessions.as_ref().map_or(0, Vec::len);
    let outcome = filled(e.outcome.as_ref()).map_or_else(JsString::new, |o| cat!(", outcome ", o));
    let actions = e
        .actions
        .map_or_else(String::new, |a| format!(", {} actions", n(a)));
    // The frame count is the recording's own size.
    let frames = e.frames.as_ref().map_or_else(
        || ", frame count NOT recorded".to_owned(),
        |f| format!(", {} frames recorded ({} flat)", n(f.count), n(f.flat)),
    );
    let failed = if e.ok == Some(true) {
        JsString::new()
    } else {
        let reasons = e.reasons.as_deref().unwrap_or_default();
        let shown = join(&reasons[..reasons.len().min(2)], "; ");
        let why = filled(Some(&shown))
            .cloned()
            .unwrap_or_else(|| "no reason recorded".into());
        cat!(" — ", why)
    };
    cat!(
        if e.ok == Some(true) {
            "played"
        } else {
            "PLAY FAILED"
        },
        format!(
            ": {sessions} session{}",
            if sessions == 1 { "" } else { "s" }
        ),
        actions,
        outcome,
        frames,
        failed
    )
}

pub(super) fn playthrough_piece(facts: &DeliveryPackageFacts) -> AssembledPiece {
    use DeliveryPieceId::Playthrough as ID;
    const TITLE: &str = "The play-through";
    let m = facts.campaign.final_milestone();
    // The player run speaks for what a person sees; the editor one is the fallback.
    let in_player = m.and_then(|m| m.evidence.player_playthrough.as_ref());
    let in_editor = m.and_then(|m| m.evidence.playthrough_verdict.as_ref());
    let rec = facts.recording.as_ref();
    let path = rec.and_then(|r| r.path.as_ref());
    let mut locators = Vec::new();
    if let Some(path) = filled(path) {
        locators.push(Locator {
            kind: "path",
            label: "recording",
            value: path.clone(),
        });
    }
    if let Some(href) = filled(rec.and_then(|r| r.href.as_ref())) {
        locators.push(Locator {
            kind: "url",
            label: "recording (portal)",
            value: href.clone(),
        });
    }
    let mut missing: Vec<JsString> = Vec::new();
    if path.is_none() {
        let note = filled(rec.and_then(|r| r.note.as_ref()))
            .map_or_else(JsString::new, |note| cat!(" (", note, ")"));
        missing.push(cat!("the recording file", note));
    }
    if in_player.is_none() {
        missing.push("a play-through inside the built player".into());
    }
    let extra = Extra {
        locators,
        missing,
        ..Extra::default()
    };
    let Some(evidence) = in_player.or(in_editor) else {
        return piece(
            ID,
            TITLE,
            DeliveryPieceState::NotMeasured,
            "NOT MEASURED — nobody played the game at the delivery gate, in the player or in the editor.",
            "the delivering sprint recorded neither playerPlaythrough nor playthroughVerdict",
            extra,
        );
    };
    let place = if in_player.is_some() {
        "inside the built player"
    } else {
        "in the editor (NOT the shipped player)"
    };
    let state =
        if !evidence.found || evidence.stale == Some(true) || evidence.unreadable == Some(true) {
            DeliveryPieceState::Missing
        } else if evidence.ok == Some(true) {
            DeliveryPieceState::Present
        } else {
            DeliveryPieceState::Failed
        };
    piece(
        ID,
        TITLE,
        state,
        cat!(place, ": ", describe_playthrough_for_package(evidence)),
        format!("playthrough evidence recorded {place}"),
        extra,
    )
}

/// MET / NOT MET / NOT MEASURED, as `gdd-claims.ts` writes the line.
fn claim_state(line: &JsString) -> &'static str {
    // Failing to run a literal (V8's stack) cannot happen.
    if re!(": MET — ", "").test_u(line.units()).unwrap_or(false) {
        "met"
    } else if re!(": NOT MET — ", "")
        .test_u(line.units())
        .unwrap_or(false)
    {
        "not-met"
    } else {
        "not-measured"
    }
}

/// The last milestone that `has` answers for.
fn latest(
    campaign: &DeliveryCampaignFacts,
    has: impl Fn(&CampaignMilestone) -> bool,
) -> Option<&CampaignMilestone> {
    campaign.milestones.iter().rev().find(|m| has(m))
}

fn sprint_item(campaign: &DeliveryCampaignFacts, m: &CampaignMilestone) -> Result<Item, JsError> {
    let e = &m.evidence;
    // The requirement as a person reads it, without its identity tail.
    let text = match &m.spec.coverage_gap {
        None => m.spec.title.clone(),
        Some(gap) => requirement_text(gap)?,
    };
    let source: JsString = format!("sprint {}", m.spec.id).into();
    if m.spec.coverage_gap.is_some() && e.coverage_closed == Some(true) {
        let revision = e
            .coverage_closed_revision
            .as_deref()
            .filter(|r| !r.is_empty())
            .map_or_else(JsString::new, |r| {
                cat!(" at ", JsString::from(r).slice(0, Some(8)))
            });
        return Ok(Item {
            text,
            state: "met",
            source: "the evidence audit".into(),
            cause: Some(cat!(
                "the sprint ended ",
                m.status.as_str(),
                "; the audit then found the requirement delivered",
                revision
            )),
        });
    }
    if m.status == MilestoneStatus::Green {
        // A green sprint is not evidence: absent or refused proof is not `met`.
        let mut unproven: Vec<JsString> = Vec::new();
        match &e.compile_verdict {
            None => unproven.push("the tree was never compiled for this sprint".into()),
            Some(c) if !c.ran => unproven.push("compile NOT measured".into()),
            Some(c) => {
                if let Some(refused) = &c.refused {
                    unproven.push(cat!("the compile proof was refused (", refused, ")"));
                } else if !c.ok {
                    unproven.push("the compile FAILED".into());
                }
            }
        }
        if e.test_verdict.is_none() {
            unproven.push("no observed test run".into());
        } else if e.test_verdict_unfiltered != Some(true) {
            unproven.push("its green test run was FILTERED, not the whole suite".into());
        }
        return Ok(Item {
            text,
            state: if unproven.is_empty() {
                "met"
            } else {
                "not-measured"
            },
            source,
            cause: (!unproven.is_empty())
                .then(|| cat!("the sprint ended green, but ", join(&unproven, "; "))),
        });
    }
    let error =
        filled(campaign.last_error.as_ref()).map_or_else(JsString::new, |error| cat!(" — ", error));
    Ok(Item {
        text,
        state: "open",
        source,
        cause: Some(cat!("the sprint ended ", m.status.as_str(), error)),
    })
}

fn checklist_items(campaign: &DeliveryCampaignFacts) -> Result<Vec<Item>, JsError> {
    let mut items = Vec::new();
    for m in &campaign.milestones {
        items.push(sprint_item(campaign, m)?);
    }
    // The GDD's own numbers: the last sprint that has them is the delivery's reading.
    let claims = latest(campaign, |m| {
        m.evidence
            .gdd_claims
            .as_ref()
            .is_some_and(|c| !c.is_empty())
    })
    .and_then(|m| m.evidence.gdd_claims.as_deref())
    .unwrap_or_default();
    for line in claims {
        items.push(Item {
            text: line.clone(),
            state: claim_state(line),
            source: "the GDD's own numbers, checked at delivery".into(),
            cause: None,
        });
    }
    // Sections no sprint was given: an absence of coverage, not delivered behaviour.
    for section in campaign
        .plan_coverage
        .iter()
        .flat_map(|c| c.uncovered.iter())
    {
        items.push(Item {
            text: cat!("GDD section \"", section, "\""),
            state: "not-measured",
            source: "plan coverage".into(),
            cause: Some("no sprint in the ladder was given this section".into()),
        });
    }
    Ok(items)
}

pub(super) fn checklist_piece(facts: &DeliveryPackageFacts) -> Result<AssembledPiece, JsError> {
    use DeliveryPieceId::Checklist as ID;
    const TITLE: &str = "What was asked for";
    let items = checklist_items(&facts.campaign)?;
    if items.is_empty() {
        return Ok(piece(
            ID,
            TITLE,
            DeliveryPieceState::NotMeasured,
            "NOT MEASURED — this campaign has no ladder, no claim check and no plan coverage, so nothing states what was asked for.",
            "the campaign record carries no milestones",
            missing_only(&["the requirement list"]),
        ));
    }
    let of = |state: &str| items.iter().filter(|i| i.state == state).count();
    let caveated = items
        .iter()
        .filter(|i| i.state == "met" && i.cause.is_some())
        .count();
    let mut missing: Vec<JsString> = Vec::new();
    if facts.campaign.gdd_path.is_none() {
        missing.push("the GDD this was judged against".into());
    }
    if facts.campaign.plan_coverage.is_none() {
        missing.push("how the ladder covered the document".into());
    }
    let document = match facts.campaign.gdd_path.as_deref() {
        Some(path) if !path.is_empty() => format!(" The document itself is `{path}`."),
        _ => " No GDD path was recorded.".to_owned(),
    };
    let summary = cat!(
        format!(
            "{} line{}: {} met ({caveated} of them with an unproven part), ",
            items.len(),
            if items.len() == 1 { "" } else { "s" },
            of("met")
        ),
        format!(
            "{} not met, {} open, {} never measured.",
            of("not-met"),
            of("open"),
            of("not-measured")
        ),
        document
    );
    Ok(piece(
        ID,
        TITLE,
        DeliveryPieceState::Present,
        summary,
        "the milestone ladder, the GDD claim check and plan coverage",
        Extra {
            items,
            missing,
            ..Extra::default()
        },
    ))
}

fn gap_items(facts: &DeliveryPackageFacts) -> Result<Vec<Item>, JsError> {
    let campaign = &facts.campaign;
    let mut gaps: Vec<Item> = checklist_items(campaign)?
        .into_iter()
        .filter(|i| i.state != "met")
        .collect();
    for gap in campaign.pending_coverage_gaps.iter().flatten() {
        gaps.push(Item {
            // The requirement, not its id.
            text: requirement_text(gap)?,
            state: "open",
            source: "the evidence audit".into(),
            cause: Some("named as a gap and no sprint has been scheduled for it yet".into()),
        });
    }
    let m = campaign.final_milestone();
    for proof in m
        .iter()
        .flat_map(|m| m.evidence.delivery_proofs_missing.iter().flatten())
    {
        gaps.push(Item {
            text: proof.clone(),
            state: "not-measured",
            source: format!("sprint {}", m.map_or("?", |m| m.spec.id.as_str())).into(),
            cause: Some(
                "the final sprint's bounce budget ran out with this proof still missing".into(),
            ),
        });
    }
    for run in m
        .iter()
        .flat_map(|m| m.evidence.device_runs.iter().flatten())
    {
        let state = match run.status.as_str() {
            "ran" => continue,
            "defect" => "not-met",
            _ => "not-measured",
        };
        gaps.push(Item {
            text: format!("the {} build run on a device", run.platform.as_str()).into(),
            state,
            source: "the device stage".into(),
            cause: Some(run.detail.clone()),
        });
    }
    if let Some(note) = &campaign.coverage_audit_note {
        gaps.push(Item {
            text: "the GDD-coverage audit did not run clean".into(),
            state: "not-measured",
            source: "the coverage audit".into(),
            cause: Some(note.clone()),
        });
    }
    if let Some(m) = latest(campaign, |m| m.evidence.structure_refused == Some(true)) {
        let finding = m
            .evidence
            .structure_findings
            .as_ref()
            .and_then(|f| f.first().cloned())
            .unwrap_or_else(|| "the check refused the delivery and recorded no finding".into());
        gaps.push(Item {
            text: "the shipped scenes are not built the way the GDD specifies".into(),
            state: "not-met",
            source: format!("the structural check on sprint {}", m.spec.id).into(),
            cause: Some(finding),
        });
    }
    let hygiene = latest(campaign, |m| m.evidence.scene_hygiene_unresolved.is_some());
    if let Some(m) = hygiene {
        gaps.push(Item {
            text: "no scene a person can open".into(),
            state: "not-met",
            source: format!("scene hygiene on sprint {}", m.spec.id).into(),
            cause: m.evidence.scene_hygiene_unresolved.clone(),
        });
    }
    Ok(gaps)
}

pub(super) fn gaps_piece(facts: &DeliveryPackageFacts) -> Result<AssembledPiece, JsError> {
    use DeliveryPieceId::Gaps as ID;
    const TITLE: &str = "What is still open";
    const CHECKS: &str = "the ladder, the coverage audit, the structural and hygiene checks";
    let items = gap_items(facts)?;
    if facts.campaign.milestones.is_empty() {
        return Ok(piece(
            ID,
            TITLE,
            DeliveryPieceState::NotMeasured,
            "NOT MEASURED — with no ladder and no audit record, nothing has looked for a gap.",
            "the campaign record carries no milestones",
            missing_only(&["the open-gap list"]),
        ));
    }
    if items.is_empty() {
        return Ok(piece(
            ID,
            TITLE,
            DeliveryPieceState::Present,
            "No open gap is recorded. That is the absence of a record, not a proof that none exist — \
             what was never measured is listed under the pieces above.",
            CHECKS,
            Extra::default(),
        ));
    }
    let open = items
        .iter()
        .filter(|i| i.state == "open" || i.state == "not-met")
        .count();
    let unmeasured = items.len() - open;
    let rounds = facts
        .campaign
        .delivery_rounds_total
        .filter(|&r| truthy_number(r))
        .map_or_else(String::new, |r| {
            format!(" The delivery gate has run {} round{}.", n(r), plural(r))
        });
    let summary = format!(
        "{} open item{}: {open} measured as not delivered, {unmeasured} never measured.{rounds}",
        items.len(),
        if items.len() == 1 { "" } else { "s" },
    );
    Ok(piece(
        ID,
        TITLE,
        DeliveryPieceState::Present,
        summary,
        CHECKS,
        Extra {
            items,
            ..Extra::default()
        },
    ))
}

pub(super) fn cost_piece(facts: &DeliveryPackageFacts) -> Result<AssembledPiece, JsError> {
    use DeliveryPieceId::Cost as ID;
    const TITLE: &str = "Cost and duration";
    let s = facts.spend.as_ref();
    let usd = s.and_then(|s| s.usd);
    let duration = s.and_then(|s| s.duration_ms);
    let why = |note: Option<&JsString>| {
        filled(note).map_or_else(JsString::new, |note| cat!(" (", note, ")"))
    };
    let usd_note = why(s.and_then(|s| s.usd_note.as_ref()));
    let duration_note = why(s.and_then(|s| s.duration_note.as_ref()));
    let source = s.and_then(|s| s.source.as_ref());
    let mut missing: Vec<JsString> = Vec::new();
    if usd.is_none() {
        missing.push(cat!("what it cost", usd_note));
    }
    if duration.is_none() {
        missing.push(cat!("how long it took", duration_note));
    }
    let extra = Extra {
        missing,
        ..Extra::default()
    };
    if usd.is_none() && duration.is_none() {
        return Ok(piece(
            ID,
            TITLE,
            DeliveryPieceState::NotMeasured,
            "NOT MEASURED — neither the spend nor the elapsed time of this work was recorded against it.",
            or(source, "no spend facts were gathered for this package"),
            extra,
        ));
    }
    let cost = match usd {
        Some(usd) => cat!("$", fixed(usd, 2)?),
        None => cat!("cost NOT MEASURED", usd_note),
    };
    let took = match duration {
        Some(ms) => cat!(fixed(ms / 3_600_000.0, 1)?, " h wall clock"),
        None => cat!("duration NOT MEASURED", duration_note),
    };
    Ok(piece(
        ID,
        TITLE,
        DeliveryPieceState::Present,
        cat!(cost, ", ", took, "."),
        or(source, "the daemon's budget ledger"),
        extra,
    ))
}

//! `campaign/playthrough-scenarios.ts`: the scenario contract for `record.scenarios` in a
//! play-through verdict. No report means not-measured; a bare reached claim proves nothing.
//! Frame indices are zero-based in this verdict's captured-frame order.

use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::{JsError, JsString};

use super::scope::{cat, join, lower, trimmed};
use super::types::PlaythroughEvidence;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaythroughScenarioId {
    MenuToGame,
    Win,
    Lose,
    SaveLoad,
    SceneTransition,
}

/// Every scenario, in order, with its name.
pub const PLAYTHROUGH_SCENARIOS: [(PlaythroughScenarioId, &str); 5] = [
    (PlaythroughScenarioId::MenuToGame, "menu → game"),
    (PlaythroughScenarioId::Win, "win"),
    (PlaythroughScenarioId::Lose, "lose"),
    (PlaythroughScenarioId::SaveLoad, "save/load"),
    (PlaythroughScenarioId::SceneTransition, "scene transition"),
];

impl PlaythroughScenarioId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MenuToGame => "menu-to-game",
            Self::Win => "win",
            Self::Lose => "lose",
            Self::SaveLoad => "save-load",
            Self::SceneTransition => "scene-transition",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaythroughScenarioStatus {
    Reached,
    Refused,
    NotMeasured,
    NotReached,
}

impl PlaythroughScenarioStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reached => "reached",
            Self::Refused => "refused",
            Self::NotMeasured => "not-measured",
            Self::NotReached => "not-reached",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScenarioFrames {
    pub before: Option<f64>,
    pub after: Option<f64>,
}

/// Optional fields stay absent: zero and false are measurements, not defaults.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaythroughScenarioEvidence {
    pub reason: Option<JsString>,
    pub missing: Option<JsString>,
    pub outcome: Option<JsString>,
    /// menu-to-game: Menu -> Playing.
    pub from_state: Option<JsString>,
    pub to_state: Option<JsString>,
    /// scene-transition: between distinct observed scenes.
    pub from_scene: Option<JsString>,
    pub to_scene: Option<JsString>,
    /// Project-relative path of the save the run wrote and read back.
    pub artifact: Option<JsString>,
    pub save_id: Option<JsString>,
    pub loaded_save_id: Option<JsString>,
    pub saved_state_hash: Option<JsString>,
    pub loaded_state_hash: Option<JsString>,
    pub start_accepted: Option<bool>,
    pub reached: Option<bool>,
    pub reached_outcome: Option<bool>,
    pub transition_completed: Option<bool>,
    pub save_completed: Option<bool>,
    pub load_completed: Option<bool>,
    pub actions: Option<f64>,
    pub frames: Option<ScenarioFrames>,
}

/// Is this artifact a real save whose bytes hash to what the row claims?
pub type ArtifactExists<'a> = &'a dyn Fn(&JsString, Option<&JsString>) -> bool;

/// What the run left on disk, as opposed to what the file says about itself.
#[derive(Clone, Copy, Default)]
pub struct ScenarioEvidenceOnDisk<'a> {
    /// Frames actually captured beside this verdict.
    pub frames_on_disk: Option<f64>,
    /// Absent: nothing can be checked, which is never proof.
    pub artifact_exists: Option<ArtifactExists<'a>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaythroughScenarioResult {
    pub id: PlaythroughScenarioId,
    pub status: PlaythroughScenarioStatus,
    pub evidence: Option<PlaythroughScenarioEvidence>,
    pub reason: Option<JsString>,
}

/// The rows as the original's objects hold them: its key order, absent fields left out.
pub fn encode_scenarios(results: &[PlaythroughScenarioResult]) -> Value {
    Value::Array(results.iter().map(encode_result).collect())
}

fn encode_result(result: &PlaythroughScenarioResult) -> Value {
    let mut out = Object::new();
    out.insert("id", Value::from(result.id.as_str()));
    out.insert("status", Value::from(result.status.as_str()));
    if let Some(e) = &result.evidence {
        out.insert("evidence", encode_evidence(e));
    }
    if let Some(reason) = &result.reason {
        out.insert("reason", Value::String(reason.clone()));
    }
    Value::Object(out)
}

fn encode_evidence(e: &PlaythroughScenarioEvidence) -> Value {
    let mut out = Object::new();
    let texts = [
        ("reason", &e.reason),
        ("missing", &e.missing),
        ("outcome", &e.outcome),
        ("fromState", &e.from_state),
        ("toState", &e.to_state),
        ("fromScene", &e.from_scene),
        ("toScene", &e.to_scene),
        ("artifact", &e.artifact),
        ("saveId", &e.save_id),
        ("loadedSaveId", &e.loaded_save_id),
        ("savedStateHash", &e.saved_state_hash),
        ("loadedStateHash", &e.loaded_state_hash),
    ];
    for (key, value) in texts {
        if let Some(value) = value {
            out.insert(key, Value::String(value.clone()));
        }
    }
    let flags = [
        ("startAccepted", e.start_accepted),
        ("reached", e.reached),
        ("reachedOutcome", e.reached_outcome),
        ("transitionCompleted", e.transition_completed),
        ("saveCompleted", e.save_completed),
        ("loadCompleted", e.load_completed),
    ];
    for (key, value) in flags {
        if let Some(value) = value {
            out.insert(key, Value::Bool(value));
        }
    }
    if let Some(actions) = e.actions {
        out.insert("actions", Value::Number(actions));
    }
    if let Some(frames) = &e.frames {
        let mut seen = Object::new();
        for (key, value) in [("before", frames.before), ("after", frames.after)] {
            if let Some(value) = value {
                seen.insert(key, Value::Number(value));
            }
        }
        out.insert("frames", Value::Object(seen));
    }
    Value::Object(out)
}

/// The play-through evidence with its named scenarios.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScenarioPlaythroughEvidence {
    pub evidence: PlaythroughEvidence,
    pub scenarios: Option<Vec<PlaythroughScenarioResult>>,
}

impl std::ops::Deref for ScenarioPlaythroughEvidence {
    type Target = PlaythroughEvidence;

    fn deref(&self) -> &PlaythroughEvidence {
        &self.evidence
    }
}

impl std::ops::DerefMut for ScenarioPlaythroughEvidence {
    fn deref_mut(&mut self) -> &mut PlaythroughEvidence {
        &mut self.evidence
    }
}

fn whole(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_number)
        // `Number.isSafeInteger`.
        .filter(|&n| n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n))
}

fn said(row: &Object, key: &str) -> Option<JsString> {
    row.get(key)
        .and_then(Value::as_str)
        .filter(|s| !trimmed(s).is_empty())
        .cloned()
}

fn parse_evidence(row: &Object) -> PlaythroughScenarioEvidence {
    let flag = |key: &str| row.get(key).and_then(Value::as_bool);
    PlaythroughScenarioEvidence {
        reason: said(row, "reason"),
        missing: said(row, "missing"),
        outcome: said(row, "outcome"),
        from_state: said(row, "fromState"),
        to_state: said(row, "toState"),
        from_scene: said(row, "fromScene"),
        to_scene: said(row, "toScene"),
        artifact: said(row, "artifact"),
        save_id: said(row, "saveId"),
        loaded_save_id: said(row, "loadedSaveId"),
        saved_state_hash: said(row, "savedStateHash"),
        loaded_state_hash: said(row, "loadedStateHash"),
        start_accepted: flag("startAccepted"),
        reached: flag("reached"),
        reached_outcome: flag("reachedOutcome"),
        transition_completed: flag("transitionCompleted"),
        save_completed: flag("saveCompleted"),
        load_completed: flag("loadCompleted"),
        actions: whole(row.get("actions")),
        frames: row
            .get("frames")
            .and_then(Value::as_object)
            .map(|f| ScenarioFrames {
                before: whole(f.get("before")),
                after: whole(f.get("after")),
            }),
    }
}

fn is(value: &Option<JsString>, word: &str) -> bool {
    value
        .as_ref()
        .is_some_and(|v| v.units().iter().copied().eq(word.encode_utf16()))
}

/// REACHED needs explicit acceptance, observed reach, action and frames that exist.
fn reached(
    id: PlaythroughScenarioId,
    e: &PlaythroughScenarioEvidence,
    count: Option<&Value>,
    disk: &ScenarioEvidenceOnDisk<'_>,
) -> bool {
    let claimed = whole(count);
    let total = disk
        .frames_on_disk
        .map(|on_disk| claimed.unwrap_or(0.0).min(on_disk));
    let before = e.frames.and_then(|f| f.before);
    let after = e.frames.and_then(|f| f.after);
    if e.start_accepted != Some(true)
        || e.reached != Some(true)
        || e.actions.is_none_or(|a| a <= 0.0)
    {
        return false;
    }
    let (Some(total), Some(before), Some(after)) = (total, before, after) else {
        return false;
    };
    if before >= after || after >= total {
        return false;
    }
    let same = |a: &Option<JsString>, b: &Option<JsString>| a.is_some() && a == b;
    match id {
        PlaythroughScenarioId::MenuToGame => {
            is(&e.from_state, "Menu") && is(&e.to_state, "Playing")
        }
        PlaythroughScenarioId::Win => is(&e.outcome, "Won") && e.reached_outcome == Some(true),
        PlaythroughScenarioId::Lose => is(&e.outcome, "Lost") && e.reached_outcome == Some(true),
        PlaythroughScenarioId::SaveLoad => {
            e.save_completed == Some(true)
                && e.load_completed == Some(true)
                && same(&e.save_id, &e.loaded_save_id)
                && same(&e.saved_state_hash, &e.loaded_state_hash)
                && match (&e.artifact, disk.artifact_exists) {
                    (Some(artifact), Some(exists)) => exists(artifact, e.saved_state_hash.as_ref()),
                    _ => false,
                }
        }
        PlaythroughScenarioId::SceneTransition => {
            e.transition_completed == Some(true)
                && e.from_scene.is_some()
                && e.to_scene.is_some()
                && e.from_scene != e.to_scene
        }
    }
}

fn refused(e: &PlaythroughScenarioEvidence) -> bool {
    e.start_accepted == Some(false) || is(&e.outcome, "Refused") || e.missing.is_some()
}

/// Exactly one result per stable id. Any refusal wins over duplicates; otherwise ambiguous
/// duplicates and incomplete rows are not-reached.
pub fn parse_playthrough_scenarios(
    raw: Option<&Value>,
    frame_count: Option<&Value>,
    disk: &ScenarioEvidenceOnDisk<'_>,
) -> Vec<PlaythroughScenarioResult> {
    let rows: Vec<&Object> = raw
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_object)
        .collect();
    PLAYTHROUGH_SCENARIOS
        .iter()
        .map(|&(id, _)| {
            let wanted = JsString::from(id.as_str());
            let mut matches: Vec<PlaythroughScenarioEvidence> = rows
                .iter()
                .filter(|row| row.get("id").and_then(Value::as_str) == Some(&wanted))
                .map(|row| parse_evidence(row))
                .collect();
            let result = |status, evidence, reason| PlaythroughScenarioResult {
                id,
                status,
                evidence,
                reason,
            };
            if matches.is_empty() {
                return result(PlaythroughScenarioStatus::NotMeasured, None, None);
            }
            if let Some(denied) = matches.iter().find(|e| refused(e)) {
                let reason = denied
                    .reason
                    .clone()
                    .or_else(|| denied.missing.clone())
                    .unwrap_or_else(|| "runner refused the scenario".into());
                return result(
                    PlaythroughScenarioStatus::Refused,
                    Some(denied.clone()),
                    Some(reason),
                );
            }
            if matches.len() != 1 {
                return result(
                    PlaythroughScenarioStatus::NotReached,
                    None,
                    Some("duplicate scenario reports".into()),
                );
            }
            let evidence = matches.remove(0);
            if reached(id, &evidence, frame_count, disk) {
                return result(PlaythroughScenarioStatus::Reached, Some(evidence), None);
            }
            let reason = evidence.reason.clone().unwrap_or_else(|| {
                match disk.frames_on_disk {
                    None => {
                        "the captured frames beside the verdict were not inspected, so the frame \
                         claim proves nothing"
                    }
                    Some(0.0) => {
                        "the verdict claims captured frames but none are on disk beside it"
                    }
                    Some(_)
                        if id == PlaythroughScenarioId::SaveLoad && evidence.artifact.is_none() =>
                    {
                        "no save artifact was named, so only the producer's own word says the \
                         state came back"
                    }
                    Some(_) => {
                        "required observations or captured frames are missing or contradictory"
                    }
                }
                .into()
            });
            result(
                PlaythroughScenarioStatus::NotReached,
                Some(evidence),
                Some(reason),
            )
        })
        .collect()
}

/// Conservative mapping of whole, atomic GDD requirements: these flows only.
fn requirement_scenarios() -> [(PlaythroughScenarioId, crate::re::Pattern); 5] {
    [
        (
            PlaythroughScenarioId::MenuToGame,
            re!(
                r"^(?:menu (?:to )?(?:game|gameplay)|start (?:the )?game from (?:the )?(?:main )?menu)$",
                "u"
            ),
        ),
        (
            PlaythroughScenarioId::Win,
            re!(
                r"^(?:win|victory|win (?:the )?(?:game|session)|reach (?:a )?(?:win|victory)(?: state)?)$",
                "u"
            ),
        ),
        (
            PlaythroughScenarioId::Lose,
            re!(
                r"^(?:lose|defeat|lose (?:the )?(?:game|session)|reach (?:a )?(?:loss|defeat)(?: state)?)$",
                "u"
            ),
        ),
        (
            PlaythroughScenarioId::SaveLoad,
            re!(
                r"^(?:save (?:and )?load(?: (?:game|progress))?|save (?:and )?restore progress)$",
                "u"
            ),
        ),
        (
            PlaythroughScenarioId::SceneTransition,
            re!(
                r"^(?:scene transition|transition between scenes|change scenes)$",
                "u"
            ),
        ),
    ]
}

pub fn scenarios_for_requirement(
    requirement: &JsString,
) -> Result<Vec<PlaythroughScenarioId>, JsError> {
    let mut ids = Vec::new();
    for clause in requirement.units().split(|&u| u == u16::from(b';')) {
        let low = trimmed(&lower(&JsString::from_units(clause.to_vec())));
        let text = re!(r"[.!]$", "u").replace_u(low.units(), "")?;
        let text = re!(
            r"^(?:(?:the )?(?:player|game) )?(?:can|must|shall|should) ",
            "u"
        )
        .replace_u(&text, "")?;
        let text = re!(r"(?:→|->)", "gu").replace_u(&text, " to ")?;
        let text = re!(r"[-/]", "gu").replace_u(&text, " ")?;
        let text = re!(r"\s+", "gu").replace_u(&text, " ")?;
        let mut found = None;
        for (id, pattern) in requirement_scenarios() {
            if pattern.test_u(&text)? {
                found = Some(id);
                break;
            }
        }
        let Some(id) = found else {
            return Ok(Vec::new());
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

pub fn is_requirement_shown_by_playthrough(
    requirement: &JsString,
    verdict: Option<&ScenarioPlaythroughEvidence>,
) -> Result<bool, JsError> {
    let Some(verdict) = verdict else {
        return Ok(false);
    };
    if !verdict.found
        || verdict.ok != Some(true)
        || verdict.stale == Some(true)
        || verdict.unreadable == Some(true)
    {
        return Ok(false);
    }
    let ids = scenarios_for_requirement(requirement)?;
    Ok(!ids.is_empty()
        && ids.iter().all(|id| {
            let results: Vec<_> = verdict
                .scenarios
                .iter()
                .flatten()
                .filter(|row| row.id == *id)
                .collect();
            matches!(results.as_slice(), [one] if one.status == PlaythroughScenarioStatus::Reached)
        }))
}

/// One human-readable line per scenario, including names a legacy runner omits.
pub fn describe_playthrough_scenarios(verdict: Option<&ScenarioPlaythroughEvidence>) -> JsString {
    let results = verdict
        .filter(|v| v.found && v.stale != Some(true) && v.unreadable != Some(true))
        .and_then(|v| v.scenarios.as_ref());
    let mut lines: Vec<JsString> = PLAYTHROUGH_SCENARIOS
        .iter()
        .map(|&(id, name)| {
            let prefix = cat!("scenario ", id.as_str(), ": ");
            let result = results
                .and_then(|r| r.iter().find(|row| row.id == id))
                .filter(|r| r.status != PlaythroughScenarioStatus::NotMeasured);
            let Some(result) = result else {
                return cat!(prefix, "not measured — ", name);
            };
            if result.status == PlaythroughScenarioStatus::Reached {
                let frames = result.evidence.as_ref().and_then(|e| e.frames);
                let shown = |n: Option<f64>| n.map_or_else(|| "?".to_owned(), number_to_string);
                return cat!(
                    prefix,
                    "REACHED — ",
                    name,
                    " shown; frames #",
                    shown(frames.and_then(|f| f.before)),
                    " → #",
                    shown(frames.and_then(|f| f.after))
                );
            }
            let what = if result.status == PlaythroughScenarioStatus::Refused {
                "REFUSED"
            } else {
                "NOT REACHED"
            };
            let reason = result
                .reason
                .clone()
                .unwrap_or_else(|| "no reason recorded".into());
            cat!(prefix, what, " — ", name, "; ", reason)
        })
        .collect();
    if results.is_none_or(|r| {
        r.iter()
            .all(|row| row.status == PlaythroughScenarioStatus::NotMeasured)
    }) {
        lines.insert(0, "scenarios not measured".into());
    }
    join(&lines, "\n")
}

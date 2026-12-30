//! The coverage sprints' requirements: what one closes, which still need a sprint, which is art.

use sb_acceptance::campaign::model::{CampaignMilestone, MilestoneStatus};
use sb_js::{JsError, JsString, trim_units};

use super::ledger_sync::gap_key;
use crate::re::{Rx, js_regex};
use crate::units::{js, rest, units};

js_regex!(FROM_PROMPT, r"(?:^|\r?\n)- (.+?)\s*(?:\r?\n|$)", "");
js_regex!(TITLE_PREFIX, r"^Coverage completion \d+\.\d+ — ", "");
js_regex!(
    ART_GAP,
    r"\b(?:art|artwork|sprites?|textures?|mesh(?:es)?|materials?|shaders?|animations?|vfx|particles?|icons?|tilesets?|tilemaps?|portraits?|visuals?|graphics|illustrations?)\b",
    "i"
);
js_regex!(
    QUALIFIED_ART_GAP,
    r"\b(?:3-?d|low[- ]poly|character|creature|prop|environment)[\s-]models?\b|\bbackgrounds?[\s-](?:plates?|images?)\b",
    "i"
);

/// The requirement a coverage sprint exists to close, and whether it is an IDENTITY or a guess.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverageRequirement {
    pub text: JsString,
    pub identified: bool,
}

pub fn coverage_requirement_of(m: &CampaignMilestone) -> Result<CoverageRequirement, JsError> {
    if let Some(gap) = m.spec.coverage_gap.as_ref().filter(|g| !g.is_empty()) {
        return Ok(CoverageRequirement {
            text: gap.clone(),
            identified: true,
        });
    }
    let prompt = m.spec.prompt.units();
    if let Some(found) = FROM_PROMPT.exec(prompt)?
        && let Some(line) = found.group(prompt, 1)
    {
        return Ok(CoverageRequirement {
            text: js(line.to_vec()),
            identified: true,
        });
    }
    Ok(CoverageRequirement {
        text: js(TITLE_PREFIX.sub(m.spec.title.units(), "")?),
        identified: false,
    })
}

pub(crate) fn coverage_gap_of(m: &CampaignMilestone) -> Result<JsString, JsError> {
    Ok(coverage_requirement_of(m)?.text)
}

/// The requirements that still need a sprint: each named once, and none that a sprint already
/// covers. `reopen_completed`: a fresh audit outranks a finished sprint.
pub fn unscheduled_gaps(
    candidates: &[JsString],
    milestones: &[CampaignMilestone],
    reopen_completed: bool,
) -> Result<Vec<JsString>, JsError> {
    let suppresses = |status: MilestoneStatus| {
        if reopen_completed {
            matches!(status, MilestoneStatus::Pending | MilestoneStatus::Running)
        } else {
            status != MilestoneStatus::Failed
        }
    };
    let mut covered = Vec::new();
    for m in milestones {
        if m.spec.id.starts_with("mcov") && suppresses(m.status) {
            covered.push(gap_key(&coverage_gap_of(m)?)?);
        }
    }
    let mut seen: Vec<JsString> = Vec::new();
    let mut out = Vec::new();
    for item in candidates {
        let key = gap_key(item)?;
        if key.is_empty() || seen.contains(&key) || covered.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(item.clone());
    }
    Ok(out)
}

/// A gap the audit phrased as art: it goes first, because everything visible depends on it.
pub fn is_art_gap(item: &JsString) -> Result<bool, JsError> {
    Ok(ART_GAP.test(item.units())? || QUALIFIED_ART_GAP.test(item.units())?)
}

/// The GDD items a coverage-remediation sprint was appended to close, read back from its
/// own prompt.
pub(crate) fn coverage_gap_items(milestone: &CampaignMilestone) -> Vec<JsString> {
    if !milestone.spec.id.starts_with("mcov") {
        return Vec::new();
    }
    let marker = units("- ");
    let mut items: Vec<JsString> = Vec::new();
    for line in milestone
        .spec
        .prompt
        .units()
        .split(|&u| u == u16::from(b'\n'))
    {
        if line.starts_with(&marker) {
            items.push(js(trim_units(rest(line, 2)).to_vec()));
        } else if !items.is_empty() {
            break; // the block ends at its first non-item line
        }
    }
    items.retain(|item| !item.is_empty());
    items
}

/// `Math.min` of what is there.
pub(crate) fn min2(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (None, b) => b,
        (a, None) => a,
        (Some(a), Some(b)) if a.is_nan() || b.is_nan() => Some(f64::NAN),
        (Some(a), Some(b)) => Some(a.min(b)),
    }
}

/// `Math.max` of what is there.
pub(crate) fn max2(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (None, b) => b,
        (a, None) => a,
        (Some(a), Some(b)) if a.is_nan() || b.is_nan() => Some(f64::NAN),
        (Some(a), Some(b)) => Some(a.max(b)),
    }
}

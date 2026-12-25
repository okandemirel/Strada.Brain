//! `agents/autonomy/gdd-dimensionality.ts`: what the design asks for, against what the scenes
//! hold. This never refuses.

use sb_js::{JsError, JsString, trim_units};

use super::built_as_specified::BuiltAsSpecifiedReport;
use crate::re::Pattern;

#[derive(Clone, Debug, PartialEq)]
pub struct DimensionSignal {
    pub term: &'static str,
    pub count: usize,
    /// Where it is said, in the GDD's own words, so the reader can judge.
    pub excerpts: Vec<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DimensionalityDisclosure {
    /// The GDD states 3D somewhere.
    pub asks_for_3d: bool,
    pub signals: Vec<DimensionSignal>,
    /// Report lines: disclosure only.
    pub lines: Vec<JsString>,
}

/// Terms that state a game's dimensionality or camera projection, not its art style.
fn dimension_terms() -> [(&'static str, Pattern); 5] {
    [
        ("3D", re!(r"\b3-?D\b", "giu")),
        ("2D", re!(r"\b2-?D\b", "giu")),
        ("isometric", re!(r"\bisometric\b", "giu")),
        ("orthographic", re!(r"\borthographic\b", "giu")),
        ("perspective", re!(r"\bperspective\b", "giu")),
    ]
}

/// `…${text.slice(from, to).replace(/\s+/gu, " ").trim()}…` around a match, `around` units each
/// way.
pub(crate) fn excerpt(
    text: &[u16],
    index: usize,
    length: usize,
    around: usize,
) -> Result<JsString, JsError> {
    let from = index.saturating_sub(around);
    let to = text.len().min(index + length + around);
    let cut = text.get(from..to).unwrap_or_default();
    let collapsed = re!(r"\s+", "gu").0.with_borrow_mut(|r| {
        r.set_last_index(0);
        sb_js::jsre::try_replace(cut, r.engine(), &[u16::from(b' ')])
    })?;
    let mut out = JsString::new();
    out.push_str("…");
    out.push(&JsString::from_units(trim_units(&collapsed).to_vec()));
    out.push_str("…");
    Ok(out)
}

/// Every match of a `g` pattern, as index and length, up to the 5001st.
pub(crate) fn matches_of(pattern: Pattern, text: &[u16]) -> Result<Vec<(usize, usize)>, JsError> {
    pattern.0.with_borrow_mut(|r| {
        r.set_last_index(0);
        let mut found = Vec::new();
        while let Some(m) = r.engine().try_exec(text)? {
            found.push((m.index, m.end - m.index));
            if found.len() > 5_000 {
                break;
            }
        }
        Ok(found)
    })
}

pub(crate) fn line(parts: &str) -> JsString {
    let mut out = JsString::new();
    out.push_str(parts);
    out
}

pub fn describe_dimensionality(
    gdd_text: Option<&str>,
    report: &BuiltAsSpecifiedReport,
) -> Result<DimensionalityDisclosure, JsError> {
    let gdd_text = gdd_text.filter(|t| !t.is_empty());
    let mut signals = Vec::new();
    if let Some(gdd) = gdd_text {
        let units: Vec<u16> = gdd.encode_utf16().collect();
        for (term, pattern) in dimension_terms() {
            let found = matches_of(pattern, &units)?;
            let excerpts = found
                .iter()
                .take(2)
                .map(|&(index, length)| excerpt(&units, index, length, 70))
                .collect::<Result<Vec<_>, _>>()?;
            if !found.is_empty() {
                signals.push(DimensionSignal {
                    term,
                    count: found.len(),
                    excerpts,
                });
            }
        }
    }
    let asks_for_3d = signals.iter().any(|s| s.term == "3D");
    let done = |asks_for_3d, signals, lines| {
        Ok(DimensionalityDisclosure {
            asks_for_3d,
            signals,
            lines,
        })
    };

    if gdd_text.is_none() {
        let lines = vec![line(
            "Dimensionality: the GDD text was not readable, so what it asks for was NOT checked against the scenes.",
        )];
        return done(false, signals, lines);
    }
    if signals.is_empty() {
        let lines = vec![line(
            "Dimensionality: the GDD states none of 3D / 2D / isometric / orthographic / perspective — nothing to compare the scenes against.",
        )];
        return done(false, signals, lines);
    }

    let stated: Vec<String> = signals
        .iter()
        .map(|s| format!("{} ×{}", s.term, s.count))
        .collect();
    let mut lines = vec![line(&format!(
        "Dimensionality the GDD states: {}.",
        stated.join(", ")
    ))];
    // EVERY recorded excerpt, not the first match.
    for excerpt in signals
        .iter()
        .find(|s| s.term == "3D")
        .iter()
        .flat_map(|s| &s.excerpts)
    {
        let mut said = line("GDD says: ");
        said.push(excerpt);
        lines.push(said);
    }

    if !report.measured {
        lines.push(line(
            "Shipped scenes could not be measured, so this asks-vs-built comparison was NOT made.",
        ));
        return done(asks_for_3d, signals, lines);
    }

    let ortho: usize = report
        .shipped_scenes
        .iter()
        .map(|s| s.cameras_orthographic)
        .sum();
    let persp: usize = report
        .shipped_scenes
        .iter()
        .map(|s| s.cameras_perspective)
        .sum();
    let bound_models: std::collections::HashSet<&String> = report
        .shipped_scenes
        .iter()
        .flat_map(|s| &s.models_bound)
        .collect();
    let (mesh, sprite) = (
        report.shipped_mesh_renderers,
        report.shipped_sprite_renderers,
    );
    lines.push(line(&if asks_for_3d {
        format!(
            "The GDD asks for 3D; the shipped scenes contain {mesh} mesh renderer(s) and bind \
{} imported model(s), against {sprite} sprite renderer(s). \
The project holds {} imported model file(s). \
A 3D design can legitimately be met without mesh renderers — these are the counts, not a verdict.",
            bound_models.len(),
            report.art_inventory.models
        )
    } else {
        format!(
            "The GDD does not state 3D; the shipped scenes contain {mesh} mesh renderer(s) and {sprite} sprite renderer(s)."
        )
    }));
    lines.push(line(&format!(
        "Camera projection in the shipped scenes: {ortho} orthographic, {persp} perspective."
    )));
    done(asks_for_3d, signals, lines)
}

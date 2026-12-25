//! The GDD's own description of how the game should look.

use sb_js::trim_units;
use sb_js::{JsError, JsString};

/// Headings whose body describes how the game should look.
macro_rules! look_headings {
    () => {
        re!(
            r"^\s*(?:#{1,6}\s+)?(?:\d+[.\s]*)*\s*(art direction|visual (?:style|direction|identity)|look and feel|art style)\b",
            "i"
        )
    };
}
/// A body this short is a table-of-contents line, not a description.
const MIN_LOOK_CHARS: usize = 200;
/// …and the floor for a short section that plainly describes the look.
const MIN_SHORT_LOOK_CHARS: usize = 8;
/// How much of the section to carry into the prompt.
const MAX_LOOK_CHARS: usize = 2000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookDescription {
    pub found: bool,
    pub heading: Option<String>,
    pub line: Option<f64>,
    pub text: Option<JsString>,
    /// Why nothing usable was extracted, when found is false.
    pub reason: Option<String>,
}

/// The art direction a gate should judge against: the document's own section when it has one,
/// and otherwise the sentences of the document that talk about the look.
pub fn art_direction_text(
    look: Option<&LookDescription>,
    gdd_text: Option<&JsString>,
) -> Result<Option<JsString>, JsError> {
    if let Some(look) = look
        && look.found
        && let Some(text) = look.text.as_ref().filter(|t| !t.is_empty())
    {
        return Ok(Some(text.clone()));
    }
    let Some(gdd_text) = gdd_text else {
        return Ok(None);
    };
    let mut sentences: Vec<Vec<u16>> = Vec::new();
    for line in re!(r"(?<=[.!?])\s+|\n+", "").split_u(gdd_text.units())? {
        let t = trim_units(&line);
        // A heading is not a brief: markdown, numbered, or an ALL-CAPS fragment.
        let keep = if re!(r"^#{1,6}\s+\S", "").test_u(t)? || numbered_heading(t)? {
            false
        } else if !re!("[a-z]", "").test_u(t)? {
            !is_shouted_heading(t)?
        } else {
            true
        };
        if keep && !t.is_empty() && art_word(t)? {
            sentences.push(t.to_vec());
        }
    }
    Ok((!sentences.is_empty()).then(|| JsString::from_units(sentences.join(&u16::from(b' ')))))
}

/// A numbered section title, in any case.
fn numbered_heading(line: &[u16]) -> Result<bool, JsError> {
    re!(r"^\s*\d+[.)]\s+\p{Lu}[^.!?:;]{2,48}$", "u").test_u(line)
}

/// A rule, a divider, a row of dashes: structure, not prose.
fn structural_line(line: &[u16]) -> Result<bool, JsError> {
    re!(r"^\s*(?:[-*_=~]\s*){3,}$|^\s*\|[\s|:-]*\|\s*$", "").test_u(line)
}

/// Is this shouted line a title rather than an instruction?
fn is_shouted_heading(line: &[u16]) -> Result<bool, JsError> {
    if re!("[.!?]$", "").test_u(line)? {
        return Ok(false);
    }
    let words = re!(r"\s+", "").split_u(line)?;
    Ok(words.iter().filter(|w| !w.is_empty()).count() <= 6)
}

/// Words that make a sentence about the game's look rather than its play.
fn art_word(line: &[u16]) -> Result<bool, JsError> {
    re!(
        r"\b(?:art|artwork|arts|visual|visuals|sprite|sprites|palette|colour|color|colours|colors|monochrome|greyscale|grayscale|style|styles|aesthetic|illustration|illustrated|texture|textures|shading|shaded|pixel|painted|painting|watercolou?r|silhouette|line[- ]art)\b",
        "i"
    )
    .test_u(line)
}

struct Candidate {
    heading: String,
    line: usize,
    body: Vec<u16>,
}

fn markdown_heading(line: &[u16]) -> Result<bool, JsError> {
    re!(r"^\s*#{1,6}\s+\S", "").test_u(line)
}

fn strip_marker(line: &[u16]) -> Result<Vec<u16>, JsError> {
    re!(r"^\s*#{1,6}\s+", "").replace_u(line, "")
}

/// A body that is mostly numbered headings is a contents page, not a description.
fn is_prose(body: &[u16]) -> Result<bool, JsError> {
    let mut rows = 0_usize;
    let mut heading_rows = 0_usize;
    for line in body.split(|&u| u == u16::from(b'\n')) {
        let line = trim_units(line);
        if line.is_empty() {
            continue;
        }
        rows += 1;
        if re!(r"^\d+[.\s]", "").test_u(line)? && line.len() < 60 {
            heading_rows += 1;
        }
    }
    Ok(rows > 0 && (heading_rows as f64) / (rows as f64) < 0.5)
}

pub fn extract_look_description(gdd_text: impl Into<JsString>) -> Result<LookDescription, JsError> {
    let gdd_text: JsString = gdd_text.into();
    if trim_units(gdd_text.units()).is_empty() {
        return Ok(LookDescription {
            reason: Some("the GDD text was empty".to_owned()),
            ..LookDescription::default()
        });
    }
    let lines: Vec<&[u16]> = gdd_text.units().split(|&u| u == u16::from(b'\n')).collect();
    let mut candidates: Vec<Candidate> = Vec::new();

    for (i, line) in lines.iter().enumerate() {
        let Some(found) = look_headings!().exec_u(line)? else {
            continue;
        };
        let group = |m: &sb_js::jsre::Match, n: usize| -> Option<Vec<u16>> {
            let (from, to) = m.captures.get(n).copied().flatten()?;
            line.get(from..to).map(<[u16]>::to_vec)
        };
        // The art heading's own depth; a numbered top-level title counts as one.
        let heading_depth = match re!(r"^\s*(#{1,6})\s+", "").exec_u(line)? {
            Some(m) => group(&m, 1).map_or(1, |g| g.len()),
            None => 1,
        };
        let mut body: Vec<&[u16]> = Vec::new();
        let mut joined = 0_usize;
        for &next in lines.get(i + 1..).unwrap_or_default() {
            if joined >= MAX_LOOK_CHARS * 2 {
                break;
            }
            if numbered_heading(next)? {
                break;
            }
            // A sibling or parent heading ends the section; a deeper one belongs to it.
            if let Some(m) = re!(r"^\s*(#{1,6})\s+\S", "").exec_u(next)?
                && let Some((from, to)) = m.captures.get(1).copied().flatten()
                && to - from <= heading_depth
            {
                break;
            }
            joined += next.len() + usize::from(!body.is_empty());
            body.push(next);
        }
        let stripped = strip_marker(line)?;
        let inline = re!(r":\s*(\S.*)$", "")
            .exec_u(&stripped)?
            .and_then(|m| m.captures.get(1).copied().flatten())
            .and_then(|(from, to)| stripped.get(from..to))
            .map(|g| trim_units(g).to_vec())
            .filter(|g| !g.is_empty());
        let mut prose: Vec<&[u16]> = Vec::new();
        for &l in &body {
            if !markdown_heading(l)? && !structural_line(l)? {
                prose.push(l);
            }
        }
        let substantive = !trim_units(&prose.join(&u16::from(b'\n'))).is_empty();
        let mut without_markers = Vec::with_capacity(body.len());
        for &l in &body {
            without_markers.push(strip_marker(l)?);
        }
        let body_text = trim_units(&without_markers.join(&u16::from(b'\n'))).to_vec();
        let heading = group(&found, 1).unwrap_or_default();
        candidates.push(Candidate {
            heading: String::from_utf16_lossy(trim_units(&heading)),
            line: i + 1,
            // The inline brief is part of the description whether or not a body follows it.
            body: match inline {
                Some(mut inline) => {
                    inline.push(u16::from(b'\n'));
                    inline.extend_from_slice(&body_text);
                    trim_units(&inline).to_vec()
                }
                None if substantive => body_text,
                None => Vec::new(),
            },
        });
    }

    if candidates.is_empty() {
        return Ok(LookDescription {
            reason: Some("the GDD names no art-direction/visual-style section".to_owned()),
            ..LookDescription::default()
        });
    }

    // The last usable candidate wins, not the longest.
    let mut best: Option<&Candidate> = None;
    for c in &candidates {
        if (c.body.len() >= MIN_LOOK_CHARS || c.body.len() >= MIN_SHORT_LOOK_CHARS)
            && is_prose(&c.body)?
        {
            best = Some(c);
        }
    }
    let Some(best) = best else {
        return Ok(LookDescription {
            reason: Some(format!(
                "the {} art-direction heading(s) found held no prose — the longest was a \
                 contents listing or shorter than a description",
                candidates.len()
            )),
            ..LookDescription::default()
        });
    };
    let kept = best.body.len().min(MAX_LOOK_CHARS);
    Ok(LookDescription {
        found: true,
        heading: Some(best.heading.clone()),
        line: Some(best.line as f64),
        text: Some(JsString::from_units(
            best.body.get(..kept).unwrap_or_default().to_vec(),
        )),
        reason: None,
    })
}

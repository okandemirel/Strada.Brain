//! The document: lines, headings, sections.

use sb_js::{JsError, JsString};

use super::text::{collapse_space, js, lossy, trim, trim_end, trim_start};
use super::vocabulary::{Vocabulary, languages_of, vocabulary_for};
use crate::campaign::gdd_scope::{
    HeadingLine, is_trivial_heading, normalize_heading, parse_heading_line, section_asks_for_work,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LineKind {
    Blank,
    Heading,
    Code,
    Body,
}

pub(super) struct Line {
    pub index: usize,
    pub start: usize,
    pub raw: Vec<u16>,
    /// The line without bullets, list markers' decoration or surrounding blanks.
    pub text: Vec<u16>,
    pub text_start: usize,
    pub kind: LineKind,
    pub heading: Option<HeadingLine>,
}

pub(super) struct SectionRecord {
    pub start: usize,
    /// Non-apparatus headings, outermost first.
    pub path: Vec<JsString>,
    /// The innermost heading as spelled, apparatus or not.
    pub section: JsString,
    pub number: Option<String>,
    /// The innermost heading is document apparatus.
    pub apparatus: bool,
}

pub(super) struct Document {
    pub text: Vec<u16>,
    pub lines: Vec<Line>,
    pub sections: Vec<SectionRecord>,
    pub vocabulary: Vocabulary,
}

pub(super) fn bullet_re() -> crate::re::Pattern {
    re!(
        "^[\\s\u{a0}]*(?:(?:[•·▪◦‣●○■□➢►]|[*+-](?=\\s))[\\s\u{a0}]*)*",
        "u"
    )
}

fn json_line() -> crate::re::Pattern {
    re!(r#"^\s*(?:[{}[\]],?\s*$|[{[]\s*"|"[^"\n]*"\s*:)"#, "")
}

fn fence() -> crate::re::Pattern {
    re!(r"^\s*(?:```|~~~)", "")
}

pub(super) fn bullet_length(text: &[u16]) -> Result<usize, JsError> {
    Ok(bullet_re().exec_u(text)?.map_or(0, |m| m.end - m.index))
}

pub(super) fn read_document(text: &[u16]) -> Result<Document, JsError> {
    let vocabulary = vocabulary_for(&languages_of(text)?)?;
    let raw_lines: Vec<&[u16]> = text.split(|&u| u == u16::from(b'\n')).collect();
    let mut lines = Vec::new();
    let mut offset = 0;
    let mut fenced = false;
    for (index, with_cr) in raw_lines.iter().enumerate() {
        let raw = with_cr.strip_suffix(&[u16::from(b'\r')]).unwrap_or(with_cr);
        let start = offset;
        offset += with_cr.len() + 1;
        let bullet = bullet_length(raw)?;
        let trimmed = trim_end(raw.get(bullet..).unwrap_or_default());
        let lead = trimmed.len() - trim_start(trimmed).len();
        let body = trim(trimmed);
        let mut line = Line {
            index,
            start,
            raw: raw.to_vec(),
            text: body.to_vec(),
            text_start: start + bullet + lead,
            kind: LineKind::Body,
            heading: None,
        };
        if fence().test_u(raw)? {
            fenced = !fenced;
            line.kind = LineKind::Code;
        } else if fenced || json_line().test_u(raw)? {
            line.kind = LineKind::Code;
        } else if body.is_empty() {
            line.kind = LineKind::Blank;
        } else if let Some(heading) = heading_of(raw, &vocabulary)? {
            line.kind = LineKind::Heading;
            line.heading = Some(heading);
        }
        lines.push(line);
    }
    let sections = sections_of(&lines, &raw_lines)?;
    Ok(Document {
        text: text.to_vec(),
        lines,
        sections,
        vocabulary,
    })
}

/// A heading by gdd-scope's rules, except that a plain numbered line which reads as a sentence
/// is a list item.
fn heading_of(raw: &[u16], vocabulary: &Vocabulary) -> Result<Option<HeadingLine>, JsError> {
    let Some(heading) = parse_heading_line(js(raw))? else {
        return Ok(None);
    };
    let markdown = re!(r"^\s{0,3}#", "").test_u(raw)?;
    let title = heading.title.units();
    if !markdown
        && (re!(r"[.!?:;,]$", "").test_u(title)?
            || title.contains(&u16::from(b';'))
            || vocabulary.modal.test(title)?)
    {
        return Ok(None);
    }
    Ok(Some(heading))
}

fn sections_of(lines: &[Line], raw_lines: &[&[u16]]) -> Result<Vec<SectionRecord>, JsError> {
    let headings: Vec<&Line> = lines
        .iter()
        .filter(|l| l.kind == LineKind::Heading)
        .collect();
    // A document's own title is the one top-level markdown heading that opens it.
    let mut top_level = Vec::new();
    for line in &headings {
        if re!(r"^\s{0,3}#\s", "").test_u(&line.raw)? {
            top_level.push(line.index);
        }
    }
    let title = match (top_level.as_slice(), headings.first()) {
        ([only], Some(first)) if first.index == *only => Some(*only),
        _ => None,
    };
    let raw_lines: Vec<JsString> = raw_lines.iter().map(|l| js(l)).collect();
    let mut records = vec![SectionRecord {
        start: 0,
        path: Vec::new(),
        section: JsString::default(),
        number: None,
        apparatus: false,
    }];
    let mut stack: Vec<(JsString, usize, bool)> = Vec::new();
    for line in headings {
        let Some(heading) = line.heading.as_ref() else {
            continue;
        };
        let normalized = normalize_heading(&lossy(heading.title.units()))?;
        let apparatus =
            is_trivial_heading(&normalized)? && !section_asks_for_work(&raw_lines, line.index)?;
        while stack.last().is_some_and(|e| e.1 >= heading.level) {
            stack.pop();
        }
        stack.push((
            heading.title.clone(),
            heading.level,
            apparatus || title == Some(line.index),
        ));
        records.push(SectionRecord {
            start: line.start,
            path: stack.iter().filter(|e| !e.2).map(|e| e.0.clone()).collect(),
            section: heading.title.clone(),
            number: heading.number.clone(),
            apparatus,
        });
    }
    Ok(records)
}

pub(super) fn section_at(doc: &Document, offset: usize) -> &SectionRecord {
    let after = doc.sections.partition_point(|r| r.start <= offset);
    &doc.sections[after.saturating_sub(1)]
}

pub(super) fn line_number_at(doc: &Document, offset: usize) -> usize {
    let after = doc.lines.partition_point(|l| l.start <= offset);
    doc.lines
        .get(after.wrapping_sub(1))
        .map_or(1, |l| l.index + 1)
}

/// The document's words between two offsets, whitespace folded.
pub(super) fn verbatim(doc: &Document, start: usize, end: usize) -> Vec<u16> {
    let folded = collapse_space(super::text::slice(&doc.text, start, end));
    trim(&folded).to_vec()
}

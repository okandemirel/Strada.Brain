//! Normative sentences, quantities and outcomes.

use std::collections::HashSet;

use sb_js::JsError;

use super::Candidate;
use super::tables::cells_of;
use crate::campaign::requirement_rows::document::{Document, LineKind, section_at, verbatim};
use crate::campaign::requirement_rows::quantity::quantities_in;
use crate::campaign::requirement_rows::text::{trim, trim_start};
use crate::campaign::scope_types::RequirementKind;

/// Abbreviations whose full stop does not end a sentence.
fn abbreviation() -> crate::re::Pattern {
    re!(
        r"(?:^|[\s(])(?:e\.g|i\.e|etc|vs|approx|cf|fig|no|nr|z\.\s?b|d\.\s?h|bzw|örn|vb|p\.\s?ej|p\.\s?ex|incl|ca|esp)\.$",
        "iu"
    )
}

fn sentences_of(text: &[u16], offset: usize) -> Result<Vec<(Vec<u16>, usize)>, JsError> {
    let mut out = Vec::new();
    let mut begin = 0;
    let mut push = |begin: usize, end: usize| {
        let piece = &text[begin..end];
        let lead = piece.len() - trim_start(piece).len();
        let body = trim(piece);
        if !body.is_empty() {
            out.push((body.to_vec(), offset + begin + lead));
        }
    };
    let ends = re!(r#"[.!?]+(?=\s+["“'(«¿¡]?[\p{Lu}\p{N}])"#, "gu").all_u(text)?;
    for m in ends {
        if abbreviation().test_u(&text[begin..m.end])? {
            continue;
        }
        push(begin, m.end);
        begin = m.end;
    }
    push(begin, text.len());
    Ok(out)
}

/// Every line no other shape took.
pub(in crate::campaign::requirement_rows) fn sentence_rows(
    doc: &Document,
    consumed: &HashSet<usize>,
) -> Result<Vec<Candidate>, JsError> {
    let mut out = Vec::new();
    let vocabulary = &doc.vocabulary;
    let table_rule = re!(r"^\|?\s*:?-{3,}", "");
    for line in &doc.lines {
        if line.kind != LineKind::Body
            || consumed.contains(&line.index)
            || table_rule.test_u(&line.text)?
        {
            continue;
        }
        if section_at(doc, line.text_start).apparatus {
            continue;
        }
        let segments = cells_of(line).unwrap_or_else(|| vec![(line.text.clone(), line.text_start)]);
        for (segment, segment_start) in &segments {
            for (sentence, start) in sentences_of(segment, *segment_start)? {
                if re!(r"\p{L}{2,}", "gu").all_u(&sentence)?.len() < 3 {
                    continue;
                }
                let normative = vocabulary.modal.test(&sentence)?;
                let quantified = !quantities_in(&sentence)?.is_empty();
                let outcome =
                    vocabulary.outcome.test(&sentence)? && vocabulary.condition.test(&sentence)?;
                let flow = outcome || re!(r"→|->|=>", "g").all_u(&sentence)?.len() >= 2;
                if !normative && !quantified && !flow {
                    continue;
                }
                let end = start + sentence.len();
                out.push(Candidate {
                    kind: flow.then_some(RequirementKind::Flow),
                    ..Candidate::plain(verbatim(doc, start, end), start, end)
                });
            }
        }
    }
    Ok(out)
}

//! The design among the documents the message names, and whether the build starts from it at
//! once.

use sb_js::{JsError, trim_units};

use super::aim::{Aim, aim_at};
use super::clause_index::{Span, document_ends_its_clause};
use super::document_names::{
    is_build_instructions, is_never_the_design, is_support_document, name_says_design,
    refers_to_gdd, speaks_of_the_gdd_in,
};
use super::lexicon::{
    INLINE_DESIGN_MARKER_RES, MIN_IDEA_LENGTH, NAMED_TOGETHER_RE, SAYS_WHAT_IT_HOLDS_RE,
};
use super::request::{Request, turned_away_in, whole_game_request_in};
use super::scanner::{NamedDocument, Reading, Text, document_text_of, prose_of, without_documents};
use crate::re::Rx;
use crate::units::{rest, sl};

/// The document a build is to be made from, whether it starts at once, and the others the
/// message offered.
pub(crate) struct Design {
    pub(crate) path: Vec<u16>,
    pub(crate) now: bool,
    pub(crate) others: Vec<Vec<u16>>,
}

/// `designAmong`'s three answers.
pub(crate) enum Among {
    /// `undefined`.
    Nothing,
    /// `null`: the build is the player build, and there is no campaign.
    PlayerBuild,
    Design(Design),
}

/// `docs` are the offered ones by position in `named`; `design` is one of them.
fn offered(named: &[NamedDocument], docs: &[usize], design: usize, now: bool) -> Among {
    let path = named
        .get(design)
        .map(|d| d.path.clone())
        .unwrap_or_default();
    Among::Design(Design {
        path,
        now,
        others: docs
            .iter()
            .filter(|&&i| i != design)
            .filter_map(|&i| named.get(i).map(|d| d.path.clone()))
            .collect(),
    })
}

/// "P and Q", "P ve Q": named together, aimed at together.
fn spread(
    text: &[u16],
    named: &[NamedDocument],
    aims: &mut [Option<Aim>],
    from: usize,
    to: usize,
) -> Result<(), JsError> {
    let (left, right) = if from < to { (from, to) } else { (to, from) };
    let Some(aim) = aims.get(from).copied().flatten() else {
        return Ok(());
    };
    if aims.get(to).copied().flatten().is_some() {
        return Ok(());
    }
    let (Some(left), Some(right), Some(target)) =
        (named.get(left), named.get(right), named.get(to))
    else {
        return Ok(());
    };
    if !NAMED_TOGETHER_RE.test(sl(text, left.end, right.at))? {
        return Ok(());
    }
    let span = Span {
        at: target.at,
        end: target.end,
    };
    if document_ends_its_clause(text, span)?
        && let Some(slot) = aims.get_mut(to)
    {
        *slot = Some(Aim {
            request: aim.request,
            called_gdd: false,
        });
    }
    Ok(())
}

pub(crate) fn design_among(
    reading: &mut Reading,
    text: &Text,
    named: &[NamedDocument],
) -> Result<Among, JsError> {
    if named.is_empty() {
        return Ok(Among::Nothing);
    }
    let prose = document_text_of(&prose_of(text, Some(named))?);
    let request = whole_game_request_in(reading, &prose)?;
    // A document the message rules out is aimed at by nothing.
    let mut away = Vec::with_capacity(named.len());
    for doc in named {
        away.push(turned_away_in(reading, &prose, doc.at, doc.end, false)?);
    }
    let mut aims = Vec::with_capacity(named.len());
    for (doc, &away) in named.iter().zip(&away) {
        aims.push(if away {
            None
        } else {
            let span = Span {
                at: doc.at,
                end: doc.end,
            };
            aim_at(reading, text, &prose, span, request)?
        });
    }
    // One sweep each way reaches every document of a chain.
    for i in 1..named.len() {
        spread(text, named, &mut aims, i - 1, i)?;
    }
    for i in (1..named.len()).rev() {
        spread(text, named, &mut aims, i, i - 1)?;
    }
    let is_aimed = |i: usize| aims.get(i).is_some_and(Option::is_some);
    let aimed: Vec<usize> = (0..named.len()).filter(|&i| is_aimed(i)).collect();
    let path = |i: usize| named.get(i).map_or(&[][..], |d| d.path.as_slice());
    let mut designs = Vec::new();
    for &i in &aimed {
        if refers_to_gdd(path(i))? || !is_support_document(path(i))? {
            designs.push(i);
        }
    }
    if let Some(&first) = designs.first() {
        let mut design = first;
        for &i in &designs {
            if refers_to_gdd(path(i))? {
                design = i;
                break;
            }
        }
        let aim = aims.get(design).copied().flatten();
        let mut now = false;
        if designs.len() == 1
            && let Some(aim) = aim
            && aim.request == Request::Firm
        {
            now = aim.called_gdd || name_says_design(path(design))?;
        }
        return Ok(offered(named, &designs, design, now));
    }
    let mut player_build = !aimed.is_empty();
    for &i in &aimed {
        if !is_build_instructions(path(i))? {
            player_build = false;
            break;
        }
    }
    // A design the message names is offered, not redrafted.
    if request.is_some() && aimed.is_empty() {
        let mut design_named = Vec::new();
        for (i, doc) in named.iter().enumerate() {
            if away.get(i) == Some(&false)
                && (refers_to_gdd(&doc.path)? || name_says_design(&doc.path)?)
                && SAYS_WHAT_IT_HOLDS_RE.test(rest(text, doc.end))?
            {
                design_named.push(i);
            }
        }
        if let Some(&first) = design_named.first() {
            return Ok(offered(named, &design_named, first, false));
        }
    }
    let nothing = if player_build {
        Among::PlayerBuild
    } else {
        Among::Nothing
    };
    let others_text = without_documents(text, named);
    if request.is_none()
        || !(speaks_of_the_gdd_in(reading, &others_text)?
            || trim_units(&others_text).len() < MIN_IDEA_LENGTH)
    {
        return Ok(nothing);
    }
    let beside: Vec<usize> = (0..named.len()).filter(|&i| !is_aimed(i)).collect();
    let candidates: Vec<usize> = beside
        .iter()
        .copied()
        .filter(|&i| away.get(i) == Some(&false))
        .collect();
    let mut gdds = Vec::new();
    for &i in &candidates {
        if refers_to_gdd(path(i))? {
            gdds.push(i);
        }
    }
    if let Some(&first) = gdds.first() {
        return Ok(offered(named, &gdds, first, false));
    }
    if aimed.is_empty() {
        return Ok(Among::Nothing);
    }
    let mut others = Vec::new();
    for &i in &candidates {
        if !is_support_document(path(i))? {
            others.push(i);
        }
    }
    if let Some(&first) = others.first() {
        return Ok(offered(named, &others, first, false));
    }
    for &i in &beside {
        if !is_support_document(path(i))? {
            return Ok(Among::Nothing);
        }
    }
    if player_build {
        return Ok(Among::PlayerBuild);
    }
    for &i in &aimed {
        if !is_never_the_design(path(i))? {
            return Ok(offered(named, &[i], i, false));
        }
    }
    Ok(Among::Nothing)
}

/// The design written inside the message, after a "GDD:" marker: the whole message, when enough
/// follows the marker.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn inline_design_in(text: &[u16]) -> Result<Option<Vec<u16>>, JsError> {
    let mut markers = Vec::new();
    for re in INLINE_DESIGN_MARKER_RES {
        if let Some(m) = re.exec(text)? {
            markers.push(m);
        }
    }
    markers.sort_by_key(|m| m.index);
    let Some(marker) = markers.first() else {
        return Ok(None);
    };
    let after = trim_units(rest(text, marker.end));
    Ok((after.len() >= MIN_IDEA_LENGTH).then(|| text.to_vec()))
}

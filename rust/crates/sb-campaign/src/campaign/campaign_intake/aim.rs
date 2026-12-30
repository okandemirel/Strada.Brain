//! How a build the message asks for is aimed at a document.

use sb_js::JsError;

use super::clause_index::{Span, document_ends_its_clause, ends_its_clause};
use super::document_names::without_code_files;
use super::lexicon::{
    BUILDS_FROM_NEXT_RE, BUILDS_FROM_PREVIOUS_RE, BUILDS_THE_GDD_RE, BY_DOCUMENT_AFTER_RE,
    DESIGN_NAMES_NEXT_RE, GAME_BEFORE_RE, GAME_IN_PREVIOUS_RE, GDD_NAMES_NEXT_RES,
    GDD_REFERENCES_RES,
};
use super::request::{Request, defect_reported_after, request_at, turned_away_in};
use super::scanner::{Reading, Text, document_text_of, exec_before, test_before};
use crate::re::Rx;
use crate::units::rest;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Aim {
    /// How firmly the build aimed at the document is asked for.
    pub(crate) request: Request,
    /// The build's own clause calls the document the GDD, whatever its name.
    pub(crate) called_gdd: bool,
}

/// A build whose own sentence goes on to report a failure is the gate's case, never an
/// immediate campaign.
fn soften(after: &[u16], aim: Aim) -> Result<Aim, JsError> {
    Ok(if defect_reported_after(after)? {
        Aim {
            request: Request::Tentative,
            ..aim
        }
    } else {
        aim
    })
}

/// How a build the message asks for is aimed at the document at `doc`, when it is, and only
/// when the document ends its clause.
pub(crate) fn aim_at(
    reading: &mut Reading,
    text: &Text,
    prose: &Text,
    doc: Span,
    request: Option<Request>,
) -> Result<Option<Aim>, JsError> {
    let after = rest(text, doc.end);
    if let Some(before) = exec_before(&BUILDS_FROM_NEXT_RE, text, doc.at)?
        && let Some(asked) = request_at(reading, prose, before.index, doc.at)?
        && document_ends_its_clause(text, doc)?
    {
        let called_gdd = before.has_named("gdd") || before.has_named("calledGdd");
        return Ok(Some(soften(
            after,
            Aim {
                request: asked,
                called_gdd,
            },
        )?));
    }
    if let Some(game) = GAME_IN_PREVIOUS_RE.exec(after)?
        && let Some(asked) = request_at(reading, prose, doc.at, doc.end + game.end)?
        && ends_its_clause(rest(after, game.end))?
    {
        let aim = Aim {
            request: asked,
            called_gdd: false,
        };
        return Ok(Some(soften(rest(after, game.end), aim)?));
    }
    if let Some(next) = BUILDS_FROM_PREVIOUS_RE.exec(after)? {
        let verb = next.group(after, 1).map_or(0, <[u16]>::len);
        if let Some(asked) = request_at(
            reading,
            prose,
            doc.end + next.end - next.index - verb,
            doc.end + next.end - next.index,
        )? {
            let aim = Aim {
                request: asked,
                called_gdd: false,
            };
            return Ok(Some(soften(rest(after, next.end - next.index), aim)?));
        }
    }
    if let Some(object) = exec_before(&GAME_BEFORE_RE, text, doc.at)?
        && let Some(verb) = BY_DOCUMENT_AFTER_RE.exec(after)?
        && let Some(asked) = request_at(reading, prose, object.index, doc.end + verb.end)?
        && ends_its_clause(rest(after, verb.end))?
    {
        let aim = Aim {
            request: asked,
            called_gdd: false,
        };
        return Ok(Some(soften(rest(after, verb.end), aim)?));
    }
    let Some(request) = request else {
        return Ok(None);
    };
    let mut called = false;
    for re in GDD_NAMES_NEXT_RES
        .into_iter()
        .chain([&DESIGN_NAMES_NEXT_RE])
    {
        if test_before(re, text, doc.at)? {
            called = true;
            break;
        }
    }
    if called && document_ends_its_clause(text, doc)? {
        let aim = Aim {
            request,
            called_gdd: false,
        };
        return Ok(Some(soften(after, aim)?));
    }
    Ok(None)
}

/// How firmly a build is aimed plainly at "the GDD" the message speaks of, when one is.
pub(crate) fn aim_at_the_gdd(
    reading: &mut Reading,
    text: &[u16],
    request: Request,
) -> Result<Option<Request>, JsError> {
    let words = document_text_of(&without_code_files(text)?);
    let mut references = Vec::new();
    for re in GDD_REFERENCES_RES {
        for m in re.all(&words)? {
            references.push(Span {
                at: m.index,
                end: m.end,
            });
        }
    }
    let mut live = Vec::new();
    for reference in references {
        if !turned_away_in(reading, &words, reference.at, reference.end, false)? {
            live.push(reference);
        }
    }
    let mut aimed = Vec::new();
    for reference in live {
        let aim = aim_at(reading, &words, &words, reference, Some(request))?;
        aimed.push(aim.map(|aim| aim.request));
    }
    for m in BUILDS_THE_GDD_RE.all(&words)? {
        if ends_its_clause(rest(&words, m.end))? {
            aimed.push(request_at(reading, &words, m.index, m.end)?);
        }
    }
    Ok(if aimed.contains(&Some(Request::Firm)) {
        Some(Request::Firm)
    } else {
        aimed.into_iter().flatten().next()
    })
}

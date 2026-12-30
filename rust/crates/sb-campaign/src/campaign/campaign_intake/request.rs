//! Whether a whole-game build is asked for, turned down or asked about, and what the message as
//! a whole means.

use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_js::{JsError, JsString, trim_units};

use super::aim::aim_at_the_gdd;
use super::clause_index::{clause_start, sentence_before, sentence_start};
use super::design_select::{Design, Among, design_among, inline_design_in};
use super::document_names::{named_documents_in, speaks_of_the_gdd_in};
use super::lexicon::{
    A_NEW_GAME_RE, ASKS_ABOUT_RE, BEFORE_WINDOW, BESIDE_A_COLON_RE, BUILD_INTENTS_RE,
    BUILD_REPORTED_RE, CLAUSE_BREAK_RE, DANGLING_NOT_RE, DEFECT_REPORTED_RE, ENDS_ITS_CLAUSE_RE,
    ENGLISH_BUILD_VERB_RE, GAME_MADE_INTO_RE, MIN_IDEA_LENGTH, NOT_THERE_AFTER_RE,
    ORDER_OPENER_MAX, ORDER_OPENER_RE, PAUSE_RE, POLITE_REQUEST_RE, QUESTION_OPENER_RE,
    SENTENCE_BREAK_RE, TENTATIVE_REQUEST_RE, TR_MADE_INTO_OR_FIXED_RE, TR_WISH_RE,
    TURNS_AWAY_AFTER_RE, TURNS_AWAY_BEFORE_RE, TURNS_DOWN_RE, WHOLE_GAME_BUILDS_RE,
};
use super::scanner::{
    Reading, Text, count_below, document_text_of, prose_of, without_documents,
    without_markup,
};
use crate::Error;
use crate::campaign::campaign_attached_design::{attached_design_intent, unread_document_in};
use crate::re::{Key, Rx, js_regex};
use crate::units::{js, sl};

/// What a message asks a campaign for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CampaignIntent {
    Idea {
        idea_text: JsString,
    },
    /// `confirm`: nothing plainly asks to build from it, so the user confirms the document at
    /// the approval gate first.
    GddAttachment {
        gdd_text: JsString,
        source_name: String,
        confirm: bool,
        others: Option<Vec<String>>,
    },
    /// Build at once from the document the message named, or with no path the newest GDD under
    /// docs/.
    GddFromDocs {
        path: Option<JsString>,
    },
    /// A whole-game build pointed at a document in any other form: confirmed first.
    GddToConfirm {
        path: Option<JsString>,
        others: Option<Vec<JsString>>,
    },
    /// A document arrived with the request but no design could be read from it.
    GddUnreadable {
        source_name: String,
        reason: String,
    },
}

/// How firmly a build is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Firm,
    Tentative,
}

/// The campaign a message asks for, if it asks for one.
///
/// # Errors
///
/// What the document extractor throws for an attachment, and a pattern that runs out of V8's
/// stack.
pub fn detect_campaign_intent(msg: &IncomingMessage) -> Result<Option<CampaignIntent>, Error> {
    let text = trim_units(msg.text.units()).to_vec();

    // 1. GDD as an attachment: the strongest signal.
    if let Some(attached) = attached_design_intent(msg, &text)? {
        return Ok(attached);
    }

    // A document that arrived but could not be read is not a reason to build another design.
    let Some(intent) = intent_from_text(&text)? else {
        return Ok(None);
    };
    Ok(Some(unread_document_in(msg)?.unwrap_or(intent)))
}

/// Steps 2 and 3: what the message's own text asks for.
fn intent_from_text(text: &[u16]) -> Result<Option<CampaignIntent>, JsError> {
    let mut reading = Reading::default();
    let plain = without_markup(text)?;
    let named = named_documents_in(&plain)?;
    let prose = document_text_of(&prose_of(&plain, Some(&named))?);
    if build_request(&mut reading, &prose)?.is_none() {
        return Ok(None);
    }

    // 2. "Build the game in the GDD": the design already lives in the repo. Only a whole-game
    // build aimed at it makes a path the design.
    let request = whole_game_request_in(&mut reading, &prose)?;
    if !named.is_empty() && request.is_none() {
        return Ok(None);
    }
    let describes_a_game = request.is_some() || A_NEW_GAME_RE.test(&prose)?;
    let plain: Text = document_text_of(&plain);
    match design_among(&mut reading, &plain, &named)? {
        Among::PlayerBuild => return Ok(None),
        Among::Design(design) => {
            return Ok(Some(if design.now {
                CampaignIntent::GddFromDocs {
                    path: Some(js(design.path)),
                }
            } else {
                to_confirm(design)
            }));
        }
        Among::Nothing => {}
    }
    // A document the message only mentions is no part of what it asks for.
    let rest = without_documents(&plain, &named);
    if speaks_of_the_gdd_in(&mut reading, &rest)? {
        // Design text written in the message is the design.
        let inline = inline_design_in(text)?;
        if let Some(inline) = inline
            && describes_a_game
        {
            return Ok(Some(CampaignIntent::Idea {
                idea_text: js(inline),
            }));
        }
        // "The GDD" is a pointer too, held to the rule a path is.
        let Some(request) = request else {
            return Ok(None);
        };
        return Ok(Some(
            if aim_at_the_gdd(&mut reading, &rest, request)? == Some(Request::Firm) {
                CampaignIntent::GddFromDocs { path: None }
            } else {
                CampaignIntent::GddToConfirm {
                    path: None,
                    others: None,
                }
            },
        ));
    }

    if trim_units(&rest).len() < MIN_IDEA_LENGTH || !describes_a_game {
        return Ok(None);
    }

    // 3. A written game idea with build intent.
    Ok(Some(CampaignIntent::Idea {
        idea_text: js(text.to_vec()),
    }))
}

/// The gate's note on the other documents offered: a few by name.
#[must_use]
pub fn also_offered(how: &str, others: &[JsString]) -> JsString {
    if others.is_empty() {
        return JsString::new();
    }
    let more = if others.len() > 5 {
        format!(" and {} more", others.len() - 5)
    } else {
        String::new()
    };
    let mut out = JsString::new();
    out.push_str(&format!(" You also {how} "));
    for (i, path) in others.iter().take(5).enumerate() {
        out.push_str(if i == 0 { "`" } else { ", `" });
        out.push(path);
        out.push_str("`");
    }
    out.push_str(&more);
    out.push_str(".");
    out
}

fn to_confirm(design: Design) -> CampaignIntent {
    CampaignIntent::GddToConfirm {
        path: Some(js(design.path)),
        others: (!design.others.is_empty()).then(|| design.others.into_iter().map(js).collect()),
    }
}

js_regex!(TURKISH_QUESTION_RE, r"m[ıiuü]s[ıiuü]n", "iu");

/// Whether the build written at `at`..`end` is asked for, not turned down or asked about.
fn build_is_asked(
    reading: &mut Reading,
    prose: &Text,
    at: usize,
    end: usize,
) -> Result<bool, JsError> {
    let clause = clause_start(reading, prose, at)?;
    let sentence = sentence_start(reading, prose, at)?;
    if reading.matches_inside(prose, &TURNS_DOWN_RE, clause, at)?
        || reading.matches_inside(prose, &ASKS_ABOUT_RE, clause, at)?
        || QUESTION_OPENER_RE.test(sl(prose, clause, at))?
        || reading.matches_inside(prose, &DANGLING_NOT_RE, sentence, at)?
    {
        return Ok(false);
    }
    // A question mark that closes the build's own clause asks about it; one past a comma
    // belongs to another clause.
    let ends = reading.matches_of(prose, &SENTENCE_BREAK_RE)?;
    let close = ends.at.get(count_below(&ends.at, end)).copied();
    let Some(close) = close else {
        return Ok(true);
    };
    if prose.get(close) != Some(&u16::from(b'?'))
        || reading.matches_inside(prose, &PAUSE_RE, end, close)?
    {
        return Ok(true);
    }
    Ok(POLITE_REQUEST_RE.test(sl(prose, sentence, at))?
        || TURKISH_QUESTION_RE.test(sl(prose, at, end))?)
}

pub(crate) fn request_at(
    reading: &mut Reading,
    prose: &Text,
    at: usize,
    end: usize,
) -> Result<Option<Request>, JsError> {
    if TENTATIVE_REQUEST_RE.test(&sentence_before(reading, prose, at)?)? {
        return Ok(Some(Request::Tentative));
    }
    if !build_is_asked(reading, prose, at, end)? {
        return Ok(None);
    }
    if !ENGLISH_BUILD_VERB_RE.test(sl(prose, at, at + 12))? {
        return Ok(Some(if TR_WISH_RE.test(sl(prose, at, end))? {
            Request::Tentative
        } else {
            Request::Firm
        }));
    }
    // An opener is a few words: a longer run before the verb is read no further.
    let clause = clause_start(reading, prose, at)?;
    Ok(Some(
        if at.saturating_sub(clause) <= ORDER_OPENER_MAX
            && ORDER_OPENER_RE.test(sl(prose, clause, at))?
        {
            Request::Firm
        } else {
            Request::Tentative
        },
    ))
}

/// What a match is held to before it counts.
type Counts = dyn Fn(&[u16], usize, usize) -> Result<bool, JsError>;

/// The firmest request among the builds `re` finds in the prose that `counts` keeps.
fn strongest_request(
    reading: &mut Reading,
    prose: &Text,
    re: &'static Key,
    counts: &Counts,
) -> Result<Option<Request>, JsError> {
    let mut found = None;
    for m in re.all(prose)? {
        if !counts(prose, m.index, m.end)? {
            continue;
        }
        let request = request_at(reading, prose, m.index, m.end)?;
        if request == Some(Request::Firm) {
            return Ok(request);
        }
        found = found.or(request);
    }
    Ok(found)
}

js_regex!(MAKE_RE, r"^make", "iu");

/// A whole-game build the message asks for, not reported nor made into something.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn whole_game_request(prose: &[u16]) -> Result<Option<Request>, JsError> {
    whole_game_request_in(&mut Reading::default(), &document_text_of(prose))
}

pub(crate) fn whole_game_request_in(
    reading: &mut Reading,
    prose: &Text,
) -> Result<Option<Request>, JsError> {
    strongest_request(reading, prose, &WHOLE_GAME_BUILDS_RE, &|prose, at, end| {
        // Read in a window, as before a document.
        let after = sl(prose, end, end + 2 * BEFORE_WINDOW);
        Ok(!BUILD_REPORTED_RE.test(after)?
            && !(MAKE_RE.test(sl(prose, at, end))? && GAME_MADE_INTO_RE.test(after)?)
            // Only the made-into/fix twin, never a reported failure.
            && !TR_MADE_INTO_OR_FIXED_RE.test(after)?)
    })
}

/// Any build intent, an adverb included, the message asks for. The whole-game builds count in
/// their own right.
fn build_request(reading: &mut Reading, prose: &Text) -> Result<Option<Request>, JsError> {
    let any = strongest_request(reading, prose, &BUILD_INTENTS_RE, &|_, _, _| Ok(true))?;
    if any == Some(Request::Firm) {
        return Ok(any);
    }
    Ok(whole_game_request_in(reading, prose)?.or(any))
}

/// Whether the document at `at`..`end` is turned away by the words of its clause. `the_gdd`
/// holds a reference to "the GDD" to the words that say it is not there, too.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn turned_away(prose: &[u16], at: usize, end: usize, the_gdd: bool) -> Result<bool, JsError> {
    turned_away_in(
        &mut Reading::default(),
        &document_text_of(prose),
        at,
        end,
        the_gdd,
    )
}

pub(crate) fn turned_away_in(
    reading: &mut Reading,
    prose: &Text,
    at: usize,
    end: usize,
    the_gdd: bool,
) -> Result<bool, JsError> {
    let beside_colon = |from: usize, to: usize| -> Result<bool, JsError> {
        Ok(to.saturating_sub(from) <= 8 && BESIDE_A_COLON_RE.test(sl(prose, from, to))?)
    };
    let colon = u16::from(b':');
    let mut start = clause_start(reading, prose, at)?;
    if start > 0 && prose.get(start - 1) == Some(&colon) && beside_colon(start, at)? {
        start = clause_start(reading, prose, start - 1)?;
    }
    if reading.matches_inside(prose, &TURNS_DOWN_RE, start, at)?
        || reading.matches_inside(prose, &TURNS_AWAY_BEFORE_RE, start, at)?
    {
        return Ok(true);
    }
    let breaks = reading.matches_of(prose, &CLAUSE_BREAK_RE)?;
    let next = count_below(&breaks.at, end);
    let mut clause_end = breaks.at.get(next).copied().unwrap_or(prose.len());
    if prose.get(clause_end) == Some(&colon) && beside_colon(end, clause_end)? {
        clause_end = breaks.at.get(next + 1).copied().unwrap_or(prose.len());
    }
    Ok(
        reading.matches_inside(prose, &TURNS_AWAY_AFTER_RE, end, clause_end)?
            || (the_gdd
                && reading.matches_inside(prose, &NOT_THERE_AFTER_RE, end, clause_end)?),
    )
}

/// Whether what follows the document's clause reports a defect of the game or the build.
pub(crate) fn defect_reported_after(after: &[u16]) -> Result<bool, JsError> {
    let Some(end) = ENDS_ITS_CLAUSE_RE.exec(after)? else {
        return Ok(false);
    };
    DEFECT_REPORTED_RE.test(sl(after, end.end, end.end + 2 * BEFORE_WINDOW))
}

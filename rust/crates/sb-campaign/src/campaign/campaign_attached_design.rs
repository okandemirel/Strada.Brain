//! `campaign/campaign-attached-design.ts`: the design a message attached, and whether its
//! caption asks to build from it. The text rules live in the intake, which calls this first.

use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, IncomingMessage,
};
use sb_js::{JsError, JsString, len16, trim, trim_units};
use sb_tools::agents::tools::document_text::extract_document_text;

use super::campaign_attached_design_patterns::{
    DENIED_RE, DROPS_NEXT_RE, DROPS_PREVIOUS_RE, ENDS_THE_OBJECT_RE, GENERIC_NAME_WORDS,
    NAMES_THE_GAME_RE, WORK_ON_DOCUMENT_RE,
};
use super::campaign_caption::{CaptionForm, SAYS_SOMETHING_ELSE_RE, caption_form};
use super::campaign_delivery_order::DELIVERY_STEPS_RE;
use super::campaign_intake::{
    BUILD_INTENT_RE, CampaignIntent, Reading, Request, document_text_of, document_words,
    is_never_the_design, is_support_document, name_says_design, prose_of, speaks_of_the_gdd,
    turned_away_in, whole_game_request_in, without_markup,
};
use crate::Error;
use crate::re::{Rx, js_regex};
use crate::units::{index_of, js, lower, sl, units};

js_regex!(
    EXTRACTABLE_RE,
    r"\.(docx|odt|rtf|pdf|md|markdown|txt)$",
    "i"
);
js_regex!(FORGET_NOT_RE, r"unutma\p{L}*", "gu");
js_regex!(JOINS_RE, r"[\p{L}\p{N}_]", "u");
js_regex!(EXTENSION_RE, r"\.[^.]+$", "");
js_regex!(JOINED_RE, r"[_\s\d-]", "u");

fn is_document(attachment: &Attachment) -> bool {
    matches!(
        attachment.r#type,
        AttachmentType::Document | AttachmentType::File
    )
}

fn is_extractable_document(attachment: &Attachment) -> Result<bool, JsError> {
    if !is_document(attachment) {
        return Ok(false);
    }
    EXTRACTABLE_RE.test(attachment.name.units())
}

/// An attachment with bytes, and the text read from it when there is enough of it to be a
/// design.
struct Attached {
    name: JsString,
    gdd_text: Option<String>,
}

/// Whether the words just before `at` drop what stands there.
fn dropped_before(caption: &[u16], at: usize) -> Result<bool, JsError> {
    let before = sl(caption, at.saturating_sub(80), at);
    Ok(match DROPS_NEXT_RE.exec(before)? {
        Some(drop) => !DENIED_RE.test(sl(before, 0, drop.index))?,
        None => false,
    })
}

/// Whether what names the file itself is turned away: dropped by the words right before it, or
/// by what its own clause says after it.
fn turns_the_file_away(caption: &[u16], at: usize, end: usize) -> Result<bool, JsError> {
    // Only what follows is judged, and in a window. "unutma" is "don't forget".
    let after = FORGET_NOT_RE.sub(sl(caption, end, end + 256), " ")?;
    if dropped_before(caption, at)? || DROPS_PREVIOUS_RE.test(&after)? {
        return Ok(true);
    }
    turned_away_in(
        &mut Reading::default(),
        &document_text_of(&after),
        0,
        0,
        false,
    )
}

fn joins(char: Option<&u16>) -> Result<bool, JsError> {
    match char {
        Some(&unit) => JOINS_RE.test(&[unit]),
        None => Ok(false),
    }
}

/// Where `word` stands in `text` as a word of its own.
fn word_starts(text: &[u16], word: &[u16]) -> Result<Vec<usize>, JsError> {
    let mut starts = Vec::new();
    let mut at = index_of(text, word, 0);
    while let Some(here) = at {
        if !joins(here.checked_sub(1).and_then(|i| text.get(i)))?
            && !joins(text.get(here + word.len()))?
        {
            starts.push(here);
        }
        at = index_of(text, word, here + word.len());
    }
    Ok(starts)
}

/// Whether the caption turns this attachment away, at any mention of it.
fn turned_away_by_name(text: &[u16], name: &JsString) -> Result<bool, JsError> {
    let caption = lower(text);
    let file = lower(name.units());
    let stem = EXTENSION_RE.sub(&file, "")?;
    let words = if name_says_design(name.units())? {
        Vec::new()
    } else {
        document_words(name.units())?
    };
    let joined = JOINED_RE.test(&stem)?;
    let mut itself = vec![file];
    if joined {
        itself.push(stem.clone());
    }
    itself.push(units("attachment"));
    itself.push(units("attached file"));
    itself.extend(words.iter().map(|word| {
        let mut call = units("attached ");
        call.extend_from_slice(word);
        call
    }));
    let bare: Vec<Vec<u16>> = (!joined)
        .then(|| stem.clone())
        .into_iter()
        .chain(words.iter().cloned())
        .filter(|word| word.len() > 2 && !GENERIC_NAME_WORDS.iter().any(|g| units(g) == *word))
        .collect();
    for call in &itself {
        for at in word_starts(&caption, call)? {
            if turns_the_file_away(&caption, at, at + call.len())? {
                return Ok(true);
            }
        }
    }
    for word in &bare {
        for at in word_starts(&caption, word)? {
            let after = sl(&caption, at + word.len(), at + word.len() + 40);
            if (dropped_before(&caption, at)? && ENDS_THE_OBJECT_RE.test(after)?)
                || DROPS_PREVIOUS_RE.test(after)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

struct Chosen<'a> {
    design: &'a Attached,
    text: &'a str,
    sure: bool,
    others: Vec<JsString>,
}

/// The attachment that is the design, and the others that could be.
fn design_among_attached<'a>(
    docs: &[(&'a Attached, &'a str)],
) -> Result<Option<Chosen<'a>>, JsError> {
    let mut holding = Vec::new();
    for &doc in docs {
        if !is_never_the_design(&doc.0.name.units())? {
            holding.push(doc);
        }
    }
    let mut plain = Vec::new();
    for &doc in &holding {
        if !is_support_document(&doc.0.name.units())? {
            plain.push(doc);
        }
    }
    let pool: &[(&Attached, &str)] = if !plain.is_empty() {
        &plain
    } else if !holding.is_empty() {
        &holding
    } else {
        docs
    };
    let mut gdds = Vec::new();
    for &doc in pool {
        if speaks_of_the_gdd(&doc.0.name.units())? {
            gdds.push(doc);
        }
    }
    let named = if gdds.is_empty() {
        let mut named = Vec::new();
        for &doc in pool {
            if name_says_design(&doc.0.name.units())? {
                named.push(doc);
            }
        }
        named
    } else {
        gdds
    };
    let could: &[(&Attached, &str)] = if named.is_empty() { pool } else { &named };
    Ok(could.first().map(|&(design, text)| Chosen {
        design,
        text,
        sure: could.len() == 1 && !holding.is_empty(),
        others: could.iter().skip(1).map(|d| d.0.name.clone()).collect(),
    }))
}

/// What the attached documents mean for this message: `None` (the original's `null`) when none
/// was read and the text rules read the message, `Some(None)` for an ordinary task about them.
pub(crate) fn attached_design_intent(
    msg: &IncomingMessage,
    text: &[u16],
) -> Result<Option<Option<CampaignIntent>>, Error> {
    let mut attached = Vec::new();
    for attachment in msg.attachments.iter().flatten() {
        let Some(data) = &attachment.data else {
            continue;
        };
        if turned_away_by_name(text, &attachment.name)? || !is_document(attachment) {
            continue;
        }
        let extracted = if is_extractable_document(attachment)? {
            extract_document_text(&attachment.name.to_string_lossy(), data)?
        } else {
            None
        };
        attached.push(Attached {
            name: attachment.name.clone(),
            gdd_text: extracted.filter(|e| len16(trim(e)) >= 200),
        });
    }
    let readable: Vec<(&Attached, &str)> = attached
        .iter()
        .filter_map(|doc| doc.gdd_text.as_deref().map(|text| (doc, text)))
        .collect();
    let Some(chosen) = design_among_attached(&readable)? else {
        return Ok(None);
    };
    let Some(intent) = caption_intent(&chosen.design.name, chosen.text, text)? else {
        return Ok(Some(None));
    };
    // A design that arrived and could not be read is not replaced by the document beside it.
    let mut unread = None;
    if !name_says_design(&chosen.design.name.units())? {
        for doc in &attached {
            if doc.gdd_text.is_none() && name_says_design(&doc.name.units())? {
                unread = Some(&doc.name);
                break;
            }
        }
    }
    if let Some(unread) = unread {
        let mut only = msg.clone();
        only.attachments = msg
            .attachments
            .as_ref()
            .map(|all| all.iter().filter(|a| a.name == *unread).cloned().collect());
        return Ok(Some(unread_document_in(&only)?));
    }
    Ok(Some(Some(match intent {
        CampaignIntent::GddAttachment {
            gdd_text,
            source_name,
            ..
        } if !chosen.sure => CampaignIntent::GddAttachment {
            gdd_text,
            source_name,
            confirm: true,
            others: (!chosen.others.is_empty()).then_some(chosen.others),
        },
        intent => intent,
    })))
}

/// What the caption asks of the design it carried: a build, a confirmation, or (`None`)
/// something else.
fn caption_intent(
    name: &JsString,
    gdd_text: &str,
    text: &[u16],
) -> Result<Option<CampaignIntent>, JsError> {
    let prose = prose_of(&without_markup(text)?, None)?;
    // Only a clear request builds at once.
    let request = whole_game_request_in(&mut Reading::default(), &document_text_of(&prose))?;
    let form = caption_form(&js(text.to_vec()), name)?;
    let is_design = name_says_design(name.units())? || speaks_of_the_gdd(&prose)?;
    let built = |confirm: bool| CampaignIntent::GddAttachment {
        gdd_text: JsString::from_units(units(gdd_text)),
        source_name: name.clone(),
        confirm,
        others: None,
    };
    if request == Some(Request::Firm)
        || (is_design && form != CaptionForm::Other)
        || (form == CaptionForm::Order && NAMES_THE_GAME_RE.test(&prose)?)
    {
        return Ok(Some(built(false)));
    }
    // An order that says how far to go but not what "this" is, beside a file that does not say
    // it is the design, is confirmed.
    let orders_to_the_end = form == CaptionForm::Order && BUILD_INTENT_RE.test(&prose)?;
    // What the message says beyond the delivery steps of a build it asks for.
    let said = if BUILD_INTENT_RE.test(&prose)? {
        DELIVERY_STEPS_RE.sub(&prose, " ")?
    } else {
        prose.clone()
    };
    let asks_for_work = WORK_ON_DOCUMENT_RE.test(&said)?;
    // One asked for tentatively, or reported, is confirmed at the gate, and so is a document
    // sent with no words that does not say it is a design.
    if orders_to_the_end
        || (request == Some(Request::Tentative) && !asks_for_work)
        || form == CaptionForm::Empty
    {
        return Ok(Some(built(true)));
    }
    // What is left beside a design is unclear, so it is asked about.
    Ok((is_design && !asks_for_work && !SAYS_SOMETHING_ELSE_RE.test(&said)?).then(|| built(true)))
}

/// The first document the message carried bytes for, and why no design came out of it.
///
/// # Errors
///
/// What the document extractor throws, and a pattern that runs out of V8's stack.
pub fn unread_document_in(msg: &IncomingMessage) -> Result<Option<CampaignIntent>, Error> {
    for attachment in msg.attachments.iter().flatten() {
        let Some(data) = attachment.data.as_ref().filter(|_| is_document(attachment)) else {
            continue;
        };
        // One the caption turned away is no design that went missing.
        if turned_away_by_name(msg.text.units(), &attachment.name)? {
            continue;
        }
        let source_name = attachment.name.clone();
        if !is_extractable_document(attachment)? {
            return Ok(Some(CampaignIntent::GddUnreadable {
                source_name,
                reason: "it is not a format a design is read from (PDF, TXT, Markdown, Word, ODT or RTF)".to_owned(),
            }));
        }
        let readable = extract_document_text(&attachment.name.to_string_lossy(), data)?
            .map_or(0, |e| trim_units(&units(&e)).len());
        return Ok(Some(CampaignIntent::GddUnreadable {
            source_name,
            reason: if readable == 0 {
                "no text could be read from it".to_owned()
            } else {
                format!("only {readable} characters of text could be read from it")
            },
        }));
    }
    Ok(None)
}

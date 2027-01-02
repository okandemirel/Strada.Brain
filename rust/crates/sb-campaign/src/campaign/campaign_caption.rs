//! `campaign/campaign-caption.ts`: what a caption says beside an attached document, apart from
//! the build requests the intake reads.

use sb_js::{JsError, JsString, trim_units};
use sb_values::common::attachment_placeholders::FILE_ATTACHMENT_PLACEHOLDERS;

use super::campaign_caption_patterns::LABEL_WORDS;
pub(crate) use super::campaign_caption_patterns::SAYS_SOMETHING_ELSE_RE;
use super::campaign_delivery_order::is_delivery_order;
use crate::re::{Rx, js_regex};
use crate::units::{includes, lossy, lower, split_join_space, units};

js_regex!(DOTTED_I_RE, "İ", "g");
js_regex!(EXTENSION_RE, r"\.[^.]+$", "");
js_regex!(WORDS_RE, r"[\p{L}\p{N}]+", "gu");

/// The caption's shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptionForm {
    /// Nothing at all, or the portal's file-only placeholder.
    Empty,
    /// A label for the file.
    Label,
    /// An order to build it.
    Order,
    /// Something of its own.
    Other,
}

impl CaptionForm {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CaptionForm::Empty => "empty",
            CaptionForm::Label => "label",
            CaptionForm::Order => "order",
            CaptionForm::Other => "other",
        }
    }
}

/// "İ" lower-cases to two characters; read it as the plain "i".
fn lower_plain_i(value: &[u16]) -> Result<Vec<u16>, JsError> {
    Ok(lower(&DOTTED_I_RE.sub(value, "i")?))
}

fn is_label(words: &[Vec<u16>]) -> bool {
    words
        .iter()
        .all(|word| LABEL_WORDS.contains(&lossy(word).as_str()))
}

/// `captionForm(text, fileName)`.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn caption_form(text: &JsString, file_name: &JsString) -> Result<CaptionForm, JsError> {
    let mut caption = trim_units(&lower_plain_i(text.units())?).to_vec();
    if FILE_ATTACHMENT_PLACEHOLDERS
        .iter()
        .any(|p| units(p) == caption)
    {
        return Ok(CaptionForm::Empty);
    }
    let file = lower_plain_i(file_name.units())?;
    let stem = EXTENSION_RE.sub(&file, "")?;
    caption = split_join_space(&caption, &file);
    if includes(&stem, "_") || includes(&stem, "-") {
        caption = split_join_space(&caption, &stem);
    }
    let caption = trim_units(&caption).to_vec();
    if is_delivery_order(&caption, &is_label)? {
        return Ok(CaptionForm::Order);
    }
    if includes(&caption, "?") {
        return Ok(CaptionForm::Other);
    }
    let words: Vec<Vec<u16>> = WORDS_RE
        .all(&caption)?
        .iter()
        .map(|m| m.as_slice(&caption).to_vec())
        .collect();
    if words.is_empty() {
        return Ok(CaptionForm::Empty);
    }
    Ok(if is_label(&words) {
        CaptionForm::Label
    } else {
        CaptionForm::Other
    })
}

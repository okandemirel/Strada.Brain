//! `String.prototype.normalize`, with lone surrogates left in place.

use std::borrow::Cow;

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

use crate::JsString;
use crate::jsre::is_unassigned;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

/// A code point the Unicode of Node 26.15 (17.0) does not assign stays as it is and composes with
/// nothing, while the normalizer's own tables are newer.
fn normalize_text(text: &str, form: Form) -> Cow<'_, str> {
    let unassigned = |c: char| !c.is_ascii() && is_unassigned(c);
    if !text.contains(unassigned) {
        return normalize_assigned(text, form);
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().find(|&c| unassigned(c)) {
        let (known, from) = rest.split_once(c).unwrap_or((rest, ""));
        out.push_str(&normalize_assigned(known, form));
        out.push(c);
        rest = from;
    }
    out.push_str(&normalize_assigned(rest, form));
    Cow::Owned(out)
}

fn normalize_assigned(text: &str, form: Form) -> Cow<'_, str> {
    match form {
        Form::Nfc => ComposingNormalizerBorrowed::new_nfc().normalize(text),
        Form::Nfkc => ComposingNormalizerBorrowed::new_nfkc().normalize(text),
        Form::Nfd => DecomposingNormalizerBorrowed::new_nfd().normalize(text),
        Form::Nfkd => DecomposingNormalizerBorrowed::new_nfkd().normalize(text),
    }
}

/// `text.normalize(form)`.
pub fn normalize(text: &str, form: Form) -> String {
    normalize_text(text, form).into_owned()
}

/// `text.normalize(form)` on UTF-16 text. A lone surrogate is its own segment: nothing composes
/// with it or is reordered across it.
pub fn normalize_js(text: &JsString, form: Form) -> JsString {
    let mut out: Vec<u16> = Vec::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut Vec<u16>| {
        out.extend(normalize_text(run, form).encode_utf16());
        run.clear();
    };
    for decoded in char::decode_utf16(text.units().iter().copied()) {
        match decoded {
            Ok(c) => run.push(c),
            Err(lone) => {
                flush(&mut run, &mut out);
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    flush(&mut run, &mut out);
    JsString::from_units(out)
}

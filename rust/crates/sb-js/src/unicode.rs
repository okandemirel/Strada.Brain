//! `String.prototype.normalize`, with lone surrogates left in place.

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

use crate::JsString;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

fn normalize_text(text: &str, form: Form) -> std::borrow::Cow<'_, str> {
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

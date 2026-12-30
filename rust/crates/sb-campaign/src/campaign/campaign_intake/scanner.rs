//! Reading the message: emphasis and links blanked, documents blanked, the words before a place,
//! and every match of a pattern, found once for the text being read.

use std::collections::HashMap;
use std::rc::Rc;

use sb_js::JsError;
use sb_js::jsre::Match;

use super::document_names::named_documents_in;
use super::lexicon::BEFORE_WINDOW;
use crate::re::{Key, Rx, js_regex};
use crate::units::{rest, sl, units};

/// A text the readers share: the same allocation where the original hands on the same string.
pub(crate) type Text = Rc<[u16]>;

pub(crate) fn document_text_of(text: &[u16]) -> Text {
    Rc::from(text)
}

/// A document path the message names, and where it begins and ends in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedDocument {
    pub path: Vec<u16>,
    pub at: usize,
    pub end: usize,
}

/// Where the matches of one pattern begin and end.
#[derive(Default)]
pub(crate) struct Found {
    pub(crate) at: Vec<usize>,
    pub(crate) end: Vec<usize>,
}

/// The original's module-level match cache, as a value of one message: every match of a global
/// pattern in the text being read, found once.
#[derive(Default)]
pub(crate) struct Reading {
    text: Option<Text>,
    matches: HashMap<*const Key, Rc<Found>>,
}

impl Reading {
    pub(crate) fn matches_of(
        &mut self,
        text: &Text,
        re: &'static Key,
    ) -> Result<Rc<Found>, JsError> {
        let same = self
            .text
            .as_ref()
            .is_some_and(|held| Rc::ptr_eq(held, text) || held == text);
        if !same {
            self.matches.clear();
        }
        // Keep the text asked for, so the next call compares it by reference.
        self.text = Some(text.clone());
        let id = std::ptr::from_ref(re);
        if let Some(found) = self.matches.get(&id) {
            return Ok(found.clone());
        }
        let mut found = Found::default();
        for m in re.all(text)? {
            found.at.push(m.index);
            found.end.push(m.end);
        }
        let found = Rc::new(found);
        self.matches.insert(id, found.clone());
        Ok(found)
    }

    /// Whether a match of the global `re` lies wholly inside `text` from `from` to `to`.
    pub(crate) fn matches_inside(
        &mut self,
        text: &Text,
        re: &'static Key,
        from: usize,
        to: usize,
    ) -> Result<bool, JsError> {
        let found = self.matches_of(text, re)?;
        let first = count_below(&found.at, from);
        Ok(found.end.get(first).is_some_and(|&end| end <= to))
    }
}

/// How many of the ascending `list` are below `value`.
pub(crate) fn count_below(list: &[usize], value: usize) -> usize {
    list.partition_point(|&item| item < value)
}

js_regex!(STARS_RE, r"\*", "g");
js_regex!(MARKDOWN_LINK_RE, r"\[([^\]\n]*)\]\(([^()\s]+)\)", "g");

/// The message with Markdown emphasis blanked to the same length, so every position still
/// holds. A link keeps only its target.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn without_markup(text: &[u16]) -> Result<Vec<u16>, JsError> {
    let text = STARS_RE.sub(text, " ")?;
    MARKDOWN_LINK_RE.sub_fn(&text, &mut |m, input| {
        let label = m.group(input, 1).unwrap_or_default();
        let target = m.group(input, 2).unwrap_or_default();
        let mut out = vec![u16::from(b' '); label.len() + 3];
        out.extend_from_slice(target);
        out.push(u16::from(b' '));
        out
    })
}

/// Each span blanked to its own length, so every position still holds.
pub(crate) fn blank_spans(text: &[u16], spans: &[NamedDocument]) -> Vec<u16> {
    let mut sorted: Vec<&NamedDocument> = spans.iter().collect();
    sorted.sort_by_key(|span| span.at);
    let mut blanked = Vec::with_capacity(text.len());
    let mut from = 0;
    for span in sorted {
        let at = span.at.max(from);
        if span.end <= at {
            continue;
        }
        blanked.extend_from_slice(sl(text, from, at));
        blanked.resize(blanked.len() + (span.end - at), u16::from(b' '));
        from = span.end;
    }
    blanked.extend_from_slice(rest(text, from));
    blanked
}

/// The message's own words: the documents it names blanked, so no file name reads as a verb, a
/// "not" or a full stop. `named` is read from `plain` where the caller has none.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn prose_of(plain: &[u16], named: Option<&[NamedDocument]>) -> Result<Vec<u16>, JsError> {
    match named {
        Some(named) => Ok(blank_spans(plain, named)),
        None => Ok(blank_spans(plain, &named_documents_in(plain)?)),
    }
}

/// The message without the documents it names (in their order), each a single space.
pub(crate) fn without_documents(text: &[u16], named: &[NamedDocument]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut from = 0;
    for doc in named {
        out.extend_from_slice(sl(text, from, doc.at));
        out.push(u16::from(b' '));
        from = doc.end;
    }
    out.extend_from_slice(rest(text, from));
    out
}

js_regex!(SPACE_RE, r"\s", "u");

/// The text just before `at` as a pattern anchored there reads it, and where it starts in the
/// text. A window cut short starts at a space, behind a mark that is no letter, no space and no
/// start of the text.
fn text_before(text: &[u16], at: usize) -> Result<(Vec<u16>, usize), JsError> {
    if at <= BEFORE_WINDOW {
        return Ok((sl(text, 0, at).to_vec(), 0));
    }
    let from = at - BEFORE_WINDOW;
    let cut = match SPACE_RE.exec(sl(text, from, at))? {
        Some(space) => from + space.index,
        None => at,
    };
    let mut before = units("\u{1}");
    before.extend_from_slice(sl(text, cut, at));
    Ok((before, cut - 1))
}

/// A match found before a place: `index` is in the whole text, the groups in `before`.
pub(crate) struct Before {
    pub(crate) index: usize,
    pub(crate) m: Match,
    pub(crate) before: Vec<u16>,
}

impl Before {
    pub(crate) fn group(&self, i: usize) -> Option<&[u16]> {
        self.m.group(&self.before, i)
    }

    /// The whole match.
    pub(crate) fn whole(&self) -> &[u16] {
        self.m.as_slice(&self.before)
    }

    /// Whether the named group took part.
    pub(crate) fn has_named(&self, name: &str) -> bool {
        self.m.named(&units(name)).is_some()
    }
}

pub(crate) fn exec_before(
    re: &'static Key,
    text: &[u16],
    at: usize,
) -> Result<Option<Before>, JsError> {
    let (before, offset) = text_before(text, at)?;
    Ok(re.exec(&before)?.map(|m| Before {
        index: m.index + offset,
        m,
        before,
    }))
}

pub(crate) fn test_before(re: &'static Key, text: &[u16], at: usize) -> Result<bool, JsError> {
    re.test(&text_before(text, at)?.0)
}

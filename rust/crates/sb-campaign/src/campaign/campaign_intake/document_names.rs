//! Which words of a message are documents, and what a document's name says about it.

use sb_js::{JsError, to_locale_lower_case_tr};

use super::lexicon::{
    BUILD_INSTRUCTION_WORDS, DESIGN_WORDS, DOCUMENT_NAME_EXTENSION_RE, DOCUMENT_PATH_RE,
    DOCUMENT_WORDS, FILE_EXTENSION_RE, FILE_TOKEN_RE, GAME_WORDS, GDD_ACRONYM_RE,
    GDD_ENDS_NAME_RE, GDD_REFERENCES_RES, GDD_SPELLED_RE, LEADS_INTO_NAME_RE, LINK_RE,
    NAME_TOKEN_RE, NAME_WORD_BEFORE_RE, NOT_A_DESIGN_WORDS, QUOTED_DOCUMENT_PATH_RE,
    SENTENCE_PUNCTUATION, SENTENCE_WORDS, SPLIT_PATH_HEAD_RE, TOPIC_SUFFIX_RE,
};
use super::request::turned_away_in;
use super::scanner::{
    NamedDocument, Reading, Text, blank_spans, document_text_of, exec_before, test_before,
};
use crate::re::{Rx, js_regex};
use crate::units::{index_of, lossy, lower, rest, sl, units};

pub(crate) fn refers_to_gdd(text: &[u16]) -> Result<bool, JsError> {
    let words = without_code_files(text)?;
    Ok(GDD_ACRONYM_RE.test(&words)? || GDD_SPELLED_RE.test(&words)?)
}

/// "The GDD" the text speaks of, not one it says is not there.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn speaks_of_the_gdd(text: &[u16]) -> Result<bool, JsError> {
    speaks_of_the_gdd_in(&mut Reading::default(), text)
}

pub(crate) fn speaks_of_the_gdd_in(reading: &mut Reading, text: &[u16]) -> Result<bool, JsError> {
    let words: Text = document_text_of(&without_code_files(text)?);
    for re in GDD_REFERENCES_RES {
        for m in re.all(&words)? {
            if !turned_away_in(reading, &words, m.index, m.end, true)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The text with every source, data or script file name blanked: the "gdd" in
/// "my_gdd_parser.ts" is no GDD.
pub(crate) fn without_code_files(text: &[u16]) -> Result<Vec<u16>, JsError> {
    let mut failed = None;
    let out = FILE_TOKEN_RE.sub_fn(text, &mut |m, input| {
        let token = m.as_slice(input);
        let mut cut = token.len();
        while cut > 0 && token.get(cut - 1) == Some(&u16::from(b'.')) {
            cut -= 1;
        }
        let name = sl(token, 0, cut);
        let is_code = FILE_EXTENSION_RE.test(name).and_then(|has| {
            Ok(has && !DOCUMENT_NAME_EXTENSION_RE.test(name)?)
        });
        match is_code {
            Ok(true) => {
                let mut blanked = vec![u16::from(b' '); name.len()];
                blanked.extend_from_slice(rest(token, name.len()));
                blanked
            }
            Ok(false) => token.to_vec(),
            Err(err) => {
                failed = Some(err);
                token.to_vec()
            }
        }
    })?;
    match failed {
        Some(err) => Err(err),
        None => Ok(out),
    }
}

/// Where a link that runs to `to` ends: before the punctuation that closes its sentence.
fn link_end(text: &[u16], to: usize) -> usize {
    let mut end = to;
    let punctuation = units(SENTENCE_PUNCTUATION);
    while end > 0 && text.get(end - 1).is_some_and(|u| punctuation.contains(u)) {
        end -= 1;
    }
    end
}

js_regex!(PATH_SEPARATOR_RE, r"[\\/]", "");
js_regex!(FILE_SUFFIX_RE, r"\.[\p{L}\p{N}]{1,8}$", "u");

fn last_segment(token: &[u16]) -> Result<Vec<u16>, JsError> {
    Ok(PATH_SEPARATOR_RE.split(token)?.pop().unwrap_or_default())
}

/// A file name that says GDD: not "the GDD" itself, a word built on it, nor "GDD/TDD".
fn is_gdd_name(token: &[u16]) -> Result<bool, JsError> {
    let file = last_segment(token)?;
    if !refers_to_gdd(&file)? {
        return Ok(false);
    }
    Ok(file != token || FILE_SUFFIX_RE.test(&file)? || GDD_ENDS_NAME_RE.test(&file)?)
}

js_regex!(QUERY_RE, r"[?#].*$", "");
js_regex!(
    LINKED_DOCUMENT_RE,
    r"\.(?:md|markdown|txt|docx|odt|rtf|pdf|pptx|xlsx)$",
    "i"
);

/// A link names a document when its last segment does.
fn link_names_document(link: &[u16]) -> Result<bool, JsError> {
    let path = QUERY_RE.sub(link, "")?;
    let last = path
        .rsplit(|&u| u == u16::from(b'/'))
        .next()
        .unwrap_or_default();
    Ok(LINKED_DOCUMENT_RE.test(last)? || refers_to_gdd(last)?)
}

js_regex!(EXTENSION_RE, r"\.[^.]+$", "");
js_regex!(WORD_BREAK_RE, r"[^\p{L}\p{N}]+|(?<=\p{Ll})(?=\p{Lu})", "u");

/// The words of a document's name, lower-cased.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn document_words(path: &[u16]) -> Result<Vec<Vec<u16>>, JsError> {
    let name = EXTENSION_RE.sub(&last_segment(path)?, "")?;
    Ok(WORD_BREAK_RE
        .split(&name)?
        .iter()
        .map(|word| lower(word))
        .collect())
}

fn in_set(word: &[u16], set: &[&str]) -> bool {
    set.iter().any(|item| item.encode_utf16().eq(word.iter().copied()))
}

pub(crate) fn is_build_instructions(path: &[u16]) -> Result<bool, JsError> {
    Ok(document_words(path)?
        .iter()
        .any(|word| in_set(word, BUILD_INSTRUCTION_WORDS)))
}

/// Whether the name says the document sits beside a design and is never it.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn is_never_the_design(path: &[u16]) -> Result<bool, JsError> {
    Ok(is_build_instructions(path)?
        || document_words(path)?
            .iter()
            .any(|word| in_set(word, NOT_A_DESIGN_WORDS)))
}

/// …or a readme.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn is_support_document(path: &[u16]) -> Result<bool, JsError> {
    Ok(is_never_the_design(path)?
        || document_words(path)?
            .iter()
            .any(|word| in_set(word, &["readme"])))
}

js_regex!(SENTENCE_OPENING_RE, r"(?:^|[.!?\n])\s*$", "u");

/// Where an unquoted name in title case begins: up to three capitalised words before it that
/// are not the sentence's own, where something leads into the name.
fn titled_name_start(text: &[u16], at: usize, end: usize) -> Result<usize, JsError> {
    let mut start = at;
    for _ in 0..3 {
        let Some(found) = exec_before(&NAME_WORD_BEFORE_RE, text, start)? else {
            break;
        };
        let Some(word) = found.group(1) else {
            break;
        };
        // Both lower cases: in Turkish "In" is "ın", and in English "İle" keeps its dot.
        let plain = lower(word);
        let turkish = units(&to_locale_lower_case_tr(&lossy(word)));
        if in_set(&plain, SENTENCE_WORDS) || in_set(&turkish, SENTENCE_WORDS) {
            break;
        }
        start = start.saturating_sub(word.len() + 1);
    }
    let topic = test_before(&SENTENCE_OPENING_RE, text, start)?
        && TOPIC_SUFFIX_RE.test(rest(text, end))?;
    if start < at && (test_before(&LEADS_INTO_NAME_RE, text, start)? || topic) {
        return Ok(start);
    }
    Ok(at)
}

/// Every document path the message names, in the order it wrote them.
pub(crate) fn named_documents_in(text: &[u16]) -> Result<Vec<NamedDocument>, JsError> {
    let mut named = Vec::new();
    for m in QUOTED_DOCUMENT_PATH_RE.all(text)? {
        let path = m.group(text, 1).unwrap_or_default();
        let at = m.end - 1 - path.len();
        named.push(NamedDocument {
            path: path.to_vec(),
            at,
            end: at + path.len(),
        });
    }
    // Each span found is blanked to the same length, so every position still holds and no later
    // pattern reads a part of it again.
    let mut unread = blank_spans(text, &named);
    let mut links = Vec::new();
    for m in LINK_RE.all(&unread)? {
        let run = m.end;
        let at = run - m.group(&unread, 1).unwrap_or_default().len();
        let end = link_end(&unread, run);
        links.push(NamedDocument {
            path: sl(&unread, at, end).to_vec(),
            at,
            end,
        });
    }
    for link in &links {
        if link_names_document(&link.path)? {
            named.push(link.clone());
        }
    }
    unread = blank_spans(&unread, &links);
    let mut paths = Vec::new();
    for m in DOCUMENT_PATH_RE.all(&unread)? {
        let end = m.end;
        let path = m.group(&unread, 1).unwrap_or_default();
        let mut at = end - path.len();
        let has_folder = PATH_SEPARATOR_RE.test(path)?;
        let head = if has_folder {
            None
        } else {
            exec_before(&SPLIT_PATH_HEAD_RE, &unread, at)?
        };
        if let Some(head) = head {
            let inner = head.group(1).unwrap_or_default();
            at = head.index + index_of(head.whole(), inner, 0).unwrap_or(0);
        } else if !has_folder {
            at = titled_name_start(&unread, at, end)?;
        }
        paths.push(NamedDocument {
            path: sl(text, at, end).to_vec(),
            at,
            end,
        });
    }
    named.extend(paths.iter().cloned());
    let left = blank_spans(&unread, &paths);
    for m in NAME_TOKEN_RE.all(&left)? {
        let path = m.group(&left, 1).unwrap_or_default();
        if is_gdd_name(path)? {
            named.push(NamedDocument {
                path: path.to_vec(),
                at: m.end - path.len(),
                end: m.end,
            });
        }
    }
    named.sort_by_key(|doc| doc.at);
    Ok(named)
}

js_regex!(VERSION_WORD_RE, r"^v?\p{N}+$", "u");

/// A document whose own name says it is the game's design: GDD, game design, tasarım.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn name_says_design(path: &[u16]) -> Result<bool, JsError> {
    if refers_to_gdd(&last_segment(path)?)? {
        return Ok(true);
    }
    let mut words = Vec::new();
    for word in document_words(path)? {
        if !VERSION_WORD_RE.test(&word)? {
            words.push(word);
        }
    }
    let Some(at) = words.iter().position(|word| in_set(word, DESIGN_WORDS)) else {
        return Ok(false);
    };
    Ok(words
        .iter()
        .take(at)
        .all(|word| in_set(word, GAME_WORDS))
        && words
            .iter()
            .skip(at + 1)
            .all(|word| in_set(word, DOCUMENT_WORDS)))
}

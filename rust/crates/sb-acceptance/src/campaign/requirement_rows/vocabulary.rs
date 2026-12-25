//! The word lists as patterns.

use std::cell::RefCell;

use sb_js::{JsError, Regex};

use super::text::lossy;
use super::words::{
    ASPIRATION_NOUN, ASPIRATION_PATH, ASPIRATION_QUALIFIER, ASPIRATION_TEXT, CONDITIONS,
    INPUT_VERBS, JUDGEMENT_WORDS, MODALS, OUTCOMES, PLAYER_WORDS, STOPWORDS,
};
use crate::campaign::gdd_scope::normalize_heading;

/// The languages in the order of the word tables: en, tr, de, es, fr.
pub(super) type Language = usize;

fn words_source<'a>(words: impl IntoIterator<Item = &'a &'a str>) -> String {
    let joined = words.into_iter().copied().collect::<Vec<_>>().join("|");
    format!(r"(?<![\p{{L}}\p{{N}}])(?:{joined})(?![\p{{L}}\p{{N}}])")
}

pub(super) struct Word(RefCell<Regex>);

impl Word {
    fn new(source: &str, flags: &str) -> Result<Word, JsError> {
        Ok(Word(RefCell::new(Regex::new(source, flags)?)))
    }

    pub(super) fn test(&self, input: &[u16]) -> Result<bool, JsError> {
        let mut re = self.0.borrow_mut();
        re.set_last_index(0);
        re.engine().try_test(input)
    }
}

pub(super) struct Vocabulary {
    pub modal: Word,
    pub input: Word,
    pub player: Word,
    pub judgement: Word,
    pub outcome: Word,
    pub condition: Word,
}

pub(super) fn vocabulary_for(languages: &[Language]) -> Result<Vocabulary, JsError> {
    let pick = |table: &[&[&str]; 5]| {
        Word::new(
            &words_source(languages.iter().flat_map(|&l| table[l].iter())),
            "iu",
        )
    };
    Ok(Vocabulary {
        modal: pick(&MODALS)?,
        input: pick(&INPUT_VERBS)?,
        player: pick(&PLAYER_WORDS)?,
        judgement: pick(&JUDGEMENT_WORDS)?,
        outcome: pick(&OUTCOMES)?,
        condition: pick(&CONDITIONS)?,
    })
}

/// English, plus every language whose function words are at least half as frequent as the most
/// frequent one's.
pub(super) fn languages_of(text: &[u16]) -> Result<Vec<Language>, JsError> {
    let patterns = [
        re!(&words_source(STOPWORDS[0].iter()), "giu"),
        re!(&words_source(STOPWORDS[1].iter()), "giu"),
        re!(&words_source(STOPWORDS[2].iter()), "giu"),
        re!(&words_source(STOPWORDS[3].iter()), "giu"),
        re!(&words_source(STOPWORDS[4].iter()), "giu"),
    ];
    let mut counts = Vec::new();
    for pattern in patterns {
        counts.push(pattern.all_u(text)?.len());
    }
    let most = counts.iter().copied().max().unwrap_or(0);
    let mut out = vec![0];
    for (language, &n) in counts.iter().enumerate() {
        if n >= 3 && n as f64 >= most as f64 / 2.0 && !out.contains(&language) {
            out.push(language);
        }
    }
    Ok(out)
}

pub(super) fn aspiration_text() -> crate::re::Pattern {
    re!(&words_source(ASPIRATION_TEXT.iter()), "iu")
}

pub(super) fn aspiration_path() -> crate::re::Pattern {
    re!(&words_source(ASPIRATION_PATH.iter()), "iu")
}

fn aspiration_names() -> crate::re::Pattern {
    re!(
        &words_source(ASPIRATION_PATH.iter().chain(ASPIRATION_NOUN)),
        "giu"
    )
}

fn aspiration_qualifier() -> crate::re::Pattern {
    re!(&words_source(ASPIRATION_QUALIFIER.iter()), "giu")
}

/// The business noun a heading names and nothing else beside it; `None` for any other heading.
pub(super) fn business_section_name(heading: &[u16]) -> Result<Option<Vec<u16>>, JsError> {
    let plain = super::text::units(&normalize_heading(&lossy(heading))?);
    let found = aspiration_names().all_u(&plain)?;
    let Some(named) = found.first().map(|m| m.as_slice(&plain).to_vec()) else {
        return Ok(None);
    };
    let rest = aspiration_names().replace_u(&plain, " ")?;
    let rest = aspiration_qualifier().replace_u(&rest, " ")?;
    Ok(super::text::trim(&rest).is_empty().then_some(named))
}

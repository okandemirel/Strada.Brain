//! The language of a message.

use sb_js::unicode::{self, Form};
use sb_js::{JsError, JsString};

use crate::js;

/// `LANGUAGE_DISPLAY_NAMES`, in its order.
pub const LANGUAGE_DISPLAY_NAMES: [(&str, &str); 8] = [
    ("en", "English"),
    ("tr", "Turkish"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh", "Chinese"),
    ("de", "German"),
    ("es", "Spanish"),
    ("fr", "French"),
];

/// The members every object has, and what a template writes for each.
const INHERITED: [(&str, &str); 12] = [
    ("constructor", "Object"),
    ("__defineGetter__", "__defineGetter__"),
    ("__defineSetter__", "__defineSetter__"),
    ("hasOwnProperty", "hasOwnProperty"),
    ("__lookupGetter__", "__lookupGetter__"),
    ("__lookupSetter__", "__lookupSetter__"),
    ("isPrototypeOf", "isPrototypeOf"),
    ("propertyIsEnumerable", "propertyIsEnumerable"),
    ("toString", "toString"),
    ("valueOf", "valueOf"),
    ("__proto__", ""),
    ("toLocaleString", "toLocaleString"),
];

/// `LANGUAGE_DISPLAY_NAMES[lang] ?? "English"` as a template writes it: the table is a plain
/// object, so the name of an inherited member finds that member.
pub fn language_display_name(lang: &str) -> String {
    if let Some((_, name)) = LANGUAGE_DISPLAY_NAMES.iter().find(|(l, _)| *l == lang) {
        return (*name).to_owned();
    }
    match INHERITED.iter().find(|(l, _)| *l == lang) {
        Some(("__proto__", _)) => "[object Object]".to_owned(),
        Some((_, function)) => format!("function {function}() {{ [native code] }}"),
        None => "English".to_owned(),
    }
}

// ASCII-typed Turkish carries no special letters, so its common words count.
const TURKISH_WORDS: &[&str] = &[
    "merhaba", "selam", "nasıl", "nasil", "proje", "yardım", "yardim", "bir", "ile", "için",
    "icin", "bu", "şu", "ve", "gibi", "daha", "çok", "cok", "şimdi", "simdi", "sonra", "lütfen",
    "lutfen", "tamam", "evet", "hayır", "hayir", "değil", "degil", "olarak", "nedir", "neden",
    "artık", "artik", "misin", "mısın", "musun", "müsün",
];

fn function_word_language(word: &str) -> Option<&'static str> {
    if TURKISH_WORDS.contains(&word) {
        return Some("tr");
    }
    match word {
        "hallo" | "projekt" | "hilfe" => Some("de"),
        "hola" | "proyecto" | "ayuda" => Some("es"),
        "bonjour" | "projet" | "aide" => Some("fr"),
        _ => None,
    }
}

/// A count per language, in the order the languages were first met.
#[derive(Default)]
struct Counts(Vec<(&'static str, usize)>);

impl Counts {
    fn add(&mut self, lang: &'static str, by: usize) {
        match self.0.iter_mut().find(|(l, _)| *l == lang) {
            Some(entry) => entry.1 += by,
            None => self.0.push((lang, by)),
        }
    }

    fn get(&self, lang: &str) -> Option<usize> {
        self.0.iter().find(|(l, _)| *l == lang).map(|&(_, n)| n)
    }
}

/// The language a text is written in; `None` means "no evidence". English is never detected.
pub fn detect_language_from_text(text: &JsString) -> Result<Option<&'static str>, JsError> {
    let text = unicode::normalize_js(text, Form::Nfc);
    let skipped = js::re(r#"```[\s\S]*?```|`[^`\n]*`|"[^"\n]*"|“[^”\n]*”"#, "gu")?;
    let scanned = js::replace(&skipped, &text, " ")?;
    let mut strong = Counts::default();
    let mut weak = Counts::default();
    let mut units = 0;

    // CJK has no spaces between words; two characters stand in for one word.
    let cjk = js::re(r"[\u3040-\u30FF\u4E00-\u9FFF\uAC00-\uD7AF]+", "gu")?;
    let kana = js::re(r"[\u3040-\u309F\u30A0-\u30FF\u4E00-\u9FAF]", "u")?;
    let hangul = js::re(r"[\uAC00-\uD7AF]", "u")?;
    for run in js::all_matches(&cjk, &scanned)? {
        let run_units = run.len().div_ceil(2);
        units += run_units;
        let lang = if js::test(&kana, &run)? {
            "ja"
        } else if js::test(&hangul, &run)? {
            "ko"
        } else {
            "zh"
        };
        strong.add(lang, run_units);
    }

    let word_re = js::re(r"[¡¿]?\p{L}+(?:['’]\p{L}+)*", "gu")?;
    let others = js::replace(&cjk, &scanned, " ")?;
    for word in js::all_matches(&word_re, &others)? {
        units += 1;
        // "İ".toLowerCase() leaves a combining dot that no list entry carries.
        let lower = js::replace(&js::re(r"\u0307", "gu")?, &js::lower(&word), "")?;
        let key = js::replace(&js::re("^[¡¿]", "u")?, &lower, "")?.to_string_lossy();
        let has = |source: &'static str, of: &JsString| js::test(&js::re(source, "u")?, of);
        if let Some(lang) = function_word_language(&key) {
            strong.add(lang, 1);
        } else if has("[ğışĞİŞ]", &word)? {
            strong.add("tr", 1);
        } else if has("[äß]", &lower)? {
            strong.add("de", 1);
        } else if has("[ñ¡¿]", &lower)? {
            strong.add("es", 1);
        } else {
            for (source, lang) in [
                ("[çöü]", "tr"),
                ("[öü]", "de"),
                ("[àâæçéèêëïîôœùûüÿ]", "fr"),
                ("[áíóú]", "es"),
            ] {
                if has(source, &lower)? {
                    weak.add(lang, 1);
                }
            }
        }
    }

    let mut langs: Vec<&'static str> = Vec::new();
    for &(lang, _) in strong.0.iter().chain(&weak.0) {
        if !langs.contains(&lang) {
            langs.push(lang);
        }
    }
    let mut best = None;
    let mut best_score = 0;
    let mut tied = false;
    for lang in langs {
        let score = strong.get(lang).unwrap_or(0) + weak.get(lang).unwrap_or(0);
        if score > best_score {
            best = Some(lang);
            best_score = score;
            tied = false;
        } else if score == best_score {
            tied = true;
        }
    }
    let Some(best) = best else {
        return Ok(None);
    };
    if tied || best_score * 3 < units || (strong.get(best).is_none() && best_score < 2) {
        return Ok(None);
    }
    Ok(Some(best))
}

//! `tasks/recovery-phrasing.ts`: whether a message is nothing but a request to go on.

use sb_js::JsString;
use sb_js::unicode::{Form, normalize_js};

use crate::js::{lower, replace, test, units};

/// Words that may surround a recovery phrase without making it something new.
const AROUND: &[&str] = &[
    "please",
    "pls",
    "ok",
    "okay",
    "yes",
    "now",
    "then",
    "so",
    "and",
    "it",
    "that",
    "again",
    "the",
    "the task",
    "the last task",
    "with it",
    "i",
    "i've",
    "i have",
    "my",
    "to",
    "is",
    "of",
    "where you left off",
    "from where you left off",
    "where we left off",
    "from where we left off",
    "you left off",
    "can you",
    "could you",
    "would you",
    "just",
    "thanks",
    "thank you",
    "right now",
    "go ahead",
    "lütfen",
    "tamam",
    "evet",
    "hadi",
    "haydi",
    "hemen",
    "şimdi",
    "artık",
    "bir daha",
    "mi",
    "mı",
    "için",
    "ve",
    // The polite plural of "tekrar dene".
    "tekrar deneyin",
    // Acknowledgements.
    "sure",
    "great",
    "alright",
    "all right",
    "perfect",
    "cool",
    "nice",
    "good",
    "yeah",
    "yep",
    "go on",
    "let's",
    "lets",
    "you can",
    "peki",
    "harika",
    "süper",
    "güzel",
    "olur",
    "tamamdır",
    "bakalım",
    // The work already under way, named.
    "working",
    "working on it",
    "working on that",
    "working on the task",
    "on it",
    "on that",
    "on the task",
    "with the task",
    "with that",
    "the work",
    "with the work",
    "the job",
    "with the job",
    "the previous task",
    "with the previous task",
    "where you stopped",
    "from where you stopped",
    "where we stopped",
    "from where we stopped",
    "where it stopped",
    "from where it stopped",
    "göreve",
    "işe",
    "çalışmaya",
    "durduğun yerden",
    "durduğumuz yerden",
    "kaldığı yerden",
];

/// A report of what was repaired says why the run can go on now.
const REPAIRS: [&str; 2] = [
    r"(?<= |^)(?:(?:i|we|i've|we've|i have|we have) )?(?:added|fixed|updated|renewed|replaced|changed|increased|raised|restored|refilled|reset|resolved|sorted out|topped up|paid for)(?: (?:the|my|our|a|an|some|more|new))* (?:api key|api keys|key|keys|credit|credits|quota|balance|billing|budget|limit|token limit|token|tokens|subscription|connection|network|internet)(?= |$)",
    r"(?<= |^)(?:api )?(?:anahtar|kredi|bakiye|kota|butce|limit|token|baglanti|internet|abonelik|abonelig)[a-z]*(?: (?:limitini|anahtarini))?(?: (?:yeni|biraz|daha))* (?:duzelttim|yukledim|ekledim|yeniledim|artirdim|yukselttim|guncelledim|degistirdim|actim|hallettim|cozdum)(?= |$)",
];

const MAX_WORDS: usize = 16;
const NUMBER: &str = r"^\d+(k|m)?$";

/// `text.split(" ").filter(Boolean)`.
fn on_spaces(text: &[u16]) -> Vec<JsString> {
    text.split(|&u| u == u16::from(b' '))
        .filter(|word| !word.is_empty())
        .map(|word| JsString::from_units(word.to_vec()))
        .collect()
}

/// Lowercase without diacritics, so "DEVAM EDELİM" and "butce" read like their phrases.
fn words(text: &JsString) -> Vec<JsString> {
    let text = normalize_js(&lower(text), Form::Nfd);
    let text = replace(text.units(), r"\p{M}", "gu", "");
    let text = replace(&text, "ı", "g", "i");
    // "artırdım" and "arttırdım" are both written.
    let text = replace(&text, "artt(?=i)", "g", "art");
    let text = replace(&text, "’", "g", "'");
    on_spaces(&replace(&text, r"[^\p{L}\p{N}']+", "gu", " "))
}

/// The message's words with every report of a repair taken out.
fn without_repairs(said: &[JsString]) -> Vec<JsString> {
    let mut text: Vec<u16> = said
        .iter()
        .map(JsString::units)
        .collect::<Vec<_>>()
        .join(&u16::from(b' '));
    for remark in REPAIRS {
        text = replace(&text, remark, "gu", " ");
    }
    on_spaces(&text)
}

/// True when the message reports that what stopped the run was repaired.
pub fn reports_repair(message: &JsString) -> bool {
    let said = words(message);
    without_repairs(&said).len() < said.len()
}

/// True when the whole message is made of the given phrases, filler, repair reports and numbers.
pub fn is_bare_recovery_message(message: &JsString, phrases: &[&str]) -> bool {
    let all = words(message);
    if all.is_empty() || all.len() > MAX_WORDS {
        return false;
    }
    let said = without_repairs(&all);
    let known: Vec<Vec<JsString>> = phrases
        .iter()
        .chain(AROUND)
        .map(|phrase| words(&JsString::from_units(units(phrase))))
        .collect();
    let mut reachable = vec![false; said.len() + MAX_WORDS + 1];
    if let Some(first) = reachable.first_mut() {
        *first = true;
    }
    let reach = |reachable: &mut Vec<bool>, at: usize| {
        if let Some(slot) = reachable.get_mut(at) {
            *slot = true;
        }
    };
    for (at, word) in said.iter().enumerate() {
        if reachable.get(at) != Some(&true) {
            continue;
        }
        if test(NUMBER, "", word.units()) {
            reach(&mut reachable, at + 1);
        }
        for phrase in &known {
            if !phrase.is_empty() && said[at..].starts_with(phrase) {
                reach(&mut reachable, at + phrase.len());
            }
        }
    }
    reachable.get(said.len()) == Some(&true)
}

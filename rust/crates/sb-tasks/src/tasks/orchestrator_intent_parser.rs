//! `tasks/orchestrator-intent-parser.ts`: the recovery intent of a message ("devam et",
//! "retry", "I increased the budget to 500k"). No model; deterministic keyword matching.

use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_js::number::{parse_float, parse_int};

use super::recovery_phrasing::{is_bare_recovery_message, reports_repair};
use crate::js::{lower, replace, trimmed, units};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryKind {
    Resume,
    Retry,
    UpdateBudget,
    None,
}

impl RecoveryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Resume => "resume",
            Self::Retry => "retry",
            Self::UpdateBudget => "update_budget",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryIntent {
    pub kind: RecoveryKind,
    pub confidence: f64,
    pub keywords: Vec<&'static str>,
    pub token_k: Option<f64>,
    /// `Some` is the source's `true`.
    pub and_continue: Option<bool>,
}

impl RecoveryIntent {
    fn none() -> Self {
        Self::of(RecoveryKind::None, 0.0, Vec::new())
    }

    fn of(kind: RecoveryKind, confidence: f64, keywords: Vec<&'static str>) -> Self {
        Self {
            kind,
            confidence,
            keywords,
            token_k: None,
            and_continue: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct IntentParseContext<'a> {
    pub message: &'a JsString,
    pub has_pending_checkpoint: bool,
    pub last_checkpoint_stage: Option<&'a str>,
}

const RETRY_DIRECT: &[&str] = &[
    // Turkish
    "tekrar dene",
    "yeniden dene",
    "yeniden başlat",
    "tekrar başlat",
    "baştan dene",
    "tekrar çalıştır",
    // English
    "try again",
    "retry it",
    "retry the task",
    "run it again",
    "rerun",
    "re-run",
];

const RETRY_KEYWORDS: &[&str] = &["retry", "tekrar", "yeniden"];

const RESUME_DIRECT: &[&str] = &[
    // Turkish
    "devam et",
    "devam edelim",
    "devam edin",
    "kaldığın yerden",
    "kaldigin yerden",
    "kaldığımız yerden",
    "sürdür",
    "surdur",
    "devam edebilir misin",
    // English
    "resume",
    "continue",
    "pick up where",
    "keep going",
    "carry on",
    "pick it up",
];

const RESUME_KEYWORDS: &[&str] = &["devam"];

const BUDGET_DIRECT: &[&str] = &[
    // Turkish
    "bütçeyi arttırdım",
    "butceyi arttirdim",
    "bütçeyi güncelledim",
    "limiti arttırdım",
    "limiti yükselttim",
    "token limitini arttırdım",
    "token limitini yükselttim",
    "daha fazla token",
    // English
    "increased the budget",
    "increased budget",
    "raised the budget",
    "raised budget",
    "updated the limit",
    "updated limit",
    "raised the token",
    "raised tokens",
    "more tokens",
    "bigger budget",
];

const BUDGET_KEYWORDS: &[&str] = &[
    "budget",
    "bütçe",
    "butce",
    "limit",
    "token",
    "tokens",
    "arttır",
    "arttir",
    "yükselt",
    "yukselt",
    "increase",
    "raise",
    "raised",
    "increased",
];

const BUDGET_WORDS: &[&str] = &[
    "bütçeyi",
    "limiti",
    "limitini",
    "arttırdım",
    "yükselttim",
    "güncelledim",
    "daha fazla",
    "updated",
    "bigger",
    "more",
];

/// `ALL_PHRASES`, in the source's order.
const ALL_PHRASES: [&[&str]; 7] = [
    BUDGET_WORDS,
    RETRY_DIRECT,
    RETRY_KEYWORDS,
    RESUME_DIRECT,
    RESUME_KEYWORDS,
    BUDGET_DIRECT,
    BUDGET_KEYWORDS,
];

/// A keyword hit inside a longer request: reported, but below what anyone acts on.
const MENTION_CONFIDENCE: f64 = 0.5;

/// `.replace(/\s+/g, " ").trim()`.
fn collapse(text: &[u16]) -> JsString {
    trimmed(&JsString::from_units(replace(text, r"\s+", "g", " ")))
}

/// Lowercase, strip Turkish diacritics, collapse whitespace.
fn normalize(input: &JsString) -> JsString {
    let mut text = lower(input).into_units();
    for (source, with) in [
        ("ı", "i"),
        ("İ", "i"),
        // "İ".toLowerCase() leaves its dot behind.
        (r"\u0307", ""),
        // "artırdım" and "arttırdım" are both written.
        ("artt(?=i)", "art"),
        ("ç", "c"),
        ("ğ", "g"),
        ("ö", "o"),
        ("ş", "s"),
        ("ü", "u"),
    ] {
        text = replace(&text, source, "g", with);
    }
    collapse(&text)
}

/// The lowercased form too, so exact TR phrases still match.
fn lowered(input: &JsString) -> JsString {
    collapse(lower(input).units())
}

fn contains_any(haystack: &JsString, needles: &[&'static str]) -> Vec<&'static str> {
    needles
        .iter()
        .copied()
        .filter(|needle| {
            let text = JsString::from_units(units(needle));
            haystack.index_of(&lower(&text), 0).is_some()
                || haystack.index_of(&normalize(&text), 0).is_some()
        })
        .collect()
}

/// The hits in both forms of the message, each once, in the order first found.
fn hits(low: &JsString, norm: &JsString, needles: &[&'static str]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for hit in contains_any(low, needles)
        .into_iter()
        .chain(contains_any(norm, needles))
    {
        if !out.contains(&hit) {
            out.push(hit);
        }
    }
    out
}

/// `message.match(regex)?.[1]`.
fn first_group(message: &JsString, source: &str) -> Option<String> {
    let mut re = RegExp::from_str(source, "i").ok()?;
    let found = re.exec(message.units())?;
    let group = found.group(message.units(), 1)?;
    Some(String::from_utf16_lossy(group)).filter(|g| !g.is_empty())
}

/// A token count from a budget phrase; only explicit markers count.
fn extract_token_k(message: &JsString) -> Option<f64> {
    // "500k" / "500 k" / "500K tokens"
    if let Some(found) = first_group(message, r"(\d+(?:[.,]\d+)?)\s*k\b") {
        let raw = parse_float(&found.replacen(',', ".", 1));
        if raw.is_finite() && raw > 0.0 {
            return Some(raw);
        }
    }
    // Bare digits only right before an explicit token anchor.
    let found = first_group(message, r"(\d[\d_,]{2,})\s*(?:token|tok|tk)\b")?;
    let raw = parse_int(&found.replace(['_', ','], ""), 10);
    (raw.is_finite() && raw >= 1000.0).then(|| raw / 1000.0)
}

/// Classify the message into a recovery intent. Precedence: update_budget > retry > resume.
pub fn parse_recovery_intent(ctx: IntentParseContext<'_>) -> RecoveryIntent {
    let intent = classify(ctx);
    if intent.kind == RecoveryKind::None || intent.confidence <= MENTION_CONFIDENCE {
        return intent;
    }
    if is_bare_recovery_message(ctx.message, &ALL_PHRASES.concat()) {
        intent
    } else {
        RecoveryIntent {
            confidence: MENTION_CONFIDENCE,
            ..intent
        }
    }
}

fn classify(ctx: IntentParseContext<'_>) -> RecoveryIntent {
    let raw = trimmed(ctx.message);
    if raw.is_empty() {
        return RecoveryIntent::none();
    }
    let low = lowered(&raw);
    let norm = normalize(&raw);

    let budget_direct = hits(&low, &norm, BUDGET_DIRECT);
    let budget_keyword = hits(&low, &norm, BUDGET_KEYWORDS);
    let retry_direct = hits(&low, &norm, RETRY_DIRECT);
    let retry_keyword = hits(&low, &norm, RETRY_KEYWORDS);
    let resume_direct = hits(&low, &norm, RESUME_DIRECT);
    let resume_keyword = hits(&low, &norm, RESUME_KEYWORDS);

    // 1. Budget-update intent (highest precedence)
    let token_k = extract_token_k(&low);
    // With no figure to set, a report that also says go on is a request to resume.
    let go_on = [
        &retry_direct,
        &resume_direct,
        &retry_keyword,
        &resume_keyword,
    ]
    .iter()
    .any(|hits| !hits.is_empty());
    if !budget_direct.is_empty() {
        return RecoveryIntent {
            token_k,
            and_continue: (token_k.is_none() && go_on).then_some(true),
            ..RecoveryIntent::of(RecoveryKind::UpdateBudget, 0.9, budget_direct)
        };
    }
    // Keyword + explicit number → strong signal even without the full phrase.
    if !budget_keyword.is_empty() && token_k.is_some() {
        return RecoveryIntent {
            token_k,
            ..RecoveryIntent::of(RecoveryKind::UpdateBudget, 0.8, budget_keyword)
        };
    }
    // A pending budget_exceeded checkpoint + budget keyword → weak match.
    if ctx.has_pending_checkpoint
        && ctx.last_checkpoint_stage == Some("budget_exceeded")
        && !budget_keyword.is_empty()
        && !(go_on && reports_repair(&raw))
    {
        return RecoveryIntent {
            token_k,
            ..RecoveryIntent::of(RecoveryKind::UpdateBudget, 0.5, budget_keyword)
        };
    }

    // 2. Retry intent
    if !retry_direct.is_empty() {
        return RecoveryIntent::of(RecoveryKind::Retry, 0.9, retry_direct);
    }
    if !retry_keyword.is_empty() {
        let confidence = if ctx.has_pending_checkpoint { 0.7 } else { 0.6 };
        return RecoveryIntent::of(RecoveryKind::Retry, confidence, retry_keyword);
    }

    // 3. Resume intent
    if !resume_direct.is_empty() {
        return RecoveryIntent::of(RecoveryKind::Resume, 0.9, resume_direct);
    }
    if !resume_keyword.is_empty() && ctx.has_pending_checkpoint {
        return RecoveryIntent::of(RecoveryKind::Resume, 0.5, resume_keyword);
    }

    RecoveryIntent::none()
}

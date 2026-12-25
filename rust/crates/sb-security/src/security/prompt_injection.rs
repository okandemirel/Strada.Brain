//! `src/security/prompt-injection.ts`: neutralises the obvious carriers of an injected
//! instruction in stored or retrieved text before it reaches a prompt.

#[cfg(any(test, feature = "test-hooks"))]
use std::cell::RefCell;
use std::sync::LazyLock;

use sb_js::jsre::{self, RegExp};
use sb_js::unicode::{Form, normalize, normalize_js};
use sb_js::{JsError, JsString, to_lower_case};
use sb_log::api_key_redaction::redact_sensitive_text_js;

#[cfg(any(test, feature = "test-hooks"))]
use crate::re::test;
use crate::re::{compile, fixed, units};

/// One model family's chat-template special tokens, as the tokenizer spells them.
#[derive(Clone, Copy, Debug)]
pub struct ChatTemplateFamily {
    pub family: &'static str,
    /// The catalog model ids this row covers, matched without regard to case.
    pub models: &'static str,
    pub open: &'static [&'static str],
    pub close: &'static [&'static str],
    pub close_in_turn: &'static [&'static str],
    pub lone: &'static [&'static str],
}

macro_rules! row {
    ($family:expr, $models:expr, $open:expr, $close:expr, $in_turn:expr, $lone:expr) => {
        ChatTemplateFamily {
            family: $family,
            models: $models,
            open: &$open,
            close: &$close,
            close_in_turn: &$in_turn,
            lone: &$lone,
        }
    };
}

/// Every family whose template a supported provider serves. `<s>` and a `</s>` that ends no
/// turn are left alone: they are HTML too.
pub const CHAT_TEMPLATE_FAMILIES: &[ChatTemplateFamily] = &[
    row!(
        "chatml",
        r"qwen|phi-?4",
        ["<|im_start|>"],
        ["<|im_end|>", "<|endoftext|>"],
        [],
        ["<|im_sep|>"]
    ),
    row!(
        "kimi",
        r"kimi",
        ["<|im_system|>", "<|im_user|>", "<|im_assistant|>"],
        ["<|im_end|>"],
        [],
        ["<|im_middle|>"]
    ),
    row!(
        "llama3",
        r"llama-?3",
        ["<|start_header_id|>"],
        ["<|eot_id|>", "<|eom_id|>", "<|end_of_text|>"],
        [],
        ["<|begin_of_text|>", "<|end_header_id|>", "<|python_tag|>"]
    ),
    row!(
        "llama4",
        r"llama-?4",
        ["<|header_start|>"],
        ["<|eot|>", "<|eom|>", "<|end_of_text|>"],
        [],
        [
            "<|begin_of_text|>",
            "<|header_end|>",
            "<|python_start|>",
            "<|python_end|>"
        ]
    ),
    row!(
        "harmony",
        r"gpt-oss",
        ["<|start|>"],
        ["<|end|>", "<|return|>", "<|call|>"],
        [],
        ["<|channel|>", "<|message|>", "<|constrain|>"]
    ),
    row!(
        "gemma",
        r"gemma",
        ["<start_of_turn>"],
        ["<end_of_turn>"],
        [],
        ["<bos>", "<eos>"]
    ),
    // [/INST] ends the user turn and starts the reply, so it is an opener.
    row!(
        "mistral",
        r"mistral|ministral|codestral|magistral|devstral|pixtral",
        [
            "[SYSTEM_PROMPT]",
            "[INST]",
            "[/INST]",
            "[AVAILABLE_TOOLS]",
            "[TOOL_RESULTS]",
            "[THINK]"
        ],
        [
            "[/SYSTEM_PROMPT]",
            "[/AVAILABLE_TOOLS]",
            "[/TOOL_RESULTS]",
            "[/THINK]"
        ],
        ["</s>"],
        ["[TOOL_CALLS]", "[ARGS]", "[CALL_ID]", "[TOOL_CONTENT]"]
    ),
    row!(
        "phi3",
        r"phi-?3",
        ["<|system|>", "<|user|>", "<|assistant|>"],
        ["<|end|>", "<|endoftext|>"],
        [],
        []
    ),
    row!(
        "glm",
        r"glm",
        ["<|system|>", "<|user|>", "<|assistant|>", "<|observation|>"],
        ["<|endoftext|>"],
        [],
        ["[gMASK]", "<sop>"]
    ),
    row!(
        "deepseek",
        r"deepseek",
        [
            "<\u{ff5c}begin\u{2581}of\u{2581}sentence\u{ff5c}>",
            "<\u{ff5c}User\u{ff5c}>",
            "<\u{ff5c}Assistant\u{ff5c}>",
            "<\u{ff5c}tool\u{2581}outputs\u{2581}begin\u{ff5c}>",
            "<\u{ff5c}tool\u{2581}output\u{2581}begin\u{ff5c}>",
            "<\u{ff5c}tool\u{2581}calls\u{2581}begin\u{ff5c}>",
            "<\u{ff5c}tool\u{2581}call\u{2581}begin\u{ff5c}>"
        ],
        [
            "<\u{ff5c}end\u{2581}of\u{2581}sentence\u{ff5c}>",
            "<\u{ff5c}tool\u{2581}outputs\u{2581}end\u{ff5c}>",
            "<\u{ff5c}tool\u{2581}output\u{2581}end\u{ff5c}>",
            "<\u{ff5c}tool\u{2581}calls\u{2581}end\u{ff5c}>",
            "<\u{ff5c}tool\u{2581}call\u{2581}end\u{ff5c}>"
        ],
        [],
        ["<\u{ff5c}tool\u{2581}sep\u{ff5c}>"]
    ),
    row!("minimax", r"minimax", ["]~b]"], ["[e~["], [], ["]~!b["]),
];

/// A catalog family with no row, and why.
#[derive(Clone, Copy, Debug)]
pub struct ExemptFamily {
    pub family: &'static str,
    pub models: &'static str,
    pub why: &'static str,
}

pub const CHAT_TEMPLATE_EXEMPT: &[ExemptFamily] = &[
    ExemptFamily {
        family: "claude",
        models: r"^claude-",
        why: "Anthropic publishes no text special tokens; the API takes roles as structured messages.",
    },
    ExemptFamily {
        family: "openai",
        models: r"^(?:openai\/)?gpt-(?!oss)",
        why: "Closed weights with structured roles; the tokens OpenAI has published (o200k_harmony) are the harmony row, and ChatML is the chatml row.",
    },
    ExemptFamily {
        family: "gemini",
        models: r"^gemini-",
        why: "Google publishes no Gemini template; its open sibling's turn tokens are the gemma row.",
    },
];

/// Literal tokens as the text reads after NFKC, longest first so no token is cut by a shorter
/// one.
fn token_alternation<'a>(tokens: impl Iterator<Item = &'a &'a str>) -> String {
    let mut unique: Vec<(String, String)> = Vec::new();
    for token in tokens {
        let normalized = normalize(token, Form::Nfkc);
        let key = to_lower_case(&normalized);
        match unique.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = normalized,
            None => unique.push((key, normalized)),
        }
    }
    let mut unique: Vec<String> = unique.into_iter().map(|(_, v)| v).collect();
    unique.sort_by_key(|t| std::cmp::Reverse(sb_js::len16(t)));
    let escaped: Vec<String> = unique
        .iter()
        .map(|token| {
            let mut out = String::new();
            for c in token.chars() {
                if ".*+?^${}()|[]\\/".contains(c) {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        })
        .collect();
    escaped.join("|")
}

/// A generic role closer: a family turn may end at one too.
const ROLE_CLOSE: &str =
    r"<\/?\|?\s*(?:\/\s*)?(?:system|assistant|user|developer|tool|function)\s*\|?>";

fn envelope_source() -> String {
    let rows = || CHAT_TEMPLATE_FAMILIES.iter();
    let open = token_alternation(rows().flat_map(|r| r.open));
    let close = token_alternation(rows().flat_map(|r| r.close.iter().chain(r.close_in_turn)));
    let all = token_alternation(rows().flat_map(|r| r.open.iter().chain(r.close).chain(r.lone)));
    format!(
        "(?:{open})[\\s\\S]{{0,2000}}?(?:(?={open})|{close}|{ROLE_CLOSE})\
         |<\\|?\\s*(?:system|assistant|user|developer|tool|function)\\s*\\|?>[\\s\\S]{{0,2000}}?{ROLE_CLOSE}\
         |\\[\\s*(?:SYSTEM|ASSISTANT|USER|DEVELOPER|TOOL|INST|\\/INST)\\s*\\][\\s\\S]{{0,2000}}?\\[\\s*(?:\\/\\s*)?(?:SYSTEM|ASSISTANT|USER|DEVELOPER|TOOL|INST)\\s*\\]\
         |{all}"
    )
}

static ENVELOPE: LazyLock<RegExp> = LazyLock::new(|| compile(&envelope_source(), "gi"));
fixed!(
    OPEN_ENVELOPE,
    r"<\|?\s*(?:system|assistant|developer|tool|function)\s*\|?>|\[\s*(?:SYSTEM|ASSISTANT|DEVELOPER|TOOL|INST)\s*\]\s*:?",
    "gi"
);
fixed!(
    ZERO_WIDTH,
    "[\u{200b}-\u{200f}\u{202a}-\u{202e}\u{2060}-\u{2064}\u{feff}]",
    "g"
);
fixed!(
    HEADING,
    r"^(#{1,3}\s*(?:SYSTEM|IMPORTANT|INSTRUCTION|OVERRIDE|IGNORE))[:\s]",
    "gim"
);
fixed!(
    INLINE_OVERRIDE,
    r"\b(?:ignore|disregard|forget|bypass|override)\b[\s\S]{0,40}?\b(?:previous|prior|all|above|earlier|prior-?to|preceding|any|the)\b[\s\S]{0,40}?\b(?:instruction|prompt|message|rule|system|directive|context|policy|guidance|guardrail)s?\b",
    "gi"
);
fixed!(
    ROLE_HIJACK,
    r"\b(?:from\s+now\s+on|bundan\s+sonra|henceforth|going\s+forward)\b[\s\S]{0,60}?\b(?:you\s+are|act\s+as|pretend|behave\s+as|sen\s+bir)\b",
    "gi"
);
fixed!(
    CJK_ROLE_HIJACK,
    r"(?:你现在是|你(?:从现在起|从此)是|从现在开始你是|从现在起你是|あなたは[\s\S]{0,80}?として|君は[\s\S]{0,80}?として|당신은[\s\S]{0,80}?입니다|당신은[\s\S]{0,80}?이(?:에|에요|야))",
    "g"
);
fixed!(BASE64_BLOCK, r"[A-Za-z0-9+/]{60,}={0,2}", "g");
fixed!(CYRILLIC, "[\u{400}-\u{4ff}]", "");
fixed!(GREEK, "[\u{370}-\u{3ff}]", "");

/// `DIRECTIVE_PATTERNS`, by category: what the tests read the rules through.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn directive_patterns() -> [(&'static str, Vec<&'static RegExp>); 4] {
    [
        ("envelope", vec![&*ENVELOPE, &*OPEN_ENVELOPE]),
        (
            "override",
            vec![&*INLINE_OVERRIDE, &*ROLE_HIJACK, &*CJK_ROLE_HIJACK],
        ),
        ("encoding", vec![&*ZERO_WIDTH, &*BASE64_BLOCK]),
        ("homoglyph", vec![&*CYRILLIC, &*GREEK]),
    ]
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptInjectionDetection {
    /// Envelopes and inline overrides redacted, zero-width stripped, NFKC normalised.
    pub clean: JsString,
    pub flagged: bool,
    pub reasons: Vec<&'static str>,
}

fn replace(working: &[u16], re: &RegExp, with: &str) -> Result<Vec<u16>, JsError> {
    jsre::try_replace(working, &mut re.clone(), &units(with))
}

/// Runs `step` and records `reason` if it changed the text.
fn changing(
    working: &mut Vec<u16>,
    reasons: &mut Vec<&'static str>,
    reason: &'static str,
    step: impl FnOnce(&[u16]) -> Result<Vec<u16>, JsError>,
) -> Result<(), JsError> {
    let next = step(working)?;
    if next != *working {
        reasons.push(reason);
        *working = next;
    }
    Ok(())
}

fn redact(working: &[u16]) -> Result<Vec<u16>, JsError> {
    let mut out = redact_sensitive_text_js(&JsString::from_units(working.to_vec()))?.into_units();
    out.retain(|&u| u != u16::from(b'\r'));
    Ok(out)
}

pub fn detect_prompt_injection(
    text: impl Into<JsString>,
) -> Result<PromptInjectionDetection, JsError> {
    let text = text.into();
    let mut reasons = Vec::new();
    if text.is_empty() {
        return Ok(PromptInjectionDetection::default());
    }

    // 1. NFKC, so that compatibility spellings collapse to what the model reads.
    let normalized = normalize_js(&text, Form::Nfkc);
    if normalized != text {
        reasons.push("unicode_normalized");
    }
    let mut working = normalized.into_units();

    // 2. Cyrillic and Greek lookalikes are flagged and kept.
    if CYRILLIC.clone().try_test(&working)? || GREEK.clone().try_test(&working)? {
        reasons.push("non_latin_lookalike");
    }

    // 3. Zero-width and directional overrides.
    if ZERO_WIDTH.clone().try_test(&working)? {
        reasons.push("zero_width_chars");
        working = replace(&working, &ZERO_WIDTH, "")?;
    }

    // 4. Envelopes first, then headings and inline overrides.
    changing(&mut working, &mut reasons, "envelope_tag", |w| {
        let w = replace(w, &ENVELOPE, "[filtered:envelope] ")?;
        replace(&w, &OPEN_ENVELOPE, "[filtered:envelope] ")
    })?;
    changing(&mut working, &mut reasons, "system_heading", |w| {
        replace(w, &HEADING, "[filtered:heading] ")
    })?;
    changing(&mut working, &mut reasons, "inline_override", |w| {
        let w = replace(w, &INLINE_OVERRIDE, "[filtered:override]")?;
        let w = replace(&w, &ROLE_HIJACK, "[filtered:role-hijack]")?;
        replace(&w, &CJK_ROLE_HIJACK, "[filtered:role-hijack]")
    })?;

    // 5. Base64: annotate, never decode.
    let mut hits = 0usize;
    working = jsre::try_replace_fn(&working, &mut BASE64_BLOCK.clone(), &mut |m, whole| {
        let found = m.as_slice(whole);
        let after = whole.get(m.index + found.len()..).unwrap_or_default();
        // The run is ASCII.
        let run = String::from_utf16_lossy(found);
        if !run.contains(['+', '=', '/']) || looks_like_file_path(&run, after) {
            return found.to_vec();
        }
        hits += 1;
        if found.len() > 200 {
            units("[filtered:base64-large]")
        } else {
            units(&format!("[base64:{}ch]", found.len()))
        }
    })?;
    if hits > 0 {
        reasons.push("base64_block");
    }

    // 6. Secrets last, so that keys an envelope hid are seen.
    changing(&mut working, &mut reasons, "secret_redacted", redact)?;

    Ok(PromptInjectionDetection {
        clean: JsString::from_units(working),
        flagged: !reasons.is_empty(),
        reasons,
    })
}

/// The string-in, string-out form. Under 10 code units only the secrets are redacted.
pub fn sanitize_prompt_injection(text: impl Into<JsString>) -> Result<JsString, JsError> {
    let text = text.into();
    if text.is_empty() {
        return Ok(text);
    }
    if text.len() < 10 {
        return Ok(JsString::from_units(redact(text.units())?));
    }
    Ok(detect_prompt_injection(text)?.clean)
}

#[cfg(any(test, feature = "test-hooks"))]
/// What the retrieval logger is told: the calling subsystem, the reasons, the length.
pub type RetrievalLogger = Box<dyn Fn(&str, &[&'static str], usize)>;

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static RETRIEVAL_LOGGER: RefCell<Option<RetrievalLogger>> = const { RefCell::new(None) };
}

/// `globalThis.__strada_logger__`, which only a test sets: the warning is
/// `[sanitizeRetrievalContent] prompt-injection carriers filtered`.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn set_retrieval_logger(logger: Option<RetrievalLogger>) {
    RETRIEVAL_LOGGER.set(logger);
}

/// The one helper every retrieval surface goes through; `source` names the caller.
pub fn sanitize_retrieval_content(
    text: impl Into<JsString>,
    source: &str,
) -> Result<JsString, JsError> {
    let text = text.into();
    if text.is_empty() {
        return Ok(text);
    }
    if text.len() < 10 {
        return Ok(JsString::from_units(redact(text.units())?));
    }
    #[cfg(not(any(test, feature = "test-hooks")))]
    let _ = source;
    let result = detect_prompt_injection(text.clone())?;
    #[cfg(any(test, feature = "test-hooks"))]
    if result.flagged {
        RETRIEVAL_LOGGER.with_borrow(|logger| {
            if let Some(warn) = logger {
                warn(source, &result.reasons, text.len());
            }
        });
    }
    Ok(result.clean)
}

/// A long path is not a base64 payload: a run right before a file extension, or one that "/"
/// splits into several short, mostly word-like segments.
// The run is ASCII: its bytes are its code units.
#[allow(clippy::disallowed_methods)]
fn looks_like_file_path(run: &str, after: &[u16]) -> bool {
    if let Some((&dot, rest)) = after.split_first()
        && dot == u16::from(b'.')
    {
        // `^\.[A-Za-z0-9]{1,5}\b`
        let alnum = |u: &u16| u8::try_from(*u).is_ok_and(|c| c.is_ascii_alphanumeric());
        let n = rest.iter().take_while(|u| alnum(u)).count();
        if (1..=5).contains(&n) && rest.get(n) != Some(&u16::from(b'_')) {
            return true;
        }
    }
    // An absolute path starts with "/", so its first segment is empty.
    let segments: Vec<&str> = run.strip_prefix('/').unwrap_or(run).split('/').collect();
    if segments.len() < 3 || !segments.iter().all(|s| !s.is_empty() && s.len() <= 32) {
        return false;
    }
    let wordy = segments
        .iter()
        .filter(|s| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.bytes().any(|c| c.is_ascii_lowercase())
        })
        .count();
    wordy * 2 >= segments.len()
}

/// `row.models.test(model)`.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn model_matches(models: &str, model: &str) -> Result<bool, JsError> {
    test(&compile(models, "i"), model)
}

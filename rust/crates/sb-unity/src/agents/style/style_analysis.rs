//! `style-analysis.ts`: the LLM pass that derives a game's style profile from its design
//! document, with a keyword fallback.

use std::rc::Rc;
use std::sync::LazyLock;

use sb_budget::agents::providers::billed_call::{ProviderCallBilling, billed_stream_or_chat_text};
use sb_budget::campaign::campaign_billing::{campaign_billing, style_analysis_billing};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, StreamOrChatMode};
use sb_js::json::{self, Value};
use sb_js::jsre::RegExp;
use sb_js::{JsError, JsString, to_lower_case};
use sb_log::get_logger_safe;
use sb_log::logger::Meta;
use sb_values::agents::leaked_reasoning::strip_leaked_reasoning;
use sb_values::campaign::campaign_planner::{GDD_AUDIT_FULL_CHARS, window_gdd};

use super::style_profile::{
    DEFAULT_OUTLINE_COLOR, Outline, Proportions, StyleProfile, family_defaults,
};

pub use super::style_profile::STYLE_FAMILIES;

const ANALYSIS_SYSTEM: &str = include_str!("analysis_system.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Llm,
    KeywordFallback,
}

impl Source {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Llm => "llm",
            Source::KeywordFallback => "keyword-fallback",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    pub profile: StyleProfile,
    pub source: Source,
}

fn compile(source: &str, flags: &str) -> RegExp {
    match RegExp::from_str(source, flags) {
        Ok(re) => re,
        Err(e) => panic!(
            "a fixed expression does not compile: {source}: {}",
            e.message
        ),
    }
}

macro_rules! regex {
    ($name:ident, $source:expr, $flags:expr) => {
        static $name: LazyLock<RegExp> = LazyLock::new(|| compile($source, $flags));
    };
}

regex!(PIXEL, r"pixel[- ]?art|16[- ]?bit|8[- ]?bit", "");
regex!(LOW_POLY, r"low[- ]?poly|voxel", "");
regex!(PAINTERLY, r"painterly|watercolor|hand[- ]?painted", "");
regex!(
    TOON,
    r"\b(?:toon|cartoon|cel[- ]?shaded|chibi|comic[- ]?book)\b",
    ""
);
regex!(REALISTIC, r"realistic|pbr|military|shooter|simulation", "");
regex!(
    SAYS_REALTIME,
    r"\b(?:real[- ]?time (?:3d|render|rendering)|realtime|free(?:ly)?[- ]rotating camera|orbit camera|3d gameplay)\b",
    "i"
);
regex!(
    SAYS_PRERENDERED,
    r"\b(?:pre[- ]?rendered|sprite ?sheets?|billboard)\b",
    "i"
);
regex!(
    SAYS_SPRITES,
    r"\b(?:2d sprites?|sprite[- ]native|pixel[- ]?art)\b",
    "i"
);
regex!(HEX, r"#(?:[0-9a-f]{6}|[0-9a-f]{3})\b", "gi");

fn says(re: &RegExp, text: &[u16]) -> Result<bool, JsError> {
    re.clone().try_test(text)
}

/// Keyword fallback when the LLM is unavailable or unparseable.
fn infer_family(text: &JsString) -> Result<&'static str, JsError> {
    let lower: Vec<u16> = to_lower_case(&text.to_string_lossy())
        .encode_utf16()
        .collect();
    for (re, family) in [
        (&PIXEL, "pixel"),
        (&LOW_POLY, "lowpoly"),
        (&PAINTERLY, "painterly"),
        // Words that name a drawn look themselves.
        (&TOON, "toon-casual"),
        (&REALISTIC, "realistic"),
    ] {
        if says(re, &lower)? {
            return Ok(family);
        }
    }
    // An unrecognized document is unknown, not any family.
    Ok("unspecified")
}

/// The pipeline a family implies; what the document says about rendering outranks it.
fn pipeline_for(family: &str, text: &JsString) -> Result<&'static str, JsError> {
    for (re, pipeline) in [
        (&SAYS_REALTIME, "realtime-3d"),
        (&SAYS_PRERENDERED, "prerendered-frames"),
        (&SAYS_SPRITES, "sprite-native"),
    ] {
        if says(re, text.units())? {
            return Ok(pipeline);
        }
    }
    Ok(match family {
        "realistic" | "lowpoly" => "realtime-3d",
        // Nothing said about rendering: a 2D sprite pipeline is the least invasive default.
        "pixel" | "unspecified" | "toon-casual" | "painterly" => "sprite-native",
        _ => "prerendered-frames",
    })
}

/// Hex colours the document itself names, in document order (max 5).
///
/// # Errors
///
/// An expression that runs out of V8's backtracking stack.
pub fn palette_from_text(text: &JsString) -> Result<Vec<String>, JsError> {
    let units = text.units();
    let mut out: Vec<String> = Vec::new();
    for found in sb_js::jsre::match_all(units, &HEX)? {
        // The match is `#` and hex digits.
        let raw = String::from_utf16_lossy(found.as_slice(units)).to_ascii_lowercase();
        // The profile schema stores six digits.
        let hex = if <[u8]>::len(raw.as_bytes()) == 4 {
            let digits = raw.chars().skip(1).flat_map(|c| [c, c]);
            std::iter::once('#').chain(digits).collect()
        } else {
            raw
        };
        if !out.contains(&hex) {
            out.push(hex);
        }
        if out.len() == 5 {
            break;
        }
    }
    Ok(out)
}

/// The outermost balanced `{...}` in the reply.
fn extract_json_object(text: &JsString) -> Option<JsString> {
    let units = text.units();
    let start = units.iter().position(|&u| u == u16::from(b'{'))?;
    let mut depth = 0_i64;
    let mut in_string = false;
    let mut escape = false;
    for (i, &unit) in units.iter().enumerate().skip(start) {
        if escape {
            escape = false;
            continue;
        }
        match u8::try_from(unit).unwrap_or(0) {
            b'\\' => escape = true,
            b'"' => in_string = !in_string,
            _ if in_string => {}
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return units
                        .get(start..=i)
                        .map(|s| JsString::from_units(s.to_vec()));
                }
            }
            _ => {}
        }
    }
    None
}

/// `StyleAnalysis`.
pub struct StyleAnalysis {
    provider: Option<Rc<dyn IAIProvider>>,
    /// STREAMING_ENABLED: `Some(false)` analyzes with `chat()`, never `chatStream()`.
    streaming_enabled: Option<bool>,
}

fn warn(message: &str, meta: Option<Meta>) -> Result<(), JsError> {
    get_logger_safe().warn(message, meta)
}

fn call_failed(message: &JsString) -> Result<(), JsError> {
    let mut meta = Meta::new();
    meta.insert("error", Value::String(message.slice(0, Some(200))));
    warn(
        "Style analysis LLM call failed — falling back to keywords",
        Some(meta),
    )
}

impl StyleAnalysis {
    #[must_use]
    pub fn new(provider: Option<Rc<dyn IAIProvider>>, streaming_enabled: Option<bool>) -> Self {
        StyleAnalysis {
            provider,
            streaming_enabled,
        }
    }

    /// Derives the profile from the design document: LLM first, and a keyword fallback that
    /// never fails the pass.
    ///
    /// # Errors
    ///
    /// What the logger or the fallback throws.
    pub async fn analyze(&self, gdd_text: &JsString) -> Result<Analysis, JsError> {
        if let Some(provider) = self.provider.clone() {
            match self.asked(provider, gdd_text).await {
                Ok(Some(profile)) => {
                    return Ok(Analysis {
                        profile,
                        source: Source::Llm,
                    });
                }
                Ok(None) => {}
                Err(message) => call_failed(&message)?,
            }
        }

        let family = infer_family(gdd_text)?;
        let defaults = family_defaults(family);
        // The document's own colours, never an invented palette.
        let palette = palette_from_text(gdd_text)?;
        let notes = if palette.is_empty() {
            "derived by keyword fallback; the document names no colours, so the palette is a \
             neutral grey — review at the approval gate"
        } else {
            "derived by keyword fallback (palette read from the document) — review at the \
             approval gate"
        };
        let palette: Vec<JsString> = if palette.is_empty() {
            vec![JsString::from("#9aa0a6")]
        } else {
            palette.iter().map(|c| JsString::from(c.as_str())).collect()
        };
        let profile = StyleProfile {
            family: family.to_owned(),
            pipeline: pipeline_for(family, gdd_text)?.to_owned(),
            proportions: Proportions {
                width_scale: defaults.width_scale,
                head_scale: defaults.head_scale,
            },
            palette,
            outline: Outline {
                width: defaults.outline_width,
                color: JsString::from(DEFAULT_OUTLINE_COLOR),
            },
            shading: defaults.shading.to_owned(),
            references: Vec::new(),
            notes: JsString::from(notes),
        };
        Ok(Analysis {
            profile,
            source: Source::KeywordFallback,
        })
    }

    /// The `try` block: a profile, nothing usable, or the message of what it threw.
    async fn asked(
        &self,
        provider: Rc<dyn IAIProvider>,
        gdd_text: &JsString,
    ) -> Result<Option<StyleProfile>, JsString> {
        let thrown = |e: JsError| JsString::from(e.message.as_str());
        // `await import(...)`: the same windowing as campaign planning.
        std::future::ready(()).await;
        let billing = ProviderCallBilling::Ownerless(campaign_billing(style_analysis_billing()));
        let mut message = JsString::from("<gdd>\n");
        message.push(&window_gdd(gdd_text, Some(GDD_AUDIT_FULL_CHARS)));
        message.push_str("\n</gdd>\n\nExtract the style profile.");
        let response = billed_stream_or_chat_text(
            provider,
            billing,
            JsString::from(ANALYSIS_SYSTEM),
            message,
            None,
            Some(StreamOrChatMode {
                streaming: self.streaming_enabled,
            }),
        )
        .await
        .map_err(|e| JsString::from(e.message.as_str()))?;
        // Only the text outside closed thinking blocks is the answer.
        let answer = strip_leaked_reasoning(Some(&response.text));
        let found = if answer.reasoning_only {
            None
        } else {
            extract_json_object(&answer.text)
        };
        let Some(found) = found.filter(|t| !t.is_empty()) else {
            return Ok(None);
        };
        let parsed = json::parse_js(&found).map_err(thrown)?;
        match StyleProfile::parse(parsed) {
            Some(profile) => Ok(Some(profile)),
            None => {
                warn(
                    "Style analysis returned invalid JSON shape — falling back to keywords",
                    None,
                )
                .map_err(thrown)?;
                Ok(None)
            }
        }
    }
}

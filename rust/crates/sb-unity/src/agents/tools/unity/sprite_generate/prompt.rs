//! What a local model is asked for.

use std::sync::LazyLock;

use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_rt::yield_now;

use crate::agents::style::style_profile::load_style_profile;

fn fixed(source: &str, flags: &str) -> RegExp {
    match RegExp::from_str(source, flags) {
        Ok(re) => re,
        Err(e) => panic!(
            "a fixed expression does not compile: {source}: {}",
            e.message
        ),
    }
}

static REPORT_CUES: LazyLock<[RegExp; 6]> = LazyLock::new(|| {
    [
        fixed(r"https?:\/\/", "i"),
        fixed(r"[\\/]\w|\b\w+\.[a-z]{2,5}\b", "i"),
        fixed(r"\b\w*(?:_\w|[a-z0-9][A-Z])\w*\b", ""),
        fixed(r"\b\d+\s*%|\b\d+\s*\/\s*\d+\b", ""),
        fixed(r"(?<![#\w-])\d{2,}(?![-\w])", ""),
        fixed(r"[\u2713\u2714\u2717\u2718]|\bTODO\b|\bFIXME\b", "i"),
    ]
});

static SENTENCE_END: LazyLock<RegExp> = LazyLock::new(|| fixed(r"(?<=[.!?])\s+", "g"));

fn reports(units: &[u16]) -> bool {
    REPORT_CUES.iter().any(|cue| cue.clone().test(units))
}

/// A sentence that reports on the work instead of describing a look: a link, a path or file
/// name, a code identifier, a proportion, a bare figure or a progress mark.
#[must_use]
pub fn reads_as_report(sentence: &str) -> bool {
    reports(&sentence.encode_utf16().collect::<Vec<_>>())
}

/// The sentences, as `split(/(?<=[.!?])\s+/)` gives them.
fn sentences(text: &[u16]) -> Vec<&[u16]> {
    let mut ends = SENTENCE_END.clone();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(m) = ends.exec(text) {
        out.push(&text[from..m.index]);
        from = m.end;
    }
    out.push(&text[from..]);
    out
}

/// The part of style.json's notes that describes a look: the first `|` segment, without the
/// sentences that read as a report.
#[must_use]
pub fn style_notes_for_prompt(notes: &JsString) -> JsString {
    let first = notes
        .units()
        .split(|&u| u == u16::from(b'|'))
        .next()
        .unwrap_or_default();
    let kept: Vec<&[u16]> = sentences(sb_js::trim_units(first))
        .into_iter()
        .filter(|s| !reports(s))
        .collect();
    let joined = kept.join(&u16::from(b' '));
    JsString::from_units(sb_js::trim_units(&joined).to_vec()).slice(0, Some(220))
}

/// The default diffusion prompt for a name, steered by the project's style.json. Without one,
/// nothing is assumed.
pub async fn default_prompt(raw_name: String, project_path: String) -> JsString {
    // `await import(...)` of the style profile.
    yield_now().await;
    let (family, notes) = load_style_profile(&project_path).map_or_else(
        || ("unspecified".to_owned(), JsString::new()),
        |p| (p.family, style_notes_for_prompt(&p.notes)),
    );
    // Capitals open a word; then trimmed, collapsed and lower-cased.
    let spaced: String = raw_name
        .chars()
        .flat_map(|c| c.is_ascii_uppercase().then_some(' ').into_iter().chain([c]))
        .collect();
    let words = sb_js::trim(&spaced)
        .split(|c: char| sb_js::trim(c.encode_utf8(&mut [0; 4])).is_empty())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let subject = sb_js::to_lower_case(&words);
    // The project's own notes belong to every family.
    let head = match family.as_str() {
        "realistic" => format!(
            "realistic game render of {subject}, detailed natural materials, single subject \
             centered, isolated on plain background"
        ),
        "pixel" => format!(
            "16-bit pixel-art game sprite of {subject}, limited palette, crisp pixels, single \
             subject centered, plain background"
        ),
        "lowpoly" => format!(
            "low-poly 3d render of {subject}, flat shaded, clean geometry, single subject \
             centered, plain background"
        ),
        "painterly" => format!(
            "hand-painted game art of {subject}, soft brush strokes, storybook style, single \
             subject centered, plain background"
        ),
        "toon-casual" => format!(
            "toon-style game sprite of {subject}, simple bold shapes, cel shading, single \
             subject centered, isolated on plain white background, studio quality"
        ),
        _ => format!(
            "game sprite of {subject}, single subject centered, isolated on plain white \
             background, studio quality"
        ),
    };
    let mut out = JsString::from(head.as_str());
    if !notes.is_empty() {
        out.push_str("; ");
        out.push(&notes);
    }
    out
}

/// What the draw must not contain, without contradicting what the project asked for.
pub async fn default_negative(project_path: String, keep_background: bool) -> String {
    // `await import(...)` of the style profile.
    yield_now().await;
    let family =
        load_style_profile(&project_path).map_or_else(|| "unspecified".to_owned(), |p| p.family);
    let mut terms = vec![
        "blurry",
        "watermark",
        "signature",
        "text",
        "logo",
        "multiple characters",
        "cropped",
        "deformed",
        "extra limbs",
    ];
    // A realistic project asked for exactly what this used to forbid.
    if family != "realistic" {
        terms.splice(0..0, ["photo", "realistic"]);
    }
    // A caller that wants the background wants the background.
    if !keep_background {
        terms.extend(["dark background", "pattern background", "scenery"]);
    }
    terms.join(", ")
}

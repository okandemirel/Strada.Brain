//! `windowGdd`, `GDD_AUDIT_FULL_CHARS`, `requirementTokens`, `balancedJsonObjects`,
//! `splitGddSections` and `extractJsonObject` of `campaign/campaign-planner.ts`.

use sb_js::json::Value;
use sb_js::number::js_max as max;
use sb_js::number::number_to_string;
use sb_js::{ErrorKind, JsError, JsString, number, trim_units};
use sb_log::{Meta, get_logger_safe};

use crate::agents::leaked_reasoning::strip_leaked_reasoning;
use crate::js_regex::{js, replace, split, test};

pub const GDD_AUDIT_FULL_CHARS: f64 = 400_000.0;
pub const GDD_BRIEF_CHUNK_CHARS: f64 = 40_000.0;
pub const GDD_BRIEF_MAX_CHUNKS: f64 = 16.0;

const GDD_FULL_CHARS: f64 = 150_000.0;
const GDD_HEAD_CHARS: f64 = 50_000.0;
const GDD_TAIL_CHARS: f64 = 30_000.0;
const GDD_OUTLINE_CHARS: f64 = 20_000.0;

js_regex!(
    SECTION_LINE_RE,
    r"^\s{0,3}(?:#{1,3}\s+\S|\d{1,2}(?:\.\d{1,2}){0,2}\.?\s+\p{Lu}[^\n]{2,70}$)",
    "u"
);
js_regex!(DEFINITION_LINE_RE, r"^\s*\p{Lu}[^:\n]{2,60}:\s+\S", "u");
js_regex!(
    STRUCTURE_LINE_RE,
    r"^\s*(#{1,6}\s|\||[-*•]\s|\d{1,3}[.)]\s)",
    ""
);
js_regex!(LINE_BREAK_RE, r"\r?\n", "");
js_regex!(PARAGRAPH_BREAK_RE, r"\n\s*\n", "");
js_regex!(HEADING_MARKS_RE, r"^\s{0,3}#{1,3}\s+", "");
js_regex!(
    VERDICT_TAIL_RE,
    r":\s*(?:absent|missing|no milestone implemented it).*$",
    "i"
);
js_regex!(CAMEL_RE, r"(\p{Ll})(\p{Lu})", "gu");
js_regex!(NOT_WORD_RE, r"[^\p{L}\p{N}]+", "u");

/// `ToIntegerOrInfinity`, as `slice` reads its arguments.
fn integer(n: f64) -> i64 {
    // NaN casts to 0 and the infinities saturate.
    n.trunc() as i64
}

fn joined(parts: &[Vec<u16>], separator: &str) -> Vec<u16> {
    let separator: Vec<u16> = separator.encode_utf16().collect();
    parts.join(separator.as_slice())
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub heading: JsString,
    pub text: JsString,
}

#[derive(Clone)]
struct Piece {
    heading: Vec<u16>,
    text: Vec<u16>,
}

/// `text.lastIndexOf(unit, from)`.
fn last_index_of(text: &[u16], unit: u16, from: f64) -> f64 {
    // A NaN position is the end of the text.
    let from = if from.is_nan() {
        text.len()
    } else {
        integer(from).clamp(0, text.len() as i64) as usize
    };
    let head = text.get(..text.len().min(from + 1)).unwrap_or_default();
    head.iter()
        .rposition(|&u| u == unit)
        .map_or(-1.0, |at| at as f64)
}

/// A paragraph longer than a chunk is cut at whitespace.
fn cut_paragraph(paragraph: &[u16], chunk_chars: f64) -> Result<Vec<Vec<u16>>, JsError> {
    let mut pieces = Vec::new();
    let mut rest = paragraph.to_vec();
    while rest.len() as f64 > chunk_chars {
        let cut = max(
            max(
                last_index_of(&rest, u16::from(b'\n'), chunk_chars),
                last_index_of(&rest, u16::from(b' '), chunk_chars),
            ),
            (chunk_chars / 2.0).floor(),
        );
        let whole = js(rest);
        pieces.push(whole.slice(0, Some(integer(cut))).into_units());
        let next = trim_start_units(whole.slice(integer(cut), None).units());
        // The original's RangeError for a cut that takes nothing off.
        if next.len() == whole.len() {
            return Err(JsError {
                kind: ErrorKind::RangeError,
                message: "Invalid array length".to_owned(),
            });
        }
        rest = next;
    }
    pieces.push(rest);
    Ok(pieces)
}

fn trim_start_units(text: &[u16]) -> Vec<u16> {
    let is_space = |u: &u16| char::from_u32(u32::from(*u)).is_some_and(sb_js::is_js_space);
    text.iter().copied().skip_while(is_space).collect()
}

/// `splitGddSections`: the document cut at its headings into chunks of at most `chunk_chars`.
///
/// # Errors
///
/// `RangeError: Invalid array length` where a cut takes nothing off a paragraph, and the
/// `TypeError` of merging below one chunk (`max_chunks` under 1).
pub fn split_gdd_sections(
    gdd_text: &JsString,
    chunk_chars: Option<f64>,
    max_chunks: Option<f64>,
) -> Result<Vec<Section>, JsError> {
    let chunk_chars = chunk_chars.unwrap_or(GDD_BRIEF_CHUNK_CHARS);
    let max_chunks = max_chunks.unwrap_or(GDD_BRIEF_MAX_CHUNKS);
    let mut sections: Vec<Piece> = Vec::new();
    let mut heading = units("(start of document)");
    let mut buffer: Vec<Vec<u16>> = Vec::new();
    let flush = |heading: &[u16], buffer: &mut Vec<Vec<u16>>, sections: &mut Vec<Piece>| {
        let text = trim_units(&joined(buffer, "\n")).to_vec();
        if !text.is_empty() {
            sections.push(Piece {
                heading: heading.to_vec(),
                text,
            });
        }
        buffer.clear();
    };
    for line in split(&LINE_BREAK_RE, gdd_text.units()) {
        if test(&SECTION_LINE_RE, &line) {
            flush(&heading, &mut buffer, &mut sections);
            heading = trim_units(&replace(&HEADING_MARKS_RE, &line, "")).to_vec();
        }
        buffer.push(line);
    }
    flush(&heading, &mut buffer, &mut sections);

    // Oversize sections split at paragraph boundaries.
    let mut sized: Vec<Piece> = Vec::new();
    let part_heading = |heading: &[u16], index: usize| {
        let mut out = heading.to_vec();
        out.extend(units(&format!(" (part {index})")));
        out
    };
    for section in sections {
        if section.text.len() as f64 <= chunk_chars {
            sized.push(section);
            continue;
        }
        let mut paragraphs = Vec::new();
        for paragraph in split(&PARAGRAPH_BREAK_RE, &section.text) {
            paragraphs.extend(cut_paragraph(&paragraph, chunk_chars)?);
        }
        let mut part: Vec<Vec<u16>> = Vec::new();
        let mut part_len = 0_usize;
        let mut index = 1;
        for paragraph in paragraphs {
            if (part_len + paragraph.len()) as f64 > chunk_chars && !part.is_empty() {
                sized.push(Piece {
                    heading: part_heading(&section.heading, index),
                    text: joined(&part, "\n\n"),
                });
                index += 1;
                part.clear();
                part_len = 0;
            }
            part_len += paragraph.len() + 2;
            part.push(paragraph);
        }
        if !part.is_empty() {
            sized.push(Piece {
                heading: if index > 1 {
                    part_heading(&section.heading, index)
                } else {
                    section.heading.clone()
                },
                text: joined(&part, "\n\n"),
            });
        }
    }

    // Tiny neighbours merged, and the whole list held to `max_chunks` by merging.
    let merge = |into: &mut Piece, other: &Piece| {
        into.heading.extend(units(" + "));
        into.heading.extend_from_slice(&other.heading);
        into.text.extend(units("\n\n"));
        into.text.extend_from_slice(&other.text);
    };
    let mut merged: Vec<Piece> = Vec::new();
    for section in sized {
        let small = |piece: &Piece| (piece.text.len() as f64) < chunk_chars / 4.0;
        match merged.last_mut() {
            Some(last)
                if (last.text.len() + section.text.len() + 2) as f64 <= chunk_chars
                    && (small(last) || small(&section)) =>
            {
                merge(last, &section);
            }
            _ => merged.push(section),
        }
    }
    while merged.len() as f64 > max_chunks {
        // Merge the smallest adjacent pair.
        let pair = |at: usize| {
            merged
                .get(at..at + 2)
                .map(|two| two.iter().map(|p| p.text.len()).sum::<usize>())
        };
        let mut best = 0;
        for i in 0..merged.len().saturating_sub(1) {
            if pair(i) < pair(best) {
                best = i;
            }
        }
        if best + 1 >= merged.len() {
            return Err(JsError {
                kind: ErrorKind::TypeError,
                message: "Cannot read properties of undefined (reading 'heading')".to_owned(),
            });
        }
        let next = merged.remove(best + 1);
        if let Some(piece) = merged.get_mut(best) {
            merge(piece, &next);
        }
    }
    Ok(merged
        .into_iter()
        .map(|p| Section {
            heading: js(p.heading),
            text: js(p.text),
        })
        .collect())
}

/// The headings, tables, lists and short definition lines of a text.
fn structural_lines(text: &[u16]) -> Vec<u16> {
    let lines: Vec<Vec<u16>> = text
        .split(|&u| u == u16::from(b'\n'))
        .filter(|line| {
            test(&STRUCTURE_LINE_RE, line) || (test(&DEFINITION_LINE_RE, line) && line.len() <= 160)
        })
        .map(<[u16]>::to_vec)
        .collect();
    joined(&lines, "\n")
}

/// `structuralOutline` of `campaign/campaign-planner.ts`: what stands in for a section brief
/// that could not be made. The original's `cap` is 4000 where it leaves it out.
pub fn structural_outline(text: &JsString, cap: Option<i64>) -> JsString {
    js(structural_lines(text.units())).slice(0, Some(cap.unwrap_or(4_000)))
}

/// `windowGdd`: a document over the threshold as its head, an extract of its middle and its
/// tail.
pub fn window_gdd(gdd_text: &JsString, full_threshold: Option<f64>) -> JsString {
    let full_threshold = full_threshold.unwrap_or(GDD_FULL_CHARS);
    if gdd_text.len() as f64 <= full_threshold {
        return gdd_text.clone();
    }
    let scale = max(1.0, full_threshold / GDD_FULL_CHARS);
    let head_chars = integer(number::round(GDD_HEAD_CHARS * scale));
    let tail_chars = integer(number::round(GDD_TAIL_CHARS * scale));
    let outline_chars = number::round(GDD_OUTLINE_CHARS * scale);
    let head = gdd_text.slice(0, Some(head_chars));
    let tail = gdd_text.slice(tail_chars.saturating_neg(), None);
    let middle = gdd_text.slice(head_chars, Some(tail_chars.saturating_neg()));
    let structural = js(structural_lines(middle.units()));
    let mut outline = structural.slice(0, Some(integer(outline_chars)));
    let mut marker_note =
        "its structural outline (headings, tables, lists, schedules) follows".to_owned();
    if structural.len() as f64 > outline_chars {
        marker_note.push_str(&format!(
            " (outline truncated to {} of {} chars)",
            number_to_string(outline_chars),
            structural.len()
        ));
    }
    let enough = structural.len() as f64 >= middle.len() as f64 * 0.02;
    if !enough {
        // Structure-less middle: evenly-spaced samples.
        let sample_count = 10;
        let sample_len = (outline_chars / f64::from(sample_count)).floor();
        let stride = (middle.len() as f64 / f64::from(sample_count)).floor();
        let samples: Vec<Vec<u16>> = (0..sample_count)
            .map(|i| {
                let from = f64::from(i) * stride;
                middle
                    .slice(integer(from), Some(integer(from + sample_len)))
                    .into_units()
            })
            .collect();
        outline = js(joined(&samples, "\n[...]\n"));
        marker_note =
            "the document has no markdown structure; evenly-spaced samples of the middle follow"
                .to_owned();
    }
    let mut meta = Meta::new();
    meta.insert("totalChars", Value::Number(gdd_text.len() as f64));
    meta.insert("middleChars", Value::Number(middle.len() as f64));
    meta.insert("outlineChars", Value::Number(outline.len() as f64));
    meta.insert("structural", Value::Bool(enough));
    // A log call never fails its caller here.
    let _ = get_logger_safe().warn(
        "GDD windowed for planning — middle content reduced",
        Some(meta),
    );
    js(joined(
        &[
            head.into_units(),
            units(&format!(
                "\n[... middle elided ({} chars); {marker_note} ...]\n",
                middle.len()
            )),
            outline.into_units(),
            units("\n[... end of middle extract ...]\n"),
            tail.into_units(),
        ],
        "\n",
    ))
}

pub const REQUIREMENT_STOPWORDS: [&str; 76] = [
    "that",
    "this",
    "with",
    "from",
    "into",
    "when",
    "then",
    "than",
    "were",
    "been",
    "have",
    "will",
    "must",
    "should",
    "after",
    "before",
    "their",
    "there",
    "which",
    "while",
    "about",
    "every",
    "each",
    "also",
    "only",
    "more",
    "some",
    "such",
    "them",
    "they",
    "what",
    "where",
    "your",
    "game",
    "player",
    "players",
    "absent",
    "missing",
    "implemented",
    "delivered",
    "required",
    "requirement",
    "milestone",
    "sprint",
    "shipped",
    "landed",
    "does",
    "make",
    "makes",
    "using",
    "used",
    "through",
    "without",
    "within",
    "between",
    "still",
    "never",
    "always",
    "system",
    "feature",
    "the",
    "and",
    "for",
    "are",
    "our",
    "its",
    "not",
    "but",
    "any",
    "can",
    "has",
    "had",
    "was",
    "who",
    "how",
    "all",
];

const GENERIC_ACTION_STEMS: [&str; 38] = [
    "run", "set", "get", "use", "add", "mak", "show", "open", "clos", "start", "stop", "load",
    "play", "turn", "put", "tak", "giv", "mov", "work", "need", "allow", "support", "handl",
    "updat", "chang", "check", "appli", "enabl", "disabl", "creat", "build", "call", "keep",
    "hold", "read", "writ", "send", "receiv",
];

const IRREGULAR_STEMS: [(&str, &str); 34] = [
    ("mice", "mous"),
    ("children", "child"),
    ("feet", "foot"),
    ("teeth", "tooth"),
    ("geese", "goos"),
    ("men", "man"),
    ("women", "woman"),
    ("lives", "lif"),
    ("knives", "knif"),
    ("analysis", "analysis"),
    ("analyses", "analysis"),
    ("axis", "axis"),
    ("axes", "axis"),
    ("crisis", "crisis"),
    ("crises", "crisis"),
    ("thesis", "thesis"),
    ("theses", "thesis"),
    ("hypothesis", "hypothesis"),
    ("hypotheses", "hypothesis"),
    ("diagnosis", "diagnosis"),
    ("diagnoses", "diagnosis"),
    ("parenthesis", "parenthesis"),
    ("parentheses", "parenthesis"),
    ("synopsis", "synopsis"),
    ("synopses", "synopsis"),
    ("matrix", "matrix"),
    ("matrices", "matrix"),
    ("vertex", "vertex"),
    ("vertices", "vertex"),
    ("index", "index"),
    ("indices", "index"),
    ("indexes", "index"),
    ("appendix", "appendix"),
    ("appendices", "appendix"),
];

/// `stemWord` of `campaign/requirement-identity.ts`; `None` where the original's table lookup
/// finds `Object.prototype.constructor`, which its caller's length filter then drops.
fn stem_word(word: &str) -> Option<String> {
    if word == "constructor" {
        return None;
    }
    if let Some((_, stem)) = IRREGULAR_STEMS.iter().find(|(from, _)| *from == word) {
        return Some((*stem).to_owned());
    }
    let strip = |text: &str, suffix: &str| text.strip_suffix(suffix).map(str::to_owned);
    let w = strip(word, "ies").map_or_else(|| word.to_owned(), |stem| stem + "y");
    if let Some(stem) = w.strip_suffix("sses") {
        return Some(format!("{stem}ss"));
    }
    if w.ends_with("ss") {
        return Some(w);
    }
    let mut w = strip(&w, "ing").or_else(|| strip(&w, "ed")).unwrap_or(w);
    let sibilant = ["ches", "shes", "xes", "zes", "ses"]
        .iter()
        .any(|end| w.ends_with(end));
    if sibilant {
        w.pop();
        w.pop();
    } else if w.ends_with("es")
        || w.strip_suffix('s')
            .is_some_and(|stem| !stem.is_empty() && !stem.ends_with('s'))
    {
        w.pop();
    }
    Some(strip(&w, "e").unwrap_or(w))
}

/// `stemsOf` of `campaign/campaign-planner.ts`: the stems of a text's words.
pub fn stems_of(text: &str) -> Vec<String> {
    let split_camel = replace(&CAMEL_RE, &units(text), "$1 $2");
    let lower = sb_js::to_lower_case(&String::from_utf16_lossy(&split_camel));
    split(&NOT_WORD_RE, &units(&lower))
        .iter()
        .filter(|word| word.len() >= 3)
        .filter_map(|word| stem_word(&String::from_utf16_lossy(word)))
        .filter(|stem| sb_js::len16(stem) >= 3)
        .collect()
}

/// `requirementTokens`: the words a requirement is about.
pub fn requirement_tokens(requirement: &str) -> Vec<String> {
    let text = replace(&VERDICT_TAIL_RE, &units(requirement), "");
    let stopped = |w: &str| REQUIREMENT_STOPWORDS.contains(&w);
    let mut tokens: Vec<String> = Vec::new();
    for w in stems_of(&String::from_utf16_lossy(&text)) {
        if !stopped(&w)
            && !stopped(&format!("{w}e"))
            && !stopped(&format!("{w}s"))
            && !GENERIC_ACTION_STEMS.contains(&w.as_str())
            && !tokens.contains(&w)
        {
            tokens.push(w);
        }
    }
    tokens
}

/// `balancedJsonObjects`.
pub fn balanced_json_objects(text: &JsString) -> Vec<JsString> {
    let text = text.units();
    let mut out = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    let mut in_string = false;
    let mut escape = false;
    for (i, &unit) in text.iter().enumerate() {
        if escape {
            escape = false;
            continue;
        }
        match u8::try_from(unit).unwrap_or(0) {
            b'\\' => escape = true,
            b'"' => in_string = !in_string,
            _ if in_string => {}
            b'{' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push(js(text.get(start..=i).unwrap_or_default().to_vec()));
                }
            }
            _ => {}
        }
    }
    out
}

/// `extractJsonObject`: the first object of a reply, its leaked thinking removed.
pub fn extract_json_object(raw: &JsString) -> Option<JsString> {
    first_json_object(&strip_leaked_reasoning(Some(raw)).text)
}

/// The scan of `extractJsonObject`: the first balanced object of a text, taken as it stands.
pub fn first_json_object(text: &JsString) -> Option<JsString> {
    let text = text.units();
    let start = text.iter().position(|&u| u == u16::from(b'{'))?;
    let mut depth = 0_i64;
    let mut in_string = false;
    let mut escape = false;
    for (i, &unit) in text.iter().enumerate().skip(start) {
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
                    return Some(js(text.get(start..=i).unwrap_or_default().to_vec()));
                }
            }
            _ => {}
        }
    }
    None
}

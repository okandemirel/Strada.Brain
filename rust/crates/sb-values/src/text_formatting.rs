//! Text chunking and formatting for the channel formatters (`common/text-formatting.ts`).
//!
//! The two functions that cut text work in UTF-16 units and can cut a surrogate pair, so they
//! take and return [`JsString`]. The others never cut and take `&str`.

use sb_js::{ErrorKind, JsError, JsString, last_index_of_units, len16, trim, trim_units};

/// How [`split_at_boundaries`] chooses where to cut. A ratio is of `max_length`: a boundary is
/// taken only past that point.
#[derive(Clone, Copy, Debug)]
pub struct SplitOptions {
    pub paragraph_ratio: f64,
    pub newline_ratio: f64,
    pub sentence_ratio: f64,
    /// `None`: a space is no boundary.
    pub space_ratio: Option<f64>,
    /// Trim each chunk. What remains is always trimmed.
    pub trim_chunks: bool,
    /// A boundary exactly at the ratio is taken.
    pub inclusive_ratio_gate: bool,
    /// Added to a sentence split point: 1 keeps the "." in the chunk.
    pub sentence_split_offset: f64,
    /// Empty input gives one empty chunk.
    pub keep_empty_input: bool,
}

/// Splits `text` into chunks of at most `max_length` units: at a paragraph, a line, a sentence
/// or a space, else mid-word.
///
/// # Errors
///
/// `RangeError: Invalid array length` where a step takes nothing off the text (`max_length`
/// below 1 or NaN, a ratio that lets position 0 or "not found" through, or a
/// `sentence_split_offset` that is NaN or negative enough to bring a split point below 1). The
/// original adds empty chunks there until its array is full, and throws that.
pub fn split_at_boundaries(
    text: &JsString,
    max_length: f64,
    options: &SplitOptions,
) -> Result<Vec<JsString>, JsError> {
    let mut remaining = text.units();
    if fits(remaining, max_length) {
        if remaining.is_empty() && !options.keep_empty_input {
            return Ok(Vec::new());
        }
        return Ok(vec![text.clone()]);
    }
    let chunk_of = |units: &[u16]| JsString::from_units(units.to_vec());
    let mut chunks = Vec::new();
    while !remaining.is_empty() {
        if fits(remaining, max_length) {
            chunks.push(chunk_of(remaining));
            break;
        }
        // `substring`: NaN and negative numbers are 0, a fraction is dropped.
        let at = (find_split_point(remaining, max_length, options) as usize).min(remaining.len());
        let (chunk, rest) = remaining.split_at(at);
        let rest = trim_units(rest);
        // The split point depends on the remainder alone: unchanged once is unchanged for ever.
        if rest.len() == remaining.len() {
            return Err(JsError {
                kind: ErrorKind::RangeError,
                message: "Invalid array length".to_owned(),
            });
        }
        chunks.push(chunk_of(if options.trim_chunks {
            trim_units(chunk)
        } else {
            chunk
        }));
        remaining = rest;
    }
    Ok(chunks)
}

fn find_split_point(remaining: &[u16], max_length: f64, options: &SplitOptions) -> f64 {
    // "Not found" is -1 and goes through the gate like any position: a gate below -1 takes it.
    let find = |boundary: &str| {
        last_index_of(remaining, boundary, max_length).map_or(-1.0, |at| at as f64)
    };
    let accepts = |position: f64, ratio: f64| {
        let gate = max_length * ratio;
        if options.inclusive_ratio_gate {
            position >= gate
        } else {
            position > gate
        }
    };

    let paragraph = find("\n\n");
    if accepts(paragraph, options.paragraph_ratio) {
        return paragraph;
    }
    let line = find("\n");
    if accepts(line, options.newline_ratio) {
        return line;
    }
    let sentence = find(". ");
    if accepts(sentence, options.sentence_ratio) {
        let end = sentence + options.sentence_split_offset;
        // `Math.min`, which keeps a NaN.
        return if end.is_nan() || end < max_length {
            end
        } else {
            max_length
        };
    }
    if let Some(ratio) = options.space_ratio {
        let space = find(" ");
        if accepts(space, ratio) {
            return space;
        }
    }
    max_length
}

/// `text.length <= max_length`.
fn fits(units: &[u16], max_length: f64) -> bool {
    units.len() as f64 <= max_length
}

/// `text.lastIndexOf(needle, position)`: a NaN position searches the whole text, a negative one
/// only its start.
fn last_index_of(units: &[u16], needle: &str, position: f64) -> Option<usize> {
    let from = (!position.is_nan()).then_some(position as usize);
    let needle: Vec<u16> = needle.encode_utf16().collect();
    last_index_of_units(units, &needle, from)
}

/// A boundary [`truncate_text`] prefers to a mid-word cut.
#[derive(Clone, Copy, Debug)]
pub struct TruncateBoundary<'a> {
    pub marker: &'a str,
    /// Taken only at or after this part of the budget; `None`: wherever it is.
    pub min_ratio: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct TruncateOptions<'a> {
    /// Appended to a cut text.
    pub marker: &'a str,
    /// In order of preference.
    pub boundaries: &'a [TruncateBoundary<'a>],
    /// The marker counts against `max_length`.
    pub reserve_marker_space: bool,
}

/// Cuts `text` to `max_length` units and appends the marker.
pub fn truncate_text(text: &JsString, max_length: f64, options: &TruncateOptions<'_>) -> JsString {
    if fits(text.units(), max_length) {
        return text.clone();
    }
    let budget = if options.reserve_marker_space {
        max_length - len16(options.marker) as f64
    } else {
        max_length
    };
    let cut = options
        .boundaries
        .iter()
        .find_map(|boundary| {
            let at = last_index_of(text.units(), boundary.marker, budget)? as f64;
            boundary
                .min_ratio
                .is_none_or(|ratio| at >= budget * ratio)
                .then_some(at)
        })
        .unwrap_or(budget);
    // As `substring`: NaN and negative numbers are 0.
    let mut out = text.substring(0, Some(cut as i64));
    out.push_str(options.marker);
    out
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FenceOptions {
    /// A line break before and after the block.
    pub surrounding_newlines: bool,
    pub trim_code: bool,
}

/// A triple-backtick block. Fences inside `code` stay as they are.
pub fn fence_code_block(code: &str, language: Option<&str>, options: FenceOptions) -> String {
    let language = language.unwrap_or_default();
    let body = if options.trim_code { trim(code) } else { code };
    let edge = if options.surrounding_newlines {
        "\n"
    } else {
        ""
    };
    format!("{edge}```{language}\n{body}\n```{edge}")
}

/// Puts `prefix` before every line, after `transform` where one is given.
pub fn prefix_lines(
    text: &str,
    prefix: &str,
    transform: Option<&dyn Fn(&str) -> String>,
) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| match transform {
            Some(transform) => format!("{prefix}{}", transform(line)),
            None => format!("{prefix}{line}"),
        })
        .collect();
    lines.join("\n")
}

pub fn format_user_mention(user_id: &str) -> String {
    format!("<@{user_id}>")
}

pub fn format_channel_mention(channel_id: &str) -> String {
    format!("<#{channel_id}>")
}

/// The report's `clip(text, max)` (`campaign/scope-report.ts`,
/// `supervisor/stopped-plan-summary.ts`): one line, trimmed, cut with an ellipsis.
pub fn clip_flat(value: &JsString, max: usize) -> JsString {
    let mut flat = Vec::with_capacity(value.len());
    let mut in_space = false;
    for &unit in trim_units(value.units()) {
        let space = char::from_u32(u32::from(unit)).is_some_and(sb_js::is_js_space);
        if !space {
            flat.push(unit);
        } else if !in_space {
            flat.push(u16::from(b' '));
        }
        in_space = space;
    }
    if flat.len() > max {
        flat.truncate(max.saturating_sub(1));
        flat.push(0x2026);
    }
    JsString::from_units(flat)
}

//! Cases recorded from `src/common/text-formatting.ts`
//! (`rust/fixtures/sb-values/record-text-formatting.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay, to_number};
use sb_values::text_formatting::{
    FenceOptions, SplitOptions, TruncateBoundary, TruncateOptions, fence_code_block,
    format_channel_mention, format_user_mention, prefix_lines, split_at_boundaries, truncate_text,
};

fn argument(value: &Value, i: usize) -> Value {
    value
        .as_array()
        .and_then(|args| args.get(i))
        .cloned()
        .unwrap_or_default()
}

fn js(value: &Value) -> JsString {
    value.as_str().cloned().unwrap()
}

fn utf8(value: &Value) -> String {
    js(value).to_utf8().unwrap()
}

/// A property that may be absent: `None` for `undefined`.
fn number(object: &Value, key: &str) -> Option<f64> {
    let value = object.get(key)?;
    let undefined = value
        .get("$js")
        .and_then(Value::as_str)
        .is_some_and(|s| *s == "undefined");
    (!undefined).then(|| to_number(value))
}

fn flag(object: &Value, key: &str) -> bool {
    object.get(key).and_then(Value::as_bool) == Some(true)
}

fn split(args: &Value) -> Outcome {
    let o = argument(args, 2);
    let options = SplitOptions {
        paragraph_ratio: number(&o, "paragraphRatio").unwrap(),
        newline_ratio: number(&o, "newlineRatio").unwrap(),
        sentence_ratio: number(&o, "sentenceRatio").unwrap(),
        space_ratio: number(&o, "spaceRatio"),
        trim_chunks: flag(&o, "trimChunks"),
        inclusive_ratio_gate: flag(&o, "inclusiveRatioGate"),
        sentence_split_offset: number(&o, "sentenceSplitOffset").unwrap_or(0.0),
        keep_empty_input: flag(&o, "keepEmptyInput"),
    };
    let chunks = split_at_boundaries(
        &js(&argument(args, 0)),
        to_number(&argument(args, 1)),
        &options,
    );
    match chunks {
        Ok(chunks) => Outcome::ok(chunks.into_iter().map(Value::from).collect::<Vec<_>>()),
        Err(error) => error.into(),
    }
}

fn truncate(args: &Value) -> Outcome {
    let o = argument(args, 2);
    let listed = o
        .get("boundaries")
        .and_then(Value::as_array)
        .unwrap_or_default();
    let markers: Vec<String> = listed
        .iter()
        .map(|b| utf8(b.get("marker").unwrap()))
        .collect();
    let boundaries: Vec<TruncateBoundary<'_>> = listed
        .iter()
        .zip(&markers)
        .map(|(b, marker)| TruncateBoundary {
            marker,
            min_ratio: number(b, "minRatio"),
        })
        .collect();
    let marker = utf8(o.get("marker").unwrap());
    let options = TruncateOptions {
        marker: &marker,
        boundaries: &boundaries,
        reserve_marker_space: flag(&o, "reserveMarkerSpace"),
    };
    Outcome::ok(truncate_text(
        &js(&argument(args, 0)),
        to_number(&argument(args, 1)),
        &options,
    ))
}

fn run(case: &Case) -> Outcome {
    let args = &case.input;
    match case.op.as_str() {
        "split" => split(args),
        "truncate" => truncate(args),
        "fence" => {
            let language = argument(args, 1).as_str().map(|s| s.to_utf8().unwrap());
            let o = argument(args, 2);
            let options = FenceOptions {
                surrounding_newlines: flag(&o, "surroundingNewlines"),
                trim_code: flag(&o, "trimCode"),
            };
            Outcome::ok(fence_code_block(
                &utf8(&argument(args, 0)),
                language.as_deref(),
                options,
            ))
        }
        "prefix" => {
            // The line transform the recorder passed.
            let escape = |line: &str| {
                line.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            };
            let transform: Option<&dyn Fn(&str) -> String> =
                (argument(args, 2).as_bool() == Some(true)).then_some(&escape);
            Outcome::ok(prefix_lines(
                &utf8(&argument(args, 0)),
                &utf8(&argument(args, 1)),
                transform,
            ))
        }
        "userMention" => Outcome::ok(format_user_mention(&utf8(args))),
        "channelMention" => Outcome::ok(format_channel_mention(&utf8(args))),
        other => Outcome::error("unknown op", other),
    }
}

#[test]
fn replays_cases_recorded_from_the_typescript() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-values/text-formatting.json");
    assert_replay(&fixture, run);
}

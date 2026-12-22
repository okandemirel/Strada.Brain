//! The tests of `src/common/text-formatting.test.ts`, one function a title, and the inputs on
//! which the split never ends.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_js::{ErrorKind, JsString};
use sb_values::text_formatting::{
    FenceOptions, SplitOptions, TruncateBoundary, TruncateOptions, fence_code_block,
    format_channel_mention, format_user_mention, prefix_lines, split_at_boundaries, truncate_text,
};

/// Discord `splitMessage` option values (`src/channels/discord/formatters.ts`).
const DISCORD_SPLIT: SplitOptions = SplitOptions {
    paragraph_ratio: 0.5,
    newline_ratio: 0.7,
    sentence_ratio: 0.8,
    space_ratio: Some(0.8),
    trim_chunks: true,
    inclusive_ratio_gate: false,
    sentence_split_offset: 1.0,
    keep_empty_input: true,
};

/// Slack `chunkText` option values (`src/channels/slack/formatters.ts`).
const SLACK_SPLIT: SplitOptions = SplitOptions {
    paragraph_ratio: 0.5,
    newline_ratio: 0.5,
    sentence_ratio: 0.5,
    space_ratio: None,
    trim_chunks: false,
    inclusive_ratio_gate: true,
    sentence_split_offset: 0.0,
    keep_empty_input: false,
};

fn a(n: usize) -> String {
    "a".repeat(n)
}

fn split(text: &str, max: f64, options: &SplitOptions) -> Vec<String> {
    split_at_boundaries(&text.into(), max, options)
        .unwrap()
        .iter()
        .map(|chunk| chunk.to_utf8().unwrap())
        .collect()
}

fn truncate(text: &str, max: f64, options: &TruncateOptions<'_>) -> String {
    truncate_text(&text.into(), max, options).to_utf8().unwrap()
}

fn marker_only(marker: &str) -> TruncateOptions<'_> {
    TruncateOptions {
        marker,
        boundaries: &[],
        reserve_marker_space: false,
    }
}

#[test]
fn passes_through_text_under_the_limit_unchanged() {
    assert_eq!(split("short", 100.0, &DISCORD_SPLIT), ["short"]);
    assert_eq!(split("  short  ", 100.0, &SLACK_SPLIT), ["  short  "]);
}

#[test]
fn returns_one_empty_chunk_for_empty_input_when_keep_empty_input_is_set_discord() {
    assert_eq!(split("", 100.0, &DISCORD_SPLIT), [""]);
}

#[test]
fn returns_no_chunk_for_empty_input_without_keep_empty_input_slack() {
    assert!(split("", 100.0, &SLACK_SPLIT).is_empty());
}

#[test]
fn prefers_a_paragraph_break_past_the_gate() {
    let input = a(60) + "\n\n" + &"b".repeat(80);
    assert_eq!(
        split(&input, 100.0, &DISCORD_SPLIT),
        [a(60), "b".repeat(80)]
    );
}

#[test]
fn falls_back_to_a_newline_when_the_paragraph_break_is_before_the_gate() {
    let input = a(10) + "\n\n" + &"c".repeat(67) + "\n" + &"b".repeat(80);
    assert_eq!(
        split(&input, 100.0, &DISCORD_SPLIT),
        [a(10) + "\n\n" + &"c".repeat(67), "b".repeat(80)]
    );
}

#[test]
fn falls_back_to_a_sentence_end_honoring_sentence_split_offset() {
    let input = "x".repeat(89) + ". " + &"y".repeat(60);
    assert_eq!(
        split(&input, 100.0, &DISCORD_SPLIT),
        ["x".repeat(89) + ".", "y".repeat(60)]
    );
    assert_eq!(
        split(&input, 100.0, &SLACK_SPLIT),
        ["x".repeat(89), ". ".to_owned() + &"y".repeat(60)]
    );
}

#[test]
fn hard_cuts_at_max_length_when_no_boundary_qualifies() {
    assert_eq!(
        split(&"z".repeat(250), 100.0, &DISCORD_SPLIT),
        ["z".repeat(100), "z".repeat(100), "z".repeat(50)]
    );
}

#[test]
fn trims_chunks_only_when_trim_chunks_is_set_remainder_always_trimmed() {
    let input = a(59) + " " + "\n\n" + &"b".repeat(80);
    assert_eq!(
        split(&input, 100.0, &DISCORD_SPLIT),
        [a(59), "b".repeat(80)]
    );
    let untrimmed = SplitOptions {
        trim_chunks: false,
        ..DISCORD_SPLIT
    };
    assert_eq!(
        split(&input, 100.0, &untrimmed),
        [a(59) + " ", "b".repeat(80)]
    );
}

#[test]
fn applies_a_strict_gate_by_default_and_an_inclusive_gate_when_configured() {
    let input = a(50) + "\n\n" + &"b".repeat(40) + " " + &"c".repeat(40);
    assert_eq!(
        split(&input, 100.0, &DISCORD_SPLIT),
        [a(50) + "\n\n" + &"b".repeat(40), "c".repeat(40)]
    );
    assert_eq!(
        split(&input, 100.0, &SLACK_SPLIT),
        [a(50), "b".repeat(40) + " " + &"c".repeat(40)]
    );
}

#[test]
fn never_emits_a_chunk_over_max_length_when_a_sentence_end_sits_at_max_length() {
    let input = "x".repeat(2000) + ". " + &"y".repeat(500);
    let chunks = split_at_boundaries(&input.as_str().into(), 2000.0, &DISCORD_SPLIT).unwrap();
    assert!(chunks.len() > 1);
    for chunk in chunks {
        assert!(chunk.len() <= 2000);
    }
}

#[test]
fn skips_the_space_boundary_entirely_when_space_ratio_is_omitted() {
    let input = "w".repeat(85) + " " + &"v".repeat(60);
    assert_eq!(
        split(&input, 100.0, &SLACK_SPLIT),
        ["w".repeat(85) + " " + &"v".repeat(14), "v".repeat(46)]
    );
    assert_eq!(
        split(&input, 100.0, &DISCORD_SPLIT),
        ["w".repeat(85), "v".repeat(60)]
    );
}

#[test]
fn returns_text_under_the_limit_unchanged() {
    assert_eq!(truncate("short", 100.0, &marker_only("...")), "short");
}

#[test]
fn hard_cuts_and_appends_the_marker_in_plain_mode() {
    assert_eq!(
        truncate(&a(150), 100.0, &marker_only("...")),
        a(100) + "..."
    );
}

#[test]
fn keeps_result_within_max_length_when_reserve_marker_space_is_set_discord() {
    let options = TruncateOptions {
        reserve_marker_space: true,
        ..marker_only("...")
    };
    let result = truncate_text(&a(150).as_str().into(), 100.0, &options);
    assert_eq!(result.to_utf8().unwrap(), a(97) + "...");
    assert!(result.len() <= 100);
}

#[test]
fn prefers_boundaries_in_order_honoring_per_boundary_min_ratio_slack() {
    let boundary = |marker, min_ratio| TruncateBoundary { marker, min_ratio };
    let boundaries = [
        boundary("\n\n", Some(0.8)),
        boundary("\n", Some(0.8)),
        boundary(" ", None),
    ];
    let options = TruncateOptions {
        boundaries: &boundaries,
        ..marker_only("\n\n...(truncated)")
    };
    let cut = |kept: String| kept + "\n\n...(truncated)";
    let paragraph = a(90) + "\n\n" + &"b".repeat(50);
    assert_eq!(truncate(&paragraph, 100.0, &options), cut(a(90)));
    let newline = a(10) + "\n\n" + &"c".repeat(73) + "\n" + &"b".repeat(50);
    assert_eq!(
        truncate(&newline, 100.0, &options),
        cut(a(10) + "\n\n" + &"c".repeat(73))
    );
    let space = a(5) + " " + &"b".repeat(150);
    assert_eq!(truncate(&space, 100.0, &options), cut(a(5)));
    assert_eq!(
        truncate(&"b".repeat(150), 100.0, &options),
        cut("b".repeat(100))
    );
}

#[test]
fn supports_an_empty_marker_discord_add_ellipsis_false() {
    let options = TruncateOptions {
        reserve_marker_space: true,
        ..marker_only("")
    };
    assert_eq!(truncate(&a(150), 100.0, &options), a(100));
}

const NESTED: &str = "console.log(\"hi\");\n```\nnested fence\n```";
const TRIMMED: FenceOptions = FenceOptions {
    surrounding_newlines: false,
    trim_code: true,
};
const SURROUNDED: FenceOptions = FenceOptions {
    surrounding_newlines: true,
    trim_code: false,
};

#[test]
fn fences_with_trimmed_code_and_no_surrounding_newlines_discord() {
    assert_eq!(
        fence_code_block("  padded  ", Some("ts"), TRIMMED),
        "```ts\npadded\n```"
    );
    assert_eq!(
        fence_code_block(NESTED, Some("js"), TRIMMED),
        "```js\nconsole.log(\"hi\");\n```\nnested fence\n```\n```"
    );
}

#[test]
fn fences_untrimmed_code_with_surrounding_newlines_slack() {
    assert_eq!(
        fence_code_block("  padded  ", None, SURROUNDED),
        "\n```\n  padded  \n```\n"
    );
    assert_eq!(
        fence_code_block(NESTED, Some("js"), SURROUNDED),
        "\n```js\nconsole.log(\"hi\");\n```\nnested fence\n```\n```\n"
    );
}

#[test]
fn defaults_to_no_language_tag_no_trim_no_surrounding_newlines() {
    assert_eq!(
        fence_code_block(" x ", None, FenceOptions::default()),
        "```\n x \n```"
    );
}

#[test]
fn prefixes_every_line_without_a_transform() {
    assert_eq!(
        prefix_lines("Line 1\nLine 2", "> ", None),
        "> Line 1\n> Line 2"
    );
}

#[test]
fn applies_the_transform_to_each_line_before_prefixing() {
    let escape = |line: &str| {
        line.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    assert_eq!(
        prefix_lines("a < b\nc & d", ">", Some(&escape)),
        ">a &lt; b\n>c &amp; d"
    );
}

#[test]
fn preserves_trailing_empty_lines_exactly_like_the_originals() {
    assert_eq!(prefix_lines("a\n", "> ", None), "> a\n> ");
}

#[test]
fn formats_user_mentions() {
    assert_eq!(format_user_mention("U123"), "<@U123>");
}

#[test]
fn formats_channel_mentions() {
    assert_eq!(format_channel_mention("C9"), "<#C9>");
}

// No counterpart in the original.
#[test]
fn a_split_that_takes_nothing_off_throws_as_the_original_does() {
    let zero_ratios = SplitOptions {
        sentence_ratio: 0.0,
        ..SLACK_SPLIT
    };
    let backwards = SplitOptions {
        sentence_split_offset: -9.0,
        ..DISCORD_SPLIT
    };
    let no_offset = SplitOptions {
        sentence_split_offset: f64::NAN,
        ..DISCORD_SPLIT
    };
    let inputs: [(&str, f64, &SplitOptions); 8] = [
        ("ab", 0.0, &DISCORD_SPLIT),
        ("ab", 0.5, &DISCORD_SPLIT),
        ("ab", -5.0, &DISCORD_SPLIT),
        ("ab", f64::NAN, &DISCORD_SPLIT),
        ("ab", f64::NEG_INFINITY, &SLACK_SPLIT),
        // ". " is at 0, and an inclusive gate of 0 takes it.
        (". abcdef", 3.0, &zero_ratios),
        ("abcdefg. hi", 8.0, &backwards),
        ("abcdefg. hi", 8.0, &no_offset),
    ];
    for (text, max, options) in inputs {
        let error = split_at_boundaries(&text.into(), max, options).unwrap_err();
        assert_eq!(
            (error.kind, error.message.as_str()),
            (ErrorKind::RangeError, "Invalid array length"),
            "{text:?} at {max}"
        );
    }
}

// No counterpart in the original.
#[test]
fn a_cut_inside_a_pair_keeps_both_halves() {
    let chunks = split_at_boundaries(&"ab😀cd".into(), 3.0, &SLACK_SPLIT).unwrap();
    let units: Vec<&[u16]> = chunks.iter().map(JsString::units).collect();
    assert_eq!(units, [&[0x61, 0x62, 0xD83D][..], &[0xDE00, 0x63, 0x64]]);
    let cut = truncate_text(&"ab😀cd".into(), 3.0, &marker_only("."));
    assert_eq!(cut.units(), [0x61, 0x62, 0xD83D, 0x2E]);
}

// No counterpart in the original.
#[test]
fn a_boundary_ratio_is_of_the_reserved_budget() {
    let boundaries = [TruncateBoundary {
        marker: " ",
        min_ratio: Some(0.8),
    }];
    let options = TruncateOptions {
        boundaries: &boundaries,
        reserve_marker_space: true,
        ..marker_only("...")
    };
    // The budget is 7: the space at 6 passes 0.8 of it, and would not pass 0.8 of the limit.
    assert_eq!(truncate("aaaaaa bbbbbbbbbb", 10.0, &options), "aaaaaa...");
}

// No counterpart in the original.
#[test]
fn a_split_at_zero_goes_on_while_the_trim_shortens_the_text() {
    let any_paragraph = SplitOptions {
        paragraph_ratio: 0.0,
        ..SLACK_SPLIT
    };
    assert_eq!(
        split("\n\nabcdefgh", 5.0, &any_paragraph),
        ["", "abcde", "fgh"]
    );
}

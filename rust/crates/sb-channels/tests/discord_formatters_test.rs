//! `channels/discord/formatters.test.ts`, the cases of what is ported.

use sb_channels::channels::discord::formatters::{
    format_to_discord_markdown, truncate_for_discord,
};
use sb_js::JsString;

fn markdown(text: &str) -> String {
    format_to_discord_markdown(&text.into()).to_string_lossy()
}

fn cut(text: &str, max: f64, ellipsis: bool) -> JsString {
    truncate_for_discord(&text.into(), max, ellipsis)
}

#[test]
fn should_convert_headers_to_bold() {
    let result = markdown("# Header 1\n## Header 2\n### Header 3");
    for header in ["**Header 1**", "**Header 2**", "**Header 3**"] {
        assert!(result.contains(header), "{result}");
    }
}

#[test]
fn should_preserve_code_blocks() {
    let result = markdown("```typescript\nconst x = 1;\n```");
    assert!(result.contains("```typescript"));
    assert!(result.contains("const x = 1;"));
    assert!(result.contains("```"));
}

#[test]
fn should_convert_spoilers() {
    let result = markdown("<!-- spoiler -->hidden content<!-- /spoiler -->");
    assert_eq!(result, "||hidden content||");
}

#[test]
fn should_clean_up_excessive_newlines() {
    assert!(!markdown("Line 1\n\n\n\nLine 2").contains("\n\n\n"));
}

#[test]
fn should_not_truncate_short_messages() {
    assert_eq!(
        cut("Short message", 2000.0, true).to_string_lossy(),
        "Short message"
    );
}

#[test]
fn should_truncate_long_messages() {
    let result = cut(&"a".repeat(2500), 2000.0, true).to_string_lossy();
    assert!(sb_js::len16(&result) <= 2000);
    assert!(result.ends_with("..."));
}

#[test]
fn should_not_add_ellipsis_when_disabled() {
    let result = cut(&"a".repeat(2500), 2000.0, false).to_string_lossy();
    assert!(!result.ends_with("..."));
}

#[test]
fn never_exceeds_max_length_even_when_max_length_is_smaller_than_the_ellipsis() {
    assert!(cut("abcdef", 2.0, true).len() <= 2);
    assert_eq!(cut("abcdef", 2.0, true).to_string_lossy(), "ab");
    assert_eq!(cut("abcdef", 0.0, true).to_string_lossy(), "");
    assert_eq!(cut("abcdef", 1.0, true).to_string_lossy(), "a");
}

/// The text of the original's characterization.
fn oversized() -> String {
    let sentence = "The quick brown fox jumps over the lazy dog. ";
    let paragraph = sentence.repeat(10);
    [sb_js::trim(&paragraph); 11].join("\n\n")
}

#[test]
fn truncate_for_discord_cuts_mid_word_with_plain_substring_and_ellipsis() {
    assert_eq!(
        cut(&oversized(), 100.0, true).to_string_lossy(),
        "The quick brown fox jumps over the lazy dog. The quick brown fox jumps over the lazy dog. The qui..."
    );
}

#[test]
fn truncates_multi_byte_text_by_utf16_length() {
    let text = "ğüşİö🦉".repeat(43);
    let mut want: Vec<u16> = "ğüşİö🦉".repeat(13).encode_utf16().collect();
    want.extend("ğüşİö".encode_utf16());
    want.push(0xd83e);
    want.extend("...".encode_utf16());
    assert_eq!(cut(&text, 100.0, true), JsString::from_units(want));
}

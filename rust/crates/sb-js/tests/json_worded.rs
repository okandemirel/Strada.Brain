//! `parse_js_worded`: the message of `JSON.parse` as a JavaScript string.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::{parse, parse_js_worded};

fn refused(units: &[u16]) -> Vec<u16> {
    parse_js_worded(&JsString::from_units(units.to_vec()))
        .unwrap_err()
        .units()
        .to_vec()
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn keeps_a_lone_surrogate_that_the_message_quotes() {
    // Node: `Unexpected token '\ud800', "\ud800" is not valid JSON`, the surrogate itself.
    let mut expected = units("Unexpected token '");
    expected.push(0xD800);
    expected.extend(units("', \""));
    expected.push(0xD800);
    expected.extend(units("\" is not valid JSON"));
    assert_eq!(refused(&[0xD800]), expected);
}

#[test]
fn words_every_other_refusal_as_parse_does() {
    for text in ["{broken", "", "[1,]", "\"open", "nul", "{\"a\":1} x"] {
        let shown = parse(text).unwrap_err().to_string();
        let message = shown.strip_prefix("SyntaxError: ").unwrap();
        assert_eq!(refused(&units(text)), units(message), "{text}");
    }
}

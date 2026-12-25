//! `util.inspect` of strings, against what Node 26 gives.

use sb_js::{JsString, inspect_js, inspect_str};

#[test]
fn writes_a_lone_surrogate_as_its_escape() {
    let units = |text: &str, unit: u16, rest: &str| {
        let mut all: Vec<u16> = text.encode_utf16().collect();
        all.push(unit);
        all.extend(rest.encode_utf16());
        JsString::from_units(all)
    };
    assert_eq!(inspect_js(&units("a", 0xD800, "\0")), r"'a\ud800\x00'");
    assert_eq!(
        inspect_js(&units("it's", 0xDFFF, "😀")),
        "\"it's\\udfff😀\""
    );
    let long = "x".repeat(80);
    assert_eq!(
        inspect_js(&units(&format!("{long}\n"), 0xDC00, "")),
        format!("'{long}\\n' +\n  '\\udc00'")
    );
    assert_eq!(inspect_str("\u{1}ü"), r"'\x01ü'");
}

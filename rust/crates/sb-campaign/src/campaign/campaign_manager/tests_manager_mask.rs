//! Times as offsets from the start of a scenario, and clock faces left out.

use sb_js::json::Value;

use crate::re::{Rx, js_regex};

/// Times as offsets from the start, and what only a clock face shows left out.
pub(super) fn masked(value: &Value, base: f64, root: &str) -> Value {
    let near = |n: f64| (n - base).abs() < 1e10;
    match value {
        Value::Number(n) if near(*n) => {
            format!("@{}", sb_js::number::number_to_string(n - base)).into()
        }
        Value::String(s) => mask_text(&s.to_string_lossy().replace(root, "<root>"), base).into(),
        Value::Array(all) => Value::Array(all.iter().map(|v| masked(v, base, root)).collect()),
        Value::Object(all) => Value::Object(
            all.iter()
                .map(|(k, v)| {
                    let key = k.to_string_lossy();
                    let v = if key == "documentSha256" {
                        "<sha>".into()
                    } else {
                        masked(v, base, root)
                    };
                    (key, v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

js_regex!(CLOCK, r"\d{1,2}:\d{2}:\d{2}(\s?[AP]M)?", "g");
js_regex!(ISO, r"\d{4}-\d\d-\d\dT[\d:.]+Z", "g");
js_regex!(DELIVERY, r"(:delivery:\d+:)[0-9a-f]{64}", "g");
js_regex!(DAY, r", \d{4}-\d\d-\d\d\)", "g");

fn mask_text(text: &str, base: f64) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let units = DELIVERY.sub(&units, "$1<sha>").unwrap();
    let units = CLOCK.sub(&units, "<clock>").unwrap();
    let units = ISO.sub(&units, "<iso>").unwrap();
    let out = String::from_utf16_lossy(&DAY.sub(&units, ", <day>)").unwrap());
    // Thirteen-digit times near the start.
    let chars: Vec<char> = out.chars().collect();
    let mut result = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let mut j = i;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            let digits: String = chars[i..j].iter().collect();
            match digits.parse::<f64>() {
                Ok(n) if sb_js::len16(&digits) == 13 && (n - base).abs() < 1e10 => {
                    result.push_str(&format!("@{}", sb_js::number::number_to_string(n - base)));
                }
                _ => result.push_str(&digits),
            }
            i = j;
        } else {
            result.push(chars[i]);
            i += 1;
        }
    }
    result
}

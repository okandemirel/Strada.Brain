//! `Math.max`, `Math.min`, string building and `Boolean()` as Node 26 answers them.

use sb_js::json::{Object, Value, truthy};
use sb_js::number::{js_max, js_min};
use sb_js::{JsString, js_concat, js_join};

/// The sign of a zero counts, and a NaN is a NaN.
fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

#[test]
fn a_nan_wins_and_zero_is_above_minus_zero() {
    const NAN: f64 = f64::NAN;
    // a, b, Math.max(a, b), Math.min(a, b)
    for (a, b, max, min) in [
        (1.0, 2.0, 2.0, 1.0),
        (2.0, -1.0, 2.0, -1.0),
        (0.0, -0.0, 0.0, -0.0),
        (-0.0, 0.0, 0.0, -0.0),
        (-0.0, -0.0, -0.0, -0.0),
        (0.0, 0.0, 0.0, 0.0),
        (NAN, 1.0, NAN, NAN),
        (1.0, NAN, NAN, NAN),
        (NAN, f64::INFINITY, NAN, NAN),
        (f64::NEG_INFINITY, 3.0, 3.0, f64::NEG_INFINITY),
        (3.0, f64::INFINITY, f64::INFINITY, 3.0),
    ] {
        assert!(same(js_max(a, b), max), "max({a}, {b})");
        assert!(same(js_min(a, b), min), "min({a}, {b})");
    }
}

/// A lone surrogate stays, and two halves that meet are one character.
#[test]
fn joined_text_keeps_its_units() {
    let high = JsString::from_units(vec![0xd83d]);
    let low = JsString::from_units(vec![0xde00]);
    assert_eq!(js_concat(&[&high, &low]), "\u{1f600}");
    assert_eq!(js_concat(&[]), "");
    let parts = [high.clone(), JsString::new(), low.clone()];
    let mut want = high.units().to_vec();
    want.extend(", , ".encode_utf16());
    want.extend_from_slice(low.units());
    assert_eq!(js_join(&parts, ", ").units(), want);
    assert_eq!(js_join(&parts[..1], ", "), high);
    assert_eq!(js_join(&[], ", "), "");
}

#[test]
fn what_boolean_makes_of_a_value() {
    for (value, want) in [
        (Value::Undefined, false),
        (Value::Null, false),
        (Value::Bool(false), false),
        (Value::Bool(true), true),
        (Value::Number(0.0), false),
        (Value::Number(-0.0), false),
        (Value::Number(f64::NAN), false),
        (Value::Number(-1.0), true),
        (Value::from(""), false),
        (Value::from("0"), true),
        (Value::Array(Vec::new()), true),
        (Value::Object(Object::new()), true),
    ] {
        assert_eq!(truthy(&value), want, "{value:?}");
    }
}

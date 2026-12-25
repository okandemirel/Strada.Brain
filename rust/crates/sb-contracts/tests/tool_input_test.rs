//! `src/agents/tools/tool-input.test.ts`.

use sb_contracts::agents::tools::tool_input::integer_arg;
use sb_js::json::{Object, Value};

fn one(name: &str, value: Value) -> Object {
    [(name, value)].into_iter().collect()
}

#[test]
fn accepts_integers_and_digit_strings_and_leaves_an_absent_value_to_the_default() {
    assert_eq!(
        integer_arg(&one("n", Value::Number(5.0)), "n"),
        Ok(Some(5.0))
    );
    assert_eq!(
        integer_arg(&one("n", Value::String(" 20 ".into())), "n"),
        Ok(Some(20.0))
    );
    assert_eq!(
        integer_arg(&one("n", Value::Number(-3.0)), "n"),
        Ok(Some(-3.0))
    );
    assert_eq!(integer_arg(&Object::new(), "n"), Ok(None));
    assert_eq!(integer_arg(&one("n", Value::Null), "n"), Ok(None));
}

#[test]
fn refuses_what_would_have_become_nan_or_a_fraction_by_name() {
    let text = |s: &str| Value::String(s.into());
    for bad in [
        text("abc"),
        text(""),
        text("1e3"),
        Value::Number(2.5),
        Value::Number(f64::NAN),
        Value::Bool(true),
        Value::Array(vec![Value::Number(3.0)]),
        Value::Object(Object::new()),
    ] {
        let result = integer_arg(&one("count", bad.clone()), "count");
        assert!(
            result.is_err_and(|e| e.contains("'count' must be an integer")),
            "{bad:?}"
        );
    }
}

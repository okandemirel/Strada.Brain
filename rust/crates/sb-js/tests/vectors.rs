//! sb-js against vectors recorded from Node (`fixtures/sb-js/record.ts`).

use std::path::Path;

use sb_js::date;
use sb_js::json::{self, Object, Value};
use sb_js::{DepthGuard, JsString, Regex, number};
use sb_replay::{Case, Outcome, assert_replay, to_number};

fn arg(case: &Case, i: usize) -> &Value {
    case.input
        .as_array()
        .and_then(|a| a.get(i))
        .unwrap_or_else(|| panic!("{}: no argument {i}", case.name))
}

fn js(value: &Value) -> JsString {
    value
        .as_str()
        .cloned()
        .unwrap_or_else(|| panic!("not a string: {value:?}"))
}

fn text(value: &Value) -> String {
    js(value)
        .to_utf8()
        .unwrap_or_else(|| panic!("a lone surrogate: {value:?}"))
}

fn int(value: &Value) -> i64 {
    to_number(value) as i64
}

/// `null` for an absent argument.
fn optional(value: &Value) -> Option<i64> {
    (*value != Value::Null).then(|| int(value))
}

fn position(found: Option<usize>) -> Outcome {
    Outcome::ok(found.map_or(-1.0, |i| i as f64))
}

fn num(n: f64) -> Outcome {
    Outcome::Ok(sb_replay::number(n))
}

fn numbers(list: impl IntoIterator<Item = f64>) -> Outcome {
    Outcome::Ok(Value::Array(
        list.into_iter().map(sb_replay::number).collect(),
    ))
}

/// The value the recording script built: `$obj` keeps the order the keys were added in.
fn built(spec: &Value) -> Value {
    match spec {
        Value::Array(items) => Value::Array(items.iter().map(built).collect()),
        Value::Object(o) => match (o.get("$obj"), o.get("$js")) {
            (Some(entries), _) => {
                let mut object = Object::new();
                for entry in entries.as_array().unwrap_or_default() {
                    let pair = entry.as_array().unwrap_or_default();
                    let [key, value] = pair else {
                        panic!("not an entry: {entry:?}")
                    };
                    object.insert(js(key), built(value));
                }
                Value::Object(object)
            }
            (None, Some(special)) if js(special) == "undefined" => Value::Undefined,
            _ => Value::Number(to_number(spec)),
        },
        other => other.clone(),
    }
}

fn sort_ids(how: &str, items: &[Value]) -> Outcome {
    let compare = |a: f64, b: f64| match how {
        "difference" => a - b,
        "never zero" => {
            if a > b {
                1.0
            } else {
                -1.0
            }
        }
        "only greater" => f64::from(a > b),
        "nan" => {
            if a % 5.0 == 0.0 || b % 5.0 == 0.0 {
                f64::NAN
            } else {
                a - b
            }
        }
        _ => (a * 7.0 + b * 13.0) % 3.0 - 1.0,
    };
    let mut pairs: Vec<(f64, usize)> = items.iter().map(to_number).zip(0..).collect();
    sb_js::sort_by(&mut pairs, |a, b| compare(a.0, b.0));
    numbers(pairs.into_iter().map(|(_, id)| id as f64))
}

fn zone(value: &Value) -> date::Zone {
    date::time_zone(&text(value)).unwrap_or_else(|| panic!("no zone {value:?}"))
}

fn date_fields(f: date::Fields) -> Outcome {
    numbers([
        f.year,
        f.month,
        f.date,
        f.hours,
        f.minutes,
        f.seconds,
        f.milliseconds,
    ])
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    match case.op.as_str() {
        "len16" => num(sb_js::len16(&text(input)) as f64),
        "slice16" => Outcome::ok(
            sb_js::slice16(
                &text(arg(case, 0)),
                int(arg(case, 1)),
                optional(arg(case, 2)),
            )
            .into_owned(),
        ),
        "substring16" => Outcome::ok(
            sb_js::substring16(
                &text(arg(case, 0)),
                int(arg(case, 1)),
                optional(arg(case, 2)),
            )
            .into_owned(),
        ),
        "js_slice" => {
            Outcome::ok(js(arg(case, 0)).slice(int(arg(case, 1)), optional(arg(case, 2))))
        }
        "js_substring" => {
            Outcome::ok(js(arg(case, 0)).substring(int(arg(case, 1)), optional(arg(case, 2))))
        }
        "index_of" => position(sb_js::index_of16(
            &text(arg(case, 0)),
            &text(arg(case, 1)),
            int(arg(case, 2)),
        )),
        "last_index_of" => position(sb_js::last_index_of16(
            &text(arg(case, 0)),
            &text(arg(case, 1)),
            optional(arg(case, 2)),
        )),
        "char_code_at" => Outcome::ok(
            sb_js::char_code_at(&text(arg(case, 0)), int(arg(case, 1)) as usize)
                .map_or(Value::Null, |u| Value::Number(f64::from(u))),
        ),
        "cmp16" => num(f64::from(
            sb_js::cmp16(&text(arg(case, 0)), &text(arg(case, 1))) as i8,
        )),
        "locale_compare" => num(f64::from(sb_js::locale_compare(
            &text(arg(case, 0)),
            &text(arg(case, 1)),
        ) as i8)),
        "trim" => Outcome::ok(sb_js::trim(&text(input))),
        "trim_start" => Outcome::ok(sb_js::trim_start(&text(input))),
        "trim_end" => Outcome::ok(sb_js::trim_end(&text(input))),
        "lower_tr" => Outcome::ok(sb_js::to_locale_lower_case_tr(&text(input))),

        "number_to_string" => Outcome::ok(number::number_to_string(to_number(input))),
        "to_fixed" => match number::to_fixed(to_number(arg(case, 0)), int(arg(case, 1)) as u32) {
            Ok(s) => Outcome::ok(s),
            Err(e) => e.into(),
        },
        "to_locale_string" => Outcome::ok(number::to_locale_string_en_us(to_number(input))),
        "round" => num(number::round(to_number(input))),
        "to_radix" => match number::to_radix_string(int(arg(case, 0)), int(arg(case, 1)) as u32) {
            Ok(s) => Outcome::ok(s),
            Err(e) => e.into(),
        },
        "parse_int" => num(number::parse_int(
            &text(arg(case, 0)),
            int(arg(case, 1)) as u32,
        )),
        "parse_float" => num(number::parse_float(&text(input))),
        "to_number" => num(number::to_number(&text(input))),

        "stringify" => {
            let value = built(arg(case, 0));
            match json::stringify_pretty(&value, &text(arg(case, 1))) {
                Ok(s) => Outcome::ok(s),
                Err(e) => e.into(),
            }
        }
        "parse" => match json::parse_js(&js(input)).and_then(|v| json::stringify(&v)) {
            Ok(s) => Outcome::ok(s),
            Err(e) => e.into(),
        },
        "stringify_deep" => {
            // Deeper than the limit, shallow enough for Rust to drop.
            let mut value = Value::Array(Vec::new());
            for _ in 0..json::MAX_DEPTH + 10 {
                value = Value::Array(vec![value]);
            }
            match json::stringify_pretty(&value, " ") {
                Ok(s) => Outcome::ok(s),
                Err(e) => e.into(),
            }
        }
        "sort" => sort_ids(
            &text(arg(case, 0)),
            arg(case, 1).as_array().unwrap_or_default(),
        ),

        "to_iso" => match date::to_iso_string(date::time_value(to_number(input))) {
            Some(s) => Outcome::ok(s),
            None => Outcome::error("RangeError", "Invalid time value"),
        },
        "utc_fields" => date_fields(date::utc_fields(date::time_value(to_number(input)))),
        "local_fields" => date_fields(date::local_fields(
            &zone(arg(case, 0)),
            to_number(arg(case, 1)),
        )),
        "locale_time" => Outcome::ok(date::to_locale_time_string(
            to_number(arg(case, 1)),
            &zone(arg(case, 0)),
        )),
        "utc" => {
            let parts = input.as_array().unwrap_or_default();
            let part = |i: usize, default: f64| parts.get(i).map_or(default, to_number);
            num(date::utc_ms(
                part(0, f64::NAN),
                part(1, 0.0),
                part(2, 1.0),
                part(3, 0.0),
                part(4, 0.0),
                part(5, 0.0),
                part(6, 0.0),
            ))
        }
        "date_parse" => num(date::parse_in(&text(arg(case, 1)), &zone(arg(case, 0)))),
        "time_zone" => Outcome::ok(date::time_zone(&text(input)).is_some()),
        "timer_delay" => num(sb_js::timer_delay(to_number(input))),

        "regex_new" => match Regex::new(&text(arg(case, 0)), &text(arg(case, 1))) {
            Ok(_) => Outcome::ok(true),
            Err(e) => e.into(),
        },
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn matches_node_on_every_recorded_vector() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/vectors.json");
    let report = assert_replay(&fixture, run);
    println!("{report}");
}

#[test]
fn depth_guard_gives_nodes_range_error() {
    fn forever(guard: &mut DepthGuard) -> Result<(), sb_js::JsError> {
        guard.enter(forever)?
    }
    let mut guard = DepthGuard::new(50);
    let error = forever(&mut guard).unwrap_err();
    assert_eq!(error.message, "Maximum call stack size exceeded");
    assert_eq!(error.kind, sb_js::ErrorKind::RangeError);
    // The levels are given back.
    assert_eq!(guard.enter(|_| 1).unwrap(), 1);
}

#[test]
fn a_value_as_deep_as_the_limit_parses_writes_and_drops() {
    let deep = "[".repeat(json::MAX_DEPTH) + &"]".repeat(json::MAX_DEPTH);
    let value = json::parse(&deep).unwrap();
    assert_eq!(json::stringify(&value).unwrap(), deep);
    let deeper = "[".repeat(json::MAX_DEPTH + 2) + &"]".repeat(json::MAX_DEPTH + 2);
    assert_eq!(
        json::parse(&deeper).unwrap_err().message,
        "Maximum call stack size exceeded"
    );
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
struct Row {
    z: u32,
    a: Option<String>,
    ratio: f64,
    when: u64,
}

#[test]
fn structs_keep_field_order_and_javascript_numbers() {
    let row = Row {
        z: 3,
        a: None,
        ratio: 1e21,
        when: 1_798_000_000_000,
    };
    let written = json::stringify(&json::to_value(&row).unwrap()).unwrap();
    assert_eq!(
        written,
        r#"{"z":3,"a":null,"ratio":1e+21,"when":1798000000000}"#
    );
    let read: Row = json::from_value(&json::parse(&written).unwrap()).unwrap();
    assert_eq!(read, row);
}

#[test]
fn regex_wrapper_is_stateful_as_javascript_is() {
    let mut re = Regex::new(r"(?<word>\w+)", "g").unwrap();
    assert!(re.test("ab cd").unwrap());
    assert_eq!(re.last_index(), 2);
    let next = re.exec("ab cd").unwrap().unwrap();
    assert_eq!((next.index, next.groups[0].as_deref()), (3, Some("cd")));
    assert_eq!(next.named, [("word".to_owned(), Some("cd".to_owned()))]);
    assert!(!re.test("ab cd").unwrap());
    assert_eq!(re.last_index(), 0);
    assert_eq!(re.match_all("x y").unwrap().len(), 2);
    assert_eq!(re.replace("x y", "[$<word>]").unwrap(), "[x] [y]");
    let upper = re.replace_with("x y", |c| {
        c.groups[0].clone().unwrap_or_default().to_uppercase()
    });
    assert_eq!(upper.unwrap(), "X Y");
}

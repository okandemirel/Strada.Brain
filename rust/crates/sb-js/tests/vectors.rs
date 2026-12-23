//! sb-js against vectors recorded from Node (`fixtures/sb-js/record.ts`).

use std::path::Path;

use sb_js::date;
use sb_js::json::{self, Object, Value};
use sb_js::{DepthGuard, JsString, Regex, number};
use sb_replay::{Case, Outcome, assert_replay, load, replay, to_number};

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
        // The same three without `time_value` first: the functions clip for themselves.
        "to_iso_raw" => match date::to_iso_string(to_number(input)) {
            Some(s) => Outcome::ok(s),
            None => Outcome::error("RangeError", "Invalid time value"),
        },
        "utc_fields_raw" => date_fields(date::utc_fields(to_number(input))),
        "local_fields_raw" => date_fields(date::local_fields(
            &zone(arg(case, 0)),
            to_number(arg(case, 1)),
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

/// `JSON.parse` names the character it stopped at. Where that is half of a surrogate pair, the
/// original's message holds it and the port's, a `String`, has U+FFFD. The number of such
/// cases is fixed, so that nothing else passes this way.
const MESSAGES_THE_PORT_CANNOT_HOLD: usize = 40;

/// The message with U+FFFD for each lone surrogate the loader wrote out as `<lone XXXX>`.
fn as_a_string_holds_it(message: &str) -> String {
    let mut parts = message.split("<lone ");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push('\u{FFFD}');
        out.push_str(part.split_once('>').map_or(part, |(_, rest)| rest));
    }
    out
}

#[test]
fn matches_node_on_every_recorded_vector() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/vectors.json");
    let mut cases = load(&fixture).unwrap();
    let mut lossy = 0;
    for case in &mut cases {
        if let Outcome::Err { message, .. } = &mut case.expect
            && message.contains("<lone ")
        {
            *message = as_a_string_holds_it(message);
            lossy += 1;
        }
    }
    assert_eq!(lossy, MESSAGES_THE_PORT_CANNOT_HOLD);
    let report = replay(&cases, run);
    assert!(report.failed == 0, "{report}");
    println!("{report}");
}

#[test]
fn matches_node_on_what_the_independent_check_found() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/review.json");
    let report = assert_replay(&fixture, run);
    println!("{report}");
}

/// Recorded on macOS: part of the answer is what its C library and file system make of `TZ`.
#[cfg(target_os = "macos")]
#[test]
fn starts_in_the_zone_node_starts_in() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/tz.json");
    let report = assert_replay(&fixture, |case| {
        let zoneinfo = Path::new("/usr/share/zoneinfo");
        let tz = arg(case, 0).as_str().map(JsString::to_string_lossy);
        let localtime = zoneinfo.join(text(arg(case, 1)));
        let system = date::detect_zone(tz.as_deref(), &localtime, zoneinfo);
        let at = |local: &str| {
            let t = date::parse_in(local, &system.zone);
            // `getTimezoneOffset` drops the seconds of an old local mean time.
            Value::from(vec![(system.zone.offset(t) / 60_000.0).trunc(), t])
        };
        Outcome::Ok(sb_replay::object([
            ("id", system.id.map_or(Value::Null, Value::from)),
            ("january", at("2026-01-15T12:00:00")),
            ("july", at("2026-07-15T12:00:00")),
            ("then", at("1970-01-15T12:00:00")),
        ]))
    });
    println!("{report}");
}

/// Every ideograph against the next in Node's order (`collate/han.bin`).
#[test]
fn han_ideographs_stand_in_nodes_order() {
    let data = include_bytes!("../src/collate/han.bin");
    let number = |at: &[u8]| at.iter().rev().fold(0_u32, |n, &b| (n << 8) | u32::from(b));
    let count = number(data.get(..4).unwrap_or_default()) as usize;
    let ideographs: Vec<String> = data
        .get(8..)
        .unwrap_or_default()
        .as_chunks::<3>()
        .0
        .iter()
        .take(count)
        .filter_map(|word| char::from_u32(number(word)))
        .map(String::from)
        .collect();
    assert_eq!(ideographs.len(), count);
    let wrong = ideographs
        .windows(2)
        .filter(|pair| match pair {
            [a, b] => sb_js::locale_compare(a, b) != std::cmp::Ordering::Less,
            _ => true,
        })
        .count();
    assert_eq!(wrong, 0, "of {count}");
}

/// A value as deep as `parse` takes, used on a thread with the small stack of a pool thread.
#[test]
fn a_deep_value_can_be_used_on_a_small_stack() {
    let run = || {
        let depth = json::MAX_DEPTH;
        let arrays = "[".repeat(depth) + &"]".repeat(depth);
        let objects = "{\"a\":".repeat(depth) + "1" + &"}".repeat(depth);
        let mixed = r#"[{"a":"#.repeat(depth / 2) + "1" + &"}]".repeat(depth / 2);
        let under = r#"{"a":"#.to_owned() + &"[".repeat(depth - 1) + &"]".repeat(depth - 1) + "}";
        for text in [arrays, objects, mixed, under] {
            let value = json::parse(&text).unwrap();
            let copy = value.clone();
            assert!(copy == value);
            assert!(!format!("{value:?}").is_empty());
            assert_eq!(json::stringify(&copy).unwrap(), text);
            let serde = value.to_serde().unwrap();
            let back = Value::from(serde);
            assert!(back == value);
            let read: serde_json::Value = json::from_value(&value).unwrap();
            assert!(read.is_array() || read.is_object());
        }
    };
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

/// Node 26 parses any depth and writes plain arrays and objects of any depth without an indent.
#[test]
fn parse_and_compact_stringify_take_any_depth() {
    let depth = 40 * json::MAX_DEPTH;
    for text in [
        "[".repeat(depth) + &"]".repeat(depth),
        "[".repeat(depth) + "{}" + &"]".repeat(depth),
        "{\"a\":".repeat(depth) + "1" + &"}".repeat(depth),
    ] {
        let value = json::parse(&text).unwrap();
        assert!(json::stringify(&value).unwrap() == text);
    }
}

/// What recurses in Node, or here in `serde_json`, is refused past the limit and does not abort.
#[test]
fn an_indented_stringify_and_the_serde_bridge_refuse_past_the_limit() {
    let at = |depth: usize| json::parse(&("[".repeat(depth) + &"]".repeat(depth))).unwrap();
    let inside = at(json::MAX_DEPTH);
    assert!(json::stringify_pretty(&inside, " ").is_ok());
    assert!(inside.to_serde().is_ok());
    for depth in [json::MAX_DEPTH + 1, 200_000] {
        let past = at(depth);
        assert_eq!(
            json::stringify_pretty(&past, " ").unwrap_err().message,
            "Maximum call stack size exceeded"
        );
        assert!(past.to_serde().is_err());
        assert!(json::from_value::<serde_json::Value>(&past).is_err());
    }
}

/// Built by a caller and not parsed: used and dropped on a thread with a small stack.
#[test]
fn a_built_value_of_any_depth_is_dropped_on_a_small_stack() {
    let run = || {
        const DEPTH: usize = 200_000;
        let nest = |wrap: fn(Value) -> Value| {
            (0..DEPTH).fold(Value::Array(Vec::new()), |inner, _| wrap(inner))
        };
        let shapes: [fn(Value) -> Value; 3] = [
            |v| Value::Array(vec![v]),
            |v| Value::Array(vec![Value::Array(vec![1.0.into()]), v]),
            |v| Value::Array(vec![Value::Object([("a", v)].into_iter().collect())]),
        ];
        for shape in shapes {
            let value = nest(shape);
            let copy = value.clone();
            assert!(copy == value);
            drop(copy);
            drop(value);
        }
    };
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_negative_zero_reads_into_an_integer_field() {
    #[derive(serde::Deserialize)]
    struct Count {
        n: u32,
    }
    let read: Count = json::from_value(&json::parse(r#"{"n":-0}"#).unwrap()).unwrap();
    assert_eq!(read.n, 0);
}

#[test]
fn keys_that_differ_only_in_lone_surrogates_are_not_merged() {
    let value = json::parse(r#"{"\ud800":1,"\ud801":2}"#).unwrap();
    assert_eq!(value.as_object().map(Object::len), Some(2));
    let error = value.to_serde().unwrap_err().to_string();
    assert!(error.contains("lone surrogate"), "{error}");
    assert!(json::from_value::<serde_json::Value>(&value).is_err());
}

#[test]
fn a_deleted_key_leaves_the_others_in_order_and_comes_back_last() {
    let mut object: Object = ["b", "2", "a", "c", "1"]
        .map(|k| (k, 0.0))
        .into_iter()
        .collect();
    assert_eq!(object.remove("a"), Some(Value::Number(0.0)));
    assert_eq!(object.remove("2"), Some(Value::Number(0.0)));
    object.insert("b", 1.0);
    object.insert("a", 1.0);
    let keys: Vec<String> = object.keys().map(JsString::to_string_lossy).collect();
    assert_eq!(keys, ["1", "b", "c", "a"]);
}

#[test]
fn a_loop_over_encoded_text_finds_what_exec_finds() {
    let mut whole = Regex::new(r"(?<digit>\d)\n", "g").unwrap();
    let mut encoded = whole.clone();
    let text = "a😀1\nb2\nc3";
    let units = JsString::from(text);
    loop {
        let found = whole.exec(text).unwrap();
        assert_eq!(encoded.exec_js(&units).unwrap(), found);
        assert_eq!(encoded.last_index(), whole.last_index());
        if found.is_none() {
            break;
        }
    }
    assert!(encoded.test_js(&units).unwrap());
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
    let value = json::parse(&deeper).unwrap();
    assert_eq!(json::stringify(&value).unwrap(), deeper);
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

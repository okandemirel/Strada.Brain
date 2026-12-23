//! `sb_js::zod` against zod itself (`fixtures/sb-js/record-zod.ts`).

use std::collections::HashMap;
use std::path::Path;

use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_js::number::{parse_float, parse_int, to_number};
use sb_js::zod::{self, PathSegment, Refinement, Schema};
use sb_replay::{Case, Outcome, assert_replay, load, object};

fn text(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

fn plain(value: &Value) -> String {
    text(value).to_string_lossy()
}

/// `String(value)`, lone surrogates kept.
fn string_of(value: &Value) -> JsString {
    match value {
        Value::String(s) => s.clone(),
        other => JsString::from(as_text(other)),
    }
}

fn parts(value: &Value) -> Vec<JsString> {
    let units = string_of(value);
    units
        .units()
        .split(|&u| u == u16::from(b','))
        .map(|part| JsString::from_units(sb_js::trim_units(part).to_vec()))
        .filter(|part| !part.is_empty())
        .collect()
}

fn lower(units: &[u16]) -> JsString {
    let mut out = Vec::new();
    for read in char::decode_utf16(units.iter().copied()) {
        match read {
            Ok(c) => {
                let lowered: String = c.to_lowercase().collect();
                out.extend(lowered.encode_utf16());
            }
            Err(lone) => out.push(lone.unpaired_surrogate()),
        }
    }
    JsString::from_units(out)
}

type Change = Box<dyn Fn(Value, &mut Refinement) -> Value + Send + Sync>;

/// The stand-ins of `record-zod.ts`, by name.
fn transform(name: &str) -> Change {
    let truth = |by_default: bool| {
        move |value: Value, context: &mut Refinement| {
            let word = lower(sb_js::trim_units(string_of(&value).units()));
            match word.to_string_lossy().as_str() {
                "" => Value::Bool(by_default),
                "true" | "1" | "yes" | "on" => Value::Bool(true),
                "false" | "0" | "no" | "off" => Value::Bool(false),
                _ => {
                    let mut message = JsString::from("bad boolean ");
                    message.push(&word);
                    context.add(message);
                    Value::Undefined
                }
            }
        }
    };
    let strings = |value: &Value| parts(value).into_iter().map(Value::String).collect();
    match name {
        "id" => Box::new(|v, _| v),
        "float" => Box::new(|v, _| Value::Number(parse_float(&string_of(&v).to_string_lossy()))),
        "int" => Box::new(|v, _| Value::Number(parse_int(&string_of(&v).to_string_lossy(), 10))),
        "number" => Box::new(|v, _| {
            let written = string_of(&v);
            if v == Value::Undefined || sb_js::trim_units(written.units()).is_empty() {
                return Value::Undefined;
            }
            // `Number(v)`, which reads `null` and a boolean as they are, not as their text.
            Value::Number(match v {
                Value::Null => 0.0,
                Value::Bool(b) => f64::from(u8::from(b)),
                Value::Number(n) => n,
                _ => to_number(&written.to_string_lossy()),
            })
        }),
        "trimmed" => Box::new(|v, _| {
            if v == Value::Undefined {
                return Value::Undefined;
            }
            let written = string_of(&v);
            match sb_js::trim_units(written.units()) {
                [] => Value::Undefined,
                trimmed => Value::String(JsString::from_units(trimmed.to_vec())),
            }
        }),
        "bool:true" => Box::new(truth(true)),
        "bool:false" => Box::new(truth(false)),
        "list" => Box::new(move |v, _| Value::Array(strings(&v))),
        "numlist" => Box::new(|v, _| {
            let numbers = parts(&v)
                .into_iter()
                .map(|part| Value::Number(to_number(&part.to_string_lossy())))
                .collect();
            Value::Array(numbers)
        }),
        "json" => Box::new(|v, _| {
            json::parse(&string_of(&v).to_string_lossy()).unwrap_or_else(|_| {
                Value::Array([0.15, 0.25, 0.15, 0.3, 0.15].map(Value::Number).to_vec())
            })
        }),
        "unbool" => Box::new(|v, _| match v {
            Value::Bool(b) => Value::from(b.to_string()),
            other => other,
        }),
        other => panic!("no stand-in {other}"),
    }
}

fn as_text(value: &Value) -> String {
    sb_js::template_string(value, &mut sb_js::DepthGuard::new(100)).unwrap_or_default()
}

fn refine(schema: Schema, name: &str) -> Schema {
    match name {
        "truthy" => schema.refine(|v| match v {
            Value::Undefined | Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::String(s) => !s.is_empty(),
            Value::Array(_) | Value::Object(_) => true,
        }),
        "never" => schema.refine(|_| false),
        "short" => schema.refine(|v| match v {
            Value::String(s) => s.len() < 5,
            other => sb_js::len16(&as_text(other)) < 5,
        }),
        "nodots" => schema.refine(|v| !matches!(as_text(v).as_str(), "." | "..")),
        other => panic!("no refinement {other}"),
    }
}

fn build(desc: &Value) -> Schema {
    let field = |key: &str| desc.get(key).cloned().unwrap_or(Value::Undefined);
    let list = |value: Value| value.as_array().unwrap_or_default().to_vec();
    let of = || build(&field("of"));
    let options = || list(field("o")).iter().map(build).collect::<Vec<_>>();
    let shape = || {
        list(field("shape"))
            .iter()
            .map(|pair| {
                let pair = pair.as_array().unwrap_or_default();
                (plain(&pair[0]), build(&pair[1]))
            })
            .collect::<Vec<_>>()
    };
    let mut schema = match plain(&field("t")).as_str() {
        "string" => zod::string(),
        "number" => zod::number(),
        "coerce" => zod::coerce_number(),
        "boolean" => zod::boolean(),
        "unknown" => zod::unknown(),
        "literal" => zod::literal(field("v")),
        "enum" => zod::enumeration(list(field("v"))),
        "object" => match plain(&field("mode")).as_str() {
            "loose" => zod::loose_object(shape()),
            "strict" => zod::strict_object(shape()),
            _ => zod::object(shape()),
        },
        "array" => zod::array(of()),
        "record" => zod::record(build(&field("k")), of()),
        "union" => zod::union(options()),
        "du" => zod::discriminated_union(plain(&field("key")), options()),
        "optional" => of().optional(),
        "nullable" => of().nullable(),
        "default" => of().default_value(field("v")),
        "prefault" => of().prefault(field("v")),
        "pipe" => build(&field("a")).pipe(build(&field("b"))),
        "transform" => zod::transform(transform(&plain(&field("fn")))),
        "preprocess" => {
            let change = transform(&plain(&field("fn")));
            zod::preprocess(move |v| change(v, &mut Refinement::default()), of())
        }
        "ipv4" => zod::ipv4(),
        "ipv6" => zod::ipv6(),
        "extend" => of().extend(shape()),
        other => panic!("no schema {other}"),
    };
    for check in list(field("c")) {
        let check = check.as_array().unwrap_or_default();
        let argument = |at: usize| check.get(at + 1).cloned().unwrap_or(Value::Null);
        let bound = |at: usize| {
            argument(at)
                .as_number()
                .unwrap_or_else(|| panic!("{check:?}"))
        };
        let (next, message_at) = match plain(&check[0]).as_str() {
            "min" => (schema.min(bound(0)), 1),
            "max" => (schema.max(bound(0)), 1),
            "length" => (schema.length(bound(0)), 1),
            "int" => (schema.int(), 0),
            "positive" => (schema.positive(), 0),
            "nonnegative" => (schema.nonnegative(), 0),
            "regex" => (schema.regex(&plain(&argument(0)), &plain(&argument(1))), 2),
            "startsWith" => (schema.starts_with(plain(&argument(0))), 1),
            "url" => (schema.url(), 0),
            "trim" => (schema.trim(), 0),
            "refine" => (refine(schema, &plain(&argument(0))), 1),
            "superRefine" => {
                let look = schema.super_refine(|v, context| {
                    let seen = as_text(v);
                    if seen.contains('x') {
                        context.add("has x");
                    }
                    if seen.contains('y') {
                        context.add_at("has y", [PathSegment::from("y"), PathSegment::from(0)]);
                    }
                });
                (look, 1)
            }
            other => panic!("no check {other}"),
        };
        schema = next;
        if let Some(message) = argument(message_at).as_str() {
            schema = schema.message(message.to_string_lossy());
        }
    }
    schema
}

fn parsed(schema: &Schema, input: Value) -> Value {
    match schema.safe_parse(input) {
        Ok(data) => object([("ok", data)]),
        Err(error) => {
            let issues = error.issues();
            for (i, issue) in issues.iter().enumerate() {
                let field = |key: &str| issue.get(key).and_then(Value::as_str);
                assert_eq!(error.message_of(i), field("message"));
                assert_eq!(Some(&JsString::from(error.code_of(i))), field("code"));
            }
            let paths = (0..issues.len())
                .map(|i| Value::String(error.path_of(i)))
                .collect();
            let issues = issues.iter().cloned().map(Value::Object).collect();
            object([
                ("issues", Value::Array(issues)),
                ("message", error.message().into()),
                ("pretty", Value::String(error.prettify())),
                ("paths", Value::Array(paths)),
            ])
        }
    }
}

/// A fixture's `{"$js": ...}` objects as the values they stand for.
fn decoded(value: &Value) -> Value {
    match value {
        Value::Object(o) => match o.get("$js").and_then(Value::as_str) {
            Some(s) if *s == "undefined" => Value::Undefined,
            Some(_) => Value::Number(sb_replay::to_number(value)),
            None => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), decoded(v)))
                    .collect::<Object>(),
            ),
        },
        Value::Array(items) => Value::Array(items.iter().map(decoded).collect()),
        other => other.clone(),
    }
}

#[test]
fn a_schema_can_be_shared() {
    fn shared<T: Send + Sync>() {}
    shared::<Schema>();
}

#[test]
fn says_what_zod_says() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/zod.json");
    let cases = load(&fixture).unwrap_or_else(|e| panic!("{e}"));
    let schemas: HashMap<String, Schema> = cases
        .iter()
        .filter(|case| case.op == "schema")
        .map(|case| {
            let args = case.input.as_array().unwrap_or_default();
            (plain(&args[0]), build(&decoded(&args[1])))
        })
        .collect();
    let run = |case: &Case| match case.op.as_str() {
        "schema" => Outcome::Ok(Value::Null),
        "parse" => {
            let args = case.input.as_array().unwrap_or_default();
            let schema = &schemas[&plain(&args[0])];
            Outcome::Ok(parsed(schema, decoded(&args[1])))
        }
        op => Outcome::error("unknown", op),
    };
    let report = assert_replay(&fixture, run);
    assert!(report.total > 7650, "{}", report.total);
}

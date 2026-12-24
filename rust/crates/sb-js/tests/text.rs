//! `sb_js::uri` and `sb_js::unicode` against Node (`fixtures/sb-js/record-text.ts`).

use std::path::Path;

use sb_js::json::Value;
use sb_js::unicode::{Form, normalize_js};
use sb_js::uri::{
    SearchParams, can_parse_url, decode_uri_component, encode_uri_component, file_url_to_path,
};
use sb_js::{JsString, to_lower_case};
use sb_replay::{Case, Outcome, assert_replay};

fn text(value: Option<&Value>) -> JsString {
    value
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_else(|| panic!("not a string: {value:?}"))
}

fn plain(value: Option<&Value>) -> String {
    text(value).to_string_lossy()
}

fn optional(value: Option<&str>) -> Value {
    value.map_or(Value::Null, Value::from)
}

fn run(case: &Case) -> Outcome {
    let args = case.input.as_array().unwrap_or_default();
    match case.op.as_str() {
        "encode" => match encode_uri_component(&text(args.first())) {
            Ok(out) => Outcome::Ok(out.into()),
            Err(error) => Outcome::error("URIError", error.to_string()),
        },
        "decode" => match decode_uri_component(&text(args.first())) {
            Ok(out) => Outcome::Ok(Value::String(out)),
            Err(error) => Outcome::error("URIError", error.to_string()),
        },
        "search" => {
            let params = SearchParams::parse(&plain(args.first()));
            let name = plain(args.get(1));
            let all = params.get_all(&name).map(Value::from).collect();
            Outcome::Ok(Value::Array(vec![
                optional(params.get(&name)),
                Value::Array(all),
                params.to_string().into(),
            ]))
        }
        "build" => {
            let pairs = args.iter().map(|pair| {
                let pair = pair.as_array().unwrap_or_default();
                (plain(pair.first()), plain(pair.get(1)))
            });
            Outcome::Ok(SearchParams::from_pairs(pairs).to_string().into())
        }
        "file" => {
            let windows = args.get(1).and_then(Value::as_bool) == Some(true);
            let path = file_url_to_path(&plain(args.first()), windows);
            Outcome::Ok(optional(path.as_deref()))
        }
        "lower" => Outcome::Ok(to_lower_case(&plain(args.first())).into()),
        "canparse" => Outcome::Ok(can_parse_url(&plain(args.first())).into()),
        "normalize" => {
            let input = text(args.first());
            let forms = [Form::Nfc, Form::Nfd, Form::Nfkc, Form::Nfkd];
            Outcome::Ok(Value::Array(
                forms
                    .into_iter()
                    .map(|form| Value::String(normalize_js(&input, form)))
                    .collect(),
            ))
        }
        op => Outcome::error("unknown", op),
    }
}

#[test]
fn does_what_node_does_to_text() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/text.json");
    let report = assert_replay(&fixture, run);
    assert!(report.total > 7600, "{}", report.total);
}

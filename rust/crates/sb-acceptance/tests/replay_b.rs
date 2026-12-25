//! Cases of `campaign/requirement-identity.ts` recorded from the original
//! (`fixtures/sb-acceptance/W6-ACC1/record-b.ts`): `cases-b.json`, and `heldout-b.json` of
//! another seed, recorded after the port matched.

#![allow(clippy::unwrap_used)]

mod check;

use std::path::PathBuf;

use sb_acceptance::campaign::requirement_identity::*;
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_replay::{Case, Outcome, assert_replay, number, object, to_number};

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn whole(v: &Value) -> JsString {
    v.as_str().unwrap().clone()
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn wholes(v: &Value) -> Vec<JsString> {
    list(v).iter().map(whole).collect()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn texts(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}
fn s(v: &str) -> Value {
    Value::from(v)
}
fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|i| s(i)).collect())
}

fn identity(v: &Value) -> RequirementIdentity {
    let flag = |key: &str| v.get(key).map(|b| matches!(b, Value::Bool(true)));
    let opt_text = |key: &str| v.get(key).map(text);
    RequirementIdentity {
        id: text(v.get("id").unwrap()),
        text: whole(v.get("text").unwrap()),
        lineage: text(v.get("lineage").unwrap()),
        gdd_sha256: opt_text("gddSha256"),
        gdd_revision: v.get("gddRevision").map(to_number),
        supersedes: v.get("supersedes").map(texts),
        evidence_carried: flag("evidenceCarried"),
        carried_at_revision: opt_text("carriedAtRevision"),
        reopened: flag("reopened"),
    }
}

/// The identity as the original's object holds it: the keys it has, in its order.
fn shown(i: &RequirementIdentity) -> Value {
    let mut out: Vec<(&str, Value)> = vec![
        ("id", s(&i.id)),
        ("text", js(&i.text)),
        ("lineage", s(&i.lineage)),
    ];
    out.extend(i.gdd_sha256.as_deref().map(|v| ("gddSha256", s(v))));
    out.extend(i.gdd_revision.map(|v| ("gddRevision", number(v))));
    out.extend(i.supersedes.as_deref().map(|v| ("supersedes", strings(v))));
    out.extend(
        i.evidence_carried
            .map(|v| ("evidenceCarried", Value::Bool(v))),
    );
    out.extend(
        i.carried_at_revision
            .as_deref()
            .map(|v| ("carriedAtRevision", s(v))),
    );
    out.extend(i.reopened.map(|v| ("reopened", Value::Bool(v))));
    Value::Object(out.into_iter().collect::<Object>())
}

fn identities(list: &[RequirementIdentity]) -> Value {
    Value::Array(list.iter().map(shown).collect())
}

fn reconcile_input(v: &Value) -> ReconcileInput {
    ReconcileInput {
        previous: list(v.get("previous").unwrap())
            .iter()
            .map(identity)
            .collect(),
        texts: wholes(v.get("texts").unwrap()),
        gdd: v.get("gdd").map(|g| GddRevision {
            sha256: g.get("sha256").map(text),
            revision: g.get("revision").map(to_number),
        }),
        proven: texts(v.get("proven").unwrap()).into_iter().collect(),
        proven_at_revision: v.get("provenAtRevision").map(text),
    }
}

fn run(case: &Case) -> Result<Value, JsError> {
    let args = list(&case.input);
    Ok(match case.op.as_str() {
        "stem" => s(&stem_word(&text(&args[0]))),
        "text" => {
            let t = text(&args[0]);
            object([
                ("normal", s(&normalize_wording(&t)?)),
                ("tokens", strings(&content_tokens(&t)?)),
                ("wording", s(&wording_fingerprint(&t)?)),
                ("content", s(&content_fingerprint(&t)?)),
                (
                    "subject",
                    subject_fingerprint(&t)?.map_or(Value::Null, |v| s(&v)),
                ),
                ("shown", js(&requirement_text(whole(&args[0]))?)),
            ])
        }
        "mint" => s(&mint_requirement_id(&text(&args[0]), to_number(&args[1]))?),
        "decode" => {
            let decoded = decode_requirement(whole(&args[0]))?;
            let mut out = vec![("text", js(&decoded.text))];
            out.extend(decoded.identity.as_ref().map(|i| ("identity", shown(i))));
            Value::Object(out.into_iter().collect::<Object>())
        }
        "encode" => js(&encode_requirement(&identity(&args[0]))?),
        "list" => {
            let items = wholes(&args[0]);
            object([
                ("identities", identities(&decode_identities(&items)?)),
                (
                    "texts",
                    Value::Array(requirement_texts(&items)?.iter().map(js).collect()),
                ),
            ])
        }
        "reconcile" => {
            let got = identify_requirements(&reconcile_input(&args[0]))?;
            object([
                (
                    "encoded",
                    Value::Array(got.encoded.iter().map(js).collect()),
                ),
                (
                    "result",
                    object([
                        ("identities", identities(&got.result.identities)),
                        ("retired", identities(&got.result.retired)),
                        ("reopened", identities(&got.result.reopened)),
                    ]),
                ),
            ])
        }
        "measured" => s(&measured_content(&text(&args[0]))?),
        other => panic!("unknown op {other}"),
    })
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC1")
        .join(name)
}

fn replay(name: &str) {
    assert_replay(&fixture(name), |case| {
        run(case).map_or_else(Outcome::from, Outcome::ok)
    });
}

#[test]
fn requirement_identity_check_cases() {
    check::replay("W6-ACC1", "b-", |case| {
        run(case).map_or_else(Outcome::from, Outcome::ok)
    });
}

#[test]
fn requirement_identity_recorded_cases() {
    replay("cases-b.json");
}

#[test]
fn requirement_identity_held_out_cases() {
    if let Ok(more) = std::env::var("SB_HELD_OUT_B") {
        assert_replay(std::path::Path::new(&more), |case| {
            run(case).map_or_else(Outcome::from, Outcome::ok)
        });
    }
    replay("heldout-b.json");
}

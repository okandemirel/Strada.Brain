//! The pure functions of `src/vault` against cases recorded from the original
//! (`fixtures/sb-retrieval/W4-RET3/record-pure.ts`).

#![allow(clippy::unwrap_used)]

mod vault_values;

use std::path::PathBuf;

use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_replay::{Case, Outcome, number, object, to_number};
use sb_retrieval::vault::canvas_generator::build_canvas;
use sb_retrieval::vault::chunker::chunk_file;
use sb_retrieval::vault::discovery::is_under_unreadable;
use sb_retrieval::vault::env_helpers::positive_int_or;
use sb_retrieval::vault::error::VaultError;
use sb_retrieval::vault::fts_query::{compound_variants, escape_fts_query};
use sb_retrieval::vault::glob_match::compile_path_glob;
use sb_retrieval::vault::hash::{chunk_id_for, xxhash64_hex};
use sb_retrieval::vault::path_policy as policy;
use sb_retrieval::vault::ppr::{PprOptions, run_ppr};
use sb_retrieval::vault::query_pipeline::{Ranked, candidate_fetch_k, pack_by_budget, rrf_fuse};
use vault_values::*;

fn failure(error: &VaultError) -> Outcome {
    Outcome::error(error.name(), error.to_string())
}

fn ranked(v: &Value) -> Vec<Ranked> {
    list(v)
        .iter()
        .map(|r| Ranked {
            chunk_id: text(member(r, "chunkId")),
            score: to_number(member(r, "score")),
        })
        .collect()
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    let at = |key: &str| member(input, key);
    let ok = Outcome::Ok;
    match case.op.as_str() {
        "xxhash" => ok(xxhash64_hex(text(at("s")).as_bytes()).as_str().into()),
        "chunkId" => ok(
            chunk_id_for(&text(at("path")), to_number(at("offset")), js(at("body")))
                .as_str()
                .into(),
        ),
        "glob" => match compile_path_glob(js(at("glob"))) {
            Ok(glob) => ok(Value::Array(
                list(at("paths"))
                    .iter()
                    .map(|p| Value::Bool(glob.matches(js(p))))
                    .collect(),
            )),
            Err(error) => failure(&error),
        },
        "fts" => match escape_fts_query(js(at("q"))) {
            Ok(q) => ok(Value::String(q)),
            Err(error) => Outcome::error("VaultQueryError", error.message),
        },
        "variants" => {
            let tokens: Vec<JsString> = list(at("tokens")).iter().map(|t| js(t).clone()).collect();
            ok(Value::Array(
                compound_variants(&tokens)
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            ))
        }
        "ppr" => {
            let opts = at("opts").as_object().unwrap();
            let options = PprOptions {
                damping: opts.get("damping").map(to_number),
                iterations: opts.get("iterations").map(to_number),
                epsilon: opts.get("epsilon").map(to_number),
            };
            let edges: Vec<_> = list(at("edges")).iter().map(edge).collect();
            let seeds: Vec<String> = list(at("seeds")).iter().map(text).collect();
            ok(Value::Array(
                run_ppr(&edges, &seeds, options)
                    .into_iter()
                    .map(|(id, score)| Value::Array(vec![id.as_str().into(), number(score)]))
                    .collect(),
            ))
        }
        "rrf" => ok(Value::Array(
            rrf_fuse(&ranked(at("fts")), &ranked(at("hnsw")), to_number(at("k")))
                .into_iter()
                .map(|f| {
                    object([
                        ("chunkId", f.chunk_id.as_str().into()),
                        ("rrf", number(f.rrf)),
                        ("ftsRank", f.fts_rank.map_or(Value::Null, number)),
                        ("hnswRank", f.hnsw_rank.map_or(Value::Null, number)),
                    ])
                })
                .collect(),
        )),
        "fetchK" => ok(number(candidate_fetch_k(
            to_number(at("topK")),
            to_number(at("langs")) as usize,
            at("glob") == &Value::Bool(true),
        ))),
        "pack" => {
            let items: Vec<Value> = list(at("items")).to_vec();
            let packed = pack_by_budget(items, to_number(at("budget")), |item| {
                to_number(member(item, "tokenCount"))
            });
            ok(object([
                ("kept", Value::Array(packed.kept)),
                ("dropped", Value::Array(packed.dropped)),
            ]))
        }
        "chunker" => ok(Value::Array(
            chunk_file(&text(at("path")), js(at("content")), &text(at("lang")))
                .iter()
                .map(chunk_value)
                .collect(),
        )),
        "canvas" => {
            let symbols: Vec<_> = list(at("symbols")).iter().map(symbol).collect();
            let edges: Vec<_> = list(at("edges")).iter().map(edge).collect();
            let files: Vec<_> = list(at("files")).iter().map(file).collect();
            let links: Vec<_> = list(at("wikilinks")).iter().map(wikilink).collect();
            let canvas = build_canvas(&symbols, &edges, &files, &links);
            ok(Value::String(
                stringify(&canvas.to_value()).unwrap().as_str().into(),
            ))
        }
        "env" => {
            let raw = at("raw").as_str().map(JsString::to_string_lossy);
            ok(number(positive_int_or(
                raw.as_deref(),
                to_number(at("fallback")),
            )))
        }
        "relPath" => {
            let p = text(at("p"));
            ok(object([
                (
                    "normal",
                    policy::normalize_vault_rel_path(&p).as_str().into(),
                ),
                ("ignored", Value::Bool(policy::is_ignored_vault_path(&p))),
                (
                    "lang",
                    policy::lang_for_vault_path(&p).map_or(Value::Null, |l| l.as_str().into()),
                ),
                ("secret", Value::Bool(policy::is_secret_like_vault_path(&p))),
                ("json", Value::Bool(policy::is_secret_like_json(&p))),
                (
                    "potential",
                    Value::Bool(policy::is_potentially_indexable_vault_path(&p)),
                ),
                (
                    "small",
                    Value::Bool(policy::is_indexable_vault_path(&p, 10.0)),
                ),
                (
                    "big",
                    Value::Bool(policy::is_indexable_vault_path(
                        &p,
                        2.0 * 1024.0 * 1024.0 + 1.0,
                    )),
                ),
            ]))
        }
        "writeRel" => {
            match policy::validate_safe_vault_write_rel_path(&text(at("p")), to_number(at("bytes")))
            {
                Ok(p) => ok(p.as_str().into()),
                Err(error) => failure(&error),
            }
        }
        "inside" => ok(Value::Bool(policy::is_vault_inside_project(
            &text(at("vault")),
            &text(at("project")),
        ))),
        "redact" => {
            let real = at("real").as_str().map(JsString::to_string_lossy);
            ok(policy::redact_paths_in_message(
                &text(at("msg")),
                &text(at("root")),
                real.as_deref(),
            )
            .as_str()
            .into())
        }
        "unreadable" => {
            let unreadable: Vec<String> = list(at("unreadable")).iter().map(text).collect();
            ok(Value::Bool(is_under_unreadable(
                &text(at("p")),
                &unreadable,
            )))
        }
        other => panic!("unknown op {other}"),
    }
}

/// Recorded on Unix, where `C:\\x` is a relative name. On Windows it is absolute, and the original
/// refuses it as one that escapes: left out there.
const UNIX_ANSWERS: [&str; 7] = [
    "write-rel-15",
    "write-rel-58",
    "write-rel-64",
    "write-rel-72",
    "write-rel-106",
    "write-rel-178",
    "write-rel-188",
];

#[test]
fn recorded_pure_cases_replay() {
    // The recording's home folder.
    policy::set_redact_home("/home/someone");
    let fixture = std::env::var_os("SB_W4_RET3_PURE").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-retrieval/W4-RET3/pure.json")
        },
        PathBuf::from,
    );
    let path = fixture.clone();
    let mut cases = sb_replay::load_here(&path).unwrap();
    if cfg!(windows) {
        cases.retain(|case| !UNIX_ANSWERS.contains(&case.name.as_str()));
    }
    assert!(!cases.is_empty());
    let report = sb_replay::replay(&cases, run);
    assert!(report.failed == 0, "{}: {report}", path.display());
}

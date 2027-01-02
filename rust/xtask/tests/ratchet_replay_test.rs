//! What the originals of the source-tree checks said (rust/fixtures/xtask/W11-GATE3), against
//! the port. The `tree` cases are the originals' findings on the TypeScript tree: a record, not
//! a replay, since the Rust checks read another tree.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, replay};
use sb_testkit::tests::helpers::publishable_files::{publishable_files, read_publishable_text};
use sb_testkit::tests::helpers::universality_scan::{
    Mode, compile_terms, line_at, project, quote_index, quoted_lines, term_lines,
};
use sb_testkit::tests::wall_clock_assertions_taint::{Bound, Form, count_by_file, judge_bounds};
use xtask::ratchets::repo_map::{
    Card, Layout, Scan, check_map, format_card, parse_map, route, singulars, terms_of,
    write_depends_on,
};

fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
    static ABSENT: Value = Value::Undefined;
    v.get(key).unwrap_or(&ABSENT)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or_default()
}

fn units(v: &Value) -> Vec<u16> {
    v.as_str().map(|s| s.units().to_vec()).unwrap_or_default()
}

fn text(v: &Value) -> String {
    v.as_str()
        .map_or_else(String::new, sb_js::JsString::to_string_lossy)
}

fn string(s: &str) -> Value {
    Value::String(s.into())
}

fn strings<S: AsRef<str>>(items: &[S]) -> Value {
    Value::Array(items.iter().map(|s| string(s.as_ref())).collect())
}

fn number(n: usize) -> Value {
    Value::Number(n as f64)
}

fn numbers<I: IntoIterator<Item = usize>>(items: I) -> Value {
    Value::Array(items.into_iter().map(number).collect())
}

fn object(fields: Vec<(&str, Value)>) -> Value {
    let mut o = Object::new();
    for (k, v) in fields {
        o.insert(k, v);
    }
    Value::Object(o)
}

/// A value as the recorder writes it: `undefined` is an object of its own.
fn encoded(v: &Value) -> Value {
    match v {
        Value::Undefined => object(vec![("$js", string("undefined"))]),
        Value::Array(a) => Value::Array(a.iter().map(encoded).collect()),
        other => other.clone(),
    }
}

fn nodes_value(nodes: &[(String, Card)]) -> Value {
    Value::Array(
        nodes
            .iter()
            .map(|(name, card)| {
                let fields = card.iter().map(|(k, v)| (k.as_str(), encoded(v))).collect();
                Value::Array(vec![string(name), object(fields)])
            })
            .collect(),
    )
}

fn pair(v: &Value) -> (&Value, &Value) {
    match list(v) {
        [a, b] => (a, b),
        _ => panic!("not a pair"),
    }
}

fn scan_of(v: &Value) -> Scan {
    let mut edges = BTreeMap::new();
    for entry in list(get(v, "edges")) {
        let (module, to) = pair(entry);
        let to = list(to)
            .iter()
            .map(|e| {
                let (m, example) = pair(e);
                (text(m), text(example))
            })
            .collect();
        edges.insert(text(module), to);
    }
    Scan {
        modules: list(get(v, "modules")).iter().map(text).collect(),
        edges,
    }
}

/// The recorded world of the publishable-file cases.
fn world(input: &Value) -> sb_replay::TempDir {
    let dir = sb_replay::TempDir::new().unwrap();
    let root = PathBuf::from(dir.path().to_string());
    let write = |rel: &str, bytes: &[u8]| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                git.env_remove(key);
            }
        }
        let said = git.args(args).current_dir(&root).output().unwrap();
        assert!(
            said.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&said.stderr)
        );
    };
    let entries = |key: &str| -> Vec<(String, String)> {
        match get(input, key) {
            Value::Object(o) => o
                .iter()
                .map(|(k, v)| (k.to_string_lossy(), text(v)))
                .collect(),
            _ => Vec::new(),
        }
    };
    git(&["init", "-q"]);
    if cfg!(windows) {
        git(&["config", "core.autocrlf", "false"]);
        git(&["config", "core.symlinks", "true"]);
    }
    for (rel, body) in entries("tracked") {
        write(&rel, body.as_bytes());
    }
    for (rel, body) in entries("packed") {
        write(&rel, &zstd::stream::encode_all(body.as_bytes(), 0).unwrap());
    }
    for (rel, to) in entries("links") {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, root.join(rel)).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(to, root.join(rel)).unwrap();
    }
    git(&["add", "-A"]);
    for (rel, body) in entries("untracked") {
        write(&rel, body.as_bytes());
    }
    for rel in list(get(input, "removed")) {
        std::fs::remove_file(root.join(text(rel))).unwrap();
    }
    dir
}

fn bounds(input: &Value) -> Vec<Bound> {
    list(get(input, "bounds"))
        .iter()
        .map(|b| Bound {
            file: text(get(b, "file")),
            line: sb_replay::to_number(get(b, "line")) as usize,
            text: text(get(b, "text")),
            form: Form::Target,
        })
        .collect()
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    let mut layout = Layout::typescript();
    let value = match case.op.as_str() {
        "project" => {
            let mode = match text(get(input, "mode")).as_str() {
                "alnum" => Mode::Alnum,
                "prose" => Mode::Prose,
                _ => Mode::Words,
            };
            let out = project(&units(get(input, "text")), mode);
            object(vec![
                ("codes", numbers(out.codes.iter().map(|&c| usize::from(c)))),
                ("origin", numbers(out.origin)),
            ])
        }
        "line_at" => {
            let offset = sb_replay::to_number(get(input, "offset")) as usize;
            number(line_at(&units(get(input, "text")), offset))
        }
        "quoted_lines" => {
            let documents: Vec<Vec<u16>> =
                list(get(input, "documents")).iter().map(units).collect();
            numbers(quoted_lines(
                &units(get(input, "text")),
                &quote_index(&documents),
            ))
        }
        "term_lines" => match compile_terms(&units(get(input, "list"))) {
            Ok(Some(terms)) => numbers(term_lines(&units(get(input, "text")), &terms)),
            Ok(None) => Value::Null,
            Err(e) => return Outcome::from(e),
        },
        "publishable_files" => {
            let dir = world(input);
            let mut files = publishable_files(&dir.path().to_string()).unwrap();
            files.sort();
            strings(&files)
        }
        "read_publishable_text" => {
            let dir = world(input);
            read_publishable_text(&text(get(input, "file")), &dir.path().to_string())
                .unwrap()
                .map_or(Value::Null, |s| string(&s))
        }
        "judge_bounds" => {
            let baseline: Vec<(String, usize)> = list(get(input, "baseline"))
                .iter()
                .map(|e| {
                    let (f, n) = pair(e);
                    (text(f), sb_replay::to_number(n) as usize)
                })
                .collect();
            let judged = judge_bounds(&bounds(input), &baseline);
            object(vec![
                ("added", strings(&judged.added)),
                ("stale", strings(&judged.stale)),
            ])
        }
        "count_by_file" => Value::Array(
            count_by_file(&bounds(input))
                .iter()
                .map(|(f, n)| Value::Array(vec![string(f), number(*n)]))
                .collect(),
        ),
        "parse_map" => {
            let map = parse_map(&layout, &text(get(input, "map")));
            object(vec![
                ("nodes", nodes_value(&map.nodes)),
                ("problems", strings(&map.problems)),
            ])
        }
        "route" => {
            let words: Vec<String> = list(get(input, "words")).iter().map(text).collect();
            let map = parse_map(&layout, &text(get(input, "map")));
            Value::Array(
                route(&layout, &map.nodes, &words)
                    .iter()
                    .map(|r| Value::Array(vec![string(&r.name), Value::Number(r.score)]))
                    .collect(),
            )
        }
        "format_card" => {
            let map = parse_map(&layout, &text(get(input, "map")));
            let cards: Vec<String> = map.nodes.iter().map(|(n, c)| format_card(n, c)).collect();
            strings(&cards)
        }
        "write_depends_on" => string(&write_depends_on(
            &layout,
            &text(get(input, "map")),
            &scan_of(get(input, "scan")),
        )),
        "check_map" => {
            let dir = sb_replay::TempDir::new().unwrap();
            let root = PathBuf::from(dir.path().to_string());
            for rel in list(get(input, "there")) {
                let path = root.join(text(rel));
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "").unwrap();
            }
            layout.foundation = match list(get(input, "foundation")).len() {
                0 => &["beta", "gamma"],
                _ => &["beta", "gamma", "alpha"],
            };
            let map = parse_map(&layout, &text(get(input, "map")));
            strings(&check_map(
                &layout,
                &map.nodes,
                &scan_of(get(input, "scan")),
                &root,
            ))
        }
        "terms_of" => {
            let words: Vec<String> = list(get(input, "words")).iter().map(text).collect();
            strings(&terms_of(&layout, &words))
        }
        "singulars" => strings(&singulars(&text(get(input, "word")))),
        "read_bytes" => {
            let dir = sb_replay::TempDir::new().unwrap();
            let file = text(get(input, "file"));
            let hex = text(get(input, "hex"));
            let bytes: Vec<u8> = hex
                .as_bytes()
                .chunks(2)
                .map(|two| u8::from_str_radix(std::str::from_utf8(two).unwrap(), 16).unwrap())
                .collect();
            std::fs::write(dir.join(&file), bytes).unwrap();
            read_publishable_text(&file, &dir.path())
                .unwrap()
                .map_or(Value::Null, |s| string(&s))
        }
        "read_missing" => {
            let dir = sb_replay::TempDir::new().unwrap();
            let root = dir.path();
            let file = text(get(input, "file"));
            let error = read_publishable_text(&file, &root).unwrap_err();
            string(
                &error
                    .to_string()
                    .replace(&sb_js::path::join(&[&root, &file]), "<file>"),
            )
        }
        "list_outside" => {
            let dir = sb_replay::TempDir::new().unwrap();
            publishable_files(&dir.path()).map_or(Value::Null, |f| strings(&f))
        }
        "doctor" => doctor(input),
        other => return Outcome::error("Error", format!("unknown op {other}")),
    };
    Outcome::Ok(value)
}

/// The doctor's command line on a recorded checkout, its modules and imports as recorded.
fn doctor(input: &Value) -> Value {
    let dir = sb_replay::TempDir::new().unwrap();
    let root = PathBuf::from(dir.path());
    let Value::Object(files) = get(input, "files") else {
        panic!("no files")
    };
    for (rel, body) in files.iter() {
        let path = root.join(rel.to_string_lossy());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text(body)).unwrap();
    }
    let mut args: Vec<String> = list(get(input, "args")).iter().map(text).collect();
    args.extend(["--root".to_owned(), root.to_string_lossy().into_owned()]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let layout = Layout::typescript();
    let status = xtask::ratchets::repo_map::main(
        &mut xtask::support::Ctx {
            root: root.clone(),
            cwd: root.clone(),
            env: std::collections::BTreeMap::new(),
            out: &mut out,
            err: &mut err,
        },
        &args,
        &layout,
        &|_| Ok(scan_of(get(input, "scan"))),
    )
    .unwrap();
    object(vec![
        ("status", Value::Number(f64::from(status))),
        ("stdout", string(&String::from_utf8(out).unwrap())),
        ("stderr", string(&String::from_utf8(err).unwrap())),
        (
            "map",
            std::fs::read_to_string(root.join(layout.map_path)).map_or(Value::Null, |s| string(&s)),
        ),
    ])
}

fn recorded(name: &str) -> Vec<Case> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures/xtask/W11-GATE3")
        .join(name);
    sb_replay::load_here(&path).unwrap()
}

#[test]
fn the_port_says_what_the_original_said() {
    let cases: Vec<Case> = recorded("cases.json")
        .into_iter()
        .filter(|c| c.op != "tree")
        // Unix only: it reads `nul.zst`, which is a device's name on Windows.
        .filter(|c| !(cfg!(windows) && c.name == "read_publishable_text-211"))
        .collect();
    assert!(cases.len() > 500, "{}", cases.len());
    let report = replay(&cases, run);
    assert_eq!(report.failed, 0, "{report:?}");
}

#[test]
fn the_port_says_what_the_original_said_on_inputs_written_by_hand() {
    let cases = recorded("heldout.json");
    assert!(cases.len() > 1000, "{}", cases.len());
    let report = replay(&cases, run);
    assert_eq!(report.failed, 0, "{report:?}");
}

#[test]
fn the_originals_findings_on_the_typescript_tree_are_recorded_for_every_check_that_has_some() {
    let checks: Vec<String> = recorded("cases.json")
        .iter()
        .filter(|c| c.op == "tree")
        .map(|c| text(get(&c.input, "check")))
        .collect();
    assert_eq!(checks, ["file-size", "repo-map", "wall-clock", "contracts"]);
}

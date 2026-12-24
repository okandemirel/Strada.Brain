//! Replays what `web-tree-sitter` gave on the grammars of the npm packages
//! (`rust/fixtures/sb-grammars/record-grammars.ts`) against the grammars compiled here.
//!
//! A tree is compared as one line a node: depth, field, kind id, kind, flags, offsets and points
//! in UTF-16 units. The fixture holds the digest of the lines, and the lines themselves for the
//! small hand-written inputs, so that a difference there names the node.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sb_grammars::{Aborted, CSHARP, TYPESCRIPT, parse};
use sb_js::json::{self, Value};
use sb_replay::{Case, Outcome, assert_replay, object};
use sha2::{Digest, Sha256};
use tree_sitter::{Language, Tree};
use tree_sitter_language::LanguageFn;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .expect("a string in the fixture")
        .to_string_lossy()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().expect("an array in the fixture")
}

fn loaded(name: &str) -> LanguageFn {
    match name {
        "csharp" => CSHARP,
        "typescript" => TYPESCRIPT,
        other => panic!("no grammar {other}"),
    }
}

fn hex(digest: impl AsRef<[u8]>) -> String {
    digest.as_ref().iter().fold(String::new(), |mut out, byte| {
        write!(out, "{byte:02x}").expect("writing to a string");
        out
    })
}

fn lines_of(tree: &Tree, keep: bool) -> Value {
    let mut hash = Sha256::new();
    let mut kept = Vec::new();
    let mut line = String::new();
    let mut nodes = 0u32;
    let mut depth = 0u32;
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        let flags = u8::from(node.is_named())
            | u8::from(node.is_missing()) << 1
            | u8::from(node.is_extra()) << 2
            | u8::from(node.is_error()) << 3
            | u8::from(node.has_error()) << 4;
        let kind = json::stringify(&Value::from(node.kind())).expect("a string has a JSON form");
        let (start, end) = (node.start_position(), node.end_position());
        line.clear();
        write!(
            line,
            "{depth} {} {} {} {flags} {} {} {}:{} {}:{}",
            cursor.field_name().unwrap_or("-"),
            node.kind_id(),
            kind,
            node.start_byte() / 2,
            node.end_byte() / 2,
            start.row,
            start.column / 2,
            end.row,
            end.column / 2,
        )
        .expect("writing to a string");
        nodes += 1;
        if keep {
            kept.push(Value::from(line.as_str()));
        }
        line.push('\n');
        hash.update(line.as_bytes());
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
            depth -= 1;
        }
    }
    let has_error = tree.root_node().has_error();
    let mut result: Vec<(&str, Value)> = vec![
        ("nodes", f64::from(nodes).into()),
        ("hasError", has_error.into()),
        ("sha256", hex(hash.finalize()).into()),
    ];
    if keep {
        result.push(("lines", Value::Array(kept)));
    }
    Value::Object(result.into_iter().collect())
}

fn tree(lang: &str, source: &[u16], keep: bool) -> Outcome {
    match parse(loaded(lang), source) {
        Ok(tree) => Outcome::ok(lines_of(&tree, keep)),
        Err(error) => Outcome::error(Aborted::NAME, error.to_string()),
    }
}

/// The input of a case: `[[text, times], ...]`.
fn source(parts: &Value) -> Vec<u16> {
    let mut source = Vec::new();
    for part in items(parts) {
        let [text, times] = items(part) else {
            panic!("a part is a text and a count");
        };
        let units = text.as_str().expect("a part's text").units();
        for _ in 0..times.as_number().expect("a part's count") as usize {
            source.extend_from_slice(units);
        }
    }
    source
}

fn grammar(name: &str) -> Value {
    let language = Language::from(loaded(name));
    let kinds = (0..language.node_kind_count() as u16)
        .map(|id| {
            Value::Array(vec![
                language
                    .node_kind_for_id(id)
                    .map_or(Value::Null, Value::from),
                language.node_kind_is_named(id).into(),
                language.node_kind_is_visible(id).into(),
            ])
        })
        .collect();
    let fields = (1..=language.field_count() as u16)
        .map(|id| {
            language
                .field_name_for_id(id)
                .map_or(Value::Null, Value::from)
        })
        .collect();
    object([
        ("abi", (language.abi_version() as f64).into()),
        ("states", (language.parse_state_count() as f64).into()),
        ("kinds", Value::Array(kinds)),
        ("fields", Value::Array(fields)),
    ])
}

/// The first state and symbol whose cell lies past the end of the parse table, by the counts in
/// the package's `parser.c`. The table has a column for each symbol and none for an alias, so an
/// alias of the last large state reads whatever the linker put after it.
fn past_the_table(name: &str) -> (u16, u16) {
    let path = match name {
        "csharp" => "node_modules/tree-sitter-c-sharp/src/parser.c",
        _ => "node_modules/tree-sitter-typescript/typescript/src/parser.c",
    };
    let parser =
        std::fs::read_to_string(repository().join(path)).expect("the package is installed");
    let count = |name: &str| {
        let define = format!("#define {name} ");
        parser
            .lines()
            .find_map(|line| line.strip_prefix(&define))
            .and_then(|value| value.parse::<u16>().ok())
            .expect("a count of the grammar")
    };
    (count("LARGE_STATE_COUNT") - 1, count("SYMBOL_COUNT"))
}

/// The parse table: for every state, where each symbol leads and which may come next.
fn transitions(name: &str) -> Value {
    let language = Language::from(loaded(name));
    let symbols = language.node_kind_count() as u16;
    let (last_large, columns) = past_the_table(name);
    let mut hash = Sha256::new();
    let mut line = String::new();
    for state in 0..language.parse_state_count() as u16 {
        line.clear();
        write!(line, "{state}:").expect("writing to a string");
        for symbol in 0..symbols {
            if state == last_large && symbol >= columns {
                line.push_str(" -");
            } else {
                write!(line, " {}", language.next_state(state, symbol))
                    .expect("writing to a string");
            }
        }
        line.push_str(" |");
        let next = language
            .lookahead_iterator(state)
            .expect("a state of the grammar");
        for symbol in next {
            write!(line, " {symbol}").expect("writing to a string");
        }
        line.push('\n');
        hash.update(line.as_bytes());
    }
    object([("sha256", hex(hash.finalize()).into())])
}

#[allow(unsafe_code)] // FFI: the character classes the scanners were compiled against.
fn ctype(name: &str) -> Value {
    unsafe extern "C" {
        safe fn sb_iswspace(c: i32) -> i32;
        safe fn sb_iswalpha(c: i32) -> i32;
        safe fn sb_iswdigit(c: i32) -> i32;
    }
    let holds = match name {
        "iswspace" => sb_iswspace,
        "iswalpha" => sb_iswalpha,
        "iswdigit" => sb_iswdigit,
        other => panic!("no class {other}"),
    };
    let mut ranges = Vec::new();
    let mut first = None;
    for c in 0..=0x11_0000 {
        let inside = c < 0x11_0000 && holds(c) != 0;
        match (inside, first) {
            (true, None) => first = Some(c),
            (false, Some(from)) => {
                ranges.push(Value::Array(vec![
                    f64::from(from).into(),
                    f64::from(c - 1).into(),
                ]));
                first = None;
            }
            _ => {}
        }
    }
    Value::Array(ranges)
}

/// The versions installed, which the build compiled from.
fn packages() -> Value {
    let version = |name: &str| {
        let path = repository().join(format!("node_modules/{name}/package.json"));
        let package = std::fs::read_to_string(&path).expect("the package is installed");
        let package = json::parse(&package).expect("a package.json");
        Value::from(text(package.get("version").expect("a version")))
    };
    object([
        ("web-tree-sitter", version("web-tree-sitter")),
        ("tree-sitter-c-sharp", version("tree-sitter-c-sharp")),
        ("tree-sitter-typescript", version("tree-sitter-typescript")),
    ])
}

fn run(case: &Case) -> Outcome {
    let input = || items(&case.input);
    match case.op.as_str() {
        "packages" => Outcome::ok(packages()),
        "language" => Outcome::ok(grammar(&text(&input()[0]))),
        "transitions" => Outcome::ok(transitions(&text(&input()[0]))),
        "ctype" => Outcome::ok(ctype(&text(&input()[0]))),
        "parse" => {
            let keep = matches!(&case.expect, Outcome::Ok(ok) if ok.get("lines").is_some());
            tree(&text(&input()[0]), &source(&input()[1]), keep)
        }
        "file" => {
            let path = text(&input()[0]);
            let Ok(content) = std::fs::read_to_string(repository().join(&path)) else {
                return Outcome::error("stale", format!("{path} is gone: record again"));
            };
            if hex(Sha256::digest(content.as_bytes())) != text(&input()[1]) {
                return Outcome::error("stale", format!("{path} changed: record again"));
            }
            let units: Vec<u16> = content.encode_utf16().collect();
            let lang = if path.ends_with(".cs") {
                "csharp"
            } else {
                "typescript"
            };
            tree(lang, &units, false)
        }
        other => Outcome::error("unknown", other),
    }
}

#[test]
fn the_compiled_grammars_give_the_trees_web_tree_sitter_gives() {
    let fixture = repository().join("rust/fixtures/sb-grammars/grammars.json");
    let report = assert_replay(&fixture, run);
    println!("{report}");
}

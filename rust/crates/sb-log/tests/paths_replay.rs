//! `runtime_paths` against `common/runtime-paths.ts` (`fixtures/sb-log/record-paths.ts`). One
//! test, in a binary of its own: the cases move the process between folders.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use common::{TempDir, args, check, fixture, list, utf8};
use sb_js::json::{Object, Value};
use sb_log::runtime_paths::{
    self, Env, Platform, RuntimePathOptions, RuntimePaths, resolve_dotenv_path,
    resolve_runtime_paths,
};
use sb_replay::{Case, Outcome};

fn replaced(value: &Value, from: &str, to: &str) -> Value {
    match value {
        Value::String(s) => s.to_string_lossy().replace(from, to).into(),
        Value::Array(items) => Value::Array(items.iter().map(|v| replaced(v, from, to)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), replaced(v, from, to)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn env(value: &Value) -> Env {
    value
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), utf8(v)))
        .collect()
}

fn platform(value: &Value) -> Platform {
    if utf8(value) == "win32" {
        Platform::Win32
    } else {
        Platform::Posix
    }
}

fn paths(p: RuntimePaths) -> Value {
    Value::Object(
        [
            ("installRoot", Value::from(p.install_root)),
            ("configRoot", p.config_root.into()),
            ("sourceCheckout", p.source_checkout.into()),
        ]
        .into_iter()
        .collect::<Object>(),
    )
}

fn optional(value: Option<&Value>) -> Option<String> {
    value.filter(|v| **v != Value::Null).map(utf8)
}

fn run(case: &Case, tree: &str) -> Outcome {
    let input = replaced(&case.input, "$T", tree);
    let case = Case {
        name: case.name.clone(),
        op: case.op.clone(),
        input,
        expect: case.expect.clone(),
    };
    let a = args(&case);
    let out = match case.op.as_str() {
        "tree" => Value::Null,
        "links" => {
            for link in a[0].as_array().unwrap() {
                let [path, target] = link.as_array().unwrap() else {
                    panic!("{link:?}");
                };
                let link = Path::new(tree).join(utf8(path));
                sb_log::node_fs::symlink(&utf8(target), link.to_str().unwrap()).unwrap();
            }
            Value::Null
        }
        "installRoot" => runtime_paths::resolve_install_root(&utf8(&a[0])).into(),
        "stradaHome" => runtime_paths::resolve_strada_home(
            &env(&a[0]),
            &utf8(&a[1]),
            &utf8(&a[2]),
            platform(&a[3]),
        )
        .into(),
        "launchCwd" => runtime_paths::resolve_launch_cwd(&env(&a[0]), &utf8(&a[1])).into(),
        "paths" => {
            let o = &a[0];
            let options = RuntimePathOptions {
                module_dir: optional(o.get("moduleDir")),
                cwd: optional(o.get("cwd")),
                env: Some(env(o.get("env").unwrap())),
                home_dir: optional(o.get("homeDir")),
                platform: o.get("platform").map(platform),
                install_root: optional(o.get("installRoot")),
                source_checkout: None,
            };
            list([
                paths(resolve_runtime_paths(&options)),
                resolve_dotenv_path(&options).into(),
            ])
        }
        "initialize" => {
            let back = std::env::current_dir().unwrap();
            std::env::set_current_dir(utf8(&a[3])).unwrap();
            let home = optional(a.get(2));
            let options = RuntimePathOptions {
                install_root: Some(utf8(&a[0])),
                source_checkout: a[1].as_bool(),
                env: Some(
                    home.into_iter()
                        .map(|h| ("STRADA_HOME".to_owned(), h))
                        .collect(),
                ),
                home_dir: Some("/Users/tester".to_owned()),
                ..RuntimePathOptions::default()
            };
            let result = runtime_paths::initialize_runtime_environment(&options);
            let now = runtime_paths::safe_current_working_directory("/");
            std::env::set_current_dir(back).unwrap();
            match result {
                Ok(p) => list([paths(p), now.into()]),
                Err(e) => Value::Object([("error", e.to_string())].into_iter().collect()),
            }
        }
        other => panic!("unknown op {other}"),
    };
    let out = replaced(&out, tree, "$T");
    Outcome::Ok(if cfg!(windows) { folded(&out) } else { out })
}

/// The recording is of a system that joins with `/` and has no drives: on Windows, where
/// `path.join` writes `\` and `path.resolve` adds the drive the process stands on, both sides are
/// compared without the two. Which folder is named is what these cases hold there; how
/// `node:path` writes it is `sb_js`'s own recordings' matter.
fn folded(value: &Value) -> Value {
    let cwd = std::env::current_dir().unwrap();
    let drive: String = cwd.to_string_lossy().chars().take(2).collect();
    let value = replaced(value, "\\", "/");
    replaced(&value, &format!("{drive}/"), "/")
}

fn build(tree: &str, entries: &Value) {
    for entry in entries.as_array().unwrap() {
        let [path, content] = entry.as_array().unwrap() else {
            panic!("{entry:?}");
        };
        // `nul` is a device to Windows, not a folder's name; its case is left out there.
        if cfg!(windows) && utf8(path).starts_with("nul/") {
            continue;
        }
        let full = Path::new(tree).join(utf8(path));
        match content.as_str() {
            None => std::fs::create_dir_all(full).unwrap(),
            Some(text) => {
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(full, text.to_string_lossy()).unwrap();
            }
        }
    }
}

/// Windows' `chdir` says `ENOENT` of a file, its current folder keeps the link it was entered
/// by, it says `ENOENT` of a name that is too long, and `nul` names a device there. Listed in `sb-proc/RECORD-W10-WIN1.md`.
const ANSWERS_BY_THE_SYSTEM: [&str; 6] = [
    "install root from nul/a/b",
    "a checkout that is a file",
    "a home at 9",
    "a home at 10",
    "a home at 11",
    "a home at 12",
];

#[test]
fn resolves_what_the_original_resolves() {
    let dir = TempDir::new("tree");
    let tree = dir.path().to_string_lossy().into_owned();

    let mut cases = sb_replay::load(&fixture("sb-log", "paths.json")).unwrap();
    assert_eq!(cases.len(), 416);
    build(&tree, &args(&cases[0])[0]);
    // Where the recording stood.
    std::env::set_current_dir(Path::new(&tree).join("process/cwd")).unwrap();
    if cfg!(windows) {
        cases.retain(|case| !ANSWERS_BY_THE_SYSTEM.contains(&case.name.as_str()));
        for case in &mut cases {
            if let Outcome::Ok(expect) = &case.expect {
                case.expect = Outcome::Ok(folded(expect));
            }
        }
    }
    check(&cases, |case| run(case, &tree));
}

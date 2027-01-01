//! What the tests of the pipeline and the sync command share: trees on disk, the fake git of
//! `fixtures/sb-codeintel/W3-CI2/fake.ts`, and small readers of recorded values.

#![allow(clippy::unwrap_used, dead_code)]

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use sb_js::json::Value;
use sb_js::jsre::{RegExp, try_replace};
use sb_replay::{TempDir, to_number};

pub const TABLES: [&str; 5] = [
    "framework_snapshots",
    "framework_metadata",
    "framework_source_metadata",
    "framework_live_source",
    "framework_project_source",
];

const GIT: &str = r#"#!/bin/sh
if [ -f "$FAKE_GIT_REPOS/hook" ]; then . "$FAKE_GIT_REPOS/hook"; fi
if [ "$1" = "-C" ]; then cd "$2" || exit 128; shift 2; fi
case "$1" in
  rev-parse) if [ -f .githash ]; then cat .githash; exit 0; fi; echo "fatal: not a git repository" >&2; exit 128;;
  clone) name=$(basename "$6" .git 2>/dev/null); name=$(basename "$5" .git); src="$FAKE_GIT_REPOS/$name"
    if [ -d "$src" ]; then mkdir -p "$6" && cp -R "$src"/. "$6"/; exit 0; fi
    echo "fatal: unable to access '$5': offline ($GIT_ALLOW_PROTOCOL)" >&2; exit 128;;
esac
exit 1
"#;

/// Puts the fake git first on `PATH`. Its folder lives as long as the answer.
pub fn fake_git() -> TempDir {
    let bin = TempDir::new().unwrap();
    let git = bin.join("git");
    std::fs::write(&git, GIT).unwrap();
    sb_log::node_fs::set_mode(&git, 0o755).unwrap();
    let path = format!(
        "{}:{}",
        bin.path(),
        std::env::var("PATH").unwrap_or_default()
    );
    // SAFETY: the callers are test binaries with one test, before any other thread.
    #[allow(unsafe_code, clippy::disallowed_methods)]
    unsafe {
        std::env::set_var("PATH", path);
    }
    bin
}

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-codeintel/W3-CI2")
}

pub fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}

pub fn optional(v: &Value) -> Option<String> {
    v.as_str().map(|t| t.to_string_lossy())
}

pub fn array(v: &Value) -> &[Value] {
    match v {
        Value::Array(items) => items,
        _ => panic!("not an array: {v:?}"),
    }
}

pub fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

pub fn replace_all(input: &str, pattern: &str, with: &str) -> String {
    let mut re = RegExp::from_str(pattern, "g").unwrap();
    let units: Vec<u16> = input.encode_utf16().collect();
    let with: Vec<u16> = with.encode_utf16().collect();
    let replaced = try_replace(&units, &mut re, &with);
    String::from_utf16_lossy(&replaced.unwrap())
}

/// The bytes of a recorded file: `hex:` ones, a text and many `é` (`*count*`), or its text.
fn bytes(content: &str) -> Vec<u8> {
    if let Some((count, head)) = content.strip_prefix('*').and_then(|c| c.split_once('*'))
        && let Ok(count) = count.parse()
    {
        return (head.to_owned() + &"é".repeat(count)).into_bytes();
    }
    let Some(hex) = content.strip_prefix("hex:") else {
        return content.as_bytes().to_vec();
    };
    hex.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

/// One file of a recorded tree: a link (`->`), what [`bytes`] reads.
pub fn write_one(root: &str, path: &str, content: &str) {
    let full = PathBuf::from(format!("{root}/{path}"));
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    match content.strip_prefix("->") {
        Some(target) => sb_log::node_fs::symlink(target, full.to_str().unwrap()).unwrap(),
        None => std::fs::write(&full, bytes(content)).unwrap(),
    }
}

pub fn write_tree(root: &str, files: &Value) {
    let Value::Object(files) = files else {
        panic!("no files");
    };
    for (path, content) in files.iter() {
        write_one(root, &path.to_string_lossy(), &text(content));
    }
}

/// Whether a world is answered by the `/bin/sh` fake git: a commit of a `.githash` file, or a
/// clone. Windows runs no such script, and a real git would go to the network.
fn needs_fake_git(case: &sb_replay::Case) -> bool {
    let input = sb_js::json::stringify(&case.input).unwrap();
    [
        ".githash",
        "\"repos/",
        "\"gitFallback\":true",
        "\"gitFallbackEnabled\":true",
    ]
    .iter()
    .any(|mark| input.contains(mark))
}

/// `odd TypeScript` has classes in folders named outside ASCII, which NTFS does not list by
/// their bytes as the recorded walk did. The classes come in that order, and the content hash
/// is over them: on Windows that case is compared with both left out.
fn in_any_order(value: &Value) -> Value {
    match value {
        Value::String(s) => {
            let s = s.to_string_lossy();
            if s.chars().count() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()) {
                Value::from("a content hash")
            } else if s.starts_with("## ") {
                let mut lines: Vec<&str> = s.split('\n').collect();
                lines.sort_unstable();
                Value::from(lines.join("\n").as_str())
            } else if s.starts_with("{\"packageId\"") {
                in_any_order(&sb_js::json::parse(&s).unwrap())
            } else {
                value.clone()
            }
        }
        Value::Array(items) => Value::Array(items.iter().map(in_any_order).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::Array(classes) if k.to_string_lossy() == "classes" => {
                            let mut classes = classes.clone();
                            classes.sort_by_cached_key(|c| sb_js::json::stringify(c).unwrap());
                            Value::Array(classes)
                        }
                        other => in_any_order(other),
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// What the recording says as Windows words it: `realpath` below a file is `ENOTDIR` on Linux
/// and `ENOENT` from libuv there.
fn as_windows_errors(value: &Value) -> Value {
    const LINUX: &str = "ENOTDIR: not a directory, realpath";
    match value {
        // Any other text is kept as it is: a lone surrogate would not live through the copy.
        Value::String(s) if s.to_string_lossy().contains(LINUX) => Value::from(
            s.to_string_lossy()
                .replace(LINUX, "ENOENT: no such file or directory, realpath")
                .as_str(),
        ),
        // The logged name is `path.relative`'s, with the separator of the system.
        Value::String(s) if s.to_string_lossy().starts_with("Skipping ") => {
            let line = s.to_string_lossy();
            let (name, why) = line.split_once(": ").unwrap_or((&line, ""));
            Value::from(format!("{}: {why}", name.replace('/', "\\")).as_str())
        }
        Value::Array(items) => Value::Array(items.iter().map(as_windows_errors).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), as_windows_errors(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// `assert_replay`, less the worlds of the fake git on Windows.
pub fn replay_worlds(
    path: &std::path::Path,
    run: impl FnMut(&sb_replay::Case) -> sb_replay::Outcome,
) {
    let mut cases = sb_replay::load_here(path).unwrap();
    assert!(!cases.is_empty(), "{}: no cases", path.display());
    if cfg!(windows) {
        cases.retain(|case| !needs_fake_git(case));
        for case in &mut cases {
            if let sb_replay::Outcome::Ok(expected) = &mut case.expect {
                *expected = as_windows_errors(expected);
                if case.name == "odd TypeScript" {
                    *expected = in_any_order(expected);
                }
            }
        }
    }
    let mut run = run;
    let report = sb_replay::replay(&cases, |case| match run(case) {
        sb_replay::Outcome::Ok(seen) if cfg!(windows) && case.name == "odd TypeScript" => {
            sb_replay::Outcome::Ok(in_any_order(&seen))
        }
        seen => seen,
    });
    assert!(report.failed == 0, "{}: {report}", path.display());
}

/// The disk steps both recorders take; `false` for any other step.
pub fn disk(root: &str, op: &str, a: &[Value]) -> bool {
    match op {
        "write" => write_one(root, &text(&a[0]), &text(&a[1])),
        "remove" => {
            let full = PathBuf::from(format!("{root}/{}", text(&a[0])));
            if full.is_dir() {
                std::fs::remove_dir_all(full).unwrap();
            } else if full.exists() {
                std::fs::remove_file(full).unwrap();
            }
        }
        "age" => {
            let then = SystemTime::now() - Duration::from_millis(to_number(&a[1]) as u64);
            std::fs::File::open(format!("{root}/{}", text(&a[0])))
                .unwrap()
                .set_modified(then)
                .unwrap();
        }
        _ => return false,
    }
    true
}

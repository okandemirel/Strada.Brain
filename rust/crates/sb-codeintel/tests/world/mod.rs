//! What the tests of the pipeline and the sync command share: trees on disk, the fake git of
//! `fixtures/sb-codeintel/W3-CI2/fake.ts`, and small readers of recorded values.

#![allow(clippy::unwrap_used, dead_code)]

use std::os::unix::fs::PermissionsExt;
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
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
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
        Some(target) => std::os::unix::fs::symlink(target, &full).unwrap(),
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

//! `sb_js::dir` against `readdir` (`fixtures/sb-js/record-dir.ts`), over the same tree.

#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::Path;

#[cfg(unix)]
use sb_js::dir::{Kind, read_dir_recursive, read_dir_sorted};
#[cfg(unix)]
use sb_js::json::Value;
#[cfg(unix)]
use sb_replay::{Case, Outcome, TempDir, assert_replay, load};

#[cfg(unix)]
fn texts(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string_lossy()))
        .collect()
}

#[cfg(unix)]
fn link(to: &str, at: &Path) {
    std::os::unix::fs::symlink(to, at).unwrap_or_else(|e| panic!("link {to}: {e}"));
}

#[cfg(unix)]
fn build(root: &Path, case: &Case) {
    let args = case.input.as_array().unwrap_or_default();
    let fail = |e: std::io::Error| panic!("building the tree: {e}");
    for file in texts(args.first()) {
        let path = root.join(&file);
        fs::create_dir_all(path.parent().unwrap_or(root)).unwrap_or_else(fail);
        fs::write(path, "").unwrap_or_else(fail);
    }
    for dir in texts(args.get(1)) {
        fs::create_dir_all(root.join(dir)).unwrap_or_else(fail);
    }
    for pair in args.get(2).and_then(Value::as_array).unwrap_or_default() {
        if let [to, at] = texts(Some(pair)).as_slice() {
            link(to, &root.join(at));
        }
    }
}

#[cfg(unix)]
fn kind(kind: Kind) -> &'static str {
    match kind {
        Kind::Directory => "dir",
        Kind::Symlink => "link",
        Kind::File => "file",
        Kind::Other => "other",
    }
}

#[cfg(unix)]
fn pair(name: String, what: Kind) -> Value {
    Value::Array(vec![name.into(), kind(what).into()])
}

/// The names are not ones a file system would fold, but links need a system that has them.
#[cfg(unix)]
#[test]
fn lists_as_node_lists() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/dir.json");
    let temp = TempDir::new().unwrap_or_else(|e| panic!("{e}"));
    let root = std::path::PathBuf::from(temp.path());
    let root = root.as_path();
    let cases = load(&fixture).unwrap_or_else(|e| panic!("{e}"));
    let tree = cases.iter().find(|c| c.op == "tree");
    build(root, tree.unwrap_or_else(|| panic!("no tree")));
    let names = |dir: &Path| -> Vec<String> {
        read_dir_recursive(dir)
            .unwrap_or_else(|e| panic!("{e}"))
            .into_iter()
            .map(|f| f.relative.to_string_lossy().into_owned())
            .collect()
    };
    let report = assert_replay(&fixture, |case| {
        let dir = root.join(
            texts(Some(&case.input))
                .first()
                .cloned()
                .unwrap_or_default(),
        );
        let out = match case.op.as_str() {
            "tree" => return Outcome::Ok(true.into()),
            "sorted" => read_dir_sorted(&dir)
                .unwrap_or_else(|e| panic!("{e}"))
                .into_iter()
                .map(|e| pair(e.name, e.kind))
                .collect(),
            "recursive" => names(&dir).into_iter().map(Value::from).collect(),
            "typed" => read_dir_recursive(&dir)
                .unwrap_or_else(|e| panic!("{e}"))
                .into_iter()
                .map(|f| pair(f.relative.to_string_lossy().into_owned(), f.entry.kind))
                .collect(),
            "loop" => names(&dir).into_iter().take(4).map(Value::from).collect(),
            op => return Outcome::error("unknown", op),
        };
        Outcome::Ok(Value::Array(out))
    });
    assert_eq!(report.total, 21);
}

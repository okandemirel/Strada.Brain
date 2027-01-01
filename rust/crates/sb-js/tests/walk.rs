//! `sb_js::glob::glob` against `glob` (`fixtures/sb-js/record-walk.ts`), over the same trees.
//!
//! The walk's answers are the system's own (whether case matters, on the disk and by default in
//! `glob`), so there is one recording for Linux (`walk-linux.json`) and one for macOS
//! (`walk.json`).

// Only Linux and macOS have a recording, so the whole walk and its helpers are Unix only.
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::{Path, PathBuf};

#[cfg(unix)]
use sb_js::glob::{Glob, Ignore, Platform, glob};
#[cfg(unix)]
use sb_js::json::Value;
#[cfg(unix)]
use sb_replay::{Case, Outcome, TempDir, assert_replay, load};

// Only Linux and macOS have a recording: the walk's answers are the system's own.
#[cfg(unix)]
fn texts(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(one)) => vec![one.to_string_lossy()],
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string_lossy()))
            .collect(),
        _ => Vec::new(),
    }
}

// Only Linux and macOS have a recording: the walk's answers are the system's own.
#[cfg(unix)]
/// The tree a case walks, by the name it gives after its four fixed arguments.
fn tree_of(base: &str, name: Option<&Value>) -> String {
    let name = texts(name).concat();
    let name = if name.is_empty() { "tree" } else { &name };
    format!("{base}/{name}")
}

// Only Linux and macOS have a recording: the walk's answers are the system's own.
#[cfg(unix)]
fn build(root: &Path, case: &Case) {
    let args = case.input.as_array().unwrap_or_default();
    let fail = |e: std::io::Error| panic!("building the tree: {e}");
    fs::create_dir_all(root).unwrap_or_else(fail);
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
            std::os::unix::fs::symlink(to, root.join(at)).unwrap_or_else(fail);
        }
    }
}

// Only Linux and macOS have a recording: the walk's answers are the system's own.
#[cfg(unix)]
fn run(base: &str, case: &Case) -> Outcome {
    let args = case.input.as_array().unwrap_or_default();
    let root = &tree_of(base, args.get(4));
    let real = |s: String| s.replace("<root>", root);
    let patterns: Vec<String> = texts(args.first()).into_iter().map(real).collect();
    let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
    let cwd = texts(args.get(1)).concat();
    let cwd = if cwd.is_empty() {
        PathBuf::from(root)
    } else {
        Path::new(root).join(cwd)
    };
    let set = args.get(2).cloned().unwrap_or_default();
    let flag = |key: &str| set.get(key).and_then(Value::as_bool) == Some(true);
    let ignored: Vec<String> = texts(set.get("ignore")).into_iter().map(real).collect();
    let ignored: Vec<&str> = ignored.iter().map(String::as_str).collect();
    // `globInsideProject`: what `path.relative` puts above the directory is left out.
    let inside = cwd.to_string_lossy().into_owned();
    let outside = move |path: &str| {
        let below = path
            .strip_prefix(inside.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        !below
    };
    let mut options = Glob::new(&cwd);
    options.absolute = flag("absolute");
    options.nodir = flag("nodir");
    options.max_depth = set
        .get("maxDepth")
        .and_then(Value::as_number)
        .map(|d| d as usize);
    if texts(set.get("platform")).concat() == "linux" {
        options.platform = Platform::Linux;
    }
    options.ignore = match set.get("ignore") {
        Some(Value::Array(_)) => Ignore::Patterns(&ignored),
        Some(Value::String(_)) => Ignore::Paths(&outside),
        _ => Ignore::Nothing,
    };
    match glob(&patterns, &options) {
        Ok(found) => Outcome::Ok(Value::Array(
            found
                .into_iter()
                .map(|p| Value::from(p.replace(root, "<root>").replace(base, "<base>")))
                .collect(),
        )),
        Err(error) => Outcome::error("TypeError", error.message),
    }
}

// Only Linux and macOS have a recording: the walk's answers are the system's own.
#[cfg(unix)]
#[test]
fn walks_as_glob_walks() {
    let recording = if cfg!(target_os = "linux") {
        "walk-linux.json"
    } else {
        "walk.json"
    };
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-js")
        .join(recording);
    let temp = TempDir::new().unwrap_or_else(|e| panic!("{e}"));
    let base = temp.path();
    let cases = load(&fixture).unwrap_or_else(|e| panic!("{e}"));
    let trees: Vec<&Case> = cases.iter().filter(|c| c.op == "tree").collect();
    assert_eq!(trees.len(), 3);
    for tree in trees {
        let args = tree.input.as_array().unwrap_or_default();
        build(Path::new(&tree_of(&base, args.get(3))), tree);
    }
    if std::env::var_os("SB_SHOW").is_some() {
        let mut shown = 0;
        for case in cases.iter().filter(|c| c.op == "glob") {
            let got = run(&base, case);
            if got != case.expect && shown < 8 {
                shown += 1;
                let input = sb_js::json::stringify(&case.input).unwrap_or_default();
                eprintln!(
                    "{}\n  in {input}\n  want {:?}\n  got {got:?}",
                    case.name, case.expect
                );
            }
        }
    }
    let report = assert_replay(&fixture, |case| match case.op.as_str() {
        "tree" => Outcome::Ok(true.into()),
        "glob" => run(&base, case),
        op => Outcome::error("unknown", op),
    });
    assert!(report.total > 2280, "{}", report.total);
}

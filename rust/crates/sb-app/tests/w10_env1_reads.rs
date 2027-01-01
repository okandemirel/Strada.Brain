//! A product crate takes an environment value from `sb_log::runtime_paths` or from the map it is
//! handed, so that a `.env` value reaches it. The files listed here are the ones that may ask
//! `std::env`, each for the reason given.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

/// Crates that are no part of the program: replay, test support and a spike.
const NOT_PRODUCT: [&str; 3] = ["sb-replay", "sb-testkit", "sb-spike"];

/// `path under rust/crates`, and why it asks `std::env` itself.
const ALLOWED: &[(&str, &str)] = &[
    (
        "sb-log/src/runtime_paths.rs",
        "the lookups every other reader uses",
    ),
    (
        "sb-app/src/main.rs",
        "the launcher's choice of engine and Node, made before `config.ts` runs",
    ),
    (
        "sb-app/src/index/mod.rs",
        "the launcher's part of `strada`: its Node is asked for before `.env` is read",
    ),
    ("sb-launcher/src/strada.rs", "the launcher loads no `.env`"),
    (
        "sb-js/src/path/win32.rs",
        "the `=C:` drive folder, a name the `.env` parser cannot produce",
    ),
    (
        "sb-js/src/date/system.rs",
        "`TZ`, below `sb-log`: a `.env` value is told to it by `set_process_tz`",
    ),
];

/// Files that start a child and give it the process's own environment on purpose. Every other
/// file that starts one hands it `apply_env` or a map of its own (`env_clear`).
const UNCHANGED_CHILDREN: &[(&str, &str)] = &[
    (
        "sb-door/src/lib.rs",
        "hands the command to Node, which loads the `.env` itself",
    ),
    (
        "sb-app/src/index/mod.rs",
        "the launcher's part of `strada`: its Node is asked for before `.env` is read",
    ),
    ("sb-launcher/src/strada.rs", "the launcher loads no `.env`"),
    (
        "sb-launcher/src/scripts/source_launcher/context.rs",
        "the launcher loads no `.env`",
    ),
    (
        "sb-backup/src/restore/cli.rs",
        "`scripts/restore.mjs` loads no `.env`",
    ),
];

/// Scripts of the repository: they load no `.env`.
const SCRIPTS: &str = "sb-devtools";

/// The files under `dir` that are compiled into the program: not `tests` folders or `test`
/// files.
fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !name.starts_with("tests") {
                sources(&path, found);
            }
        } else if name.ends_with(".rs") && !name.starts_with("test") && !name.ends_with("tests.rs")
        {
            found.push(path);
        }
    }
}

/// The lines that are no comment, without the pattern `sb-devtools` writes to find these calls.
fn code(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim_start)
        .filter(|line| !line.starts_with("//") && !line.starts_with("const RUST_READ_PATTERN"))
}

/// Whether the text asks `std::env` for a variable or all of them.
fn asks(text: &str) -> bool {
    code(text).any(|line| {
        line.contains("env::var") || (line.starts_with("use std::env::{") && line.contains("var"))
    })
}

/// Whether the text starts a child without giving it an environment, itself or through a library
/// that takes none.
fn starts_bare(text: &str) -> bool {
    if code(text).any(|line| line.contains("PlaywrightServer::launch(")) {
        return true;
    }
    code(text).any(|line| line.contains("Command::new("))
        && !code(text).any(|line| {
            line.contains("apply_env(") || line.contains("env_clear(") || line.contains("env_vars(")
        })
}

#[test]
fn product_crates_read_the_environment_through_the_shared_lookups() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut wrong = Vec::new();
    let mut read = 0;
    for entry in std::fs::read_dir(crates).unwrap() {
        let dir = entry.unwrap().path();
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        if NOT_PRODUCT.contains(&name.as_str()) || !dir.join("src").is_dir() {
            continue;
        }
        let mut files = Vec::new();
        sources(&dir.join("src"), &mut files);
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let short = file
                .strip_prefix(crates)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let listed = |list: &[(&str, &str)]| list.iter().any(|(path, _)| *path == short);
            if asks(&text) {
                read += 1;
                if !listed(ALLOWED) {
                    wrong.push(format!("{short} asks std::env"));
                }
            }
            if name != SCRIPTS && starts_bare(&text) && !listed(UNCHANGED_CHILDREN) {
                wrong.push(format!("{short} starts a child without apply_env"));
            }
        }
    }
    assert!(read > 2, "the scan found almost nothing");
    wrong.sort();
    assert!(
        wrong.is_empty(),
        "take the environment from sb_log::runtime_paths, or list the file with a reason: {wrong:?}"
    );
}

#[test]
fn the_scan_sees_each_way_of_asking() {
    for text in [
        "let a = std::env::var(\"X\");",
        "env::var_os(name)",
        "std::env::vars_os().collect()",
        ".filter_map(std::env::var_os)",
        "use std::env::{self, var};",
    ] {
        assert!(asks(text), "{text}");
    }
    for text in ["// std::env::var", "let dir = std::env::temp_dir();"] {
        assert!(!asks(text), "{text}");
    }
    assert!(starts_bare("Command::new(\"git\")"));
    assert!(starts_bare(
        "PlaywrightServer::launch()\napply_env(&mut c);"
    ));
    assert!(!starts_bare("Command::new(\"git\");\napply_env(&mut c);"));
}

/// Node reads these while it starts, before any `.env` is loaded, so their readers ask for the
/// startup value. The replay cannot tell them apart from here, so this reads the lines.
#[test]
fn what_node_reads_at_start_is_asked_as_it_was_at_start() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let text = |file: &str| std::fs::read_to_string(crates.join(file)).unwrap();
    for file in [
        "sb-net/src/net/connect.rs",
        "sb-channels/src/channels/telegram/client.rs",
        "sb-channels/src/channels/slack/bolt/tls.rs",
    ] {
        assert!(
            text(file).contains("startup_env_var_os(\"NODE_EXTRA_CA_CERTS\")"),
            "{file}"
        );
    }
    let proxy = text("sb-net/src/common/env_proxy.rs");
    let dispatcher = proxy
        .split_once("fn global_dispatcher")
        .and_then(|(_, after)| after.split_once("\n}\n"))
        .unwrap()
        .0;
    assert!(dispatcher.contains("startup_env_var_os"), "{dispatcher}");
}

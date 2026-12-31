//! A product crate takes an environment value from `sb_log::runtime_paths` or from the map it is
//! handed, so that a `.env` value reaches it. The files listed here are the ones that may ask
//! `std::env`, each for the reason given.

use std::path::{Path, PathBuf};

/// Crates that are no part of the program: replay, test support and a spike.
const NOT_PRODUCT: [&str; 3] = ["sb-replay", "sb-testkit", "sb-spike"];

/// `path under rust/crates`, and why it asks the process itself.
const ALLOWED: &[(&str, &str)] = &[
    // The definition of the lookups themselves.
    (
        "sb-log/src/runtime_paths.rs",
        "the lookups every other reader uses",
    ),
    (
        "sb-app/src/environment.rs",
        "writes the `.env` into the process environment, comparing with what is there",
    ),
    // Read before the original has loaded any `.env`, or by a program that never does.
    (
        "sb-app/src/main.rs",
        "the launcher's choice of engine and Node, made before `config.ts` runs",
    ),
    ("sb-launcher/src/strada.rs", "the launcher loads no `.env`"),
    (
        "sb-backup/src/restore/cli.rs",
        "`scripts/restore.mjs` loads no `.env`",
    ),
    // Not an environment variable a `.env` can set.
    (
        "sb-js/src/path/win32.rs",
        "the `=C:` drive folder, a name the `.env` parser cannot produce",
    ),
    (
        "sb-log/src/node_process.rs",
        "`os.hostname()`, which `process.env` does not change",
    ),
    // Below `sb-log`: it sees the `.env` once `environment::adopt` has written it.
    ("sb-js/src/date/system.rs", "`TZ`, below `sb-log`"),
    // Copies of the whole environment, for a child process or a store of its own. They are made
    // after `environment::adopt`, which puts the `.env` in the process environment.
    (
        "sb-channels/src/channels/slack/app/lifecycle.rs",
        "the whole environment",
    ),
    (
        "sb-codeintel/src/intelligence/framework/framework_sync_pipeline.rs",
        "the whole environment, for git",
    ),
    (
        "sb-extensions/src/env.rs",
        "the whole environment, for the skills",
    ),
    (
        "sb-nodehost/src/mcp/mcp_client/mod.rs",
        "the whole environment, for an MCP server",
    ),
    (
        "sb-proc/src/host/system.rs",
        "the whole environment, for a child",
    ),
    (
        "sb-providers/src/common/cli_process.rs",
        "the whole environment, for a provider CLI",
    ),
    (
        "sb-unity/src/assets_local/machine.rs",
        "the whole environment, for a model process",
    ),
    (
        "sb-verify/src/agents/write_judge.rs",
        "the whole environment, for git",
    ),
    (
        "sb-workspace/src/agents/multi/lease_head_log.rs",
        "the whole environment, for git",
    ),
    (
        "sb-workspace/src/agents/multi/workspace_lease_manager/replay.rs",
        "the whole environment, for git",
    ),
];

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

/// Whether the text asks `std::env` for a variable or all of them.
fn asks(text: &str) -> bool {
    text.lines()
        .map(str::trim_start)
        // Comments, and the pattern `sb-devtools` writes to find these very calls.
        .filter(|line| !line.starts_with("//") && !line.starts_with("const RUST_READ_PATTERN"))
        .any(|line| {
            line.contains("env::var")
                || (line.starts_with("use std::env::{") && line.contains("var"))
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
            if !asks(&text) {
                continue;
            }
            read += 1;
            let short = file
                .strip_prefix(crates)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if !ALLOWED.iter().any(|(path, _)| *path == short) {
                wrong.push(short);
            }
        }
    }
    assert!(read > 5, "the scan found almost nothing");
    wrong.sort();
    assert!(
        wrong.is_empty(),
        "these ask std::env; use sb_log::runtime_paths::env_var, or list them with a reason: {wrong:?}"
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
}

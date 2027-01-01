//! An install of Strada.MCP that does what a scenario says.

#![allow(dead_code, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use sb_js::json::{Value, stringify};

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Strada.MCP's stand-in at `package`, playing `mcp`.
pub fn install(package: &str, mcp: &Value, root: &str) {
    copy(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-nodehost/strada-mcp"),
        Path::new(package),
    );
    let write = |file: &str, text: &str| fs::write(format!("{package}/{file}"), text).unwrap();
    fs::rename(format!("{package}/lib"), format!("{package}/dist")).unwrap();
    write(
        "scenario.json",
        // `root` stands inside a JSON string.
        &stringify(mcp)
            .unwrap()
            .replace("<root>", &root.replace('\\', "\\\\")),
    );
    write("trace", "");
    write(
        "package.json",
        r#"{"name":"strada-mcp","type":"module","version":"9.0.0"}"#,
    );
    let without = mcp.as_object().and_then(|m| m.get("without"));
    for file in without.and_then(Value::as_array).unwrap_or_default() {
        let file = file.as_str().unwrap().to_string_lossy();
        fs::remove_file(format!("{package}/{file}")).unwrap();
    }
}

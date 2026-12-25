//! What the ports of the framework tests share: snapshots, a store on disk and trees.

#![allow(clippy::unwrap_used, dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;

use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_sqlite::Db;

/// 2026-01-01T00:00:00Z.
pub const EPOCH_2026: f64 = 1_767_225_600_000.0;

pub fn js(text: &str) -> JsString {
    text.into()
}

pub fn list(items: &[&str]) -> Vec<JsString> {
    items.iter().map(|t| js(t)).collect()
}

pub fn name_map(entries: &[(&str, &[&str])]) -> NameMap {
    entries.iter().map(|(k, v)| (js(k), list(v))).collect()
}

pub fn class(name: &str, namespace: &str, base_types: &[&str], is_abstract: bool) -> ClassInfo {
    ClassInfo {
        name: js(name),
        namespace: js(namespace),
        base_types: list(base_types),
        is_abstract,
    }
}

pub fn interface(name: &str, namespace: &str, methods: &[&str]) -> InterfaceInfo {
    InterfaceInfo {
        name: js(name),
        namespace: js(namespace),
        methods: list(methods),
    }
}

/// An empty local C# Core snapshot, version 1.0.0.
pub fn empty_snapshot() -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        package_id: "core".to_owned(),
        package_name: js("Strada.Core"),
        version: Value::from("1.0.0"),
        git_hash: Value::Null,
        namespaces: Vec::new(),
        base_classes: Vec::new(),
        attributes: Vec::new(),
        interfaces: Vec::new(),
        enums: Vec::new(),
        classes: Vec::new(),
        structs: Vec::new(),
        exported_functions: Vec::new(),
        tools: Vec::new(),
        resources: Vec::new(),
        prompts: Vec::new(),
        extracted_at: EPOCH_2026,
        source_path: "/tmp/core".to_owned(),
        source_origin: "local".to_owned(),
        source_language: "csharp".to_owned(),
        file_count: 0.0,
    }
}

/// A store in a folder that lives as long as the answer. Call inside `sb_rt::run`.
pub fn temp_store() -> (Rc<FrameworkKnowledgeStore>, TempDir) {
    let dir = TempDir::new().unwrap();
    let store = open_store(&dir.join("fw.db").to_string());
    (store, dir)
}

pub fn open_store(path: &str) -> Rc<FrameworkKnowledgeStore> {
    let store = FrameworkKnowledgeStore::new(Db::spawn().unwrap(), path).unwrap();
    store.initialize().unwrap();
    Rc::new(store)
}

pub fn run(body: impl Future<Output = ()> + 'static) {
    sb_rt::run(body).unwrap();
}

pub fn real_root(dir: &TempDir) -> String {
    std::fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

pub fn write(path: &str, content: &str) {
    let path = std::path::Path::new(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Puts a script named `git` first on `PATH`. The answer holds its folder: keep it in a
/// static that is set once, before the test does anything else.
pub fn install_git(script: &str) -> TempDir {
    let bin = TempDir::new().unwrap();
    let git = bin.join("git");
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.path(),
        std::env::var("PATH").unwrap_or_default()
    );
    // SAFETY: every test of the binary waits here, through one `OnceLock`, before it reads
    // the environment.
    #[allow(unsafe_code, clippy::disallowed_methods)]
    unsafe {
        std::env::set_var("PATH", path);
    }
    bin
}

/// A git that finds no repository and reaches no network.
pub const NO_GIT: &str = "#!/bin/sh\nexit 128\n";

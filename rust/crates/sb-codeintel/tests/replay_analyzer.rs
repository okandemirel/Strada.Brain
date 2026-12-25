//! The project analysis against cases recorded from the original
//! (`fixtures/sb-codeintel/W3-CI2/analyzer.ts`). One test: the process has one logger and one
//! schema provider.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;
use std::rc::Rc;

use common::{b, j, s};
use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_schema_provider::initialize_framework_schema_provider;
use sb_codeintel::intelligence::framework::framework_types::FrameworkApiSnapshot;
use sb_codeintel::intelligence::strada_analyzer::{StradaAnalyzer, format_analysis};
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_log::{create_logger, get_logger};
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_sqlite::Db;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-codeintel/W3-CI2/analyzer.json")
}

fn list<T>(items: &[T], each: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(each).collect())
}

fn num(n: f64) -> Value {
    Value::from(n)
}

fn texts(items: &[String]) -> Value {
    list(items, |t| s(t))
}

fn analysis_value(a: &StradaProjectAnalysis) -> Value {
    object([
        (
            "modules",
            list(&a.modules, |m| {
                object([
                    ("name", s(&m.name)),
                    ("className", s(&m.class_name)),
                    ("filePath", s(&m.file_path)),
                    ("namespace", s(&m.namespace)),
                    ("systems", texts(&m.systems)),
                    ("services", texts(&m.services)),
                    ("dependencies", texts(&m.dependencies)),
                    ("lineNumber", num(m.line_number)),
                ])
            }),
        ),
        (
            "systems",
            list(&a.systems, |x| {
                object([
                    ("name", s(&x.name)),
                    ("filePath", s(&x.file_path)),
                    ("namespace", s(&x.namespace)),
                    ("baseClass", s(&x.base_class)),
                    ("lineNumber", num(x.line_number)),
                ])
            }),
        ),
        (
            "components",
            list(&a.components, |x| {
                object([
                    ("name", s(&x.name)),
                    ("filePath", s(&x.file_path)),
                    ("namespace", s(&x.namespace)),
                    ("isReadonly", b(x.is_readonly)),
                    ("lineNumber", num(x.line_number)),
                ])
            }),
        ),
        (
            "services",
            list(&a.services, |x| {
                object([
                    ("interfaceName", s(&x.interface_name)),
                    ("implementationName", s(&x.implementation_name)),
                    ("interfaceFile", s(&x.interface_file)),
                    ("implementationFile", s(&x.implementation_file)),
                    ("namespace", s(&x.namespace)),
                ])
            }),
        ),
        (
            "mediators",
            list(&a.mediators, |x| {
                object([
                    ("name", s(&x.name)),
                    ("viewType", s(&x.view_type)),
                    ("filePath", s(&x.file_path)),
                    ("namespace", s(&x.namespace)),
                    ("lineNumber", num(x.line_number)),
                ])
            }),
        ),
        (
            "controllers",
            list(&a.controllers, |x| {
                object([
                    ("name", s(&x.name)),
                    ("modelType", s(&x.model_type)),
                    ("filePath", s(&x.file_path)),
                    ("namespace", s(&x.namespace)),
                    ("lineNumber", num(x.line_number)),
                ])
            }),
        ),
        (
            "events",
            list(&a.events, |x| {
                object([
                    ("eventType", s(&x.event_type)),
                    ("action", s(x.action.as_str())),
                    ("filePath", s(&x.file_path)),
                    ("lineNumber", num(x.line_number)),
                    ("className", s(&x.class_name)),
                ])
            }),
        ),
        (
            "dependencies",
            list(&a.dependencies, |x| {
                object([
                    ("from", s(&x.from)),
                    ("to", s(&x.to)),
                    ("type", s(x.r#type.as_str())),
                ])
            }),
        ),
        (
            "asmdefs",
            list(&a.asmdefs, |x| {
                object([
                    ("name", s(&x.name)),
                    ("filePath", s(&x.file_path)),
                    ("rootNamespace", s(&x.root_namespace)),
                    ("references", texts(&x.references)),
                ])
            }),
        ),
        (
            "prefabs",
            list(&a.prefabs, |x| {
                object([
                    ("name", s(&x.name)),
                    ("filePath", s(&x.file_path)),
                    ("scriptGuids", texts(&x.script_guids)),
                ])
            }),
        ),
        (
            "scenes",
            list(&a.scenes, |x| {
                object([
                    ("name", s(&x.name)),
                    ("filePath", s(&x.file_path)),
                    ("rootObjectCount", num(x.root_object_count)),
                ])
            }),
        ),
        ("csFileCount", num(a.cs_file_count)),
        ("analyzedFileCount", num(a.analyzed_file_count)),
        (
            "skippedFiles",
            list(&a.skipped_files, |x| {
                object([("filePath", s(&x.file_path)), ("reason", s(&x.reason))])
            }),
        ),
        ("analyzedAt", s("$NOW")),
    ])
}

fn mask(value: &Value, roots: &[String]) -> Value {
    match value {
        Value::String(t) => {
            let mut t = t.to_string_lossy();
            for root in roots {
                t = t.replace(root, "$T");
            }
            let mut re =
                RegExp::from_str(r"(Analyzed: )\d{4}-\d\d-\d\d \d\d:\d\d:\d\d", "").unwrap();
            let units: Vec<u16> = t.encode_utf16().collect();
            if let Some(found) = re.try_exec(&units).unwrap() {
                let mut out = String::from_utf16_lossy(&units[..found.index]);
                out.push_str("Analyzed: $NOW");
                out.push_str(&String::from_utf16_lossy(&units[found.end..]));
                t = out;
            }
            Value::from(t.as_str())
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| mask(v, roots)).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, v)| (k.clone(), mask(v, roots))).collect())
        }
        other => other.clone(),
    }
}

fn write(dir: &TempDir, files: &Object) {
    std::fs::create_dir_all(dir.join("project")).unwrap();
    for (path, content) in files.iter() {
        let full = PathBuf::from(dir.join(&format!("project/{}", path.to_string_lossy())));
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        let content = content.as_str().unwrap().to_string_lossy();
        if let Some((count, head)) = content.strip_prefix('*').and_then(|c| c.split_once('*')) {
            let long = head.to_owned() + &"é".repeat(count.parse().unwrap());
            std::fs::write(&full, long).unwrap();
        } else if let Some(target) = content.strip_prefix("->") {
            std::os::unix::fs::symlink(target, &full).unwrap();
        } else {
            std::fs::write(&full, content).unwrap();
        }
    }
}

/// The provider of the later worlds, over a store with one Core snapshot.
fn start_provider(path: &str) {
    let store = FrameworkKnowledgeStore::new(Db::spawn().unwrap(), path).unwrap();
    store.initialize().unwrap();
    let base = |name: &str, variants: &[&str]| {
        (name.into(), variants.iter().map(|v| (*v).into()).collect())
    };
    store
        .store_snapshot(
            &FrameworkApiSnapshot {
                package_id: "core".to_owned(),
                package_name: "Strada.Core".into(),
                version: s("1"),
                git_hash: Value::Null,
                namespaces: Vec::new(),
                base_classes: vec![
                    base("SystemBase", &["SystemBase", "MySystem"]),
                    base(
                        "BurstSystemBase",
                        &["BurstSystemBase", "BurstSystem<T1, T2>"],
                    ),
                    base("Base", &["Base"]),
                ],
                attributes: Vec::new(),
                interfaces: Vec::new(),
                enums: Vec::new(),
                classes: Vec::new(),
                structs: Vec::new(),
                exported_functions: Vec::new(),
                tools: Vec::new(),
                resources: Vec::new(),
                prompts: Vec::new(),
                extracted_at: 1000.0,
                source_path: "/nowhere".to_owned(),
                source_origin: "local".to_owned(),
                source_language: "csharp".to_owned(),
                file_count: 1.0,
            },
            None,
        )
        .unwrap();
    initialize_framework_schema_provider(Rc::new(store), None);
}

/// The asset scans run side by side, so which of their failures is logged first is the disk's.
fn sort_scan_failures(log: &mut [Value]) {
    let message = |e: &Value| match e {
        Value::Array(entry) => entry
            .get(1)
            .and_then(Value::as_str)
            .map(|m| m.to_string_lossy())
            .unwrap_or_default(),
        _ => String::new(),
    };
    let places: Vec<usize> = (0..log.len())
        .filter(|&i| message(&log[i]).starts_with("Failed to parse"))
        .collect();
    let mut failures: Vec<Value> = places.iter().map(|&i| log[i].clone()).collect();
    failures.sort_by_key(message);
    for (i, entry) in places.into_iter().zip(failures) {
        log[i] = entry;
    }
}

#[test]
fn the_analysis_replays() {
    let logs = TempDir::new().unwrap();
    create_logger("debug", &logs.join("w3ci2a.log")).unwrap();
    let mut with_provider = false;

    assert_replay(&fixture(), |case| {
        let dir = TempDir::new().unwrap();
        let Some(Value::Object(files)) = case.input.get("files") else {
            panic!("no files");
        };
        write(&dir, files);
        if case.input.get("provider") == Some(&b(true)) && !with_provider {
            with_provider = true;
            start_provider(&dir.join("k.db"));
        }
        let real = std::fs::canonicalize(dir.path())
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let roots = [real, dir.path()];
        let project = dir.join("project");
        let logged = get_logger().unwrap().ring_buffer().len();

        let analysis = sb_rt::run(StradaAnalyzer::new(project).analyze())
            .unwrap()
            .unwrap();

        let mut log: Vec<Value> = get_logger().unwrap().ring_buffer()[logged..]
            .iter()
            .map(|e| {
                Value::Array(vec![
                    s(e.level.name()),
                    j(&e.message),
                    e.meta.clone().map_or(Value::Null, Value::Object),
                ])
            })
            .collect();
        sort_scan_failures(&mut log);
        let text = format_analysis(&analysis);
        let lines: Vec<Value> = text.split('\n').map(s).collect();
        Outcome::ok(mask(
            &object([
                ("analysis", analysis_value(&analysis)),
                ("text", Value::Array(lines)),
                ("log", Value::Array(log)),
            ]),
            &roots,
        ))
    });
}

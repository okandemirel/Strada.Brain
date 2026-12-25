//! A knowledge database the original wrote, opened and read by the port
//! (`fixtures/sb-codeintel/W3-CI2/nodedb.ts`).

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::rc::Rc;

use sb_codeintel::intelligence::framework::framework_knowledge_store::{
    FrameworkKnowledgeStore, compute_snapshot_fingerprint,
};
use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_types::FrameworkSourceBinding;
use sb_js::json::Value;
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_sqlite::Db;

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn text(t: &str) -> Value {
    Value::from(t)
}

fn bytes(hex: &str) -> Vec<u8> {
    let digit = |b: u8| char::from(b).to_digit(16).unwrap() as u8;
    hex.as_bytes()
        .chunks(2)
        .map(|pair| digit(pair[0]) * 16 + digit(pair[1]))
        .collect()
}

fn read(path: String, world: usize) -> Value {
    sb_rt::run(async move {
        let store = FrameworkKnowledgeStore::new(Db::spawn().unwrap(), &path).unwrap();
        store.initialize().unwrap();
        let store = Rc::new(store);
        let read = list(["core", "modules", "mcp"].map(|package| {
            let latest = store.get_latest_snapshot(package, None).unwrap();
            let binding = FrameworkSourceBinding {
                project_id: "/project/1".to_owned(),
                resolve: Rc::new(move |p| Some(format!("/invented/{world}/{p}/1"))),
            };
            let bound = store.get_project_snapshot(package, &binding).unwrap();
            let meta = store.get_metadata(package).unwrap();
            let print = |s| text(&compute_snapshot_fingerprint(s).unwrap());
            let needs = latest.as_ref().map_or(Value::Null, |s| {
                let fingerprint = compute_snapshot_fingerprint(s).unwrap();
                Value::from(
                    store
                        .needs_sync(
                            package,
                            &s.version,
                            &s.git_hash,
                            Some(&fingerprint),
                            Some(&s.source_path),
                        )
                        .unwrap(),
                )
            });
            list([
                latest.as_ref().map_or(Value::Null, |s| {
                    list([
                        print(s),
                        text(&s.source_path),
                        text(&s.source_origin),
                        Value::from(s.extracted_at),
                        Value::from(s.file_count),
                    ])
                }),
                bound
                    .as_ref()
                    .map_or(Value::Null, |s| list([print(s), text(&s.source_origin)])),
                meta.map_or(Value::Null, |m| {
                    list([
                        m.last_sync_at,
                        m.last_version,
                        m.last_git_hash,
                        m.last_content_hash,
                        m.sync_count,
                    ])
                }),
                store
                    .get_live_source_path(package)
                    .unwrap()
                    .map_or(Value::Null, |p| text(&p)),
                needs,
            ])
        }));
        let prompt = FrameworkPromptGenerator::new(Rc::clone(&store), None, None)
            .build_framework_knowledge_section()
            .unwrap();
        store.close().unwrap();
        object([
            ("read", read),
            ("prompt", prompt.map_or(Value::Null, Value::from)),
        ])
    })
    .unwrap()
}

#[test]
fn a_database_written_by_node_reads_as_the_original_reads_it() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-codeintel/W3-CI2/nodedb.json");
    let mut world = 0;
    assert_replay(&fixture, |case| {
        let dir = TempDir::new().unwrap();
        let path = dir.join("k.db");
        let hex = case.input.get("hex").and_then(Value::as_str).unwrap();
        std::fs::write(&path, bytes(&hex.to_string_lossy())).unwrap();
        let out = read(path, world);
        world += 1;
        Outcome::ok(out)
    });
}

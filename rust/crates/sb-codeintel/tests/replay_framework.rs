//! The framework drift, extractors, store, prompt generator and schema provider against cases
//! recorded from the original (`fixtures/sb-codeintel/W3-CI2/record-drift.ts`, `world.ts`).
//! One test: it sets `PATH` for a fake git.

#![allow(clippy::unwrap_used)]

mod common;
mod world;

use std::collections::HashMap;
use std::rc::Rc;

use common::{b, j, s};
use sb_codeintel::intelligence::framework::framework_drift::*;
use sb_codeintel::intelligence::framework::framework_extractor_factory::create_extractor;
use sb_codeintel::intelligence::framework::framework_knowledge_store::{
    FrameworkKnowledgeStore, compute_snapshot_fingerprint, snapshot_from_json,
};
use sb_codeintel::intelligence::framework::framework_package_configs::framework_package_config;
use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_schema_provider::FrameworkSchemaProvider;
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_codeintel::intelligence::strada_drift_validator::*;
use sb_js::json::{self, Object, Value};
use sb_log::create_logger;
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_sqlite::Db;
use world::*;

fn number(n: f64) -> Value {
    Value::from(n)
}

/// A recorded snapshot, read the way the store reads a row.
fn snapshot(v: &Value) -> FrameworkApiSnapshot {
    let field = |k: &str| v.get(k).cloned().unwrap();
    let mut row = Object::new();
    row.insert(
        "snapshot_json",
        Value::from(json::stringify(v).unwrap().as_str()),
    );
    row.insert("package_id", field("packageId"));
    for (column, key) in [
        ("source_path", "sourcePath"),
        ("source_origin", "sourceOrigin"),
        ("source_language", "sourceLanguage"),
        ("file_count", "fileCount"),
        ("extracted_at", "extractedAt"),
    ] {
        row.insert(column, field(key));
    }
    snapshot_from_json(&row).unwrap()
}

/// `JSON.stringify(report, null, 2)` with the time of the run masked.
fn masked_json(report: &Value) -> Value {
    let out = json::stringify_pretty(report, "  ").unwrap();
    let (head, rest) = out.split_once("\"validatedAt\": \"").unwrap();
    let (_, tail) = rest.split_once('"').unwrap();
    Value::from(format!("{head}\"validatedAt\": \"$NOW\"{tail}").as_str())
}

fn drift_case(op: &str, input: &Value) -> Outcome {
    let get = |k: &str| input.get(k).cloned().unwrap_or(Value::Null);
    match op {
        "validate" => {
            let previous = get("previous");
            let previous = (previous != Value::Null).then(|| snapshot(&previous));
            let report = validate_framework_drift(
                &text(&get("packageId")),
                &snapshot(&get("current")),
                previous.as_ref(),
            );
            Outcome::ok(list([
                masked_json(&drift_report_json(&report)),
                j(&format_framework_drift_report(&report).unwrap()),
            ]))
        }
        "core" => {
            let full = snapshot(&get("snapshot"));
            let legacy = validate_drift(&full).unwrap();
            let brain = validate_against_brain_reference(&full).unwrap();
            Outcome::ok(list([
                masked_json(&legacy_report_json(&legacy)),
                j(&format_drift_report(&legacy).unwrap()),
                masked_json(&drift_report_json(&brain)),
                j(&format_framework_drift_report(&brain).unwrap()),
            ]))
        }
        "score" => {
            let n = |k: &str| sb_replay::to_number(&get(k)) as usize;
            Outcome::ok(number(score_drift(n("e"), n("w"), n("n"))))
        }
        other => panic!("no op {other}"),
    }
}

const GIT: &str = "#!/bin/sh\nif [ -f .githash ]; then cat .githash; else echo \"fatal: not a git repository\" >&2; exit 128; fi\n";

struct World {
    root: String,
    real: String,
    store: Rc<FrameworkKnowledgeStore>,
    snapshot: Option<FrameworkApiSnapshot>,
}

impl World {
    fn at(&self, path: &str) -> String {
        path.replace("$T", &self.root)
    }

    fn mask(&self, v: &Value) -> Value {
        match v {
            // A text that is not Unicode holds no path and no stamp.
            Value::String(t) if t.to_utf8().is_none() => v.clone(),
            Value::String(t) => {
                let t = t
                    .to_string_lossy()
                    .replace(&self.real, "$T")
                    .replace(&self.root, "$T");
                Value::from(mask_stamps(&t).as_str())
            }
            Value::Number(n) if *n > 1.5e12 => s("$NOW"),
            Value::Array(items) => list(items.iter().map(|i| self.mask(i))),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, v)| (k.clone(), self.mask(v))).collect())
            }
            other => other.clone(),
        }
    }

    fn binding(&self, project_id: &Value, paths: &Value) -> FrameworkSourceBinding {
        let paths: HashMap<String, String> = match paths {
            Value::Object(o) => o
                .iter()
                .map(|(k, v)| (k.to_string_lossy(), self.at(&text(v))))
                .collect(),
            _ => HashMap::new(),
        };
        FrameworkSourceBinding {
            project_id: text(project_id),
            resolve: Rc::new(move |p| paths.get(p).cloned()),
        }
    }

    fn dump(&self) -> Value {
        let c = sb_sqlite::open_existing_database(&format!("{}/db/knowledge.db", self.root), false)
            .unwrap();
        let rows = |sql: &str| {
            list(
                sb_sqlite::all(&c, sql, &[])
                    .unwrap()
                    .into_iter()
                    .map(Value::Object),
            )
        };
        let schema = rows(
            "SELECT type, name, sql FROM sqlite_master WHERE name LIKE 'framework%' OR name LIKE 'idx%' ORDER BY name",
        );
        let tables = [
            "framework_snapshots",
            "framework_metadata",
            "framework_source_metadata",
            "framework_live_source",
            "framework_project_source",
        ];
        object([
            ("schema", schema),
            (
                "rows",
                list(
                    tables
                        .map(|t| list([s(t), rows(&format!("SELECT * FROM {t} ORDER BY rowid"))])),
                ),
            ),
        ])
    }

    async fn step(&mut self, op: &str, a: &[Value]) -> Result<Value, String> {
        let arg = |i: usize| a.get(i).cloned().unwrap_or(Value::Null);
        let fail = |e: &dyn std::fmt::Display| e.to_string();
        let store = Rc::clone(&self.store);
        Ok(match op {
            "extract" => {
                let config = framework_package_config(&text(&arg(0))).unwrap();
                let dir = self.at(&format!("$T/{}", text(&arg(1))));
                let extractor = create_extractor(dir, config, text(&arg(2))).await;
                let found = extractor.extract().await.map_err(|e| e.message)?;
                let out = list([
                    number(found.file_count),
                    found.version.clone(),
                    found.git_hash.clone(),
                ]);
                self.snapshot = Some(found);
                out
            }
            "stamp" => {
                self.snapshot.as_mut().unwrap().extracted_at = sb_replay::to_number(&arg(0));
                Value::Null
            }
            "store" => {
                let held = self.snapshot.as_ref().unwrap();
                store
                    .store_snapshot(held, optional(&arg(0)).as_deref())
                    .map_err(|e| fail(&e))?;
                s(&compute_snapshot_fingerprint(held).map_err(|e| e.message)?)
            }
            "latest" | "project" => {
                let found = if op == "latest" {
                    let path = optional(&arg(1)).map(|p| self.at(&p));
                    store.get_latest_snapshot(&text(&arg(0)), path.as_deref())
                } else {
                    store.get_project_snapshot(&text(&arg(0)), &self.binding(&arg(1), &arg(2)))
                }
                .map_err(|e| fail(&e))?;
                match found {
                    None => Value::Null,
                    Some(found) => {
                        let mut out = vec![
                            s(&compute_snapshot_fingerprint(&found).map_err(|e| e.message)?),
                            s(&found.source_path),
                            s(&found.source_origin),
                        ];
                        if op == "latest" {
                            out.push(s(&found.source_language));
                            out.push(number(found.extracted_at));
                        }
                        list(out)
                    }
                }
            }
            "livePath" => store
                .get_live_source_path(&text(&arg(0)))
                .map_err(|e| fail(&e))?
                .map_or(Value::Null, |p| s(&p)),
            "meta" | "sourceMeta" => {
                let found = if op == "meta" {
                    store.get_metadata(&text(&arg(0)))
                } else {
                    store.get_source_metadata(&text(&arg(0)), &self.at(&text(&arg(1))))
                }
                .map_err(|e| fail(&e))?;
                found.map_or(Value::Null, |m| {
                    object([
                        ("packageId", m.package_id),
                        ("lastSyncAt", m.last_sync_at),
                        ("lastVersion", m.last_version),
                        ("lastGitHash", m.last_git_hash),
                        ("lastContentHash", m.last_content_hash),
                        ("syncCount", m.sync_count),
                    ])
                })
            }
            "needs" => {
                let path = optional(&arg(4)).map(|p| self.at(&p));
                b(store
                    .needs_sync(
                        &text(&arg(0)),
                        &arg(1),
                        &arg(2),
                        optional(&arg(3)).as_deref(),
                        path.as_deref(),
                    )
                    .map_err(|e| fail(&e))?)
            }
            "prune" => {
                store
                    .prune_history(sb_replay::to_number(&arg(0)))
                    .map_err(|e| fail(&e))?;
                Value::Null
            }
            "delete" => number(
                store
                    .delete_source(&text(&arg(0)), &self.at(&text(&arg(1))))
                    .map_err(|e| fail(&e))? as f64,
            ),
            "sql" => {
                let path = format!("{}/db/knowledge.db", self.root);
                let c = sb_sqlite::open_existing_database(&path, false).unwrap();
                sb_sqlite::run(&c, &text(&arg(0)), array(&arg(1))).unwrap();
                Value::Null
            }
            "close" => {
                store.close().map_err(|e| fail(&e))?;
                Value::Null
            }
            "open" => {
                let path = self.at(&text(&arg(0)));
                let other = FrameworkKnowledgeStore::new(Db::spawn().unwrap(), &path)
                    .map_err(|e| fail(&e))?;
                let made = other.initialize();
                other.close().unwrap();
                made.map_err(|e| fail(&e))?;
                Value::Null
            }
            "dump" => self.dump(),
            "prompt" => {
                let max = (arg(0) != Value::Null).then(|| sb_replay::to_number(&arg(0)));
                let binding = (arg(1) != Value::Null).then(|| {
                    let project = arg(1);
                    self.binding(&array(&project)[0], &array(&project)[1])
                });
                let generator = FrameworkPromptGenerator::new(store, max, binding);
                let section = generator
                    .build_framework_knowledge_section()
                    .map_err(|e| fail(&e))?;
                let trim = generator.get_last_trim().map_or(Value::Null, |t| {
                    object([
                        ("density", number(t.density)),
                        ("untrimmedChars", number(t.untrimmed_chars as f64)),
                        ("chars", number(t.chars as f64)),
                    ])
                });
                list([section.map_or(Value::Null, |t| j(&t)), trim])
            }
            "schema" => {
                let binding = (arg(0) != Value::Null).then(|| {
                    let project = arg(0);
                    self.binding(&array(&project)[0], &array(&project)[1])
                });
                let provider = FrameworkSchemaProvider::new(store, binding);
                let names = |v: Vec<sb_js::JsString>| list(v.iter().map(j));
                list([
                    names(provider.get_system_base_classes().map_err(|e| fail(&e))?),
                    names(provider.get_burst_system_variants().map_err(|e| fail(&e))?),
                    names(provider.get_pattern_base_classes().map_err(|e| fail(&e))?),
                    j(&provider.get_component_interface().map_err(|e| fail(&e))?),
                    Value::Object(provider.get_namespaces().map_err(|e| fail(&e))?),
                ])
            }
            other => panic!("no op {other}"),
        })
    }
}

/// The `extractedAt` of a stored JSON that the run stamped, as the recorder masks it.
fn mask_stamps(text: &str) -> String {
    let Some((head, rest)) = text.split_once("\"extractedAt\":") else {
        return text.to_owned();
    };
    let tail = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let value: f64 = rest
        .strip_suffix(tail)
        .and_then(|digits| digits.parse().ok())
        .unwrap_or(0.0);
    if value > 1.5e12 {
        format!("{head}\"extractedAt\":\"$NOW\"{tail}")
    } else {
        text.to_owned()
    }
}

fn run_world(input: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_tree(&root, input.get("files").unwrap());
    let steps = array(input.get("steps").unwrap()).to_vec();
    let real = std::fs::canonicalize(&root)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    sb_rt::run(async move {
        let db_path = format!("{root}/db/knowledge.db");
        let store = FrameworkKnowledgeStore::new(Db::spawn().unwrap(), &db_path).unwrap();
        store.initialize().unwrap();
        let mut world = World {
            root,
            real,
            store: Rc::new(store),
            snapshot: None,
        };
        let mut seen = Vec::new();
        for step in &steps {
            let step = array(step);
            let out = match world.step(&text(&step[0]), &step[1..]).await {
                Ok(value) => object([("ok", value)]),
                Err(message) => object([("err", s(&message))]),
            };
            seen.push(world.mask(&out));
        }
        world.store.close().unwrap();
        list(seen)
    })
    .unwrap()
}

#[test]
fn the_framework_replays() {
    let bin = TempDir::new().unwrap();
    let git = bin.join("git");
    std::fs::write(&git, GIT).unwrap();
    std::fs::set_permissions(&git, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.path(),
        std::env::var("PATH").unwrap_or_default()
    );
    // SAFETY: this test binary has one test, and nothing else reads the environment yet.
    #[allow(unsafe_code, clippy::disallowed_methods)]
    unsafe {
        std::env::set_var("PATH", path);
    }
    create_logger("error", &bin.join("w3ci2.log")).unwrap();

    assert_replay(&fixtures().join("drift.json"), |case| {
        drift_case(&case.op, &case.input)
    });
    for file in ["world.json", "check_world.json"] {
        assert_replay(&fixtures().join(file), |case| {
            Outcome::ok(run_world(&case.input))
        });
    }
}

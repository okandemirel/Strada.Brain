//! W6-ACC5 checked by a second reader (`fixtures/sb-acceptance/W6-ACC5/check-odd.ts`): numbers
//! that are none, parts that are absent, stored documents and rows of other shapes, and a project
//! on disk read by the default reader and the default measurer.

#![allow(clippy::unwrap_used)]

mod slashed;
mod w6e;

use std::path::Path;

use sb_acceptance::campaign::build_status::{BuildStatusInput, build_build_status};
use sb_acceptance::campaign::delivery_package::*;
use sb_acceptance::campaign::scene_hygiene::{
    DefaultSceneHygieneIo, assess_scene_hygiene, render_scene_hygiene,
};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify};
use sb_replay::{Case, Outcome, TempDir, to_number};
use sb_sqlite::{Db, run};

fn list(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array).unwrap_or_default()
}

fn text(v: &Value) -> String {
    v.as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn written(value: &Value) -> Value {
    Value::String(stringify(value).unwrap().into())
}

fn stored(x: &StoredDeliveryPackage) -> Value {
    let mut out = Object::new();
    out.insert("revision", x.revision);
    out.insert("storedAt", x.stored_at);
    out.insert("documentSha256", x.document_sha256.as_str());
    out.insert("package", x.package.to_value());
    Value::Object(out)
}

/// The package `check-odd.ts` stores.
fn package(changed: bool, now: f64) -> DeliveryPackage {
    let state = if changed { "failed" } else { "done" };
    let input = parse(&format!(
        r#"{{"campaign":{{"id":"c_a","chatId":"h","channelType":"web","userId":"u","projectRoot":"/p","state":"{state}","draftAttempts":0,"milestones":[],"currentMilestone":0,"createdAt":1,"updatedAt":2}},"now":{now}}}"#
    ))
    .unwrap();
    assemble_delivery_package(&w6e::facts(&input)).unwrap()
}

struct Checker {
    dir: TempDir,
    db: Db,
    made: u32,
}

impl Checker {
    fn path(&mut self, name: &str) -> String {
        self.made += 1;
        self.dir.join(&format!("{name}{}", self.made))
    }

    fn rows(&mut self, input: &Value) -> Outcome {
        let path = format!("{}/p.db", self.path("d"));
        let store = DeliveryPackageStore::new(&self.db, &path).unwrap();
        store.put(&package(false, 1.0), Some(1.0)).unwrap();
        let handle = self.db.open(&path).unwrap();
        if let Some(json) = input.get("json").filter(|j| j.as_str().is_some()) {
            let json = json.clone();
            self.db
                .with(&handle, move |c| {
                    run(c, "UPDATE delivery_packages SET document_json = ?", &[json])
                })
                .unwrap();
        }
        for sql in list(input.get("sql")) {
            let sql = text(sql);
            self.db
                .with(&handle, move |c| sb_sqlite::exec(c, &sql))
                .unwrap();
        }
        self.db.close(&handle).unwrap();
        let summaries = |rows: Vec<DeliveryPackageSummary>| {
            Value::Array(rows.iter().map(DeliveryPackageSummary::to_value).collect())
        };
        let or_null = |x: Option<StoredDeliveryPackage>| x.as_ref().map_or(Value::Null, stored);
        let results = list(input.get("ops")).iter().map(|op| {
            let number = |key: &str| op.get(key).map(to_number);
            let answer: Result<Value, DeliveryError> = match text(op.get("op").unwrap()).as_str() {
                "render" => store.latest("c_a").and_then(|x| match x {
                    None => Ok("none".into()),
                    Some(x) => Ok(Value::String(render_delivery_package(&x.package)?)),
                }),
                "latest" => store.latest("c_a").map(|x| written(&or_null(x))),
                "get" => store
                    .get("c_a", number("revision").unwrap())
                    .map(|x| written(&or_null(x))),
                "history" => store
                    .history(
                        &op.get("id").map_or("c_a".to_owned(), text),
                        number("limit"),
                    )
                    .map(|x| written(&summaries(x))),
                "index" => store.index(number("limit")).map(|x| written(&summaries(x))),
                _ => store
                    .put(&package(op.get("changed").is_some(), 2.0), number("now"))
                    .map(|x| written(&stored(&x))),
            };
            answer.unwrap_or_else(|e| Value::String(format!("threw {e}").into()))
        });
        let results = Value::Array(results.collect());
        store.close().unwrap();
        Outcome::Ok(results)
    }

    /// The files of a case under a new folder.
    fn disk(&mut self, input: &Value) -> String {
        // As `path.join` spells it, which is how the product hands it on.
        let root = sb_js::path::join(&[&self.path("p")]);
        std::fs::create_dir(&root).unwrap();
        for (name, content) in input.get("files").unwrap().as_object().unwrap().iter() {
            let at = Path::new(&root).join(name.to_string_lossy());
            if content.as_str().is_some() {
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(at, text(content)).unwrap();
            } else {
                std::fs::create_dir_all(at).unwrap();
            }
        }
        root
    }

    fn run(&mut self, case: &Case) -> Option<Outcome> {
        Some(match case.op.as_str() {
            "rows" => self.rows(&case.input),
            "disk" => {
                let root = self.disk(&case.input);
                let report = assess_scene_hygiene(&root, &DefaultSceneHygieneIo).unwrap();
                Outcome::ok(
                    render_scene_hygiene(&report)
                        .replace(&root, "<root>")
                        .as_str(),
                )
            }
            "walk" => {
                let root = self.disk(&case.input);
                let status = sb_rt::run(build_build_status(BuildStatusInput {
                    project_root: Some(root.clone()),
                    measure: true,
                    now: Some(5.5),
                    ..BuildStatusInput::default()
                }))
                .unwrap()
                .unwrap();
                let status = stringify(&status.to_value()).unwrap();
                Outcome::ok(masked_status(&status, &root).as_str())
            }
            _ => return None,
        })
    }
}

/// The status with `root` written `<root>`. Read as JSON, where a `\` of Windows is escaped.
fn masked_status(status: &str, root: &str) -> String {
    if !cfg!(windows) {
        return status.replace(root, "<root>");
    }
    let quoted = stringify(&Value::from(root)).unwrap();
    let marked = status.replace(quoted.trim_matches('"'), "<root>");
    stringify(&slashed::under(&parse(&marked).unwrap(), "<root>")).unwrap()
}

#[test]
fn odd_inputs_replay_equal() {
    let mut world = w6e::World::new();
    let mut checker = Checker {
        dir: TempDir::new().unwrap(),
        db: Db::spawn().unwrap(),
        made: 0,
    };
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC5/check-odd.json");
    sb_replay::assert_replay(&fixture, |case| {
        checker.run(case).unwrap_or_else(|| world.run(case))
    });
}

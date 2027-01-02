//! A code index update that outlasts its writer's wait: the warning, and the update going on,
//! against the original.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Value, parse};
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_rt::{Task, sleep};
use sb_workspace::agents::multi::lease_code_index::{
    LEASE_SALVAGE, PublishedCodeIndex, index_changed_files,
};

#[derive(Default)]
struct Held {
    root: String,
    calls: RefCell<Vec<String>>,
    release: RefCell<Option<Task<()>>>,
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for Held {
    async fn index_file(&self, file_path: &str, _: &str) -> Result<(), AppError> {
        let below = file_path.replace(&format!("{}/", self.root), "");
        self.calls.borrow_mut().push(format!("index {below}"));
        let held = self.release.borrow().clone().unwrap();
        held.await;
        self.calls.borrow_mut().push("indexed".to_owned());
        Ok(())
    }

    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
}

fn list(all: Vec<String>) -> Value {
    Value::Array(all.into_iter().map(Value::from).collect())
}

#[test]
fn an_update_that_outlasts_the_wait_is_warned_of_and_finishes_on_its_own() {
    let logs = TempDir::new().unwrap();
    let log = logs.join("log.txt");
    sb_log::create_logger("warn", &log).unwrap();
    let fixture = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/index-wait.json"
    ));
    assert_replay(fixture, |case| {
        let wait = case.input.get("waitMs").and_then(Value::as_number).unwrap();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::write(tmp.join("A.cs"), "class A {}\n").unwrap();
        let file = log.clone();
        Outcome::ok(
            sb_rt::run(async move {
                let release: Task<()> = Task::pending();
                let index = Rc::new(Held {
                    root: root.clone(),
                    release: RefCell::new(Some(release.clone())),
                    ..Held::default()
                });
                index_changed_files(
                    Some(index.clone()),
                    root.clone(),
                    vec!["A.cs".to_owned()],
                    LEASE_SALVAGE,
                    wait,
                )
                .await;
                let at_return = index.calls.borrow().clone();
                let logged = fs::read_to_string(&file)
                    .unwrap()
                    .lines()
                    .map(|line| {
                        let line = parse(line).unwrap();
                        let line = line.as_object().unwrap();
                        let of = |key: &str| line.get(key).cloned().unwrap_or(Value::Null);
                        let checkout = of("checkout")
                            .as_str()
                            .map(|c| c.to_string_lossy().replace(&root, "$DIR"))
                            .unwrap_or_default();
                        let meta = object([
                            ("checkout", checkout.into()),
                            ("waitedMs", of("waitedMs")),
                            ("files", of("files")),
                        ]);
                        object([
                            ("level", of("level")),
                            ("message", of("message")),
                            ("meta", meta),
                        ])
                    })
                    .collect();
                release.settle(());
                sleep(20.0).await;
                let after = index.calls.borrow().clone();
                object([
                    ("atReturn", list(at_return)),
                    ("logged", Value::Array(logged)),
                    ("after", list(after)),
                ])
            })
            .unwrap(),
        )
    });
}

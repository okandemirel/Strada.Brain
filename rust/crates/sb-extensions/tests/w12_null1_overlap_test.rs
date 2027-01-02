//! `fixtures/sb-agent/W12-NULL1/overlap.ts`: manager calls under way at once, and a walk of a
//! folder that holds names which are not UTF-8.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use common::{Importer, Sandbox, object, repo, text};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::skills::skill_loader::LoaderWorld;
use sb_extensions::skills::skill_manager::SkillManager;
use sb_extensions::skills::skill_trust as trust;
use sb_js::json::Value;
use sb_replay::{Case, Outcome};

fn recorded(op: &str) -> Vec<Case> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/overlap.json");
    let mut cases = sb_replay::load(&fixture).unwrap();
    cases.retain(|case| case.op == op);
    cases
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(text).collect()
}

fn list<T: Into<Value>>(items: impl IntoIterator<Item = T>) -> Value {
    Value::from(items.into_iter().map(Into::into).collect::<Vec<Value>>())
}

/// The skills of a case, in a folder with the port's `git` and `which`.
fn world(input: &Value) -> Sandbox {
    let files = input
        .get("files")
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    Sandbox::new(&files)
}

type Registered = Rc<RefCell<Vec<String>>>;

struct Calls {
    manager: SkillManager,
    ws: String,
    skills: String,
}

impl Calls {
    /// The call under way, and what it answers once awaited.
    fn load(self: &Rc<Self>, call: &str) -> sb_rt::Task<Value> {
        if call == "all" {
            let running = self.manager.load_all(Some(self.ws.clone()), None);
            sb_rt::start(async move { own(&running.await.unwrap()) })
        } else {
            let running = self.manager.load_single(format!("{}/{call}", self.skills));
            sb_rt::start(async move {
                running
                    .await
                    .unwrap()
                    .map_or(Value::Null, |hot| shown(&hot.entry))
            })
        }
    }
}

fn shown(e: &sb_contracts::skills::types::SkillEntry) -> Value {
    list([
        Value::from(e.manifest.name.as_str()),
        common::status(e.status),
        common::or_null(e.gate_reason.clone()),
    ])
}

fn own(entries: &[sb_contracts::skills::types::SkillEntry]) -> Value {
    list(
        entries
            .iter()
            .filter(|e| e.tier.as_str() != "bundled")
            .map(shown),
    )
}

fn sorted(values: &mut [Value]) {
    values.sort_by_key(|v| sb_js::json::stringify(v).unwrap());
}

fn overlap(case: &Case) -> Value {
    let sandbox = world(&case.input);
    let t = sandbox.t.clone();
    let home = format!("{t}/home");
    let skills = format!("{home}/skills");
    let loader = LoaderWorld {
        world: sandbox.world.clone(),
        bundled_dir: format!("{}/src/skills/bundled", repo()),
        importer: Rc::new(Importer {
            bundled_dir: format!("{}/src/skills/bundled", repo()),
            bundled: Value::Null,
        }),
    };
    let calls = strings(case.input.get("calls").unwrap());
    let within = case
        .input
        .get("within")
        .filter(|v| !matches!(v, Value::Null));
    let within = within.map(text);
    let trust_world = sandbox.world.clone();

    sb_rt::run(async move {
        for name in ["aa", "bb", "cc"] {
            trust::approve_workspace_skill(
                trust_world.clone(),
                home.clone(),
                format!("{home}/skills/{name}"),
                None,
            )
            .await
            .unwrap();
        }
        let shared = Rc::new(Calls {
            manager: SkillManager::new(loader),
            ws: format!("{t}/ws"),
            skills,
        });
        let registered: Registered = Rc::default();
        let running: Rc<RefCell<Vec<sb_rt::Task<Value>>>> = Rc::default();
        let registrar = {
            let (registered, running) = (registered.clone(), running.clone());
            let shared = Rc::downgrade(&shared);
            let (made, within) = (calls.len(), within.clone());
            Rc::new(move |tools: &[Rc<dyn ITool>]| {
                let own: Vec<String> = tools
                    .iter()
                    .map(|t| t.name())
                    .filter(|t| ["aa_t", "bb_t", "cc_t"].iter().any(|o| t.contains(o)))
                    .collect();
                if !own.is_empty() {
                    registered.borrow_mut().push(own.join(","));
                    let more = within.as_deref().filter(|_| running.borrow().len() == made);
                    if let Some(call) = more {
                        let next = shared.upgrade().unwrap().load(call);
                        running.borrow_mut().push(next);
                    }
                }
                Ok(None)
            })
        };
        shared
            .manager
            .set_tool_registrar(registrar, Rc::new(|_: &[String]| Ok(())));
        for call in &calls {
            let next = shared.load(call);
            running.borrow_mut().push(next);
        }
        let mut results = Vec::new();
        loop {
            let Some(next) = running.borrow().get(results.len()).cloned() else {
                break;
            };
            results.push(next.await);
        }
        let mut registered: Vec<Value> = registered
            .borrow()
            .iter()
            .map(|r| Value::from(r.as_str()))
            .collect();
        let mut entries = own(&shared.manager.get_entries())
            .as_array()
            .unwrap()
            .to_vec();
        if !calls.iter().chain(&within).any(|c| c == "all") {
            sorted(&mut registered);
            sorted(&mut entries);
        }
        object(vec![
            ("results", Value::Array(results)),
            ("registered", Value::Array(registered)),
            ("entries", Value::Array(entries)),
        ])
    })
    .unwrap()
}

#[test]
fn calls_under_way_at_once_replay_equal() {
    let cases = recorded("overlap");
    assert_eq!(cases.len(), 6);
    for case in &cases {
        let Outcome::Ok(wanted) = &case.expect else {
            panic!("{}: the original threw", case.name);
        };
        let text = |v: &Value| sb_js::json::stringify(v).unwrap();
        assert_eq!(text(&overlap(case)), text(wanted), "{}", case.name);
    }
}

/// A file system that refuses such names (APFS) cannot hold the folder of this case.
#[cfg(target_os = "linux")]
#[test]
fn a_walk_over_names_that_are_not_utf8_replays_equal() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    use sb_extensions::skills::project_files::{ProjectFiles, ProjectWalk};

    let cases = recorded("walk");
    assert_eq!(cases.len(), 1);
    let case = &cases[0];
    let sandbox = world(&case.input);
    let root = format!("{}/walked", sandbox.t);
    for name in strings(case.input.get("names").unwrap()) {
        let mut bytes = format!("{root}/").into_bytes();
        let mut rest = name.as_str();
        while let Some((before, after)) = rest.split_once("\\x") {
            bytes.extend_from_slice(before.as_bytes());
            let (hex, after) = after.split_at(2);
            bytes.push(u8::from_str_radix(hex, 16).unwrap());
            rest = after;
        }
        bytes.extend_from_slice(rest.as_bytes());
        let path = std::path::PathBuf::from(OsString::from_vec(bytes));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }
    let (found, truncated) = sb_rt::run(async move {
        let mut files = ProjectFiles::new(&root, None);
        let mut walk = ProjectWalk { truncated: false };
        let mut found = Vec::new();
        while let Some(file) = files.next(&mut walk).await.unwrap() {
            found.push(file.rel_path);
        }
        found.sort_by(|a, b| sb_js::cmp16(a, b));
        (found, walk.truncated)
    })
    .unwrap();
    let got = object(vec![
        ("found", list(found.iter().map(String::as_str))),
        ("truncated", truncated.into()),
    ]);
    let Outcome::Ok(wanted) = &case.expect else {
        panic!("{}: the original threw", case.name);
    };
    assert_eq!(&got, wanted);
}

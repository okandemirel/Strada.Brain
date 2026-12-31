//! `strada doctor` over invented homes, as `rust/fixtures/sb-app/W10-SET1/record-doctor.ts`
//! recorded it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]
#![cfg(unix)]

mod w10_set1_world;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_app::core::setup_doctor::run_doctor_command;
use sb_config::config::config::reset_config_cache;
use sb_js::json::{self, Value};
use w10_set1_world::{World, write};

fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.as_object().and_then(|o| o.get(key)).unwrap()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        _ => panic!("no array"),
    }
}

#[test]
fn every_recorded_diagnosis() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W10-SET1/doctor.json"
    );
    let fixture = json::parse(&sb_replay::read_to_string(fixture).unwrap()).unwrap();
    for case in items(get(&fixture, "cases")) {
        let name = text(get(case, "name"));
        let mut world = World::new();
        let home = world.home.clone();
        let unity = "m_EditorVersion: 6000.0.1f1\n";
        write(
            format!("{home}/proj/ProjectSettings/ProjectVersion.txt"),
            unity,
        );
        write(
            format!("{home}/proj/Packages/manifest.json"),
            "{\"dependencies\":{}}\n",
        );
        fs::create_dir_all(format!("{home}/proj/Assets")).unwrap();
        write(
            format!("{home}/old/ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 2022.3.1f1\n",
        );
        fs::create_dir_all(format!("{home}/old/Assets")).unwrap();
        fs::create_dir_all(format!("{home}/.strada")).unwrap();
        fs::create_dir_all(format!("{home}/install")).unwrap();
        if matches!(get(case, "built"), Value::Bool(true)) {
            write(format!("{home}/install/dist/index.js"), "");
            write(
                format!("{home}/install/dist/channels/web/static/index.html"),
                "",
            );
        }
        if let Some(entries) = get(case, "env").as_object() {
            let file: String = entries
                .iter()
                .map(|(key, value)| {
                    let value = text(value).replace("<HOME>", &home);
                    format!("{}={value}\n", key.to_string_lossy())
                })
                .collect();
            world.dotenv(&file);
        }
        reset_config_cache();
        let printed = Rc::new(RefCell::new(Vec::new()));
        let deps = world.doctor_deps(&text(get(&fixture, "node")), printed.clone());
        let code =
            sb_rt::run(async move { Rc::new(run_doctor_command(&deps).await.unwrap()) }).unwrap();
        let got: Vec<String> = printed
            .borrow()
            .iter()
            .map(|line| line.replace(&home, "<HOME>"))
            .collect();
        let expected: Vec<String> = items(get(case, "printed")).iter().map(text).collect();
        assert_eq!(got.join("\n"), expected.join("\n"), "{name}");
        assert_eq!(
            f64::from(*code),
            get(case, "code").as_number().unwrap(),
            "{name}"
        );
        let calls: Vec<String> = world
            .sink
            .requests
            .borrow()
            .iter()
            .map(|(url, _)| url.clone())
            .collect();
        let expected: Vec<String> = items(get(case, "sink")).iter().map(text).collect();
        assert_eq!(calls, expected, "{name}");
    }
}

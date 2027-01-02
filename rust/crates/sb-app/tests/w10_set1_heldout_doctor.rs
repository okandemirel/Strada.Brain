//! The doctor's report over odd installs, versions, platforms, chains and sessions, as
//! `rust/fixtures/sb-app/W10-SET1/heldout-doctor.ts` recorded it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]
#![cfg(unix)]

mod w10_set1_world;

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;

use sb_app::core::response_provider_preflight::preflight_with;
use sb_app::core::setup_doctor::{DoctorCheck, DoctorOptions, collect_doctor_report};
use sb_config::config::config::reset_config_cache;
use sb_js::json::{self, Object, Value};
use sb_providers::agents::providers::openai::ProviderDeps;
use w10_set1_world::{Programs, World, write};

fn member(value: &Value, key: &str) -> Option<Value> {
    value.as_object()?.get(key).cloned()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn items(value: Option<Value>) -> Vec<Value> {
    match &value {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn pairs(value: Option<Value>) -> Vec<(String, String)> {
    let object = value.and_then(|v| v.as_object().cloned());
    object
        .iter()
        .flat_map(Object::iter)
        .map(|(key, value)| (key.to_string_lossy(), text(value)))
        .collect()
}

/// The check as the fixture holds one.
fn check_value(check: &DoctorCheck) -> Value {
    let mut out = Object::new();
    out.insert("id", check.id);
    out.insert("label", check.label);
    out.insert("status", check.status.as_str());
    out.insert("detail", Value::from(check.detail.clone()));
    if let Some(fix) = &check.fix {
        out.insert("fix", Value::from(fix.clone()));
    }
    if let Some(readiness) = &check.readiness {
        out.insert("readiness", readiness.to_value());
    }
    if let Some(matrix) = &check.matrix {
        let ids = matrix.rows.iter().map(|row| Value::from(row.id));
        out.insert("matrix", Value::Array(ids.collect()));
    }
    Value::Object(out)
}

#[test]
fn every_odd_diagnosis() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W10-SET1/heldout-doctor.json"
    );
    let fixture = json::parse(&sb_replay::read_to_string(fixture).unwrap()).unwrap();
    let mut differing = Vec::new();
    for case in items(member(&fixture, "cases")) {
        let name = text(&member(&case, "name").unwrap());
        let mut world = World::new();
        let home = world.home.clone();
        let here = |text: &str| text.replace("<HOME>", &home);
        for folder in [".strada", "install", "proj", "bin"] {
            fs::create_dir_all(format!("{home}/{folder}")).unwrap();
        }
        for (program, body) in pairs(member(&case, "programs")) {
            let place = format!("{home}/bin/{program}");
            write(&place, &format!("#!/bin/sh\n{body}\n"));
            fs::set_permissions(place, fs::Permissions::from_mode(0o755)).unwrap();
        }
        for folder in items(member(&case, "dirs")) {
            fs::create_dir_all(format!("{home}/{}", text(&folder))).unwrap();
        }
        for (path, body) in pairs(member(&case, "files")) {
            write(format!("{home}/{path}"), &body);
        }
        let env = pairs(member(&case, "env"));
        if !env.is_empty() {
            let line = |(key, value): &(String, String)| format!("{key}={}\n", here(value));
            world.dotenv(&env.iter().map(line).collect::<String>());
        }
        reset_config_cache();

        let node = text(&member(&fixture, "node").unwrap());
        let mut deps = world.doctor_deps(&node, Rc::new(RefCell::new(Vec::new())));
        deps.spawn_sync = Rc::new(Programs::of(&home));
        deps.preflight = preflight_with(Rc::new(ProviderDeps {
            http: world.sink.clone(),
            env: world.env.clone().into(),
            spawn_sync: Rc::new(Programs::of(&home)),
        }));
        let options = pairs(member(&case, "options"));
        let option = |key: &str| {
            let found = options.iter().find(|(k, _)| k == key);
            found.map(|(_, value)| here(value))
        };
        let options = DoctorOptions {
            install_root: option("installRoot"),
            config_root: option("configRoot"),
            node_version: option("nodeVersion"),
            platform: option("platform"),
            config_result: None,
        };
        let report =
            sb_rt::run(async move { Rc::new(collect_doctor_report(options, &deps).await) })
                .unwrap();
        let mut compare = |what: String, want: String, got: String| {
            let got = got.replace(&home, "<HOME>");
            if want != got {
                differing.push(format!(
                    "[{name}] {what}\n  expected {want}\n  got      {got}"
                ));
            }
        };
        let shown = |value: &Value| json::stringify(value).unwrap();
        match (report.as_ref(), member(&case, "report")) {
            (Ok(report), Some(recorded)) => {
                compare(
                    "status".to_owned(),
                    text(&member(&recorded, "status").unwrap()),
                    report.status.as_str().to_owned(),
                );
                let recorded = items(member(&recorded, "checks"));
                compare(
                    "checks".to_owned(),
                    recorded.len().to_string(),
                    report.checks.len().to_string(),
                );
                for (want, got) in recorded.iter().zip(&report.checks) {
                    compare(got.id.to_owned(), shown(want), shown(&check_value(got)));
                }
            }
            (report, recorded) => compare(
                "outcome".to_owned(),
                format!("{recorded:?} {:?}", member(&case, "error")),
                format!("{report:?}"),
            ),
        }
        let called: Vec<String> = world
            .sink
            .requests
            .borrow()
            .iter()
            .map(|(u, _)| u.clone())
            .collect();
        let recorded: Vec<String> = items(member(&case, "sink")).iter().map(text).collect();
        compare("calls".to_owned(), recorded.join(" "), called.join(" "));
    }
    assert!(
        differing.is_empty(),
        "{} differences\n{}",
        differing.len(),
        differing.join("\n")
    );
}

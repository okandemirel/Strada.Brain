//! `strada status`, over files and health answers of odd shapes, as
//! `rust/fixtures/sb-app/W10-SET1/heldout-status.ts` recorded it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use std::fs;
use std::rc::Rc;

use sb_app::core::status_report::{GatherOptions, gather_status_report, render_status_report};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::Task;
use w10_set1_world::{Once, settled};

struct Health(Value);

impl Fetch for Health {
    fn fetch(&self, _url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        let Value::Object(health) = &self.0 else {
            panic!("no object")
        };
        let text = |key: &str| {
            health
                .get(key)
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy)
        };
        if let Some(message) = text("refuse") {
            return settled(Err(Thrown::type_error(message.as_str())));
        }
        let status = health.get("status").and_then(Value::as_number).unwrap();
        let body: Rc<dyn BodyStream> = Once::of(&text("body").unwrap());
        settled(Ok(Response::new(status, Headers::new(), Some(body))))
    }
}

#[test]
fn every_odd_read_out() {
    let fixtures = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W10-SET1"
    );
    let recorded =
        json::parse(&sb_replay::read_to_string(format!("{fixtures}/heldout-status.json")).unwrap());
    let Value::Object(recorded) = &recorded.unwrap() else {
        panic!("no object")
    };
    let now = recorded.get("now").and_then(Value::as_number).unwrap();
    let Some(Value::Array(cases)) = recorded.get("cases") else {
        panic!("no cases")
    };
    let mut differing = Vec::new();
    for case in cases {
        let Value::Object(case) = case else {
            panic!("no object")
        };
        let name = case.get("name").and_then(Value::as_str).unwrap();
        let temp = TempDir::new().unwrap();
        let dir = temp.path().to_string();
        let Some(Value::Object(files)) = case.get("files") else {
            panic!("no files")
        };
        for (file, text) in files.iter() {
            let path = format!("{dir}/{}", file.to_string_lossy());
            fs::write(path, text.as_str().unwrap().to_string_lossy()).unwrap();
        }
        if let Some(Value::Array(dirs)) = case.get("dirs") {
            for name in dirs {
                let name = name.as_str().unwrap().to_string_lossy();
                fs::create_dir(format!("{dir}/{name}")).unwrap();
            }
        }
        let health = case.get("health").unwrap().clone();
        let url = match &health {
            Value::Object(o) => o
                .get("url")
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy),
            _ => None,
        };
        let options = GatherOptions {
            memory_db_path: dir.clone(),
            install_root: dir.clone(),
            health_url: url,
            now: Some(now),
            fetch: Some(Rc::new(Health(health))),
            ..GatherOptions::default()
        };
        let report = sb_rt::run(async move { gather_status_report(&options).await }).unwrap();
        let name = name.to_string_lossy();
        let expected = match case.get("lines") {
            Some(Value::Array(lines)) => lines,
            _ => {
                let error = case.get("error").and_then(Value::as_str).unwrap();
                let got = render_status_report(&report).map_err(|e| e.to_string());
                if got != Err(error.to_string_lossy()) {
                    differing.push(format!(
                        "[{name}]\n  expected {error:?}\n  got      {got:?}"
                    ));
                }
                continue;
            }
        };
        let lines = match render_status_report(&report) {
            Ok(lines) => lines,
            Err(error) => {
                differing.push(format!("[{name}] threw {error}"));
                continue;
            }
        };
        // The folder is put back as recorded; a lone half of a surrogate pair stays as it is.
        let dir: Vec<u16> = dir.encode_utf16().collect();
        let masked = |line: &JsString| {
            let mut units = line.units().to_vec();
            while let Some(at) = units.windows(dir.len()).position(|w| w == dir) {
                units.splice(at..at + dir.len(), "<DIR>".encode_utf16());
                // `path.join` below the folder, written with the recording's separator.
                if cfg!(windows) && units.get(at + 5) == Some(&u16::from(b'\\')) {
                    units[at + 5] = u16::from(b'/');
                }
            }
            JsString::from_units(units)
        };
        let got: Vec<JsString> = lines.iter().map(masked).collect();
        let expected: Vec<JsString> = expected
            .iter()
            .map(|l| l.as_str().unwrap().clone())
            .collect();
        if got != expected {
            differing.push(format!(
                "[{name}]\n  expected {expected:?}\n  got      {got:?}"
            ));
        }
    }
    assert!(
        differing.is_empty(),
        "{} differences\n{}",
        differing.len(),
        differing.join("\n")
    );
}

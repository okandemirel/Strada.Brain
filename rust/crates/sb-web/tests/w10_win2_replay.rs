//! The checker's recorded inputs where Windows differs (`fixtures/sb-web/W10-WIN2`): the workspace
//! routes, the static files and the attachment store.
//!
//! Many answers turn on the letter case of names, as Linux and Windows each have it; macOS, which
//! tells no `a` from `A`, has no recording.
#![cfg(not(target_os = "macos"))]
#![allow(clippy::unwrap_used)]

mod common;
mod w10_web2_ws_support;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use common::TempDir;
use common::web::{Reply, Setup, TestPortal, get};
use sb_js::json::{Object, Value};
use sb_js::path;
use sb_js::uri::encode_uri_component;
use sb_replay::{Case, Outcome, assert_replay};
use sb_sqlite::Db;
use sb_web::channels::web::web_attachment_store::{
    AttachmentStoreOptions, AttachmentToStore, WebAttachmentStore, attachment_spool_dir,
};
use sb_web::dashboard::workspace_routes::{PathApi, handle_workspace_route, is_path_safe};
use w10_web2_ws_support::{request, route};

/// The recorder's `maskDir`: only the folder itself is named, in each way Windows spells it; what
/// follows it stays as it was written.
fn mask_dir(text: &str, dir: &str, token: &str) -> String {
    if !cfg!(windows) {
        return text.replace(dir, token);
    }
    let in_json = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let (drive, rest) = dir.split_at(1);
    [drive.to_ascii_uppercase(), drive.to_ascii_lowercase()]
        .iter()
        .map(|drive| format!("{drive}{rest}"))
        .flat_map(|d| {
            let once = in_json(&d);
            [in_json(&once), once, d.replace('\\', "/"), d]
        })
        .fold(text.to_owned(), |text, spelled| {
            text.replace(&spelled, token)
        })
}

/// The folders, as `record.ts` builds them.
struct Places {
    _dir: TempDir,
    base: String,
    root: String,
}

impl Places {
    fn new() -> Self {
        let dir = TempDir::new("w10win2-");
        let base = dir.path();
        let root = path::join(&[&base, "project"]);
        for file in [
            "project/Assets/Game.cs",
            "project/Assets/zeta/x.txt",
            "project/Assets/Alpha.cs",
            "project/Assets/beta.cs",
            "project/Assets/_x.cs",
            "project/Docs/readme.md",
            "project/a b.txt",
            "project/.env",
            "project/node_modules/p/i.js",
            "project/big.bin",
            "outside/o.txt",
            "static/index.html",
            "static/assets/app.js",
            "static/assets/style.CSS",
            "static/favicon.ico",
            "static/noext",
            "static-else/x.js",
            "secret.txt",
        ] {
            let at = path::join(&[&base, file]);
            std::fs::create_dir_all(path::dirname(&at)).unwrap();
            std::fs::write(at, format!("<{file}>")).unwrap();
        }
        std::fs::write(path::join(&[&base, "taken"]), "").unwrap();
        for (target, link) in [
            (path::join(&[&base, "outside"]), "away"),
            (path::join(&[&root, "Docs"]), "docs-link"),
            (path::join(&[&root, ".env"]), "plain.txt"),
        ] {
            sb_log::node_fs::symlink(&target, &path::join(&[&root, link])).unwrap();
        }
        Self {
            _dir: dir,
            base,
            root,
        }
    }

    fn here(&self, text: &str) -> String {
        // `$V` is the drive of the project on Windows, as `record.ts` has it.
        let drive = match self.root.chars().next() {
            Some(first) if cfg!(windows) => first.to_string(),
            _ => "C".to_owned(),
        };
        text.replace("$V", &drive)
            .replace("$T", &self.root)
            .replace("$B", &self.base)
    }

    fn masked(&self, text: &str) -> Value {
        let drive = match self.root.chars().next() {
            Some(first) if cfg!(windows) => first.to_string(),
            _ => "C".to_owned(),
        };
        mask_dir(&mask_dir(text, &self.root, "$T"), &self.base, "$B")
            .replace(&format!("\"path\":\"{drive}:"), "\"path\":\"$V:")
            .as_str()
            .into()
    }

    fn answered(&self, reply: &Reply) -> Value {
        object(vec![
            ("status", Value::Number(f64::from(reply.status))),
            (
                "type",
                reply
                    .header("content-type")
                    .map_or(Value::Null, Value::from),
            ),
            ("body", self.masked(&reply.text())),
        ])
    }
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    Value::Object(out)
}

/// What `call` answers on a runtime of its own.
fn on_runtime<T: 'static>(call: impl Future<Output = T> + 'static) -> T {
    let got: Rc<RefCell<Option<T>>> = Rc::default();
    let sink = got.clone();
    sb_rt::run(async move {
        let value = call.await;
        *sink.borrow_mut() = Some(value);
    })
    .unwrap();
    got.take().unwrap()
}

fn workspace(places: &Places, kind: &str, asked: &str) -> Value {
    let root = places.root.clone();
    let asked = encode_uri_component(&places.here(asked).as_str().into()).unwrap();
    let url = format!("/api/workspace/{kind}?path={asked}");
    let reply = on_runtime(async move {
        let server = route(move |exchange| {
            handle_workspace_route(&exchange.req.url, "GET", exchange, Some(&root))
        });
        request(&server, "GET", &url, &[]).await
    });
    places.answered(&reply)
}

fn static_file(places: &Places, url: &str) -> Value {
    let (dir, url) = (path::join(&[&places.base, "static"]), url.to_owned());
    let reply = on_runtime(async move {
        let portal = TestPortal::new(Setup::default());
        portal.channel.set_static_dir(dir);
        get(portal.port, &url, &[]).await
    });
    places.answered(&reply)
}

fn attach(places: &Places, input: &Value) -> Value {
    let of = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy()
    };
    let Some(Value::Number(inline)) = input.get("inline") else {
        panic!("no inline")
    };
    let options = AttachmentStoreOptions {
        max_entries: 10.0,
        max_inline_bytes: *inline,
        retain_dir: Some(path::join(&[&places.base, &of("spool")])),
        ..AttachmentStoreOptions::default()
    };
    let store = WebAttachmentStore::new(Db::spawn().unwrap(), options).unwrap();
    let attachment = AttachmentToStore {
        name: "n".to_owned(),
        path: Some(places.here(&of("path"))),
        ..AttachmentToStore::default()
    };
    let token = store.register(&attachment).unwrap();
    let entry = store.get(&token).unwrap().unwrap();
    let opened = store.open_stored_file(&entry).map(|file| file.size_bytes);
    let out = object(vec![
        (
            "path",
            entry
                .path
                .as_ref()
                .map_or(Value::Null, |p| places.masked(&p.replace(&token, "TOKEN"))),
        ),
        ("retained", Value::Bool(entry.retained)),
        (
            "data",
            entry
                .data
                .as_ref()
                .map_or(Value::Null, |d| String::from_utf8_lossy(d).as_ref().into()),
        ),
        ("size", entry.size_bytes.map_or(Value::Null, Value::Number)),
        (
            "checksum",
            entry.checksum.as_deref().map_or(Value::Null, Value::from),
        ),
        ("opens", opened.map_or(Value::Null, Value::Number)),
    ]);
    store.close().unwrap();
    out
}

#[test]
fn recorded_cases_replay() {
    w10_web2_ws_support::logger();
    let places = Rc::new(Places::new());
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-web/W10-WIN2/cases.json");
    let run = |case: &Case| {
        let input = || case.input.as_str().unwrap().to_string_lossy();
        Outcome::ok(match case.op.as_str() {
            "safe" => {
                let result = is_path_safe(&places.here(&input()), &places.root, PathApi::native());
                let mut out = vec![
                    ("safe", Value::Bool(result.safe)),
                    ("resolved", places.masked(&result.resolved)),
                ];
                out.extend(result.error.map(|e| ("error", places.masked(&e))));
                object(out)
            }
            "file" | "files" => workspace(&places, &case.op, &input()),
            "static" => static_file(&places, &input()),
            "spool" => attachment_spool_dir(&input()).map_or(Value::Null, |d| d.as_str().into()),
            "attach" => {
                let (places, input) = (places.clone(), case.input.clone());
                on_runtime(async move { attach(&places, &input) })
            }
            other => panic!("no op {other}"),
        })
    };
    assert_replay(&file, run);
}

//! The developer checks of W11-DEV1 against what the original scripts did in the same worlds
//! (`rust/fixtures/sb-devtools/W11-DEV1/record.ts`). `SB_DEVTOOLS_DEV1_FIXTURE` names another
//! recording.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use sb_js::Regex;
use sb_js::json::{Object, Value, parse};
use sb_log::node_fs::{canonicalize, set_mode};
use sb_replay::TempDir;
use sb_replay::sink::{Body, Reply, Sink};
use sha2::{Digest, Sha256};

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-devtools/W11-DEV1")
}

fn recorded() -> Value {
    let file = std::env::var_os("SB_DEVTOOLS_DEV1_FIXTURE")
        .map_or_else(|| fixture_dir().join("cases.json"), PathBuf::from);
    parse(&sb_replay::read_to_string(file).unwrap()).unwrap()
}

fn text(value: &Value, key: &str) -> Option<String> {
    Some(value.get(key)?.as_str()?.to_string_lossy())
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

fn pairs(value: &Value, key: &str) -> Vec<(String, Value)> {
    value
        .get(key)
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.to_string_lossy(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn put(root: &str, rel: &str, content: &str) {
    let file = format!("{root}/{rel}");
    fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

const DIST_STUBS: [&str; 8] = [
    "agents/providers/provider-registry.js",
    "agents/providers/provider.interface.js",
    "agents/providers/model-intelligence.js",
    "utils/logger.js",
    "common/env-proxy.js",
    "assets-local/local-model-runner.js",
    "assets-local/model-catalog.js",
    "assets-local/weights-lock.js",
];

/// What libuv gives every child on Windows whatever environment it is handed, as the original's
/// recorder did: without `SystemRoot` no socket opens, and each call waits out its two minutes.
fn libuv_env() -> impl Iterator<Item = (&'static str, std::ffi::OsString)> {
    [
        "SystemRoot",
        "SystemDrive",
        "windir",
        "TEMP",
        "TMP",
        "USERPROFILE",
    ]
    .into_iter()
    .filter(|_| cfg!(windows))
    .filter_map(|name| Some((name, std::env::var_os(name)?)))
}

/// `text` with `/` for the separators, which Windows prints as `\`, doubled inside JSON. The
/// cases were recorded on Unix; applied to both sides of a comparison.
fn slashes(text: &str) -> String {
    if cfg!(windows) {
        text.replace(r"\\", "/").replace('\\', "/")
    } else {
        text.to_owned()
    }
}

struct World {
    _temp: TempDir,
    root: String,
}

impl World {
    fn new(case: &Value) -> World {
        let temp = TempDir::new().unwrap();
        let root = canonicalize(temp.path()).unwrap();
        let root = root.to_str().unwrap().to_owned();
        for dir in ["tmp", "home"] {
            fs::create_dir_all(format!("{root}/{dir}")).unwrap();
        }
        put(
            &root,
            "package.json",
            "{\"name\":\"strada-brain\",\"version\":\"1.2.3\",\"type\":\"module\"}\n",
        );
        if case.get("nodist").is_none() {
            for rel in DIST_STUBS {
                put(&root, &format!("dist/{rel}"), "");
            }
        }
        let python = fs::read_to_string(fixture_dir().join("worlds/python")).unwrap();
        for (rel, content) in pairs(case, "files") {
            let content = content.as_str().unwrap().to_string_lossy();
            match content.strip_prefix("@python:") {
                Some(mode) => {
                    put(
                        &root,
                        &rel,
                        &python.replace("MODE=__MODE__", &format!("MODE={mode}")),
                    );
                    set_mode(format!("{root}/{rel}"), 0o755).unwrap();
                }
                None => put(&root, &rel, &content.replace("<ROOT>", &root)),
            }
        }
        for dir in list(case, "dirs") {
            let dir = dir.as_str().unwrap().to_string_lossy();
            fs::create_dir_all(format!("{root}/{dir}")).unwrap();
        }
        World { _temp: temp, root }
    }

    fn run(
        &self,
        command: &str,
        args: &[String],
        env: &[(String, String)],
    ) -> (Option<i32>, String, String) {
        let root = &self.root;
        // Node asks `TEMP` for the temporary folder on Windows, `TMPDIR` elsewhere.
        let temp = env
            .iter()
            .find(|(name, _)| name == "TMPDIR")
            .map_or("<ROOT>/tmp", |(_, value)| value.as_str());
        let windows_temp = cfg!(windows).then(|| ("TEMP", temp.replace("<ROOT>", root)));
        let ran = Command::new(env!("CARGO_BIN_EXE_strada-dev"))
            .arg(command)
            .args(args.iter().map(|a| a.replace("<ROOT>", root)))
            .current_dir(root)
            .env_clear()
            .env("PATH", format!("{root}/bin:/usr/bin:/bin"))
            .env("HOME", format!("{root}/home"))
            .env("TMPDIR", format!("{root}/tmp"))
            .env("TZ", "UTC")
            .env("LANG", "en_US.UTF-8")
            .env("STRADA_DEV_REPO_ROOT", root)
            .envs(libuv_env())
            .envs(env.iter().map(|(k, v)| (k, v.replace("<ROOT>", root))))
            .envs(windows_temp)
            .output()
            .unwrap();
        (
            ran.status.code(),
            String::from_utf8_lossy(&ran.stdout).into_owned(),
            String::from_utf8_lossy(&ran.stderr).into_owned(),
        )
    }

    fn mask(&self, text: &str) -> String {
        let mut out = text.replace(&self.root, "<ROOT>");
        // A Windows path inside JSON has its backslashes doubled.
        if cfg!(windows) {
            out = out.replace(&self.root.replace('\\', r"\\"), "<ROOT>");
        }
        for (pattern, with) in [
            (
                r"(strada-(?:retr|live-weights|live-providers)-)[A-Za-z0-9]{6}",
                "$1XXXXXX",
            ),
            (r" in \d+ s\b", " in N s"),
            (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "<TIME>"),
            (r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d", "<TIME>"),
        ] {
            out = Regex::new(pattern, "g")
                .unwrap()
                .replace(&out, with)
                .unwrap();
        }
        out
    }
}

fn walk(dir: &Path, prefix: &str, into: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.path().is_dir() {
            walk(&entry.path(), &format!("{name}/"), into);
        } else {
            into.push(name);
        }
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort();
    out
}

fn sha(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn digest(dir: &str) -> Value {
    let dir = Path::new(dir);
    if !dir.exists() {
        return Value::Null;
    }
    let rels = names(dir);
    let lines: String = rels
        .iter()
        .map(|rel| format!("{rel}\0{}\n", sha(&fs::read(dir.join(rel)).unwrap())))
        .collect();
    let mut out = Object::new();
    out.insert("files", Value::Number(rels.len() as f64));
    out.insert("sha256", Value::from(sha(lines.as_bytes()).as_str()));
    Value::Object(out)
}

fn strings(case: &Value, key: &str) -> Vec<String> {
    list(case, key)
        .iter()
        .map(|v| v.as_str().unwrap().to_string_lossy())
        .collect()
}

fn env_of(case: &Value) -> Vec<(String, String)> {
    pairs(case, "env")
        .into_iter()
        .map(|(k, v)| (k, v.as_str().unwrap().to_string_lossy()))
        .collect()
}

fn same<T: PartialEq + std::fmt::Debug>(
    differences: &mut Vec<String>,
    case: &str,
    what: &str,
    got: &T,
    want: &T,
) {
    if got != want {
        differences.push(format!("{case}: {what}\n  got  {got:?}\n  want {want:?}"));
    }
}

/// The recorded stdout, stderr, exit code, files and digest of one run.
fn compare(
    differences: &mut Vec<String>,
    world: &World,
    case: &Value,
    ran: (Option<i32>, String, String),
    clean: &dyn Fn(String) -> String,
) {
    let name = text(case, "name").unwrap();
    let (code, out, err) = ran;
    let want_code = case
        .get("code")
        .and_then(Value::as_number)
        .map(|n| n as i32);
    same(differences, &name, "exit code", &code, &want_code);
    let out = slashes(&clean(world.mask(&out)));
    same(
        differences,
        &name,
        "stdout",
        &out,
        &slashes(&text(case, "stdout").unwrap()),
    );
    match text(case, "error") {
        Some(want) => {
            let line = world.mask(err.lines().next().unwrap_or(""));
            same(
                differences,
                &name,
                "error",
                &slashes(&line),
                &slashes(&want),
            );
        }
        None => same(
            differences,
            &name,
            "stderr",
            &slashes(&world.mask(&err)),
            &slashes(&text(case, "stderr").unwrap()),
        ),
    }
    for (rel, want) in pairs(case, "after") {
        let file = format!("{}/{rel}", world.root);
        let file = Path::new(&file);
        let got = if !file.exists() {
            None
        } else if file.is_dir() {
            Some(world.mask(&names(file).join("\n")))
        } else {
            let content = String::from_utf8_lossy(&fs::read(file).unwrap()).into_owned();
            Some(clean(world.mask(&content)))
        };
        // A temporary directory's name is random on both sides.
        let want = want
            .as_str()
            .map(|w| slashes(&world.mask(&w.to_string_lossy())));
        let got = got.map(|g| slashes(&g));
        same(differences, &name, &rel, &got, &want);
    }
}

/// Every case of `group`, run as `strada-dev <command>`.
fn replay(group: &str, command: &str) {
    let recorded = recorded();
    let cases = list(&recorded, group);
    assert!(!cases.is_empty());
    let mut differences = Vec::new();
    for case in cases {
        // On Windows the weights check refuses every run without `--phase` once its arguments
        // and `dist/` pass (its venv layout is POSIX, and its `python3` here is `/bin/sh`).
        // Those cases are left out of the Windows list.
        #[cfg(windows)]
        if command == "live-verify-weights" {
            let name = text(case, "name").unwrap();
            if !["bad-argument", "missing-value", "no-dist"].contains(&name.as_str())
                && !name.starts_with("adopt-")
            {
                continue;
            }
        }
        let world = World::new(case);
        if case.get("corpus") == Some(&Value::Bool(true)) {
            let (code, _, err) = world.run("make-corpus", &[], &[]);
            assert_eq!(code, Some(0), "{err}");
        }
        let ran = world.run(command, &strings(case, "argv"), &env_of(case));
        compare(&mut differences, &world, case, ran, &|t| t);
        if let Some(rel) = text(case, "digest") {
            let name = text(case, "name").unwrap();
            let got = digest(&format!("{}/{rel}", world.root));
            same(
                &mut differences,
                &name,
                "digest",
                &got,
                case.get("digested").unwrap(),
            );
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_corpus_is_the_originals_byte_for_byte() {
    replay("corpus", "make-corpus");
}

#[test]
fn the_memory_index_is_the_originals() {
    replay("memory", "memory-index");
}

#[test]
fn retrieval_quality_scores_as_the_original() {
    replay("retrieval", "retrieval-quality");
}

#[test]
fn the_weights_check_runs_as_the_original() {
    replay("weights", "live-verify-weights");
}

/// The per-run code of the tool check, wherever the output shows it.
fn mask_code(text: &str) -> String {
    let mut out = text.to_owned();
    for (pattern, with) in [
        (
            r#"(value |\bis |answered "[^"]*?|replied "[^"]*?)\b\d{6}\b"#,
            "$1<CODE>",
        ),
        (r"\b[1-9]\d{5}\b", "<CODE>"),
    ] {
        out = Regex::new(pattern, "g")
            .unwrap()
            .replace(&out, with)
            .unwrap();
    }
    out
}

fn code_in(body: &str) -> Option<String> {
    let body = parse(body).ok()?;
    list(&body, "messages")
        .iter()
        .filter(|m| text(m, "role").as_deref() == Some("tool"))
        .find_map(|m| {
            let content = text(m, "content")?;
            (sb_js::len16(&content) == 6 && content.bytes().all(|b| b.is_ascii_digit()))
                .then_some(content)
        })
}

#[test]
fn the_provider_check_sends_and_prints_what_the_original_did() {
    let recorded = recorded();
    let providers = recorded.get("providers").unwrap();
    let mut differences = Vec::new();
    for case in list(providers, "played") {
        let name = text(case, "name").unwrap();
        let replies = list(case, "replies").to_vec();
        let requests = list(case, "requests");
        assert!(!requests.is_empty());
        let next = Arc::new(Mutex::new(0_usize));
        let sink = Sink::start(Box::new(move |request| {
            let mut next = next.lock().unwrap();
            let reply = replies.get(*next)?;
            *next += 1;
            let body = String::from_utf8_lossy(&request.body);
            let answer = text(reply, "body")?;
            let answer = match code_in(&body) {
                Some(code) => answer.replace("<CODE>", &code),
                None => answer,
            };
            Some(Reply {
                status: reply.get("status")?.as_number()? as u16,
                headers: vec![("content-type".to_owned(), text(reply, "type")?)],
                body: Body::Whole(answer.into_bytes()),
            })
        }))
        .unwrap();
        let world = World::new(case);
        let env: Vec<(String, String)> = env_of(case)
            .into_iter()
            .map(|(k, v)| (k, v.replace("<STUB>", &format!("{}/v1", sink.origin()))))
            .collect();
        let ran = world.run("live-verify-providers", &strings(case, "argv"), &env);
        let stub = format!("{}/v1", sink.origin());
        compare(&mut differences, &world, case, ran, &|t| {
            let t = t.replace(&stub, "<STUB>");
            if requests
                .iter()
                .any(|r| text(r, "body").unwrap().contains("<CODE>"))
            {
                mask_code(&t)
            } else {
                t
            }
        });
        let sent = sink.take();
        same(
            &mut differences,
            &name,
            "request count",
            &sent.len(),
            &requests.len(),
        );
        for (i, (got, want)) in sent.iter().zip(requests).enumerate() {
            let what = |part: &str| format!("request {i} {part}");
            let body = String::from_utf8_lossy(&got.body).into_owned();
            let body = match code_in(&body) {
                Some(code) => body.replace(&code, "<CODE>"),
                None => body,
            };
            same(
                &mut differences,
                &name,
                &what("body"),
                &body,
                &text(want, "body").unwrap(),
            );
            same(
                &mut differences,
                &name,
                &what("line"),
                &format!("{} {}", got.method, got.target),
                &format!(
                    "{} {}",
                    text(want, "method").unwrap(),
                    text(want, "url").unwrap()
                ),
            );
            let headers = want.get("headers").unwrap();
            for header in ["authorization", "content-type"] {
                same(
                    &mut differences,
                    &name,
                    &what(header),
                    &got.header(header).map(str::to_owned),
                    &text(headers, header),
                );
            }
            same(
                &mut differences,
                &name,
                &what("session header"),
                &got.header("x-opencode-session")
                    .is_some_and(|s| !s.is_empty()),
                &(headers.get("session") == Some(&Value::Bool(true))),
            );
        }
    }
    for case in list(providers, "alone") {
        let world = World::new(case);
        let ran = world.run(
            "live-verify-providers",
            &strings(case, "argv"),
            &env_of(case),
        );
        compare(&mut differences, &world, case, ran, &|t| t);
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

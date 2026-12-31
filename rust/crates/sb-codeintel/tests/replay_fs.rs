//! What reads and writes the disk against cases recorded from the original
//! (`fixtures/sb-codeintel/W3-CI1/record-fs.ts`). One test: the process has one logger.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use common::*;
use sb_codeintel::agents::dotnet_project_presence::*;
use sb_codeintel::agents::tools::unity::meta_file_utils::*;
use sb_codeintel::intelligence::code_quality::{
    QualityError, analyze_project, format_quality_report,
};
use sb_codeintel::intelligence::unity_guid_resolver::*;
use sb_js::json::{self, Value};
use sb_js::jsre::RegExp;
use sb_log::{create_logger, get_logger};
use sb_replay::{Case, Outcome, TempDir, object, to_number};

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}

/// The 32-hex runs of a text, at whatever place.
fn guids(text: &str, mut each: impl FnMut(&str) -> String) -> String {
    let mut re = RegExp::from_str("[0-9a-fA-F]{32}", "g").unwrap();
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out: Vec<u16> = Vec::new();
    let mut from = 0;
    while let Some(m) = re.try_exec(&units).unwrap() {
        out.extend_from_slice(&units[from..m.index]);
        let found = String::from_utf16_lossy(m.as_slice(&units));
        out.extend(each(&found).encode_utf16());
        from = m.end;
    }
    out.extend_from_slice(&units[from..]);
    String::from_utf16_lossy(&out)
}

struct World {
    root: String,
    written: HashSet<String>,
    seen: Vec<Value>,
    presences: HashMap<String, DotnetProjectPresence>,
    logged: usize,
}

impl World {
    fn at(&self, path: &str) -> String {
        path.replace("$T", &self.root)
    }

    fn mask(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => {
                let s = portable(&s.to_string_lossy(), &self.root);
                Value::from(
                    guids(&s, |g| {
                        if g.bytes().any(|b| b.is_ascii_uppercase()) || self.written.contains(g) {
                            g.to_owned()
                        } else {
                            "<minted>".to_owned()
                        }
                    })
                    .as_str(),
                )
            }
            Value::Array(items) => Value::Array(items.iter().map(|v| self.mask(v)).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, v)| (k.clone(), self.mask(v))).collect())
            }
            other => other.clone(),
        }
    }

    fn logs(&mut self) -> Value {
        let all = get_logger().unwrap().ring_buffer();
        let fresh = array(all.get(self.logged..).unwrap_or_default(), |e| {
            Value::Array(vec![
                s(e.level.name()),
                j(&e.message),
                e.meta.clone().map_or(Value::Null, Value::Object),
            ])
        });
        self.logged = all.len();
        fresh
    }

    fn call(&mut self, result: Result<Value, (String, String)>) {
        let log = self.logs();
        let entry = match result {
            Ok(value) => object([("ok", value), ("log", log)]),
            Err((name, message)) => object([
                ("err", Value::Array(vec![s(&name), s(&message)])),
                ("log", log),
            ]),
        };
        let entry = self.mask(&entry);
        self.seen.push(entry);
    }
}

fn error(message: String) -> (String, String) {
    ("Error".to_owned(), message)
}

fn scan_value(scan: &GuidScanResult) -> Value {
    object([
        ("references", references(&scan.references)),
        ("scannedRoots", array(&scan.scanned_roots, |r| s(r))),
        ("incomplete", array(&scan.incomplete, |r| s(r))),
    ])
}

fn references(list: &[GuidReference]) -> Value {
    array(list, |r| {
        object([
            ("filePath", s(&r.file_path)),
            ("lineNumber", n(r.line_number)),
            ("guid", s(&r.guid)),
        ])
    })
}

fn safety(r: &SafetyCheckResult) -> Value {
    sparse(vec![
        ("safe", Some(b(r.safe))),
        ("guid", Some(r.guid.as_deref().map_or(Value::Null, s))),
        ("references", Some(references(&r.references))),
        ("warning", r.warning.as_deref().map(s)),
        ("scannedRoots", Some(array(&r.scanned_roots, |t| s(t)))),
        (
            "scannedFileTypes",
            Some(array(&r.scanned_file_types, |t| s(t))),
        ),
        (
            "scanIncomplete",
            r.scan_incomplete.as_ref().map(|l| array(l, |t| s(t))),
        ),
    ])
}

fn write_step(world: &mut World, path: &str, importer: &str, image: &Value) {
    let importer_kind = match importer {
        "TextureImporter" => AssetImporter::TextureImporter,
        "ModelImporter" => AssetImporter::ModelImporter,
        _ => AssetImporter::AudioImporter,
    };
    let template = |guid: &str| {
        format!(
            "fileFormatVersion: 2\nguid: {guid}\n{importer}:\n  textureType: 8\n  spriteMode: 1\n"
        )
    };
    let options = ImporterMetaOptions {
        image: (*image != Value::Null).then(|| ImageSize {
            width: to_number(image.get("width").unwrap()),
            height: to_number(image.get("height").unwrap()),
        }),
    };
    let result = write_importer_meta(path, importer_kind, &template, options)
        .map(|r| {
            sparse(vec![
                ("guid", Some(s(&r.guid))),
                ("kept", Some(b(r.kept))),
                ("reason", r.reason.as_deref().map(s)),
            ])
        })
        .map_err(|e| match e.to_string() {
            // The port's callers read the message only.
            message if message.starts_with("The argument '") => ("TypeError".to_owned(), message),
            message => error(message),
        });
    world.call(result);
    let read = match std::fs::read(path) {
        Ok(bytes) => Ok(s(&String::from_utf8_lossy(&bytes))),
        // Windows refuses the open of a folder; Node opens it and fails the read.
        Err(e)
            if e.kind() == std::io::ErrorKind::IsADirectory
                || cfg!(windows) && std::path::Path::new(path).is_dir() =>
        {
            Err(error(
                "EISDIR: illegal operation on a directory, read".to_owned(),
            ))
        }
        Err(_) if path.contains('\0') => Err((
            "TypeError".to_owned(),
            sb_log::node_fs::null_byte_path("path", path),
        )),
        Err(e) => Err(error(format!(
            "{}, open '{path}'",
            sb_log::node_fs::reason(&e)
        ))),
    };
    world.call(read);
}

fn step(world: &mut World, step: &[Value]) {
    let op = text(&step[0]);
    let arg = |i: usize| text(&step[i]);
    let under = |world: &World, i: usize| PathBuf::from(&world.root).join(arg(i));
    let make_parent = |p: &PathBuf| std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    match op.as_str() {
        "file" | "bytes" => {
            let path = under(world, 1);
            make_parent(&path);
            let content = if op == "file" {
                arg(2).into_bytes()
            } else {
                let bytes = step[2].as_array().unwrap();
                bytes.iter().map(|v| to_number(v) as u8).collect()
            };
            std::fs::write(path, content).unwrap();
        }
        "sparse" => {
            let path = under(world, 1);
            make_parent(&path);
            let mut file = std::fs::File::create(path).unwrap();
            if let Some(start) = step.get(3).and_then(Value::as_str) {
                std::io::Write::write_all(&mut file, start.to_string_lossy().as_bytes()).unwrap();
            }
            file.set_len(to_number(&step[2]) as u64).unwrap();
        }
        "cwd" => std::env::set_current_dir(world.at(&arg(1))).unwrap(),
        "dir" => std::fs::create_dir_all(under(world, 1)).unwrap(),
        "link" => {
            let path = under(world, 2);
            make_parent(&path);
            sb_log::node_fs::symlink(&world.at(&arg(1)), path.to_str().unwrap()).unwrap();
        }
        "remove" => {
            let path = under(world, 1);
            if path.is_dir() {
                std::fs::remove_dir_all(path).unwrap();
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
        "meta" => {
            let got = should_generate_meta(&world.at(&arg(1)), &world.at(&arg(2)));
            world.call(Ok(b(got)));
        }
        "writeMeta" => write_step(world, &world.at(&arg(1)).clone(), &arg(2), &step[3]),
        "dotnet" => {
            let got = has_dotnet_project_file(&world.at(&arg(1)));
            world.call(Ok(b(got)));
        }
        "presence" => {
            let path = world.at(&arg(1));
            let got = world
                .presences
                .entry(arg(1))
                .or_insert_with(|| DotnetProjectPresence::new(path))
                .check();
            world.call(Ok(b(got)));
        }
        "guid" => {
            let path = world.at(&arg(1));
            let got = sb_rt::run(async move { extract_guid(&path).await }).unwrap();
            world.call(Ok(got.as_deref().map_or(Value::Null, s)));
        }
        "scan" => {
            let (path, guid) = (world.at(&arg(1)), arg(2));
            let (depth, max) = (to_number(&step[3]) as usize, to_number(&step[4]) as usize);
            let got =
                sb_rt::run(async move { scan_guid_references(&path, &guid, depth, max).await })
                    .unwrap();
            world.call(Ok(scan_value(&got)));
        }
        "safe" => {
            let (project, file) = (world.at(&arg(1)), arg(2));
            let got = sb_rt::run(async move {
                check_safe_to_delete(&project, &file)
                    .await
                    .map_err(|e| e.message)
            })
            .unwrap();
            world.call(got.map(|r| safety(&r)).map_err(error));
        }
        "analyze" => {
            let project = world.at(&arg(1));
            let got = sb_rt::run(async move {
                analyze_project(&project)
                    .await
                    .map(std::rc::Rc::new)
                    .map_err(|e| match e {
                        QualityError::Js(e) => (format!("{:?}", e.kind), e.message),
                        other => error(other.to_string()),
                    })
            })
            .unwrap();
            let result =
                got.map(|r| Value::Array(vec![project_report(&r), j(&format_quality_report(&r))]));
            world.call(result);
        }
        other => panic!("no such step: {other}"),
    }
}

/// The recording is Linux's, where `join` writes `/`. Its only backslashes are those of a NUL
/// in a message (`\x00`), so on Windows every other one is a separator, read back as `/`.
fn portable(text: &str, root: &str) -> String {
    if !cfg!(windows) {
        return text.replace(root, "$T");
    }
    // A message that quotes a value doubles its backslashes.
    text.replace(&root.replace('\\', "\\\\"), "$T")
        .replace(root, "$T")
        .replace("\\\\", "/")
        .replace('\\', "/")
        .replace("/x00", "\\x00")
}

fn is_analysis(case: &str) -> bool {
    case == "analyze" || case.starts_with("random-analyze-")
}

/// The order in which the quality analyzer meets the files is the file system's: NTFS does not
/// sort names by their bytes as the recorded walk did. On Windows an analysis is compared by
/// what each file got: the files by path, without the lists that are cut off in walk order
/// (`topIssues`, `worstFiles`) and without the printed report.
fn in_any_order(value: &Value) -> Value {
    match value {
        Value::Array(items) => match items.as_slice() {
            [report, Value::String(_)] if report.get("fileReports").is_some() => {
                Value::Array(vec![in_any_order(report)])
            }
            _ => Value::Array(items.iter().map(in_any_order).collect()),
        },
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| !matches!(&*k.to_string_lossy(), "topIssues" | "worstFiles"))
                .map(|(k, v)| {
                    let v = in_any_order(v);
                    let v = match &v {
                        // Its keys are in the order the findings were met.
                        Value::Object(counts) if k.to_string_lossy() == "categoryBreakdown" => {
                            let mut keys: Vec<_> = counts.iter().collect();
                            keys.sort_by_key(|(key, _)| key.to_string_lossy());
                            Value::Object(
                                keys.into_iter()
                                    .map(|(key, count)| (key.clone(), count.clone()))
                                    .collect(),
                            )
                        }
                        _ => v,
                    };
                    let listed = matches!(
                        &*k.to_string_lossy(),
                        "fileReports" | "skippedFiles" | "log"
                    );
                    let v = match &v {
                        Value::Array(items) if listed => {
                            let mut items = items.clone();
                            items.sort_by_cached_key(|item| {
                                let by = item.get("filePath").unwrap_or(item);
                                json::stringify(by).unwrap()
                            });
                            Value::Array(items)
                        }
                        _ => v,
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A name longer than Linux takes is one Windows does not know at all.
fn as_windows_errors(value: &Value) -> Value {
    match value {
        // Any other text is kept as it is: a lone surrogate would not live through the copy.
        Value::String(s) if s.to_string_lossy().contains("ENAMETOOLONG") => Value::from(
            s.to_string_lossy()
                .replace("ENAMETOOLONG", "ENOENT")
                .as_str(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(as_windows_errors).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), as_windows_errors(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Takes the steps that only mean something on Unix, and their answers, out of a case: a
/// backslash in a file's name, which Windows reads as a separator.
fn without_unix_steps(case: &mut Case) {
    if case.name != "guid" {
        return;
    }
    let (Value::Array(steps), Outcome::Ok(Value::Array(answers))) =
        (&mut case.input, &mut case.expect)
    else {
        panic!("not a world");
    };
    let silent = |step: &Value| {
        let op = text(&step.as_array().unwrap()[0]);
        matches!(op.as_str(), "file" | "dir")
    };
    let at = steps
        .iter()
        .position(|step| {
            text(&step.as_array().unwrap()[step.as_array().unwrap().len() - 1]) == "Assets\\t.png"
        })
        .unwrap();
    let answer = steps[..at].iter().filter(|step| !silent(step)).count();
    steps.remove(at);
    answers.remove(answer);
}

fn run_world(input: &Value) -> Outcome {
    let temp = TempDir::new().unwrap();
    let mut written = HashSet::new();
    guids(&json::stringify(input).unwrap(), |g| {
        written.insert(g.to_lowercase());
        g.to_owned()
    });
    let mut world = World {
        root: temp.path(),
        written,
        seen: Vec::new(),
        presences: HashMap::new(),
        logged: get_logger().unwrap().ring_buffer().len(),
    };
    for one in input.as_array().unwrap() {
        step(&mut world, one.as_array().unwrap());
    }
    Outcome::Ok(Value::Array(world.seen))
}

#[test]
fn replay() {
    let log = TempDir::new().unwrap();
    create_logger("debug", &format!("{}/w3.log", log.path())).unwrap();
    let mine = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-codeintel/W3-CI1/fs.json");
    let file = std::env::var_os("SB_CODEINTEL_FS").map_or(mine, PathBuf::from);
    let mut cases = sb_replay::load(&file).unwrap();
    assert!(!cases.is_empty());
    // Recorded on Linux; see the recorder.
    if !cfg!(target_os = "linux") {
        cases.retain(|c| !c.name.starts_with("linux-"));
    }
    if cfg!(windows) {
        cases.iter_mut().for_each(without_unix_steps);
        for case in &mut cases {
            if let Outcome::Ok(expected) = &mut case.expect {
                *expected = as_windows_errors(expected);
                if is_analysis(&case.name) {
                    *expected = in_any_order(expected);
                }
            }
        }
    }
    let report = sb_replay::replay(&cases, |case| match case.op.as_str() {
        "world" => match run_world(&case.input) {
            Outcome::Ok(seen) if cfg!(windows) && is_analysis(&case.name) => {
                Outcome::Ok(in_any_order(&seen))
            }
            seen => seen,
        },
        "content" => Outcome::Ok(s(&generate_meta_content(
            "0123456789abcdef0123456789abcdef",
            &text(&case.input),
        ))),
        "folder" => Outcome::Ok(s(&generate_folder_meta_content(&text(&case.input)))),
        "metaPath" => Outcome::Ok(s(&meta_path_for(&text(&case.input)))),
        "types" => Outcome::Ok(array(guid_scan_file_types(), |t| s(&t))),
        other => panic!("no such op: {other}"),
    });
    assert!(report.failed == 0, "{report}");
}

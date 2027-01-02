//! The bundled skills and `create_skill` against cases recorded from the original.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod ext2;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ext2::{Folder, object, text};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_extensions::skills::bundled::system_info::Machine;
use sb_extensions::skills::bundled::{github_utils, system_info};
use sb_js::json::Value;
use sb_replay::{Case, Outcome, load_here, recorded_here, replay, slashed_outcome, to_number};

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn words(items: &[String]) -> Value {
    list(items.iter().map(|w| w.as_str().into()))
}

/// The lines of a search and the names of its skipped files stand in the file system's order:
/// both sides are compared with each block sorted.
fn unordered(value: &Value) -> Value {
    let Some(content) = value.get("content").and_then(Value::as_str) else {
        return value.clone();
    };
    let content = content.to_string_lossy();
    if !content.starts_with("Found ") || !content.contains(" match(es) for ") {
        return value.clone();
    }
    let blocks: Vec<String> = content
        .split("\n\n")
        .map(|block| {
            let mut lines: Vec<&str> = block.split('\n').collect();
            if let Some(body) = lines.get_mut(1..) {
                body.sort_unstable();
            }
            lines.join("\n")
        })
        .collect();
    let mut out = value.as_object().unwrap().clone();
    out.insert("content", Value::from(blocks.join("\n\n").as_str()));
    Value::Object(out)
}

/// On Windows `path.relative` lists with `\\`; the recording has `/`.
fn slashed_listing(value: &Value) -> Value {
    let Some(content) = value.get("content").and_then(Value::as_str) else {
        return value.clone();
    };
    let content = content.to_string_lossy();
    let lists = content.starts_with("Found ") || content.starts_with("No files were searched");
    if !cfg!(windows) || !lists {
        return value.clone();
    }
    // The first line repeats the pattern, and a match line its text after `:`: only the
    // paths are rewritten.
    let lines: Vec<String> = content
        .split('\n')
        .enumerate()
        .map(|(at, line)| {
            let slashed = |part: &str| part.replace('\\', "/");
            match line.split_once(':').filter(|_| line.contains(": ")) {
                _ if at == 0 => line.to_owned(),
                Some((path, text)) if !line.starts_with('[') => {
                    format!("{}:{text}", slashed(path))
                }
                _ => slashed(line),
            }
        })
        .collect();
    let mut out = value.as_object().unwrap().clone();
    out.insert("content", Value::from(lines.join("\n").as_str()));
    Value::Object(out)
}

/// Whether a case cannot be played on Windows: `gh` and `df` are `/bin/sh` stand-ins; in
/// `create-225` a file stands where a folder goes, which Windows calls `ENOENT`, so Node names
/// another path; and `files-1729` holds a newline in a file's name, which Windows has none of.
fn unix_only(case: &Case) -> bool {
    let stands_in = |name| case.input.get(name).is_some_and(|v| *v != Value::Null);
    match case.op.as_str() {
        "gh" => stands_in("gh"),
        "system" => stands_in("df"),
        _ => case.name == "create-225" || case.name == "files-1729",
    }
}

/// What Node on Windows says where the recording holds Linux's answer: the promised recursive
/// `mkdir` names the file in the way, a name too long is `ENOENT`, and `access` of a link to
/// itself succeeds, so the skill is taken to be there.
fn as_on_windows(case: &mut Case) {
    // The walk reads the folder with `opendir`, in the file system's order: NTFS hands `a.unity`
    // over before `deep`, where the recording's system came to it after the limit.
    if case.name == "files-1731" {
        let found = r#"{"content":"Found 1 scene(s):\na.unity\n\n[Scan limit reached — the list may be incomplete; narrow the directory]","isError":false}"#;
        case.expect = Outcome::Ok(sb_js::json::parse(found).unwrap());
        return;
    }
    // `access` answers for a link that leads nowhere: the skill is there, and nothing is written.
    if case.name == "create-226" {
        let exists = r#"{"result":{"content":"Skill 'k' already exists at $T/project/skills/k/SKILL.md. Remove it first to replace.","isError":true},"calls":[],"files":[null]}"#;
        case.expect = Outcome::Ok(sb_js::json::parse(exists).unwrap());
        return;
    }
    let (from, to) = match case.name.as_str() {
        // The path in the message is the joined one, shown as `util.inspect` shows it: with
        // Windows' separator, doubled.
        "create-2036" | "create-2037" => (r"ject/skills/k'", r"ject\\\\skills\\\\k'"),
        "create-2032" | "create-2033" => ("mkdir '$T/a-file/skills/k'", "mkdir '$T/a-file'"),
        "create-2074" => ("mkdir '$T/project/skills/k'", "mkdir '$T/project/skills'"),
        "create-1984" => (
            "ENAMETOOLONG: name too long",
            "ENOENT: no such file or directory",
        ),
        "create-2048" | "create-2049" => (
            "Failed to write skill: ELOOP: too many symbolic links encountered, open \
             '$T/project/skills/k/SKILL.md'",
            "Skill 'k' already exists at $T/project/skills/k/SKILL.md. Remove it first to \
             replace.",
        ),
        _ => return,
    };
    let Outcome::Ok(recorded) = &case.expect else {
        return;
    };
    let text = sb_js::json::stringify(recorded).unwrap();
    assert!(text.contains(from), "{}: {text}", case.name);
    case.expect = Outcome::Ok(sb_js::json::parse(&text.replace(from, to)).unwrap());
}

/// An input with the values JSON cannot hold in place of their `$js` marks.
fn decoded(value: &Value) -> Value {
    match value {
        Value::Array(items) => list(items.iter().map(decoded)),
        Value::Object(o) => match o.get("$js").and_then(Value::as_str) {
            Some(mark) if *mark == "undefined" => Value::Undefined,
            Some(_) => Value::Number(to_number(value)),
            None => Value::Object(o.iter().map(|(k, v)| (k.clone(), decoded(v))).collect()),
        },
        other => other.clone(),
    }
}

fn run(case: &Case) -> Outcome {
    let input = decoded(&case.input);
    let op = case.op.clone();
    let out = sb_rt::run(async move {
        // Only the web tools' timers are a matter of the case: the others wait for processes and
        // threads of their own.
        if op == "web" {
            sb_rt::use_virtual_time();
        }
        play(&op, &input).await
    })
    .unwrap();
    Outcome::Ok(out)
}

async fn play(op: &str, case: &Value) -> Value {
    let none = list([]);
    const NULL: &Value = &Value::Null;
    let get = |key| match case.get(key) {
        Some(value) => value,
        None => NULL,
    };
    let files = case.get("files").unwrap_or(&none);
    let tool = case.get("tool").map(text).unwrap_or_default();
    let input = ext2::members(get("input"));
    match op {
        "declarations" => ext2::declarations(&Folder::new(files)),
        "plain" => ext2::execute(ext2::plain_tool(&tool), input, ToolContext::default()).await,
        "files" => {
            let folder = Folder::new(files);
            let context = ToolContext {
                project_path: case
                    .get("project")
                    .map_or_else(|| folder.path("project"), |p| folder.fill(&text(p))),
                working_directory: folder.t.clone(),
                ..ToolContext::default()
            };
            let input = ext2::members(&folder.placed(get("input")));
            let result = ext2::execute(ext2::file_tool(&tool), input, context).await;
            slashed_listing(&folder.mask(&result))
        }
        "gh" => {
            let folder = Folder::new(files);
            let (exec, _) = folder.fake("gh", get("gh"));
            let context = ToolContext {
                project_path: match get("project") {
                    Value::Null => String::new(),
                    project => folder.fill(&text(project)),
                },
                ..ToolContext::default()
            };
            let tool = ext2::named(github_utils::tools(&exec), &tool);
            let result = ext2::execute(tool, input, context).await;
            folder.mask(&object(vec![
                ("result", result),
                ("calls", list(folder.runs().iter().map(|run| words(run)))),
            ]))
        }
        "system" => {
            let folder = Folder::new(files);
            let (exec, _) = folder.fake("df", get("df"));
            let machine: Rc<dyn Machine> = Rc::new(ext2::Facts(get("facts").clone()));
            let tool = ext2::named(system_info::tools(&machine, &exec), &tool);
            let result = ext2::execute(tool, input, ToolContext::default()).await;
            object(vec![
                ("result", result),
                (
                    "calls",
                    list(
                        folder
                            .runs()
                            .iter()
                            .map(|run| words(run.get(1..).unwrap_or_default())),
                    ),
                ),
            ])
        }
        "web" => {
            let web = ext2::Web::new(case);
            let tool = ext2::named(web.tools.clone(), &tool);
            let result = ext2::execute(tool, input, ToolContext::default()).await;
            object(vec![("result", result), ("trace", list(web.trace()))])
        }
        "create" => {
            let folder = Folder::new(files);
            let calls: Rc<RefCell<Vec<String>>> = Rc::default();
            let context = ToolContext {
                project_path: case
                    .get("project")
                    .map_or_else(|| folder.path("project"), |p| folder.fill(&text(p))),
                read_only: matches!(get("readOnly"), Value::Bool(true)),
                on_skill_created: match get("hot") {
                    Value::Null => None,
                    hot => Some(ext2::hot_load(folder.placed(hot), calls.clone())),
                },
                ..ToolContext::default()
            };
            let result = ext2::execute(ext2::create_tool(&folder), input, context).await;
            let read = case
                .get("read")
                .and_then(Value::as_array)
                .unwrap_or_default();
            let written = read.iter().map(|path| {
                std::fs::read(folder.path(&text(path))).map_or(Value::Null, |bytes| {
                    String::from_utf8_lossy(&bytes).as_ref().into()
                })
            });
            folder.mask(&object(vec![
                ("result", result),
                ("calls", words(&calls.borrow())),
                ("files", list(written)),
            ]))
        }
        other => panic!("no operation {other}"),
    }
}

/// A case with the order the file system decides taken out of both sides.
fn normalised(case: Case) -> Case {
    let expect = match &case.expect {
        Outcome::Ok(value) if case.op == "files" => Outcome::Ok(unordered(value)),
        other => other.clone(),
    };
    Case { expect, ..case }
}

#[test]
fn every_recorded_case_plays_the_same() {
    // Another fixture, for inputs made after the port was written.
    let other = std::env::var_os("SB_W7EXT2_FIXTURE").map(PathBuf::from);
    let recorded =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-extensions/W7-EXT2");
    let log = sb_replay::TempDir::new().unwrap();
    sb_log::logger::create_logger("error", &log.join("log")).unwrap();
    let fixtures = other.map_or_else(
        || {
            ["cases.json", "heldout.json", "checker.json"]
                .map(|f| recorded.join(f))
                .to_vec()
        },
        |other| vec![other],
    );
    let only = std::env::var("SB_CASE").ok();
    for fixture in fixtures.iter().filter(|f| sb_replay::exists(f)) {
        let here = recorded_here(fixture).unwrap();
        let run = |case: &Case| {
            let got = run(case);
            if cfg!(windows) {
                slashed_outcome(&got)
            } else {
                got
            }
        };
        let cases: Vec<Case> = load_here(fixture)
            .unwrap()
            .into_iter()
            .filter(|c| only.as_ref().is_none_or(|o| c.name.starts_with(o)))
            .filter(|c| !(cfg!(windows) && unix_only(c)))
            .map(|mut c| {
                if cfg!(windows) {
                    if !here.contains(&c.name) {
                        as_on_windows(&mut c);
                    }
                    c.expect = slashed_outcome(&c.expect);
                }
                c
            })
            .map(normalised)
            .collect();
        assert!(only.is_some() || !cases.is_empty());
        let report = replay(&cases, |case| match run(case) {
            Outcome::Ok(value) if case.op == "files" => Outcome::Ok(unordered(&value)),
            outcome => outcome,
        });
        if report.failed > 0 {
            // The report shows the first difference; every case that differs is named.
            let differ: Vec<&str> = cases
                .iter()
                .filter(|c| {
                    let alone = replay(std::slice::from_ref(*c), |case| match run(case) {
                        Outcome::Ok(value) if case.op == "files" => Outcome::Ok(unordered(&value)),
                        outcome => outcome,
                    });
                    alone.failed > 0
                })
                .map(|c| c.name.as_str())
                .collect();
            panic!("{}: {report}\ndiffer: {differ:?}", fixture.display());
        }
    }
}

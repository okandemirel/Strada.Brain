//! `scripts/ci/first-run-rehearsal.mjs`, replayed against what the original printed, ran and
//! wrote. `doctor` and `git` are the fakes of the recording.

// Test code may unwrap; the fakes are shell.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use sb_devtools::scripts::ci::first_run_rehearsal::{Persist, Tools, main, production_persist};
use sb_js::json::{Value, parse, stringify};
use sb_log::runtime_paths::Env;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-devtools/W11-COMPACT1")
}

fn recorded() -> Value {
    let file = std::env::var_os("SB_DEVTOOLS_COMPACT1_FIXTURE")
        .map_or_else(|| fixtures().join("cases.json"), PathBuf::from);
    parse(&sb_replay::read_to_string(file).unwrap()).unwrap()
}

fn text(value: &Value, key: &str) -> Option<String> {
    Some(value.get(key)?.as_str()?.to_string_lossy())
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

fn put(file: &str, content: &str, mode: u32) {
    fs::create_dir_all(Path::new(file).parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

const LOG: &str = r#"log() { printf "%s|%s|%s|%s|%s|%s|%s|%s\n" "$1" "$(pwd -P)" "$HOME" "$STRADA_HOME" "$STRADA_SOURCE_CHECKOUT" "$UNITY_PROJECT_PATH" "$REHEARSAL_ENV_PATH" "$REHEARSAL_OWNED" >> "$W/calls"; }"#;

fn world(case: &Value) -> String {
    let name = text(case, "name").unwrap();
    let dir = std::env::temp_dir().join(format!("compact1-first-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let root = sb_log::node_fs::canonicalize(&dir)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    for dir in ["tmp", "home", "project", "bin"] {
        fs::create_dir_all(format!("{root}/{dir}")).unwrap();
    }
    let runs = list(case, "doctor");
    let run = |at: usize| {
        runs.get(at)
            .and_then(Value::as_str)
            .map_or_else(|| ":".to_owned(), |s| s.to_string_lossy())
    };
    let doctor = format!(
        "#!/bin/sh\nW={}\n{LOG}\nlog doctor\nn=1; [ -e \"$W/ran\" ] && n=2; : > \"$W/ran\"\nif [ $n = 1 ]; then {}\nelse {}\nfi\n",
        quoted(&root),
        run(0),
        run(1),
    );
    put(&format!("{root}/bin/doctor"), &doctor, 0o755);
    let git = case.get("git");
    if !matches!(git, Some(Value::Null)) {
        let git = git
            .and_then(Value::as_str)
            .map_or_else(|| "exit 0".to_owned(), |s| s.to_string_lossy());
        let git = format!(
            "#!/bin/sh\nprintf \"git %s|%s|%s\\n\" \"$*\" \"$(pwd -P)\" \"$DEVELOPER_DIR\" >> {}/calls\n{git}\n",
            quoted(&root)
        );
        put(&format!("{root}/bin/git"), &git, 0o755);
    }
    root
}

/// The persistence of the recording: the product's own, or the shell that stood for the child.
fn persist(case: &Value, root: &str) -> Rc<Persist> {
    let planned = text(case, "persist");
    let product = production_persist();
    let root = root.to_owned();
    Rc::new(move |env_path, lines, owned| {
        let joined = lines
            .iter()
            .map(|l| Value::from(l.as_str()))
            .collect::<Vec<_>>();
        append(
            &format!("{root}/lines"),
            &format!("{}\n", stringify(&Value::Array(joined)).unwrap()),
        );
        let owned_json = owned
            .iter()
            .map(|l| Value::from(l.as_str()))
            .collect::<Vec<_>>();
        append(
            &format!("{root}/persisted"),
            &format!(
                "{env_path}|{}\n",
                stringify(&Value::Array(owned_json)).unwrap()
            ),
        );
        let Some(shell) = planned.clone().filter(|p| p != "real") else {
            return product(env_path, lines, owned);
        };
        Box::pin(async move {
            let output = Command::new("/bin/sh")
                .arg("-c")
                .arg(&shell)
                .env("REHEARSAL_ENV_PATH", &env_path)
                .output()
                .unwrap();
            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr).into_owned());
            }
            let said = String::from_utf8_lossy(&output.stdout);
            Ok(said.contains("\"diskMatchesCommit\":true"))
        })
    })
}

fn append(file: &str, line: &str) {
    let mut kept = fs::read_to_string(file).unwrap_or_default();
    kept.push_str(line);
    fs::write(file, kept).unwrap();
}

fn mask(value: &str, root: &str) -> String {
    let mut masked = value.replace(root, "<ROOT>");
    for (pattern, with) in [
        (
            r"(strada-first-run-(?:home|project)-)[A-Za-z0-9]{6}",
            "$1XXXXXX",
        ),
        (r"\(\d+ ms\)", "(N ms)"),
        (r#""ms": \d+"#, r#""ms": N"#),
    ] {
        masked = sb_js::Regex::new(pattern, "g")
            .unwrap()
            .replace(&masked, with)
            .unwrap();
    }
    masked
}

fn tree(dir: &Path, prefix: &str, into: &mut Vec<String>) {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        let full = dir.join(&name);
        if full.is_dir() {
            into.push(format!("{prefix}{name}/"));
            tree(&full, &format!("{prefix}{name}/"), into);
        } else {
            into.push(format!("{prefix}{name}"));
        }
    }
}

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
    /// The calls of `git` and `doctor`.
    calls: String,
    /// The path and the owned keys the persistence was given.
    persisted: String,
    lines: String,
    left: String,
    after: Vec<(String, Option<String>)>,
}

fn run(case: &Value) -> Ran {
    let root = world(case);
    let resolved = |v: &str| v.replace("<ROOT>", &root);
    let argv: Vec<String> = list(case, "argv")
        .iter()
        .map(|a| resolved(&a.as_str().unwrap().to_string_lossy()))
        .collect();
    let env = Env::from([
        ("PATH".to_owned(), format!("{root}/bin:/usr/bin:/bin")),
        ("HOME".to_owned(), format!("{root}/home")),
        ("STRADA_HOME".to_owned(), format!("{root}/home")),
        ("TMPDIR".to_owned(), format!("{root}/tmp")),
        ("TZ".to_owned(), "UTC".to_owned()),
    ]);
    let doctor = if case.get("nonpx").is_some() {
        format!("{root}/bin/absent")
    } else {
        format!("{root}/bin/doctor")
    };
    let tools = Tools {
        env,
        repo_root: root.clone(),
        cwd: root.clone(),
        doctor: vec![doctor, "doctor".to_owned()],
        persist: persist(case, &root),
    };
    let (mut stdout, mut stderr) = (String::new(), String::new());
    let code = main(
        &argv,
        tools,
        &mut |line| {
            stdout.push_str(line);
            stdout.push('\n');
        },
        &mut |line| {
            stderr.push_str(line);
            stderr.push('\n');
        },
    );
    let read = |rel: &str| fs::read_to_string(format!("{root}/{rel}")).unwrap_or_default();
    let after = case
        .get("after")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(rel, _)| {
                    let rel = rel.to_string_lossy();
                    let found = fs::read_to_string(format!("{root}/{rel}"))
                        .ok()
                        .map(|t| mask(&t, &root));
                    (rel, found)
                })
                .collect()
        })
        .unwrap_or_default();
    let mut left = Vec::new();
    tree(Path::new(&format!("{root}/tmp")), "", &mut left);
    left.retain(|p| p.starts_with("strada-first-run-") && p.contains('/'));
    let ran = Ran {
        code: i32::from(code),
        stdout: mask(&stdout, &root),
        stderr: mask(&stderr, &root),
        calls: mask(&read("calls"), &root),
        persisted: mask(&read("persisted"), &root),
        lines: mask(&read("lines"), &root),
        left: mask(&left.join("\n"), &root),
        after,
    };
    fs::remove_dir_all(&root).unwrap();
    ran
}

/// The recording's calls, its persistence child apart: its path and keys are what is compared.
fn split_calls(calls: &str) -> (String, String) {
    let mut others = String::new();
    let mut persisted = String::new();
    for line in calls.lines() {
        let fields: Vec<&str> = line.split('|').collect();
        match fields.as_slice() {
            ["persist", .., env_path, owned] => {
                persisted.push_str(&format!("{env_path}|{owned}\n"));
            }
            _ => {
                others.push_str(line);
                others.push('\n');
            }
        }
    }
    (others, persisted)
}

#[test]
fn the_rehearsal_does_what_the_original_recorded() {
    let recorded = recorded();
    let cases = list(&recorded, "rehearsal");
    assert!(cases.len() > 35, "too few cases: {}", cases.len());
    let mut failed = Vec::new();
    for case in cases {
        let name = text(case, "name").unwrap();
        // With no `npx` the original's persistence could not run either; linked in, it does.
        if name == "npx-absent" {
            continue;
        }
        let ran = run(case);
        let mut differences = Vec::new();
        let mut check = |what: &str, got: &str, want: &str| {
            if got != want {
                differences.push(format!("{what}:\n  got  {got:?}\n  want {want:?}"));
            }
        };
        let code = match case.get("code") {
            Some(Value::Number(n)) => *n as i32,
            _ => -1,
        };
        check("code", &ran.code.to_string(), &code.to_string());
        check("stdout", &ran.stdout, &text(case, "stdout").unwrap());
        let thrown = text(case, "error").map(|e| format!("{e}\n"));
        let stderr = thrown.or_else(|| text(case, "stderr")).unwrap_or_default();
        check("stderr", &ran.stderr, &stderr);
        let (calls, persisted) = split_calls(&text(case, "calls").unwrap_or_default());
        check("calls", &ran.calls, &calls);
        check("persisted", &ran.persisted, &persisted);
        check(
            "lines",
            &ran.lines,
            &text(case, "lines").unwrap_or_default(),
        );
        check("left", &ran.left, &text(case, "left").unwrap_or_default());
        for (rel, found) in &ran.after {
            let want = case.get("after").and_then(|a| text(a, rel));
            check(rel, &format!("{found:?}"), &format!("{want:?}"));
        }
        if !differences.is_empty() {
            failed.push(format!("{name}\n{}", differences.join("\n")));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// With nothing to run as `doctor`, both runs of it are not run, and the verdict is not proven.
#[test]
fn a_missing_program_is_not_a_failing_doctor() {
    let recorded = recorded();
    let case = list(&recorded, "rehearsal")
        .iter()
        .find(|c| text(c, "name").as_deref() == Some("npx-absent"))
        .unwrap();
    let ran = run(case);
    assert_eq!(ran.code, 3, "{}", ran.stdout);
    let want = text(case, "stdout").unwrap();
    // The first and the third step read as recorded; the second ran here.
    let rows = |report: &str| -> Vec<String> {
        let lines: Vec<&str> = report.lines().collect();
        lines
            .windows(2)
            .filter(|pair| pair[0].contains("strada doctor"))
            .map(|pair| pair.join("\n"))
            .collect()
    };
    assert_eq!(rows(&ran.stdout), rows(&want));
    assert!(ran.stdout.contains("[PASS   ] a configuration written"));
    assert!(ran.stdout.contains("VERDICT: NOT PROVEN   exit 3"));
}

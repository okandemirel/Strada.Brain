//! The original's path guard and link-free open, run by the `node` on this Windows machine,
//! against the port on names Windows reads in more than one way.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(windows)]

use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_security::security::open_no_follow::open_no_follow;
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};

const NAMES: &[&str] = &[
    "a.txt",
    "A.TXT",
    "a.txt.",
    "a.txt ",
    "a.txt\\",
    "a.txt/",
    "a.txt\\below",
    "a.txt::$DATA",
    ".env",
    ".env.",
    ".env ",
    ".ENV",
    ".env\\",
    ".env::$DATA",
    ".env:x",
    "sub",
    "sub\\",
    "sub.",
    "sub\\..\\a.txt",
    "sub/in.txt",
    "SUB\\IN.TXT.",
    "missing",
    "missing.",
    "missing\\",
    "missing\\below",
    "ro.txt",
    "nul",
    "con.txt",
    "bad?name",
    "..\\outside.txt",
    "..",
    "",
    ".",
    "C:a.txt",
    "\\a.txt",
    "tofile",
    "todir",
    "todir\\in.txt",
    "todir.",
    "out",
    "out\\x",
    "tonothing",
];

const FLAGS: &[(&str, i32)] = &[
    ("r", libc::O_RDONLY),
    ("r+", libc::O_RDWR),
    ("w", libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC),
    ("wx", libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL),
    ("a", libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND),
    ("t", libc::O_WRONLY | libc::O_TRUNC),
];

fn plant(root: &str) {
    fs::create_dir_all(format!("{root}\\sub")).unwrap();
    for name in ["a.txt", ".env", "sub\\in.txt", "ro.txt"] {
        fs::write(format!("{root}\\{name}"), "text").unwrap();
    }
    let ro = format!("{root}\\ro.txt");
    let mut permissions = fs::metadata(&ro).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&ro, permissions).unwrap();
    // Not every account may make links; without them their names are missing ones.
    let _ = std::os::windows::fs::symlink_file("a.txt", format!("{root}\\tofile"));
    let _ = std::os::windows::fs::symlink_dir("sub", format!("{root}\\todir"));
    let _ = std::os::windows::fs::symlink_dir("..", format!("{root}\\out"));
    let _ = std::os::windows::fs::symlink_file("nowhere", format!("{root}\\tonothing"));
}

/// A folder that holds a read-only file is not taken away at the end.
#[allow(clippy::permissions_set_readonly_false)]
fn writable(root: &str) {
    let ro = format!("{root}\\ro.txt");
    let mut permissions = fs::metadata(&ro).unwrap().permissions();
    permissions.set_readonly(false);
    fs::set_permissions(&ro, permissions).unwrap();
}

/// The names in the folder and the sizes of its files.
fn listing(root: &str) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let size = entry.metadata().map_or(0, |m| m.len());
            format!("{:?} {size}", entry.file_name())
        })
        .collect();
    all.sort();
    all
}

fn original(cases: &[Vec<String>]) -> Vec<Value> {
    let driver = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-security/windows-live.mjs"
    );
    let mut child = Command::new("node")
        .arg(driver)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let cases = cases
        .iter()
        .map(|case| Value::Array(case.iter().map(|part| part.as_str().into()).collect()));
    let input = json::stringify(&Value::Array(cases.collect())).unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let said = child.wait_with_output().unwrap();
    let errors = String::from_utf8_lossy(&said.stderr);
    assert!(said.status.success(), "{errors}");
    let answers = json::parse(&String::from_utf8(said.stdout).unwrap()).unwrap();
    answers.as_array().unwrap().to_vec()
}

async fn ours(case: Vec<String>) -> Value {
    let [op, root, name, how] = case.as_slice() else {
        panic!("{case:?}");
    };
    if op == "open" {
        let flags = FLAGS.iter().find(|(flag, _)| flag == how).unwrap().1;
        return match open_no_follow(format!("{root}\\{name}"), flags, Some(0o600)).await {
            Ok(_) => Value::Null,
            Err(error) => format!("{} {error}", error.code().unwrap_or("undefined")).into(),
        };
    }
    let options = ValidatePathOptions {
        allow_missing_parents: how.contains('m'),
        write: how.contains('w'),
    };
    match validate_path(root, name, options).await {
        Ok(result) => Value::Array(vec![
            Value::Bool(result.valid),
            result.full_path.into(),
            result.error.map_or(Value::Null, Value::from),
        ]),
        Err(error) => format!("undefined {error}").into(),
    }
}

/// `cases` in a tree for each side and each case.
fn compare(op: &str, hows: &[&str]) {
    let dir = TempDir::new().unwrap();
    let mut both = [Vec::new(), Vec::new()];
    for name in NAMES {
        for how in hows {
            for (who, cases) in ["node", "port"].iter().zip(&mut both) {
                let root = format!("{}\\{who}\\{}\\w", dir.path(), cases.len());
                plant(&root);
                cases.push(
                    [op, &root, name, how]
                        .map(str::to_owned)
                        .into_iter()
                        .collect(),
                );
            }
        }
    }
    let [theirs, mine] = both;
    let answers = original(&theirs);
    assert_eq!(answers.len(), theirs.len());
    let mut differ = Vec::new();
    for ((their_case, my_case), answer) in theirs.iter().zip(&mine).zip(answers) {
        let my_answer = sb_rt::run(ours(my_case.clone())).unwrap();
        let state = |case: &[String], answer: &Value| {
            let answer = json::stringify(answer).unwrap();
            let above = sb_js::path::dirname(&case[1]).replace('\\', "\\\\");
            let answer = answer.replace(&above, "$UP");
            format!("{answer} {}", listing(&case[1]).join(", "))
        };
        let (node, port) = (state(their_case, &answer), state(my_case, &my_answer));
        writable(&their_case[1]);
        writable(&my_case[1]);
        if node != port {
            let (name, how) = (&my_case[2], &my_case[3]);
            differ.push(format!("{op} {name:?} {how}\n  node {node}\n  port {port}"));
        }
    }
    let (count, all) = (differ.len(), theirs.len());
    assert!(
        differ.is_empty(),
        "{count} of {all} differ:\n{}",
        differ.join("\n")
    );
}

#[test]
fn a_path_opened_without_following() {
    compare("open", &["r", "r+", "w", "wx", "a", "t"]);
}

#[test]
fn a_path_judged() {
    compare("guard", &["", "w", "m", "wm"]);
}

//! `node:fs` of the `node` on this Windows machine against what stands for it here: every call
//! on every kind of name, each in a tree of its own.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(windows)]

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use sb_js::json::{self, Value};
use sb_log::node_fs;
use sb_replay::TempDir;

/// The entries of a tree: kind, name, and the text of a file or the target of a link.
const TREE: &[(&str, &str, &str)] = &[
    ("dir", "full", ""),
    ("file", "full\\in.txt", "in"),
    ("dir", "empty", ""),
    ("file", "File.txt", "file"),
    ("file", "other.txt", "other"),
    ("readonly", "ro.txt", "ro"),
    ("dir", "Two Words", ""),
    ("file", "Two Words\\ü.txt", "u"),
];

/// Only where this account may make links.
const LINKS: &[(&str, &str, &str)] = &[
    ("dirlink", "tofull", "full"),
    ("filelink", "tofile", "File.txt"),
    ("filelink", "tonothing", "nowhere"),
    ("dirlink", "full\\up", "..\\empty"),
];

const NAMES: &[&str] = &[
    "full",
    "full\\",
    "FULL",
    "full/in.txt",
    "full\\IN.txt",
    "empty",
    "empty\\.",
    "empty\\..\\full",
    "File.txt",
    "file.TXT",
    "File.txt\\",
    "File.txt\\below",
    "File.txt.",
    "File.txt ",
    "ro.txt",
    "two words/ü.txt",
    "missing",
    "missing\\",
    "missing\\below",
    "nul",
    "con.txt",
    "full\\..\\missing\\.\\below",
    "File.txt\\below\\it",
    "bad?name",
    "bad?name\\below",
    "bad|",
    "File.txt:stream",
    "tofull",
    "tofull\\in.txt",
    "tofull\\up",
    "tofile",
    "tofile\\below",
    "tonothing",
    "tonothing\\below",
];

/// Those two of which are given to one call.
const PAIRED: &[&str] = &[
    "full\\",
    "full/in.txt",
    "empty",
    "empty\\..\\full",
    "File.txt",
    "file.TXT",
    "File.txt\\",
    "File.txt.",
    "File.txt ",
    "ro.txt",
    "missing",
    "missing\\below",
    "bad?name",
    "nul",
    "tofull",
    "tofile",
    "tonothing",
];

const ALONE: &[&str] = &[
    "exists", "mkdir", "mkdirp", "unlink", "realpath", "native", "stat", "lstat", "times",
    "ltimes", "readonly", "writable", "create",
];

const PAIRS: &[&str] = &["rename", "copy", "symlink"];

const SCRIPT: &str = r#"
const fs = require("fs"), fsp = require("fs/promises");
const about = (s, t) => [String(s.dev), String(s.ino), String(s.nlink), Number(s.mode)];
const when = (s) => [String(s.mtimeNs), String(s.ctimeNs)];
const big = { bigint: true };
const ops = {
  mkdir: (a) => { fs.mkdirSync(a, { recursive: true }); },
  mkdirp: (a) => fsp.mkdir(a, { recursive: true }).then(() => {}),
  unlink: (a) => fs.unlinkSync(a),
  exists: (a) => fs.existsSync(a),
  realpath: (a) => fs.realpathSync(a),
  native: (a) => fs.realpathSync.native(a),
  stat: (a) => about(fs.statSync(a, big)),
  lstat: (a) => about(fs.lstatSync(a, big)),
  times: (a) => when(fs.statSync(a, big)),
  ltimes: (a) => when(fs.lstatSync(a, big)),
  readonly: (a) => fs.chmodSync(a, 0o400),
  writable: (a) => fs.chmodSync(a, 0o600),
  create: (a) => fs.closeSync(fs.openSync(a, "w")),
  rename: (a, b) => fs.renameSync(a, b),
  copy: (a, b) => fs.copyFileSync(a, b),
  symlink: (a, b) => fs.symlinkSync(a, b),
};
(async () => {
  const answers = [];
  for (const [op, ...paths] of JSON.parse(fs.readFileSync(0, "utf8"))) {
    try {
      answers.push((await ops[op](...paths)) ?? null);
    } catch (e) {
      answers.push(op === "mkdirp" ? e.message : e.message.split(", ")[0]);
    }
  }
  process.stdout.write(JSON.stringify(answers));
})();
"#;

fn plant(root: &str, links: bool) -> io::Result<()> {
    let entries = TREE.iter().chain(if links { LINKS } else { &[] });
    fs::create_dir_all(root)?;
    for (kind, name, text) in entries {
        let at = format!("{root}\\{name}");
        match *kind {
            "dir" => fs::create_dir(&at)?,
            "dirlink" => std::os::windows::fs::symlink_dir(text, &at)?,
            "filelink" => std::os::windows::fs::symlink_file(text, &at)?,
            _ => fs::write(&at, text)?,
        }
        if *kind == "readonly" {
            let mut permissions = fs::metadata(&at)?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&at, permissions)?;
        }
    }
    Ok(())
}

/// Every entry below `dir`, with what it is and holds.
fn listing(dir: &Path, under: &str, out: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(node_fs::named(dir))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = format!("{under}{}", entry.file_name().to_string_lossy());
        let Ok(found) = fs::symlink_metadata(node_fs::named(&entry.path())) else {
            out.push(format!("{name} ?"));
            continue;
        };
        let readonly = found.permissions().readonly();
        let kind = found.file_type();
        if kind.is_symlink() {
            use std::os::windows::fs::FileTypeExt;
            let to = fs::read_link(node_fs::named(&entry.path())).unwrap_or_default();
            let dir = kind.is_symlink_dir();
            out.push(format!("{name} -> {} {dir} {readonly}", to.display()));
        } else if kind.is_dir() {
            out.push(format!("{name}\\ {readonly}"));
            listing(&entry.path(), &format!("{name}\\"), out);
        } else {
            let holds = fs::read_to_string(node_fs::named(&entry.path())).unwrap_or_default();
            out.push(format!("{name} {holds:?} {readonly}"));
        }
    }
}

fn writable(dir: &Path) {
    let Ok(entries) = fs::read_dir(node_fs::named(dir)) else {
        return;
    };
    for entry in entries.map(Result::unwrap) {
        let _ = node_fs::set_mode(entry.path(), 0o600);
        if entry.file_type().unwrap().is_dir() {
            writable(&entry.path());
        }
    }
}

fn numbers(path: &str, found: &fs::Metadata) -> io::Result<Value> {
    let (dev, ino) = node_fs::identity(found, path)?;
    Ok(Value::Array(vec![
        dev.to_string().into(),
        ino.to_string().into(),
        node_fs::links(found, path)?.to_string().into(),
        Value::Number(f64::from(node_fs::mode_of(found))),
    ]))
}

fn times(path: &str, found: &fs::Metadata) -> io::Result<Value> {
    let (modified, changed) = node_fs::times_ns(found, path)?;
    Ok(Value::Array(vec![
        modified.to_string().into(),
        changed.to_string().into(),
    ]))
}

fn ours(op: &str, paths: &[String]) -> Value {
    let a = paths[0].as_str();
    let b = paths.get(1).map(String::as_str).unwrap_or_default();
    let answer = match op {
        "mkdir" => node_fs::make_dirs(Path::new(a)).map(|()| Value::Null),
        "mkdirp" => node_fs::make_dirs_promised(a, 0o777)
            .map(|()| Value::Null)
            .or_else(|(error, at)| Ok(format!("{}, mkdir '{at}'", node_fs::reason(&error)).into())),
        "unlink" => node_fs::remove_file(a).map(|()| Value::Null),
        "exists" => Ok(node_fs::exists(a).into()),
        "realpath" => node_fs::realpath_js(a).map(Value::from),
        "native" => node_fs::canonicalize(a).map(|p| p.to_string_lossy().into_owned().into()),
        "stat" => fs::metadata(node_fs::named(a)).and_then(|found| numbers(a, &found)),
        "lstat" => fs::symlink_metadata(node_fs::named(a)).and_then(|found| numbers(a, &found)),
        "times" => fs::metadata(node_fs::named(a)).and_then(|found| times(a, &found)),
        "ltimes" => fs::symlink_metadata(node_fs::named(a)).and_then(|found| times(a, &found)),
        "readonly" => node_fs::set_mode(a, 0o400).map(|()| Value::Null),
        "writable" => node_fs::set_mode(a, 0o600).map(|()| Value::Null),
        "create" => node_fs::create(a).map(|_| Value::Null),
        "rename" => node_fs::rename(a, b).map(|()| Value::Null),
        "copy" => node_fs::copy_file(a, b).map(|()| Value::Null),
        "symlink" => node_fs::symlink(a, b).map(|()| Value::Null),
        other => panic!("{other}"),
    };
    answer.unwrap_or_else(|error| node_fs::reason(&error).into())
}

fn node(cases: &Value) -> Vec<Value> {
    let mut child = Command::new("node")
        .args(["-e", SCRIPT])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json::stringify(cases).unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let said = child.wait_with_output().unwrap();
    let errors = String::from_utf8_lossy(&said.stderr);
    assert!(said.status.success(), "{errors}");
    let answers = json::parse(&String::from_utf8(said.stdout).unwrap()).unwrap();
    answers.as_array().unwrap().to_vec()
}

#[test]
fn every_call_on_every_kind_of_name() {
    let dir = TempDir::new().unwrap();
    // A short name in the folder of temporary files would be told apart by nobody.
    let base = node_fs::canonicalize(dir.path()).unwrap();
    let base = base.to_string_lossy().into_owned();
    // Not every account may make links, and Wine says that it made one and did not.
    let links = plant(&format!("{base}\\try"), true).is_ok()
        && fs::symlink_metadata(format!("{base}\\try\\tofull")).is_ok();
    eprintln!("links: {links}");

    let mut cases: Vec<(&str, Vec<&str>)> = Vec::new();
    for op in ALONE {
        cases.extend(NAMES.iter().map(|name| (*op, vec![*name])));
    }
    for op in PAIRS {
        for from in PAIRED {
            for to in PAIRED {
                cases.push((op, vec![from, to]));
            }
        }
    }
    let shares = |op: &str| matches!(op, "stat" | "lstat" | "times" | "ltimes");
    let place = |i: usize, op: &str, who: &str| match shares(op) {
        // Numbers of the machine's: both ask of the same file.
        true => format!("{base}\\{i}\\n"),
        false => format!("{base}\\{i}\\{who}"),
    };
    let paths = |i: usize, op: &str, who: &str, names: &[&str]| -> Vec<String> {
        let root = place(i, op, who);
        let mut paths: Vec<String> = names.iter().map(|n| format!("{root}\\{n}")).collect();
        if op == "symlink" && i.is_multiple_of(2) {
            // A target as it is mostly written: from the link's folder.
            names[0].clone_into(&mut paths[0]);
        }
        paths
    };
    for (i, (op, _)) in cases.iter().enumerate() {
        plant(&place(i, op, "n"), links).unwrap();
        if !shares(op) {
            plant(&place(i, op, "p"), links).unwrap();
        }
    }
    let asked = cases.iter().enumerate().map(|(i, (op, names))| {
        let mut call = vec![Value::from(*op)];
        call.extend(paths(i, op, "n", names).into_iter().map(Value::from));
        Value::Array(call)
    });
    let theirs = node(&Value::Array(asked.collect()));
    assert_eq!(theirs.len(), cases.len());

    let mut differ = Vec::new();
    for (i, ((op, names), theirs)) in cases.iter().zip(theirs).enumerate() {
        let ours = ours(op, &paths(i, op, "p", names));
        let state = |who: &str, answer: &Value| {
            let root = place(i, op, who);
            let mut out = Vec::new();
            listing(Path::new(&root), "", &mut out);
            let answer = json::stringify(answer).unwrap();
            let mut all = vec![answer];
            all.extend(out);
            let root = root.replace('\\', "\\\\");
            let bare = place(i, op, who);
            all.iter()
                .map(|line| line.replace(&root, "$W").replace(&bare, "$W"))
                .collect::<Vec<_>>()
        };
        let (theirs, ours) = (state("n", &theirs), state("p", &ours));
        // A folder that holds a read-only file is not taken away at the end.
        for who in ["n", "p"] {
            writable(Path::new(&place(i, op, who)));
        }
        if theirs != ours {
            let only = |a: &[String], b: &[String]| {
                let lines: Vec<_> = a.iter().filter(|line| !b.contains(line)).cloned().collect();
                lines.join("; ")
            };
            differ.push(format!(
                "{op} {names:?} {}\n  node {}\n  port {}",
                i % 2,
                only(&theirs, &ours),
                only(&ours, &theirs)
            ));
        }
    }
    assert!(
        differ.is_empty(),
        "{} of {} differ:\n{}",
        differ.len(),
        cases.len(),
        differ.join("\n")
    );
}

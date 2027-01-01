//! `sb_js::path` on Windows against the `node:path` of the `node` beside it, on the same process
//! folder and drives. The recording (`path.rs`) is of Linux, where `resolve` sees no drive folders.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(windows)]

use std::io::Write;
use std::process::{Command, Stdio};

use sb_js::json::{self, Value};
use sb_js::path::{self, posix, win32};

const PIECES: [&str; 44] = [
    "/",
    "\\",
    "//",
    "\\\\",
    "/\\",
    ".",
    "..",
    "C:",
    "c:",
    "D:",
    "z:",
    "\\\\?\\",
    "\\\\.\\",
    "//?/",
    "//./",
    "\\\\srv\\share",
    "//SRV/share/",
    "\\\\?\\UNC\\srv\\share\\",
    "\\\\?\\C:\\",
    "a",
    "A",
    "ab",
    "b.c",
    ".d",
    "e.",
    "..f",
    "g ",
    "İx",
    "ẞ",
    "ß",
    "ſ",
    "K",
    "Σ",
    "ğü 😀",
    "COM1:",
    "con",
    "NUL:",
    "aux.txt",
    "lpt¹:",
    "LPT0:",
    ":",
    "h:i",
    "1:",
    "...",
];

const SCRIPT: &str = r#"
const path = require("node:path");
const { paths, lists, pairs } = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
const w = path.win32, p = path.posix;
const out = [];
for (const x of paths) out.push([w.normalize(x), w.dirname(x), w.basename(x), w.extname(x),
  String(w.isAbsolute(x)), w.toNamespacedPath(x), path.normalize(x), path.resolve(x)]);
for (const l of lists) out.push([w.join(...l), w.resolve(...l), p.resolve(...l), p.join(...l)]);
for (const [a, b] of pairs) out.push([w.relative(a, b), path.relative(a, b), p.relative(a, b)]);
out.push([path.sep, path.delimiter, w.sep, w.delimiter, p.sep, p.delimiter]);
process.stdout.write(JSON.stringify(out));
"#;

/// A generator of its own: the same cases on every run.
struct Next(u64);

impl Next {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }

    fn path(&mut self) -> String {
        (0..self.below(6)).fold(String::new(), |mut path, _| {
            path.push_str(PIECES[self.below(PIECES.len())]);
            if self.below(3) == 0 {
                path.push(['/', '\\'][self.below(2)]);
            }
            path
        })
    }
}

fn cwd() -> String {
    let here = std::env::current_dir().unwrap();
    here.to_string_lossy().into_owned()
}

fn list(texts: &[String]) -> Value {
    Value::Array(texts.iter().map(|t| Value::from(t.as_str())).collect())
}

#[test]
fn answers_as_the_node_of_this_machine() {
    let mut next = Next(0x5eed_1234_5678);
    let mut paths: Vec<String> = (0..6000).map(|_| next.path()).collect();
    // The folder of this process, and as other spellings of it.
    let here = cwd();
    paths.extend([
        here.clone(),
        here.to_lowercase(),
        here.replace('\\', "/"),
        format!("{}x", here.get(..2).unwrap()),
        here.get(..2).unwrap().to_owned(),
        here.get(2..).unwrap().to_owned(),
    ]);
    let mut lists: Vec<Vec<String>> = vec![vec![], vec![String::new()], vec![".".to_owned()]];
    lists.extend((0..6000).map(|_| (0..=next.below(4)).map(|_| next.path()).collect()));
    let mut pairs: Vec<Vec<String>> = Vec::new();
    for _ in 0..6000 {
        let a = next.path();
        // Half of them share a beginning, in another case now and then.
        let b = match next.below(4) {
            0 => format!("{a}{}", next.path()),
            1 => format!("{}\\{}", a.to_uppercase(), next.path()),
            _ => next.path(),
        };
        pairs.push(vec![a, b]);
    }

    let lists_of = |of: &[Vec<String>]| Value::Array(of.iter().map(|l| list(l)).collect());
    let mut given = json::Object::new();
    given.insert("paths", list(&paths));
    given.insert("lists", lists_of(&lists));
    given.insert("pairs", lists_of(&pairs));
    let mut node = Command::new("node")
        .args(["-e", SCRIPT])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let text = json::stringify(&Value::Object(given)).unwrap();
    let mut stdin = node.stdin.take().unwrap();
    stdin.write_all(text.to_string().as_bytes()).unwrap();
    drop(stdin);
    let said = node.wait_with_output().unwrap();
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let said = json::parse(&String::from_utf8(said.stdout).unwrap()).unwrap();
    let mut said = said.as_array().unwrap().iter();

    let mut wrong = Vec::new();
    let mut compare = |given: &[String], names: &[&str], ours: Vec<String>| {
        let theirs = said.next().unwrap().as_array().unwrap();
        assert_eq!(theirs.len(), ours.len());
        for ((name, ours), theirs) in names.iter().zip(ours).zip(theirs) {
            let theirs = theirs.as_str().unwrap().to_string_lossy();
            if ours != theirs {
                wrong.push(format!("{name}({given:?}): node {theirs:?}, port {ours:?}"));
            }
        }
    };
    for p in &paths {
        let names = [
            "win32.normalize",
            "win32.dirname",
            "win32.basename",
            "win32.extname",
            "win32.isAbsolute",
            "win32.toNamespacedPath",
            "normalize",
            "resolve",
        ];
        let ours = vec![
            win32::normalize(p),
            win32::dirname(p),
            win32::basename(p).to_owned(),
            win32::extname(p).to_owned(),
            win32::is_absolute(p).to_string(),
            win32::to_namespaced_path(p, cwd),
            path::normalize(p),
            path::resolve(&[p], cwd),
        ];
        compare(std::slice::from_ref(p), &names, ours);
    }
    for l in &lists {
        let parts: Vec<&str> = l.iter().map(String::as_str).collect();
        let ours = vec![
            win32::join(&parts),
            win32::resolve(&parts, cwd),
            posix::resolve(&parts, cwd),
            posix::join(&parts),
        ];
        let names = ["win32.join", "win32.resolve", "posix.resolve", "posix.join"];
        compare(l, &names, ours);
    }
    for pair in &pairs {
        let (a, b) = (&pair[0], &pair[1]);
        let ours = vec![
            win32::relative(a, b, cwd),
            path::relative(a, b, cwd),
            posix::relative(a, b, cwd),
        ];
        compare(
            pair,
            &["win32.relative", "relative", "posix.relative"],
            ours,
        );
    }
    let signs = [
        path::SEP,
        path::DELIMITER,
        '\\',
        ';',
        posix::SEP,
        posix::DELIMITER,
    ];
    let names = [
        "sep",
        "delimiter",
        "win32.sep",
        "win32.delimiter",
        "posix.sep",
        "posix.delimiter",
    ];
    compare(&[], &names, signs.map(String::from).to_vec());

    let count = wrong.len();
    wrong.truncate(60);
    assert!(
        wrong.is_empty(),
        "{count} differences:\n{}",
        wrong.join("\n")
    );
}

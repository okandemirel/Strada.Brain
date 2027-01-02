//! The recorded worlds of `W11-NORTH1/record.ts`, made again, and the port run in them.

// Test code may unwrap; each test file uses its own part of this.
#![allow(clippy::unwrap_used, dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use sb_js::json::{Value, parse};

static RECORDED: LazyLock<String> = LazyLock::new(|| {
    let path = std::env::var_os("SB_NORTH1_FIXTURE").map_or_else(
        || {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-devtools/W11-NORTH1/cases.json")
        },
        PathBuf::from,
    );
    sb_replay::read_to_string(path).unwrap()
});

pub fn recorded() -> Value {
    parse(&RECORDED).unwrap()
}

pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match value.get(key).and_then(Value::as_array) {
        Some(list) => list,
        None => &[],
    }
}

pub fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

/// A folder of its own, removed when dropped.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "nr-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        Self(sb_log::node_fs::canonicalize(dir).unwrap())
    }

    pub fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn base64(text: &str) -> Vec<u8> {
    let (mut out, mut held, mut bits) = (Vec::new(), 0u32, 0);
    for byte in text.bytes().filter(|&b| b != b'=') {
        let six = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        held = (held << 6) | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    out
}

fn database(path: &Path, entry: &Value, root: &str) {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("PRAGMA foreign_keys = OFF; BEGIN")
        .unwrap();
    for statement in list(entry, "db") {
        let sql = statement
            .as_str()
            .unwrap()
            .to_string_lossy()
            .replace("<ROOT>", root);
        db.execute_batch(&sql).unwrap();
    }
    db.execute_batch("COMMIT").unwrap();
    if entry.get("wal").and_then(Value::as_bool) == Some(true) {
        db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))
            .unwrap();
    }
}

/// The world of one case, as `record.ts` left it.
pub fn build(case: &Value) -> Folder {
    let folder = Folder::new();
    let root = folder.path().to_owned();
    for entry in list(case, "world") {
        let path = folder.0.join(text(entry, "path"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if entry.get("dir").is_some() {
            std::fs::create_dir_all(&path).unwrap();
        } else if entry.get("db").is_some() {
            database(&path, entry, &root);
        } else if entry.get("link").is_some() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(text(entry, "link").replace("<ROOT>", &root), &path)
                .unwrap();
        } else if entry.get("b64").is_some() {
            std::fs::write(&path, base64(&text(entry, "b64"))).unwrap();
        } else {
            std::fs::write(&path, text(entry, "text").replace("<ROOT>", &root)).unwrap();
        }
    }
    // The other program whose text is read: git, as `record.ts` wrote it.
    let git = folder.0.join("bin/git");
    std::fs::create_dir_all(git.parent().unwrap()).unwrap();
    std::fs::write(
        &git,
        "#!/bin/sh\nif [ -f \"$2/HEADTIME\" ]; then /bin/cat \"$2/HEADTIME\"; else echo fatal >&2; exit 128; fi\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    folder
}

pub struct Ran {
    pub code: f64,
    pub out: String,
    pub err: String,
}

fn without_clock(text: &str) -> String {
    for mark in ["North-star scorecard, ", "\"generatedAt\": \""] {
        // `2027-01-02T09:00:00.000Z` is 24 characters.
        if let Some((before, after)) = text.split_once(mark)
            && let Some(rest) = after.get(24..)
        {
            return format!("{before}{mark}<NOW>{rest}");
        }
    }
    text.to_owned()
}

/// One recorded invocation of the port in `folder`.
pub fn tool(folder: &Folder, run: &Value) -> Ran {
    let root = folder.path();
    let holder = run.get("hold").map(|_| {
        let db = rusqlite::Connection::open(folder.0.join(text(run, "hold"))).unwrap();
        db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))
            .unwrap();
        db.execute_batch("CREATE TABLE IF NOT EXISTS held (x)")
            .unwrap();
        db
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_strada-dev"));
    command.arg(text(run, "tool"));
    for arg in list(run, "args") {
        command.arg(
            arg.as_str()
                .unwrap()
                .to_string_lossy()
                .replace("<ROOT>", root),
        );
    }
    let on_path = if run.get("noGit").is_some() {
        "empty"
    } else {
        "bin"
    };
    command
        .current_dir(root)
        .env_clear()
        .env("PATH", format!("{root}/{on_path}"))
        .env("HOME", format!("{root}/home-of-user"))
        .env("TMPDIR", std::env::temp_dir())
        .env("TZ", "UTC")
        .env("STRADA_DEV_REPO_ROOT", root);
    if let Some(env) = run.get("env").and_then(Value::as_object) {
        for (name, value) in env.iter() {
            let value = value.as_str().unwrap().to_string_lossy();
            command.env(name.to_string_lossy(), value.replace("<ROOT>", root));
        }
    }
    let out = command.output().unwrap();
    drop(holder);
    let mask = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace(root, "<ROOT>");
    Ran {
        code: f64::from(out.status.code().unwrap_or(-1)),
        out: without_clock(&mask(&out.stdout)),
        err: mask(&out.stderr),
    }
}

/// Where two texts first differ.
fn first_difference(got: &str, want: &str) -> String {
    let at = got
        .chars()
        .zip(want.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let around = |s: &str| {
        s.chars()
            .skip(at.saturating_sub(80))
            .take(200)
            .collect::<String>()
    };
    format!("\n got: {:?}\nwant: {:?}", around(got), around(want))
}

/// Replays every recorded case of this name (`name`, or `name #0`, `name #1`, …).
pub fn replay(name: &str) {
    let recorded = recorded();
    let numbered = format!("{name} #");
    let cases: Vec<&Value> = list(&recorded, "cases")
        .iter()
        .filter(|case| text(case, "name") == name || text(case, "name").starts_with(&numbered))
        .collect();
    assert!(!cases.is_empty(), "no recorded case named {name:?}");
    let mut failures = Vec::new();
    for case in cases {
        let folder = build(case);
        for run in list(case, "runs") {
            let got = tool(&folder, run);
            let args: Vec<String> = list(run, "args")
                .iter()
                .map(|a| a.as_str().unwrap().to_string_lossy())
                .collect();
            let what = format!("{} {}", text(case, "name"), args.join(" "));
            let code = run.get("code").map_or(-1.0, sb_replay::to_number);
            if got.code != code {
                failures.push(format!("{what}: exit {} for {code}; {}", got.code, got.err));
            }
            for (stream, got, want) in [
                ("stdout", got.out, text(run, "out")),
                ("stderr", got.err, text(run, "err")),
            ] {
                if got != want {
                    failures.push(format!("{what}: {stream}{}", first_difference(&got, &want)));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// One test per recorded name, and the list of them.
#[macro_export]
macro_rules! recorded_cases {
    ($($test:ident => $name:literal,)*) => {
        $(
            #[test]
            fn $test() {
                north1::replay($name);
            }
        )*
        pub const NAMES: &[&str] = &[$($name),*];
    };
}

//! The updater killed before each write that outlives it, then started again on what is left,
//! once by the port and once by the original (`fixtures/sb-app/W10-UPD1/restart.ts`): both must
//! run the same commands, say the same and leave the same files. With no harness: the test
//! binary is also the process that is killed. Needs `node` and the repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[cfg(unix)]
mod upd_drive;

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() {
    unix::main();
}

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use sb_js::json::{self, Value};
    use sb_replay::TempDir;

    use crate::upd_drive::{self, text};

    /// Set in the process that is killed: the folder to run the scenario in.
    const ROOT: &str = "SB_UPD_ROOT";

    fn scenario(name: &str) -> Value {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-app/W10-UPD1/updater.json");
        let parsed = json::parse(&sb_replay::read_to_string(fixture).unwrap()).unwrap();
        let cases = parsed.get("cases").unwrap().as_array().unwrap();
        cases
            .iter()
            .find(|c| text(c.get("name").unwrap()) == name)
            .unwrap_or_else(|| panic!("no case named {name}"))
            .get("in")
            .unwrap()
            .clone()
    }

    fn copy(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    /// The run killed before its `nth` write; `None` when it ends before reaching that many.
    fn killed(name: &str, root: &Path, work: &Path, nth: u32) -> Option<String> {
        let announce = work.join(format!("at-{nth}"));
        let mut child = Command::new(std::env::current_exe().unwrap())
            .env(ROOT, root)
            .env("SB_UPD_CASE", name)
            .env("SB_CRASH_AT", "")
            .env("SB_CRASH_NTH", nth.to_string())
            .env("SB_CRASH_ANNOUNCE", &announce)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..3000 {
            if let Ok(point) = fs::read_to_string(&announce) {
                child.kill().unwrap();
                child.wait().unwrap();
                return Some(point);
            }
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "{name}: the run failed: {status}");
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{name}: the run neither ended nor reached write {nth}");
    }

    /// Times differ between the two restarts by the seconds in between.
    fn without_times(outcome: &str) -> String {
        let mut out = String::new();
        let mut chars = outcome.chars().peekable();
        while let Some(c) = chars.next() {
            out.push(c);
            if c == 'T'
                && chars
                    .peek()
                    .is_some_and(|n| *n == '-' || n.is_ascii_digit())
            {
                chars.next();
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    chars.next();
                }
            }
        }
        // An age counted in seconds, too: "failed 0 s ago" is "1 s ago" for the one that starts second.
        let parts: Vec<&str> = out.split(" s ago").collect();
        let last = parts.len() - 1;
        parts
            .iter()
            .enumerate()
            .map(|(i, part)| match i {
                _ if i == last => (*part).to_owned(),
                _ => format!(
                    "{}N s ago",
                    part.trim_end_matches(|c: char| c.is_ascii_digit())
                ),
            })
            .collect()
    }

    fn original(scenario_file: &Path, root: &Path) -> Value {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let run = Command::new("node")
            .args(["--import", "tsx"])
            .arg(repository.join("rust/fixtures/sb-app/W10-UPD1/restart.ts"))
            .arg(scenario_file)
            .arg(root)
            .current_dir(&repository)
            .env("LANG", "en_US.UTF-8")
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let out = String::from_utf8(run.stdout).unwrap();
        json::parse(out.trim_end().rsplit('\n').next().unwrap()).unwrap()
    }

    fn port(restart: &Value, root: &Path) -> Value {
        sb_rt::run(upd_drive::run(restart.clone(), root.to_owned(), true)).unwrap()
    }

    pub fn main() {
        if let Some(root) = std::env::var_os(ROOT) {
            let name = std::env::var("SB_UPD_CASE").unwrap();
            sb_rt::run(upd_drive::run(scenario(&name), PathBuf::from(root), false)).unwrap();
            return;
        }
        let names = [
            "local plain",
            "local health fails",
            "global health fails",
            "git health fails",
            "git tick busy",
            "git tick held",
        ];
        let mut points = 0;
        let mut differences = Vec::new();
        for name in names {
            let temp = TempDir::new().unwrap();
            let work = sb_log::node_fs::canonicalize(temp.path()).unwrap();
            // The restart: a check, the scheduled run and the notice, with a sound install.
            let mut restart = scenario(name);
            if let Value::Object(fields) = &mut restart {
                fields.insert(
                    "ops",
                    Value::from(vec![Value::from("check"), Value::from("tick")]),
                );
                fields.insert("busy", Value::Bool(false));
            }
            let scenario_file = work.join("restart.json");
            fs::write(&scenario_file, json::stringify(&restart).unwrap()).unwrap();
            for nth in 1.. {
                let root = work.join("root");
                let kept = work.join("kept");
                for dir in [&root, &kept] {
                    let _ = fs::remove_dir_all(dir);
                }
                fs::create_dir_all(&root).unwrap();
                let Some(point) = killed(name, &root, &work, nth) else {
                    assert!(nth > 2, "{name}: only {} writes", nth - 1);
                    break;
                };
                points += 1;
                copy(&root, &kept);
                let ported =
                    without_times(&json::stringify(&port(&restart, &root)).unwrap().to_string());
                fs::remove_dir_all(&root).unwrap();
                copy(&kept, &root);
                let theirs = without_times(
                    &json::stringify(&original(&scenario_file, &root))
                        .unwrap()
                        .to_string(),
                );
                if ported != theirs {
                    // Both texts from a little before where they part.
                    let same = ported
                        .chars()
                        .zip(theirs.chars())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let from = |t: &str| -> String {
                        t.chars().skip(same.saturating_sub(100)).take(400).collect()
                    };
                    differences.push(format!(
                        "{name}, killed before `{point}`\n  port {}\n  original {}",
                        from(&ported),
                        from(&theirs)
                    ));
                }
            }
        }
        println!("{points} kills, {} restarts that differ", differences.len());
        assert!(
            differences.is_empty(),
            "{}",
            differences
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

//! The root commands against what the original printed:
//! `rust/fixtures/sb-app/W10-SWT1/record.ts` recorded each as a process.
// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

mod w10_swt1_world;
#[cfg(windows)]
#[allow(dead_code)]
#[path = "win_fakes/mod.rs"]
mod win_fakes;

use sb_js::Regex;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, TempDir, load_here};
use w10_swt1_world::{Install, repository};

trait Run {
    fn run(&self, case: &Case) -> (i64, String, String);
}

impl Run for Install {
    fn run(&self, case: &Case) -> (i64, String, String) {
        let input = &case.input;
        let text = |v: &Value| v.as_str().unwrap().to_string_lossy();
        let home_folder = TempDir::new().unwrap();
        let home = home_folder.path();
        let fill = |text: &str| text.replace("<home>", &home);

        let _ = fs::remove_dir_all(format!("{}/.strada", self.root));
        fs::create_dir_all(format!("{}/.git", self.root)).unwrap();
        fs::create_dir_all(format!("{home}/.strada")).unwrap();
        let write = |name: &str, content: &str| {
            let file = format!("{home}/{name}");
            fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
            fs::write(&file, fill(content)).unwrap();
            if name.starts_with("bin/") {
                sb_log::node_fs::set_mode(&file, 0o755).unwrap();
                #[cfg(windows)]
                win_fakes::program(Path::new(&file));
            }
        };
        if let Some(files) = input.get("files").and_then(Value::as_object) {
            for (name, content) in files.iter() {
                write(&name.to_string_lossy(), &text(content));
            }
        }
        for (name, content) in input
            .get("fakes")
            .and_then(Value::as_object)
            .unwrap()
            .iter()
        {
            write(&format!("bin/{}", name.to_string_lossy()), &text(content));
        }

        let argv: Vec<String> = input
            .get("argv")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|a| fill(&text(a)))
            .collect();
        let mut command = Command::new(format!("{}/strada-program", self.root));
        command
            .args(&argv)
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", format!("{home}/bin:/usr/bin:/bin"))
            .env("HOME", &home)
            .env("TMPDIR", &home)
            .env("TZ", "UTC")
            .env("LANG", "en_US.UTF-8")
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .env("STRADA_LAUNCH_CWD", &home)
            .env("STRADA_ENGINE", "rust")
            .env("GIT_MODE", text(input.get("git").unwrap()));
        if cfg!(windows) {
            command
                .env("PATH", sb_js::path::join(&[&home, "bin"]))
                .env("USERPROFILE", &home)
                .env("TEMP", &home)
                .env("TMP", &home)
                .env("STRADA_HOME", sb_js::path::join(&[&home, ".strada"]));
            for name in ["SystemRoot", "ComSpec", "PATHEXT"] {
                command.env(name, std::env::var_os(name).unwrap_or_default());
            }
        }
        if let Some(env) = input.get("env").and_then(Value::as_object) {
            for (name, value) in env.iter() {
                command.env(name.to_string_lossy(), fill(&text(value)));
            }
        }
        let stdin = input.get("stdin").map(text);
        command
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        if let Some(stdin) = stdin {
            // A command that ends without reading closes the pipe.
            let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        }
        let out = child.wait_with_output().unwrap();
        let mut time = Regex::new(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?", "g").unwrap();
        let mut clean = |bytes: &[u8]| {
            // Output of JSON holds a folder as JSON writes it.
            let text = String::from_utf8_lossy(bytes)
                .replace(&home.replace('\\', r"\\"), "<home>")
                .replace(&home, "<home>")
                .replace(&self.root.replace('\\', r"\\"), "<install>")
                .replace(&self.root, "<install>")
                .replace(&repository().to_string_lossy().into_owned(), "<repository>")
                .replace(&self.version, "<version>");
            time.replace(&text, "<time>").unwrap_or(text)
        };
        (
            i64::from(out.status.code().unwrap_or(-1)),
            clean(&out.stdout),
            clean(&out.stderr),
        )
    }
}

#[test]
fn every_recorded_command_says_what_the_original_said() {
    replay("root.json");
}

/// What these print is the machine's own: its memory and its processor. Recorded on Linux x64.
#[test]
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    ignore = "recorded on Linux x64; the text is the machine's own"
)]
fn the_commands_that_describe_the_machine_say_what_the_original_said() {
    replay("machine.json");
}

fn replay(name: &str) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-SWT1")
        .join(name);
    let cases = load_here(&fixture).unwrap();
    let only = std::env::var("SWT1_CASE").ok();
    let install = Install::new();
    let mut wrong = Vec::new();
    for case in &cases {
        if only.as_ref().is_some_and(|only| !case.name.contains(only)) {
            continue;
        }
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: not a returned value", case.name);
        };
        let field = |name: &str| {
            expected
                .get(name)
                .and_then(Value::as_str)
                .unwrap()
                .to_string_lossy()
        };
        let code = expected.get("code").and_then(Value::as_number).unwrap() as i64;
        let got = install.run(case);
        let wanted = (code, field("stdout"), field("stderr"));
        if got != wanted {
            wrong.push(format!(
                "== {}\n-- wanted {wanted:?}\n-- got    {got:?}",
                case.name
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}

//! `strada preset ...` as the original ran it (`rust/fixtures/sb-app/record-preset.ts`),
//! against the built binary: what it wrote, how it left, and every file of the home.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use common::{Install, Screen, read_all, spawning};
#[cfg(unix)]
use common::{make_raw, pty};
use sb_js::Regex;
use sb_js::json::{Object, Value};
use sb_log::node_fs::{mode_of, set_mode, symlink};
use sb_log::node_process::host_name;
use sb_replay::{Case, Outcome, TempDir, load_here, replay};

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn entries(setup: &Value, name: &str) -> Vec<(String, Value)> {
    let Some(Value::Object(found)) = setup.get(name) else {
        return Vec::new();
    };
    found
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.clone()))
        .collect()
}

fn fill(content: &str, home: &str) -> String {
    content
        .replace("<pid>", &std::process::id().to_string())
        .replace("<host>", &host_name())
        .replace("<home>", home)
}

fn clean(content: &str, home: &str) -> String {
    let pid = std::process::id();
    let content = content
        .replace(home, "<home>")
        .replace(&host_name(), "<host>")
        .replace(&format!("\"pid\":{pid}"), "\"pid\":<pid>")
        .replace(&format!("pid {pid} "), "pid <pid> ");
    // A temp file a failed save leaves behind has a name of its own each time.
    let mut tmp = Regex::new(r"\.env\.\d+\.\d+\.\d+\.[0-9a-f]{8}\.tmp", "g").unwrap();
    tmp.replace(&content, ".env.<tmp>.tmp").unwrap()
}

/// The built binary, with what the case puts in front of it: a shell that limits or redirects
/// and then becomes the program, and an output stream that is a full pipe.
fn command(program: &Path, setup: &Value) -> Command {
    let mut words: Vec<OsString> = vec![program.into()];
    if let Some(shell) = setup.get("shell") {
        let script = format!("{}; exec \"$@\"", text(shell));
        let before: [OsString; 4] = [
            "/bin/bash".into(),
            "-c".into(),
            script.into(),
            "bash".into(),
        ];
        words.splice(0..0, before);
    }
    let on = |name: &str| setup.get(name) == Some(&Value::Bool(true));
    if on("fullStdout") || on("fullStderr") {
        let helper =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/full-pipe.pl");
        let stream = if on("fullStderr") { "2" } else { "1" };
        let mode = if on("blocking") {
            "blocking"
        } else {
            "nonblocking"
        };
        // Far longer than the program takes to start, so that a write it gives up on stays
        // lost; a program that leaves ends the wait at once.
        let before: [OsString; 5] = [
            "perl".into(),
            helper.into(),
            "10".into(),
            stream.into(),
            mode.into(),
        ];
        words.splice(0..0, before);
    }
    let mut words = words.into_iter();
    let mut command = Command::new(words.next().unwrap());
    command.args(words);
    command
}

fn snapshot(home: &str, under: &str, out: &mut BTreeMap<String, Value>) {
    for entry in fs::read_dir(format!("{home}/{under}")).unwrap() {
        let entry = entry.unwrap();
        let file = entry.file_name().to_string_lossy().into_owned();
        let name = if under.is_empty() {
            file
        } else {
            format!("{under}/{file}")
        };
        let kind = entry.file_type().unwrap();
        let full = format!("{home}/{name}");
        let found = if kind.is_symlink() {
            Value::from("link")
        } else if kind.is_dir() {
            snapshot(home, &name, out);
            Value::from("dir")
        } else {
            let content = String::from_utf8_lossy(&fs::read(&full).unwrap()).into_owned();
            let mode = mode_of(&fs::metadata(&full).unwrap()) & 0o777;
            Value::Array(vec![
                clean(&content, home).into(),
                Value::Number(f64::from(mode)),
            ])
        };
        out.insert(clean(&name, home), found);
    }
}

fn code(status: ExitStatus) -> Value {
    match status.code() {
        Some(code) => Value::Number(f64::from(code)),
        #[cfg(unix)]
        None => format!(
            "signal {:?}",
            std::os::unix::process::ExitStatusExt::signal(&status)
        )
        .into(),
        #[cfg(windows)]
        None => "no exit code".into(),
    }
}

fn run(shared: &Install, setup: &Value) -> Value {
    // A command that may take its install for a source checkout writes there: it gets its own.
    let own = (setup.get("install") == Some(&Value::Bool(true))).then(Install::new);
    let install = own.as_ref().unwrap_or(shared);
    let made = TempDir::new().unwrap();
    let home = made.path();
    let scratch = TempDir::new().unwrap();
    fs::create_dir(format!("{home}/.strada")).unwrap();
    for (path, content) in entries(setup, "files") {
        let content = text(&content);
        let full = format!("{home}/{path}");
        fs::create_dir_all(Path::new(&full).parent().unwrap()).unwrap();
        if content == "dir" {
            fs::create_dir_all(&full).unwrap();
        } else if let Some(target) = content.strip_prefix("-> ") {
            symlink(target, &full).unwrap();
        } else {
            fs::write(&full, fill(&content, &home)).unwrap();
            set_mode(&full, 0o644).unwrap();
        }
    }

    let argv: Vec<String> = setup
        .get("argv")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(text)
        .collect();
    let mut command = command(&install.program(), setup);
    command
        .args(&argv)
        .current_dir(install.dir.path())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", &home)
        .env("TMPDIR", scratch.path())
        .env("TZ", "UTC")
        .env("LANG", "en_US.UTF-8")
        .env("STRADA_SOURCE_CHECKOUT", "false")
        .env("STRADA_LAUNCH_CWD", &home)
        .stdin(Stdio::null());
    // The home and the temporary folder are named by other variables there, and a process needs
    // `SystemRoot` to start its libraries.
    if cfg!(windows) {
        command
            .env("USERPROFILE", &home)
            .env("TEMP", scratch.path())
            .env("TMP", scratch.path())
            .env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
    }
    // Perl, which holds the full pipe, warns on standard error where the locale is not installed.
    if setup.get("fullStdout").is_some() || setup.get("fullStderr").is_some() {
        command.env("PERL_BADLANG", "0");
    }
    for (key, value) in entries(setup, "env") {
        match value {
            Value::Null => command.env_remove(&key),
            value => command.env(&key, fill(&text(&value), &home)),
        };
    }

    let columns = |name: &str| setup.get(name).and_then(Value::as_number);
    let guard = spawning();
    #[cfg_attr(windows, allow(unused_mut))]
    let mut screens: [Option<Screen>; 2] = [None, None];
    for (slot, name) in ["columns", "errColumns"].into_iter().enumerate() {
        let stream = match columns(name) {
            #[cfg(unix)]
            Some(width) => {
                let terminal = pty(width as u16);
                make_raw(&terminal.slave);
                let held = terminal.slave.try_clone().unwrap();
                screens[slot] = Some(Screen::watch(terminal.master, held));
                Stdio::from(terminal.slave)
            }
            #[cfg(windows)]
            Some(_) => unreachable!("no case here asks for a terminal"),
            None => Stdio::piped(),
        };
        if slot == 0 && setup.get("closedStdout") == Some(&Value::Bool(true)) {
            let (reader, writer) = std::io::pipe().unwrap();
            drop(reader);
            command.stdout(writer);
        } else if slot == 0 {
            command.stdout(stream);
        } else {
            command.stderr(stream);
        }
    }
    let mut child = command.spawn().unwrap();
    // Closes this process's copy of the terminals, so that reading them ends.
    drop(command);
    drop(guard);

    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();
    // Nothing when the stream is a terminal or a pipe nobody reads.
    let (mut stdout, mut stderr) = std::thread::scope(|scope| {
        let err = scope.spawn(|| err_pipe.map(read_all).unwrap_or_default());
        let out = out_pipe.map(read_all).unwrap_or_default();
        (out, err.join().unwrap())
    });
    let status = child.wait().unwrap();
    let [out_screen, err_screen] = screens;
    if let Some(screen) = out_screen {
        stdout = screen.finish();
    }
    if let Some(screen) = err_screen {
        stderr = screen.finish();
    }

    let mut files = BTreeMap::new();
    snapshot(&home, "", &mut files);
    let files: Object = files.into_iter().collect();
    let said = |bytes: Vec<u8>| Value::from(clean(&String::from_utf8_lossy(&bytes), &home));
    let mut result = Object::new();
    result.insert("stdout", said(stdout));
    result.insert("stderr", said(stderr));
    result.insert("code", code(status));
    result.insert("files", Value::Object(files));
    if own.is_some() {
        let written = fs::read_to_string(install.dir.join(".env"));
        result.insert("installEnv", written.map_or(Value::Null, Value::from));
    }
    Value::Object(result)
}

#[test]
fn the_recorded_runs_of_the_original_replay_equal() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/preset.json");
    let install = Install::new();
    let mut cases = load_here(&fixture).unwrap();
    assert_eq!(cases.len(), 276);
    // Windows has no pseudo-terminal, no `/bin/bash` before the command and no full pipe that
    // `full-pipe.pl` fills.
    cases.retain(|case| cfg!(unix) || !needs_unix(&case.input));
    let report = replay(&cases, |case: &Case| {
        let input = case.input.as_array().unwrap();
        Outcome::ok(run(&install, input.first().unwrap()))
    });
    assert!(report.failed == 0, "{report}");
}

fn needs_unix(input: &Value) -> bool {
    let setup = input.as_array().and_then(|all| all.first()).unwrap();
    [
        "shell",
        "columns",
        "errColumns",
        "fullStdout",
        "fullStderr",
        "closedStdout",
    ]
    .iter()
    .any(|name| setup.get(name).is_some())
}

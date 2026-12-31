//! What the independent check of W11-DEV1 found the recorded cases did not hold. Every
//! expected text is what the original script printed for the same input.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
// Only the cases that run a `/bin/sh` fake read a child's output line by line.
#[cfg(unix)]
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;
#[cfg(unix)]
use std::process::Stdio;

use sb_replay::TempDir;
use sb_replay::sink::{Body, Reply, Sink};

struct World {
    _temp: TempDir,
    root: String,
}

impl World {
    fn new() -> World {
        let temp = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
        let root = root.to_str().unwrap().to_owned();
        let world = World { _temp: temp, root };
        for dir in ["tmp", "home"] {
            fs::create_dir_all(format!("{}/{dir}", world.root)).unwrap();
        }
        for rel in [
            "agents/providers/provider-registry",
            "agents/providers/provider.interface",
            "agents/providers/model-intelligence",
            "utils/logger",
            "common/env-proxy",
            "assets-local/local-model-runner",
            "assets-local/model-catalog",
            "assets-local/weights-lock",
        ] {
            world.put(&format!("dist/{rel}.js"), "");
        }
        world
    }

    fn put(&self, rel: &str, content: &str) {
        let file = format!("{}/{rel}", self.root);
        fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }

    // The stand-in for `python3` is a `/bin/sh` script.
    #[cfg(unix)]
    /// The recording's stand-in for `python3`, with `first` before what it does.
    fn put_python(&self, rel: &str, first: &str) {
        let python = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-devtools/W11-DEV1/worlds/python");
        let python = fs::read_to_string(python)
            .unwrap()
            .replace("MODE=__MODE__", &format!("MODE=ok\n{first}"));
        self.put(rel, &python);
        self.executable(rel);
    }

    // Only the `/bin/sh` fakes are made executable.
    #[cfg(unix)]
    fn executable(&self, rel: &str) {
        let file = format!("{}/{rel}", self.root);
        sb_log::node_fs::set_mode(file, 0o755).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = &self.root;
        let mut command = Command::new(env!("CARGO_BIN_EXE_strada-dev"));
        command
            .args(args)
            .current_dir(root)
            .env_clear()
            // Without it Windows opens no socket; libuv hands it on. Unset elsewhere.
            .envs(std::env::var_os("SystemRoot").map(|v| ("SystemRoot", v)))
            .env("PATH", format!("{root}/bin:/usr/bin:/bin"))
            .env("HOME", format!("{root}/home"))
            .env("TMPDIR", format!("{root}/tmp"))
            // Node asks `TEMP` for the temporary folder on Windows.
            .envs(cfg!(windows).then(|| ("TEMP", format!("{root}/tmp"))))
            .env("STRADA_DEV_REPO_ROOT", root);
        command
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String, String) {
        let ran = self
            .command(args)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        (
            ran.status.code(),
            String::from_utf8_lossy(&ran.stdout).into_owned(),
            String::from_utf8_lossy(&ran.stderr).into_owned(),
        )
    }

    /// A corpus of two files, each declaring `methods`.
    fn put_corpus(&self, methods: &[&str]) {
        let corpus = "benchmarks/corpus/unity-synth-v1-s";
        for name in ["A", "B"] {
            let body: String = methods
                .iter()
                .map(|m| format!("  public void {m}(int id, float delta) {{ {name}.{m}(id); }}\n"))
                .collect();
            self.put(
                &format!("{corpus}/Assets/Scripts/{name}.cs"),
                &format!("public class {name} {{\n{body}}}\n"),
            );
        }
        self.put(&format!("{corpus}/Docs/a.md"), "# Notes\n");
    }
}

#[test]
fn a_method_named_like_an_operator_leaves_no_query_and_the_error_keeps_its_name() {
    let world = World::new();
    world.put_corpus(&["OR"]);
    let (code, out, err) = world.run(&["retrieval-quality"], &[]);
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert_eq!(
        err,
        "VaultQueryError: Vault query is empty after sanitization\n"
    );
}

#[test]
fn a_text_for_the_recorded_families_has_a_split_without_metrics() {
    let world = World::new();
    world.put_corpus(&["UpdateBuff"]);
    let (code, _, err) = world.run(&["retrieval-quality", "--record"], &[]);
    assert_eq!(code, Some(0), "{err}");
    let file = format!("{}/benchmarks/retrieval-baseline.json", world.root);
    let baseline = fs::read_to_string(&file).unwrap();
    let (before, _) = baseline.split_once("\"families\":").unwrap();
    fs::write(&file, format!("{before}\"families\": \"x\"}}")).unwrap();
    let (code, _, err) = world.run(&["retrieval-quality", "--check"], &[]);
    assert_eq!(code, Some(1));
    assert!(
        err.starts_with("\n5 metric(s) missing from the baseline — NOT GATED"),
        "{err}"
    );
    assert!(err.contains("\n  split/nDCG@10 (measured "), "{err}");
    assert!(
        err.ends_with(
            "\nRetrieval quality regressed:\n  family \"exact\" is missing from the baseline\n"
        ),
        "{err}"
    );
}

// Windows refuses the weights check before it looks at `LIVE_VERIFY_PYTHON`.
#[cfg(unix)]
#[test]
fn an_empty_python_is_refused_before_anything_starts() {
    let world = World::new();
    let (code, out, _) = world.run(&["live-verify-weights"], &[("LIVE_VERIFY_PYTHON", "")]);
    assert_eq!(code, Some(1));
    assert!(
        out.contains(
            "[FAIL] Fetch-only venv (no inference stack) — The argument 'file' cannot be empty. Received ''\n"
        ),
        "{out}"
    );
}

// a script that `/bin/sh` runs for want of an interpreter line.
#[cfg(unix)]
#[test]
fn a_python_without_an_interpreter_line_is_run_by_sh() {
    let world = World::new();
    world.put("bin/plain", "echo \"plain $1\"; exit 3\n");
    world.executable("bin/plain");
    let python = format!("{}/bin/plain", world.root);
    let (code, out, _) = world.run(&["live-verify-weights"], &[("LIVE_VERIFY_PYTHON", &python)]);
    assert_eq!(code, Some(1));
    assert!(
        out.contains(" — plain --version failed (exit 3): plain --version\n"),
        "{out}"
    );
}

// the stand-in for `python3` is a `/bin/sh` script.
#[cfg(unix)]
#[test]
fn a_progress_line_of_the_fetch_is_printed_while_the_fetch_runs() {
    let world = World::new();
    let go = format!("{}/go", world.root);
    // The fetch ends only once the test has read the line.
    world.put_python(
        "bin/python3",
        &format!(
            "case \"$1\" in *fetch_weights.py) n=0; while [ ! -e '{go}' ]; do n=$((n+1)); [ $n -lt 100 ] || {{ echo 'nobody read the line' >&2; exit 9; }}; sleep 0.1; done;; esac"
        ),
    );
    let mut child = world
        .command(&["live-verify-weights"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut printed = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if line.starts_with("live-verify-weights:   runner: downloading ") {
            fs::write(&go, "").unwrap();
        }
        printed.push(line);
    }
    let _ = child.wait().unwrap();
    assert!(
        printed
            .iter()
            .any(|l| l.contains("[PASS] Runner weights fetch from the hub")),
        "{printed:#?}"
    );
}

#[test]
fn an_empty_log_level_fails_every_check_and_sends_nothing() {
    let sink = Sink::start(Box::new(|_| {
        Some(Reply {
            status: 400,
            headers: Vec::new(),
            body: Body::Whole(b"{}".to_vec()),
        })
    }))
    .unwrap();
    let (code, out, _) = World::new().run(
        &["live-verify-providers"],
        &[
            ("OPENCODE_API_KEY", "invented"),
            ("OPENCODE_BASE_URL", &format!("{}/v1", sink.origin())),
            ("LIVE_VERIFY_LOG_LEVEL", ""),
        ],
    );
    assert_eq!(code, Some(1));
    let said = "            colors[Colorizer.allColors[lookup]] is not a function\n";
    assert_eq!(out.matches(said).count(), 3, "{out}");
    assert!(out.contains("\nVerdict: FAILED: completion, stream, tool\n"));
    assert!(sink.take().is_empty());
}

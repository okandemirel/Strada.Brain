//! `src/tests/unit/live-verify-weights.test.ts`, case by case under the original names, and the
//! script's case of `src/tests/integration/entry-guard-symlink.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sb_devtools::scripts::ci::live_verify_weights::{
    self as live, Check, WEIGHTS_CHECKS, fetch_packages_for, parse_weights_args,
};
use sb_js::json::{Value, parse};
use sb_replay::TempDir;
use sb_unity::assets_local::model_catalog::{LOCAL_MODEL_CATALOG, LocalModelSpec};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn smallest(catalog: &[(&str, f64, f64)]) -> Option<String> {
    let sizes: Vec<(f64, f64)> = catalog.iter().map(|m| (m.1, m.2)).collect();
    live::smallest_model(&sizes).map(|i| catalog[i].0.to_owned())
}

fn spec() -> &'static LocalModelSpec {
    let sizes: Vec<(f64, f64)> = LOCAL_MODEL_CATALOG
        .iter()
        .map(|m| (m.disk_gb, m.min_ram_gb))
        .collect();
    &LOCAL_MODEL_CATALOG[live::smallest_model(&sizes).unwrap()]
}

#[test]
fn picks_the_catalog_model_that_costs_least_to_fetch() {
    let least = LOCAL_MODEL_CATALOG
        .iter()
        .map(|m| m.disk_gb)
        .fold(f64::INFINITY, f64::min);
    assert!((spec().disk_gb - least).abs() < f64::EPSILON);
    // Ties go to less RAM, then catalog order.
    let tied = [
        ("a", 5.0, 12.0),
        ("b", 5.0, 8.0),
        ("c", 5.0, 8.0),
        ("d", 9.0, 1.0),
    ];
    assert_eq!(smallest(&tied).as_deref(), Some("b"));
    assert_eq!(smallest(&[]), None);
}

#[test]
fn installs_only_what_the_runner_s_fetch_imports_never_the_inference_stack() {
    for model in LOCAL_MODEL_CATALOG.iter() {
        let files = model.weight_files.as_deref();
        let packages = fetch_packages_for(files);
        let joined = packages.join(" ");
        for stack in [
            "torch",
            "transformers",
            "accelerate",
            "rembg",
            "onnxruntime",
        ] {
            assert!(!joined.contains(stack), "{}: {joined}", model.id);
        }
        if files.is_some_and(|f| !f.is_empty()) {
            assert_eq!(packages, ["huggingface_hub>=0.16.4,<1.0"]);
        } else {
            assert_eq!(packages, ["diffusers"]);
        }
    }
}

fn args(argv: &[&str]) -> Result<live::Flags, String> {
    let argv: Vec<String> = argv.iter().map(|a| (*a).to_owned()).collect();
    parse_weights_args(&argv, "/")
}

#[test]
fn parses_its_flags_and_refuses_what_it_does_not_know() {
    let flags = args(&["--model", "sd15", "--keep"]).unwrap();
    assert_eq!(flags.model.as_deref(), Some("sd15"));
    assert!(flags.keep);
    assert_eq!(flags.phase, None);
    assert_eq!(
        args(&["--phase", "adopt"]).unwrap().phase.as_deref(),
        Some("adopt")
    );
    let refused = |argv: &[&str]| args(argv).unwrap_err();
    assert!(refused(&["--phase", "download"]).contains("Unknown phase"));
    assert!(refused(&["--model"]).contains("Missing value"));
    assert!(refused(&["--json", "x"]).contains("Unknown argument"));
}

/// A lock holding one pin of the smallest model, `over` laid over it.
fn lock_with(over: &[(&str, &str)]) -> Value {
    let mut pin = vec![
        ("weightsRef", spec().weights_ref.as_str()),
        ("revision", SHA),
        ("recordedAt", "2026-09-26T00:00:00.000Z"),
    ];
    for (key, value) in over {
        pin.retain(|(own, _)| own != key);
        pin.push((key, value));
    }
    let fields: Vec<String> = pin
        .iter()
        .map(|(k, v)| format!("\"{k}\":\"{v}\""))
        .collect();
    parse(&format!(
        "{{\"version\":1,\"models\":{{\"{}\":{{{}}}}}}}",
        spec().id,
        fields.join(",")
    ))
    .unwrap()
}

#[test]
fn accepts_a_download_pin_only_as_a_full_commit_from_a_download_for_this_repo() {
    let judge =
        |lock: &Value| live::evaluate_download_pin(lock, &spec().id, &spec().weights_ref).unwrap();
    let good = judge(&lock_with(&[("origin", "download")]));
    assert!(good.ok);
    assert_eq!(good.revision.as_deref(), Some(SHA));
    let branch = judge(&lock_with(&[("origin", "download"), ("revision", "main")]));
    assert!(branch.detail.contains("not a 40-hex commit"));
    assert!(
        !judge(&lock_with(&[
            ("origin", "download"),
            ("revision", SHA.get(..12).unwrap())
        ]))
        .ok
    );
    assert!(
        judge(&lock_with(&[("origin", "disk")]))
            .detail
            .contains("expected \"download\"")
    );
    assert!(!judge(&lock_with(&[])).ok);
    let other = judge(&lock_with(&[
        ("origin", "download"),
        ("weightsRef", "someone/else"),
    ]));
    assert!(other.detail.contains("weightsRef"));
    let empty = parse("{\"version\":1,\"models\":{}}").unwrap();
    assert!(judge(&empty).detail.contains("no pin"));
    assert!(!judge(&parse("{\"version\":2,\"models\":{}}").unwrap()).ok);
}

/// What a good adoption process reports, with `over` laid over its members.
fn child(over: &[(&str, Option<&str>)]) -> Value {
    let mut members = vec![
        ("offline", "\"1\""),
        (
            "guardSelfTest",
            "{\"fetch\":true,\"net.Socket.connect\":true}",
        ),
        ("attempts", "[]"),
        ("outcome", "\"adopted\""),
        ("outcomeDetail", "\"from refs/main\""),
        ("readyAfter", "true"),
    ];
    for (key, value) in over {
        members.retain(|(own, _)| own != key);
        if let Some(value) = value {
            members.push((key, value));
        }
    }
    let fields: Vec<String> = members
        .iter()
        .map(|(k, v)| format!("\"{k}\":{v}"))
        .collect();
    parse(&format!("{{{}}}", fields.join(","))).unwrap()
}

#[test]
fn accepts_adoption_only_as_the_same_commit_from_disk_with_no_network_or_process_attempt() {
    let adopt = |child: &Value, lock: &Value| {
        live::evaluate_adoption(&spec().id, &spec().weights_ref, SHA, lock, child).unwrap()
    };
    let disk = lock_with(&[("origin", "disk")]);
    let good = child(&[]);
    assert!(adopt(&good, &disk).ok);
    assert!(
        adopt(&good, &disk)
            .detail
            .contains("0 network/process attempts")
    );
    let other = "f".repeat(40);
    let none = parse("{\"version\":1,\"models\":{}}").unwrap();
    let failures: [(Value, Value, &str); 10] = [
        (Value::Undefined, disk.clone(), "reported no result"),
        (
            child(&[("attempts", Some("[\"dns.lookup\"]"))]),
            disk.clone(),
            "tried network or process access: dns.lookup",
        ),
        (
            child(&[("guardSelfTest", Some("{\"fetch\":false}"))]),
            disk.clone(),
            "guard let through: fetch",
        ),
        (
            child(&[("guardSelfTest", Some("{}"))]),
            disk.clone(),
            "self-test did not run",
        ),
        (child(&[("offline", None)]), disk.clone(), "HF_HUB_OFFLINE"),
        (
            child(&[
                ("outcome", Some("\"ambiguous\"")),
                ("outcomeDetail", Some("\"2 complete snapshots\"")),
            ]),
            disk.clone(),
            "\"ambiguous\" (2 complete snapshots)",
        ),
        (
            good.clone(),
            lock_with(&[("origin", "disk"), ("revision", &other)]),
            "not the downloaded",
        ),
        (
            good.clone(),
            lock_with(&[("origin", "download")]),
            "expected \"disk\"",
        ),
        (good.clone(), none, "no pin after adoption"),
        (
            child(&[("readyAfter", Some("false"))]),
            disk.clone(),
            "readiness check failed after adoption",
        ),
    ];
    for (child, lock, reason) in &failures {
        let verdict = adopt(child, lock);
        assert!(!verdict.ok, "{reason}");
        assert!(
            verdict.detail.contains(reason),
            "{reason}: {}",
            verdict.detail
        );
    }
}

fn checks_in(states: [&str; 6]) -> Vec<Check> {
    WEIGHTS_CHECKS
        .iter()
        .zip(states)
        .map(|((id, title), state)| Check {
            id: (*id).to_owned(),
            title: (*title).to_owned(),
            state: state.to_owned(),
            detail: Some(format!("{id} detail")),
        })
        .collect()
}

#[test]
fn passes_only_when_all_six_checks_passed() {
    let checks = checks_in(["pass"; 6]);
    assert_eq!(live::summarize_checks(&checks).verdict, "PASS: 6/6 checks");
    assert_eq!(live::exit_code_for_checks(&checks), 0);
    assert!(
        live::format_weights_step_summary(&checks, Some("triposr"))
            .contains("### Live verify: local weights — PASS: 6/6 checks")
    );
}

#[test]
fn fails_on_a_failed_check_and_names_the_checks_that_never_ran_after_it() {
    let checks = checks_in(["pass", "pass", "fail", "not-run", "not-run", "not-run"]);
    assert_eq!(
        live::summarize_checks(&checks).verdict,
        "FAILED: download (not run after it: pin, readiness, adoption)"
    );
    assert_eq!(live::exit_code_for_checks(&checks), 1);
    assert!(live::format_weights_report(&checks, None).contains("Verdict: FAILED: download"));
}

#[test]
fn never_reports_an_unrun_check_as_a_pass_even_with_no_failure() {
    let checks = checks_in(["pass", "pass", "pass", "pass", "pass", "not-run"]);
    assert_eq!(live::exit_code_for_checks(&checks), 3);
    assert_eq!(live::summarize_checks(&checks).verdict, "NOT RUN: adoption");
    let summary = live::format_weights_step_summary(&checks, None);
    let pass = sb_js::Regex::new("PASS: \\d", "").unwrap().test(&summary);
    assert!(!pass.unwrap(), "{summary}");
}

#[test]
fn keeps_a_detail_with_a_pipe_from_breaking_the_summary_table() {
    let mut checks = checks_in([
        "fail", "not-run", "not-run", "not-run", "not-run", "not-run",
    ]);
    checks[0].detail = Some("a | b\nc".to_owned());
    assert!(live::format_weights_step_summary(&checks, None).contains("| a \\| b c |"));
}

/* Processes: the guard, and the adoption process. */

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
const GUARD_CHILD: &str = "SB_DEVTOOLS_GUARD_CHILD";

/// In a process of its own (the guard does not let go): the test below starts this test again
/// with `GUARD_CHILD` set.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn blocks_and_records_every_network_and_process_route_including_an_esm_import_of_child_process() {
    use sb_devtools::scripts::ci::network_guard;

    if std::env::var_os(GUARD_CHILD).is_some() {
        network_guard::install();
        let self_test = network_guard::self_test();
        // A program that is there on this system without the guard.
        let program = if cfg!(windows) {
            std::env::current_exe().unwrap()
        } else {
            "true".into()
        };
        let refused = [
            std::net::TcpStream::connect("127.0.0.1:9").is_err(),
            Command::new(program).arg("--list").status().is_err(),
        ];
        for (name, blocked) in self_test {
            println!("probe {blocked} {name}");
        }
        println!("after {refused:?}");
        println!("attempts {}", network_guard::attempts().join(" "));
        return;
    }
    let ran = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "blocks_and_records_every_network_and_process_route_including_an_esm_import_of_child_process",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(GUARD_CHILD, "1")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert_eq!(ran.status.code(), Some(0), "{out}");
    assert_eq!(out.matches("probe true ").count(), 5, "{out}");
    assert!(out.contains("after [true, true]"), "{out}");
    // The self-test's own probes are not counted; what came after is. macOS says nothing of
    // what its sandbox refused.
    let attempts = out
        .split_once("attempts")
        .and_then(|(_, rest)| rest.split('\n').next())
        .unwrap();
    if cfg!(windows) {
        let calls: Vec<&str> = attempts.split_whitespace().collect();
        assert_eq!(calls, ["socket", "CreateProcessW"], "{out}");
    }
    if cfg!(target_os = "linux") {
        let calls: Vec<&str> = attempts.split_whitespace().collect();
        assert_eq!(calls.first(), Some(&"socket"), "{out}");
        assert!(
            calls
                .iter()
                .any(|c| ["clone", "clone3", "fork", "vfork", "execve"].contains(c)),
            "{out}"
        );
    }
}

/// A checkout with the built files the command looks for, as empty stubs.
fn checkout(root: &Path) {
    for rel in [
        "assets-local/local-model-runner.js",
        "assets-local/model-catalog.js",
        "assets-local/weights-lock.js",
    ] {
        let file = root.join("dist").join(rel);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
}

#[test]
fn re_pins_the_cached_commit_from_disk_under_hf_hub_offline_1_with_no_network_or_process_attempt() {
    // Weights cached before the lock existed: the snapshot huggingface_hub writes, refs/main
    // naming it, no models.lock.json.
    let temp = TempDir::new().unwrap();
    let root = PathBuf::from(temp.path());
    checkout(&root);
    let repo = root.join(format!(
        "weights/hub/models--{}",
        spec().weights_ref.replace('/', "--")
    ));
    let snapshot = repo.join("snapshots").join(SHA);
    let files = spec()
        .weight_files
        .clone()
        .unwrap_or_else(|| vec!["unet/diffusion_pytorch_model.safetensors".to_owned()]);
    for name in files {
        let file = snapshot.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "weights\n").unwrap();
    }
    fs::create_dir_all(repo.join("refs")).unwrap();
    fs::write(repo.join("refs/main"), SHA).unwrap();

    let ran = Command::new(env!("CARGO_BIN_EXE_strada-dev"))
        .args(["live-verify-weights", "--phase", "adopt", "--model"])
        .arg(&spec().id)
        .current_dir(&root)
        .env_clear()
        // Without it Windows opens no socket; libuv hands it on. Unset elsewhere.
        .envs(std::env::var_os("SystemRoot").map(|v| ("SystemRoot", v)))
        .env("TMPDIR", &root)
        // Node asks `TEMP` for the temporary folder on Windows.
        .envs(cfg!(windows).then(|| ("TEMP", &root)))
        .env("STRADA_DEV_REPO_ROOT", &root)
        .env("STRADA_ASSETS_LOCAL_ROOT", &root)
        .env("HF_HUB_OFFLINE", "1")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&ran.stdout).into_owned();
    let err = String::from_utf8_lossy(&ran.stderr).into_owned();
    assert_eq!(ran.status.code(), Some(0), "{err}");
    let line = out
        .split('\n')
        .find_map(|l| l.strip_prefix("LIVE_VERIFY_ADOPT_RESULT "))
        .unwrap_or_else(|| panic!("{out}{err}"));
    let report = parse(line).unwrap();
    let lock = parse(&fs::read_to_string(root.join("models.lock.json")).unwrap()).unwrap();
    let verdict = live::evaluate_adoption(&spec().id, &spec().weights_ref, SHA, &lock, &report);
    let verdict = verdict.unwrap();
    assert!(verdict.ok, "{}: {line}", verdict.detail);
    let pin = lock.get("models").and_then(|m| m.get(&spec().id)).unwrap();
    for (key, want) in [
        ("revision", SHA),
        ("origin", "disk"),
        ("weightsRef", spec().weights_ref.as_str()),
    ] {
        let got = pin.get(key).and_then(Value::as_str).unwrap();
        assert_eq!(got.to_string_lossy(), want, "{key}");
    }
}

#[cfg(unix)]
#[test]
fn scripts_ci_live_verify_weights_mjs_runs_when_started_by_a_symlinked_path() {
    let temp = TempDir::new().unwrap();
    let link = Path::new(&temp.path()).join("linked-strada-dev");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_strada-dev"), &link).unwrap();
    let ran = Command::new(link)
        .args(["live-verify-weights", "--not-a-flag"])
        .env_clear()
        // Without it Windows opens no socket; libuv hands it on. Unset elsewhere.
        .envs(std::env::var_os("SystemRoot").map(|v| ("SystemRoot", v)))
        .env("STRADA_DEV_REPO_ROOT", temp.path())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&ran.stderr);
    assert!(err.contains("Unknown argument: --not-a-flag"), "{err}");
}

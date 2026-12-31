//! The cases of the original's tests for these tools, under their own names.
//! `fixtures/sb-devtools/W11-REL1/ported-tests.txt` lists them, and those left.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::process::Command;

// `executable` and `strings` serve the cases that need the `/bin/sh` fake.
use common::{World, cases, recorded, repository, text};
#[cfg(unix)]
use common::{executable, strings};
use sb_devtools::scripts::audit_env_coverage::{self, audit};
use sb_devtools::scripts::ci::release_acceptance::{
    ACCEPTANCE_SCENARIOS, Context, PackedRelease, PreviousOptions, PreviousOverrides,
    PreviousRelease, ScenarioResult, State, Step, StepState, Tools, compare_versions,
    exit_code_for_acceptance, format_acceptance_report, parse_acceptance_args, previous_version,
    resolve_previous_release, scenario_upgrade, summarize_acceptance,
};
use sb_devtools::scripts::release::cli_release_smoke as smoke;
use sb_js::json::Value;
use sb_log::runtime_paths::{self, Env};

fn joined(root: &Path, rel: &str) -> String {
    root.join(rel).to_string_lossy().into_owned()
}

fn run(command: &mut Command) -> (Option<i32>, String, String) {
    let out = command.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/* ─── env-audit-contract.test.ts ─────────────────────────────────────────── */

fn repository_audit() -> audit_env_coverage::AuditResult {
    audit(repository().to_str().unwrap()).unwrap()
}

#[test]
fn finds_no_drift_between_the_code_env_example_and_the_deploy_files() {
    let result = repository_audit();
    assert_eq!(result.undocumented, Vec::<String>::new());
    assert_eq!(result.unread, Vec::<String>::new());
    assert_eq!(result.deploy_unread, Vec::<String>::new());
}

#[test]
fn counts_reads_outside_the_env_var_name_union() {
    let result = repository_audit();
    for name in [
        "WEB_TRUSTED_ORIGINS",
        "PROVIDER_CHAIN_STRICT",
        "OPENCODE2_API_KEY",
        "HTTP_ALLOWED_HOSTS",
        "SYSTEM_PRESET",
    ] {
        assert!(result.reads.contains(name), "{name}");
    }
}

#[test]
fn reports_drift_in_a_tree_that_has_it_and_the_cli_fails_on_it() {
    let world = World::empty();
    let root = &world.root;
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/a.ts"),
        "export const x = process.env[\"NEW_KNOB\"];\n",
    )
    .unwrap();
    std::fs::write(root.join(".env.example"), "# STALE_KNOB=\n").unwrap();
    std::fs::write(
        root.join("Dockerfile"),
        "FROM node:22-alpine AS production\nENV UNREAD_PORT=1\n",
    )
    .unwrap();
    let result = audit(root.to_str().unwrap()).unwrap();
    assert_eq!(result.undocumented, ["NEW_KNOB"]);
    assert_eq!(result.unread, ["STALE_KNOB"]);
    assert_eq!(result.deploy_unread, ["UNREAD_PORT (Dockerfile)"]);

    let tool = env!("CARGO_BIN_EXE_strada-dev");
    let (code, out, _) = run(Command::new(tool).args(["audit-env", "--root"]).arg(root));
    assert_eq!(code, Some(1), "{out}");
    let (code, out, _) = run(Command::new(tool)
        .arg("audit-env")
        .env("STRADA_DEV_REPO_ROOT", repository())
        .current_dir(repository()));
    assert_eq!(code, Some(0), "{out}");
}

/// The Rust sources are scanned too; a test module in a file of its own is not the program.
#[test]
fn a_rust_test_module_in_its_own_file_is_no_read() {
    let world = World::empty();
    let src = world.root.join("rust/crates/sb-x/src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir(world.root.join("src")).unwrap();
    std::fs::write(world.root.join(".env.example"), "").unwrap();
    for name in ["a_test.rs", "a_tests.rs", "tests.rs", "latests.rs"] {
        let knob = name.replace(".rs", "").to_uppercase();
        let text = format!("fn f() {{ let _ = std::env::var(\"KNOB_{knob}\"); }}\n");
        std::fs::write(src.join(name), text).unwrap();
    }
    let result = audit(world.root.to_str().unwrap()).unwrap();
    assert_eq!(result.undocumented, ["KNOB_LATESTS"]);
}

/* ─── entry-guard-symlink.test.ts, the two cases of these scripts ────────── */

/// `strada-dev` started by a symlink to it from another folder: it belongs to the checkout that
/// holds the program, wherever this build's own folder is.
fn by_symlink(args: &[&str]) -> String {
    let world = World::empty();
    let (checkout, elsewhere) = (world.root.join("checkout"), world.root.join("elsewhere"));
    for dir in [
        checkout.join("src"),
        checkout.join("bin"),
        elsewhere.clone(),
    ] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for name in ["package.json", ".env.example"] {
        std::fs::copy(repository().join(name), checkout.join(name)).unwrap();
    }
    let named = |stem: &str| format!("{stem}{}", std::env::consts::EXE_SUFFIX);
    let program = checkout.join("bin").join(named("strada-dev"));
    std::fs::copy(env!("CARGO_BIN_EXE_strada-dev"), &program).unwrap();
    let link = elsewhere.join(named("linked"));
    sb_log::node_fs::symlink(program.to_str().unwrap(), link.to_str().unwrap()).unwrap();
    let (_, out, err) = run(Command::new(link)
        .args(args)
        .current_dir(&elsewhere)
        .env_remove("STRADA_DEV_REPO_ROOT"));
    out + &err
}

#[test]
fn the_env_audit_runs_when_started_by_a_symlinked_path() {
    let said = by_symlink(&["audit-env"]);
    assert!(said.contains("Env-Var Coverage Audit"), "{said}");
}

#[test]
fn the_release_acceptance_runs_when_started_by_a_symlinked_path() {
    let said = by_symlink(&["release-acceptance", "--not-a-flag"]);
    assert!(said.contains("Missing value for --not-a-flag"), "{said}");
}

/* ─── cli-release-smoke.test.ts ──────────────────────────────────────────── */

/// The sandbox of a run whose temporary folder is `world`'s.
fn sandbox(world: &World) -> smoke::Sandbox {
    let sandbox = smoke::create_smoke_sandbox(world.root.to_str().unwrap());
    std::fs::create_dir_all(&sandbox.home).unwrap();
    std::fs::create_dir_all(&sandbox.install_root).unwrap();
    sandbox
}

fn base_env(world: &World, process: &Env, sandbox: &smoke::Sandbox) -> Env {
    smoke::build_base_env(
        process,
        &joined(&world.root, "memory"),
        &joined(&world.root, "project"),
        sandbox,
    )
}

#[test]
fn keeps_home_the_strada_home_and_the_install_root_inside_the_runs_temp_root() {
    let world = World::empty();
    let sandbox = sandbox(&world);
    // A key exported in the developer's shell is cleared as well.
    let mut process = runtime_paths::process_env();
    process.insert("ANTHROPIC_API_KEY".into(), "from-developer-shell".into());
    let env = base_env(&world, &process, &sandbox);

    for key in [
        "HOME",
        "USERPROFILE",
        "STRADA_HOME",
        "STRADA_INSTALL_ROOT",
        "GIT_CONFIG_GLOBAL",
    ] {
        let value = Path::new(&env[key]);
        assert!(value.is_absolute(), "{key}");
        assert!(value.starts_with(&world.root), "{key}={value:?}");
    }
    assert_eq!(env["STRADA_SOURCE_CHECKOUT"], "false");
    assert_eq!(env["GIT_CONFIG_NOSYSTEM"], "1");
    assert_eq!(env["PROVIDER_CHAIN_STRICT"], "1");
    assert_eq!(env["AUTO_UPDATE_ENABLED"], "false");
    assert!(!env.contains_key("ANTHROPIC_API_KEY"));

    // The program that notes how it was started is a `/bin/sh` script.
    #[cfg(unix)]
    {
        // Nothing in the child's command line resolves from its cwd (the sandbox): a binary that
        // notes how it was started and leaves.
        let child = World::new(&recorded(), None);
        let noted = joined(&child.root, "noted");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$0\" \"$NODE_OPTIONS\" \"$@\" > '{noted}'\nexit 7\n"
        );
        std::fs::write(child.root.join("bin/strada"), script).unwrap();
        executable(&child.root.join("bin/strada"));
        child.tool(&["cli-release-smoke".to_owned()], &[]);
        let noted = std::fs::read_to_string(noted).unwrap();
        let lines: Vec<&str> = noted.lines().collect();
        assert!(Path::new(lines[0]).is_absolute(), "{noted}");
        assert!(
            lines[1].contains("--import \"file:") || lines[1].contains("--import file:"),
            "{noted}"
        );
        assert_eq!(&lines[2..], ["cli"]);
    }
}

#[test]
fn the_smokes_child_reads_no_developer_env_even_from_a_checkout_it_runs_in() {
    let world = World::empty();
    let sandbox = sandbox(&world);
    // A checkout holding the developer's own .env, standing where the repository stood.
    let checkout = world.root.join("checkout");
    std::fs::create_dir_all(checkout.join(".git")).unwrap();
    std::fs::write(
        checkout.join(".env"),
        "ANTHROPIC_API_KEY=from-developer-dotenv\n",
    )
    .unwrap();
    let mut env = base_env(&world, &runtime_paths::process_env(), &sandbox);
    env.insert(
        "STRADA_INSTALL_ROOT".into(),
        checkout.to_string_lossy().into_owned(),
    );

    // What the program does with that environment before any command of its own.
    let dotenv = runtime_paths::resolve_dotenv_path(&runtime_paths::RuntimePathOptions {
        env: Some(env.clone()),
        cwd: Some(sandbox.home.clone()),
        ..runtime_paths::RuntimePathOptions::default()
    });
    sb_config::config::config::load_dotenv_overlay(&mut env, None).unwrap();

    assert!(!env.contains_key("ANTHROPIC_API_KEY"));
    assert_eq!(dotenv, sb_js::path::join(&[&sandbox.strada_home, ".env"]));
}

#[test]
fn a_smoke_childs_git_cannot_reach_a_network_remote() {
    let world = World::empty();
    let sandbox = sandbox(&world);
    std::fs::write(&sandbox.git_config, smoke::OFFLINE_GIT_CONFIG).unwrap();
    let env = base_env(&world, &runtime_paths::process_env(), &sandbox);
    let (_, _, stderr) = run(Command::new("git")
        .args([
            "ls-remote",
            "--",
            "https://github.com/okandemirel/Strada.MCP.git",
        ])
        .current_dir(&world.root)
        .env_clear()
        // Without it Windows opens no socket; libuv hands it on. Unset elsewhere.
        .envs(std::env::var_os("SystemRoot").map(|v| ("SystemRoot", v)))
        .envs(&env)
        .env("GIT_ALLOW_PROTOCOL", "https")
        .env("GIT_TERMINAL_PROMPT", "0"));
    assert!(stderr.contains("smoke-offline"), "{stderr}");
}

#[test]
fn waits_for_the_fallbacks_answer_which_the_echoed_prompt_does_not_contain() {
    let prompt = sb_js::to_lower_case(smoke::PROVIDER_FALLBACK_PROMPT);
    assert_eq!(smoke::PROVIDER_FALLBACK_ANSWER, "provider fallback ok");
    assert!(!prompt.contains(smoke::PROVIDER_FALLBACK_ANSWER));
    // The mock recognises the scenario by this phrase.
    assert!(prompt.contains("provider fallback smoke"));
}

/* ─── release-acceptance.test.ts ─────────────────────────────────────────── */

fn result(id: &str, state: State, runnable_here: bool) -> ScenarioResult {
    ScenarioResult {
        id: id.to_owned(),
        title: id.to_owned(),
        runnable_here,
        state,
        scope: Some("scope text".into()),
        why_not: Some("why not text".into()),
        reason: None,
        steps: Vec::new(),
        duration_ms: None,
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn declares_the_three_scenarios_a_release_must_prove_plus_the_ones_this_host_cannot() {
    let by_id = |id: &str| ACCEPTANCE_SCENARIOS.iter().find(|s| s.id == id).unwrap();
    for id in ["clean-install", "upgrade", "restore"] {
        assert!(by_id(id).runnable_here, "{id} is runnable here");
        assert!(by_id(id).scope.is_some_and(|s| !s.is_empty()), "{id}");
    }
    for id in ["registry-install", "docker-image"] {
        assert!(!by_id(id).runnable_here, "{id} is not runnable here");
        assert!(by_id(id).why_not.is_some_and(|s| !s.is_empty()), "{id}");
    }
}

#[test]
fn names_the_limits_of_each_runnable_scenario_in_its_own_scope_text() {
    let scope = |id: &str| {
        let found = ACCEPTANCE_SCENARIOS.iter().find(|s| s.id == id);
        found.and_then(|s| s.scope).unwrap_or("")
    };
    assert!(scope("clean-install").contains("registry resolution is NOT exercised"));
    assert!(scope("upgrade").contains("auto-updater's own download/restart path is NOT exercised"));
    assert!(scope("restore").contains("remote sync (rclone/S3) is NOT exercised"));
}

#[test]
fn counts_a_proven_run_and_exits_0() {
    let results = [
        result("clean-install", State::Proven, true),
        result("upgrade", State::Proven, true),
        result("restore", State::Proven, true),
        result("registry-install", State::NotRun, false),
        result("docker-image", State::NotRun, false),
    ];
    let summary = summarize_acceptance(&results);
    assert_eq!(
        summary.proven,
        ids(&["clean-install", "upgrade", "restore"])
    );
    assert_eq!(summary.not_run, ids(&[]));
    assert_eq!(
        summary.not_provable_here,
        ids(&["registry-install", "docker-image"])
    );
    assert!(summary.verdict.contains("PROVEN: 3/3"));
    assert_eq!(exit_code_for_acceptance(&results), 0);
}

#[test]
fn never_treats_a_runnable_scenario_that_did_not_run_as_a_pass() {
    let results = [
        result("clean-install", State::Proven, true),
        result("upgrade", State::NotRun, true),
        result("restore", State::Proven, true),
        result("docker-image", State::NotRun, false),
    ];
    let summary = summarize_acceptance(&results);
    assert_eq!(summary.not_run, ids(&["upgrade"]));
    assert!(!summary.proven.contains(&"upgrade".to_owned()));
    assert!(summary.verdict.contains("NOT PROVEN"));
    assert_eq!(exit_code_for_acceptance(&results), 3);
}

#[test]
fn exits_1_when_a_scenario_failed_even_if_the_others_are_proven() {
    let results = [
        result("clean-install", State::Proven, true),
        result("upgrade", State::Proven, true),
        result("restore", State::Failed, true),
    ];
    assert!(
        summarize_acceptance(&results)
            .verdict
            .contains("FAILED: restore")
    );
    assert_eq!(exit_code_for_acceptance(&results), 1);
}

#[test]
fn does_not_let_a_host_unrunnable_scenario_hold_the_exit_code_hostage() {
    let results = [
        result("clean-install", State::Proven, true),
        result("upgrade", State::Proven, true),
        result("restore", State::Proven, true),
        result("docker-image", State::NotRun, false),
    ];
    assert_eq!(exit_code_for_acceptance(&results), 0);
}

#[test]
fn prints_not_run_rows_with_their_reason_and_never_labels_them_proven() {
    let mut upgrade = result("upgrade", State::NotRun, true);
    upgrade.reason = Some("the older install created no databases".into());
    let report = format_acceptance_report(&[
        result("clean-install", State::Proven, true),
        upgrade,
        result("docker-image", State::NotRun, false),
    ]);
    assert!(report.contains("NOT RUN"));
    assert!(report.contains("reason: the older install created no databases"));
    assert!(report.contains("Not provable on this host"));
    let line = report
        .split('\n')
        .find(|l| l.starts_with("upgrade"))
        .unwrap();
    assert!(line.contains("NOT RUN"));
    assert!(!line.contains("PROVEN"));
}

#[test]
fn prints_a_not_measured_step_as_not_measured_rather_than_ok() {
    let mut scenario = result("clean-install", State::Proven, true);
    scenario.steps = vec![
        Step {
            name: "boots against a fresh home".into(),
            state: StepState::Ok,
            detail: None,
        },
        Step {
            name: "registry resolution".into(),
            state: StepState::NotMeasured,
            detail: Some("node_modules symlinked".into()),
        },
    ];
    let report = format_acceptance_report(&[scenario]);
    assert!(report.contains("[ok] boots against a fresh home"));
    assert!(report.contains("[NOT MEASURED] registry resolution — node_modules symlinked"));
}

#[test]
fn parses_the_flags_and_rejects_an_unknown_scenario_id() {
    let parse = |args: &[&str]| parse_acceptance_args(&ids(args), "/work");
    let flags = parse(&[
        "--only",
        "restore,upgrade",
        "--json",
        "out/report.json",
        "--keep",
        "--port",
        "4100",
    ])
    .unwrap();
    assert_eq!(flags.only, Some(ids(&["restore", "upgrade"])));
    assert!(flags.keep);
    assert!((flags.port - 4100.0).abs() < f64::EPSILON);
    assert!(Path::new(&flags.json.unwrap()).ends_with("out/report.json"));
    assert!(
        parse(&["--only", "nope"])
            .unwrap_err()
            .contains("Unknown scenario")
    );
    assert!(parse(&["--json"]).unwrap_err().contains("Missing value"));
}

#[test]
fn derives_the_older_version_an_upgrade_starts_from() {
    assert_eq!(previous_version("4.2.922").unwrap(), "4.2.921");
    assert_eq!(previous_version("4.3.0").unwrap(), "4.2.0");
    assert_eq!(previous_version("5.0.0").unwrap(), "4.0.0");
    assert_eq!(compare_versions("4.2.922", "4.2.921"), 1);
    assert_eq!(compare_versions("4.2.921", "4.2.921"), 0);
}

/* ─── release acceptance wiring ──────────────────────────────────────────── */

#[test]
fn the_tool_exposes_the_runner() {
    // npm exposes the runner as a script; here it is a command of the tool.
    let (code, _, err) = run(&mut Command::new(env!("CARGO_BIN_EXE_strada-dev")));
    assert_eq!(code, Some(2));
    assert!(err.contains("release-acceptance"), "{err}");
}

// expects exit 0 after a shutdown by `SIGTERM`; Windows can only kill the daemon.
#[cfg(unix)]
#[test]
fn the_boot_smoke_accepts_the_overrides_the_runner_drives_it_with() {
    let recorded = recorded();
    let case = cases(&recorded, "boot")
        .into_iter()
        .find(|case| text(case, "name") == "home-kept")
        .unwrap();
    let world = World::new(&recorded, case.get("world"));
    let mut env = common::pairs(case.get("env"));
    // Another free port than the recorded case, which may be running beside this one.
    env.retain(|(name, _)| name != "BOOT_SMOKE_PORT");
    env.push(("BOOT_SMOKE_PORT".into(), "21990".into()));
    let ran = world.tool(&["boot-smoke".to_owned()], &env);
    assert_eq!(ran.code, Some(0.0), "{}", ran.err);
    // An overridden home survives the smoke: the upgrade scenario reads it.
    for kept in strings(case.get("kept").unwrap()) {
        assert!(world.root.join(&kept).exists(), "{kept}");
    }
}

/* ─── the upgrade scenario needs REAL older code ─────────────────────────── */

/// An unpacked release file set: `package.json` plus a marker naming its code.
fn release_dir(root: &Path, version: &str, marker: &str) -> std::path::PathBuf {
    let dir = root.join(format!("release-{version}/package"));
    std::fs::create_dir_all(dir.join("dist")).unwrap();
    std::fs::write(
        dir.join("package.json"),
        format!("{{\"name\":\"strada-brain\",\"version\":\"{version}\"}}"),
    )
    .unwrap();
    std::fs::write(dir.join("dist/marker.txt"), marker).unwrap();
    dir
}

/// A real `.tgz` shaped like `npm pack` output.
fn release_tarball(root: &Path, version: &str, marker: &str) -> std::path::PathBuf {
    let dir = release_dir(root, version, marker);
    let tgz = root.join(format!("strada-brain-{version}.tgz"));
    let (code, _, err) = run(Command::new("tar")
        .arg("-czf")
        .arg(&tgz)
        .arg("-C")
        .arg(dir.parent().unwrap())
        .arg("package"));
    assert_eq!(code, Some(0), "{err}");
    tgz
}

fn not_attempted(_: &str, _: &str) -> Result<PackedRelease, String> {
    Ok(PackedRelease {
        ok: false,
        tarball: None,
        detail: "not attempted".into(),
    })
}

fn resolve(
    current: &str,
    explicit: Option<String>,
    fixtures: &Path,
    pack_spec: &dyn Fn(&str, &str) -> Result<PackedRelease, String>,
) -> PreviousRelease {
    let mut env = Env::new();
    // The `tar` of Windows reads `C:\…`; the one of Git's shell, ahead of it on a `bash` `PATH`,
    // takes `C:` for a host, under the original as here.
    if cfg!(windows) {
        let system = std::env::var("SystemRoot").unwrap();
        env.insert("PATH".into(), format!("{system}\\System32"));
    }
    let cwd = fixtures.parent().unwrap().to_str().unwrap();
    resolve_previous_release(
        &PreviousOptions {
            current_version: Value::from(current),
            explicit_path: explicit,
            env: &env,
            fixture_dir: fixtures.to_string_lossy().into_owned(),
            download_dir: None,
            pack_spec,
        },
        cwd,
    )
    .unwrap()
}

#[test]
fn reports_not_run_when_no_genuinely_older_release_is_reachable() {
    let world = World::empty();
    let tarball = release_tarball(&world.root, "9.9.9", "NEW");
    let work = world.root.join("work");
    std::fs::create_dir(&work).unwrap();
    let tools = Tools {
        env: runtime_paths::process_env(),
        repo_root: repository().to_string_lossy().into_owned(),
        cwd: world.root.to_string_lossy().into_owned(),
        boot_smoke: vec![env!("CARGO_BIN_EXE_strada-dev").into(), "boot-smoke".into()],
    };
    let env = Env::new();
    let unreachable = |_: &str, _: &str| {
        Ok(PackedRelease {
            ok: false,
            tarball: None,
            detail: "the registry is not reachable in this test".into(),
        })
    };
    let upgrade = scenario_upgrade(&Context {
        tools: &tools,
        root: work.to_string_lossy().into_owned(),
        tarball: Some(tarball.to_string_lossy().into_owned()),
        pack_failure: None,
        port: 39_410.0,
        boot_timeout_s: 5.0,
        previous_release: None,
        previous_options: Some(PreviousOverrides {
            env: &env,
            fixture_dir: joined(&world.root, "absent-fixtures"),
            pack_spec: &unreachable,
        }),
    })
    .unwrap();
    assert_eq!(upgrade.state, State::NotRun, "{:?}", upgrade.reason);
    let reason =
        sb_js::to_lower_case(&upgrade.reason.clone().unwrap_or_default().to_string_lossy());
    assert!(reason.contains("previous release"), "{reason}");
    assert_eq!(exit_code_for_acceptance(&[upgrade]), 3);
    // No install stamped with an older version while carrying the code under test.
    assert!(!work.join("upgrade/package").exists());
}

#[test]
fn refuses_a_previous_release_whose_version_is_not_older_than_the_release_under_test() {
    let world = World::empty();
    let impostor = release_dir(&world.root, "4.2.923", "NEW");
    let resolved = resolve(
        "4.2.923",
        Some(impostor.to_string_lossy().into_owned()),
        &world.root.join("absent-fixtures"),
        &not_attempted,
    );
    let PreviousRelease::Unavailable { reason, .. } = resolved else {
        panic!("{resolved:?}");
    };
    assert!(
        sb_js::to_lower_case(&reason.to_string_lossy()).contains("not older"),
        "{reason}"
    );
}

fn available(resolved: PreviousRelease) -> (String, Value, String) {
    let PreviousRelease::Available {
        source,
        version,
        provenance,
        ..
    } = resolved
    else {
        panic!("{resolved:?}");
    };
    (
        source,
        version,
        sb_js::to_lower_case(&provenance.to_string_lossy()),
    )
}

#[test]
fn accepts_a_genuinely_older_release_supplied_explicitly_and_says_where_it_came_from() {
    let world = World::empty();
    let older = release_dir(&world.root, "4.2.900", "OLD");
    let older = older.to_string_lossy().into_owned();
    let (source, version, provenance) = available(resolve(
        "4.2.923",
        Some(older.clone()),
        &world.root.join("absent-fixtures"),
        &not_attempted,
    ));
    assert_eq!(version, Value::from("4.2.900"));
    assert_eq!(source, older);
    assert!(provenance.contains("explicit"), "{provenance}");
}

#[test]
fn finds_a_previous_release_tarball_in_the_fixture_directory() {
    let world = World::empty();
    let fixtures = world.root.join("fixtures");
    std::fs::create_dir(&fixtures).unwrap();
    let tgz = release_tarball(&world.root, "4.2.900", "OLD");
    std::fs::rename(&tgz, fixtures.join(tgz.file_name().unwrap())).unwrap();
    let (_, version, provenance) = available(resolve("4.2.923", None, &fixtures, &not_attempted));
    assert_eq!(version, Value::from("4.2.900"));
    assert!(provenance.contains("fixture"), "{provenance}");
}

#[test]
fn names_every_place_it_looked_when_nothing_older_is_reachable() {
    let world = World::empty();
    let offline = |_: &str, _: &str| {
        Ok(PackedRelease {
            ok: false,
            tarball: None,
            detail: "npm pack strada-brain@4.2.922 failed: offline".into(),
        })
    };
    let resolved = resolve(
        "4.2.923",
        None,
        &world.root.join("absent-fixtures"),
        &offline,
    );
    let PreviousRelease::Unavailable { reason, .. } = resolved else {
        panic!("{resolved:?}");
    };
    let reason = reason.to_string_lossy();
    assert!(reason.contains("absent-fixtures"), "{reason}");
    assert!(reason.contains("offline"), "{reason}");
    assert!(
        reason.contains("STRADA_PREVIOUS_RELEASE") || reason.contains("--previous-release"),
        "{reason}"
    );
}

/* ─── mock-kimi-hook-stream.test.ts ──────────────────────────────────────── */

/// The stream the original mock gave for `prompt`, which
/// `sb-providers` replays through the Kimi provider; `the_mock_answers_as_the_original`
/// holds this port to the same bytes.
fn recorded_stream(prompt: &str) -> String {
    let recorded = recorded();
    cases(&recorded, "mock")
        .into_iter()
        .filter(|case| {
            let body = text(case, "body");
            body.contains("{\"role\":\"system\",\"content\":\"system\"}") && body.contains(prompt)
        })
        .map(|case| text(case.get("response").unwrap(), "body"))
        .next()
        .unwrap()
}

#[test]
fn streams_a_text_reply_the_kimi_provider_parses() {
    let stream = recorded_stream("My name is CodexTester");
    assert!(stream.contains("\"prompt_tokens\":100"), "{stream}");
    assert!(stream.contains("\"finish_reason\":\"stop\""), "{stream}");
    assert!(stream.ends_with("data: [DONE]\n\n"), "{stream}");
}

#[test]
fn streams_a_tool_call_with_its_arguments() {
    let stream = recorded_stream("autonomy-proof.txt");
    assert!(stream.contains("\"tool_calls\""), "{stream}");
    assert!(stream.contains("tool-autonomy"), "{stream}");
    assert!(
        stream.contains("\"finish_reason\":\"tool_calls\""),
        "{stream}"
    );
}

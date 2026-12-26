//! `setup-doctor.test.ts`: what the doctor says about an install, a configuration and a project.
//!
//! The original replaces `preflightResponseProviders` and `checkStradaDeps`: here the preflight
//! is injected, and the dependency lookup is over a home that holds no Strada package.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]
#![cfg(unix)]

mod w10_set1_world;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use sb_app::core::setup_doctor::{
    DoctorCheck, DoctorOptions, DoctorReport, DoctorStatus, collect_doctor_report,
};
use sb_config::config::config::{load_config, reset_config_cache};
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::OpenAiAuthMode;
use sb_config::config::strada_deps::{MatrixRowStatus, SUPPORTED_UNITY_VERSIONS};
use sb_log::runtime_paths::Env;
use w10_set1_world::{Mock, World, write};

struct Project {
    path: String,
    editor: String,
}

struct Suite {
    world: World,
    preflight: Mock,
    project: Project,
}

/// A Unity project that satisfies every required row of the supported project matrix.
fn unity_project(world: &World, name: &str, version: &str) -> Project {
    let path = format!("{}/{name}", world.home);
    for dir in ["Assets", "ProjectSettings", "Packages", ".git"] {
        fs::create_dir_all(format!("{path}/{dir}")).unwrap();
    }
    write(
        format!("{path}/Packages/manifest.json"),
        "{\"dependencies\":{}}",
    );
    write(
        format!("{path}/ProjectSettings/ProjectVersion.txt"),
        &format!("m_EditorVersion: {version}\n"),
    );
    let editor = format!("{path}/Unity");
    write(&editor, "#!/bin/sh\n");
    Project { path, editor }
}

impl Suite {
    fn new() -> Self {
        let world = World::new();
        let preflight = Mock::default();
        preflight.answer(&["gemini", "kimi"], &[]);
        let project = unity_project(&world, "project", SUPPORTED_UNITY_VERSIONS.tested[0]);
        Self {
            world,
            preflight,
            project,
        }
    }

    fn folder(&self, name: &str) -> String {
        let path = format!("{}/{name}", self.world.home);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn built_install(&self) -> String {
        let root = self.folder("built");
        write(format!("{root}/dist/index.js"), "");
        write(format!("{root}/dist/channels/web/static/index.html"), "");
        write(format!("{root}/.env"), "UNITY_PROJECT_PATH=/tmp\n");
        for script in [
            "run-all-tests.sh",
            "test-sast.sh",
            "test-path-traversal.sh",
            "test-command-injection.sh",
            "test-ssrf.sh",
        ] {
            write(
                format!("{root}/pentest/scripts/{script}"),
                "#!/usr/bin/env bash\n",
            );
        }
        root
    }

    /// `makeConfig()`.
    fn config(&self) -> Config {
        // Over the world's environment, so that the home is the test's.
        let mut env: Env = self.world.env.clone();
        env.extend(
            [
                ("GEMINI_API_KEY", concat!("AI", "za-test")),
                ("PROVIDER_CHAIN", "gemini"),
                ("UNITY_PROJECT_PATH", &self.project.path),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        );
        reset_config_cache();
        let mut config = (*load_config(Some(&env)).unwrap()).clone();
        config.provider_chain = Some("gemini,kimi".to_owned());
        config.provider_models = None;
        config.provider_base_urls = None;
        config.strada.unity_editor_path = Some(self.project.editor.clone());
        config.dashboard.enabled = true;
        config.websocket_dashboard.enabled = true;
        config.prometheus.enabled = false;
        config.rag.enabled = true;
        config.vault.enabled = false;
        config.memory.enabled = false;
        config.agent.enabled = false;
        config.delegation.enabled = false;
        config.deployment.enabled = false;
        config.supervisor.enabled = false;
        config.streaming_enabled = true;
        config.shell_enabled = true;
        config
    }

    fn run(
        &self,
        root: &str,
        platform: Option<&str>,
        config: Result<Config, String>,
    ) -> DoctorReport {
        let mut deps = self.world.doctor_deps("22.0.0", Rc::default());
        deps.preflight = self.preflight.preflight();
        let options = DoctorOptions {
            install_root: Some(root.to_owned()),
            config_root: Some(root.to_owned()),
            platform: platform.map(str::to_owned),
            config_result: Some(config.map(Rc::new)),
            ..DoctorOptions::default()
        };
        let out = Rc::new(RefCell::new(None));
        let slot = out.clone();
        sb_rt::run(async move {
            *slot.borrow_mut() = Some(collect_doctor_report(options, &deps).await.unwrap());
        })
        .unwrap();
        out.borrow_mut().take().unwrap()
    }

    fn built(&self, config: Config) -> DoctorReport {
        self.run(&self.built_install(), None, Ok(config))
    }
}

fn find<'a>(report: &'a DoctorReport, id: &str) -> &'a DoctorCheck {
    report.checks.iter().find(|c| c.id == id).unwrap()
}

fn detail(check: &DoctorCheck) -> String {
    check.detail.to_string_lossy()
}

fn fix(check: &DoctorCheck) -> String {
    check
        .fix
        .as_ref()
        .map_or_else(String::new, |f| f.to_string_lossy())
}

fn not_passing(report: &DoctorReport) -> Vec<&str> {
    report
        .checks
        .iter()
        .filter(|c| c.status != DoctorStatus::Pass)
        .map(|c| c.id)
        .collect()
}

#[test]
fn fails_when_built_artifacts_are_missing() {
    let suite = Suite::new();
    let root = suite.folder("empty");
    let report = suite.run(&root, None, Err("missing .env".to_owned()));
    assert_eq!(report.status, DoctorStatus::Fail);
    assert_eq!(find(&report, "build").status, DoctorStatus::Fail);
}

#[test]
fn warns_instead_of_failing_when_dist_is_missing_for_a_prepared_git_checkout() {
    let suite = Suite::new();
    let root = suite.folder("checkout");
    write(format!("{root}/package.json"), "{}");
    fs::create_dir_all(format!("{root}/node_modules")).unwrap();
    write(format!("{root}/src/index.ts"), "export {};");
    fs::create_dir_all(format!("{root}/.git")).unwrap();
    let report = suite.run(&root, None, Err("missing .env".to_owned()));
    assert_eq!(find(&report, "build").status, DoctorStatus::Warn);
}

#[test]
fn fails_when_config_is_invalid() {
    let suite = Suite::new();
    let root = suite.built_install();
    let report = suite.run(&root, None, Err("bad config".to_owned()));
    assert_eq!(report.status, DoctorStatus::Fail);
    assert!(detail(find(&report, "config")).contains("bad config"));
}

#[test]
fn emits_windows_specific_setup_guidance_when_config_is_missing_on_windows() {
    let suite = Suite::new();
    let root = suite.folder("empty");
    let report = suite.run(&root, Some("win32"), Err("missing .env".to_owned()));
    let fix = fix(find(&report, "config"));
    assert!(fix.contains(".\\strada.ps1 setup --web"), "{fix}");
    assert!(fix.contains(".\\strada.ps1 setup --terminal"), "{fix}");
}

#[test]
fn passes_when_config_and_embeddings_resolve_cleanly() {
    let suite = Suite::new();
    let report = suite.built(suite.config());
    assert_eq!(find(&report, "embeddings").status, DoctorStatus::Pass);
    assert_eq!(find(&report, "capability-truth").status, DoctorStatus::Pass);
    assert_eq!(not_passing(&report), ["project-matrix"]);
    assert_eq!(report.status, DoctorStatus::Warn);
}

#[test]
fn does_not_report_an_enabled_supervisor_brain_as_a_truthfulness_gap_audited_2026_09_02() {
    let suite = Suite::new();
    let mut config = suite.config();
    let supervisor = &mut config.supervisor;
    supervisor.enabled = true;
    // The original passes the number 5 past its types; the port's threshold is a name.
    supervisor.max_parallel_nodes = 4.0;
    supervisor.node_timeout_ms = 600_000.0;
    supervisor.verification_budget_pct = 20.0;
    supervisor.triage_provider = "gemini".to_owned();
    supervisor.max_failure_budget = 3.0;
    supervisor.diversity_cap = 2.0;
    let report = suite.built(config);
    let capability = find(&report, "capability-truth");
    assert!(!detail(capability).contains("Supervisor Brain"));
    assert_eq!(capability.status, DoctorStatus::Pass);
    assert_eq!(not_passing(&report), ["project-matrix"]);
}

#[test]
fn warns_when_deployment_is_enabled_without_runtime_wiring() {
    let suite = Suite::new();
    let mut config = suite.config();
    config.deployment.enabled = true;
    let report = suite.built(config);
    assert_eq!(report.status, DoctorStatus::Warn);
    assert_eq!(find(&report, "capability-truth").status, DoctorStatus::Warn);
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut group = [0_u8; 3];
        group[..chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes([0, group[0], group[1], group[2]]);
        for i in 0..=chunk.len() {
            out.push(char::from(ALPHABET[(bits >> (18 - 6 * i)) as usize & 63]));
        }
    }
    out
}

#[test]
fn fails_when_the_only_openai_subscription_worker_has_an_expired_local_auth_session() {
    let suite = Suite::new();
    let root = suite.built_install();
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let header = base64url(br#"{"alg":"none","typ":"JWT"}"#);
    let payload = base64url(format!(r#"{{"exp":{}}}"#, seconds.as_secs() - 300).as_bytes());
    let auth = format!("{root}/.codex/auth.json");
    write(
        &auth,
        &format!(
            r#"{{"tokens":{{"access_token":"{header}.{payload}.sig","account_id":"acct_test"}}}}"#
        ),
    );
    suite.preflight.answer(
        &[],
        &[(
            "openai",
            "OpenAI",
            "OpenAI ChatGPT/Codex subscription health probe failed. Sign in again or switch OpenAI to API-key mode.",
        )],
    );
    let mut config = suite.config();
    config.provider_chain = Some("openai".to_owned());
    config.openai_auth_mode = OpenAiAuthMode::ChatgptSubscription;
    config.openai_chatgpt_auth_file = Some(auth);
    let report = suite.run(&root, None, Ok(config));
    assert_eq!(report.status, DoctorStatus::Fail);
    assert_eq!(
        find(&report, "openai-subscription").status,
        DoctorStatus::Fail
    );
}

fn pairs(key: &str, value: &str) -> Vec<(String, String)> {
    vec![(key.to_owned(), value.to_owned())]
}

#[test]
fn preflights_response_workers_with_the_configured_opencode_model_and_base_url_audit_10_4_d28() {
    let suite = Suite::new();
    suite.preflight.answer(&["opencode"], &[]);
    let url = "https://opencode.example.test/v1";
    let mut config = suite.config();
    config.provider_chain = Some("opencode".to_owned());
    config.opencode_api_key = Some(concat!("s", "k-opencode").to_owned());
    config.provider_models = Some(pairs("opencode", "vendor/chosen-model"));
    config.provider_base_urls = Some(pairs("opencode", url));
    suite.built(config);
    let calls = suite.preflight.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].names, ["opencode"]);
    assert_eq!(calls[0].models, pairs("opencode", "vendor/chosen-model"));
    assert_eq!(calls[0].base_urls, pairs("opencode", url));
}

/// The report and its matrix check.
fn matrix(suite: &Suite, config: Config) -> (DoctorReport, DoctorCheck) {
    let report = suite.built(config);
    let check = find(&report, "project-matrix").clone();
    (report, check)
}

#[test]
fn fails_and_names_the_unsupported_unity_version_instead_of_failing_vaguely() {
    let suite = Suite::new();
    let old = unity_project(&suite.world, "old", "2022.3.1f1");
    let mut config = suite.config();
    config.unity_project_path = old.path;
    let (report, check) = matrix(&suite, config);
    assert_eq!(check.status, DoctorStatus::Fail);
    assert!(detail(&check).contains("2022.3.1f1"));
    assert!(detail(&check).contains(SUPPORTED_UNITY_VERSIONS.min_inclusive));
    assert!(fix(&check).contains("Upgrade the Unity project"));
    assert_eq!(report.status, DoctorStatus::Fail);
}

#[test]
fn fails_and_names_the_missing_layout_paths_when_the_project_path_is_not_a_unity_project() {
    let suite = Suite::new();
    let mut config = suite.config();
    config.unity_project_path = suite.folder("not-a-project");
    let (_, check) = matrix(&suite, config);
    assert_eq!(check.status, DoctorStatus::Fail);
    assert!(detail(&check).contains("ProjectSettings/ProjectVersion.txt"));
    assert!(detail(&check).contains("not a git checkout"));
}

#[test]
fn warns_rather_than_passing_when_the_unity_version_could_not_be_determined() {
    let suite = Suite::new();
    write(
        format!("{}/ProjectSettings/ProjectVersion.txt", suite.project.path),
        "m_EditorVersionWithRevision: (abcdef123456)\n",
    );
    let (_, check) = matrix(&suite, suite.config());
    assert_eq!(check.status, DoctorStatus::Warn);
    assert!(detail(&check).contains("NOT checked, not passed"));
}

#[test]
fn always_carries_the_not_measured_second_machine_row_which_is_the_item_s_own_measure() {
    let suite = Suite::new();
    let (_, check) = matrix(&suite, suite.config());
    let item = "Another machine satisfies this matrix";
    assert!(detail(&check).contains(&format!("NOT MEASURED — {item}")));
    let matrix = check.matrix.unwrap();
    assert!(matrix.not_measured.iter().any(|m| m == &item));
    let row = matrix.rows.iter().find(|r| r.id == "second-machine");
    assert_eq!(row.unwrap().status, MatrixRowStatus::NotMeasured);
}

#[test]
fn reports_the_unity_editor_binary_as_not_determined_when_no_path_is_configured() {
    // The environment of the doctor is the world's, which names no editor.
    let suite = Suite::new();
    let mut config = suite.config();
    config.strada.unity_editor_path = None;
    let (_, check) = matrix(&suite, config);
    let matrix = check.matrix.unwrap();
    let row = matrix.rows.iter().find(|r| r.id == "unity-editor-binary");
    assert_eq!(row.unwrap().status, MatrixRowStatus::Unknown);
    assert_eq!(check.status, DoctorStatus::Warn);
}

#[test]
fn passes_no_base_urls_to_preflight_when_the_config_declares_none_guard() {
    let suite = Suite::new();
    suite.built(suite.config());
    // The port's parameter is a list, so none declared is an empty one.
    assert!(suite.preflight.calls.borrow()[0].base_urls.is_empty());
}

#[test]
fn reports_the_validation_failure_instead_of_crashing_whichever_spelling_the_failure_carries() {
    // The port's configuration result is a `Result`: the two spellings are one `Err`.
    let suite = Suite::new();
    let root = suite.built_install();
    let error = "Invalid configuration:\n  - anthropicApiKey: At least one AI provider API key is required (or use Ollama)";
    let report = suite.run(&root, None, Err(error.to_owned()));
    let config = find(&report, "config");
    assert_eq!(config.status, DoctorStatus::Fail);
    assert!(detail(config).contains("At least one AI provider API key"));
    assert!(fix(config).contains("setup"));
    assert!(report.checks.len() > 1);
    assert_eq!(report.status, DoctorStatus::Fail);
}

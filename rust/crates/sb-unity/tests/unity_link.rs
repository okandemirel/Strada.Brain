//! `unity-link-runner.test.ts`. The editor is stood in: `waitForOutputImpl` writes its answer.

#![allow(clippy::unwrap_used)]

mod uni3_common;

use std::path::Path;
use std::rc::Rc;

use sb_replay::TempDir;
use sb_unity::agents::tools::unity::unity_link_runner::{
    CONSENT_SCRIPT, HubCloudConfig, SpawnImpl, UnityLinkRunnerOptions, WaitForOutput,
    editor_version, installed_editor_versions, run_unity_link,
};
use sb_unity::assets_local::test_hooks::set_env;
use uni3_common::{Net, block, ready};

const VALID_CODE: &str = "authcode-1234567890abcdef";
const INSTALLED: [&str; 3] = ["2022.3.41f1", "6000.1.7f1", "6000.1.12f1"];

struct Bench {
    dir: TempDir,
}

impl Bench {
    fn new() -> Self {
        let bench = Bench {
            dir: TempDir::new().unwrap(),
        };
        std::fs::write(bench.path("unity"), "#!/bin/sh\n").unwrap();
        bench.env(&[]);
        bench
    }

    fn path(&self, rel: &str) -> String {
        self.dir.join(rel)
    }

    /// The test's own home, so that nothing of the machine's is read or written.
    fn env(&self, extra: &[(&str, &str)]) {
        let mut vars = vec![
            ("HOME".to_owned(), self.path("home")),
            ("NODE_ENV".to_owned(), "test".to_owned()),
        ];
        vars.extend(
            extra
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        set_env(Some(vars));
    }

    fn options(&self) -> UnityLinkRunnerOptions {
        UnityLinkRunnerOptions {
            unity_cli: Some(self.path("unity")),
            spawn: Some(launcher(None)),
            wait_for_output: Some(writes(VALID_CODE)),
            hub_cloud_config: Some(Rc::new(|| {
                Some(HubCloudConfig {
                    identity_host: "https://api.unity.test".into(),
                    packages_host: "https://packages.unity.test".into(),
                    client_secret: "hub-secret".into(),
                })
            })),
            link_store_path: Some(self.path("unity-asset-store.json")),
            scratch_dir: Some(self.path("scratch")),
            editors_dir: Some(self.path("editors")),
            fetch: Some(Net::new(|_| {
                (200, br#"{"access_token":"at","refresh_token":"rt-refresh-1234567890","expires_in":3600}"#.to_vec())
            })),
            ..UnityLinkRunnerOptions::default()
        }
    }

    fn editors(&self, versions: &[&str]) -> String {
        let dir = self.path("editors");
        std::fs::create_dir_all(&dir).unwrap();
        for v in versions {
            std::fs::create_dir_all(format!("{dir}/{v}/Unity.app/Contents/MacOS")).unwrap();
        }
        dir
    }

    fn pinned(&self) -> Option<String> {
        std::fs::read_to_string(self.path("scratch/ProjectSettings/ProjectVersion.txt")).ok()
    }
}

/// A CLI launcher that exits at once; `code` is a failing exit.
fn launcher(code: Option<i32>) -> SpawnImpl {
    Rc::new(move |_, _, _, done| {
        let error = code.map(|code| sb_proc::host::ExecError {
            message: "exit".to_owned(),
            code: sb_proc::host::ErrorCode::Exit(code),
            killed: false,
        });
        drop(sb_rt::start(async move {
            sb_rt::set_immediate().await;
            done(error);
        }));
        Ok(())
    })
}

fn writes(code: &'static str) -> WaitForOutput {
    Rc::new(move |path: &str, _| {
        std::fs::write(path, format!(r#"{{"code":"{code}"}}"#)).unwrap();
        ready(Ok(true))
    })
}

fn run(options: UnityLinkRunnerOptions) -> (bool, String) {
    let result = block(async move { Rc::new(run_unity_link(options).await) });
    let result = result.as_ref().as_ref().unwrap();
    (result.ok, result.detail.to_string_lossy())
}

// it: reports when no Unity install can be found
#[test]
fn reports_when_no_unity_install_is_found() {
    let bench = Bench::new();
    let mut options = bench.options();
    options.unity_cli = Some(bench.path("missing-cli"));
    options.unity_bin = Some(bench.path("missing-editor"));
    let (ok, detail) = run(options);
    assert!(!ok);
    assert!(detail.to_lowercase().contains("unity"), "{detail}");
}

// it: runs the Hub-session flow, exchanges the code in Node, stores the link
#[test]
fn runs_the_flow_and_stores_the_link() {
    let bench = Bench::new();
    let (ok, detail) = run(bench.options());
    assert!(ok, "{detail}");
    let stored = std::fs::read_to_string(bench.path("unity-asset-store.json")).unwrap();
    let stored = sb_js::json::parse(&stored).unwrap();
    let field =
        |key: &str| sb_js::json::stringify(stored.as_object().unwrap().get(key).unwrap()).unwrap();
    assert_eq!(field("refreshToken"), r#""rt-refresh-1234567890""#);
    assert!(field("packagesHost").contains("packages"));
}

// it: refuses to write the REAL link store under test
#[test]
fn refuses_the_real_store_under_test() {
    let bench = Bench::new();
    let mut options = bench.options();
    options.link_store_path = None;
    let (ok, detail) = run(options);
    assert!(!ok);
    assert!(detail.contains("refused under test"), "{detail}");
}

// it: refuses BEFORE building the scratch project under the real home (2026-09-17)
#[test]
fn refuses_before_building_a_scratch_project_under_home() {
    let bench = Bench::new();
    let mut options = bench.options();
    options.scratch_dir = None;
    let (ok, detail) = run(options);
    assert!(!ok);
    assert!(detail.contains("scratchDir"), "{detail}");
    assert!(!Path::new(&bench.path("home/.strada/unity-link-project")).exists());
    assert!(!Path::new(&bench.path("unity-asset-store.json")).exists());
}

// it: lists the installed versions newest first, by number and not by text
#[test]
fn installed_versions_are_listed_by_number() {
    let bench = Bench::new();
    assert_eq!(
        installed_editor_versions(Some(&bench.editors(&INSTALLED))),
        ["6000.1.12f1", "6000.1.7f1", "2022.3.41f1"]
    );
}

fn link_with(bench: &Bench, versions: &[&str]) {
    bench.editors(versions);
    let (ok, detail) = run(bench.options());
    assert!(ok, "{detail}");
}

// it: pins the newest editor actually installed
#[test]
fn pins_the_newest_installed_editor() {
    let bench = Bench::new();
    link_with(&bench, &INSTALLED);
    assert_eq!(
        bench.pinned().as_deref(),
        Some("m_EditorVersion: 6000.1.12f1\n")
    );
}

// it: prefers the configured project's own version over what is installed
#[test]
fn prefers_the_configured_projects_version() {
    let bench = Bench::new();
    let settings = bench.path("configured-project/ProjectSettings");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(
        format!("{settings}/ProjectVersion.txt"),
        "m_EditorVersion: 2023.2.20f1\n",
    )
    .unwrap();
    bench.env(&[("UNITY_PROJECT_PATH", &bench.path("configured-project"))]);
    link_with(&bench, &INSTALLED);
    assert_eq!(
        bench.pinned().as_deref(),
        Some("m_EditorVersion: 2023.2.20f1\n")
    );
}

// it: writes no ProjectVersion.txt when no editor is installed, and lets the Hub choose
#[test]
fn no_editor_means_no_pinned_version() {
    let bench = Bench::new();
    link_with(&bench, &[]);
    assert_eq!(bench.pinned(), None);
    assert_eq!(editor_version(Some(&bench.path("editors"))), None);
}

// it: rejects a malformed authorization-code file instead of exchanging
#[test]
fn a_malformed_code_is_not_exchanged() {
    let bench = Bench::new();
    let mut options = bench.options();
    options.wait_for_output = Some(writes("short"));
    let (ok, detail) = run(options);
    assert!(!ok);
    assert!(detail.contains("authorization code"), "{detail}");
}

// it: surfaces an abandoned/failed consent as did-not-complete
#[test]
fn an_abandoned_consent_did_not_complete() {
    let bench = Bench::new();
    let mut options = bench.options();
    options.spawn = Some(launcher(Some(2)));
    options.wait_for_output = Some(Rc::new(|_, _| ready(Ok(false))));
    let (ok, detail) = run(options);
    assert!(!ok);
    assert!(detail.contains("did not complete"), "{detail}");
}

// it: carries the proven packman flow markers (code step only — exchange lives in Node)
#[test]
fn the_consent_script_carries_the_code_step_only() {
    for marker in [
        "\"packman\"",
        "GetAuthorizationCodeAsync",
        "UnityEditor.Connect.UnityOAuth",
        "UNITY-LINK-OK",
    ] {
        assert!(CONSENT_SCRIPT.contains(marker), "{marker}");
    }
    assert!(!CONSENT_SCRIPT.contains("/v1/oauth2/token"));
}

// it: keeps the token exchange in the Node runner with the Hub's config
#[test]
fn the_runner_keeps_the_token_exchange_and_the_hub_config() {
    let source = include_str!("../src/agents/tools/unity/unity_link_runner.rs");
    for marker in ["/v1/oauth2/token", "cloudConfig.json", "packman_key"] {
        assert!(source.contains(marker), "{marker}");
    }
}

#[test]
fn a_cut_token_error_keeps_half_a_pair() {
    let bench = Bench::new();
    let mut options = bench.options();
    // The 200th unit is the first half of the emoji.
    options.fetch = Some(Net::new(|_| {
        (500, format!("{}\u{1f600}", "x".repeat(199)).into_bytes())
    }));
    let result = block(async move { Rc::new(run_unity_link(options).await) });
    let detail = &result.as_ref().as_ref().unwrap().detail;
    assert_eq!(detail.units().last(), Some(&0xd83d));
}

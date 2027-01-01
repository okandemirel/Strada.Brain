//! `config/strada-deps.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::process::Command;
use std::rc::Rc;

use sb_config::config::strada_deps::*;
use sb_js::JsString;
use sb_log::runtime_paths::{Env, Platform, process_env};
use sb_replay::TempDir;

/// A scratch folder, and the install in it, where nothing sits beside it.
struct Bed {
    dir: TempDir,
    host: Rc<DepsHost>,
}

fn bed() -> Bed {
    let dir = TempDir::new().unwrap();
    let install = dir.join("install/Strada.Brain");
    fs::create_dir_all(&install).unwrap();
    let mut env = process_env();
    env.insert("STRADA_INSTALL_ROOT".to_owned(), install);
    let host = Rc::new(DepsHost {
        env,
        cwd: dir.path(),
        install_root: "/nowhere".to_owned(),
        platform: Platform::Posix,
    });
    Bed { dir, host }
}

impl Bed {
    fn path(&self, relative: &str) -> String {
        sb_js::path::join(&[&self.dir.path(), relative])
    }

    fn mkdir(&self, relative: &str) -> String {
        let path = self.path(relative);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.path(relative);
        fs::create_dir_all(sb_js::path::dirname(&path)).unwrap();
        fs::write(path, content).unwrap();
    }

    fn package(&self, relative: &str, name: &str, version: Option<&str>) -> String {
        let version = version.map_or(String::new(), |v| format!(r#","version":"{v}""#));
        self.write(
            &format!("{relative}/package.json"),
            &format!(r#"{{"name":"{name}"{version}}}"#),
        );
        self.path(relative)
    }

    fn check(&self, project: &str, config: Option<&StradaDependencyOverrides>) -> StradaDepsStatus {
        check_strada_deps(&self.host, project, config, None)
    }

    fn check_at(
        &self,
        project: &str,
        config: &StradaDependencyOverrides,
        root: &str,
    ) -> StradaDepsStatus {
        let options = at(root);
        check_strada_deps(&self.host, project, Some(config), Some(&options))
    }

    fn support(&self, options: ProjectSupportOptions) -> ProjectSupportVerdict {
        evaluate_project_support(&self.host, &options).unwrap()
    }
}

fn at(root: &str) -> StradaDepsCheckOptions {
    StradaDepsCheckOptions {
        install_root: Some(root.to_owned()),
    }
}

fn config() -> StradaDependencyOverrides {
    StradaDependencyOverrides {
        core_repo_url: Some("https://example.com/Strada.Core.git".to_owned()),
        modules_repo_url: Some("https://example.com/Strada.Modules.git".to_owned()),
        mcp_repo_url: Some("https://example.com/Strada.MCP.git".to_owned()),
        ..StradaDependencyOverrides::default()
    }
}

fn joined(warnings: &[JsString]) -> String {
    let lines: Vec<String> = warnings.iter().map(JsString::to_string_lossy).collect();
    lines.join("\n")
}

fn text(value: &Option<JsString>) -> Option<String> {
    value.as_ref().map(JsString::to_string_lossy)
}

fn row<'a>(verdict: &'a ProjectSupportVerdict, id: &str) -> &'a ProjectMatrixRow {
    verdict.rows.iter().find(|r| r.id == id).expect(id)
}

fn detail(row: &ProjectMatrixRow) -> String {
    row.detail.to_string_lossy()
}

fn fix(row: &ProjectMatrixRow) -> &str {
    row.fix.as_deref().unwrap_or_default()
}

// ── the install root sibling discovery reads ──

#[test]
fn is_the_launchers_strada_install_root_when_it_is_set() {
    let bed = bed();
    let project = bed.mkdir("install/Game");
    bed.mkdir("install/Game/Packages");
    let sibling = bed.package("install/Strada.MCP", "strada-mcp", Some("4.5.6"));
    bed.mkdir("install/Strada.MCP/node_modules");
    bed.write("install/Strada.MCP/dist/index.js", "");

    let result = bed.check(&project, Some(&config()));

    assert_eq!(result.mcp_path.as_deref(), Some(sibling.as_str()));
    assert_eq!(
        result.mcp_source,
        Some(StradaDepInstallSource::SiblingCheckout)
    );
}

// ── checkStradaDeps ──

#[test]
fn returns_core_installed_false_when_packages_does_not_exist() {
    let bed = bed();
    let result = bed.check(&bed.dir.path(), None);
    assert!(!result.core_installed);
    assert!(!result.modules_installed);
    assert!(joined(&result.warnings[..1]).contains("Packages/"));
}

#[test]
fn returns_core_installed_false_when_packages_exists_but_no_strada_packages() {
    let bed = bed();
    bed.mkdir("Packages");
    let result = bed.check(&bed.dir.path(), None);
    assert!(!result.core_installed);
    assert_eq!(result.core_path, None);
    assert!(!result.modules_installed);
    assert_eq!(result.modules_path, None);
}

#[test]
fn detects_strada_core_directory() {
    let bed = bed();
    let core = bed.package("Packages/strada.core", "com.strada.core", Some("3.4.5"));
    let result = bed.check(&bed.dir.path(), None);
    assert!(result.core_installed);
    assert_eq!(text(&result.core_path), Some(core));
    assert_eq!(result.core_version, "3.4.5".into());
    assert_eq!(
        result.core_source,
        Some(StradaDepInstallSource::PackageDirectory)
    );
}

#[test]
fn detects_com_strada_core_directory() {
    let bed = bed();
    let core = bed.package("Packages/com.strada.core", "com.strada.core", None);
    let result = bed.check(&bed.dir.path(), None);
    assert!(result.core_installed);
    assert_eq!(text(&result.core_path), Some(core));
}

#[test]
fn detects_strada_core_directory_pascal_case() {
    let bed = bed();
    bed.package("Packages/Strada.Core", "com.strada.core", None);
    let result = bed.check(&bed.dir.path(), None);
    assert!(result.core_installed);
    assert!(result.core_path.is_some());
}

#[test]
fn detects_strada_modules_directory() {
    let bed = bed();
    bed.mkdir("Packages/strada.core");
    let modules = bed.package("Packages/strada.modules", "com.strada.modules", None);
    let result = bed.check(&bed.dir.path(), None);
    assert!(result.modules_installed);
    assert_eq!(text(&result.modules_path), Some(modules));
}

#[test]
fn detects_core_via_manifest_json_fallback() {
    let bed = bed();
    bed.write(
        "Packages/manifest.json",
        r#"{"dependencies":{"com.strada.core":"https://github.com/okandemirel/Strada.Core.git"}}"#,
    );
    let result = bed.check(&bed.dir.path(), None);
    assert!(result.core_installed);
    assert_eq!(result.core_path, None);
    assert_eq!(result.core_version, sb_js::json::Value::Null);
    assert_eq!(result.core_source, Some(StradaDepInstallSource::Manifest));
}

#[test]
fn produces_no_core_warning_when_core_is_installed() {
    let bed = bed();
    bed.package("Packages/strada.core", "com.strada.core", None);
    let result = bed.check(&bed.dir.path(), None);
    assert!(!joined(&result.warnings).contains("Strada.Core not found"));
}

#[test]
fn produces_modules_warning_when_modules_is_not_installed() {
    let bed = bed();
    bed.mkdir("Packages/strada.core");
    let result = bed.check(&bed.dir.path(), None);
    assert!(joined(&result.warnings).contains("Strada.Modules"));
}

#[test]
fn does_not_count_an_uninitialised_submodule_directory_as_installed() {
    let bed = bed();
    bed.mkdir("Packages/Submodules/Strada.Core");
    bed.write(
        "Packages/manifest.json",
        r#"{"dependencies":{"com.strada.core":"file:Submodules/Strada.Core","com.strada.modules":"file:Submodules/Strada.Modules"}}"#,
    );

    let result = bed.check(&bed.dir.path(), None);

    assert!(!result.core_installed);
    assert_eq!(result.core_path, None);
    assert_eq!(result.core_source, None);
    assert!(!result.modules_installed);
    let core = text(&result.core_incomplete).unwrap();
    let under = |name: &str| sb_js::path::join(&["Submodules", name]);
    assert!(core.contains(&under("Strada.Core")) && core.contains("package.json"));
    assert!(
        text(&result.modules_incomplete)
            .unwrap()
            .contains(&under("Strada.Modules"))
    );
    let warnings = joined(&result.warnings);
    assert!(warnings.contains("incomplete"));
    assert!(warnings.contains("git submodule update --init"));

    let verdict = bed.support(ProjectSupportOptions {
        unity_project_path: Some(bed.dir.path()),
        deps: Some(result),
        ..ProjectSupportOptions::default()
    });
    let core = row(&verdict, "strada-core");
    assert_eq!(core.status, MatrixRowStatus::Missing);
    assert!(detail(core).contains("incomplete"));
    assert!(fix(core).contains("git submodule update --init"));
}

#[test]
fn counts_a_manifest_file_reference_whose_target_is_a_package() {
    let bed = bed();
    let external = bed.package("External/Strada.Core", "com.strada.core", Some("1.2.0"));
    bed.write(
        "Packages/manifest.json",
        r#"{"dependencies":{"com.strada.core":"file:../External/Strada.Core"}}"#,
    );

    let result = bed.check(&bed.dir.path(), None);

    assert!(result.core_installed);
    assert_eq!(result.core_source, Some(StradaDepInstallSource::Manifest));
    assert_eq!(text(&result.core_path), Some(external));
    assert_eq!(result.core_version, "1.2.0".into());
}

#[test]
fn does_not_count_a_package_name_that_appears_in_manifest_json_outside_its_dependencies() {
    let bed = bed();
    bed.write(
        "Packages/manifest.json",
        r#"{"dependencies":{},"scopedRegistries":[{"name":"strada","url":"https://example.com","scopes":["com.strada.core"]}]}"#,
    );
    assert!(!bed.check(&bed.dir.path(), None).core_installed);
}

fn with_mcp_path(path: &str) -> StradaDependencyOverrides {
    StradaDependencyOverrides {
        mcp_path: Some(path.to_owned()),
        ..config()
    }
}

#[test]
fn detects_strada_mcp_from_configured_path() {
    let bed = bed();
    let mcp = bed.package("custom-mcp", "strada-mcp", Some("1.2.3"));
    let result = bed.check(&bed.dir.path(), Some(&with_mcp_path(&mcp)));
    assert!(result.mcp_installed);
    assert_eq!(result.mcp_path, Some(mcp));
    assert_eq!(result.mcp_version, "1.2.3".into());
    assert_eq!(
        result.mcp_source,
        Some(StradaDepInstallSource::ConfiguredPath)
    );
}

#[test]
fn detects_a_project_local_strada_mcp_install_inside_packages_submodules() {
    let bed = bed();
    let mcp = bed.package(
        "Packages/Submodules/Strada.MCP",
        "strada-mcp",
        Some("2.0.0"),
    );
    let result = bed.check(&bed.dir.path(), Some(&config()));
    assert!(result.mcp_installed);
    assert_eq!(result.mcp_path, Some(mcp));
    assert_eq!(result.mcp_version, "2.0.0".into());
    assert_eq!(
        result.mcp_source,
        Some(StradaDepInstallSource::ProjectLocal)
    );
}

#[test]
fn warns_when_configured_strada_mcp_path_is_invalid() {
    let bed = bed();
    let invalid = bed.package("invalid-mcp", "not-strada-mcp", Some("1.0.0"));
    let result = bed.check(&bed.dir.path(), Some(&with_mcp_path(&invalid)));
    let wanted: JsString =
        "Configured STRADA_MCP_PATH is not a valid Strada.MCP package root".into();
    assert!(result.warnings.contains(&wanted));
}

// ── framework checkouts beside this install (WP-1.2) ──

struct Beside {
    bed: Bed,
    install_root: String,
    project: String,
}

fn beside() -> Beside {
    let bed = bed();
    let install_root = bed.mkdir("root/Strada.Brain");
    let project = bed.mkdir("root/Game");
    bed.write("root/Game/Packages/manifest.json", r#"{"dependencies":{}}"#);
    Beside {
        bed,
        install_root,
        project,
    }
}

fn git(cwd: &str, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

impl Beside {
    /// A committed package checkout at `root/<name>`: its path and short head.
    fn checkout(&self, name: &str, package: &str, version: &str) -> (String, String) {
        let dir = self
            .bed
            .package(&format!("root/{name}"), package, Some(version));
        git(&dir, &["init", "-q"]);
        git(&dir, &["add", "-A"]);
        git(
            &dir,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "init"],
        );
        let commit = git(&dir, &["rev-parse", "--short=7", "HEAD"]);
        (dir, commit)
    }

    fn check(&self, config: &StradaDependencyOverrides) -> StradaDepsStatus {
        self.bed.check_at(&self.project, config, &self.install_root)
    }
}

#[test]
fn finds_strada_core_and_strada_modules_checkouts_next_to_the_install_and_names_their_commit() {
    let beside = beside();
    let (core, core_commit) = beside.checkout("Strada.Core", "com.strada.core", "2.0.0");
    let (modules, commit) = beside.checkout("Strada.Modules", "com.strada.modules", "1.0.0");

    let result = beside.check(&config());

    assert!(!result.modules_installed);
    assert_eq!(
        result.modules_checkout,
        Some(StradaFrameworkCheckout {
            path: modules,
            source: StradaDepInstallSource::SiblingCheckout,
            version: "1.0.0".into(),
            commit: Some(commit.clone()),
        })
    );
    let found = result.core_checkout.clone().unwrap();
    assert_eq!(found.path, core);
    assert_eq!(found.source, StradaDepInstallSource::SiblingCheckout);
    assert_eq!(found.commit, Some(core_commit));
    let warnings = joined(&result.warnings);
    assert!(warnings.contains(&format!(
        "Strada.Modules: available (sibling {commit}), not installed in the project"
    )));
    assert!(!warnings.contains("Strada.Modules not installed (optional)"));
}

#[test]
fn prefers_strada_core_path_strada_modules_path_over_a_sibling() {
    let beside = beside();
    beside.checkout("Strada.Modules", "com.strada.modules", "1.0.0");
    let (modules, commit) = beside.checkout("pinned-modules", "com.strada.modules", "1.1.0");
    let (core, _) = beside.checkout("pinned-core", "com.strada.core", "2.1.0");

    let result = beside.check(&StradaDependencyOverrides {
        modules_path: Some(modules.clone()),
        core_path: Some(core.clone()),
        ..config()
    });

    let found = result.modules_checkout.clone().unwrap();
    assert_eq!(found.path, modules);
    assert_eq!(found.source, StradaDepInstallSource::ConfiguredPath);
    assert_eq!(found.version, "1.1.0".into());
    let found = result.core_checkout.clone().unwrap();
    assert_eq!(found.path, core);
    assert_eq!(found.source, StradaDepInstallSource::ConfiguredPath);
    assert!(joined(&result.warnings).contains(&format!(
        "available (STRADA_MODULES_PATH {commit}), not installed in the project"
    )));
}

#[test]
fn does_not_take_a_sibling_folder_of_the_same_name_for_the_package_it_is_not() {
    let beside = beside();
    beside.checkout("Strada.Modules", "some-other-package", "1.0.0");
    assert_eq!(beside.check(&config()).modules_checkout, None);
}

#[test]
fn does_not_count_a_package_folder_under_packages_submodules_that_the_manifest_does_not_reference()
{
    let beside = beside();
    let nested = beside.bed.package(
        "root/Game/Packages/Submodules/Strada.Modules",
        "com.strada.modules",
        Some("1.0.0"),
    );

    let bare = beside.check(&config());

    assert!(!bare.modules_installed);
    assert_eq!(bare.modules_source, None);
    let warnings = joined(&bare.warnings);
    let named = sb_js::path::join(&["Submodules", "Strada.Modules"]);
    let after = warnings.split_once(&named).unwrap().1;
    assert!(after.contains("manifest.json does not reference it"));

    beside.bed.write(
        "root/Game/Packages/manifest.json",
        r#"{"dependencies":{"com.strada.modules":"file:Submodules/Strada.Modules"}}"#,
    );
    let referenced = beside.check(&config());

    assert!(referenced.modules_installed);
    assert_eq!(text(&referenced.modules_path), Some(nested));
}

#[test]
fn still_counts_an_embedded_package_directly_under_packages() {
    let beside = beside();
    beside.bed.package(
        "root/Game/Packages/com.strada.core",
        "com.strada.core",
        Some("2.0.0"),
    );
    let result = beside.check(&config());
    assert!(result.core_installed);
    assert_eq!(
        result.core_source,
        Some(StradaDepInstallSource::PackageDirectory)
    );
}

#[test]
fn says_available_not_installed_in_the_matrix_row_instead_of_a_bare_not_found() {
    let beside = beside();
    let (modules, commit) = beside.checkout("Strada.Modules", "com.strada.modules", "1.0.0");
    let deps = beside.check(&config());

    let verdict = beside.bed.support(ProjectSupportOptions {
        unity_project_path: Some(beside.project.clone()),
        deps: Some(deps),
        ..ProjectSupportOptions::default()
    });
    let found = row(&verdict, "strada-modules");

    assert_eq!(found.status, MatrixRowStatus::Missing);
    assert!(detail(found).contains(&format!(
        "available (sibling {commit}), not installed in the project"
    )));
    assert!(detail(found).contains(&modules));
}

// ── installStradaDep ──

fn run_install(
    bed: &Bed,
    package: StradaPackage,
    config: Option<StradaDependencyOverrides>,
) -> Result<String, JsString> {
    let (host, project) = (Rc::clone(&bed.host), bed.dir.path());
    sb_rt::run(install_strada_dep(host, project, package, config)).unwrap()
}

fn run_install_mcp(bed: &Bed) -> Result<StradaMcpInstallPlan, JsString> {
    let (host, project) = (Rc::clone(&bed.host), bed.dir.path());
    let target = McpInstallTarget::Packages;
    sb_rt::run(install_strada_mcp_submodule(
        host,
        project,
        target,
        Some(config()),
    ))
    .unwrap()
}

#[test]
fn returns_err_when_project_is_not_a_git_repo() {
    let bed = bed();
    let error = run_install(&bed, FrameworkKind::Core, None).unwrap_err();
    assert!(error.to_string_lossy().contains("not a git repository"));
}

#[test]
fn names_the_submodule_command_for_a_target_an_unfinished_clone_left_empty() {
    let bed = bed();
    git(&bed.dir.path(), &["init", "-q"]);
    bed.mkdir("Packages/Submodules/Strada.Core");
    let error = run_install(&bed, FrameworkKind::Core, Some(config())).unwrap_err();
    assert!(
        error
            .to_string_lossy()
            .contains("git submodule update --init")
    );
}

#[test]
fn returns_err_when_installing_strada_mcp_into_a_project_that_is_not_a_git_repo() {
    let bed = bed();
    let error = run_install_mcp(&bed).unwrap_err();
    assert!(error.to_string_lossy().contains("not a git repository"));
}

/// `execFileSync` cannot start in the folder `""`, so the working directory is never asked, even
/// when it is a repository.
#[test]
fn an_empty_project_path_is_no_git_repo() {
    let bed = bed();
    git(&bed.dir.path(), &["init", "-q"]);
    bed.write("Packages/manifest.json", "{}");
    // Nothing to clone, should an install get that far.
    let nowhere = Some(bed.path("no-such-repository"));
    let config = StradaDependencyOverrides {
        core_repo_url: nowhere.clone(),
        mcp_repo_url: nowhere,
        ..StradaDependencyOverrides::default()
    };
    let host = Rc::clone(&bed.host);
    let package = install_strada_dep(
        host,
        String::new(),
        FrameworkKind::Core,
        Some(config.clone()),
    );
    assert_eq!(
        sb_rt::run(package).unwrap().unwrap_err(),
        JsString::from("Project is not a git repository. Cannot add submodule.")
    );
    let host = Rc::clone(&bed.host);
    let target = McpInstallTarget::Assets;
    let mcp = install_strada_mcp_submodule(host, String::new(), target, Some(config));
    assert_eq!(
        sb_rt::run(mcp).unwrap().unwrap_err(),
        JsString::from("Project is not a git repository. Cannot add Strada.MCP as a submodule.")
    );
}

#[test]
fn runs_npm_cmd_through_a_shell_on_windows_and_bounds_both_commands() {
    let env = Env::new();
    let npm_windows = installer_invocation(Installer::Npm, Platform::Win32, &env);
    assert_eq!((npm_windows.file, npm_windows.shell), ("npm.cmd", true));
    let npm = installer_invocation(Installer::Npm, Platform::Posix, &env);
    assert_eq!((npm.file, npm.shell), ("npm", false));
    let git = installer_invocation(Installer::Git, Platform::Win32, &env);
    assert_eq!((git.file, git.shell), ("git", false));
    assert_eq!(git.env.get("GIT_TERMINAL_PROMPT").unwrap(), "0");
    assert!(git.timeout > 0.0 && npm_windows.timeout > 0.0);
}

// ── evaluateProjectSupport ──

const TESTED: &str = SUPPORTED_UNITY_VERSIONS.tested[0];

/// A project in `Game`, its `ProjectVersion.txt` naming `version`.
fn unity_project(version: Option<&str>) -> (Bed, String) {
    let bed = bed();
    bed.mkdir("Game/Assets");
    bed.mkdir("Game/ProjectSettings");
    bed.mkdir("Game/.git");
    bed.write("Game/Packages/manifest.json", r#"{"dependencies":{}}"#);
    if let Some(version) = version {
        bed.write(
            "Game/ProjectSettings/ProjectVersion.txt",
            &format!(
                "m_EditorVersion: {version}\nm_EditorVersionWithRevision: {version} (abcdef123456)\n"
            ),
        );
    }
    let project = bed.path("Game");
    (bed, project)
}

/// Judged against a scan that found nothing.
fn judged(bed: &Bed, project: &str, editor: Option<String>) -> ProjectSupportVerdict {
    bed.support(ProjectSupportOptions {
        unity_project_path: Some(project.to_owned()),
        deps: Some(StradaDepsStatus::default()),
        unity_editor_path: editor,
        ..ProjectSupportOptions::default()
    })
}

/// Judged against a scan of its own.
fn scanned(bed: &Bed, project: &str, config: StradaDependencyOverrides) -> ProjectSupportVerdict {
    bed.support(ProjectSupportOptions {
        unity_project_path: Some(project.to_owned()),
        config: Some(config),
        ..ProjectSupportOptions::default()
    })
}

#[test]
fn calls_a_unity_2022_project_unsupported_and_names_the_version_and_the_range() {
    let (bed, project) = unity_project(Some("2022.3.1f1"));
    let verdict = judged(&bed, &project, None);
    let version = row(&verdict, "unity-editor-version");
    assert_eq!(version.status, MatrixRowStatus::Unsupported);
    assert!(detail(version).contains("2022.3.1f1"));
    assert!(detail(version).contains(SUPPORTED_UNITY_VERSIONS.min_inclusive));
    assert!(verdict.unsupported.contains(&version.label));
    assert!(!verdict.supported);
}

#[test]
fn accepts_a_unity_6_project_and_says_when_the_version_is_in_range_but_untested() {
    let (bed, project) = unity_project(Some("6000.9.1f1"));
    let verdict = judged(&bed, &project, None);
    let version = row(&verdict, "unity-editor-version");
    assert_eq!(version.status, MatrixRowStatus::Ok);
    assert!(detail(version).contains("NOT in the tested set"));
}

#[test]
fn accepts_the_tested_version_without_the_untested_caveat() {
    let (bed, project) = unity_project(Some(TESTED));
    let verdict = judged(&bed, &project, None);
    let version = row(&verdict, "unity-editor-version");
    assert_eq!(version.status, MatrixRowStatus::Ok);
    assert!(detail(version).contains("in the tested set"));
    assert!(!detail(version).contains("NOT in the tested set"));
}

#[test]
fn reports_an_unreadable_project_version_txt_as_unknown_never_ok() {
    let (bed, project) = unity_project(None);
    let verdict = judged(&bed, &project, None);
    let version = row(&verdict, "unity-editor-version");
    assert_eq!(version.status, MatrixRowStatus::Unknown);
    assert!(detail(version).contains("NOT checked"));
    assert!(verdict.unknown.contains(&version.label));
    assert!(!verdict.supported);
}

#[test]
fn names_exactly_which_layout_paths_are_absent() {
    let bed = bed();
    bed.mkdir("Game/Assets");
    let verdict = judged(&bed, &bed.path("Game"), None);
    let layout = row(&verdict, "unity-project-layout");
    assert_eq!(layout.status, MatrixRowStatus::Missing);
    assert!(detail(layout).contains("ProjectSettings/ProjectVersion.txt"));
    assert!(detail(layout).contains("Packages/manifest.json"));
    assert!(!detail(layout).contains("missing Assets,"));
}

#[test]
fn fails_the_required_git_row_for_a_copied_non_repository_project() {
    let (bed, project) = unity_project(Some(TESTED));
    fs::remove_dir_all(bed.path("Game/.git")).unwrap();
    let verdict = judged(&bed, &project, None);
    assert_eq!(
        row(&verdict, "project-git").status,
        MatrixRowStatus::Missing
    );
    assert!(detail(row(&verdict, "project-git")).contains("worktree"));
    assert!(!verdict.supported);
}

#[test]
fn is_supported_when_every_required_row_is_ok_even_with_no_strada_packages() {
    let (bed, project) = unity_project(Some(TESTED));
    let verdict = judged(&bed, &project, None);
    assert!(verdict.supported);
    assert!(verdict.missing.contains(&"Strada.Core"));
    assert!(verdict.missing.contains(&"Strada.MCP"));
    assert!(detail(row(&verdict, "strada-mcp")).contains("playthrough verdict"));
}

#[test]
fn reports_a_present_but_inert_strada_mcp_no_node_modules_as_missing_not_ok() {
    let (bed, project) = unity_project(Some(TESTED));
    bed.mkdir("Game/Packages/Submodules/Strada.MCP/src");
    bed.package(
        "Game/Packages/Submodules/Strada.MCP",
        "strada-mcp",
        Some("9.9.9"),
    );
    let verdict = scanned(&bed, &project, config());
    assert_eq!(row(&verdict, "strada-mcp").status, MatrixRowStatus::Ok);
    assert!(detail(row(&verdict, "strada-mcp")).contains("9.9.9"));
    let runnable = row(&verdict, "strada-mcp-runnable");
    assert_eq!(runnable.status, MatrixRowStatus::Missing);
    assert!(detail(runnable).contains("node_modules"));
    assert!(detail(runnable).contains("zero Unity tools"));
}

#[test]
fn calls_the_strada_mcp_dependency_row_not_measured_when_strada_mcp_itself_is_absent() {
    let (bed, project) = unity_project(Some(TESTED));
    let verdict = judged(&bed, &project, None);
    let runnable = row(&verdict, "strada-mcp-runnable");
    assert_eq!(runnable.status, MatrixRowStatus::NotMeasured);
    assert!(!verdict.missing.contains(&runnable.label));
    assert!(verdict.not_measured.contains(&runnable.label));
}

#[test]
fn marks_an_installed_strada_mcp_with_node_modules_and_src_as_ok() {
    let (bed, project) = unity_project(Some(TESTED));
    bed.mkdir("Game/mcp/node_modules");
    bed.mkdir("Game/mcp/src");
    let mcp = bed.package("Game/mcp", "strada-mcp", Some("1.0.0"));
    let verdict = scanned(&bed, &project, with_mcp_path(&mcp));
    assert_eq!(
        row(&verdict, "strada-mcp-runnable").status,
        MatrixRowStatus::Ok
    );
}

#[test]
fn reports_an_unconfigured_unity_editor_as_unknown_and_a_wrong_path_as_missing() {
    let (bed, project) = unity_project(Some(TESTED));
    let binary = |editor| judged(&bed, &project, editor);
    let unset = binary(None);
    let unset = row(&unset, "unity-editor-binary");
    assert_eq!(unset.status, MatrixRowStatus::Unknown);
    assert!(detail(unset).contains("not determined"));

    let wrong = binary(Some(bed.path("Game/no-such-editor")));
    assert_eq!(
        row(&wrong, "unity-editor-binary").status,
        MatrixRowStatus::Missing
    );

    bed.write("Game/Unity", "#!/bin/sh\n");
    let present = binary(Some(bed.path("Game/Unity")));
    let present = row(&present, "unity-editor-binary");
    assert_eq!(present.status, MatrixRowStatus::Ok);
    assert!(detail(present).contains("NOT launched or compared"));
}

#[test]
fn always_reports_the_second_machine_as_not_measured() {
    let (bed, project) = unity_project(Some(TESTED));
    bed.write("Game/Unity", "#!/bin/sh\n");
    let verdict = judged(&bed, &project, Some(bed.path("Game/Unity")));
    let second = row(&verdict, "second-machine");
    assert_eq!(second.status, MatrixRowStatus::NotMeasured);
    assert!(detail(second).contains("this host only"));
    assert!(verdict.not_measured.contains(&second.label));
    assert!(joined(&format_project_matrix(&verdict)).contains("[NOT MEASURED] Another machine"));
}

#[test]
fn reports_a_project_local_strada_mcp_as_untrusted_until_the_operator_opts_in() {
    let (bed, project) = unity_project(Some(TESTED));
    bed.mkdir("Game/Packages/Submodules/Strada.MCP/node_modules");
    bed.mkdir("Game/Packages/Submodules/Strada.MCP/src");
    let mcp = bed.package(
        "Game/Packages/Submodules/Strada.MCP",
        "strada-mcp",
        Some("1.0.0"),
    );

    let verdict = scanned(&bed, &project, config());
    let refused = row(&verdict, "strada-mcp-trusted");
    assert_eq!(refused.status, MatrixRowStatus::Missing);
    assert!(detail(refused).contains(&mcp));
    assert!(fix(refused).contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true"));

    let verdict = scanned(&bed, &project, opted_in());
    assert_eq!(
        row(&verdict, "strada-mcp-trusted").status,
        MatrixRowStatus::Ok
    );
}

fn opted_in() -> StradaDependencyOverrides {
    StradaDependencyOverrides {
        mcp_allow_project_local: Some(true),
        ..config()
    }
}

#[test]
fn summarizes_with_the_counts_and_every_non_ok_row() {
    let (bed, project) = unity_project(Some("2022.3.1f1"));
    let summary = judged(&bed, &project, None).summary;
    assert!(summary.contains("rows ok"));
    assert!(summary.contains("unsupported: Unity Editor version (project)"));
    assert!(summary.contains("missing: Strada.Core"));
    assert!(summary.contains("not measured:"));
}

// ── assessStradaMcpLoadTrust ──

fn trust_bed() -> (Bed, String) {
    let bed = bed();
    let project = bed.mkdir("root/Game");
    (bed, project)
}

fn trust(
    bed: &Bed,
    install: &str,
    project: &str,
    config: Option<&StradaDependencyOverrides>,
) -> StradaMcpLoadTrust {
    assess_strada_mcp_load_trust(&bed.host, install, Some(project), config)
}

#[test]
fn refuses_every_copy_inside_the_project_tree_however_it_was_found() {
    let (bed, project) = trust_bed();
    for relative in [
        "Packages/Submodules/Strada.MCP",
        "Assets/Strada.MCP",
        "Packages/Strada.MCP",
        "mcp",
    ] {
        let install = bed.mkdir(&format!("root/Game/{relative}"));
        let found = trust(&bed, &install, &project, Some(&with_mcp_path(&install)));
        assert!(!found.trusted, "{relative}");
        assert!(
            found
                .reason
                .unwrap()
                .contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true")
        );
    }
}

#[test]
fn loads_a_project_local_copy_once_the_operator_opts_in() {
    let (bed, project) = trust_bed();
    let install = bed.mkdir("root/Game/Packages/Submodules/Strada.MCP");
    assert!(trust(&bed, &install, &project, Some(&opted_in())).trusted);
}

#[test]
fn trusts_a_copy_outside_the_project_including_one_whose_name_merely_starts_like_it() {
    let (bed, project) = trust_bed();
    let sibling = bed.mkdir("root/Strada.MCP");
    let lookalike = bed.mkdir("root/Game-tools/Strada.MCP");
    assert!(trust(&bed, &sibling, &project, None).trusted);
    assert!(trust(&bed, &lookalike, &project, None).trusted);
}

fn found(
    bed: &Bed,
    config: &StradaDependencyOverrides,
    project: &str,
    install_root: &str,
) -> StradaMcpInstall {
    detect_strada_mcp(
        &bed.host,
        Some(config),
        Some(project),
        Some(&at(install_root)),
    )
}

#[test]
fn detects_the_project_local_copy_the_loader_would_pick_and_refuses_it_by_default() {
    let (bed, project) = trust_bed();
    let install = bed.package(
        "root/Game/Packages/Submodules/Strada.MCP",
        "strada-mcp",
        Some("1.0.0"),
    );
    let picked = found(
        &bed,
        &config(),
        &project,
        &bed.path("root/Brain/Strada.Brain"),
    );
    assert_eq!(picked.path.as_deref(), Some(install.as_str()));
    assert!(!trust(&bed, &install, &project, Some(&config())).trusted);
}

// ── when the project's copy is refused ──

fn mcp_at(bed: &Bed, relative: &str, version: &str) -> String {
    bed.package(relative, "strada-mcp", Some(version))
}

#[test]
fn falls_back_to_the_sibling_checkout_and_names_the_copy_it_refused() {
    let (bed, project) = trust_bed();
    let copy = mcp_at(&bed, "root/Game/Packages/Submodules/Strada.MCP", "1.0.0");
    let sibling = mcp_at(&bed, "root/Strada.MCP", "1.4.0");
    let root = bed.path("root/Strada.Brain");

    let install = found(&bed, &config(), &project, &root);

    assert!(install.installed);
    assert_eq!(install.path.as_deref(), Some(sibling.as_str()));
    assert_eq!(install.version, "1.4.0".into());
    assert_eq!(
        install.source,
        Some(StradaDepInstallSource::SiblingCheckout)
    );
    let refused = install.refused.unwrap();
    assert_eq!(refused.path, copy);
    assert!(
        refused
            .reason
            .contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true")
    );
    assert!(trust(&bed, &sibling, &project, Some(&config())).trusted);
    let deps = bed.check_at(&project, &config(), &root);
    assert_eq!(deps.mcp_path, Some(sibling));
}

#[test]
fn falls_back_past_a_strada_mcp_path_that_points_into_the_project() {
    let (bed, project) = trust_bed();
    let copy = mcp_at(&bed, "root/Game/Assets/Strada.MCP", "1.0.0");
    let sibling = mcp_at(&bed, "root/Strada.MCP", "1.0.0");
    let install = found(
        &bed,
        &with_mcp_path(&copy),
        &project,
        &bed.path("root/Strada.Brain"),
    );
    assert_eq!(install.path, Some(sibling));
    assert_eq!(install.refused.unwrap().path, copy);
}

#[test]
fn keeps_the_projects_copy_and_refuses_nothing_once_the_operator_trusts_it() {
    let (bed, project) = trust_bed();
    let copy = mcp_at(&bed, "root/Game/Packages/Submodules/Strada.MCP", "1.0.0");
    mcp_at(&bed, "root/Strada.MCP", "1.0.0");
    let install = found(&bed, &opted_in(), &project, &bed.path("root/Strada.Brain"));
    assert_eq!(install.path, Some(copy));
    assert_eq!(install.refused, None);
}

// ── Unity version comparison ──

#[test]
fn orders_6000_2_15_above_6000_2_8() {
    let parse = |v| parse_unity_version(v).unwrap().unwrap();
    let (older, newer) = (parse("6000.2.8f1"), parse("6000.2.15f1"));
    assert_eq!(compare_unity_versions(&older, &newer), -1);
    assert_eq!(compare_unity_versions(&newer, &older), 1);
    assert_eq!(compare_unity_versions(&newer, &newer), 0);
}

#[test]
fn returns_null_for_a_string_that_is_not_a_unity_version() {
    assert_eq!(parse_unity_version("not-a-version").unwrap(), None);
}

#[test]
fn reads_m_editor_version_out_of_project_version_txt_and_says_why_when_it_cannot() {
    let bed = bed();
    bed.mkdir("ProjectSettings");
    let read = || read_unity_project_version(&bed.host, &bed.dir.path()).unwrap();
    assert_eq!(read().version, None);
    assert!(read().problem.unwrap().contains("missing"));
    bed.write(
        "ProjectSettings/ProjectVersion.txt",
        "m_EditorVersion: 6000.1.4f1\n",
    );
    assert_eq!(read().version.as_deref(), Some("6000.1.4f1"));
}

// ── the matrix on an install with no project configured ──

#[test]
fn says_no_project_is_configured_instead_of_throwing_the_doctors_report_away() {
    let bed = bed();
    let verdict = bed.support(ProjectSupportOptions::default());
    assert!(!verdict.supported);
    assert!(verdict.missing.contains(&"Unity project layout"));
    assert!(detail(row(&verdict, "unity-project-layout")).contains("UNITY_PROJECT_PATH is unset"));
    let ids: Vec<&str> = verdict.rows.iter().map(|r| r.id).collect();
    assert!(!ids.contains(&"project-unity-version"));
    assert!(!ids.contains(&"project-git"));
    for id in ["strada-core", "strada-modules", "strada-mcp"] {
        let found = row(&verdict, id);
        assert_eq!(found.status, MatrixRowStatus::NotMeasured);
        assert!(detail(found).contains("never looked for"));
    }
    assert_eq!(verdict.missing, ["Unity project layout"]);
    assert!(verdict.not_measured.len() >= 3);
    assert!(verdict.summary.contains("not measured"));
}

/// libuv looks in the child's working directory before the `PATH`.
#[cfg(windows)]
#[test]
fn a_git_in_the_project_is_the_one_that_is_run() {
    let mut bed = bed();
    // A program that takes any words and leaves with 0.
    let said = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    let node = String::from_utf8(said.stdout).unwrap();
    fs::copy(node.trim(), bed.path("git.exe")).unwrap();
    fs::write(bed.path("leave.cjs"), "process.exit(0)").unwrap();
    let options = format!("--require {}", bed.path("leave.cjs").replace('\\', "/"));
    let host = Rc::get_mut(&mut bed.host).unwrap();
    host.env
        .retain(|name, _| !name.eq_ignore_ascii_case("path"));
    host.env.insert("PATH".to_owned(), String::new());
    host.env.insert("NODE_OPTIONS".to_owned(), options);
    let done = run_install(&bed, FrameworkKind::Core, None);
    let said = done.err().map(|e| e.to_string_lossy()).unwrap_or_default();
    assert!(!said.contains("not a git repository"), "{said}");
}

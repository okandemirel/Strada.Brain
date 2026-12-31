//! Adding a Strada package to a project as a git submodule.

use std::rc::Rc;

use sb_js::{JsString, path};
use sb_log::runtime_paths::{Env, Platform};
use sb_proc::host::{ExecError, ExecFileOptions, SystemHost, exec_file, exec_file_shell};
use sb_rt::Task;

use super::manifest::update_unity_manifest_dependency;
use super::matrix::spec::FrameworkKind;
use super::{
    DepsHost, McpInstallTarget, Resolved, StradaDependencyOverrides, StradaMcpInstallPlan,
};
use crate::config::package_checkout::{SUBMODULE_INIT_COMMAND, is_incomplete_checkout};

/// `"core" | "modules"`.
pub type StradaPackage = FrameworkKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installer {
    Git,
    Npm,
}

/// How the installer runs `git` or `npm` on a platform.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallerInvocation {
    pub file: &'static str,
    pub shell: bool,
    /// Milliseconds.
    pub timeout: f64,
    pub env: Env,
}

/// `installerInvocation(command, platform)`; `env` is `process.env`.
pub fn installer_invocation(
    command: Installer,
    platform: Platform,
    env: &Env,
) -> InstallerInvocation {
    let mut env = env.clone();
    match command {
        Installer::Npm => {
            let windows = platform == Platform::Win32;
            InstallerInvocation {
                file: if windows { "npm.cmd" } else { "npm" },
                shell: windows,
                timeout: 600_000.0,
                env,
            }
        }
        Installer::Git => {
            env.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());
            InstallerInvocation {
                file: "git",
                shell: false,
                timeout: 120_000.0,
                env,
            }
        }
    }
}

/// `runExecFile`: the promise of one run, rejecting with what the command printed.
fn run_exec_file(
    host: &DepsHost,
    command: Installer,
    args: &[&str],
    cwd: &str,
) -> Task<Result<(), JsString>> {
    let task = Task::pending();
    let invocation = installer_invocation(command, host.platform, &host.env);
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let settle = task.clone();
    // `shell: true` on Windows: `npm.cmd` runs only through the command processor.
    let exec = if cfg!(windows) && invocation.shell {
        exec_file_shell
    } else {
        exec_file
    };
    let started = exec(
        &SystemHost::default(),
        invocation.file,
        &args,
        ExecFileOptions {
            cwd: Some(host.fs(cwd).to_string_lossy().into_owned()),
            env: Some(
                invocation
                    .env
                    .into_iter()
                    .map(|(k, v)| (k, Some(v)))
                    .collect(),
            ),
            timeout: invocation.timeout,
            windows_hide: false,
        },
        move |error: Option<ExecError>, stdout: JsString, stderr: JsString| {
            settle.settle(match error {
                None => Ok(()),
                Some(error) => Err([stderr, stdout]
                    .into_iter()
                    .find(|text| !text.is_empty())
                    .unwrap_or_else(|| error.message.into())),
            });
        },
    );
    if let Err(error) = started {
        task.settle(Err(error.to_string().into()));
    }
    task
}

fn is_git_repo(host: &DepsHost, dir: &str) -> bool {
    super::detect::exec_file_sync(
        host,
        "git",
        &["rev-parse", "--show-toplevel"],
        Some(dir),
        std::process::Stdio::null(),
    )
    .is_some()
}

fn failed(what: &str, why: &JsString) -> JsString {
    let mut text = JsString::from(what);
    text.push(why);
    text
}

/// Installs Strada.Core or Strada.Modules as a git submodule; the project must be a git
/// repository. The value is the installed path.
pub async fn install_strada_dep(
    host: Rc<DepsHost>,
    unity_project_path: String,
    package: StradaPackage,
    config: Option<StradaDependencyOverrides>,
) -> Result<String, JsString> {
    if !is_git_repo(&host, &unity_project_path) {
        return Err("Project is not a git repository. Cannot add submodule.".into());
    }

    let resolved = Resolved::new(config.as_ref());
    let url = match package {
        FrameworkKind::Core => &resolved.core_repo_url,
        FrameworkKind::Modules => &resolved.modules_repo_url,
    };
    let target = package.target_path();
    let full_target = path::join(&[&unity_project_path, target]);
    let manifest = path::join(&[&unity_project_path, "Packages", "manifest.json"]);

    if host.exists(&full_target) {
        // A clone made without its submodules leaves this path empty: adding the submodule
        // again cannot work there, finishing the checkout can.
        if is_incomplete_checkout(&full_target, |p| host.exists(p)) {
            return Err(format!(
                "{full_target} exists but holds no package.json — the submodule was never \
                 checked out. Run `{SUBMODULE_INIT_COMMAND}` in {unity_project_path} to finish it."
            )
            .into());
        }
        return Err(format!("Target path already exists: {full_target}").into());
    }

    if let Err(why) = run_exec_file(
        &host,
        Installer::Git,
        &["submodule", "add", url, target],
        &unity_project_path,
    )
    .await
    {
        let what = format!("Failed to add {} submodule: ", package.as_str());
        return Err(failed(&what, &why));
    }

    if host.exists(&manifest) {
        let (name, reference) = package.manifest_entry();
        if let Err(why) = update_unity_manifest_dependency(&host, &manifest, name, reference) {
            return Err(format!(
                "Submodule was added, but Packages/manifest.json could not be updated: {why}"
            )
            .into());
        }
    }

    Ok(full_target)
}

pub async fn install_strada_mcp_submodule(
    host: Rc<DepsHost>,
    unity_project_path: String,
    target: McpInstallTarget,
    config: Option<StradaDependencyOverrides>,
) -> Result<StradaMcpInstallPlan, JsString> {
    if !is_git_repo(&host, &unity_project_path) {
        return Err(
            "Project is not a git repository. Cannot add Strada.MCP as a submodule.".into(),
        );
    }

    let resolved = Resolved::new(config.as_ref());
    let (submodule, dependency) = match target {
        McpInstallTarget::Packages => (
            "Packages/Submodules/Strada.MCP",
            "file:Submodules/Strada.MCP/unity-package/com.strada.mcp",
        ),
        McpInstallTarget::Assets => (
            "Assets/Strada.MCP",
            "file:../Assets/Strada.MCP/unity-package/com.strada.mcp",
        ),
    };
    let full_submodule = path::join(&[&unity_project_path, submodule]);
    let manifest = path::join(&[&unity_project_path, "Packages", "manifest.json"]);
    let unity_package = path::join(&[&full_submodule, "unity-package", "com.strada.mcp"]);

    if host.exists(&full_submodule) {
        return Err(format!("Target path already exists: {full_submodule}").into());
    }
    if !host.exists(&manifest) {
        return Err("Packages/manifest.json not found in Unity project.".into());
    }

    if let Err(why) = run_exec_file(
        &host,
        Installer::Git,
        &["submodule", "add", &resolved.mcp_repo_url, submodule],
        &unity_project_path,
    )
    .await
    {
        return Err(failed("Failed to add Strada.MCP submodule: ", &why));
    }

    if let Err(why) =
        update_unity_manifest_dependency(&host, &manifest, "com.strada.mcp", dependency)
    {
        return Err(format!(
            "Strada.MCP submodule was added, but Packages/manifest.json could not be updated: \
             {why}"
        )
        .into());
    }

    if let Err(why) = run_exec_file(
        &host,
        Installer::Npm,
        &["install", "--no-fund", "--no-audit"],
        &full_submodule,
    )
    .await
    {
        let what = "Strada.MCP submodule was added and manifest updated, but npm install failed: ";
        return Err(failed(what, &why));
    }

    Ok(StradaMcpInstallPlan {
        target,
        submodule_path: full_submodule,
        unity_package_path: unity_package,
        manifest_path: manifest,
        manifest_dependency: dependency,
        npm_install_ran: true,
    })
}

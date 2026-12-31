//! What is in the project: the packages, and the checkouts beside this install.

use std::io::Read;
#[cfg(not(windows))]
use std::process::Command;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sb_js::json::Value;
use sb_js::{JsString, path, trim};

use super::manifest::{
    ManifestRef, check_manifest, has_name, read_package_metadata, read_package_version, version_of,
};
use super::matrix::spec::{FrameworkKind, StradaDepsCheckOptions};
use super::mcp::{detect, read_strada_mcp_install};
use super::{
    DepsHost, Resolved, StradaDepInstallSource, StradaDependencyOverrides, StradaDepsStatus,
    StradaFrameworkCheckout,
};
use crate::config::package_checkout::{SUBMODULE_INIT_COMMAND, is_incomplete_checkout};

const CORE_NAMES: [&str; 4] = [
    "strada.core",
    "com.strada.core",
    "Strada.Core",
    "Submodules/Strada.Core",
];
const MODULES_NAMES: [&str; 4] = [
    "strada.modules",
    "com.strada.modules",
    "Strada.Modules",
    "Submodules/Strada.Modules",
];

/// `maxBuffer` of `execFileSync`.
const MAX_BUFFER: usize = 1024 * 1024;

/// `execFileSync(program, args, { cwd, timeout: 3000 })`: its output, or `None` where it throws.
/// `which` leaves the standard error stream to this process, `git` drops it. An empty `cwd`
/// that is given is no folder, and the spawn fails on it.
pub(super) fn exec_file_sync(
    host: &DepsHost,
    program: &str,
    args: &[&str],
    cwd: Option<&str>,
    stderr: Stdio,
) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let cwd = host.fs(cwd.unwrap_or(&host.cwd));
    #[cfg(windows)]
    let mut command = {
        let path = host
            .env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("path"));
        let path = path.map(|(_, value)| value.as_str());
        sb_proc::host::std_command(program, Some(&cwd.to_string_lossy()), path).ok()?
    };
    #[cfg(not(windows))]
    let mut command = Command::new(program);
    let mut child = command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(&host.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
        .ok()?;
    // Read on a thread of its own, so that neither a full pipe nor one that a grandchild keeps
    // open holds this call past its time.
    let mut pipe = child.stdout.take()?;
    let (send, read) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let whole = (&mut pipe)
            .take(MAX_BUFFER as u64 + 1)
            .read_to_end(&mut bytes)
            .is_ok();
        let _ = send.send((whole && bytes.len() <= MAX_BUFFER).then_some(bytes));
    });
    let output = read
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
        .flatten();
    let mut status = None;
    while output.is_some() && status.is_none() && Instant::now() < deadline {
        status = child.try_wait().ok()?;
        if status.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    if status.is_none() {
        terminate(&mut child);
        let _ = child.wait();
        return None;
    }
    let output = output?;
    status?
        .success()
        .then(|| String::from_utf8_lossy(&output).into_owned())
}

/// What the timeout of `execFileSync` sends.
#[cfg(unix)]
#[allow(unsafe_code)]
fn terminate(child: &mut std::process::Child) {
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: the child has not been waited for, so the pid is still its own.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

#[cfg(not(unix))]
fn terminate(child: &mut std::process::Child) {
    let _ = child.kill();
}

/// The upstream checkout outside the project: the configured path first, then
/// `<installRoot>/../Strada.{Core,Modules}`. A folder counts only when its `package.json` names
/// the package.
fn find_framework_checkout(
    host: &DepsHost,
    kind: FrameworkKind,
    configured: Option<&str>,
    install_root: &str,
) -> Option<StradaFrameworkCheckout> {
    let spec = kind.checkout();
    let candidates = [
        configured.map(|c| (host.resolve(&[c]), StradaDepInstallSource::ConfiguredPath)),
        Some((
            host.resolve(&[install_root, "..", spec.dir]),
            StradaDepInstallSource::SiblingCheckout,
        )),
    ];
    for (found, source) in candidates.into_iter().flatten() {
        let metadata = read_package_metadata(host, &path::join(&[&found, "package.json"]));
        let Some(metadata) = metadata.filter(|m| has_name(m, spec.package_name)) else {
            continue;
        };
        return Some(StradaFrameworkCheckout {
            commit: read_checkout_commit(host, &found),
            version: version_of(&metadata),
            path: found,
            source,
        });
    }
    None
}

/// Short HEAD of a checkout's own repository; `None` when it has none.
fn read_checkout_commit(host: &DepsHost, dir: &str) -> Option<String> {
    // Without its own .git, rev-parse answers for whatever repository encloses it.
    if !host.exists(&path::join(&[dir, ".git"])) {
        return None;
    }
    let out = exec_file_sync(
        host,
        "git",
        &["-C", dir, "rev-parse", "--short=7", "HEAD"],
        None,
        Stdio::null(),
    )?;
    let sha = trim(&out);
    let hex = sha.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    (hex && (7..=40).contains(&sb_js::len16(sha))).then(|| sha.to_owned())
}

/// One wording for the boot log, the doctor, the boot report and the prompt.
pub fn describe_framework_checkout(
    kind: FrameworkKind,
    checkout: &StradaFrameworkCheckout,
) -> String {
    let spec = kind.checkout();
    let origin = if checkout.source == StradaDepInstallSource::ConfiguredPath {
        spec.env
    } else {
        "sibling"
    };
    let commit = match checkout.commit.as_deref().filter(|c| !c.is_empty()) {
        Some(commit) => format!(" {commit}"),
        None => ", not a git checkout".to_owned(),
    };
    format!(
        "{}: available ({origin}{commit}), not installed in the project — checkout at {}",
        spec.label, checkout.path
    )
}

/// How the package would be installed into a project.
pub fn describe_framework_install(kind: FrameworkKind) -> String {
    let (name, reference) = kind.manifest_entry();
    format!(
        "installed under {} (a git submodule) with \"{name}\": \"{reference}\" in \
         Packages/manifest.json; its package.json lists the packages it needs in turn",
        kind.target_path()
    )
}

#[derive(Default)]
struct PackageDir {
    path: Option<String>,
    incomplete: Option<String>,
    unreferenced: Option<String>,
}

/// A package Unity loads from `Packages/` without a manifest line, or what was found there
/// instead. One nested deeper loads only through a manifest `file:` reference.
fn find_package(host: &DepsHost, packages_dir: &str, names: &[&str]) -> PackageDir {
    let mut found = PackageDir::default();
    for name in names {
        let candidate = path::join(&[packages_dir, name]);
        if !std::fs::metadata(sb_log::node_fs::named(&host.fs(&candidate)))
            .is_ok_and(|m| m.is_dir())
        {
            continue;
        }
        if is_incomplete_checkout(&candidate, |p| host.exists(p)) {
            found.incomplete.get_or_insert_with(|| {
                format!(
                    "{candidate} exists but holds no package.json (a submodule that was never \
                     checked out)"
                )
            });
        } else if !name.contains('/') {
            return PackageDir {
                path: Some(candidate),
                ..PackageDir::default()
            };
        } else {
            found.unreferenced.get_or_insert_with(|| {
                format!(
                    "{candidate} holds the package, but Packages/manifest.json does not \
                     reference it, so Unity does not load it"
                )
            });
        }
    }
    found
}

/// One package as `Packages/` and its manifest show it.
struct Package {
    installed: bool,
    path: Option<JsString>,
    version: Value,
    source: Option<StradaDepInstallSource>,
    incomplete: Option<JsString>,
    unreferenced: Option<String>,
}

fn package(host: &DepsHost, dir: PackageDir, reference: ManifestRef) -> Package {
    let installed = dir.path.is_some() || reference.installed;
    let source = if dir.path.is_some() {
        Some(StradaDepInstallSource::PackageDirectory)
    } else {
        reference
            .installed
            .then_some(StradaDepInstallSource::Manifest)
    };
    let found = dir.path.map(JsString::from).or(reference.path);
    let version = found.as_ref().map_or(Value::Null, |p| {
        read_package_version(host, &p.to_string_lossy())
    });
    Package {
        installed,
        version,
        source,
        incomplete: (!installed)
            .then(|| dir.incomplete.map(JsString::from).or(reference.incomplete))
            .flatten(),
        unreferenced: dir.unreferenced.filter(|_| !installed),
        path: found,
    }
}

const INVALID_MCP_PATH: &str = "Configured STRADA_MCP_PATH is not a valid Strada.MCP package root";

/// Whether the project has the Strada dependencies. A status object, never an error.
pub fn check_strada_deps(
    host: &DepsHost,
    unity_project_path: &str,
    config: Option<&StradaDependencyOverrides>,
    options: Option<&StradaDepsCheckOptions>,
) -> StradaDepsStatus {
    let resolved = Resolved::new(config);
    let mut warnings: Vec<JsString> = Vec::new();
    let packages_dir = path::join(&[unity_project_path, "Packages"]);
    let install_root = options
        .and_then(|o| o.install_root.clone())
        .unwrap_or_else(|| host.default_install_root());
    let core_checkout = find_framework_checkout(
        host,
        FrameworkKind::Core,
        resolved.core_path.as_deref(),
        &install_root,
    );
    let modules_checkout = find_framework_checkout(
        host,
        FrameworkKind::Modules,
        resolved.modules_path.as_deref(),
        &install_root,
    );
    for (name, configured, found) in [
        ("STRADA_CORE_PATH", &resolved.core_path, &core_checkout),
        (
            "STRADA_MODULES_PATH",
            &resolved.modules_path,
            &modules_checkout,
        ),
    ] {
        let used = found
            .as_ref()
            .is_some_and(|f| f.source == StradaDepInstallSource::ConfiguredPath);
        if let Some(configured) = configured.as_ref().filter(|_| !used) {
            warnings.push(JsString::from(format!(
                "Configured {name} ({configured}) is not a checkout of the package it names"
            )));
        }
    }
    let invalid_mcp = |host: &DepsHost| {
        resolved
            .mcp_path
            .as_ref()
            .is_some_and(|p| read_strada_mcp_install(host, p, None).is_none())
    };
    let available = |kind: FrameworkKind, checkout: &Option<StradaFrameworkCheckout>| {
        checkout
            .as_ref()
            .map(|c| JsString::from(describe_framework_checkout(kind, c)))
    };

    let mut status = StradaDepsStatus {
        core_checkout: core_checkout.clone(),
        modules_checkout: modules_checkout.clone(),
        ..StradaDepsStatus::default()
    };
    if !std::fs::metadata(sb_log::node_fs::named(&host.fs(&packages_dir))).is_ok_and(|m| m.is_dir())
    {
        warnings.push("Packages/ directory not found in Unity project".into());
        if invalid_mcp(host) {
            warnings.push(INVALID_MCP_PATH.into());
        }
        warnings.extend(available(FrameworkKind::Core, &core_checkout));
        warnings.extend(available(FrameworkKind::Modules, &modules_checkout));
    } else {
        let core_dir = find_package(host, &packages_dir, &CORE_NAMES);
        let modules_dir = find_package(host, &packages_dir, &MODULES_NAMES);
        // Fallback: check manifest.json
        let reference = |dir: &PackageDir, names: &[&str]| {
            if dir.path.is_some() {
                ManifestRef::default()
            } else {
                check_manifest(host, &packages_dir, names)
            }
        };
        let core_ref = reference(&core_dir, &CORE_NAMES);
        let modules_ref = reference(&modules_dir, &MODULES_NAMES);
        let core = package(host, core_dir, core_ref);
        let modules = package(host, modules_dir, modules_ref);

        let incomplete = |label: &str, why: &JsString| {
            let mut text = JsString::from(format!("{label} checkout is incomplete: "));
            text.push(why);
            text.push_str(&format!(
                ". Run `{SUBMODULE_INIT_COMMAND}` in the Unity project to finish it."
            ));
            text
        };
        if let Some(why) = &core.incomplete {
            warnings.push(incomplete("Strada.Core", why));
        } else if let Some(why) = &core.unreferenced {
            warnings.push(format!("Strada.Core is not installed: {why}.").into());
        } else if !core.installed {
            warnings.push(
                format!(
                    "Strada.Core not found. Searched: {} in Packages/ and manifest.json",
                    CORE_NAMES.join(", ")
                )
                .into(),
            );
        }
        if !core.installed {
            warnings.extend(available(FrameworkKind::Core, &core_checkout));
        }

        if let Some(why) = &modules.incomplete {
            warnings.push(incomplete("Strada.Modules", why));
        } else if let Some(why) = &modules.unreferenced {
            warnings.push(format!("Strada.Modules is not installed: {why}.").into());
        } else if !modules.installed && modules_checkout.is_none() {
            warnings.push(
                "Strada.Modules not installed (optional). Module-specific APIs will not be \
                 available."
                    .into(),
            );
        }
        if !modules.installed {
            warnings.extend(available(FrameworkKind::Modules, &modules_checkout));
        }

        // Strada.MCP is a Node.js tool, not a Unity package.
        if invalid_mcp(host) {
            warnings.push(INVALID_MCP_PATH.into());
        }

        status.core_installed = core.installed;
        status.core_path = core.path;
        status.core_version = core.version;
        status.core_source = core.source;
        status.core_incomplete = core.incomplete;
        status.core_unreferenced = core.unreferenced;
        status.modules_installed = modules.installed;
        status.modules_path = modules.path;
        status.modules_version = modules.version;
        status.modules_source = modules.source;
        status.modules_incomplete = modules.incomplete;
        status.modules_unreferenced = modules.unreferenced;
        status.packages_found = true;
    }
    let mcp = detect(host, &resolved, Some(unity_project_path), &install_root);
    status.mcp_installed = mcp.installed;
    status.mcp_path = mcp.path;
    status.mcp_version = mcp.version;
    status.mcp_source = mcp.source;
    status.mcp_refused = mcp.refused;
    status.warnings = warnings;
    status
}

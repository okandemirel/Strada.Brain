//! How each row is judged.

use std::cmp::Ordering;

use sb_js::number::to_number;
use sb_js::{JsError, JsString, Regex, path, trim};

use super::super::manifest::read_text;
use super::super::mcp::{assess_strada_mcp_load_trust, version_text};
use super::super::{
    DepsHost, McpRefusal, StradaDepInstallSource, StradaDependencyOverrides,
    StradaFrameworkCheckout, describe_framework_checkout, describe_framework_install,
};
use super::spec::{
    FrameworkKind, MatrixRowStatus, ProjectMatrixRow, ProjectRequirement, SUPPORTED_PROJECT_LAYOUT,
    SUPPORTED_UNITY_VERSIONS, SupportedPackageSpec,
};
use crate::config::package_checkout::SUBMODULE_INIT_COMMAND;

/// A Unity version split into comparable parts.
#[derive(Clone, Debug, PartialEq)]
pub struct UnityVersionParts {
    pub major: f64,
    pub minor: f64,
    pub patch: f64,
    /// `f1`, `b3`, …: recorded, never compared.
    pub suffix: String,
}

/// Parses `6000.3.22f1`; `None` for anything that is not a Unity version.
pub fn parse_unity_version(raw: &str) -> Result<Option<UnityVersionParts>, JsError> {
    let mut pattern = Regex::new(r"^(\d+)\.(\d+)\.(\d+)([a-z]\d+)?", "iu")?;
    Ok(pattern.exec(trim(raw))?.map(|found| {
        let group = |at: usize| found.groups.get(at).cloned().flatten().unwrap_or_default();
        UnityVersionParts {
            major: to_number(&group(1)),
            minor: to_number(&group(2)),
            patch: to_number(&group(3)),
            suffix: group(4),
        }
    }))
}

/// -1, 0 or 1 on the numeric triple.
pub fn compare_unity_versions(a: &UnityVersionParts, b: &UnityVersionParts) -> i32 {
    let triple = |v: &UnityVersionParts| [v.major, v.minor, v.patch];
    for (a, b) in triple(a).into_iter().zip(triple(b)) {
        // `a !== b` then `a < b`: two that are not ordered count as above.
        match a.partial_cmp(&b) {
            Some(Ordering::Equal) => {}
            Some(Ordering::Less) => return -1,
            _ => return 1,
        }
    }
    0
}

/// What `ProjectSettings/ProjectVersion.txt` says, or why it does not.
#[derive(Clone, Debug, PartialEq)]
pub struct UnityProjectVersionRead {
    pub version: Option<String>,
    /// The path that was read.
    pub path: String,
    pub problem: Option<&'static str>,
}

pub fn read_unity_project_version(
    host: &DepsHost,
    unity_project_path: &str,
) -> Result<UnityProjectVersionRead, JsError> {
    let file = path::join(&[unity_project_path, "ProjectSettings", "ProjectVersion.txt"]);
    let read = |version, problem| UnityProjectVersionRead {
        version,
        path: file.clone(),
        problem,
    };
    let Ok(content) = read_text(host, &file) else {
        return Ok(read(None, Some("file is missing or unreadable")));
    };
    let mut pattern = Regex::new(r"^m_EditorVersion:\s*(\S+)", "mu")?;
    let version = pattern
        .exec(&content)?
        .and_then(|found| found.groups.get(1).cloned().flatten())
        .filter(|v| !v.is_empty());
    Ok(match version {
        Some(version) => read(Some(version), None),
        None => read(None, Some("no m_EditorVersion line")),
    })
}

fn version_range_text() -> String {
    let min = SUPPORTED_UNITY_VERSIONS.min_inclusive;
    match SUPPORTED_UNITY_VERSIONS.max_exclusive {
        Some(max) => format!(">= {min} and < {max}"),
        None => format!(">= {min}"),
    }
}

fn row(
    (id, label, requirement): (&'static str, &'static str, ProjectRequirement),
    status: MatrixRowStatus,
    detail: impl Into<JsString>,
    fix: Option<String>,
) -> ProjectMatrixRow {
    ProjectMatrixRow {
        id,
        label,
        requirement,
        status,
        detail: detail.into(),
        fix,
    }
}

pub(super) fn unity_editor_version_row(
    host: &DepsHost,
    unity_project_path: &str,
) -> Result<ProjectMatrixRow, JsError> {
    use MatrixRowStatus::{Ok as Fine, Unknown, Unsupported};
    let base = (
        "unity-editor-version",
        "Unity Editor version (project)",
        ProjectRequirement::Required,
    );
    let read = read_unity_project_version(host, unity_project_path)?;
    let range = version_range_text();
    let Some(version) = read.version else {
        return Ok(row(
            base,
            Unknown,
            format!(
                "Could not read the project's Unity version: {} — {}. Supported: {range}. NOT \
                 checked, not passed.",
                read.path,
                read.problem.unwrap_or_default()
            ),
            Some(
                "Open the project in a supported Unity Editor once so it writes \
                 ProjectSettings/ProjectVersion.txt, or point UNITY_PROJECT_PATH at a real Unity \
                 project root."
                    .to_owned(),
            ),
        ));
    };
    let Some(parsed) = parse_unity_version(&version)? else {
        return Ok(row(
            base,
            Unknown,
            format!(
                "{} says m_EditorVersion: {version}, which is not a version this checker can \
                 compare. Supported: {range}.",
                read.path
            ),
            Some(
                "Report the version string — the matrix comparison needs to learn its shape."
                    .to_owned(),
            ),
        ));
    };
    let tested = SUPPORTED_UNITY_VERSIONS.tested.join(", ");
    let min = SUPPORTED_UNITY_VERSIONS.min_inclusive;
    if parse_unity_version(min)?.is_some_and(|m| compare_unity_versions(&parsed, &m) < 0) {
        return Ok(row(
            base,
            Unsupported,
            format!(
                "Project is on Unity {version}; the supported range is {range} (tested: \
                 {tested}). {}",
                SUPPORTED_UNITY_VERSIONS.reason
            ),
            Some(format!(
                "Upgrade the Unity project to {min} or newer, or use a project that is already \
                 on Unity 6."
            )),
        ));
    }
    if let Some(ceiling) = SUPPORTED_UNITY_VERSIONS.max_exclusive
        && parse_unity_version(ceiling)?.is_some_and(|m| compare_unity_versions(&parsed, &m) >= 0)
    {
        return Ok(row(
            base,
            Unsupported,
            format!(
                "Project is on Unity {version}, at or above the declared ceiling {ceiling} \
                 (tested: {tested})."
            ),
            Some(format!("Use a project within {range}.")),
        ));
    }
    let detail = if SUPPORTED_UNITY_VERSIONS.tested.contains(&version.as_str()) {
        format!("Project is on Unity {version}, inside {range} and in the tested set.")
    } else {
        format!(
            "Project is on Unity {version}, inside {range} but NOT in the tested set ({tested}) \
             — in range is not the same as measured."
        )
    };
    Ok(row(base, Fine, detail, None))
}

pub(super) fn layout_row(host: &DepsHost, project: &str) -> ProjectMatrixRow {
    let base = (
        "unity-project-layout",
        "Unity project layout",
        ProjectRequirement::Required,
    );
    let missing: Vec<&str> = SUPPORTED_PROJECT_LAYOUT
        .into_iter()
        .filter(|relative| !host.exists(&path::join(&[project, relative])))
        .collect();
    let all = SUPPORTED_PROJECT_LAYOUT.join(", ");
    if missing.is_empty() {
        let detail = format!("{project} has {all}.");
        return row(base, MatrixRowStatus::Ok, detail, None);
    }
    row(
        base,
        MatrixRowStatus::Missing,
        format!(
            "{project} is missing {} — a Unity project root must have {all}.",
            missing.join(", ")
        ),
        Some(
            "Point UNITY_PROJECT_PATH at the directory that contains Assets/ and \
             ProjectSettings/."
                .to_owned(),
        ),
    )
}

pub(super) fn git_row(host: &DepsHost, project: &str) -> ProjectMatrixRow {
    let base = (
        "project-git",
        "Project is a git repository",
        ProjectRequirement::Required,
    );
    let git = path::join(&[project, ".git"]);
    if host.exists(&git) {
        let detail = format!(
            "{git} exists — task leases can take worktrees and the Strada packages can be added \
             as submodules."
        );
        return row(base, MatrixRowStatus::Ok, detail, None);
    }
    row(
        base,
        MatrixRowStatus::Missing,
        format!(
            "{project} is not a git checkout. Every leased task runs in its own git worktree off \
             the project root, and installStradaDep/installStradaMcpSubmodule refuse without a \
             repository."
        ),
        Some(format!(
            "Run `git init` in {project} and commit, or clone the project instead of copying it."
        )),
    )
}

/// What the scan found of one package.
pub(super) struct Found<'a> {
    pub installed: bool,
    pub path: Option<JsString>,
    pub version: &'a sb_js::json::Value,
    pub source: Option<StradaDepInstallSource>,
    pub incomplete: Option<&'a JsString>,
    pub kind: Option<FrameworkKind>,
    pub unreferenced: Option<&'a str>,
    pub checkout: Option<&'a StradaFrameworkCheckout>,
}

pub(super) fn package_row(
    spec: &SupportedPackageSpec,
    scanned: bool,
    found: &Found<'_>,
) -> Result<ProjectMatrixRow, JsError> {
    use MatrixRowStatus::{Missing, NotMeasured};
    let base = (spec.id, spec.label, spec.requirement);
    let label = spec.label;
    // With no project there is no `Packages/` to search.
    if !scanned {
        return Ok(row(
            base,
            NotMeasured,
            format!("No Unity project is configured, so {label} was never looked for."),
            Some("Set UNITY_PROJECT_PATH, then run strada doctor again.".to_owned()),
        ));
    }
    let floor = match spec.min_version {
        Some(min) => format!("Minimum {min}."),
        None => {
            "No version floor is enforced by Brain — the version is recorded, not gated.".to_owned()
        }
    };
    let add = || {
        format!(
            "Add {label} to the Unity project (git submodule under Packages/Submodules + a \
             Packages/manifest.json dependency)."
        )
    };
    // The reference is there, the package is not, and adding it again is not the fix.
    let incomplete = found.incomplete.filter(|why| !why.is_empty());
    if let Some(why) = incomplete.filter(|_| !found.installed) {
        let mut detail = JsString::from(format!(
            "{label} is not installed — its checkout is incomplete: "
        ));
        detail.push(why);
        detail.push_str(&format!(". Without it, {}.", spec.without_it));
        return Ok(row(
            base,
            Missing,
            detail,
            Some(format!(
                "Run `{SUBMODULE_INIT_COMMAND}` in the Unity project to finish the checkout, or \
                 restore the package the manifest points at."
            )),
        ));
    }
    // Present, or available next door, is not installed, and it is not "not found" either.
    let unreferenced = found.unreferenced.filter(|why| !why.is_empty());
    let beside = found.kind.zip(found.checkout);
    if !found.installed && (unreferenced.is_some() || beside.is_some()) {
        let parts: Vec<String> = [
            unreferenced.map(|why| format!("{label} is not installed: {why}.")),
            beside.map(|(kind, checkout)| {
                format!("{}.", describe_framework_checkout(kind, checkout))
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        return Ok(row(
            base,
            Missing,
            format!("{} Without it, {}.", parts.join(" "), spec.without_it),
            Some(match found.kind {
                Some(kind) => format!("It is {}.", describe_framework_install(kind)),
                None => add(),
            }),
        ));
    }
    if !found.installed {
        let fix = if spec.id == "strada-mcp" {
            "Install Strada.MCP (submodule under Packages/Submodules or Assets/, or \
             STRADA_MCP_PATH), wire com.strada.mcp into Packages/manifest.json and run npm \
             install in it; a copy inside the project also needs \
             STRADA_MCP_ALLOW_PROJECT_LOCAL=true."
                .to_owned()
        } else {
            add()
        };
        return Ok(row(
            base,
            Missing,
            format!("{label} was not found. Without it, {}.", spec.without_it),
            Some(fix),
        ));
    }
    let mut detail = JsString::from(format!("{label} installed at "));
    match &found.path {
        Some(path) => detail.push(path),
        None => detail.push_str("an unrecorded path"),
    }
    detail.push_str(" (");
    match version_text(found.version)? {
        Some(version) => {
            detail.push_str("v");
            detail.push(&version);
        }
        None => detail.push_str("version not declared in its package.json"),
    }
    if let Some(source) = found.source {
        detail.push_str(&format!(", via {}", source.as_str()));
    }
    detail.push_str(&format!("). {floor}"));
    Ok(row(base, MatrixRowStatus::Ok, detail, None))
}

/// Whether an installed Strada.MCP can be loaded: without its `node_modules` it registers no
/// Unity tool and says nothing about why.
pub(super) fn mcp_runtime_row(
    host: &DepsHost,
    installed: bool,
    mcp_path: Option<&str>,
) -> ProjectMatrixRow {
    let base = (
        "strada-mcp-runnable",
        "Strada.MCP dependencies installed",
        ProjectRequirement::Recommended,
    );
    let Some(mcp) = mcp_path.filter(|p| installed && !p.is_empty()) else {
        return row(
            base,
            MatrixRowStatus::NotMeasured,
            "Strada.MCP is not installed, so nothing looked at its dependency tree.",
            None,
        );
    };
    let inside = |name| path::join(&[mcp, name]);
    let has_node_modules = host.exists(&inside("node_modules"));
    let has_source = host.exists(&inside("src")) || host.exists(&inside("dist"));
    let mut problems: Vec<String> = Vec::new();
    if !has_node_modules {
        problems.push(format!("{} is absent", inside("node_modules")));
    }
    if !has_source {
        problems.push(format!(
            "neither {} nor {} exists",
            inside("src"),
            inside("dist")
        ));
    }
    if !problems.is_empty() {
        return row(
            base,
            MatrixRowStatus::Missing,
            format!(
                "Strada.MCP is present at {mcp} but cannot be loaded: {}. The tool loader would \
                 register zero Unity tools without saying why.",
                problems.join("; ")
            ),
            Some(format!(
                "Run `npm install` in {mcp} (and `npm run build` if it ships dist/ only)."
            )),
        );
    }
    let detail = format!("{mcp} has node_modules and a loadable src/ or dist/.");
    row(base, MatrixRowStatus::Ok, detail, None)
}

/// Whether the tool loader will import the detected Strada.MCP at all.
pub(super) fn mcp_trust_row(
    host: &DepsHost,
    installed: bool,
    mcp_path: Option<&str>,
    project: &str,
    config: Option<&StradaDependencyOverrides>,
    refused: Option<&McpRefusal>,
) -> ProjectMatrixRow {
    let base = (
        "strada-mcp-trusted",
        "Strada.MCP trusted for in-process loading",
        ProjectRequirement::Recommended,
    );
    let unmeasured = |why| row(base, MatrixRowStatus::NotMeasured, why, None);
    let Some(mcp) = mcp_path.filter(|p| installed && !p.is_empty()) else {
        return unmeasured("Strada.MCP is not installed, so there is nothing to trust.");
    };
    if project.is_empty() {
        return unmeasured("No Unity project is configured to compare its location against.");
    }
    let trust = assess_strada_mcp_load_trust(host, mcp, Some(project), config);
    if !trust.trusted {
        return row(
            base,
            MatrixRowStatus::Missing,
            format!(
                "{} None of its Unity tools will be registered.",
                trust.reason.unwrap_or_default()
            ),
            Some(
                "Set STRADA_MCP_ALLOW_PROJECT_LOCAL=true if you trust the copy in the project, or \
                 set STRADA_MCP_PATH to a Strada.MCP checkout outside it."
                    .to_owned(),
            ),
        );
    }
    let detail = if config.and_then(|c| c.mcp_allow_project_local) == Some(true) {
        format!(
            "{mcp} is loaded in-process; STRADA_MCP_ALLOW_PROJECT_LOCAL=true trusts copies inside \
             the project."
        )
    } else {
        let passed_over = refused.map_or_else(String::new, |r| {
            format!(
                " The copy inside the project at {} was passed over: it is not trusted.",
                r.path
            )
        });
        format!(
            "{mcp} is outside the Unity project, so the agent's project writes cannot change \
             it.{passed_over}"
        )
    };
    row(base, MatrixRowStatus::Ok, detail, None)
}

pub(super) fn editor_binary_row(host: &DepsHost, editor: Option<&str>) -> ProjectMatrixRow {
    let base = (
        "unity-editor-binary",
        "Unity Editor installed on this machine",
        ProjectRequirement::Recommended,
    );
    let Some(editor) = editor.filter(|p| !p.is_empty()) else {
        return row(
            base,
            MatrixRowStatus::Unknown,
            "No Unity Editor path is configured (UNITY_EDITOR_PATH / STRADA_UNITY_BIN), so \
             whether a supported editor is installed here was not determined. Unity builds, scene \
             verification and playthrough verdicts need one.",
            Some(
                "Set UNITY_EDITOR_PATH (or STRADA_UNITY_BIN) to the Unity 6 editor binary on this \
                 machine."
                    .to_owned(),
            ),
        );
    };
    if !host.exists(editor) {
        return row(
            base,
            MatrixRowStatus::Missing,
            format!(
                "The configured Unity Editor binary is not at {editor}. Unity builds and \
                 playthrough verdicts cannot run."
            ),
            Some(
                "Install the Unity 6 editor or correct UNITY_EDITOR_PATH / STRADA_UNITY_BIN."
                    .to_owned(),
            ),
        );
    }
    let detail = format!(
        "Unity Editor binary present at {editor}. Its version was NOT launched or compared — \
         presence only."
    );
    row(base, MatrixRowStatus::Ok, detail, None)
}

/// A process can only look at the machine it runs on, so this row is never measured.
pub(super) fn second_machine_row(project: &str) -> ProjectMatrixRow {
    row(
        (
            "second-machine",
            "Another machine satisfies this matrix",
            ProjectRequirement::Optional,
        ),
        MatrixRowStatus::NotMeasured,
        format!(
            "Everything above was measured against {project} on this host only. Whether a second \
             machine has the Unity Editor, initialized submodules and Strada.MCP dependencies is \
             not measured here."
        ),
        Some("Run `strada doctor` on that machine and compare the two matrices.".to_owned()),
    )
}

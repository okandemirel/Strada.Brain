//! One project judged against the matrix, and the lines a command prints of it.

use sb_js::{JsError, JsString, trim};

use super::super::{DepsHost, StradaDepsStatus, check_strada_deps};
use super::rows::{
    Found, editor_binary_row, git_row, layout_row, mcp_runtime_row, mcp_trust_row, package_row,
    second_machine_row, unity_editor_version_row,
};
use super::spec::{
    FrameworkKind, MatrixRowStatus, ProjectMatrixRow, ProjectRequirement, ProjectSupportOptions,
    ProjectSupportVerdict, SUPPORTED_PROJECT_PACKAGES,
};

/// The scan for "nothing was looked at": there is no project.
fn unscanned() -> StradaDepsStatus {
    StradaDepsStatus {
        warnings: vec![
            "No Unity project is configured, so no Strada package was looked for.".into(),
        ],
        ..StradaDepsStatus::default()
    }
}

/// Judges one project. The only errors are those of JavaScript's own text and patterns.
pub fn evaluate_project_support(
    host: &DepsHost,
    options: &ProjectSupportOptions,
) -> Result<ProjectSupportVerdict, JsError> {
    // No project is an answer, not a crash.
    let project = trim(options.unity_project_path.as_deref().unwrap_or_default());
    let scan;
    let deps = match &options.deps {
        Some(deps) => deps,
        None => {
            scan = if project.is_empty() {
                unscanned()
            } else {
                check_strada_deps(host, project, options.config.as_ref(), None)
            };
            &scan
        }
    };
    // A caller that handed over a scan has scanned something.
    let scanned = options.deps.is_some() || !project.is_empty();

    let mut rows: Vec<ProjectMatrixRow> = if project.is_empty() {
        vec![ProjectMatrixRow {
            id: "unity-project-layout",
            label: "Unity project layout",
            requirement: ProjectRequirement::Required,
            status: MatrixRowStatus::Missing,
            detail: "No Unity project is configured (UNITY_PROJECT_PATH is unset), so no project \
                     row could be judged."
                .into(),
            fix: Some(
                "Set UNITY_PROJECT_PATH to the directory that contains Assets/ and \
                 ProjectSettings/."
                    .to_owned(),
            ),
        }]
    } else {
        vec![
            layout_row(host, project),
            unity_editor_version_row(host, project)?,
            git_row(host, project),
        ]
    };

    let [core, modules, mcp] = &SUPPORTED_PROJECT_PACKAGES;
    rows.push(package_row(
        core,
        scanned,
        &Found {
            installed: deps.core_installed,
            path: deps.core_path.clone(),
            version: &deps.core_version,
            source: deps.core_source,
            incomplete: deps.core_incomplete.as_ref(),
            kind: Some(FrameworkKind::Core),
            unreferenced: deps.core_unreferenced.as_deref(),
            checkout: deps.core_checkout.as_ref(),
        },
    )?);
    rows.push(package_row(
        modules,
        scanned,
        &Found {
            installed: deps.modules_installed,
            path: deps.modules_path.clone(),
            version: &deps.modules_version,
            source: deps.modules_source,
            incomplete: deps.modules_incomplete.as_ref(),
            kind: Some(FrameworkKind::Modules),
            unreferenced: deps.modules_unreferenced.as_deref(),
            checkout: deps.modules_checkout.as_ref(),
        },
    )?);
    rows.push(package_row(
        mcp,
        scanned,
        &Found {
            installed: deps.mcp_installed,
            path: deps.mcp_path.as_deref().map(JsString::from),
            version: &deps.mcp_version,
            source: deps.mcp_source,
            incomplete: None,
            kind: None,
            unreferenced: None,
            checkout: None,
        },
    )?);
    if scanned {
        let found = deps.mcp_path.as_deref();
        rows.push(mcp_runtime_row(host, deps.mcp_installed, found));
        rows.push(mcp_trust_row(
            host,
            deps.mcp_installed,
            found,
            project,
            options.config.as_ref(),
            deps.mcp_refused.as_ref(),
        ));
    }
    rows.push(editor_binary_row(
        host,
        options.unity_editor_path.as_deref(),
    ));
    if !project.is_empty() {
        rows.push(second_machine_row(project));
    }

    let labels_with = |status: MatrixRowStatus| -> Vec<&'static str> {
        rows.iter()
            .filter(|row| row.status == status)
            .map(|row| row.label)
            .collect()
    };
    let missing = labels_with(MatrixRowStatus::Missing);
    let unsupported = labels_with(MatrixRowStatus::Unsupported);
    let unknown = labels_with(MatrixRowStatus::Unknown);
    let not_measured = labels_with(MatrixRowStatus::NotMeasured);
    let supported = rows
        .iter()
        .filter(|row| row.requirement == ProjectRequirement::Required)
        .all(|row| row.status == MatrixRowStatus::Ok);

    let ok = rows
        .iter()
        .filter(|row| row.status == MatrixRowStatus::Ok)
        .count();
    let mut parts = vec![format!(
        "Supported project matrix: {ok}/{} rows ok",
        rows.len()
    )];
    for (what, labels) in [
        ("unsupported", &unsupported),
        ("missing", &missing),
        ("not determined", &unknown),
        ("not measured", &not_measured),
    ] {
        if !labels.is_empty() {
            parts.push(format!("{what}: {}", labels.join(", ")));
        }
    }

    Ok(ProjectSupportVerdict {
        supported,
        summary: format!("{}.", parts.join("; ")),
        rows,
        missing,
        unsupported,
        unknown,
        not_measured,
    })
}

/// One `- [STATUS] label — detail` line a row.
pub fn format_project_matrix(verdict: &ProjectSupportVerdict) -> Vec<JsString> {
    verdict
        .rows
        .iter()
        .map(|row| {
            let status = if row.status == MatrixRowStatus::NotMeasured {
                "NOT MEASURED".to_owned()
            } else {
                row.status.as_str().to_ascii_uppercase()
            };
            let mut line = JsString::from(format!(
                "- [{status}] {} ({}) — ",
                row.label,
                row.requirement.as_str()
            ));
            line.push(&row.detail);
            if let Some(fix) = &row.fix
                && !fix.is_empty()
                && row.status != MatrixRowStatus::Ok
            {
                line.push_str(&format!(" Fix: {fix}"));
            }
            line
        })
        .collect()
}

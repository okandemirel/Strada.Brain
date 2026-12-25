//! The matrix itself: the Unity versions, the project layout and the Strada packages.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::super::{StradaDependencyOverrides, StradaDepsStatus, words};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StradaDepsCheckOptions {
    /// This install's root; the sibling checkouts are looked for next to it.
    pub install_root: Option<String>,
}

words!(
    /// Strada.Core or Strada.Modules.
    FrameworkKind { Core => "core", Modules => "modules" }
);

/// How a framework package is found beside this install.
pub struct FrameworkCheckoutSpec {
    pub label: &'static str,
    pub dir: &'static str,
    pub package_name: &'static str,
    pub env: &'static str,
}

impl FrameworkKind {
    pub fn checkout(self) -> FrameworkCheckoutSpec {
        match self {
            Self::Core => FrameworkCheckoutSpec {
                label: "Strada.Core",
                dir: "Strada.Core",
                package_name: "com.strada.core",
                env: "STRADA_CORE_PATH",
            },
            Self::Modules => FrameworkCheckoutSpec {
                label: "Strada.Modules",
                dir: "Strada.Modules",
                package_name: "com.strada.modules",
                env: "STRADA_MODULES_PATH",
            },
        }
    }

    /// Where the submodule goes.
    pub fn target_path(self) -> &'static str {
        match self {
            Self::Core => "Packages/Submodules/Strada.Core",
            Self::Modules => "Packages/Submodules/Strada.Modules",
        }
    }

    /// The name and reference of the `manifest.json` line.
    pub fn manifest_entry(self) -> (&'static str, &'static str) {
        match self {
            Self::Core => ("com.strada.core", "file:Submodules/Strada.Core"),
            Self::Modules => ("com.strada.modules", "file:Submodules/Strada.Modules"),
        }
    }
}

words!(
    /// How much a matrix entry matters.
    ProjectRequirement { Required => "required", Recommended => "recommended", Optional => "optional" }
);

words!(
    /// `missing` (not there) and `not-measured` (nothing looked) are different answers.
    MatrixRowStatus {
        Ok => "ok",
        Missing => "missing",
        Unsupported => "unsupported",
        Unknown => "unknown",
        NotMeasured => "not-measured",
    }
);

/// The Unity Editor versions this system is bounded to.
pub struct SupportedUnityVersions {
    /// Inclusive floor.
    pub min_inclusive: &'static str,
    /// Exclusive ceiling; `None` when none is declared.
    pub max_exclusive: Option<&'static str>,
    pub tested: &'static [&'static str],
    pub reason: &'static str,
}

/// Unity 6 only.
pub const SUPPORTED_UNITY_VERSIONS: SupportedUnityVersions = SupportedUnityVersions {
    min_inclusive: "6000.0.0f1",
    max_exclusive: None,
    tested: &["6000.3.22f1"],
    reason: "Scene/prefab writing and the editor launcher target Unity 6 serialized shapes \
             (measured against 6000.3.22f1).",
};

/// What makes a directory a Unity project this system can read.
pub const SUPPORTED_PROJECT_LAYOUT: [&str; 3] = [
    "Assets",
    "ProjectSettings/ProjectVersion.txt",
    "Packages/manifest.json",
];

/// One Strada package in the matrix.
pub struct SupportedPackageSpec {
    /// Matrix row id, and the doctor's.
    pub id: &'static str,
    /// The string the README table must carry.
    pub label: &'static str,
    pub requirement: ProjectRequirement,
    /// The version floor enforced; `None` when there is none.
    pub min_version: Option<&'static str>,
    pub tested_versions: &'static [&'static str],
    /// What the system cannot do without it.
    pub without_it: &'static str,
}

pub const SUPPORTED_PROJECT_PACKAGES: [SupportedPackageSpec; 3] = [
    SupportedPackageSpec {
        id: "strada-core",
        label: "Strada.Core",
        requirement: ProjectRequirement::Recommended,
        min_version: None,
        tested_versions: &[],
        without_it: "framework-aware guidance and Strada-shaped codegen degrade to generic C# \
                     assistance",
    },
    SupportedPackageSpec {
        id: "strada-modules",
        label: "Strada.Modules",
        requirement: ProjectRequirement::Optional,
        min_version: None,
        tested_versions: &[],
        without_it: "module-specific APIs are unavailable; everything else is unaffected",
    },
    SupportedPackageSpec {
        id: "strada-mcp",
        label: "Strada.MCP",
        requirement: ProjectRequirement::Recommended,
        min_version: None,
        tested_versions: &[],
        without_it: "the live Unity surface is gone: no console reads, no editor commands, no \
                     Unity builds and no playthrough verdict, so the play-through delivery gate \
                     cannot be met",
    },
];

/// One evaluated row.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectMatrixRow {
    pub id: &'static str,
    pub label: &'static str,
    pub requirement: ProjectRequirement,
    pub status: MatrixRowStatus,
    /// What was found, naming the path or version.
    pub detail: JsString,
    /// How to satisfy the row; `None` when there is nothing to do.
    pub fix: Option<String>,
}

/// The whole matrix, evaluated against one project on this machine.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectSupportVerdict {
    /// Every `required` row is `ok`.
    pub supported: bool,
    pub rows: Vec<ProjectMatrixRow>,
    pub missing: Vec<&'static str>,
    pub unsupported: Vec<&'static str>,
    pub unknown: Vec<&'static str>,
    pub not_measured: Vec<&'static str>,
    pub summary: String,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectSupportOptions {
    /// `config.unityProjectPath`, which may be unset.
    pub unity_project_path: Option<String>,
    pub config: Option<StradaDependencyOverrides>,
    /// An existing scan, used instead of scanning again.
    pub deps: Option<StradaDepsStatus>,
    /// Editor binary to look for.
    pub unity_editor_path: Option<String>,
}

impl ProjectMatrixRow {
    pub fn to_value(&self) -> Value {
        let mut out = Object::new();
        out.insert("id", Value::from(self.id));
        out.insert("label", Value::from(self.label));
        out.insert("requirement", Value::from(self.requirement.as_str()));
        out.insert("status", Value::from(self.status.as_str()));
        out.insert("detail", Value::from(self.detail.clone()));
        if let Some(fix) = &self.fix {
            out.insert("fix", Value::from(fix.as_str()));
        }
        Value::Object(out)
    }
}

impl ProjectSupportVerdict {
    pub fn to_value(&self) -> Value {
        let list = |items: &[&str]| Value::Array(items.iter().map(|s| Value::from(*s)).collect());
        let mut out = Object::new();
        out.insert("supported", Value::Bool(self.supported));
        let rows = self.rows.iter().map(ProjectMatrixRow::to_value).collect();
        out.insert("rows", Value::Array(rows));
        out.insert("missing", list(&self.missing));
        out.insert("unsupported", list(&self.unsupported));
        out.insert("unknown", list(&self.unknown));
        out.insert("notMeasured", list(&self.not_measured));
        out.insert("summary", Value::from(self.summary.as_str()));
        Value::Object(out)
    }
}

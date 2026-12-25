//! `intelligence/framework/framework-types.ts`.
//!
//! The open string unions of the original (`sourceOrigin`, `sourceLanguage`, `packageId`) stay
//! strings: rows of the database reach them unchecked. A version is whatever `package.json` or a
//! stored snapshot holds, so it is a JSON value.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::Value;

pub const UNATTRIBUTED_PROJECT_ID: &str = "(unattributed)";
pub const FRAMEWORK_SCHEMA_VERSION: f64 = 1.0;

/// A `Map<string, string[]>` in the order it was filled.
pub type NameMap = Vec<(JsString, Vec<JsString>)>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InterfaceInfo {
    pub name: JsString,
    pub namespace: JsString,
    pub methods: Vec<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnumInfo {
    pub name: JsString,
    pub namespace: JsString,
    pub values: Vec<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClassInfo {
    pub name: JsString,
    pub namespace: JsString,
    pub base_types: Vec<JsString>,
    pub is_abstract: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StructInfo {
    pub name: JsString,
    pub namespace: JsString,
    pub base_types: Vec<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportedFunction {
    pub name: JsString,
    pub module: JsString,
    pub signature: JsString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolInfo {
    pub name: JsString,
    pub description: JsString,
    pub input_schema_keys: Vec<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResourceInfo {
    pub name: JsString,
    pub uri: JsString,
    pub description: JsString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PromptInfo {
    pub name: JsString,
    pub description: JsString,
}

/// `FrameworkAPISnapshot`.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameworkApiSnapshot {
    pub package_id: String,
    pub package_name: JsString,
    /// `null`, or what the source said.
    pub version: Value,
    pub git_hash: Value,
    pub namespaces: Vec<JsString>,
    pub base_classes: NameMap,
    pub attributes: NameMap,
    pub interfaces: Vec<InterfaceInfo>,
    pub enums: Vec<EnumInfo>,
    pub classes: Vec<ClassInfo>,
    pub structs: Vec<StructInfo>,
    pub exported_functions: Vec<ExportedFunction>,
    pub tools: Vec<ToolInfo>,
    pub resources: Vec<ResourceInfo>,
    pub prompts: Vec<PromptInfo>,
    /// Epoch milliseconds of the `Date`.
    pub extracted_at: f64,
    pub source_path: String,
    pub source_origin: String,
    pub source_language: String,
    pub file_count: f64,
}

/// The path a package is being read from, if the project has one.
pub type SourcePathResolver = Rc<dyn Fn(&str) -> Option<String>>;

/// `FrameworkSourceBinding`: which project reads, and where it gets each package from.
#[derive(Clone)]
pub struct FrameworkSourceBinding {
    pub project_id: String,
    pub resolve: SourcePathResolver,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameworkPackageConfig {
    pub package_id: String,
    pub display_name: String,
    pub source_language: String,
    pub file_glob: String,
    pub ignore_globs: Vec<String>,
    pub repo_url: String,
    pub version_detection: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameworkSyncConfig {
    pub boot_sync: bool,
    pub watch_enabled: bool,
    pub watch_debounce_ms: f64,
    pub git_fallback_enabled: bool,
    pub git_cache_dir: String,
    pub git_cache_max_age_ms: f64,
    pub max_drift_score: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameworkSyncResult {
    pub reports: Vec<FrameworkDriftReport>,
    pub synced_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DriftIssue {
    pub severity: &'static str,
    pub category: &'static str,
    pub message: JsString,
    pub brain_value: Option<JsString>,
    pub source_value: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DriftChangeSummary {
    pub added_namespaces: Vec<JsString>,
    pub removed_namespaces: Vec<JsString>,
    pub added_classes: Vec<JsString>,
    pub removed_classes: Vec<JsString>,
    pub added_interfaces: Vec<JsString>,
    pub removed_interfaces: Vec<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameworkDriftReport {
    pub package_id: String,
    pub total_issues: usize,
    pub errors: Vec<DriftIssue>,
    pub warnings: Vec<DriftIssue>,
    pub infos: Vec<DriftIssue>,
    pub drift_score: f64,
    pub validated_at: f64,
    pub previous_version: Value,
    pub current_version: Value,
    pub changelog: DriftChangeSummary,
}

/// `FrameworkPackageMetadata`: the columns as they are read.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameworkPackageMetadata {
    pub package_id: Value,
    pub last_sync_at: Value,
    pub last_version: Value,
    pub last_git_hash: Value,
    pub last_content_hash: Value,
    pub sync_count: Value,
}

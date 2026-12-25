//! `intelligence/framework/framework-package-configs.ts`.

use sb_config::config::config_types::defaults::{
    DEFAULT_STRADA_CORE_REPO_URL, DEFAULT_STRADA_MCP_REPO_URL, DEFAULT_STRADA_MODULES_REPO_URL,
};

use super::framework_types::FrameworkPackageConfig;

fn config(
    package_id: &str,
    display_name: &str,
    source_language: &str,
    file_glob: &str,
    ignore_globs: &[&str],
    repo_url: &str,
) -> FrameworkPackageConfig {
    FrameworkPackageConfig {
        package_id: package_id.to_owned(),
        display_name: display_name.to_owned(),
        source_language: source_language.to_owned(),
        file_glob: file_glob.to_owned(),
        ignore_globs: ignore_globs.iter().map(|g| (*g).to_owned()).collect(),
        repo_url: repo_url.to_owned(),
        version_detection: "package.json".to_owned(),
    }
}

pub fn core_package_config() -> FrameworkPackageConfig {
    // Tools/ is Core's own build and benchmark tooling, not its API.
    config(
        "core",
        "Strada.Core",
        "csharp",
        "**/*.cs",
        &["**/Tests/**", "Tools/**", "**/bin/**", "**/obj/**"],
        DEFAULT_STRADA_CORE_REPO_URL,
    )
}

pub fn modules_package_config() -> FrameworkPackageConfig {
    config(
        "modules",
        "Strada.Modules",
        "csharp",
        "**/*.cs",
        &["**/Tests/**", "**/bin/**", "**/obj/**", "**/Samples/**"],
        DEFAULT_STRADA_MODULES_REPO_URL,
    )
}

pub fn mcp_package_config() -> FrameworkPackageConfig {
    config(
        "mcp",
        "Strada.MCP",
        "typescript",
        "src/**/*.ts",
        &[
            "**/node_modules/**",
            "**/dist/**",
            "**/*.test.ts",
            "**/*.spec.ts",
        ],
        DEFAULT_STRADA_MCP_REPO_URL,
    )
}

/// `FRAMEWORK_PACKAGE_CONFIGS`, in its order.
pub fn framework_package_configs() -> [FrameworkPackageConfig; 3] {
    [
        core_package_config(),
        modules_package_config(),
        mcp_package_config(),
    ]
}

/// `FRAMEWORK_PACKAGE_CONFIGS.get(packageId)`.
pub fn framework_package_config(package_id: &str) -> Option<FrameworkPackageConfig> {
    framework_package_configs()
        .into_iter()
        .find(|c| c.package_id == package_id)
}

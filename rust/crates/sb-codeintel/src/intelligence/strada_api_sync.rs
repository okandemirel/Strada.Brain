//! `intelligence/strada-api-sync.ts`: the `sync` command.
//!
//! The legacy Core path of the original goes through `strada-core-extractor.ts`; here it is the
//! C# extractor itself, whose version and git hash the legacy report never shows.

use std::future::ready;
use std::io::Write;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use sb_js::json;
use sb_js::number::number_to_string;
use sb_js::{ErrorKind, JsError};
use sb_log::{create_logger, node_fs};
use sb_rt::common::strada_home_entry::resolve_strada_home_entry;
use sb_rt::{date_now, start, yield_now};

use super::framework::framework_drift::{
    drift_report_json, format_framework_drift_report, legacy_report_json, validate_framework_drift,
};
use super::framework::framework_extractor_csharp::CSharpFrameworkExtractor;
use super::framework::framework_extractor_factory::create_extractor;
use super::framework::framework_files::{remove_dir, rename};
use super::framework::framework_package_configs::{
    core_package_config, framework_package_config, framework_package_configs,
};
use super::framework::process::exec_file_sync;
use super::strada_drift_validator::{
    format_drift_report, validate_against_brain_reference, validate_drift,
};
use crate::agents::tools::unity::meta_file_utils::cwd;

#[derive(Clone, Debug, Default)]
pub struct SyncOptions {
    pub core_path: String,
    pub dry_run: bool,
    pub apply: bool,
    pub json: bool,
    pub max_drift_score: Option<f64>,
    pub fail_on_warnings: bool,
    pub package_filter: Option<String>,
    pub sync_all: bool,
    pub git_fallback: bool,
}

/// `console.log` and `console.error`.
pub trait Console {
    fn log(&self, line: &str);
    fn error(&self, line: &str);
}

/// The process's own streams.
pub struct StdConsole;

impl Console for StdConsole {
    fn log(&self, line: &str) {
        // A stream that is gone takes nothing, as in Node.
        let _ = writeln!(std::io::stdout(), "{line}");
    }

    fn error(&self, line: &str) {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

/// What the command rejects with.
#[derive(Clone, Debug, thiserror::Error)]
pub enum SyncError {
    #[error("{0}")]
    Logger(String),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

fn env_path(name: &str) -> Option<String> {
    std::env::var_os(name)
        .map(|v| v.to_string_lossy().into_owned())
        .filter(|v| !v.is_empty())
}

fn exists(path: &str) -> bool {
    // Node asks by the namespaced name (`\\?\C:\…`), under which a name that ends in a space
    // or a dot is not another spelling of the one without.
    if cfg!(windows) && path.as_bytes().get(1) == Some(&b':') {
        return std::path::Path::new(&format!(r"\\?\{path}")).exists();
    }
    std::path::Path::new(path).exists()
}

/// Where fallback clones are cached: the folder the daemon's framework sync uses.
pub fn strada_git_cache_root() -> String {
    resolve_strada_home_entry(&["framework-cache"])
}

/// A cached clone older than this is refreshed.
const GIT_CACHE_MAX_AGE_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

fn too_high(score: f64, max: Option<f64>) -> bool {
    max.is_some_and(|max| score > max)
}

fn base_name(path: &str) -> &str {
    sb_js::path::basename(path)
}

/// Runs the command. `true` when the process is to exit with 1.
///
/// # Errors
///
/// A logger that cannot be made, or the legacy extraction's error.
pub async fn run_sync_command(
    options: SyncOptions,
    console: Rc<dyn Console>,
) -> Result<bool, SyncError> {
    let level = std::env::var_os("LOG_LEVEL")
        .map_or_else(|| "info".to_owned(), |v| v.to_string_lossy().into_owned());
    create_logger(&level, "strada-brain-sync.log").map_err(|e| SyncError::Logger(e.to_string()))?;

    if options
        .package_filter
        .as_ref()
        .is_some_and(|p| !p.is_empty())
        || options.sync_all
    {
        return start(run_multi_package_sync(options, console)).await;
    }

    // The legacy single-package Core sync.
    let core_path = sb_js::path::resolve(&[&options.core_path], cwd);
    match ready(std::fs::metadata(&core_path)).await {
        Ok(found) if !found.is_dir() => {
            console.error(&format!("Error: {core_path} is not a directory"));
            return Ok(true);
        }
        Ok(_) => {}
        Err(_) => {
            console.error(&format!("Error: {core_path} does not exist"));
            return Ok(true);
        }
    }

    console.log(&format!("Extracting API from: {}", base_name(&core_path)));
    console.log("");

    let extractor = CSharpFrameworkExtractor::new(core_path, core_package_config(), "local");
    let snapshot = start(extractor.extract()).await?;

    console.log(&format!(
        "Extracted: {} files, {} classes, {} interfaces",
        number_to_string(snapshot.file_count),
        snapshot.classes.len(),
        snapshot.interfaces.len()
    ));
    console.log(&format!("Namespaces: {}", snapshot.namespaces.len()));
    console.log("");

    let report = validate_drift(&snapshot)?;
    if options.json {
        console.log(&json::stringify_pretty(&legacy_report_json(&report), "  ")?);
    } else {
        console.log(&format_drift_report(&report)?.to_string_lossy());
    }

    if options.apply && !options.dry_run {
        console.log("");
        console.log("Auto-apply is not yet implemented.");
        console.log("Review the drift report above and manually update strada-api-reference.ts.");
    }

    // Critical drift exits with an error.
    Ok(!report.errors.is_empty()
        || too_high(report.drift_score, options.max_drift_score)
        || (options.fail_on_warnings && !report.warnings.is_empty()))
}

/// The sync of `--package` and `--all` through the framework extractors.
async fn run_multi_package_sync(
    options: SyncOptions,
    console: Rc<dyn Console>,
) -> Result<bool, SyncError> {
    let package_ids: Vec<String> = if options.sync_all {
        framework_package_configs()
            .into_iter()
            .map(|c| c.package_id)
            .collect()
    } else {
        options.package_filter.iter().cloned().collect()
    };

    let mut failed = false;
    for package_id in package_ids {
        let Some(config) = framework_package_config(&package_id) else {
            console.error(&format!("Unknown package: {package_id}"));
            failed = true;
            continue;
        };

        let mut source_path = resolve_package_path(&package_id, &options.core_path);

        if source_path.is_none() && options.git_fallback {
            console.log(&format!(
                "Local path not found for {}, trying git fallback...",
                config.display_name
            ));
            source_path = start(git_fallback_clone(
                package_id.clone(),
                config.repo_url.clone(),
                config.display_name.clone(),
                None,
                Rc::clone(&console),
            ))
            .await?;
        }

        let Some(source_path) = source_path else {
            console.log(&format!(
                "Skipping {}: no local path available",
                config.display_name
            ));
            if !options.sync_all {
                // An explicit request with no path is an error.
                console.error(&format!(
                    "Error: could not resolve path for {}",
                    config.display_name
                ));
                failed = true;
            }
            continue;
        };

        console.log(&format!(
            "Syncing {} from: {}",
            config.display_name,
            base_name(&source_path)
        ));

        match sync_one(&options, &package_id, config.clone(), source_path, &console).await {
            Ok(exceeded) => failed |= exceeded,
            Err(error) => {
                console.error(&format!(
                    "Error syncing {}: {}",
                    config.display_name, error.message
                ));
                failed = true;
            }
        }
    }
    Ok(failed)
}

/// The `try` of one package.
async fn sync_one(
    options: &SyncOptions,
    package_id: &str,
    config: super::framework::framework_types::FrameworkPackageConfig,
    source_path: String,
    console: &Rc<dyn Console>,
) -> Result<bool, JsError> {
    let extractor = start(create_extractor(source_path, config, "local".to_owned())).await;
    let snapshot = start(extractor.extract()).await?;

    console.log(&format!(
        "  Extracted: {} files, {} classes, {} interfaces",
        number_to_string(snapshot.file_count),
        snapshot.classes.len(),
        snapshot.interfaces.len()
    ));
    console.log(&format!("  Namespaces: {}", snapshot.namespaces.len()));

    // Core is checked against Brain's reference; the others are a first sync.
    let report = if package_id == "core" {
        // `await import("./strada-drift-validator.js")`.
        yield_now().await;
        validate_against_brain_reference(&snapshot)?
    } else {
        validate_framework_drift(package_id, &snapshot, None)
    };

    if options.json {
        console.log(&json::stringify_pretty(&drift_report_json(&report), "  ")?);
    } else {
        console.log(&format_framework_drift_report(&report)?.to_string_lossy());
    }
    console.log("");

    Ok(!report.errors.is_empty()
        || too_high(report.drift_score, options.max_drift_score)
        || (options.fail_on_warnings && !report.warnings.is_empty()))
}

/// The local path of a package: its environment variable, the `--core-path` option for Core,
/// then a folder beside the working directory.
fn resolve_package_path(package_id: &str, core_path_option: &str) -> Option<String> {
    let variable = match package_id {
        "core" => "STRADA_CORE_PATH",
        "modules" => "STRADA_MODULES_PATH",
        "mcp" => "STRADA_MCP_PATH",
        _ => return None,
    };
    let there = |path: &str| {
        let resolved = sb_js::path::resolve(&[path], cwd);
        exists(&resolved).then_some(resolved)
    };
    if let Some(found) = env_path(variable).and_then(|v| there(&v)) {
        return Some(found);
    }
    if package_id == "core"
        && !core_path_option.is_empty()
        && let Some(found) = there(core_path_option)
    {
        return Some(found);
    }
    let config = framework_package_config(package_id)?;
    let sibling = sb_js::path::resolve(&[&cwd(), "..", &config.display_name], cwd);
    exists(&sibling).then_some(sibling)
}

/// A git checkout of its own whose HEAD resolves.
fn is_usable_clone(dir: &str) -> bool {
    exists(&sb_js::path::join(&[dir, ".git"]))
        && exec_file_sync(
            "git",
            &["-C", dir, "rev-parse", "--verify", "--quiet", "HEAD"],
            None,
            10_000,
            true,
            &[],
        )
        .is_ok()
}

fn modified_ms(path: &str) -> Result<f64, JsError> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map(|at| {
            at.duration_since(UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
        })
        .map_err(|e| JsError {
            kind: ErrorKind::TypeError,
            message: format!("{}, stat '{path}'", node_fs::reason(&e)),
        })
}

/// A shallow clone of a package into the cache. A cached clone is reused while it is usable and
/// younger than a day; a new one replaces it only once it succeeded.
///
/// # Errors
///
/// A cache that cannot be read or a half-made clone that cannot be removed.
pub async fn git_fallback_clone(
    package_id: String,
    repo_url: String,
    display_name: String,
    cache_root: Option<String>,
    console: Rc<dyn Console>,
) -> Result<Option<String>, JsError> {
    let cache_root = cache_root.unwrap_or_else(strada_git_cache_root);
    let cache_dir = sb_js::path::join(&[&cache_root, &package_id]);
    let usable = is_usable_clone(&cache_dir);

    if usable && date_now() - modified_ms(&cache_dir)? < GIT_CACHE_MAX_AGE_MS {
        console.log(&format!("  Using cached clone: {cache_dir}"));
        return Ok(Some(cache_dir));
    }

    let clone_dir = format!(
        "{cache_dir}.clone-{}-{}",
        std::process::id(),
        number_to_string(date_now())
    );
    let attempt: Result<(), String> = async {
        ready(sb_sqlite::make_dirs(&cache_root))
            .await
            .map_err(|e| e.message().to_owned())?;

        console.log(&format!("  Cloning {display_name} (shallow)..."));
        exec_file_sync(
            "git",
            &["clone", "--depth", "1", "--", &repo_url, &clone_dir],
            None,
            60_000,
            true,
            &[("GIT_ALLOW_PROTOCOL", "https")],
        )?;

        // Only now is the old cache replaced.
        remove_dir(&cache_dir).map_err(|e| e.message)?;
        rename(&clone_dir, &cache_dir).map_err(|e| e.message)?;
        console.log(&format!("  Cloned to: {cache_dir}"));
        Ok(())
    }
    .await;

    match attempt {
        Ok(()) => Ok(Some(cache_dir)),
        Err(message) => {
            remove_dir(&clone_dir)?;
            if usable {
                console.error(&format!(
                    "  Git fallback failed for {display_name}; using the older clone at {cache_dir}: {message}"
                ));
                return Ok(Some(cache_dir));
            }
            console.error(&format!(
                "  Git fallback failed for {display_name}: {message}"
            ));
            Ok(None)
        }
    }
}

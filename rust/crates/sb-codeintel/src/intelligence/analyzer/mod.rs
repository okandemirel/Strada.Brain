//! `intelligence/strada-analyzer.ts`: what a Unity project that uses Strada.Core holds.

mod assets;
mod classifiers;
mod discovery;
mod graph;
mod report;
mod source_index;

pub use report::format_analysis;

use std::future::ready;

use sb_contracts::intelligence::strada_analyzer::{SkippedFileInfo, StradaProjectAnalysis};
use sb_js::json::Value;
use sb_js::{JsError, len16};
use sb_log::{Meta, get_logger};
use sb_rt::{date_now, start, try_all};

use crate::intelligence::csharp_deep_parser::{MAX_FILE_SIZE, get_classes, parse_deep};
use crate::intelligence::framework::framework_store::StoreError;
use crate::read::read_utf8;
use source_index::ParsedFile;

/// What an analysis throws.
#[derive(Clone, Debug, thiserror::Error)]
pub enum AnalyzerError {
    #[error("{0}")]
    Logger(String),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Clone)]
enum Assets {
    Asmdefs(Vec<sb_contracts::intelligence::strada_analyzer::AsmdefInfo>),
    Prefabs(Vec<sb_contracts::intelligence::strada_analyzer::PrefabInfo>),
    Scenes(Vec<sb_contracts::intelligence::strada_analyzer::SceneInfo>),
}

fn meta(entries: &[(&str, Value)]) -> Meta {
    let mut meta = Meta::new();
    for (key, value) in entries {
        meta.insert(*key, value.clone());
    }
    meta
}

/// `StradaAnalyzer`.
#[derive(Clone, Debug)]
pub struct StradaAnalyzer {
    project_path: String,
}

impl StradaAnalyzer {
    /// `StradaAnalyzer.formatAnalysis`.
    #[must_use]
    pub fn format_analysis(analysis: &StradaProjectAnalysis) -> String {
        report::format_analysis(analysis)
    }

    pub fn new(project_path: impl Into<String>) -> Self {
        Self {
            project_path: project_path.into(),
        }
    }

    /// Analyzes the whole project.
    ///
    /// # Errors
    ///
    /// No logger, a glob that throws, or the store behind the schema provider.
    pub async fn analyze(self) -> Result<StradaProjectAnalysis, AnalyzerError> {
        let logger = get_logger().map_err(|e| AnalyzerError::Logger(e.to_string()))?;
        let project = self.project_path;
        logger.info(
            "Starting Strada project analysis",
            Some(meta(&[("projectPath", Value::from(project.as_str()))])),
        )?;

        let cs_files = {
            let project = project.clone();
            start(async move { discovery::find(&project, "**/*.cs") }).await?
        };
        logger.info(format!("Found {} C# files", cs_files.len()), None)?;

        let mut cached = Vec::new();
        let mut events = Vec::new();
        let mut skipped_files = Vec::new();
        for file_path in &cs_files {
            let rel = discovery::relative(&project, file_path);
            let failure = match ready(read_utf8(file_path)).await {
                Ok(content) if len16(&content) > MAX_FILE_SIZE => Err(format!(
                    "file too large: {} bytes > {MAX_FILE_SIZE} (1MB) limit",
                    len16(&content)
                )),
                Ok(content) => {
                    let units: Vec<u16> = content.encode_utf16().collect();
                    parse_deep(&units, &rel)
                        .and_then(|ast| {
                            let file = ParsedFile::new(ast);
                            let class_name = get_classes(&file.ast)
                                .first()
                                .map_or_else(|| "unknown".to_owned(), |c| c.name.to_string_lossy());
                            cached.push(file);
                            graph::scan_event_usage(&content, &rel, &class_name, &mut events)
                        })
                        .map_err(|e| format!("read/parse failed: {}", e.message))
                }
                Err(e) => Err(format!("read/parse failed: {}", e.message)),
            };
            if let Err(reason) = failure {
                logger.debug(format!("Not analyzed: {file_path} \u{2014} {reason}"), None)?;
                skipped_files.push(SkippedFileInfo {
                    file_path: rel,
                    reason,
                });
            }
        }

        let modules = classifiers::find_modules(&cached);
        let systems = classifiers::find_systems(&cached)?;
        let components = classifiers::find_components(&cached);
        let services = classifiers::find_services(&cached)?;
        let mediators = classifiers::find_mediators(&cached)?;
        let controllers = classifiers::find_controllers(&cached)?;
        let dependencies = graph::build_dependency_graph(&cached, &events);

        let asmdefs = {
            let task = assets::find_asmdef_files(project.clone(), logger);
            start(async move { task.await.map(Assets::Asmdefs) })
        };
        let prefabs = {
            let task = assets::find_prefab_files(project.clone(), logger);
            start(async move { task.await.map(Assets::Prefabs) })
        };
        let scenes = {
            let task = assets::find_scene_files(project.clone(), logger);
            start(async move { task.await.map(Assets::Scenes) })
        };
        let found = try_all(vec![asmdefs, prefabs, scenes]).await?;
        let (mut asmdefs, mut prefabs, mut scenes) = (Vec::new(), Vec::new(), Vec::new());
        for part in found {
            match part {
                Assets::Asmdefs(list) => asmdefs = list,
                Assets::Prefabs(list) => prefabs = list,
                Assets::Scenes(list) => scenes = list,
            }
        }

        let result = StradaProjectAnalysis {
            cs_file_count: cs_files.len() as f64,
            analyzed_file_count: cached.len() as f64,
            modules,
            systems,
            components,
            services,
            mediators,
            controllers,
            events,
            dependencies,
            asmdefs,
            prefabs,
            scenes,
            skipped_files,
            analyzed_at: date_now(),
        };

        let count = |n: usize| Value::from(n as f64);
        logger.info(
            "Analysis complete",
            Some(meta(&[
                ("modules", count(result.modules.len())),
                ("systems", count(result.systems.len())),
                ("components", count(result.components.len())),
                ("services", count(result.services.len())),
                ("mediators", count(result.mediators.len())),
                ("controllers", count(result.controllers.len())),
                ("asmdefs", count(result.asmdefs.len())),
                ("prefabs", count(result.prefabs.len())),
                ("scenes", count(result.scenes.len())),
                ("filesFound", count(cs_files.len())),
                ("filesAnalyzed", count(cached.len())),
                ("filesSkipped", count(result.skipped_files.len())),
            ])),
        )?;

        Ok(result)
    }
}

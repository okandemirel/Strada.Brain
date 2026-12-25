//! `analysis.json`: `cacheAnalysis`, `getCachedAnalysis` and its loading.

use std::future::ready;

use sb_contracts::AppError;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::MemoryResult;
use sb_js::json::{self, Object, Value};
use sb_rt::common::atomic_file::{AtomicFileError, AtomicWriteOptions, write_file_atomic};
use sb_rt::start;

use super::FileMemoryManager;
use super::flush::iso;
use crate::memory::js_values::date_time;
use crate::memory::node_files;
use crate::memory::unified::agentdb_memory::analysis_json::{analysis_from_value, analysis_value};
use crate::memory::unified::memory_store::js_thrown;

/// The failure of an atomic write as the caller gets it.
pub(super) fn write_error(error: AtomicFileError) -> AppError {
    AppError {
        code: error.code().map(str::to_owned),
        ..AppError::new(error.to_string())
    }
}

const DEFAULT_ANALYSIS_MAX_AGE_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

pub(super) struct CachedAnalysis {
    /// Whatever the file holds; only a text can match a project.
    project_path: Value,
    analysis: StradaProjectAnalysis,
}

/// The analysis of a parsed `analysis.json`; an error is one the original catches.
fn read(data: &Value) -> Option<CachedAnalysis> {
    let of = |value: &Value, name: &str| value.get(name).cloned().unwrap_or(Value::Undefined);
    // `data.projectPath` of `null` throws, and so does `analyzedAt` of no object at all.
    if *data == Value::Null {
        return None;
    }
    let analysis = of(data, "analysis");
    if matches!(analysis, Value::Null | Value::Undefined) {
        return None;
    }
    let analyzed_at = date_time(&of(&analysis, "analyzedAt")).ok()?;
    let mut typed = analysis_from_value(&analysis);
    typed.analyzed_at = analyzed_at;
    Some(CachedAnalysis {
        project_path: of(data, "projectPath"),
        analysis: typed,
    })
}

impl FileMemoryManager {
    pub(super) async fn load_analysis(&self) {
        let path = node_files::join(&self.0.db_path, "analysis.json");
        let Ok(raw) = ready(node_files::read_text(&path)).await else {
            return;
        };
        if let Some(cached) = json::parse(&raw).ok().as_ref().and_then(read) {
            *self.0.cached_analysis.borrow_mut() = Some(cached);
        }
    }

    pub(super) async fn keep_analysis(
        &self,
        analysis: StradaProjectAnalysis,
        project_path: &str,
    ) -> MemoryResult<()> {
        let value = analysis_value(&analysis);
        let analyzed_at = analysis.analyzed_at;
        *self.0.cached_analysis.borrow_mut() = Some(CachedAnalysis {
            project_path: project_path.into(),
            analysis,
        });

        let mut stored = match &value {
            Value::Object(members) => members.clone(),
            _ => Object::new(),
        };
        stored.insert("analyzedAt", iso(analyzed_at)?.as_str());
        let mut persisted = Object::new();
        persisted.insert("projectPath", project_path);
        persisted.insert("analysis", Value::Object(stored));
        let text = json::stringify_pretty(&Value::Object(persisted), "  ").map_err(js_thrown)?;

        let path = node_files::join(&self.0.db_path, "analysis.json");
        start(async move {
            write_file_atomic(&path, text.as_bytes(), AtomicWriteOptions::default())
                .await
                .map_err(write_error)
        })
        .await
    }

    pub(super) fn cached(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Option<StradaProjectAnalysis> {
        let max_age_ms = max_age_ms.unwrap_or(DEFAULT_ANALYSIS_MAX_AGE_MS);
        let cached = self.0.cached_analysis.borrow();
        let cached = cached.as_ref()?;
        if cached.project_path != Value::from(project_path) {
            return None;
        }
        let age = sb_rt::date_now() - cached.analysis.analyzed_at;
        // An age that is no number is not over the limit.
        if age > max_age_ms {
            return None;
        }
        Some(cached.analysis.clone())
    }
}

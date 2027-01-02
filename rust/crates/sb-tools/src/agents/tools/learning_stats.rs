//! `agents/tools/learning-stats.ts`: the health of the learning pipeline, read only.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::{ITool, null_input_error};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_fixed};
use sb_learning::learning::storage::learning_storage::{LearningStats, LearningStorage};
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::{MetricsAggregation, MetricsFilter};

use super::introspection_helpers::{build_section, check_tool_rate_limit, unavailable_section};
use super::js::{self, ok, schema};

/// What the tool reads of a `LearningStorage`.
pub trait LearningStatsSource {
    fn get_stats(&self) -> Result<LearningStats, AppError>;
}

impl LearningStatsSource for LearningStorage {
    fn get_stats(&self) -> Result<LearningStats, AppError> {
        Ok(LearningStorage::get_stats(self)?)
    }
}

/// What the tool reads of a `MetricsStorage`: `getAggregation({})`.
pub trait AggregationSource {
    fn get_aggregation(&self) -> Result<MetricsAggregation, AppError>;
}

impl AggregationSource for MetricsStorage {
    fn get_aggregation(&self) -> Result<MetricsAggregation, AppError> {
        MetricsStorage::get_aggregation(self, &MetricsFilter::default()).map_err(|error| {
            let mut thrown = AppError::new(error.to_string());
            thrown.name = error.name().to_owned();
            thrown
        })
    }
}

#[derive(Default)]
pub struct LearningStatsTool {
    learning: Option<Rc<dyn LearningStatsSource>>,
    metrics: Option<Rc<dyn AggregationSource>>,
}

impl LearningStatsTool {
    pub fn new(
        learning: Option<Rc<dyn LearningStatsSource>>,
        metrics: Option<Rc<dyn AggregationSource>>,
    ) -> Self {
        LearningStatsTool { learning, metrics }
    }

    fn format_instincts(&self) -> String {
        let Some(learning) = &self.learning else {
            return unavailable_section("Instincts", "LearningStorage not initialized");
        };
        let Ok(stats) = learning.get_stats() else {
            return unavailable_section("Instincts", "error reading learning storage");
        };
        let n = number_to_string;
        build_section(
            "Instincts",
            &[
                format!("**Total instincts:** {}", n(stats.instinct_count)),
                format!("**Active instincts:** {}", n(stats.active_instinct_count)),
                format!(
                    "**Runtime artifacts:** {} ({} active)",
                    n(stats.runtime_artifact_count),
                    n(stats.active_runtime_artifact_count)
                ),
                format!("**Trajectories:** {}", n(stats.trajectory_count)),
                format!("**Error patterns:** {}", n(stats.error_pattern_count)),
                format!(
                    "**Observations:** {} ({} unprocessed)",
                    n(stats.observation_count),
                    n(stats.unprocessed_observation_count)
                ),
            ],
        )
    }

    fn format_metrics(&self) -> String {
        let Some(metrics) = &self.metrics else {
            return unavailable_section("Task Metrics", "MetricsStorage not initialized");
        };
        let failed = || unavailable_section("Task Metrics", "error reading metrics storage");
        let Ok(agg) = metrics.get_aggregation() else {
            return failed();
        };
        let Ok(completion) = to_fixed(agg.completion_rate * 100.0, 1) else {
            return failed();
        };
        let n = number_to_string;
        build_section(
            "Task Metrics",
            &[
                format!("**Total tasks:** {}", n(agg.total_tasks)),
                format!(
                    "**Success rate:** {completion}% ({}/{})",
                    n(agg.success_count),
                    n(agg.total_tasks)
                ),
                format!(
                    "**Failures:** {} | **Partial:** {}",
                    n(agg.failure_count),
                    n(agg.partial_count)
                ),
                format!("**Avg iterations:** {}", n(agg.avg_iterations)),
                format!("**Avg tool calls:** {}", n(agg.avg_tool_calls)),
                format!(
                    "**Instinct reuse:** {}% of tasks guided by instincts",
                    n(agg.instinct_reuse_pct)
                ),
            ],
        )
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for LearningStatsTool {
    fn name(&self) -> String {
        "learning_stats".to_owned()
    }

    fn description(&self) -> String {
        "Get statistics about your learning pipeline: instinct counts, active patterns, runtime self-improvement artifacts, trajectory history, task completion rates, and confidence distribution. Use this to report on your learning health.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"section":{"type":"string","enum":["instincts","metrics","all"],"description":"Which section to return. Defaults to all. 'instincts' for pattern data, 'metrics' for task data."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if let Some(limited) = check_tool_rate_limit("learning_stats") {
            return Ok(limited);
        }

        let section = match js::member(&input, "section") {
            Some(Value::String(s)) => ["instincts", "metrics", "all"]
                .into_iter()
                .find(|valid| *s == *valid)
                .unwrap_or("all"),
            _ => "all",
        };
        let mut sections: Vec<String> = Vec::new();

        if section == "instincts" || section == "all" {
            sections.push(self.format_instincts());
        }

        if section == "metrics" || section == "all" {
            sections.push(self.format_metrics());
        }

        Ok(ok(sections.join("\n\n").as_str()))
    }
}

impl ITool for LearningStatsTool {
    /// The call is counted before the input is read.
    fn execute_raw(
        &self,
        input: &Value,
        _context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        matches!(input, Value::Null).then(|| {
            Box::pin(async {
                check_tool_rate_limit("learning_stats").ok_or_else(|| null_input_error("section"))
            }) as LocalFuture<'_, _>
        })
    }
}

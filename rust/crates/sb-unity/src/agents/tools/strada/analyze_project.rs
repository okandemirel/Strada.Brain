//! `analyze-project.ts`.

use std::rc::Rc;

use async_trait::async_trait;
use sb_codeintel::intelligence::analyzer::StradaAnalyzer;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::memory::manager::IMemoryManager;
use sb_js::json::Object;
use sb_rt::start;

use super::input::{failed, schema, succeeded};

/// `strada_analyze_project`.
#[derive(Clone, Default)]
pub struct AnalyzeProjectTool {
    memory_manager: Option<Rc<dyn IMemoryManager>>,
}

impl AnalyzeProjectTool {
    #[must_use]
    pub fn new(memory_manager: Option<Rc<dyn IMemoryManager>>) -> Self {
        AnalyzeProjectTool { memory_manager }
    }

    async fn analyzed(&self, project: String) -> Option<String> {
        let analyzer = StradaAnalyzer::new(project.clone());
        let analysis = start(analyzer.analyze()).await.ok()?;
        let formatted = StradaAnalyzer::format_analysis(&analysis);
        // Cache analysis in memory for future context injection.
        if let Some(memory) = self.memory_manager.clone() {
            // Only a rejection counts: a failed result is not looked at.
            start(async move {
                memory
                    .cache_analysis(analysis, &project, None)
                    .await
                    .map(drop)
            })
            .await
            .ok()?;
        }
        Some(formatted)
    }
}

#[async_trait(?Send)]
impl IToolBase for AnalyzeProjectTool {
    fn name(&self) -> String {
        "strada_analyze_project".to_owned()
    }

    fn description(&self) -> String {
        include_str!("texts/analyze.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(include_str!("texts/analyze.schema.json"))
    }

    async fn execute(
        &self,
        _input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(match self.analyzed(context.project_path).await {
            Some(formatted) => succeeded(formatted.as_str()),
            None => failed("Error: could not analyze project"),
        })
    }
}

impl ITool for AnalyzeProjectTool {}

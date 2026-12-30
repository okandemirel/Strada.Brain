//! The orchestrator's fields the context builder reads, and what it asks of each.

use std::cell::RefCell;
use std::collections::HashMap;

use hashlink::LinkedHashMap;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::rag::traits::IRAGPipeline;
use sb_contracts::skills::types::SkillEntry;
use sb_js::JsString;
use sb_learning::agents::trajectory_replay_retriever::{
    InsightsParams, TaskRunReplayContextResult, TrajectoryReplayInsightResult,
    TrajectoryReplayRetriever,
};
use sb_learning::learning::runtime_artifact_manager::{
    MatchForTaskParams, RuntimeArtifactManager, RuntimeArtifactMatches,
};
use sb_memory::memory::unified::task_execution_store::{TaskExecutionMemory, TaskExecutionStore};
use sb_security::security::dm_policy::DMPolicy;

use super::context::artifact_ledger::ArtifactLedger;
use crate::agents::soul::SoulLoader;
use crate::error::PromptError;

pub trait TaskExecutionReader {
    fn get_memory(&self, scope_key: &str) -> Result<Option<TaskExecutionMemory>, PromptError>;
}

impl TaskExecutionReader for TaskExecutionStore {
    fn get_memory(&self, scope_key: &str) -> Result<Option<TaskExecutionMemory>, PromptError> {
        TaskExecutionStore::get_memory(self, scope_key)
            .map_err(|e| PromptError::Thrown(e.to_string()))
    }
}

pub trait TrajectoryInsights {
    fn get_insights_for_task(
        &self,
        params: &InsightsParams,
    ) -> Result<TrajectoryReplayInsightResult, PromptError>;

    fn get_replay_context_for_task_run(
        &self,
        task_run_id: &str,
        chat_id: &str,
    ) -> Result<TaskRunReplayContextResult, PromptError>;
}

impl TrajectoryInsights for TrajectoryReplayRetriever {
    fn get_insights_for_task(
        &self,
        params: &InsightsParams,
    ) -> Result<TrajectoryReplayInsightResult, PromptError> {
        TrajectoryReplayRetriever::get_insights_for_task(self, params)
            .map_err(|e| PromptError::Thrown(e.to_string()))
    }

    fn get_replay_context_for_task_run(
        &self,
        task_run_id: &str,
        chat_id: &str,
    ) -> Result<TaskRunReplayContextResult, PromptError> {
        TrajectoryReplayRetriever::get_replay_context_for_task_run(self, task_run_id, Some(chat_id))
            .map_err(|e| PromptError::Thrown(e.to_string()))
    }
}

pub trait RuntimeArtifactMatcher {
    fn match_for_task(
        &self,
        params: &MatchForTaskParams,
    ) -> Result<RuntimeArtifactMatches, PromptError>;
}

impl RuntimeArtifactMatcher for RuntimeArtifactManager {
    fn match_for_task(
        &self,
        params: &MatchForTaskParams,
    ) -> Result<RuntimeArtifactMatches, PromptError> {
        RuntimeArtifactManager::match_for_task(self, params)
            .map_err(|e| PromptError::Thrown(e.to_string()))
    }
}

pub trait AutonomyGate {
    fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool;
}

impl AutonomyGate for DMPolicy {
    fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool {
        DMPolicy::is_autonomous_active(self, chat_id, user_id)
    }
}

pub trait SoulContent {
    fn get_content(&self, channel_type: Option<&str>) -> String;
}

impl SoulContent for SoulLoader {
    fn get_content(&self, channel_type: Option<&str>) -> String {
        SoulLoader::get_content(self, channel_type)
    }
}

/// What is known of a tool beside its definition.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ToolContextMetadata {
    pub read_only: Option<bool>,
    pub control_plane_only: Option<bool>,
    pub requires_bridge: Option<bool>,
    pub available: Option<bool>,
}

/// The run the prompt is built in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskExecutionContext {
    pub chat_id: String,
    pub task_run_id: Option<String>,
}

pub type TaskClassifierFn = Box<dyn Fn(&JsString) -> Result<TaskClassification, PromptError>>;

/// The names of the run's tool list for a task.
pub type ToolNamesFn = Box<dyn Fn(&TaskClassification) -> Vec<String>>;

pub struct ContextBuilderDeps {
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub task_execution_store: Option<Rc<dyn TaskExecutionReader>>,
    pub soul_loader: Option<Rc<dyn SoulContent>>,
    pub dm_policy: Option<Rc<dyn AutonomyGate>>,
    /// The holder's own map, read where the section is written: after the memory layers.
    pub active_goal_trees: Rc<RefCell<LinkedHashMap<String, GoalTree>>>,
    pub project_path: String,
    pub default_language: String,
    pub system_prompt: JsString,
    /// `taskClassifier.classify`.
    pub task_classifier: TaskClassifierFn,
    pub tool_metadata_by_name: HashMap<String, ToolContextMetadata>,
    /// The names of the tool definitions.
    pub tool_definitions: Vec<String>,
    pub runtime_artifact_manager: Option<Rc<dyn RuntimeArtifactMatcher>>,
    pub trajectory_replay_retriever: Option<Rc<dyn TrajectoryInsights>>,
    pub get_task_execution_context: Option<Box<dyn Fn() -> Option<TaskExecutionContext>>>,
    pub runtime_artifact_matches: Option<Rc<RefCell<ArtifactLedger>>>,
    /// The names of the run's tool list: the same in every phase and role.
    pub build_worker_tool_definitions: Option<ToolNamesFn>,
    /// Active skill entries with their optional knowledge body.
    pub skill_entries: Option<Vec<SkillEntry>>,
}

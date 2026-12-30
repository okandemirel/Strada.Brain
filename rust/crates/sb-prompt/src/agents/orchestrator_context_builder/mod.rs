//! `agents/orchestrator-context-builder.ts`: the context layers of the system prompt and the
//! prompt that is put together from them.

pub mod collaborators;
pub mod context;

pub use collaborators::{
    AutonomyGate, ContextBuilderDeps, RuntimeArtifactMatcher, SoulContent, TaskExecutionContext,
    TaskExecutionReader, ToolContextMetadata, TrajectoryInsights,
};
pub use context::artifact_ledger::{ArtifactLedger, MatchedArtifactIds, match_key};
pub use context::assembler::{
    SystemPrompt, SystemPromptParams, build_system_prompt_with_context, inject_soul_personality,
};
pub use context::layers::{
    ContextLayers, RecallIdentity, build_context_layers, build_project_world_memory_layer,
    memory_dedup_key,
};

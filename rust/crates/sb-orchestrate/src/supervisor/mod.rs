//! `supervisor/`: what turns a goal tree into nodes, runs them and judges what came back.

mod text;

pub mod capability_matcher;
pub mod node_model_choice;
pub mod node_scope;
pub mod provider_assigner;
pub mod required_evidence;
pub mod result_aggregator;
pub mod stopped_plan_summary;
pub mod supervisor_brain;
pub mod supervisor_dispatcher;
pub mod supervisor_verification;

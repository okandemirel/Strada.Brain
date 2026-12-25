//! `learning/chains/chain-validator.ts`: replays history against a new chain, and moves a
//! chain's confidence with each run of it.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::core::event_bus::{ChainExecutionEvent, ChainValidatedEvent, LearningEvent};
use sb_contracts::learning::chains::chain_types::{RollbackFinalState, is_contiguous_subsequence};
use sb_contracts::learning::types::{
    CONFIDENCE_THRESHOLDS, Instinct, InstinctStatus, InstinctType, Trajectory,
};
use sb_js::JsString;
use sb_rt::Emit;

use super::storage::ChainStorage;
use crate::host::date_now;
use crate::learning::scoring::confidence_scorer::ConfidenceScorer;
use crate::learning::storage::learning_storage::{InstinctFilter, TrajectoryQuery};

/// What the validator asks of the confidence scorer.
pub trait UpdateConfidence {
    fn update_confidence(&self, instinct: &Instinct, success: bool) -> Result<Instinct, AppError>;
}

impl UpdateConfidence for ConfidenceScorer {
    fn update_confidence(&self, instinct: &Instinct, success: bool) -> Result<Instinct, AppError> {
        Ok(ConfidenceScorer::update_confidence(
            self, instinct, success, None,
        ))
    }
}

/// What `ChainManager` asks of the validator.
pub trait ValidatePostSynthesis {
    fn validate_post_synthesis(
        &self,
        chain_name: &JsString,
        tool_sequence: &[JsString],
        instinct_id: &str,
    ) -> Result<(), AppError>;
}

pub type UpdateInstinctStatus = Rc<dyn Fn(&Instinct) -> Result<(), AppError>>;
pub type OnChainDeprecated = Rc<dyn Fn(&JsString) -> Result<(), AppError>>;

pub struct ChainValidatorDeps {
    pub storage: Rc<dyn ChainStorage>,
    pub confidence_scorer: Rc<dyn UpdateConfidence>,
    pub event_bus: Rc<dyn Emit<LearningEvent>>,
    pub update_instinct_status: UpdateInstinctStatus,
    pub on_chain_deprecated: OnChainDeprecated,
    pub max_age_days: f64,
}

pub struct ChainValidator {
    deps: ChainValidatorDeps,
}

fn chain_filter() -> InstinctFilter {
    InstinctFilter {
        r#type: Some(InstinctType::ToolChain),
        ..InstinctFilter::default()
    }
}

impl ChainValidator {
    pub fn new(deps: ChainValidatorDeps) -> Self {
        Self { deps }
    }

    /// Replays the matching trajectories and updates the instinct's confidence with each.
    pub fn validate_post_synthesis(
        &self,
        chain_name: &JsString,
        tool_sequence: &[JsString],
        instinct_id: &str,
    ) -> Result<(), AppError> {
        let deps = &self.deps;
        let instincts = deps.storage.get_instincts(&chain_filter())?;
        let Some(instinct) = instincts.into_iter().find(|i| i.id == instinct_id) else {
            return Ok(());
        };

        let since = date_now() - deps.max_age_days * 86_400_000.0;
        let trajectories = deps.storage.get_trajectories(&TrajectoryQuery {
            since: Some(since),
            limit: Some(100.0),
        })?;
        let matching: Vec<&Trajectory> = trajectories
            .iter()
            .filter(|t| is_contiguous_subsequence(tool_sequence, &step_tools(t)))
            .collect();
        if matching.is_empty() {
            self.emit_validated(chain_name, 0.0, instinct.confidence, false);
            return Ok(());
        }

        let mut current = instinct;
        for trajectory in &matching {
            let success = is_sequence_successful(trajectory, tool_sequence);
            current = deps
                .confidence_scorer
                .update_confidence(&current, success)?;
            deps.storage.update_instinct(&current)?;
        }

        let deprecated = current.confidence < CONFIDENCE_THRESHOLDS::DEPRECATED;
        if deprecated {
            (deps.on_chain_deprecated)(chain_name)?;
        }
        self.emit_validated(
            chain_name,
            matching.len() as f64,
            current.confidence,
            deprecated,
        );
        Ok(())
    }

    fn emit_validated(
        &self,
        chain_name: &JsString,
        validation_count: f64,
        resulting_confidence: f64,
        deprecated: bool,
    ) {
        self.deps
            .event_bus
            .emit(&LearningEvent::ChainValidated(ChainValidatedEvent {
                chain_name: chain_name.to_string_lossy(),
                validation_count,
                resulting_confidence,
                deprecated,
                timestamp: date_now(),
            }));
    }

    /// Moves the chain's confidence with one run of it. A rollback costs twice a failure, and
    /// one that failed or was partial three times. Permanent and deprecated chains are left.
    pub fn handle_chain_executed(&self, event: &ChainExecutionEvent) -> Result<(), AppError> {
        let deps = &self.deps;
        let instincts = deps.storage.get_instincts(&chain_filter())?;
        let name = JsString::from(event.chain_name.as_str());
        let Some(instinct) = instincts.into_iter().find(|i| i.name == name) else {
            return Ok(());
        };
        if matches!(
            instinct.status,
            InstinctStatus::Permanent | InstinctStatus::Deprecated
        ) {
            return Ok(());
        }

        let scorer = &deps.confidence_scorer;
        let mut current = scorer.update_confidence(&instinct, event.success)?;
        if let Some(report) = &event.rollback_report {
            current = scorer.update_confidence(&current, false)?;
            if matches!(
                report.final_state,
                RollbackFinalState::RollbackFailed | RollbackFinalState::PartiallyRolledBack
            ) {
                current = scorer.update_confidence(&current, false)?;
            }
        }

        deps.storage.update_instinct(&current)?;
        (deps.update_instinct_status)(&current)?;

        // Read again: the lifecycle update may have deprecated it.
        let re_read = deps.storage.get_instinct(&current.id)?;
        if re_read.is_some_and(|i| i.status == InstinctStatus::Deprecated) {
            (deps.on_chain_deprecated)(&name)?;
        }
        Ok(())
    }
}

impl ValidatePostSynthesis for ChainValidator {
    fn validate_post_synthesis(
        &self,
        chain_name: &JsString,
        tool_sequence: &[JsString],
        instinct_id: &str,
    ) -> Result<(), AppError> {
        ChainValidator::validate_post_synthesis(self, chain_name, tool_sequence, instinct_id)
    }
}

fn step_tools(trajectory: &Trajectory) -> Vec<JsString> {
    trajectory
        .steps
        .iter()
        .map(|s| s.tool_name.as_str().into())
        .collect()
}

/// Whether the steps of the first place the sequence appears all succeeded.
fn is_sequence_successful(trajectory: &Trajectory, tool_sequence: &[JsString]) -> bool {
    let tools = step_tools(trajectory);
    let Some(last) = tools.len().checked_sub(tool_sequence.len()) else {
        return false;
    };
    let Some(start) =
        (0..=last).find(|&i| tools.get(i..).is_some_and(|t| t.starts_with(tool_sequence)))
    else {
        return false;
    };
    trajectory
        .steps
        .iter()
        .skip(start)
        .take(tool_sequence.len())
        .all(|step| step.result.kind() == Some("success"))
}

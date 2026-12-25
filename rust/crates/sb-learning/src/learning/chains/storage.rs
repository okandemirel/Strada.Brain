//! What the chain modules ask of `LearningStorage`.

use sb_contracts::AppError;
use sb_contracts::learning::types::{Instinct, Trajectory};

use crate::learning::storage::learning_storage::{
    InstinctFilter, LearningStorage, TrajectoryQuery,
};

pub trait ChainStorage {
    fn get_instincts(&self, filter: &InstinctFilter) -> Result<Vec<Instinct>, AppError>;
    fn get_instinct(&self, id: &str) -> Result<Option<Instinct>, AppError>;
    fn create_instinct(&self, instinct: &Instinct) -> Result<(), AppError>;
    fn update_instinct(&self, instinct: &Instinct) -> Result<(), AppError>;
    fn get_trajectories(&self, query: &TrajectoryQuery) -> Result<Vec<Trajectory>, AppError>;
}

impl ChainStorage for LearningStorage {
    fn get_instincts(&self, filter: &InstinctFilter) -> Result<Vec<Instinct>, AppError> {
        Ok(self.get_instincts(filter)?)
    }

    fn get_instinct(&self, id: &str) -> Result<Option<Instinct>, AppError> {
        Ok(self.get_instinct(id)?)
    }

    fn create_instinct(&self, instinct: &Instinct) -> Result<(), AppError> {
        Ok(self.create_instinct(instinct, None)?)
    }

    fn update_instinct(&self, instinct: &Instinct) -> Result<(), AppError> {
        Ok(self.update_instinct(instinct)?)
    }

    fn get_trajectories(&self, query: &TrajectoryQuery) -> Result<Vec<Trajectory>, AppError> {
        Ok(self.get_trajectories(query)?)
    }
}

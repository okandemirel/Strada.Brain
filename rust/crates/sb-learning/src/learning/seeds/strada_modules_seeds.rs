//! `learning/seeds/strada-modules-seeds.ts`.

use super::seed_utils::{SeedInstinct, convention, seed_instincts};
use crate::learning::storage::learning_storage::{LearningStorage, LearningStorageError};

/// The foundational Strada.Modules conventions.
pub const STRADA_MODULES_SEEDS: &[SeedInstinct] = &[
    convention(
        "strada_modules_registration",
        "Register Strada.Modules features via ModuleConfig.Configure(), not manual wiring",
        0.6,
    ),
    convention(
        "strada_modules_dependency_order",
        "Declare module dependencies explicitly to ensure correct initialization order",
        0.6,
    ),
    convention(
        "strada_modules_isolation",
        "Keep modules self-contained; cross-module communication via EventBus, not direct references",
        0.6,
    ),
];

/// Seeds them. The original is `async` and awaits nothing: the work is done at the call.
pub fn seed_modules_conventions(storage: &LearningStorage) -> Result<(), LearningStorageError> {
    seed_instincts(storage, STRADA_MODULES_SEEDS, "strada-modules")
}

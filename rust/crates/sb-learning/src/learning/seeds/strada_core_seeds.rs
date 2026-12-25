//! `learning/seeds/strada-core-seeds.ts`.

use super::seed_utils::{SeedInstinct, convention, seed};
use crate::learning::storage::learning_storage::{LearningStorage, LearningStorageError};

/// The foundational Strada.Core conventions.
pub const STRADA_SEEDS: &[SeedInstinct] = &[
    convention(
        "dependency_injection",
        "Use Strada.Core DI container, not Zenject/VContainer",
        0.65,
    ),
    convention(
        "mediator_pattern",
        "Use Strada.Core EventBus signals (RegisterSignalHandler/Send) and queries (RegisterQueryHandler/Query) for in-process requests, and EntityMediator to bind ECS entities to views, not a MediatR-style library",
        0.65,
    ),
    convention(
        "async_pattern",
        "Use ValueTask with a CancellationToken for async operations, as Strada.Core's EventBus does (SendAsync, QueryAsync), not UniTask",
        0.65,
    ),
    convention(
        "event_system",
        "Use Strada.Core EventBus for decoupled communication",
        0.65,
    ),
    convention(
        "object_pooling",
        "Use Strada.Core ObjectPool for frequently instantiated objects",
        0.65,
    ),
];

/// Seeds them. The original is `async` and awaits nothing: the work is done at the call.
pub fn seed_strada_conventions(storage: &LearningStorage) -> Result<(), LearningStorageError> {
    seed(storage, STRADA_SEEDS, "strada-core", true)
}

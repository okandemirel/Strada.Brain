//! `learning/runtime-artifact-manager.ts`: guidance made from instincts, tried in shadow,
//! promoted, retired and matched to tasks.

mod artifact;

pub use crate::learning::project_scope::{create_project_scope_fingerprint, project_scope_matches};
pub use artifact::activity::RecentArtifactsOptions;
pub use artifact::lifecycle::{RuntimeArtifactEvaluationInput, Verdict};
pub use artifact::matcher::{MatchForTaskParams, RuntimeArtifactMatches};
pub use artifact::materializer::Materialized;
pub use artifact::ownership::{
    Ownership, runtime_artifact_ownership_of, runtime_artifact_visible_to,
};

use crate::learning::storage::learning_storage::LearningStorage;
use artifact::activity::ActivityLog;
use artifact::repository::ArtifactRepository;

/// `RuntimeArtifactManager`.
pub struct RuntimeArtifactManager {
    repository: ArtifactRepository,
    activity: ActivityLog,
}

impl RuntimeArtifactManager {
    pub fn new(storage: LearningStorage) -> Self {
        RuntimeArtifactManager {
            repository: ArtifactRepository::new(storage),
            activity: ActivityLog::default(),
        }
    }
}

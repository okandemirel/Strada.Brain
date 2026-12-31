//! The manager's reads and writes of learning storage.

use sb_contracts::learning::types::{RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactState};
use sb_js::json::Object;

use crate::learning::storage::learning_storage::{
    ArtifactFilter, ArtifactVisibility, LearningStorage, LearningStorageError,
};

type Result<T> = std::result::Result<T, LearningStorageError>;

pub(in super::super) struct ArtifactRepository {
    storage: LearningStorage,
}

impl ArtifactRepository {
    pub(in super::super) fn new(storage: LearningStorage) -> Self {
        ArtifactRepository { storage }
    }

    pub(in super::super) fn shared(&self) -> Self {
        ArtifactRepository {
            storage: self.storage.clone(),
        }
    }

    pub(super) fn get(&self, id: &str) -> Result<Option<RuntimeArtifact>> {
        self.storage.get_runtime_artifact(id)
    }

    pub(super) fn by_source_instinct(
        &self,
        instinct_id: &str,
        kind: &RuntimeArtifactKind,
        states: [RuntimeArtifactState; 2],
    ) -> Result<Option<RuntimeArtifact>> {
        self.storage
            .get_runtime_artifact_by_source_instinct(instinct_id, Some(kind), Some(&states))
    }

    /// The live artifacts a user may be shown.
    pub(super) fn candidates(&self, user_id: Option<String>) -> Result<Vec<RuntimeArtifact>> {
        self.storage.get_runtime_artifacts(&ArtifactFilter {
            states: Some(vec![
                RuntimeArtifactState::Shadow,
                RuntimeArtifactState::Active,
            ]),
            limit: Some(64.0),
            visibility: Some(ArtifactVisibility { user_id }),
            ..Default::default()
        })
    }

    pub(super) fn save(&self, artifact: &RuntimeArtifact) -> Result<()> {
        self.storage.upsert_runtime_artifact(artifact)
    }

    pub(super) fn evidence_counts(&self, instinct_ids: &[String]) -> Result<Object> {
        self.storage.instinct_evidence_counts(instinct_ids)
    }
}

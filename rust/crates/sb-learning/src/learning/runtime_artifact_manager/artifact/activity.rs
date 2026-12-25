//! The artifacts each identity's runs used last, in memory and bounded.

use std::cell::RefCell;
use std::collections::HashSet;

use sb_contracts::learning::types::{RuntimeArtifact, RuntimeArtifactState};

use super::super::RuntimeArtifactManager;
use super::ownership::runtime_artifact_visible_to;
use crate::learning::storage::learning_storage::LearningStorageError;
use crate::text::slice_end;

/// The most identities tracked; the least recently used goes.
const MAX_TRACKED_IDENTITIES: usize = 256;
const MAX_HISTORY: usize = 32;

#[derive(Default)]
pub(in super::super) struct ActivityLog {
    /// Least recently used first; each identity's artifact ids, newest first.
    identities: RefCell<Vec<(String, Vec<String>)>>,
}

impl ActivityLog {
    pub(super) fn record(&self, identity: &str, artifact_id: &str) {
        let mut identities = self.identities.borrow_mut();
        let mut history = match identities.iter().position(|(key, _)| key == identity) {
            Some(at) => identities.remove(at).1,
            None => Vec::new(),
        };
        history.retain(|held| held != artifact_id);
        history.insert(0, artifact_id.to_owned());
        history.truncate(MAX_HISTORY);
        identities.push((identity.to_owned(), history));
        while identities.len() > MAX_TRACKED_IDENTITIES {
            identities.remove(0);
        }
    }

    fn of(&self, identity: &str) -> Vec<String> {
        self.identities
            .borrow()
            .iter()
            .find(|(key, _)| key == identity)
            .map(|(_, history)| history.clone())
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default)]
pub struct RecentArtifactsOptions {
    pub states: Option<Vec<RuntimeArtifactState>>,
    /// Default 12.
    pub limit: Option<f64>,
}

impl RuntimeArtifactManager {
    pub fn get_recent_artifacts_for_identity(
        &self,
        identity_key: &str,
        options: &RecentArtifactsOptions,
    ) -> Result<Vec<RuntimeArtifact>, LearningStorageError> {
        let identity = sb_js::trim(identity_key);
        if identity.is_empty() {
            return Ok(Vec::new());
        }
        let mut seen = HashSet::new();
        let mut ids = self.activity.of(identity);
        ids.retain(|id| seen.insert(id.clone()));
        ids.truncate(slice_end(options.limit.unwrap_or(12.0), ids.len()));

        let mut artifacts = Vec::new();
        for id in ids {
            let Some(artifact) = self.repository.get(&id)? else {
                continue;
            };
            if options
                .states
                .as_ref()
                .is_some_and(|states| !states.contains(&artifact.state))
            {
                continue;
            }
            // A private artifact is listed only for the identity that owns it.
            if runtime_artifact_visible_to(&artifact, Some(identity)) {
                artifacts.push(artifact);
            }
        }
        Ok(artifacts)
    }
}

//! Keeps the learned per-model profiles on disk (`core/bootstrap-profile-flush.ts`).

use std::rc::Rc;

use sb_contracts::core::bootstrap_disposables::BootstrapDisposables;
use sb_providers::agents::providers::dynamic_behavioral_profiles::DynamicBehavioralProfileStore;
use sb_providers::agents::providers::dynamic_profile_persistence::SqliteDynamicProfilePersistence;
use sb_rt::{Task, TimerHandle, set_interval, start};

use super::promise::resolved;

/// `profiles.flush()`.
pub trait FlushedProfiles {
    fn flush(self: Rc<Self>) -> Task<()>;
}

impl FlushedProfiles for DynamicBehavioralProfileStore {
    fn flush(self: Rc<Self>) -> Task<()> {
        start(async move { DynamicBehavioralProfileStore::flush(&self).await })
    }
}

/// `persistence.close()`.
pub trait ClosedPersistence {
    fn close(&self);
}

impl ClosedPersistence for SqliteDynamicProfilePersistence {
    fn close(&self) {
        SqliteDynamicProfilePersistence::close(self);
    }
}

/// Returns the timer so that the clean-shutdown handler can clear it too.
pub fn keep_profiles_flushed(
    profiles: Rc<dyn FlushedProfiles>,
    persistence: Option<Rc<dyn ClosedPersistence>>,
    disposables: &dyn BootstrapDisposables,
) -> TimerHandle {
    let interval = set_interval(60_000.0, {
        let profiles = profiles.clone();
        move || {
            let _ = profiles.clone().flush();
        }
    });
    interval.unref();
    disposables.push(
        "dynamicProfilesFlush",
        Box::new({
            let interval = interval.clone();
            move || {
                interval.clear();
                resolved(Ok(()))
            }
        }),
    );
    disposables.push(
        "dynamicProfiles",
        Box::new(move || {
            start(async move {
                profiles.flush().await;
                if let Some(persistence) = persistence {
                    persistence.close();
                }
                Ok(())
            })
        }),
    );
    interval
}

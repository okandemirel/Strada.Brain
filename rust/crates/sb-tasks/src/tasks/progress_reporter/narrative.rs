//! Skipping the heartbeat after a narrative. Nothing connects `on_narrative_emitted` in the
//! original (owner list, W8-18); this module and its two users are what goes with it.

use sb_rt::date_now;

use super::ProgressReporter;

impl ProgressReporter {
    /// Call when a `progress:narrative` event is emitted, to suppress the fallback heartbeat.
    pub fn on_narrative_emitted(&self) {
        self.last_narrative_at.set(date_now());
    }

    /// In phase-driven mode, whether the narrative pipeline spoke recently.
    pub(super) fn narrative_recently_active(&self) -> bool {
        let at = self.last_narrative_at.get();
        self.phase_driven() && at > 0.0 && date_now() - at < self.interaction.heartbeat_after_ms
    }
}

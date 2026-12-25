//! `agent-core/control/capability-registry.ts`: which tool substrate is live, and what happens
//! when it is not. A real success heals to `live`; a probe success only to `degraded`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_js::JsString;
use sb_rt::agent_core::control::clock::Clock;

use crate::math::{js_max, js_min};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityStatus {
    Live,
    Degraded,
    Down,
    Unknown,
}

impl CapabilityStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Degraded => "degraded",
            Self::Down => "down",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapabilityState {
    pub status: CapabilityStatus,
    /// Consecutive substrate-attributed failures.
    pub consecutive_failures: f64,
    pub last_failure_at: f64,
    /// The latest error, cut to 200 units.
    pub last_error: JsString,
    /// When a `down` or `degraded` capability is reconsidered (0 = at once).
    pub cooldown_until: f64,
    /// Down episodes, which double the cooldown.
    pub down_episodes: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapabilityRegistryConfig {
    pub degraded_threshold: f64,
    pub down_threshold: f64,
    pub degraded_cooldown_ms: f64,
    pub down_cooldown_ms: f64,
    /// Ceiling of the doubling `down` cooldown.
    pub max_cooldown_ms: f64,
}

pub const DEFAULT_CAPABILITY_CONFIG: CapabilityRegistryConfig = CapabilityRegistryConfig {
    degraded_threshold: 2.0,
    down_threshold: 5.0,
    degraded_cooldown_ms: 30_000.0,
    down_cooldown_ms: 120_000.0,
    max_cooldown_ms: 600_000.0,
};

/// Whether the bound tools are offered, and whether with a warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityAdvertisement {
    pub advertise: bool,
    pub warn: bool,
}

/// What a call gets when its substrate is not there; `kind` is `"blocked"`.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockedCapabilityResult {
    pub capability: String,
    pub feature: Option<String>,
    /// `<capability>` or `<capability>#<feature>`.
    pub needs: String,
    pub reason: JsString,
}

pub fn build_blocked(
    capability: &str,
    reason: impl Into<JsString>,
    feature: Option<&str>,
) -> BlockedCapabilityResult {
    let feature = feature.filter(|f| !f.is_empty());
    BlockedCapabilityResult {
        capability: capability.to_owned(),
        feature: feature.map(str::to_owned),
        needs: match feature {
            Some(feature) => format!("{capability}#{feature}"),
            None => capability.to_owned(),
        },
        reason: reason.into(),
    }
}

/// The wire form the model, reflection and the partial-result surface read.
pub fn format_blocked(blocked: &BlockedCapabilityResult) -> JsString {
    let mut text = JsString::from(format!("BLOCKED needs={} — ", blocked.needs));
    text.push(&blocked.reason);
    text
}

/// The only writer of capability health.
pub struct CapabilityRegistry {
    entries: RefCell<HashMap<String, CapabilityState>>,
    config: CapabilityRegistryConfig,
    clock: Rc<dyn Clock>,
}

impl CapabilityRegistry {
    pub fn new(clock: Rc<dyn Clock>, config: CapabilityRegistryConfig) -> Self {
        Self {
            entries: RefCell::default(),
            config,
            clock,
        }
    }

    fn get(&self, capability_id: &str) -> Option<CapabilityState> {
        self.entries.borrow().get(capability_id).cloned()
    }

    fn set(&self, capability_id: &str, state: CapabilityState) {
        self.entries
            .borrow_mut()
            .insert(capability_id.to_owned(), state);
    }

    /// Registers a capability; one that is registered keeps its state. `None` is `unknown`.
    pub fn register(
        &self,
        capability_id: &str,
        initial_status: impl Into<Option<CapabilityStatus>>,
    ) {
        if self.entries.borrow().contains_key(capability_id) {
            return;
        }
        self.set(
            capability_id,
            CapabilityState {
                status: initial_status.into().unwrap_or(CapabilityStatus::Unknown),
                consecutive_failures: 0.0,
                last_failure_at: 0.0,
                last_error: JsString::new(),
                cooldown_until: 0.0,
                down_episodes: 0.0,
            },
        );
    }

    /// A real successful call: fully live, the escalation forgotten.
    pub fn record_real_success(&self, capability_id: &str) {
        let last_failure_at = self.get(capability_id).map_or(0.0, |p| p.last_failure_at);
        self.set(
            capability_id,
            CapabilityState {
                status: CapabilityStatus::Live,
                consecutive_failures: 0.0,
                last_failure_at,
                last_error: JsString::new(),
                cooldown_until: 0.0,
                down_episodes: 0.0,
            },
        );
    }

    /// A probe success: `degraded`, with the down episodes kept. A live capability stays live.
    pub fn record_probe_success(&self, capability_id: &str) {
        let prev = self.get(capability_id);
        if prev
            .as_ref()
            .is_some_and(|p| p.status == CapabilityStatus::Live)
        {
            return;
        }
        let state = CapabilityState {
            status: CapabilityStatus::Degraded,
            consecutive_failures: prev
                .as_ref()
                .map_or(0.0, |p| js_max(0.0, p.consecutive_failures - 1.0)),
            last_failure_at: prev.as_ref().map_or(0.0, |p| p.last_failure_at),
            cooldown_until: 0.0,
            down_episodes: prev.as_ref().map_or(0.0, |p| p.down_episodes),
            last_error: prev.map(|p| p.last_error).unwrap_or_default(),
        };
        self.set(capability_id, state);
    }

    /// A substrate-attributed failure, which escalates by the consecutive count.
    pub fn record_failure(&self, capability_id: &str, error: &JsString) {
        let prev = self.get(capability_id);
        let failures = prev.as_ref().map_or(0.0, |p| p.consecutive_failures) + 1.0;
        let now = self.clock.now();
        let last_error = error.slice(0, Some(200));
        let episodes = prev.as_ref().map_or(0.0, |p| p.down_episodes);
        let state = if failures >= self.config.down_threshold {
            let cooldown = js_min(
                self.config.down_cooldown_ms * 2f64.powf(episodes),
                self.config.max_cooldown_ms,
            );
            CapabilityState {
                status: CapabilityStatus::Down,
                consecutive_failures: failures,
                last_failure_at: now,
                last_error,
                cooldown_until: now + cooldown,
                down_episodes: episodes + 1.0,
            }
        } else if failures >= self.config.degraded_threshold {
            CapabilityState {
                status: CapabilityStatus::Degraded,
                consecutive_failures: failures,
                last_failure_at: now,
                last_error,
                cooldown_until: now + self.config.degraded_cooldown_ms,
                down_episodes: episodes,
            }
        } else {
            // Below the threshold the status stays; the blip is only recorded.
            CapabilityState {
                status: prev
                    .as_ref()
                    .map_or(CapabilityStatus::Unknown, |p| p.status),
                consecutive_failures: failures,
                last_failure_at: now,
                last_error,
                cooldown_until: prev.map_or(0.0, |p| p.cooldown_until),
                down_episodes: episodes,
            }
        };
        self.set(capability_id, state);
    }

    /// The stored state, its cooldown not reconsidered; `None` if never registered.
    pub fn get_state(&self, capability_id: &str) -> Option<CapabilityState> {
        self.get(capability_id)
    }

    /// The status now: a `down` or `degraded` capability whose cooldown has passed is `unknown`
    /// again. A probe-healed one has no cooldown and stays `degraded`.
    pub fn effective_status(&self, capability_id: &str) -> CapabilityStatus {
        let Some(entry) = self.get(capability_id) else {
            return CapabilityStatus::Unknown;
        };
        if matches!(
            entry.status,
            CapabilityStatus::Down | CapabilityStatus::Degraded
        ) && entry.cooldown_until > 0.0
            && self.clock.now() >= entry.cooldown_until
        {
            return CapabilityStatus::Unknown;
        }
        entry.status
    }

    pub fn advertisement(&self, capability_id: &str) -> CapabilityAdvertisement {
        let (advertise, warn) = match self.effective_status(capability_id) {
            CapabilityStatus::Live => (true, false),
            CapabilityStatus::Degraded => (true, true),
            CapabilityStatus::Down | CapabilityStatus::Unknown => (false, false),
        };
        CapabilityAdvertisement { advertise, warn }
    }

    pub fn is_live(&self, capability_id: &str) -> bool {
        self.effective_status(capability_id) == CapabilityStatus::Live
    }

    /// Anything but a `down` that is still cooling may be attempted.
    pub fn can_attempt(&self, capability_id: &str) -> bool {
        self.effective_status(capability_id) != CapabilityStatus::Down
    }
}

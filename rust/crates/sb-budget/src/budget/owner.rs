//! Owner liveness: who holds a reservation, and what can be proven about them.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_contracts::AppError;
use sb_js::number::number_to_string;
use sb_log::node_process::{host_name, process_is_alive};
use sb_rt::date_now;

use super::reservations::ReservationRow;
use super::unified_budget_manager::UnifiedBudgetManager;

/// How recently a registered owner must have heartbeat to be PROVEN alive.
pub const OWNER_HEARTBEAT_TTL_MS: f64 = 5.0 * 60.0 * 1000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetProcessIdentity {
    pub pid: f64,
    pub generation: String,
    /// Whose pid this is. Absent means "this host".
    pub host: Option<String>,
}

impl BudgetProcessIdentity {
    /// One unpredictable generation per process, shared by all its managers.
    pub(super) fn of_process() -> Self {
        static GENERATION: OnceLock<String> = OnceLock::new();
        Self {
            pid: f64::from(std::process::id()),
            generation: GENERATION.get_or_init(random_uuid).clone(),
            host: Some(host_name()),
        }
    }
}

/// `crypto.randomUUID()`.
pub(super) fn random_uuid() -> String {
    let mut b = [0_u8; 16];
    // Without the system's randomness Node would not have started either.
    if let Err(error) = getrandom::fill(&mut b) {
        panic!("no random bytes for a UUID: {error}");
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let mut out = String::with_capacity(36);
    for (i, byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// A trusted generation-aware liveness probe.
pub type OwnerProbe = Rc<dyn Fn(&BudgetProcessIdentity) -> bool>;

#[derive(Clone, Default)]
pub struct BudgetProcessOptions {
    pub identity: Option<BudgetProcessIdentity>,
    pub is_owner_alive: Option<OwnerProbe>,
}

/// One row of `listBudgetOwners`.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnerRow {
    pub owner_pid: f64,
    pub owner_generation: String,
    pub heartbeat_at: f64,
    pub registered_at: Option<f64>,
    pub registered_seq: Option<f64>,
    pub owner_host: Option<String>,
}

/// What we can honestly say about the process that owns a reservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwnerVerdict {
    Alive,
    Dead,
    Unknown,
}

fn pid_is_running(pid: f64) -> bool {
    pid.fract() == 0.0 && pid > 0.0 && process_is_alive(pid)
}

/// Registry rows looked up by (host, pid); a later row with the same key replaces the earlier.
pub(super) type OwnerRegistry = HashMap<String, OwnerRow>;

/// Where the claim sits in the durable order, and its wall clock as a fallback.
struct Claim {
    seq: Option<f64>,
    at: Option<f64>,
}

fn owner_key(host: &str, pid: f64) -> String {
    format!("{host}\0{}", number_to_string(pid))
}

impl UnifiedBudgetManager {
    /// Publish "this process incarnation still holds the wallet". Best effort.
    pub fn heartbeat(&self) {
        if !self.storage.capabilities().touch_owner {
            return;
        }
        self.persist(
            || {
                let now = date_now();
                self.storage.touch_budget_owner(
                    self.identity.pid,
                    &self.identity.generation,
                    now,
                    &self.this_host(),
                )
            },
            "heartbeat",
        );
    }

    /// This process's host, which is what an absent owner host means.
    pub(super) fn this_host(&self) -> String {
        self.identity.host.clone().unwrap_or_else(host_name)
    }

    fn owner_verdict(
        &self,
        owner: &BudgetProcessIdentity,
        registry: &OwnerRegistry,
        claim: &Claim,
    ) -> OwnerVerdict {
        if owner.pid == self.identity.pid && owner.generation == self.identity.generation {
            return OwnerVerdict::Alive;
        }
        // A registry row from another machine says nothing about this owner.
        let here = self.this_host();
        let owner_host = owner.host.as_ref().unwrap_or(&here);
        // A row written before hosts were recorded belongs to "here".
        let known = registry.get(&owner_key(owner_host, owner.pid)).or_else(|| {
            (*owner_host == here)
                .then(|| registry.get(&owner_key("", owner.pid)))
                .flatten()
        });
        if let Some(known) = known {
            if known.owner_generation != owner.generation {
                // Supersession does not expire. Order decides it, the clock only where a
                // side has no place in the order.
                match (known.registered_seq, claim.seq) {
                    (Some(registered), Some(claimed)) => {
                        if registered >= claimed {
                            return OwnerVerdict::Dead;
                        }
                    }
                    _ => {
                        if known
                            .registered_at
                            .is_some_and(|at| claim.at.is_none_or(|claimed| at >= claimed))
                        {
                            return OwnerVerdict::Dead;
                        }
                    }
                }
            } else if date_now() - known.heartbeat_at <= OWNER_HEARTBEAT_TTL_MS {
                return OwnerVerdict::Alive;
            }
        }
        if *owner_host != here {
            return OwnerVerdict::Unknown;
        }
        if pid_is_running(owner.pid) {
            OwnerVerdict::Unknown
        } else {
            OwnerVerdict::Dead
        }
    }

    pub(super) fn owner_registry(&self) -> Result<OwnerRegistry, AppError> {
        let rows = if self.storage.capabilities().list_owners {
            self.storage.list_budget_owners()?
        } else {
            Vec::new()
        };
        Ok(rows
            .into_iter()
            .map(|row| {
                let host = row.owner_host.as_deref().unwrap_or("");
                (owner_key(host, row.owner_pid), row)
            })
            .collect())
    }

    /// May this process resolve someone else's liability as uncertain estimate?
    pub(super) fn is_reclaimable(&self, row: &ReservationRow, registry: &OwnerRegistry) -> bool {
        // No generation names no incarnation that could still be running.
        let Some(generation) = row.owner_generation.as_ref().filter(|g| !g.is_empty()) else {
            return true;
        };
        let owner = BudgetProcessIdentity {
            pid: row.owner_pid,
            generation: generation.clone(),
            host: row.owner_host.clone().filter(|h| !h.is_empty()),
        };
        if let Some(alive) = &self.injected_is_owner_alive {
            return !alive(&owner);
        }
        // Not `last_activity_at`: a charge does not authenticate the owner as alive.
        let claim = Claim {
            seq: row.claim_seq,
            at: Some(row.created_at).filter(|at| at.is_nan() || *at > 0.0),
        };
        self.owner_verdict(&owner, registry, &claim) == OwnerVerdict::Dead
    }
}

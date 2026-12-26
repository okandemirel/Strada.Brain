//! The two budgets that stop a fire.

use sb_budget::budget::budget_types::{BudgetSource, has_budget_limit};
use sb_budget::budget::policy::BudgetGateOptions;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_budget::daemon::budget::budget_tracker::BudgetUsage;
use sb_contracts::daemon::daemon_events::{BudgetExceededEvent, BudgetWarningEvent, DaemonEvent};
use sb_js::number::{js_min, to_fixed};

use super::HeartbeatLoop;
use crate::daemon::error::DaemonError;

/// Once warned, usage must fall this far below `warnPct` before it warns again.
const BUDGET_WARN_DEAD_BAND: f64 = 0.05;

struct BudgetWall {
    used_usd: f64,
    limit_usd: f64,
    reason: String,
}

fn dollars(usd: f64) -> String {
    to_fixed(usd, 2).unwrap_or_default()
}

/// The global window that stopped the daemon: the fuller of the limited ones. The gate counts
/// work in flight too, so recorded spend can be under the limit.
fn global_budget_wall(manager: &UnifiedBudgetManager) -> Result<BudgetWall, DaemonError> {
    let global = manager.get_snapshot()?.global;
    let windows = [("daily", &global.daily), ("monthly", &global.monthly)];
    let wall = windows
        .into_iter()
        .filter(|(_, w)| has_budget_limit(w.limit_usd))
        .reduce(|a, b| if b.1.pct > a.1.pct { b } else { a })
        .unwrap_or(("daily", &global.daily));
    let (name, wall) = wall;
    let held = if wall.used_usd < wall.limit_usd {
        ", the rest reserved by work in flight"
    } else {
        ""
    };
    Ok(BudgetWall {
        used_usd: wall.used_usd,
        limit_usd: wall.limit_usd,
        reason: format!(
            "the global {name} budget is exhausted (${} of ${}{held})",
            dollars(wall.used_usd),
            dollars(wall.limit_usd)
        ),
    })
}

fn exceeded(source: Option<&str>, used_usd: f64, limit_usd: f64, timestamp: f64) -> DaemonEvent {
    DaemonEvent::DaemonBudgetExceeded(BudgetExceededEvent {
        source: source.map(str::to_owned),
        used_usd,
        limit_usd,
        timestamp,
    })
}

impl HeartbeatLoop {
    fn announce_global_wall(&self, wall: &BudgetWall, now: f64) {
        if !self.0.state.borrow().global_budget_exceeded_emitted {
            self.emit(exceeded(
                Some("unified"),
                wall.used_usd,
                wall.limit_usd,
                now,
            ));
            self.0.state.borrow_mut().global_budget_exceeded_emitted = true;
        }
    }

    /// The unified budget's refusal to dispatch any trigger now; asked once a tick, and by
    /// every manual fire.
    pub(super) fn unified_budget_refusal(&self, now: f64) -> Result<Option<String>, DaemonError> {
        let Some(manager) = self.0.state.borrow().unified_budget_manager.clone() else {
            return Ok(None);
        };
        manager.check_and_emit_events()?;
        if manager.is_global_exceeded(BudgetGateOptions::default())? {
            let wall = global_budget_wall(&manager)?;
            self.announce_global_wall(&wall, now);
            return Ok(Some(wall.reason));
        }
        self.0.state.borrow_mut().global_budget_exceeded_emitted = false;
        if manager.is_source_exceeded(BudgetSource::Daemon, None, BudgetGateOptions::default())? {
            let used_usd = manager.get_snapshot()?.breakdown.daemon;
            let limit_usd = manager.get_config()?.sub_limits.daemon_daily_usd;
            if !self.0.state.borrow().daemon_sub_limit_exceeded_emitted {
                self.emit(exceeded(
                    Some("unified:daemon-sublimit"),
                    used_usd,
                    limit_usd,
                    now,
                ));
                self.0.state.borrow_mut().daemon_sub_limit_exceeded_emitted = true;
            }
            super::events_and_state::log_info(
                "Daemon daily sub-limit reached — triggers skipped",
                [("usedUsd", used_usd.into()), ("limitUsd", limit_usd.into())],
            );
            return Ok(Some(format!(
                "the daemon daily sub-limit is reached (${} of ${})",
                dollars(used_usd),
                dollars(limit_usd)
            )));
        }
        self.0.state.borrow_mut().daemon_sub_limit_exceeded_emitted = false;
        Ok(None)
    }

    /// The daemon budget's refusal, announced once per crossing; also warns as it nears.
    pub(super) fn daemon_budget_refusal(
        &self,
        usage: &BudgetUsage,
        now: f64,
    ) -> Result<Option<String>, DaemonError> {
        let limit_usd = usage.limit_usd.unwrap_or(0.0);
        let manager = self.0.state.borrow().unified_budget_manager.clone();
        if usage.pct >= 1.0 {
            if !self.0.state.borrow().budget_exceeded_emitted {
                self.emit(exceeded(None, usage.used_usd, limit_usd, now));
                self.0.state.borrow_mut().budget_exceeded_emitted = true;
            }
            return Ok(Some(format!(
                "the daemon budget is exhausted (${} of ${})",
                dollars(usage.used_usd),
                dollars(limit_usd)
            )));
        } else if let Some(manager) = manager.filter(|_| usage.limit_usd.is_none()) {
            // Without a daily limit of its own the daemon falls back to the unified one.
            if manager.is_global_exceeded(BudgetGateOptions::default())? {
                let wall = global_budget_wall(&manager)?;
                self.announce_global_wall(&wall, now);
                return Ok(Some(wall.reason));
            }
            self.recover_budget();
        } else {
            self.recover_budget();
        }

        // The band is halved rather than let it swallow a very low `warnPct`.
        let warn_pct = self.0.parts.config.budget.warn_pct;
        let rearm = warn_pct - js_min(BUDGET_WARN_DEAD_BAND, warn_pct / 2.0);
        if usage.pct < rearm {
            self.0.state.borrow_mut().budget_warning_emitted = false;
        }
        if usage.pct >= warn_pct && !self.0.state.borrow().budget_warning_emitted {
            self.emit(DaemonEvent::DaemonBudgetWarning(BudgetWarningEvent {
                used_usd: usage.used_usd,
                limit_usd,
                pct: usage.pct,
                timestamp: now,
            }));
            self.0.state.borrow_mut().budget_warning_emitted = true;
        }
        Ok(None)
    }

    fn recover_budget(&self) {
        let mut state = self.0.state.borrow_mut();
        if state.budget_exceeded_emitted {
            state.budget_exceeded_emitted = false;
            state.budget_warning_emitted = false;
        }
    }
}

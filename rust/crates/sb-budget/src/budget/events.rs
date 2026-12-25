//! What the manager tells the rest of the process: threshold events and config changes.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::{UnifiedBudgetExceededEvent, UnifiedBudgetWarningEvent};
use sb_rt::date_now;

use super::budget_config_store::BudgetConfigUpdate;
use super::budget_types::{UnifiedBudgetConfig, has_budget_limit};
use super::unified_budget_manager::{
    BudgetError, MONTHLY_WINDOW_MS, ROLLING_WINDOW_MS, UnifiedBudgetManager,
};

/// The events with their payloads.
#[derive(Clone, Debug, PartialEq)]
pub enum BudgetEvent {
    /// `budget:exceeded`.
    Exceeded(UnifiedBudgetExceededEvent),
    /// `budget:warning`.
    Warning(UnifiedBudgetWarningEvent),
    /// `budget:config_updated`, with the whole config.
    ConfigUpdated(UnifiedBudgetConfig),
}

pub trait BudgetEventBus {
    fn emit(&self, event: BudgetEvent) -> Result<(), AppError>;
}

/// A listener of config changes. What it throws is swallowed.
pub type BudgetConfigListener = Rc<dyn Fn(&UnifiedBudgetConfig) -> Result<(), AppError>>;

/// Takes a config listener off again.
pub type Unsubscribe<'a> = Box<dyn Fn() + 'a>;

impl UnifiedBudgetManager {
    /// Subscribe to config updates. A listener already subscribed is not added twice.
    pub fn on_config_updated(&self, listener: BudgetConfigListener) -> Unsubscribe<'_> {
        {
            let mut listeners = self.config_listeners.borrow_mut();
            if !listeners.values().any(|l| Rc::ptr_eq(l, &listener)) {
                let id = self.last_listener.get() + 1;
                self.last_listener.set(id);
                listeners.insert(id, listener.clone());
            }
        }
        Box::new(move || {
            self.config_listeners
                .borrow_mut()
                .retain(|_, l| !Rc::ptr_eq(l, &listener));
        })
    }

    pub fn update_config(&self, partial: &BudgetConfigUpdate) -> Result<(), BudgetError> {
        self.config_store.update_config(partial)?;
        self.warning_emitted.set(false);
        self.exceeded_emitted.set(false);
        let fresh = self.config_store.get_config()?;
        self.event_bus
            .emit(BudgetEvent::ConfigUpdated(fresh.clone()))?;
        // As a JavaScript Set is walked: one added meanwhile is reached, a removed one is not.
        let mut reached = 0;
        loop {
            let next = self
                .config_listeners
                .borrow()
                .iter()
                .find(|(id, _)| **id > reached)
                .map(|(id, l)| (*id, l.clone()));
            let Some((id, listener)) = next else { break };
            reached = id;
            // A listener's error must not break the update path.
            let _ = listener(&fresh);
        }
        Ok(())
    }

    pub fn get_config(&self) -> Result<UnifiedBudgetConfig, BudgetError> {
        Ok(self.config_store.get_config()?)
    }

    pub fn check_and_emit_events(&self) -> Result<(), BudgetError> {
        let config = self.config_store.get_config()?;
        // No ceiling at all: nothing to warn about. A ceiling of zero is a real ceiling.
        if !has_budget_limit(config.daily_limit_usd) && !has_budget_limit(config.monthly_limit_usd)
        {
            return Ok(());
        }
        let now = date_now();
        let (mut pct, mut used_usd, mut limit_usd) = (0.0, 0.0, 0.0);
        if has_budget_limit(config.daily_limit_usd) {
            used_usd = self.storage.sum_budget_since(now - ROLLING_WINDOW_MS)?;
            limit_usd = config.daily_limit_usd;
            pct = used_usd / limit_usd;
        }
        // Whichever window is at the higher share.
        if has_budget_limit(config.monthly_limit_usd) {
            let monthly_used = self.storage.sum_budget_since(now - MONTHLY_WINDOW_MS)?;
            let monthly_pct = monthly_used / config.monthly_limit_usd;
            if monthly_pct > pct {
                pct = monthly_pct;
                used_usd = monthly_used;
                limit_usd = config.monthly_limit_usd;
            }
        }
        if pct >= 1.0 && !self.exceeded_emitted.get() {
            self.event_bus
                .emit(BudgetEvent::Exceeded(UnifiedBudgetExceededEvent {
                    source: "global".to_owned(),
                    pct,
                    used_usd,
                    limit_usd,
                    is_global: true,
                }))?;
            self.exceeded_emitted.set(true);
        } else if pct < 1.0 && self.exceeded_emitted.get() {
            self.exceeded_emitted.set(false);
            self.warning_emitted.set(false);
        }
        // Edge-triggered per crossing: the window slides, so the share falls on its own.
        if pct < config.warn_pct {
            self.warning_emitted.set(false);
        }
        if pct >= config.warn_pct && !self.warning_emitted.get() && !self.exceeded_emitted.get() {
            self.event_bus
                .emit(BudgetEvent::Warning(UnifiedBudgetWarningEvent {
                    source: "global".to_owned(),
                    pct,
                    used_usd,
                    limit_usd,
                }))?;
            self.warning_emitted.set(true);
        }
        Ok(())
    }
}

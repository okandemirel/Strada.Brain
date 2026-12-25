//! `src/budget/budget-config-store.test.ts`. `process.env` is the lookup handed to the store.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{close_to, env_of, no_env};
use sb_budget::budget::budget_config_store::{
    BudgetConfigStorage, BudgetConfigStore, BudgetConfigUpdate, EnvLookup, SubLimitsUpdate,
};
use sb_budget::budget::budget_types::DEFAULT_BUDGET_CONFIG;
use sb_contracts::AppError;
use sb_js::json::{Object, Value};

#[derive(Default)]
struct Mock {
    sets: RefCell<Vec<(String, String)>>,
    all: RefCell<Object>,
}

impl Mock {
    fn returns(&self, key: &str, value: &str) {
        let mut all = Object::new();
        all.insert(key.to_owned(), Value::from(value));
        *self.all.borrow_mut() = all;
    }

    fn set_with(&self, key: &str, value: &str) -> bool {
        self.sets
            .borrow()
            .contains(&(key.to_owned(), value.to_owned()))
    }
}

impl BudgetConfigStorage for Mock {
    fn set_budget_config(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.sets
            .borrow_mut()
            .push((key.to_owned(), value.to_owned()));
        Ok(())
    }

    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        Ok(self.all.borrow().clone())
    }
}

fn store(env: EnvLookup) -> (Rc<Mock>, BudgetConfigStore) {
    let mock = Rc::new(Mock::default());
    let store = BudgetConfigStore::new(mock.clone(), env);
    (mock, store)
}

fn warn_pct(value: f64) -> BudgetConfigUpdate {
    BudgetConfigUpdate {
        warn_pct: Some(value),
        ..BudgetConfigUpdate::default()
    }
}

#[test]
fn returns_defaults_when_no_overrides_exist() {
    let (_, store) = store(no_env());
    let config = store.get_config().unwrap();
    assert_eq!(
        config.daily_limit_usd,
        DEFAULT_BUDGET_CONFIG.daily_limit_usd
    );
    assert_eq!(
        config.monthly_limit_usd,
        DEFAULT_BUDGET_CONFIG.monthly_limit_usd
    );
    assert_eq!(config.warn_pct, 0.8);
    assert_eq!(config.sub_limits.agent_default_usd, 5.0);
}

#[test]
fn reads_env_vars_as_fallback() {
    let (_, store) = store(env_of(&[("STRADA_BUDGET_DAILY_USD", "25")]));
    assert_eq!(store.get_config().unwrap().daily_limit_usd, 25.0);
}

#[test]
fn reads_supervisor_verification_budget_pct_as_a_percent() {
    let (_, store) = store(env_of(&[("SUPERVISOR_VERIFICATION_BUDGET_PCT", "15")]));
    close_to(
        store.get_config().unwrap().sub_limits.verification_pct,
        0.15,
        2,
    );
}

#[test]
fn portal_override_takes_priority_over_env_var() {
    let (mock, store) = store(env_of(&[("STRADA_BUDGET_DAILY_USD", "25")]));
    mock.returns("dailyLimitUsd", "50");
    assert_eq!(store.get_config().unwrap().daily_limit_usd, 50.0);
}

#[test]
fn updateconfig_persists_to_storage() {
    let (mock, store) = store(no_env());
    store
        .update_config(&BudgetConfigUpdate {
            daily_limit_usd: Some(10.0),
            ..BudgetConfigUpdate::default()
        })
        .unwrap();
    assert!(mock.set_with("dailyLimitUsd", "10"));
}

#[test]
fn validates_warnpct_range_too_high() {
    let (_, store) = store(no_env());
    assert!(store.update_config(&warn_pct(1.5)).is_err());
}

#[test]
fn validates_warnpct_range_too_low() {
    let (_, store) = store(no_env());
    assert!(store.update_config(&warn_pct(0.05)).is_err());
}

#[test]
fn invalidates_cache_after_updateconfig() {
    let (mock, store) = store(no_env());
    store.get_config().unwrap();
    mock.returns("dailyLimitUsd", "42");
    store
        .update_config(&BudgetConfigUpdate {
            monthly_limit_usd: Some(100.0),
            ..BudgetConfigUpdate::default()
        })
        .unwrap();
    assert_eq!(store.get_config().unwrap().daily_limit_usd, 42.0);
}

#[test]
fn reads_sub_limits_from_env_vars() {
    let (_, store) = store(env_of(&[("AGENT_DEFAULT_BUDGET_USD", "8")]));
    assert_eq!(
        store.get_config().unwrap().sub_limits.agent_default_usd,
        8.0
    );
}

#[test]
fn persists_sub_limit_updates() {
    let (mock, store) = store(no_env());
    store
        .update_config(&BudgetConfigUpdate {
            sub_limits: Some(SubLimitsUpdate {
                daemon_daily_usd: Some(15.0),
                ..SubLimitsUpdate::default()
            }),
            ..BudgetConfigUpdate::default()
        })
        .unwrap();
    assert!(mock.set_with("subLimits.daemonDailyUsd", "15"));
}

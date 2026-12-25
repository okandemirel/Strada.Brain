//! What the wallet holds, for reading: the snapshot, estimates and history.

use hashlink::LinkedHashMap;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_rt::date_now;

use super::budget_types::{
    BudgetBreakdown, BudgetEstimates, BudgetSnapshot, DailyHistoryEntry, GlobalUsage,
    SubLimitStatus, to_budget_usage,
};
use super::reservations::at_least_zero;
use super::unified_budget_manager::{
    BudgetError, MONTHLY_WINDOW_MS, ROLLING_WINDOW_MS, UnifiedBudgetManager,
};

fn number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => *n,
        _ => 0.0,
    }
}

/// `record[key] = (record[key] ?? 0) + amount` on a plain object, whose prototype answers for
/// the names it has.
fn add_to(record: &mut Object, key: &str, amount: f64) {
    const PROTOTYPE_FUNCTIONS: [&str; 11] = [
        "constructor",
        "__defineGetter__",
        "__defineSetter__",
        "hasOwnProperty",
        "__lookupGetter__",
        "__lookupSetter__",
        "isPrototypeOf",
        "propertyIsEnumerable",
        "toString",
        "valueOf",
        "toLocaleString",
    ];
    if key == "__proto__" {
        // Assigning a string to it changes nothing.
        return;
    }
    let text = match record.get(key) {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        None if PROTOTYPE_FUNCTIONS.contains(&key) => {
            let name = if key == "constructor" { "Object" } else { key };
            Some(format!("function {name}() {{ [native code] }}"))
        }
        _ => None,
    };
    match text {
        Some(text) => record.insert(key, format!("{text}{}", number_to_string(amount))),
        None => record.insert(key, Value::Number(number(record.get(key)) + amount)),
    };
}

impl UnifiedBudgetManager {
    pub fn get_snapshot(&self) -> Result<BudgetSnapshot, BudgetError> {
        let config = self.config_store.get_config()?;
        let now = date_now();
        let by_source = self.storage.sum_budget_by_source(now - ROLLING_WINDOW_MS)?;
        let daily_total = by_source
            .iter()
            .fold(0.0, |sum, (_, v)| sum + number(Some(v)));
        let monthly_total = self.storage.sum_budget_since(now - MONTHLY_WINDOW_MS)?;
        let of = |source: &str| number(by_source.get(source));
        Ok(BudgetSnapshot {
            estimates: Some(self.estimates()?),
            global: GlobalUsage {
                daily: to_budget_usage(daily_total, config.daily_limit_usd),
                monthly: to_budget_usage(monthly_total, config.monthly_limit_usd),
            },
            breakdown: BudgetBreakdown {
                daemon: of("daemon"),
                agents: of("agent"),
                chat: of("chat"),
                verification: of("verification"),
            },
            sub_limit_status: SubLimitStatus {
                daemon_exceeded: config.sub_limits.daemon_daily_usd > 0.0
                    && of("daemon") >= config.sub_limits.daemon_daily_usd,
                agent_exceeded: Object::new(),
            },
        })
    }

    fn estimates(&self) -> Result<BudgetEstimates, BudgetError> {
        let mut by_source = Object::new();
        let mut by_agent = Object::new();
        let (mut outstanding_usd, mut reconciled_usd) = (0.0, 0.0);
        for row in self.rows()? {
            let amount = at_least_zero(row.estimate_usd - row.charged_usd);
            outstanding_usd += amount;
            if row.reconciled_at.is_some() {
                reconciled_usd += amount;
            }
            add_to(&mut by_source, &row.source, amount);
            if row.source == "agent"
                && let Some(id) = row.source_id.as_deref().filter(|s| !s.is_empty())
            {
                add_to(&mut by_agent, id, amount);
            }
        }
        Ok(BudgetEstimates {
            outstanding_usd,
            reconciled_usd,
            by_source,
            by_agent,
        })
    }

    /// Spend the ledger has recorded since `window_start`: booked costs only.
    pub fn recorded_spend_since(&self, window_start: f64) -> Result<f64, BudgetError> {
        Ok(self.storage.sum_budget_since(window_start)?)
    }

    pub fn get_daily_history(&self, days: f64) -> Result<Vec<DailyHistoryEntry>, BudgetError> {
        let window_start = date_now() - days * 24.0 * 60.0 * 60.0 * 1000.0;
        let mut grouped: LinkedHashMap<String, DailyHistoryEntry> = LinkedHashMap::new();
        for row in self.storage.get_daily_history(window_start)? {
            if !grouped.contains_key(&row.day) {
                grouped.insert(
                    row.day.clone(),
                    DailyHistoryEntry {
                        date: row.day.clone(),
                        daemon: 0.0,
                        agents: 0.0,
                        chat: 0.0,
                        verification: 0.0,
                        total: 0.0,
                    },
                );
            }
            if let Some(entry) = grouped.get_mut(&row.day) {
                match row.source.as_deref().unwrap_or("daemon") {
                    "daemon" => entry.daemon += row.total,
                    "agent" => entry.agents += row.total,
                    "chat" => entry.chat += row.total,
                    "verification" => entry.verification += row.total,
                    _ => {}
                }
                entry.total += row.total;
            }
        }
        Ok(grouped.into_iter().map(|(_, v)| v).collect())
    }
}

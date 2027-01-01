//! `agents/providers/selection/probe-scheduler.ts`: which model is probed next, and the probe's
//! run. Only a model that already passes the owner's limits is ever called, and every paid call
//! is asked of the shared budget first.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use sb_config::config::model_selection_settings::ModelSelectionConfig;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_js::json::Value;
use sb_js::{JsString, sort_by};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{AbortController, AbortReason, Task, TimerHandle, set_interval, start};
use sb_values::common::cost_model::ModelRates;

use super::model_facts::feed_model_id;
use super::model_probe::{PROBE_MAX_TOKENS, ProbeOutcome, ProbeResult, ProbeTarget, probe_model};
use super::model_roster::{DAY_MS, ModelRoster as _, ModelRosterStore, ProbeVerdict, RosterRow};
use super::owner_limits::{Ceiling, OwnerLimits, OwnerLimitsDeps, PriceOf, blended};
use super::probe_seats::ProbeSeats;
use super::roster_view::{RosterCandidate, RosterSeat, RosterView};
use crate::agents::providers::provider_model_catalog::ProviderModelCatalog;

/// The prompts and the probe's tool schema, rounded up: what the budget is asked for.
const PROBE_INPUT_TOKENS: f64 = 3_000.0;
const PROBE_TIMEOUT_MS: f64 = 120_000.0;
/// Due retries and newly priced models are picked up on this beat.
pub const PROBE_TICK_MS: f64 = 30.0 * 60.0 * 1000.0;

/// What the scheduler asks of the served catalog.
pub trait ServedCatalog {
    fn get_provider_models(&self, provider: &str) -> Vec<ServedModel>;
    /// The returned function stops the listener.
    fn on_refresh(&self, listener: Rc<dyn Fn()>) -> Box<dyn Fn()>;
}

impl ServedCatalog for ProviderModelCatalog {
    fn get_provider_models(&self, provider: &str) -> Vec<ServedModel> {
        ProviderModelCatalog::get_provider_models(self, provider)
    }

    fn on_refresh(&self, listener: Rc<dyn Fn()>) -> Box<dyn Fn()> {
        Box::new(ProviderModelCatalog::on_refresh(self, listener))
    }
}

/// The release date of one seat's model, where it is known.
pub type ReleaseDateOf = Box<dyn Fn(&str, &str) -> Option<String>>;

/// `budget.canSpend(estimate, "daemon")`.
pub type CanSpend = Rc<dyn Fn(f64) -> Result<bool, AppError>>;

pub struct ProbeSchedulerDeps {
    pub catalog: Rc<dyn ServedCatalog>,
    pub roster: Rc<ModelRosterStore>,
    pub settings: ModelSelectionConfig,
    pub seats: Rc<dyn ProbeSeats>,
    /// "seat:model" specs the owner configured besides each seat's own model.
    pub configured_specs: Vec<String>,
    pub price: PriceOf,
    pub release_date: Option<ReleaseDateOf>,
    /// Without it no paid model is probed.
    pub budget: Option<CanSpend>,
    pub now: Rc<dyn Fn() -> f64>,
}

#[cfg(feature = "test-hooks")]
thread_local! {
    static SERVING: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// For each scheduler built on this thread, the address of the catalog it was handed.
#[cfg(feature = "test-hooks")]
#[must_use]
pub fn scheduler_catalogs() -> Vec<usize> {
    SERVING.with_borrow(Clone::clone)
}

#[derive(Clone)]
struct Due {
    seat: String,
    model: String,
    price: ModelRates,
    released: f64,
    row: RosterRow,
}

pub struct ProbeScheduler {
    /// The owner's limits, which the chooser applies too.
    pub limits: Rc<OwnerLimits>,
    abort: AbortController,
    timer: RefCell<Option<TimerHandle>>,
    unsubscribe: RefCell<Option<Box<dyn Fn()>>>,
    running: Cell<bool>,
    deps: ProbeSchedulerDeps,
}

impl ProbeScheduler {
    pub fn new(deps: ProbeSchedulerDeps) -> Rc<Self> {
        #[cfg(feature = "test-hooks")]
        SERVING.with_borrow_mut(|built| built.push(Rc::as_ptr(&deps.catalog).cast::<()>().addr()));
        let limits = Rc::new(OwnerLimits::new(OwnerLimitsDeps {
            settings: deps.settings.clone(),
            seats: deps.seats.clone(),
            configured_specs: deps.configured_specs.clone(),
            price: deps.price.clone(),
        }));
        Rc::new(Self {
            limits,
            abort: AbortController::new(),
            timer: RefCell::default(),
            unsubscribe: RefCell::default(),
            running: Cell::new(false),
            deps,
        })
    }

    /// Probe after each list refresh and on a slow tick, until `stop`.
    pub fn start(self: &Rc<Self>, tick_ms: Option<f64>) {
        let me = self.clone();
        let unsubscribe = self
            .deps
            .catalog
            .on_refresh(Rc::new(move || drop(me.run_once())));
        *self.unsubscribe.borrow_mut() = Some(unsubscribe);
        let me = self.clone();
        let timer = set_interval(tick_ms.unwrap_or(PROBE_TICK_MS), move || {
            drop(me.run_once());
        });
        timer.unref();
        *self.timer.borrow_mut() = Some(timer);
        drop(self.run_once());
    }

    pub fn stop(&self) {
        self.abort.abort(AbortReason::Aborted);
        if let Some(timer) = self.timer.borrow().as_ref() {
            timer.clear();
        }
        if let Some(unsubscribe) = self.unsubscribe.borrow().as_ref() {
            unsubscribe();
        }
    }

    /// Bring the roster up to date with the lists, then probe until the day's count or the queue
    /// is used up.
    pub fn run_once(self: &Rc<Self>) -> Task<()> {
        let me = self.clone();
        start(async move {
            if me.running.get() || me.abort.signal().aborted() {
                return;
            }
            me.running.set(true);
            if let Err(error) = me.run_probes().await {
                let mut meta = Meta::new();
                meta.insert("error", error.message.as_str());
                let _ = get_logger_safe().warn("Model probing failed", Some(meta));
            }
            me.running.set(false);
        })
    }

    async fn run_probes(self: &Rc<Self>) -> Result<(), AppError> {
        let ProbeSchedulerDeps {
            roster,
            settings,
            now,
            ..
        } = &self.deps;
        for entry in self.deps.seats.list() {
            let served = self.deps.catalog.get_provider_models(&entry.seat);
            if !served.is_empty() {
                let ids: Vec<String> = served.into_iter().map(|model| model.id).collect();
                roster.sync(&entry.seat, &ids, now())?;
            }
        }
        let mut tried: HashSet<String> = HashSet::new();
        let key = |due: &Due| format!("{}\u{0}{}", due.seat, due.model);
        while !self.abort.signal().aborted()
            && roster.attempts_since(now() - DAY_MS)? < settings.probes_per_day
        {
            let Some(next) = self
                .queue()?
                .into_iter()
                .find(|due| !tried.contains(&key(due)))
            else {
                break;
            };
            tried.insert(key(&next));
            start(self.clone().probe(next)).await?;
        }
        Ok(())
    }

    pub fn ceiling(&self) -> Ceiling {
        self.limits.ceiling()
    }

    fn shown(&self, seat: &str, model: &str) -> Option<f64> {
        (self.deps.price)(seat, model).map(|price| blended(&price))
    }

    pub fn view(&self) -> Result<RosterView, AppError> {
        let ceiling = self.ceiling();
        let configured = self.limits.configured();
        let seats: Vec<RosterSeat> = self
            .deps
            .seats
            .list()
            .into_iter()
            .map(|entry| RosterSeat {
                listed: !self
                    .deps
                    .catalog
                    .get_provider_models(&entry.seat)
                    .is_empty(),
                seat: entry.seat,
                configured_model: entry.configured_model,
            })
            .collect();
        let rows = self.deps.roster.list();
        let mut candidates: Vec<RosterCandidate> = Vec::new();
        for RosterSeat { seat, .. } in &seats {
            let served = self.deps.catalog.get_provider_models(seat);
            let own_models = configured
                .iter()
                .find(|(s, _)| s == seat)
                .map(|(_, models)| models.as_slice());
            let candidate = |model: &str, state: &str, price: Option<f64>| RosterCandidate {
                seat: seat.clone(),
                model: model.to_owned(),
                state: state.to_owned(),
                price,
                ..RosterCandidate::default()
            };
            let mut offered_here: Vec<RosterCandidate> = Vec::new();
            for entry in &served {
                let owned = own_models
                    .is_some_and(|m| m.iter().any(|x| x == feed_model_id(seat, &entry.id)));
                if owned {
                    offered_here.push(candidate(
                        &entry.id,
                        "configured",
                        self.shown(seat, &entry.id),
                    ));
                    continue;
                }
                let row = self.deps.roster.get(seat, &entry.id);
                let state = row
                    .as_ref()
                    .map_or("found", |r| r.state.as_str())
                    .to_owned();
                let price = self.shown(seat, &entry.id);
                let refusal = self.limits.refusal(
                    seat,
                    entry,
                    (self.deps.price)(seat, &entry.id),
                    ceiling.value,
                );
                let row = row.unwrap_or_default();
                offered_here.push(RosterCandidate {
                    reason: refusal.map(JsString::from).or(row.reason),
                    failed_check: row.failed_check,
                    response_format: row.response_format,
                    probed_at: row.probed_at,
                    next_attempt_at: row.next_attempt_at,
                    ..candidate(&entry.id, &state, price)
                });
            }
            // The owner's own models are offered even when the seat's list does not name them.
            let named: HashSet<&str> = served
                .iter()
                .map(|entry| feed_model_id(seat, &entry.id))
                .collect();
            let own: Vec<&String> = own_models
                .unwrap_or_default()
                .iter()
                .filter(|model| !named.contains(model.as_str()))
                .collect();
            for &model in &own {
                let why = if served.is_empty() {
                    "the seat's list was never read"
                } else {
                    "not on the seat's list"
                };
                offered_here.push(RosterCandidate {
                    reason: Some(JsString::from(why)),
                    ..candidate(model, "configured", self.shown(seat, model))
                });
            }
            let gone: Vec<RosterCandidate> = rows
                .iter()
                .filter(|row| {
                    let id = feed_model_id(seat, &row.model);
                    row.seat == *seat
                        && row.gone_at.is_some()
                        && !named.contains(id)
                        && !own.iter().any(|model| model.as_str() == id)
                })
                .map(|row| candidate(&row.model, "gone", None))
                .collect();
            for mut offered in offered_here {
                offered.benched_until = self.deps.roster.benched_until(
                    &offered.seat,
                    &offered.model,
                    (self.deps.now)(),
                )?;
                candidates.push(offered);
            }
            candidates.extend(gone);
        }
        Ok(RosterView {
            mode: self.deps.settings.mode,
            price_ceiling: ceiling.value,
            ceiling_from: ceiling.from,
            probes_per_day: self.deps.settings.probes_per_day,
            probes_last_day: self
                .deps
                .roster
                .attempts_since((self.deps.now)() - DAY_MS)?,
            pins: self
                .deps
                .settings
                .pins
                .iter()
                .map(|pin| format!("{}:{}", pin.seat, pin.model))
                .collect(),
            seats,
            candidates,
            records: None,
        })
    }

    /// Never probed first (free before paid, then newest), then due retries, fewest attempts
    /// first.
    fn queue(&self) -> Result<Vec<Due>, AppError> {
        let now = (self.deps.now)();
        let ceiling = self.ceiling().value;
        let configured = self.limits.configured();
        let mut never: Vec<Due> = Vec::new();
        let mut retries: Vec<Due> = Vec::new();
        for seated in self.deps.seats.list() {
            let seat = seated.seat;
            for entry in self.deps.catalog.get_provider_models(&seat) {
                let owned = configured.iter().any(|(s, models)| {
                    *s == seat && models.iter().any(|m| m == feed_model_id(&seat, &entry.id))
                });
                if owned {
                    continue;
                }
                let Some(row) = self.deps.roster.get(&seat, &entry.id) else {
                    continue;
                };
                if row.state == "passed" || row.next_attempt_at.unwrap_or(0.0) > now {
                    continue;
                }
                let Some(price) = (self.deps.price)(&seat, &entry.id) else {
                    continue;
                };
                if self
                    .limits
                    .refusal(&seat, &entry, Some(price), ceiling)
                    .is_some()
                {
                    continue;
                }
                let released = entry.created_at.unwrap_or_else(|| {
                    let date = self
                        .deps
                        .release_date
                        .as_ref()
                        .and_then(|of| of(&seat, &entry.id))
                        .unwrap_or_default();
                    let parsed = sb_js::date::parse(&date);
                    if parsed.is_nan() || parsed == 0.0 {
                        row.first_seen_at
                    } else {
                        parsed
                    }
                });
                let due = Due {
                    seat: seat.clone(),
                    model: entry.id,
                    price,
                    released,
                    row,
                };
                if due.row.attempts == 0.0 {
                    never.push(due);
                } else {
                    retries.push(due);
                }
            }
        }
        let paid = |due: &Due| if blended(&due.price) > 0.0 { 1.0 } else { 0.0 };
        let either = |first: f64, second: f64| {
            if first == 0.0 || first.is_nan() {
                second
            } else {
                first
            }
        };
        sort_by(&mut never, |a, b| {
            either(paid(a) - paid(b), b.released - a.released)
        });
        sort_by(&mut retries, |a, b| {
            let at = |due: &Due| due.row.next_attempt_at.unwrap_or(0.0);
            either(a.row.attempts - b.row.attempts, at(a) - at(b))
        });
        never.extend(retries);
        Ok(never)
    }

    async fn probe(self: Rc<Self>, due: Due) -> Result<(), AppError> {
        let Due {
            seat, model, price, ..
        } = due;
        let Some(provider) = self.deps.seats.create(&seat, &model) else {
            return Ok(());
        };
        let sends_schema = self.deps.seats.sends_schema(&seat);
        let timeout_ms = provider
            .provider
            .capabilities()
            .first_response_timeout_ms
            .unwrap_or(PROBE_TIMEOUT_MS);
        let started = Rc::new(Cell::new(false));
        let may_call = self.may_call(&seat, &model, price, started.clone());
        let ProbeOutcome { calls, result } = start(probe_model(ProbeTarget {
            seat: seat.clone(),
            model: model.clone(),
            provider,
            sends_schema,
            may_call,
            timeout_ms,
            signal: Some(self.abort.signal().clone()),
        }))
        .await?;
        // A shutdown cut it off: nothing was learned, and the store may be closed.
        if self.abort.signal().aborted() {
            return Ok(());
        }
        let ProbeSchedulerDeps { roster, now, .. } = &self.deps;
        let mut meta = Meta::new();
        meta.insert("seat", seat.as_str());
        meta.insert("model", model.as_str());
        meta.insert("calls", calls);
        let verdict = match result {
            ProbeResult::Stopped { response_format } => {
                if let Some(on) = response_format {
                    roster.set_response_format(&seat, &model, on)?;
                }
                if started.get() {
                    roster.release(&seat, &model)?;
                }
                meta.insert("estimate", estimate(price, PROBE_MAX_TOKENS));
                let _ = get_logger_safe()
                    .info("Model probe put off: no budget for a paid call", Some(meta));
                return Ok(());
            }
            ProbeResult::Verdict(verdict) => verdict,
        };
        roster.record(&seat, &model, &verdict, now())?;
        meta.insert(
            "responseFormat",
            verdict
                .response_format()
                .map_or(Value::Undefined, Value::Bool),
        );
        match &verdict {
            ProbeVerdict::Rejected {
                failed_check,
                reason,
                ..
            } => {
                meta.insert("check", failed_check.as_str());
                meta.insert("reason", Value::String(reason.clone()));
            }
            ProbeVerdict::Unmeasured { reason, .. } => {
                meta.insert("reason", Value::String(reason.clone()));
            }
            ProbeVerdict::Passed { .. } => {}
        }
        let outcome = match verdict.state() {
            "unmeasured" => "not measured",
            state => state,
        };
        let _ = get_logger_safe().info(format!("Model probe: {outcome}").as_str(), Some(meta));
        Ok(())
    }

    /// The `mayCall` of one probe: it shares the scheduler's parts, not the scheduler.
    fn may_call(
        &self,
        seat: &str,
        model: &str,
        price: ModelRates,
        started: Rc<Cell<bool>>,
    ) -> Box<dyn Fn(f64) -> Result<bool, AppError>> {
        let signal = self.abort.signal().clone();
        let (seat, model) = (seat.to_owned(), model.to_owned());
        let roster = self.deps.roster.clone();
        let now = self.deps.now.clone();
        let budget = self.deps.budget.clone();
        Box::new(move |max_tokens| {
            if signal.aborted() {
                return Ok(false);
            }
            let cost = estimate(price, max_tokens);
            if cost > 0.0 {
                let allowed = match &budget {
                    Some(can_spend) => can_spend(cost)?,
                    None => false,
                };
                if !allowed {
                    return Ok(false);
                }
            }
            if !started.get() {
                roster.start_attempt(&seat, &model, now())?;
                started.set(true);
            }
            Ok(true)
        })
    }
}

fn estimate(price: ModelRates, max_tokens: f64) -> f64 {
    (price.input * PROBE_INPUT_TOKENS + price.output * max_tokens) / 1_000_000.0
}

//! `agents/providers/selection/model-chooser.ts`: a substitution over what today's code would
//! run. It names another (seat, model) only when the owner's limits allow it and measured work,
//! or his own seat pin, says so; otherwise nothing changes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::RoutingWeights;
use sb_js::sort_by;

use super::conversation_hold::seat_model_key;
use super::model_roster::{ModelRoster as _, ModelRosterStore};
use super::model_shape::ModelShapeFacts;
use super::model_verdicts::{ModelRecord, VerdictLabel, VerdictRecord};
use super::owner_limits::{OwnerLimits, PriceOf, blended};
use super::probe_seats::ProbeSeats;
use super::trial_policy::{TRIAL_MAX_RUNS, TrialEntry, by_trial_order, still_on_trial};
use crate::agent_core::routing::free_seats_first::{FreeSeatsFirst, Seat};
use crate::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatModel {
    pub seat: String,
    pub model: String,
}

/// `Worker` is judged on the kind of work, `Unmeasured` (a reviewer) on the whole record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChoiceRole {
    #[default]
    Worker,
    Unmeasured,
}

/// The delegation tier asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Local,
    Cheap,
    Standard,
    Premium,
}

pub type Allows = Rc<dyn Fn(&SeatModel) -> bool>;

#[derive(Clone)]
pub struct ChoiceRequest {
    pub kind: WorkloadType,
    pub role: ChoiceRole,
    /// What today's code would run.
    pub baseline: SeatModel,
    /// `seatModelKey` of the models that already failed this conversation.
    pub failed: Option<HashSet<String>>,
    /// What the asking place may not take.
    pub allows: Option<Allows>,
    pub tier: Option<Tier>,
    /// The work needs to see images.
    pub vision: Option<bool>,
}

/// The label, the verdict count and the blended price of one model on one kind of work.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    pub label: String,
    pub n: f64,
    /// `None`: "unknown".
    pub price: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelPick {
    pub seat: String,
    pub model: String,
    /// Neither configured nor chosen by the owner.
    pub newcomer: bool,
    /// The seat's own list holds it, so a subscription may send it.
    pub account_listed_model: bool,
    pub why: String,
    pub label: Option<String>,
    pub n: Option<f64>,
    pub price: Option<f64>,
}

/// What the selector asks of the chooser.
pub trait ModelChooser {
    /// The replacement for the baseline; `None` when today's choice stands.
    fn choose(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError>;
    /// The newcomer whose turn it is to be tried on this kind of work.
    fn trial(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError>;
    fn standing(
        &self,
        kind: WorkloadType,
        role: ChoiceRole,
        model: &SeatModel,
    ) -> Result<Standing, AppError>;
    fn stands(&self, pick: Option<&ModelPick>, baseline: &SeatModel) -> Result<bool, AppError>;
}

/// A newcomer may score this much under the baseline and still replace it.
const NEWCOMER_MARGIN: f64 = 0.05;
/// What an unproven baseline scores.
const UNPROVEN_SCORE: f64 = 0.5;
/// A role nobody can measure needs this many verdicts, over all kinds.
const UNMEASURED_ROLE_VERDICTS: f64 = 10.0;

/// What a seat lists.
pub type ServedOf = Box<dyn Fn(&str) -> Vec<ServedModel>>;

/// What is known about the shape of one seat's model.
pub type FactsOf = Box<dyn Fn(&str, &str) -> Option<ModelShapeFacts>>;

pub struct ChooserDeps {
    pub limits: Rc<OwnerLimits>,
    pub seats: Rc<dyn ProbeSeats>,
    /// The seat's own list.
    pub served: ServedOf,
    pub roster: Rc<ModelRosterStore>,
    pub records: Box<dyn Fn() -> Result<Vec<ModelRecord>, AppError>>,
    pub price: PriceOf,
    pub facts: FactsOf,
    /// The seat passes the health gate.
    pub available: Box<dyn Fn(&str) -> bool>,
    pub weights: Box<dyn Fn() -> RoutingWeights>,
    pub now: Box<dyn Fn() -> f64>,
}

#[derive(Clone)]
struct Candidate {
    seat: String,
    model: String,
    newcomer: bool,
}

impl Candidate {
    fn seat_model(&self) -> SeatModel {
        SeatModel {
            seat: self.seat.clone(),
            model: self.model.clone(),
        }
    }

    fn key(&self) -> String {
        seat_model_key(&self.seat, &self.model)
    }
}

/// `new Map` of the records by their key: the last of a key wins.
fn by_key(records: Vec<ModelRecord>) -> HashMap<String, ModelRecord> {
    records
        .into_iter()
        .map(|record| (seat_model_key(&record.seat, &record.model), record))
        .collect()
}

/// The score a newcomer needs to replace a current model with this record.
fn bar_of(own: Option<&VerdictRecord>) -> f64 {
    let score = match own {
        Some(own) if own.label != VerdictLabel::Unproven => own.score,
        _ => UNPROVEN_SCORE,
    };
    score - NEWCOMER_MARGIN
}

fn verdicts_for<'a>(
    records: &'a HashMap<String, ModelRecord>,
    role: ChoiceRole,
    kind: WorkloadType,
    model: &SeatModel,
) -> Option<&'a VerdictRecord> {
    let record = records.get(&seat_model_key(&model.seat, &model.model))?;
    match role {
        ChoiceRole::Worker => record.kind(kind.as_str()),
        ChoiceRole::Unmeasured => Some(&record.pooled),
    }
}

pub struct RosterChooser {
    free_first: FreeSeatsFirst,
    /// Trial turns given since the boot, by model and kind.
    tried: RefCell<HashMap<String, f64>>,
    deps: ChooserDeps,
}

impl RosterChooser {
    pub fn new(deps: ChooserDeps) -> Self {
        Self {
            free_first: FreeSeatsFirst::new("model selection"),
            tried: RefCell::default(),
            deps,
        }
    }

    fn pick(
        &self,
        candidate: &Candidate,
        why: String,
        verdicts: Option<&VerdictRecord>,
    ) -> ModelPick {
        let price = (self.deps.price)(&candidate.seat, &candidate.model);
        ModelPick {
            seat: candidate.seat.clone(),
            model: candidate.model.clone(),
            newcomer: candidate.newcomer,
            account_listed_model: self.listed(&candidate.seat, &candidate.model).is_some(),
            why,
            label: verdicts.map(|v| v.label.as_str().to_owned()),
            n: verdicts.map(|v| v.n),
            price: price.map(|p| blended(&p)),
        }
    }

    fn listed(&self, seat: &str, model: &str) -> Option<ServedModel> {
        let key = seat_model_key(seat, model);
        (self.deps.served)(seat)
            .into_iter()
            .find(|entry| seat_model_key(seat, &entry.id) == key)
    }

    /// The seat's list named this model and no longer does.
    fn gone(&self, seat: &str, model: &str) -> bool {
        self.deps
            .roster
            .get(seat, model)
            .is_some_and(|row| row.gone_at.is_some())
            && self.listed(seat, model).is_none()
    }

    /// The owner's own models, then the newcomers that passed the probe inside his limits.
    fn candidates(&self) -> Vec<Candidate> {
        let mut found: Vec<(String, Candidate)> = Vec::new();
        let limits = &self.deps.limits;
        for entry in limits.configured_models() {
            let (seat, model) = (entry.seat, entry.model);
            let pins = limits.pinned_models(&seat);
            let key = seat_model_key(&seat, &model);
            if limits.excluded(&seat, &model) || self.gone(&seat, &model) {
                continue;
            }
            if !pins.is_empty() && !pins.iter().any(|pin| seat_model_key(&seat, pin) == key) {
                continue;
            }
            let candidate = Candidate {
                seat,
                model,
                newcomer: false,
            };
            // A `Map`: a key set again keeps its place.
            match found.iter_mut().find(|(k, _)| *k == key) {
                Some((_, held)) => *held = candidate,
                None => found.push((key, candidate)),
            }
        }
        let seats: HashSet<String> = self
            .deps
            .seats
            .list()
            .into_iter()
            .map(|entry| entry.seat)
            .collect();
        let ceiling = limits.ceiling().value;
        for row in self.deps.roster.list() {
            let key = seat_model_key(&row.seat, &row.model);
            if row.state != "passed"
                || row.gone_at.is_some()
                || !seats.contains(&row.seat)
                || found.iter().any(|(k, _)| *k == key)
            {
                continue;
            }
            let Some(entry) = self.listed(&row.seat, &row.model) else {
                continue;
            };
            let price = (self.deps.price)(&row.seat, &entry.id);
            if limits.refusal(&row.seat, &entry, price, ceiling).is_some() {
                continue;
            }
            found.push((
                key,
                Candidate {
                    seat: row.seat,
                    model: entry.id,
                    newcomer: true,
                },
            ));
        }
        found.into_iter().map(|(_, candidate)| candidate).collect()
    }

    fn usable(&self, candidate: &Candidate) -> Result<bool, AppError> {
        Ok((self.deps.available)(&candidate.seat)
            && self
                .deps
                .roster
                .benched_until(&candidate.seat, &candidate.model, (self.deps.now)())?
                .is_none())
    }

    /// It can do what the current model can: the history was sized for that one.
    fn capable_as(&self, candidate: &Candidate, baseline: &SeatModel) -> bool {
        let own = (self.deps.facts)(&baseline.seat, &baseline.model);
        let other = (self.deps.facts)(&candidate.seat, &candidate.model);
        let sees = |facts: &Option<ModelShapeFacts>| {
            facts.as_ref().and_then(|f| f.supports_vision) == Some(true)
        };
        if sees(&own) && !sees(&other) {
            return false;
        }
        own.and_then(|f| f.context_window)
            .is_none_or(|window| other.and_then(|f| f.context_window).unwrap_or(0.0) >= window)
    }

    /// Live, unbenched, able to do what the current model can, and allowed for this asking place
    /// and tier.
    fn fits(
        &self,
        candidate: &Candidate,
        request: &ChoiceRequest,
        lost: bool,
    ) -> Result<bool, AppError> {
        let baseline = &request.baseline;
        if let Some(allows) = &request.allows
            && !allows(&candidate.seat_model())
        {
            return Ok(false);
        }
        if request.tier == Some(Tier::Local) && candidate.seat != "ollama" {
            return Ok(false);
        }
        // With the current model gone, a dearer one inside the ceiling beats a run not served.
        if request.tier == Some(Tier::Cheap) && !lost {
            let price = (self.deps.price)(&candidate.seat, &candidate.model);
            let own = (self.deps.price)(&baseline.seat, &baseline.model);
            let most = own.map_or(0.0, |own| blended(&own));
            if price.is_none_or(|price| blended(&price) > most) {
                return Ok(false);
            }
        }
        if request.vision == Some(true)
            && (self.deps.facts)(&candidate.seat, &candidate.model).and_then(|f| f.supports_vision)
                != Some(true)
        {
            return Ok(false);
        }
        Ok(self.usable(candidate)? && self.capable_as(candidate, baseline))
    }

    /// A paid model never takes over while a free seat is live. Answers the places in `qualified`
    /// that stay open; `of` names the candidate each is, by its place in `candidates`.
    fn free_seats_only(
        &self,
        baseline: &SeatModel,
        candidates: &[Candidate],
        qualified: &[usize],
        held_seat: Option<&str>,
    ) -> Vec<usize> {
        #[derive(Clone)]
        struct Entry {
            seat: String,
            model: String,
            of: Option<usize>,
        }
        let entry = |of: usize| {
            candidates.get(of).map(|c| Entry {
                seat: c.seat.clone(),
                model: c.model.clone(),
                of: Some(of),
            })
        };
        let mut everyone: Vec<Entry> = Vec::new();
        if !self.gone(&baseline.seat, &baseline.model) {
            everyone.push(Entry {
                seat: baseline.seat.clone(),
                model: baseline.model.clone(),
                of: None,
            });
        }
        everyone.extend(
            candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| !c.newcomer)
                .filter_map(|(i, _)| entry(i)),
        );
        everyone.extend(qualified.iter().filter_map(|&i| entry(i)));
        let live: Vec<Entry> = everyone
            .iter()
            .filter(|e| Some(e.seat.as_str()) == held_seat || (self.deps.available)(&e.seat))
            .cloned()
            .collect();
        let split = self.free_first.split(&everyone, &live, |e| Seat {
            name: e.seat.clone(),
            model: Some(e.model.clone()),
        });
        let chosen: HashSet<usize> = split
            .chosen
            .iter()
            .filter_map(|&at| live.get(at).and_then(|e| e.of))
            .collect();
        qualified
            .iter()
            .copied()
            .filter(|i| chosen.contains(i))
            .collect()
    }
}

impl ModelChooser for RosterChooser {
    fn choose(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        let baseline = &request.baseline;
        let failed = |key: &str| request.failed.as_ref().is_some_and(|f| f.contains(key));
        let baseline_key = seat_model_key(&baseline.seat, &baseline.model);
        let pins = self.deps.limits.pinned_models(&baseline.seat);
        if !pins.is_empty()
            && !pins
                .iter()
                .any(|model| seat_model_key(&baseline.seat, model) == baseline_key)
        {
            let model = pins.iter().find(|pin| {
                !failed(&seat_model_key(&baseline.seat, pin))
                    && request.allows.as_ref().is_none_or(|allows| {
                        allows(&SeatModel {
                            seat: baseline.seat.clone(),
                            model: (*pin).clone(),
                        })
                    })
            });
            return Ok(model.map(|model| {
                let pinned = Candidate {
                    seat: baseline.seat.clone(),
                    model: model.clone(),
                    newcomer: false,
                };
                self.pick(&pinned, "MODEL_PINS pins the seat to it".to_owned(), None)
            }));
        }
        // A pinned seat running its pin is not replaced from elsewhere either.
        if !pins.is_empty() {
            return Ok(None);
        }

        let records = by_key((self.deps.records)()?);
        let judged = |model: &SeatModel| verdicts_for(&records, request.role, request.kind, model);
        let proven = |verdicts: &VerdictRecord| match request.role {
            ChoiceRole::Worker => {
                matches!(verdicts.label, VerdictLabel::Good | VerdictLabel::Strong)
            }
            ChoiceRole::Unmeasured => {
                verdicts.label == VerdictLabel::Strong && verdicts.n >= UNMEASURED_ROLE_VERDICTS
            }
        };
        let own = judged(baseline);
        let bar = bar_of(own);
        let score = |candidate: &SeatModel| judged(candidate).map_or(UNPROVEN_SCORE, |v| v.score);
        // A current model the account no longer serves cannot be kept.
        let lost = self.gone(&baseline.seat, &baseline.model);

        let candidates = self.candidates();
        let mut qualified: Vec<usize> = Vec::new();
        for (at, candidate) in candidates.iter().enumerate() {
            let key = candidate.key();
            let verdicts = judged(&candidate.seat_model());
            if key == baseline_key || failed(&key) {
                continue;
            }
            if !lost {
                let Some(verdicts) = verdicts.filter(|v| proven(v)) else {
                    continue;
                };
                // Another of the owner's own models replaces only a baseline measured weak.
                let refused = if candidate.newcomer {
                    verdicts.score < bar
                } else {
                    own.map(|o| o.label) != Some(VerdictLabel::Weak)
                };
                if refused {
                    continue;
                }
            }
            if self.fits(candidate, request, lost)? {
                qualified.push(at);
            }
        }
        if lost {
            let sound: Vec<usize> = qualified
                .iter()
                .copied()
                .filter(|&i| {
                    let label = candidates
                        .get(i)
                        .and_then(|c| judged(&c.seat_model()))
                        .map(|v| v.label);
                    label != Some(VerdictLabel::Weak)
                })
                .collect();
            if !sound.is_empty() {
                qualified = sound;
            }
        }
        if qualified.is_empty() {
            return Ok(None);
        }
        let mut open = self.free_seats_only(baseline, &candidates, &qualified, None);
        let weights = (self.deps.weights)();
        let ceiling = self.deps.limits.ceiling().value;
        let worth = |at: &usize| -> f64 {
            let Some(candidate) = candidates.get(*at) else {
                return f64::NAN;
            };
            let price = (self.deps.price)(&candidate.seat, &candidate.model);
            let share = match price {
                None => 1.0,
                Some(price) if ceiling > 0.0 => {
                    let share = blended(&price) / ceiling;
                    if share.is_nan() {
                        share
                    } else {
                        share.min(1.0)
                    }
                }
                Some(price) if blended(&price) > 0.0 => 1.0,
                Some(_) => 0.0,
            };
            let score = score(&candidate.seat_model());
            if request.tier == Some(Tier::Premium) {
                return score;
            }
            weights.capability_weight * score + weights.cost_weight * (1.0 - share)
        };
        // The sort is stable, so a tie goes to configured order.
        sort_by(&mut open, |a, b| {
            let of_b = worth(b);
            of_b - worth(a)
        });
        let Some(best) = open.first().and_then(|&at| candidates.get(at)) else {
            return Ok(None);
        };
        let verdicts = judged(&best.seat_model());
        let label = verdicts.map_or("unproven", |v| v.label.as_str());
        let why = if lost {
            format!("the current model is no longer on the seat's list, and this one is {label}")
        } else if best.newcomer {
            let on = match request.role {
                ChoiceRole::Worker => request.kind.as_str(),
                ChoiceRole::Unmeasured => "all work",
            };
            format!("{label} on {on}, and the current model is not measured better")
        } else {
            format!("{label}, and the current model is weak")
        };
        Ok(Some(self.pick(best, why, verdicts)))
    }

    /// The newcomer whose turn it is to be tried on this kind of work.
    fn trial(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        let (baseline, kind) = (&request.baseline, request.kind);
        if !self.deps.limits.pinned_models(&baseline.seat).is_empty() {
            return Ok(None);
        }
        let records = by_key((self.deps.records)()?);
        let candidates = self.candidates();
        let baseline_key = seat_model_key(&baseline.seat, &baseline.model);
        let bar = bar_of(
            records
                .get(&baseline_key)
                .and_then(|r| r.kind(kind.as_str())),
        );
        let mut waiting: Vec<usize> = Vec::new();
        let mut order: HashMap<usize, (Option<VerdictRecord>, TrialEntry)> = HashMap::new();
        for (at, candidate) in candidates.iter().enumerate() {
            let key = candidate.key();
            let verdicts = records
                .get(&key)
                .and_then(|r| r.kind(kind.as_str()))
                .copied();
            if !candidate.newcomer
                || key == baseline_key
                || request.failed.as_ref().is_some_and(|f| f.contains(&key))
            {
                continue;
            }
            let turn = format!("{key}\u{0}{}", kind.as_str());
            if self.tried.borrow().get(&turn).copied().unwrap_or(0.0) >= TRIAL_MAX_RUNS {
                continue;
            }
            if !still_on_trial(verdicts.as_ref(), bar) || !self.fits(candidate, request, false)? {
                continue;
            }
            let release_date =
                (self.deps.facts)(&candidate.seat, &candidate.model).and_then(|f| f.release_date);
            let n = verdicts.map_or(0.0, |v| v.n);
            waiting.push(at);
            order.insert(at, (verdicts, TrialEntry { n, release_date }));
        }
        let mut open = self.free_seats_only(baseline, &candidates, &waiting, None);
        sort_by(&mut open, |a, b| match (order.get(a), order.get(b)) {
            (Some((_, a)), Some((_, b))) => by_trial_order(a, b),
            _ => 0.0,
        });
        let next = open
            .first()
            .and_then(|at| Some((candidates.get(*at)?, order.get(at)?)));
        let Some((next, (verdicts, entry))) = next else {
            return Ok(None);
        };
        let turn = format!("{}\u{0}{}", next.key(), kind.as_str());
        *self.tried.borrow_mut().entry(turn).or_insert(0.0) += 1.0;
        let why = format!(
            "trial: {} verdicts on {}, and this is low-risk work",
            sb_js::number::number_to_string(entry.n),
            kind.as_str()
        );
        Ok(Some(self.pick(next, why, verdicts.as_ref())))
    }

    /// What is known of the model that runs a kind of work, chosen or not.
    fn standing(
        &self,
        kind: WorkloadType,
        role: ChoiceRole,
        model: &SeatModel,
    ) -> Result<Standing, AppError> {
        let key = seat_model_key(&model.seat, &model.model);
        let records = (self.deps.records)()?;
        let record = records
            .iter()
            .find(|entry| seat_model_key(&entry.seat, &entry.model) == key);
        let verdicts = record.and_then(|record| match role {
            ChoiceRole::Worker => record.kind(kind.as_str()),
            ChoiceRole::Unmeasured => Some(&record.pooled),
        });
        let price = (self.deps.price)(&model.seat, &model.model);
        Ok(Standing {
            label: verdicts.map_or("unproven", |v| v.label.as_str()).to_owned(),
            n: verdicts.map_or(0.0, |v| v.n),
            price: price.map(|p| blended(&p)),
        })
    }

    /// Whether a choice kept from earlier may still run.
    fn stands(&self, pick: Option<&ModelPick>, baseline: &SeatModel) -> Result<bool, AppError> {
        let Some(pick) = pick else {
            return Ok(!self.gone(&baseline.seat, &baseline.model));
        };
        let key = seat_model_key(&pick.seat, &pick.model);
        if self
            .deps
            .limits
            .pinned_models(&pick.seat)
            .iter()
            .any(|pin| seat_model_key(&pick.seat, pin) == key)
        {
            return Ok(true);
        }
        let candidates = self.candidates();
        let current = candidates.iter().position(|c| c.key() == key);
        Ok(current.is_some_and(|current| {
            !self
                .free_seats_only(baseline, &candidates, &[current], Some(&pick.seat))
                .is_empty()
        }))
    }
}

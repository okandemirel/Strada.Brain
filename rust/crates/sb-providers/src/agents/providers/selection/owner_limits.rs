//! `agents/providers/selection/owner-limits.ts`: the owner's limits on what may be chosen.

use std::rc::Rc;

use sb_config::config::model_selection_settings::ModelSelectionConfig;
use sb_js::jsre::RegExp;
use sb_values::common::cost_model::{ModelRates, is_free_model_id};

use super::model_facts::feed_model_id;
use super::probe_seats::ProbeSeats;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use crate::agents::multi::delegation::tier_resolution::{
    blended_price, is_never_auto_selected, parse_tier_spec,
};
use crate::agents::providers::provider_identity::provider_record_key;
use crate::re;

re::fixed!(
    NON_CHAT_TYPE,
    r"image|video|transcri|speech|audio|embed|rerank|moderation",
    "iu"
);

/// The price of a model on its seat; `None` when unknown.
pub type PriceOf = Rc<dyn Fn(&str, &str) -> Option<ModelRates>>;

pub struct OwnerLimitsDeps {
    pub settings: ModelSelectionConfig,
    pub seats: Rc<dyn ProbeSeats>,
    /// "seat:model" specs the owner configured besides each seat's own model.
    pub configured_specs: Vec<String>,
    pub price: PriceOf,
}

/// Blended $ per million tokens.
pub fn blended(price: &ModelRates) -> f64 {
    // A rate the original reads as `undefined` is NaN here.
    let rate = |value: f64| (!value.is_nan()).then_some(value);
    blended_price(rate(price.input), rate(price.output))
}

/// Why the price ceiling is what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CeilingFrom {
    ModelPriceCeiling,
    ConfiguredModels,
}

impl CeilingFrom {
    pub fn as_str(self) -> &'static str {
        match self {
            CeilingFrom::ModelPriceCeiling => "MODEL_PRICE_CEILING",
            CeilingFrom::ConfiguredModels => "configured models",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ceiling {
    pub value: f64,
    pub from: CeilingFrom,
}

fn unique(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for item in items {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    seen
}

/// Every way one (seat, model) may be written.
fn spellings(seat: &str, model: &str) -> Vec<String> {
    let bare = feed_model_id(seat, model);
    let mut ids = vec![model.to_owned(), bare.to_owned()];
    if seat.starts_with("opencode") {
        ids.push(format!("opencode/{bare}"));
    }
    let ids = unique(ids);
    let seats: &[&str] = if seat == "claude" {
        &["claude", "anthropic"]
    } else {
        &[seat]
    };
    let qualified = seats
        .iter()
        .flat_map(|name| ids.iter().map(move |id| format!("{name}:{id}")));
    ids.iter().cloned().chain(qualified).collect()
}

/// A `MODEL_EXCLUDE` entry. `None` where the engine cannot take the pattern.
fn matcher(pattern: &str) -> Option<RegExp> {
    let escaped: Vec<String> = pattern
        .split('*')
        .map(|part| {
            let mut out = String::new();
            for c in part.chars() {
                if ".*+?^${}()|[]\\".contains(c) {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        })
        .collect();
    RegExp::from_str(&format!("^{}$", escaped.join(".*")), "iu").ok()
}

/// A model of a seat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configured {
    pub seat: String,
    pub model: String,
}

pub struct OwnerLimits {
    deps: OwnerLimitsDeps,
    matchers: Vec<RegExp>,
}

impl OwnerLimits {
    pub fn new(deps: OwnerLimitsDeps) -> Self {
        let matchers = deps
            .settings
            .exclude
            .iter()
            .filter_map(|pattern| matcher(pattern))
            .collect();
        Self { deps, matchers }
    }

    pub fn excluded(&self, seat: &str, model: &str) -> bool {
        self.matchers.iter().any(|expression| {
            spellings(seat, model)
                .iter()
                .any(|spelling| re::test(expression, spelling).unwrap_or(false))
        })
    }

    /// The models `MODEL_PINS` allows on this seat; empty when the seat is not pinned.
    pub fn pinned_models(&self, seat: &str) -> Vec<String> {
        self.deps
            .settings
            .pins
            .iter()
            .filter(|pin| provider_record_key(&pin.seat) == seat)
            .map(|pin| pin.model.clone())
            .collect()
    }

    /// Every model the owner configured, seat by seat in configured order.
    pub fn configured_models(&self) -> Vec<Configured> {
        let own: Vec<Configured> = self
            .deps
            .seats
            .list()
            .into_iter()
            .map(|entry| Configured {
                seat: entry.seat,
                model: entry.configured_model,
            })
            .collect();
        let stated: Vec<Configured> = self
            .deps
            .configured_specs
            .iter()
            .filter_map(|spec| {
                let parsed = parse_tier_spec(spec)?;
                let seat = provider_record_key(&parsed.provider);
                let held = !seat.is_empty() && own.iter().any(|entry| entry.seat == seat);
                held.then_some(Configured {
                    seat,
                    model: parsed.model,
                })
            })
            .collect();
        own.into_iter().chain(stated).collect()
    }

    /// The owner's own models by seat: never probed, and they set the derived ceiling.
    pub fn configured(&self) -> Vec<(String, Vec<String>)> {
        let mut by_seat: Vec<(String, Vec<String>)> = Vec::new();
        for Configured { seat, model } in self.configured_models() {
            let model = feed_model_id(&seat, &model).to_owned();
            match by_seat.iter_mut().find(|(s, _)| *s == seat) {
                Some((_, models)) if models.contains(&model) => {}
                Some((_, models)) => models.push(model),
                None => by_seat.push((seat, vec![model])),
            }
        }
        by_seat
    }

    /// The price above which no newcomer is probed or picked.
    pub fn ceiling(&self) -> Ceiling {
        if let Some(value) = self.deps.settings.price_ceiling {
            return Ceiling {
                value,
                from: CeilingFrom::ModelPriceCeiling,
            };
        }
        let mut dearest = 0.0_f64;
        for (seat, models) in self.configured() {
            for model in models {
                if let Some(price) = (self.deps.price)(&seat, &model) {
                    let price = blended(&price);
                    dearest = if price.is_nan() {
                        price
                    } else if dearest.is_nan() {
                        dearest
                    } else {
                        dearest.max(price)
                    };
                }
            }
        }
        Ceiling {
            value: dearest,
            from: CeilingFrom::ConfiguredModels,
        }
    }

    /// Why a model the owner did not configure is not called; `None` when his limits allow it.
    pub fn refusal(
        &self,
        seat: &str,
        entry: &ServedModel,
        price: Option<ModelRates>,
        ceiling: f64,
    ) -> Option<&'static str> {
        if self.excluded(seat, &entry.id) {
            return Some("excluded by MODEL_EXCLUDE");
        }
        let pins = self.pinned_models(seat);
        if !pins.is_empty()
            && !pins
                .iter()
                .any(|pin| feed_model_id(seat, pin) == feed_model_id(seat, &entry.id))
        {
            return Some("the seat is pinned to another model");
        }
        let kind = entry.r#type.as_deref().unwrap_or("");
        if re::test(&NON_CHAT_TYPE, kind).unwrap_or(false) || is_never_auto_selected(&entry.id) {
            return Some("not a chat model");
        }
        // A free tier may keep or train on what it is sent, so using one is the owner's decision.
        if pins.is_empty()
            && is_free_model_id(&entry.id)
            && !self
                .configured_models()
                .iter()
                .any(|c| is_free_model_id(&c.model))
        {
            return Some("free tier, and no free model is configured");
        }
        let Some(price) = price else {
            return Some("price unknown");
        };
        if blended(&price) > ceiling {
            return Some("price above the ceiling");
        }
        None
    }
}

//! `agents/providers/selection/model-shape.ts`: a model's request shape, laid over its provider
//! class's declaration. Facts turn a request field off, never on; only a probe that sent it does.
//!
//! The overlay is live. The original redefines the provider's `capabilities` property; here a
//! provider keeps a [`CapabilityCell`] and answers `capabilities` from it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, ReasoningEffort,
};
use sb_js::json::Value;

use crate::agents::providers::provider_error_status::http_status_of;
use crate::re::{fixed, test};

use super::model_facts::ModelFacts;

/// The facts that shape a request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelShapeFacts {
    pub context_window: Option<f64>,
    pub max_output_tokens: Option<f64>,
    pub supports_vision: Option<bool>,
    pub reasoning_efforts: Option<Value>,
    pub release_date: Option<String>,
    /// Only `false` is read.
    pub structured_output: Option<bool>,
}

impl From<ModelFacts> for ModelShapeFacts {
    fn from(facts: ModelFacts) -> Self {
        Self {
            context_window: facts.context_window,
            max_output_tokens: facts.max_output_tokens,
            supports_vision: facts.supports_vision,
            reasoning_efforts: facts.reasoning_efforts,
            release_date: facts.release_date,
            structured_output: None,
        }
    }
}

pub type ModelShapeLookup = Rc<dyn Fn(&str, &str) -> Option<ModelShapeFacts>>;
/// What a probe (or a rejection) established about `response_format` on a (seat, model).
pub type ProbedFormat = Rc<dyn Fn(&str, &str) -> Option<bool>>;
pub type FormatRefused = Rc<dyn Fn(&str, &str)>;
/// The limits the seat's own list states for a model (above the feeds): only the two limits
/// are read.
pub type ServedLimits = ModelShapeLookup;
/// Removes what was installed, unless another has replaced it.
pub type Remove = Box<dyn Fn()>;

thread_local! {
    static SHAPE_LOOKUP: RefCell<Option<ModelShapeLookup>> = const { RefCell::new(None) };
    static PROBED_FORMAT: RefCell<Option<ProbedFormat>> = const { RefCell::new(None) };
    static FORMAT_REFUSED: RefCell<Option<FormatRefused>> = const { RefCell::new(None) };
    static SERVED_LIMITS: RefCell<Option<ServedLimits>> = const { RefCell::new(None) };
}

fn is_installed<T: ?Sized>(held: &Option<Rc<T>>, mine: &Rc<T>) -> bool {
    held.as_ref().is_some_and(|held| Rc::ptr_eq(held, mine))
}

pub fn install_model_shape_lookup(lookup: ModelShapeLookup) -> Remove {
    SHAPE_LOOKUP.set(Some(lookup.clone()));
    Box::new(move || {
        if SHAPE_LOOKUP.with_borrow(|held| is_installed(held, &lookup)) {
            SHAPE_LOOKUP.set(None);
        }
    })
}

/// The roster's side.
pub fn install_probed_shape(response_format: ProbedFormat, on_refused: FormatRefused) -> Remove {
    PROBED_FORMAT.set(Some(response_format.clone()));
    FORMAT_REFUSED.set(Some(on_refused));
    Box::new(move || {
        if PROBED_FORMAT.with_borrow(|held| is_installed(held, &response_format)) {
            PROBED_FORMAT.set(None);
            FORMAT_REFUSED.set(None);
        }
    })
}

pub fn install_served_limits(lookup: ServedLimits) -> Remove {
    SERVED_LIMITS.set(Some(lookup.clone()));
    Box::new(move || {
        if SERVED_LIMITS.with_borrow(|held| is_installed(held, &lookup)) {
            SERVED_LIMITS.set(None);
        }
    })
}

/// What is stated about a (seat, model): its list's limits over the feed row.
pub fn stated_facts(seat: &str, model: &str) -> Option<ModelShapeFacts> {
    let feed = SHAPE_LOOKUP
        .with_borrow(Clone::clone)
        .and_then(|lookup| lookup(seat, model));
    let listed = SERVED_LIMITS
        .with_borrow(Clone::clone)
        .and_then(|lookup| lookup(seat, model));
    let context_window = listed
        .as_ref()
        .and_then(|l| l.context_window)
        .or_else(|| feed.as_ref().and_then(|f| f.context_window));
    let max_output_tokens = listed
        .as_ref()
        .and_then(|l| l.max_output_tokens)
        .or_else(|| feed.as_ref().and_then(|f| f.max_output_tokens));
    if context_window.is_none() && max_output_tokens.is_none() {
        return feed;
    }
    Some(ModelShapeFacts {
        context_window,
        max_output_tokens,
        ..feed.unwrap_or_default()
    })
}

fixed!(
    FORMAT_FIELD,
    r"response[_ ]format|json_schema|output_config|structured[ _-]?outputs?",
    "iu"
);
// Words that say the endpoint does not take the field, or its type.
fixed!(
    NOT_TAKEN,
    r"not (?:currently )?(?:supported|available|permitted|allowed)|unsupported|does(?: not|n't) support|is unavailable|unrecogni[sz]ed|unknown (?:parameter|field|name|argument)|must be one of",
    "iu"
);
// A complaint about one caller's schema, which the next caller's may not earn.
fixed!(
    ABOUT_THE_SCHEMA,
    r"invalid (?:json[ _])?schema|format\.schema|json_schema\.schema|additionalProperties|In context=",
    "iu"
);

/// A 400 that names the structured-output field. `status` is the error's numeric `status`. For
/// the probe, whose schema is known to be good.
pub fn names_response_format(status: Option<f64>, message: &str) -> Result<bool, AppError> {
    let threw = |e: sb_js::JsError| AppError::new(e.message);
    Ok(
        http_status_of(status, message).map_err(threw)? == Some(400.0)
            && test(&FORMAT_FIELD, message).map_err(threw)?,
    )
}

/// A 400 saying the endpoint does not take the field: what turns it off for good.
pub fn is_response_format_rejection(status: Option<f64>, message: &str) -> Result<bool, AppError> {
    let threw = |e: sb_js::JsError| AppError::new(e.message);
    Ok(names_response_format(status, message)?
        && test(&NOT_TAKEN, message).map_err(threw)?
        && !test(&ABOUT_THE_SCHEMA, message).map_err(threw)?)
}

/// `provider.capabilities`, with what the original keeps beside the provider in a `WeakMap` and a
/// `WeakSet`: its (seat, model) and whether it refused the structured-output field.
pub struct CapabilityCell {
    base: RefCell<ProviderCapabilities>,
    /// The getter; `None` for a plain property.
    live: RefCell<Option<Live>>,
    identity: RefCell<Option<(String, String)>>,
    refused: Cell<bool>,
}

pub(crate) type Live = Rc<dyn Fn(&ProviderCapabilities) -> Result<ProviderCapabilities, AppError>>;

impl CapabilityCell {
    pub fn new(declared: ProviderCapabilities) -> Self {
        Self {
            base: RefCell::new(declared),
            live: RefCell::new(None),
            identity: RefCell::new(None),
            refused: Cell::new(false),
        }
    }

    /// Reads the property. An `Err` is what the getter throws.
    pub fn read(&self) -> Result<ProviderCapabilities, AppError> {
        let base = self.base.borrow().clone();
        // Not borrowed while the getter runs: what it asks may change this very property.
        let live = self.live.borrow().clone();
        match live {
            Some(live) => live(&base),
            None => Ok(base),
        }
    }

    /// Assigns the property: it replaces what a live reading is computed from.
    pub fn assign(&self, next: ProviderCapabilities) {
        *self.base.borrow_mut() = next;
    }

    /// `liveCapabilities`: compute on each read from what reads now.
    pub(crate) fn make_live(&self, read: Live) -> Result<(), AppError> {
        let base = self.read()?;
        *self.base.borrow_mut() = base;
        *self.live.borrow_mut() = Some(read);
        Ok(())
    }
}

/// The endpoint refused the field: this instance stops sending it, and the roster learns it.
pub fn note_response_format_refused(provider: &CapabilityCell) {
    provider.refused.set(true);
    let identity = provider.identity.borrow().clone();
    if let Some((seat, model)) = identity
        && let Some(on_refused) = FORMAT_REFUSED.with_borrow(Clone::clone)
    {
        on_refused(&seat, &model);
    }
}

pub fn was_response_format_refused(provider: &CapabilityCell) -> bool {
    provider.refused.get()
}

/// For the probe's own instance only: send the field whatever is known, to find out.
pub fn force_response_format(provider: &CapabilityCell) -> Result<(), AppError> {
    let forced = ProviderCapabilities {
        structured_output: Some(true),
        ..provider.read()?
    };
    *provider.live.borrow_mut() = None;
    *provider.base.borrow_mut() = forced;
    Ok(())
}

/// `Math.min`, which keeps NaN and puts -0 under 0.
fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if b < a || (b == a && b.is_sign_negative()) {
        b
    } else {
        a
    }
}

/// `efforts && !efforts.includes(effort)`: a list is searched, text is searched as text, and
/// nothing else has `includes`.
fn leaves_out(efforts: &Value, effort: ReasoningEffort) -> Result<bool, AppError> {
    let threw = || AppError {
        name: "TypeError".to_owned(),
        ..AppError::new("efforts.includes is not a function")
    };
    Ok(match efforts {
        Value::Array(list) => !list.iter().any(|entry| {
            entry
                .as_str()
                .and_then(sb_js::JsString::to_utf8)
                .is_some_and(|entry| entry == effort.as_str())
        }),
        Value::String(text) => {
            !text.is_empty() && !text.to_string_lossy().contains(effort.as_str())
        }
        Value::Undefined | Value::Null | Value::Bool(false) => false,
        Value::Number(n) if *n == 0.0 || n.is_nan() => false,
        _ => return Err(threw()),
    })
}

/// `base` as this model narrows it.
///
/// `cap_from_facts`: the class's output cap is only a guess, so the stated cap replaces it.
/// Every other cap was measured, configured or catalogued, and a fact may only lower it.
pub fn shape_capabilities(
    base: &ProviderCapabilities,
    facts: Option<&ModelShapeFacts>,
    cap_from_facts: bool,
    probed: Option<bool>,
) -> Result<ProviderCapabilities, AppError> {
    if facts.is_none() && probed.is_none() {
        return Ok(base.clone());
    }
    let stated = facts.cloned().unwrap_or_default();
    let mut shaped = base.clone();
    if let Some(cap) = stated.max_output_tokens {
        shaped.max_tokens = if cap_from_facts {
            cap
        } else {
            min(base.max_tokens, cap)
        };
    }
    if let Some(window) = stated.context_window {
        shaped.context_window = Some(min(base.context_window.unwrap_or(window), window));
    }
    shaped.vision = base.vision && stated.supports_vision != Some(false);
    // `base && ...` keeps a base that is absent or false as it is.
    shaped.structured_output = probed.or_else(|| match base.structured_output {
        Some(true) => Some(stated.structured_output != Some(false)),
        other => other,
    });
    if let (Some(effort), Some(efforts)) = (base.reasoning_effort, &stated.reasoning_efforts)
        && leaves_out(efforts, effort)?
    {
        shaped.reasoning_effort = None;
    }
    Ok(shaped)
}

pub fn overlay_model_shape(
    provider: &CapabilityCell,
    seat: &str,
    model: &str,
    cap_from_facts: bool,
) -> Result<(), AppError> {
    *provider.identity.borrow_mut() = Some((seat.to_owned(), model.to_owned()));
    let (seat, model) = (seat.to_owned(), model.to_owned());
    provider.make_live(Rc::new(move |base| {
        let facts = stated_facts(&seat, &model);
        let probed = PROBED_FORMAT
            .with_borrow(Clone::clone)
            .and_then(|format| format(&seat, &model));
        shape_capabilities(base, facts.as_ref(), cap_from_facts, probed)
    }))
}

/// A chain's limits: the primary's cap, the widest window, and what some or every member can do.
fn aggregate(members: &[Rc<CapabilityCell>]) -> Result<ProviderCapabilities, AppError> {
    let all = members
        .iter()
        .map(|member| member.read())
        .collect::<Result<Vec<_>, _>>()?;
    let Some(primary) = all.first() else {
        return Err(AppError {
            name: "TypeError".to_owned(),
            ..AppError::new("Cannot read properties of undefined (reading 'maxTokens')")
        });
    };
    let mut features: Vec<String> = Vec::new();
    for feature in all
        .iter()
        .filter_map(|c| c.special_features.as_ref())
        .flatten()
    {
        if !features.contains(feature) {
            features.push(feature.clone());
        }
    }
    let window = all
        .iter()
        .map(|c| c.context_window.unwrap_or(0.0))
        .fold(f64::NEG_INFINITY, |a, b| -min(-a, -b));
    Ok(ProviderCapabilities {
        max_tokens: primary.max_tokens,
        streaming: all.iter().any(|c| c.streaming),
        structured_streaming: all.iter().any(|c| c.structured_streaming),
        tool_calling: all.iter().all(|c| c.tool_calling),
        vision: all.iter().any(|c| c.vision),
        system_prompt: all.iter().all(|c| c.system_prompt),
        context_window: Some(window),
        thinking_supported: Some(all.iter().any(|c| c.thinking_supported == Some(true))),
        structured_output: None,
        reasoning_effort: None,
        first_response_timeout_ms: None,
        special_features: Some(features),
    })
}

pub fn chain_capabilities(
    chain: &CapabilityCell,
    members: Vec<Rc<CapabilityCell>>,
) -> Result<(), AppError> {
    chain.assign(aggregate(&members)?);
    chain.make_live(Rc::new(move |_| aggregate(&members)))
}

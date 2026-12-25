//! `agents/providers/selection/seat-price.ts`: the price of one model on one seat.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_js::whatwg_url::parse_url;
use sb_values::common::cost_model::{ModelRates, is_flat_fee_provider, is_free_model_id};

use super::model_facts::{LOCAL_PROVIDERS, ModelFacts, feed_model_id};
use crate::agents::providers::provider_identity::provider_record_key;

thread_local! {
    /// The base URL each configured seat was built with, by registry name.
    static SEAT_ENDPOINTS: RefCell<HashMap<String, String>> = RefCell::default();
}

pub fn record_seat_endpoint(seat: &str, base_url: &str) {
    let key = provider_record_key(seat);
    SEAT_ENDPOINTS.with_borrow_mut(|seats| seats.insert(key, base_url.to_owned()));
}

/// `^opencode\d*$`.
fn is_opencode_seat(key: &str) -> bool {
    key.strip_prefix("opencode")
        .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit()))
}

/// OpenCode's Go endpoint is priced by its own feed provider, told apart by the URL path.
fn is_go_endpoint(base_url: Option<&str>) -> bool {
    base_url
        .and_then(|url| parse_url(url, None))
        .is_some_and(|url| url.pathname.split('/').any(|part| part == "go"))
}

/// Which feed provider's rows describe this seat.
pub fn feed_provider_for_seat(seat: &str) -> String {
    let key = provider_record_key(seat);
    if !is_opencode_seat(&key) {
        return key;
    }
    let endpoint = SEAT_ENDPOINTS.with_borrow(|seats| seats.get(&key).cloned());
    if is_go_endpoint(endpoint.as_deref()) {
        "opencode-go".to_owned()
    } else {
        "opencode".to_owned()
    }
}

/// A row of the static catalog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeclaredRow {
    pub provider: String,
    pub input_price_per_million: Option<f64>,
    pub output_price_per_million: Option<f64>,
}

fn rates(input: Option<f64>, output: Option<f64>) -> Option<ModelRates> {
    Some(ModelRates {
        input: input?,
        output: output?,
    })
}

/// The id as asked, then without a release date (`claude-haiku-4-5-20251001`).
fn spellings(model: &str) -> Vec<String> {
    // The ninth character from the end: a date suffix is ASCII.
    let undated = model.char_indices().rev().nth(8).and_then(|(cut, _)| {
        let (head, tail) = model.split_at_checked(cut)?;
        let date = tail.strip_prefix('-')?;
        date.bytes().all(|b| b.is_ascii_digit()).then_some(head)
    });
    match undated {
        Some(undated) => vec![model.to_owned(), undated.to_owned()],
        None => vec![model.to_owned()],
    }
}

pub type FactsLookup<'a> = dyn Fn(&str, &str) -> Option<ModelFacts> + 'a;
pub type DeclaredLookup<'a> = dyn Fn(&str) -> Option<DeclaredRow> + 'a;

/// What the feeds state about `model` on this seat.
pub fn seat_facts(seat: &str, model: &str, facts: &FactsLookup<'_>) -> Option<ModelFacts> {
    let feed_provider = feed_provider_for_seat(seat);
    spellings(model)
        .iter()
        .find_map(|id| facts(&feed_provider, id))
}

pub fn seat_price(
    seat: &str,
    model: &str,
    facts: &FactsLookup<'_>,
    declared: &DeclaredLookup<'_>,
) -> Option<ModelRates> {
    let key = provider_record_key(seat);
    if is_free_model_id(model)
        || LOCAL_PROVIDERS.contains(&key.as_str())
        || is_flat_fee_provider(&key)
    {
        return Some(ModelRates {
            input: 0.0,
            output: 0.0,
        });
    }
    if let Some(listed) = seat_facts(&key, model, facts) {
        return rates(
            listed.input_price_per_million,
            listed.output_price_per_million,
        );
    }
    // The static rows name OpenCode once, whichever account the seat is.
    let family = if is_opencode_seat(&key) {
        "opencode"
    } else {
        key.as_str()
    };
    for id in spellings(feed_model_id(family, model)) {
        let mut ids = vec![id.clone()];
        if family == "opencode" {
            ids.push(format!("opencode/{id}"));
        }
        let row = ids
            .iter()
            .filter_map(|candidate| declared(candidate))
            .find(|row| row.provider == family);
        if let Some(row) = row {
            return rates(row.input_price_per_million, row.output_price_per_million);
        }
    }
    None
}

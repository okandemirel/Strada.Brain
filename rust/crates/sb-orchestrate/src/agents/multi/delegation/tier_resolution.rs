//! `agents/multi/delegation/tier-resolution.ts`: the four delegation tiers as `provider:model`
//! specs: an operator pin, else derived from the model catalog. `blendedPrice`,
//! `isNeverAutoSelected` and `parseTierSpec` are in `sb-providers`.

use std::cmp::Ordering;
use std::collections::HashSet;

use hashlink::LinkedHashMap;
use sb_contracts::agents::multi::delegation::delegation_types::ModelTier;
use sb_js::number::{to_fixed, to_locale_string_en_us};
use sb_providers::agents::multi::delegation::tier_resolution::{
    blended_price, is_never_auto_selected, parse_tier_spec,
};
use sb_providers::agents::providers::model_intelligence::ModelInfo;
use sb_providers::agents::providers::selection::model_facts::LOCAL_PROVIDERS;

/// Tiers in ascending capability order.
pub const TIER_ORDER: [ModelTier; 4] = [
    ModelTier::Local,
    ModelTier::Cheap,
    ModelTier::Standard,
    ModelTier::Premium,
];

/// Blended $/1M ceiling for derived tiers.
pub const MAX_AUTO_DERIVED_BLENDED_PRICE: f64 = 150.0;

/// A 0..1 observed score for a provider's model, `None` without an observation.
pub type BehavioralScoreLookup<'a> = dyn Fn(&str, &str) -> Option<f64> + 'a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TierSource {
    Pin,
    Derived,
    Unresolved,
}

impl TierSource {
    pub fn as_str(self) -> &'static str {
        match self {
            TierSource::Pin => "pin",
            TierSource::Derived => "derived",
            TierSource::Unresolved => "unresolved",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TierDerivation {
    pub tier: ModelTier,
    pub spec: Option<String>,
    pub source: TierSource,
    /// Human-readable, for boot logs and the dashboard.
    pub reason: String,
}

#[derive(Default)]
pub struct ResolveTierMapParams<'a> {
    /// Config values; an empty or absent one means "derive".
    pub configured: &'a [(ModelTier, String)],
    pub catalog: &'a [ModelInfo],
    pub available_providers: &'a [String],
    /// The run's provider chain; empty means no restriction.
    pub chain: &'a [String],
    pub behavioral_score: Option<&'a BehavioralScoreLookup<'a>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolveTierMapResult {
    /// A tier with no viable candidate is left out.
    pub tiers: Vec<(ModelTier, String)>,
    pub derivations: Vec<TierDerivation>,
}

fn price(m: &ModelInfo) -> f64 {
    blended_price(m.input_price_per_million, m.output_price_per_million)
}

// A price that is not a number stays selectable, as `>` answers in the original.
#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn is_selectable(m: &ModelInfo) -> bool {
    !is_never_auto_selected(&m.id) && !(price(m) > MAX_AUTO_DERIVED_BLENDED_PRICE)
}

/// `value.replace(/[-@]\d{4}-?\d{2}-?\d{2}$/, "")`: the leftmost match wins.
fn without_date(id: &str) -> &str {
    let bytes = id.as_bytes();
    for start in 0..bytes.len() {
        if !matches!(bytes.get(start), Some(b'-' | b'@')) {
            continue;
        }
        let mut at = start + 1;
        let digits = |at: &mut usize, count: usize| {
            let end = *at + count;
            let all = bytes
                .get(*at..end)
                .is_some_and(|run| run.iter().all(u8::is_ascii_digit));
            *at = end;
            all
        };
        let dash = |at: &mut usize| {
            if bytes.get(*at) == Some(&b'-') {
                *at += 1;
            }
        };
        let matched = digits(&mut at, 4)
            && {
                dash(&mut at);
                digits(&mut at, 2)
            }
            && {
                dash(&mut at);
                digits(&mut at, 2)
            };
        if matched && at == bytes.len() {
            return id.get(..start).unwrap_or(id);
        }
    }
    id
}

/// `value.replace(/-(latest|preview)$/i, "")`.
fn without_alias(id: &str) -> &str {
    for suffix in ["-latest", "-preview"] {
        // Byte offsets of an ASCII suffix, not a measure of the text.
        #[allow(clippy::disallowed_methods)]
        let cut = id.len().checked_sub(suffix.len());
        if let Some(at) = cut
            && id
                .get(at..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
        {
            return id.get(..at).unwrap_or(id);
        }
    }
    id
}

/// A model id's family: a dated snapshot and its alias are one model.
pub fn family_key(provider: &str, id: &str) -> String {
    let base = without_alias(without_date(id));
    format!(
        "{}:{}",
        sb_js::to_lower_case(provider),
        sb_js::to_lower_case(base)
    )
}

fn is_local(m: &ModelInfo) -> bool {
    LOCAL_PROVIDERS.contains(&sb_js::to_lower_case(&m.provider).as_str()) || price(m) == 0.0
}

/// A value against a soft ceiling, in 0..1.
fn ratio(value: f64, ceiling: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        return 0.0;
    }
    (value / ceiling).min(1.0)
}

fn cheapness(m: &ModelInfo) -> f64 {
    let price = price(m);
    if price <= 0.0 {
        return 1.0;
    }
    1.0 / (1.0 + price / 5.0)
}

fn capability(m: &ModelInfo) -> f64 {
    ratio(m.context_window, 1_000_000.0) * 0.4
        + ratio(m.max_output_tokens, 128_000.0) * 0.2
        + if m.supports_thinking { 0.25 } else { 0.0 }
        + if m.supports_vision { 0.15 } else { 0.0 }
}

/// (capability, cheapness) weights.
fn weights(tier: ModelTier) -> (f64, f64) {
    match tier {
        ModelTier::Local => (0.35, 0.65),
        ModelTier::Cheap => (0.25, 0.75),
        ModelTier::Standard => (0.6, 0.4),
        ModelTier::Premium => (0.55, 0.45),
    }
}

fn observed_weight(tier: ModelTier) -> f64 {
    match tier {
        ModelTier::Premium => 0.15,
        _ => 0.3,
    }
}

fn qualifies(m: &ModelInfo, tier: ModelTier) -> bool {
    m.supports_tool_calling && is_selectable(m) && (is_local(m) == (tier == ModelTier::Local))
}

/// `a - b` as `sort` reads it: a NaN is no order.
fn by(difference: f64) -> Ordering {
    difference.partial_cmp(&0.0).unwrap_or(Ordering::Equal)
}

/// Price rank among the candidates, 0 (cheapest) to 1, by model id.
fn price_percentiles(candidates: &[&ModelInfo]) -> LinkedHashMap<String, f64> {
    let mut sorted = candidates.to_vec();
    sorted.sort_by(|a, b| by(price(a) - price(b)));
    let mut out = LinkedHashMap::new();
    let count = sorted.len();
    for (index, model) in sorted.iter().enumerate() {
        let rank = if count <= 1 {
            1.0
        } else {
            index as f64 / (count - 1) as f64
        };
        out.replace(model.id.clone(), rank);
    }
    out
}

fn score_for(
    m: &ModelInfo,
    tier: ModelTier,
    behavioral_score: Option<&BehavioralScoreLookup<'_>>,
    percentiles: Option<&LinkedHashMap<String, f64>>,
) -> f64 {
    let (capable, cheap) = weights(tier);
    let base = if tier == ModelTier::Premium {
        let percentile = percentiles
            .and_then(|p| p.get(&m.id))
            .copied()
            .unwrap_or(0.0);
        capability(m) * capable + percentile * (1.0 - capable)
    } else {
        capability(m) * capable + cheapness(m) * cheap
    };
    match behavioral_score.and_then(|score| score(&m.provider, &m.id)) {
        Some(observed) if observed.is_finite() => {
            let weight = observed_weight(tier);
            base * (1.0 - weight) + observed * weight
        }
        _ => base,
    }
}

/// Resolves every tier. Pins win; empty tiers are derived from the catalog.
pub fn resolve_tier_map(params: &ResolveTierMapParams<'_>) -> ResolveTierMapResult {
    let chain: HashSet<String> = params
        .chain
        .iter()
        .map(|p| sb_js::to_lower_case(sb_js::trim(p)))
        .filter(|p| !p.is_empty())
        .collect();
    let available: HashSet<String> = params
        .available_providers
        .iter()
        .map(|p| sb_js::to_lower_case(p))
        .filter(|p| chain.is_empty() || chain.contains(p))
        .collect();
    let reachable: Vec<&ModelInfo> = params
        .catalog
        .iter()
        .filter(|m| available.contains(&sb_js::to_lower_case(&m.provider)))
        .collect();

    let mut tiers = Vec::new();
    let mut derivations = Vec::new();
    // Families an earlier tier took, pins included.
    let mut used: HashSet<String> = HashSet::new();

    for tier in TIER_ORDER {
        let pinned = params
            .configured
            .iter()
            .find(|(t, _)| *t == tier)
            .map(|(_, spec)| sb_js::trim(spec))
            .filter(|spec| !spec.is_empty());
        if let Some(pinned) = pinned {
            tiers.push((tier, pinned.to_owned()));
            let parsed = parse_tier_spec(pinned);
            if let Some(spec) = &parsed {
                used.insert(family_key(&spec.provider, &spec.model));
            }
            derivations.push(TierDerivation {
                tier,
                spec: Some(pinned.to_owned()),
                source: TierSource::Pin,
                reason: match parsed {
                    Some(spec) => format!("operator pin ({}:{})", spec.provider, spec.model),
                    None => format!(
                        "operator pin (unparseable spec \"{pinned}\" — passed through verbatim)"
                    ),
                },
            });
            continue;
        }

        let candidates: Vec<&ModelInfo> = reachable
            .iter()
            .copied()
            .filter(|m| qualifies(m, tier))
            .collect();
        if candidates.is_empty() {
            derivations.push(TierDerivation {
                tier,
                spec: None,
                source: TierSource::Unresolved,
                reason: if reachable.is_empty() {
                    "no catalog model belongs to a provider this deployment has credentials for"
                        .to_owned()
                } else {
                    format!(
                        "no reachable model qualifies for the \"{}\" tier",
                        tier.as_str()
                    )
                },
            });
            continue;
        }

        let percentiles = (tier == ModelTier::Premium).then(|| price_percentiles(&candidates));
        let mut scored: Vec<(&ModelInfo, f64)> = candidates
            .iter()
            .map(|model| {
                (
                    *model,
                    score_for(model, tier, params.behavioral_score, percentiles.as_ref()),
                )
            })
            .collect();
        // Descending; ties keep catalog order.
        scored.sort_by(|a, b| by(b.1 - a.1));

        // A model no other tier took, else the best.
        let Some(best) = scored
            .iter()
            .find(|(m, _)| !used.contains(&family_key(&m.provider, &m.id)))
            .or_else(|| scored.first())
            .map(|(model, _)| *model)
        else {
            continue;
        };

        let spec = format!("{}:{}", best.provider, best.id);
        used.insert(family_key(&best.provider, &best.id));
        tiers.push((tier, spec.clone()));
        derivations.push(TierDerivation {
            tier,
            spec: Some(spec),
            source: TierSource::Derived,
            reason: format!(
                "best of {} reachable model(s) for \"{}\" — ctx {}, ${}/1M blended{}",
                candidates.len(),
                tier.as_str(),
                to_locale_string_en_us(best.context_window),
                // A selectable price is at most the ceiling, so it has two decimals.
                to_fixed(price(best), 2).unwrap_or_default(),
                if best.supports_thinking {
                    ", thinking"
                } else {
                    ""
                },
            ),
        });
    }

    ResolveTierMapResult { tiers, derivations }
}

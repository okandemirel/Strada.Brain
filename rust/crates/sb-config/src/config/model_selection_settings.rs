//! `config/model-selection-settings.ts`: the settings about models.

use std::sync::{LazyLock, Mutex, PoisonError};

use sb_js::json::{Object, Value};
use sb_js::number::to_number;
use sb_js::zod::{self, Refinement, Schema};
use sb_js::{JsString, Regex, to_lower_case};
use sb_log::runtime_paths::Env;

use super::config_schema::parse::{int_in, quoted_head, split_list, text, trimmed, units};
use super::config_types::types::services::ModelIntelligenceConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelSelectionMode {
    Auto,
    Off,
}

impl ModelSelectionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ModelSelectionMode::Auto => "auto",
            ModelSelectionMode::Off => "off",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelPin {
    pub seat: String,
    pub model: String,
}

/// The owner's limits on what Brain may choose by itself. A limit that cannot be read stops the
/// boot.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSelectionConfig {
    /// `MODEL_SELECTION`: auto, or off.
    pub mode: ModelSelectionMode,
    /// `MODEL_PINS`: on these seats no model but the pinned one.
    pub pins: Vec<ModelPin>,
    /// `MODEL_EXCLUDE`: model ids or `*` patterns, optionally "seat:"-prefixed.
    pub exclude: Vec<String>,
    /// `MODEL_PRICE_CEILING`: blended $ per million tokens.
    pub price_ceiling: Option<f64>,
    /// `MODEL_PROBES_PER_DAY`: 0 means no probing.
    pub probes_per_day: f64,
}

/// The raw strings, as the environment holds them: the schema's field and the variable.
pub const MODEL_ENV_VARS: [(&str, &str); 9] = [
    ("modelSelection", "MODEL_SELECTION"),
    ("modelPins", "MODEL_PINS"),
    ("modelExclude", "MODEL_EXCLUDE"),
    ("modelPriceCeiling", "MODEL_PRICE_CEILING"),
    ("modelProbesPerDay", "MODEL_PROBES_PER_DAY"),
    ("modelIntelligenceEnabled", "MODEL_INTELLIGENCE_ENABLED"),
    (
        "modelIntelligenceRefreshHours",
        "MODEL_INTELLIGENCE_REFRESH_HOURS",
    ),
    ("modelIntelligenceDbPath", "MODEL_INTELLIGENCE_DB_PATH"),
    (
        "modelIntelligenceProviderSourcesPath",
        "MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH",
    ),
];

/// `modelEnvVars(env)`.
pub fn model_env_vars(env: &Env) -> Object {
    let mut out = Object::new();
    for (field, name) in MODEL_ENV_VARS {
        out.insert(
            field,
            env.get(name)
                .map_or(Value::Undefined, |v| Value::from(v.as_str())),
        );
    }
    out
}

/// `(value ?? "").split(",")...`.
fn entries(value: &Value) -> Vec<JsString> {
    split_list(&units(value))
}

fn pin(entry: &str) -> Option<(String, String)> {
    static PATTERN: LazyLock<Option<Mutex<Regex>>> = LazyLock::new(|| {
        Regex::new(r"^([A-Za-z0-9_-]+):([^\s:]\S*)$", "u")
            .ok()
            .map(Mutex::new)
    });
    let mut pattern = PATTERN
        .as_ref()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let found = pattern.exec(entry).ok().flatten()?;
    let mut groups = found.groups.into_iter().skip(1);
    Some((groups.next().flatten()?, groups.next().flatten()?))
}

fn has_space(entry: &JsString) -> bool {
    entry
        .units()
        .iter()
        .any(|&u| char::from_u32(u32::from(u)).is_some_and(sb_js::is_js_space))
}

/// The fields `enabled` is not among: it takes the schema's own boolean reader.
pub(crate) fn schema_fields() -> Vec<(&'static str, Schema)> {
    vec![
        (
            "modelSelection",
            zod::string().optional().transform(|v, ctx| {
                let mut value = to_lower_case(&trimmed(&v));
                if value.is_empty() {
                    value = "auto".to_owned();
                }
                if value == "auto" || value == "off" {
                    return Value::from(value.as_str());
                }
                ctx.add(format!(
                    "expected auto or off, got {}",
                    quoted_head(&JsString::from(value.as_str()), 20)
                ));
                Value::Undefined
            }),
        ),
        // "seat:model": only the first colon splits, model ids carry their own.
        (
            "modelPins",
            zod::string()
                .optional()
                .transform(|v, ctx: &mut Refinement| {
                    let pins = entries(&v)
                        .iter()
                        .map(|entry| match pin(&entry.to_string_lossy()) {
                            Some((seat, model)) => {
                                let mut out = Object::new();
                                out.insert("seat", to_lower_case(&seat).as_str());
                                out.insert("model", model.as_str());
                                Value::Object(out)
                            }
                            None => {
                                ctx.add(format!(
                                    "expected seat:model, got {}",
                                    quoted_head(entry, 60)
                                ));
                                Value::Undefined
                            }
                        })
                        .collect();
                    Value::Array(pins)
                }),
        ),
        (
            "modelExclude",
            zod::string()
                .optional()
                .transform(|v, ctx: &mut Refinement| {
                    let list = entries(&v)
                        .into_iter()
                        .map(|entry| {
                            if has_space(&entry) {
                                ctx.add(format!(
                                    "an entry cannot hold a space (separate with commas): {}",
                                    quoted_head(&entry, 60)
                                ));
                            }
                            Value::String(entry)
                        })
                        .collect();
                    Value::Array(list)
                }),
        ),
        (
            "modelPriceCeiling",
            zod::string().optional().transform(|v, ctx| {
                let value = match &v {
                    Value::String(_) => trimmed(&v),
                    _ => return Value::Undefined,
                };
                if value.is_empty() {
                    return Value::Undefined;
                }
                let price = to_number(&value);
                if price.is_finite() && price >= 0.0 {
                    return Value::Number(price);
                }
                ctx.add(format!(
                    "expected a price in $ per million tokens, got {}",
                    quoted_head(&JsString::from(value.as_str()), 20)
                ));
                Value::Undefined
            }),
        ),
        (
            "modelProbesPerDay",
            zod::string()
                .transform(|v, _| {
                    let value = sb_js::trim(&text(&v)).to_owned();
                    let value = if value.is_empty() { "3" } else { &value };
                    Value::Number(to_number(value))
                })
                .pipe(zod::number().int().min(0).max(100))
                .prefault("3"),
        ),
        (
            "modelIntelligenceRefreshHours",
            int_in(1.0, 168.0).prefault("24"),
        ),
        (
            "modelIntelligenceDbPath",
            zod::string().default_value(".strada-memory/model-intelligence.db"),
        ),
        (
            "modelIntelligenceProviderSourcesPath",
            zod::string().default_value("src/agents/providers/provider-sources.json"),
        ),
    ]
}

/// The `modelIntelligence` and `modelSelection` sections, from the parsed fields.
pub fn model_config_from(raw: &Object) -> (ModelIntelligenceConfig, ModelSelectionConfig) {
    let string = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .map(JsString::to_string_lossy)
            .unwrap_or_default()
    };
    let number = |key: &str| raw.get(key).and_then(Value::as_number);
    let list = |key: &str| raw.get(key).and_then(Value::as_array).unwrap_or_default();
    let selection = ModelSelectionConfig {
        mode: if string(raw.get("modelSelection")) == "off" {
            ModelSelectionMode::Off
        } else {
            ModelSelectionMode::Auto
        },
        pins: list("modelPins")
            .iter()
            .map(|pin| ModelPin {
                seat: string(pin.get("seat")),
                model: string(pin.get("model")),
            })
            .collect(),
        exclude: list("modelExclude")
            .iter()
            .map(|entry| string(Some(entry)))
            .collect(),
        price_ceiling: number("modelPriceCeiling"),
        probes_per_day: number("modelProbesPerDay").unwrap_or_default(),
    };
    let intelligence = ModelIntelligenceConfig {
        enabled: raw
            .get("modelIntelligenceEnabled")
            .and_then(Value::as_bool)
            .unwrap_or_default(),
        refresh_hours: number("modelIntelligenceRefreshHours").unwrap_or_default(),
        db_path: string(raw.get("modelIntelligenceDbPath")),
        provider_sources_path: string(raw.get("modelIntelligenceProviderSourcesPath")),
    };
    (intelligence, selection)
}

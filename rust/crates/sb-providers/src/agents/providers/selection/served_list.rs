//! `agents/providers/selection/served-list.ts`: how a seat's model list is read. A list that
//! cannot be read is a failure, never a shorter list.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::date;
use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{all, start};

use crate::agents::providers::provider_model_catalog::{
    LoadedModel, LoadedProvider, LoadedProviders,
};
use crate::common::openai_subscription_auth::template;

fn field<'a>(entry: &'a Value, name: &str) -> Option<&'a Value> {
    entry.get(name)
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string_lossy())
}

/// A stated limit or time: 0, `null` and junk are all "not stated".
fn positive(value: Option<f64>) -> Option<f64> {
    value.filter(|n| n.is_finite() && *n > 0.0)
}

fn limit(entry: &Value, name: &str) -> Option<f64> {
    positive(field(entry, name).and_then(Value::as_number))
}

/// An OpenAI-compatible `/models` body: `{data: [...]}`, or a bare array (Together).
pub fn parse_model_list(body: &Value) -> Result<Vec<ServedModel>, AppError> {
    let rows = body
        .as_array()
        .or_else(|| field(body, "data").and_then(Value::as_array));
    let Some(rows) = rows else {
        return Err(AppError::new("the model list has no `data` array"));
    };
    let models: Vec<ServedModel> = rows
        .iter()
        .filter_map(|entry| {
            let id = text(field(entry, "id"))?;
            Some(ServedModel {
                id,
                r#type: text(field(entry, "type")),
                created_at: limit(entry, "created").map(|created| created * 1000.0),
                context_window: limit(entry, "context_length")
                    .or_else(|| limit(entry, "context_window")),
                max_output: limit(entry, "max_completion_tokens")
                    .or_else(|| limit(entry, "max_output_tokens")),
                status: text(field(entry, "status")),
            })
        })
        .collect();
    if !rows.is_empty() && models.is_empty() {
        return Err(AppError::new("the model list has no entry with an id"));
    }
    Ok(models)
}

/// One entry of Anthropic's `GET /v1/models`. An unknown release date is sent as the epoch.
pub fn claude_served_model(row: &Value) -> Result<ServedModel, AppError> {
    let empty = Value::Object(Object::new());
    let entry = if matches!(row, Value::Object(_)) {
        row
    } else {
        &empty
    };
    let string = |name| field(entry, name).map_or_else(|| Ok("undefined".to_owned()), template);
    let lifecycle = text(field(entry, "lifecycle"));
    Ok(ServedModel {
        id: string("id")?,
        r#type: None,
        created_at: positive(Some(date::parse(&string("created_at")?))),
        context_window: limit(entry, "max_input_tokens"),
        max_output: limit(entry, "max_tokens"),
        status: lifecycle.filter(|l| l != "active"),
    })
}

/// `providerFor(seat)`; an `Err` is what it throws.
pub type ProviderFor = Rc<dyn Fn(&str) -> Result<Option<Rc<dyn IAIProvider>>, AppError>>;

fn warn(message: &str, seat: &str, error: Option<&str>) {
    let mut meta = Meta::new();
    meta.insert("seat", seat);
    if let Some(error) = error {
        meta.insert("error", error);
    }
    // A log call never fails its caller.
    let _ = get_logger_safe().warn(message, Some(meta));
}

async fn load_seat(seat: String, provider_for: ProviderFor) -> LoadedProviders {
    let listed = match provider_for(&seat) {
        Ok(Some(provider)) => {
            // The call is made here; a list it already holds is still awaited.
            let listing = start(async move {
                match provider.list_served_models() {
                    Some(list) => list.await.map(Some),
                    None => Ok(None),
                }
            });
            match listing.peek() {
                // A seat that cannot list awaits nothing.
                Some(Ok(None)) => Ok(None),
                _ => listing.await,
            }
        }
        Ok(None) => return Vec::new(),
        Err(error) => Err(error),
    };
    match listed {
        Ok(None) => Vec::new(),
        Ok(Some(models)) if models.is_empty() => {
            warn(
                "Model list names no model; keeping the previous one",
                &seat,
                None,
            );
            Vec::new()
        }
        Ok(Some(models)) => vec![LoadedProvider {
            name: seat,
            models: models.into_iter().map(LoadedModel::Served).collect(),
            label: None,
            default_model: None,
        }],
        Err(error) => {
            warn(
                "Model list not refreshed; keeping the previous one",
                &seat,
                Some(&error.message),
            );
            Vec::new()
        }
    }
}

/// The lists of the seats that are due. A seat that cannot list, fails to list or answers with
/// no model is left out.
pub async fn load_served_lists(
    seats: &[String],
    provider_for: ProviderFor,
    is_due: impl Fn(&str) -> bool,
) -> LoadedProviders {
    let due: Vec<&String> = seats.iter().filter(|seat| is_due(seat)).collect();
    let loading = due
        .into_iter()
        .map(|seat| start(load_seat(seat.clone(), provider_for.clone())))
        .collect();
    all(loading).await.into_iter().flatten().collect()
}

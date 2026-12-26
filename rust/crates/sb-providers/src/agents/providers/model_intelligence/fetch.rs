//! One official source's page.

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_net::net::RequestInit;
use sb_rt::{start, yield_now};

use crate::agents::providers::http::{self, Http};
use crate::agents::providers::js_value::{is_nullish, to_text};
use crate::agents::providers::provider_source_registry::ProviderOfficialSource;
use crate::agents::providers::selection::model_feeds::{fetch_signal, safe_text_parse};

const USER_AGENT: &str = "Strada.Brain/1.0 (+https://github.com/okandemirel/Strada.Brain)";

/// `source.label ?? source.url`.
pub(super) fn label_of(source: &ProviderOfficialSource) -> Value {
    match &source.label {
        Some(label) if !is_nullish(label) => label.clone(),
        _ => Value::String(source.url.clone()),
    }
}

pub(super) async fn official_source_content(
    http: Http,
    source: ProviderOfficialSource,
) -> Result<String, AppError> {
    let signal = fetch_signal()?;
    let init = RequestInit {
        headers: http::headers([("User-Agent", USER_AGENT)]),
        signal: Some(signal.clone()),
        ..RequestInit::default()
    };
    let response = http::fetch(&http, &source.url.to_string_lossy(), init).await?;
    if !response.ok() {
        return Err(AppError::new(format!(
            "HTTP {}",
            sb_js::number::number_to_string(response.status)
        )));
    }
    // `return safeTextParse(...)`: the promise is adopted.
    let label = to_text(&label_of(&source)).to_string_lossy();
    let text = start(async move { safe_text_parse(&response, Some(&signal), &label).await });
    yield_now().await;
    text.await
}

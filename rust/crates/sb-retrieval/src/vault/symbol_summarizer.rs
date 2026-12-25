//! `vault/symbol-summarizer.ts`.

use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, billed_chat,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;

/// The part of a symbol the summary needs.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolInfo {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub start_line: f64,
    pub end_line: f64,
}

/// `Array.prototype.slice`'s bounds.
fn bounds(len: usize, start: f64, end: f64) -> (usize, usize) {
    let at = |n: f64| {
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        let n = if n < 0.0 { len as f64 + n } else { n };
        n.clamp(0.0, len as f64) as usize
    };
    let from = at(start);
    (from, at(end).max(from))
}

/// A sentence or two on the symbol, from a model call billed to `chat`: a user asked for it.
/// Nothing when the lines are blank or the call fails; a failed read fails the call.
pub async fn summarize_symbol(
    provider: Rc<dyn IAIProvider>,
    symbol: &SymbolInfo,
    read_file: impl FnOnce(String) -> LocalFuture<'static, Result<JsString, AppError>>,
) -> Result<Option<JsString>, AppError> {
    let body = sb_rt::start(read_file(symbol.path.clone())).await?;
    let lines: Vec<&[u16]> = body.units().split(|u| *u == u16::from(b'\n')).collect();
    let (from, to) = bounds(lines.len(), symbol.start_line - 1.0, symbol.end_line);
    let mut content = lines
        .get(from..to)
        .unwrap_or_default()
        .join(&u16::from(b'\n'));
    content.truncate(4000);

    if sb_js::trim_units(&content).is_empty() {
        return Ok(None);
    }

    let mut prompt = JsString::from(
        format!(
            "Summarize this {} `{}` in 1-2 sentences. Focus on its purpose and behavior. Be concise.\n\n",
            symbol.kind, symbol.name
        )
        .as_str(),
    );
    prompt.push(&JsString::from_units(content));

    let billing = ProviderCallBilling::Ownerless(OwnerlessBilling {
        purpose: "vault-symbol-summary".to_owned(),
        ownerless: BudgetSource::Chat,
        campaign_id: None,
        served: None,
    });
    let response = billed_chat(
        provider,
        billing,
        JsString::new(),
        vec![ConversationMessage::User(UserMessage {
            content: UserContent::Text(prompt),
        })],
        Vec::new(),
        None,
    )
    .await;
    Ok(response.ok().and_then(|response| {
        let mut summary = sb_js::trim_units(response.text.units()).to_vec();
        summary.truncate(300);
        (!summary.is_empty()).then(|| JsString::from_units(summary))
    }))
}

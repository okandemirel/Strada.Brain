//! `agents/providers/fallback-chain-vision.ts`: what a chain does with a request that carries
//! an image.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::Value;
use sb_log::{Meta, get_logger};
use sb_values::common::cost_model::is_free_seat;

use crate::agents::providers::fallback_chain::ChainAttemptMeta;
use crate::agents::providers::provider_health::ProviderHealthRegistry;

/// Image blocks the user turns of a conversation carry.
pub fn count_images(messages: &[ConversationMessage]) -> usize {
    messages
        .iter()
        .filter_map(|msg| match msg {
            ConversationMessage::User(UserMessage {
                content: UserContent::Blocks(blocks),
            }) => Some(blocks),
            _ => None,
        })
        .flatten()
        .filter(|block| matches!(block, MessageContent::Image { .. }))
        .count()
}

fn info(message: String, meta: Meta) -> Result<(), AppError> {
    get_logger()
        .map_err(|e| AppError::new(e.to_string()))?
        .info(message, Some(meta))
        .map_err(|e| AppError::new(e.message))
}

/// The order a chain asks its members in: for a request with an image, the ones that can see
/// it first, the blind ones behind them.
pub fn image_first_order(
    members: &[Rc<dyn IAIProvider>],
    meta: &[ChainAttemptMeta],
    messages: &[ConversationMessage],
    label: &str,
    health: &ProviderHealthRegistry,
) -> Result<Vec<usize>, AppError> {
    let in_chain_order: Vec<usize> = (0..members.len()).collect();
    if count_images(messages) == 0 {
        return Ok(in_chain_order);
    }
    let vision: Vec<bool> = members.iter().map(|m| m.capabilities().vision).collect();
    let (seeing, blind): (Vec<usize>, Vec<usize>) = in_chain_order
        .iter()
        .copied()
        .partition(|i| vision.get(*i) == Some(&true));
    let (Some(&first_seeing), Some(&first_blind)) = (seeing.first(), blind.first()) else {
        return Ok(in_chain_order);
    };
    if first_seeing < first_blind {
        return Ok(in_chain_order);
    }
    let name = |i: usize| members.get(i).map(|m| m.name()).unwrap_or_default();
    let live: Vec<usize> = seeing
        .iter()
        .copied()
        .filter(|i| health.is_available(&name(*i)))
        .collect();
    if let Some(&first_live) = live.first()
        && first_blind < first_live
    {
        // Seat, model and whether a call on it is free.
        let seat_of = |i: usize| {
            let provider = meta.get(i).map_or_else(|| name(i), |m| m.provider.clone());
            let model = meta
                .get(i)
                .map(|m| m.model.clone())
                .filter(|m| !m.is_empty());
            (provider, model)
        };
        let seen = live
            .iter()
            .map(|i| {
                let (provider, model) = seat_of(*i);
                let mut seat = sb_js::json::Object::new();
                seat.insert("provider", provider.as_str());
                let paid = !is_free_seat(&provider, model.as_deref());
                if let Some(model) = model {
                    seat.insert("model", model.as_str());
                }
                seat.insert("paid", paid);
                Value::Object(seat)
            })
            .collect();
        let skipped = blind
            .iter()
            .filter(|i| **i < first_live)
            .map(|i| Value::from(seat_of(*i).0.as_str()))
            .collect();
        let mut line = Meta::new();
        line.insert("seeing", Value::Array(seen));
        line.insert("skipped", Value::Array(skipped));
        info(
            format!(
                "Request carries an image; vision-capable seats go ahead of the blind ones ({label})"
            ),
            line,
        )?;
    }
    Ok(seeing.into_iter().chain(blind).collect())
}

/// The messages as `provider` can take them: image blocks removed when it cannot see.
pub fn strip_images_for(
    messages: Vec<ConversationMessage>,
    provider: &dyn IAIProvider,
    model: Option<&str>,
    label: &str,
) -> Result<Vec<ConversationMessage>, AppError> {
    if provider.capabilities().vision {
        return Ok(messages);
    }
    let removed = count_images(&messages);
    if removed == 0 {
        return Ok(messages);
    }
    let mut meta = Meta::new();
    meta.insert("provider", provider.name());
    if let Some(model) = model.filter(|m| !m.is_empty()) {
        meta.insert("model", model);
    }
    meta.insert("imagesRemoved", removed as f64);
    get_logger()
        .map_err(|e| AppError::new(e.to_string()))?
        .warn(
            format!(
                "Image removed: the member answering cannot see it and runs without it ({label})"
            ),
            Some(meta),
        )
        .map_err(|e| AppError::new(e.message))?;
    Ok(messages
        .into_iter()
        .map(|msg| match msg {
            ConversationMessage::User(UserMessage {
                content: UserContent::Blocks(blocks),
            }) => {
                let mut kept: Vec<MessageContent> = blocks
                    .into_iter()
                    .filter(|block| !matches!(block, MessageContent::Image { .. }))
                    .collect();
                let content = match (kept.len(), kept.first_mut()) {
                    (0, _) => UserContent::Text(
                        "[image removed — provider does not support vision]".into(),
                    ),
                    (1, Some(MessageContent::Text { text })) => {
                        UserContent::Text(std::mem::take(text))
                    }
                    _ => UserContent::Blocks(kept),
                };
                ConversationMessage::User(UserMessage { content })
            }
            other => other,
        })
        .collect())
}

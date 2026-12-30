//! The worker-prologue personalization: the user's profile, persona, autonomous-mode restore and
//! the prompt's embedding.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousDefaultOptions, UserProfile, resolve_autonomous_mode_with_default,
};
use sb_rt::{date_now, start};
use sb_security::security::dm_policy::AutonomousPreferences;

use super::deps::SetupDeps;

#[derive(Clone)]
pub struct Personalization {
    pub profile: Option<UserProfile>,
    pub persona_content: Option<JsString>,
    pub pre_computed_embedding: Option<Vec<f64>>,
}

pub async fn resolve_persona_content(
    deps: Rc<dyn SetupDeps>,
    profile: Option<UserProfile>,
) -> Result<Option<JsString>, AppError> {
    let persona = profile
        .map(|p| p.active_persona)
        .filter(|p| !p.is_empty() && p != "default");
    if let Some(persona) = persona
        && let Some(loader) = deps.soul_loader()
    {
        let content = start(loader.get_profile_content(persona))
            .await
            .map_err(|e| AppError::new(e.to_string()))?;
        return Ok(content.map(|c| JsString::from(c.as_str())));
    }
    Ok(None)
}

pub async fn load_run_personalization(
    deps: Rc<dyn SetupDeps>,
    chat_id: String,
    identity_key: String,
    query_text: JsString,
    user_id: Option<String>,
    channel_type: Option<String>,
) -> Result<Personalization, AppError> {
    let store = deps.setup_profile_store();
    let read = || match &store {
        Some(store) => store.get_profile(&identity_key),
        None => Ok(None),
    };
    let mut profile = read()?;
    if let Some(store) = &store
        && profile.is_some()
    {
        let manager = deps.session_manager();
        let touch = format!("touch:{identity_key}");
        let last_touch = manager
            .persist_time_map()
            .borrow()
            .get(&touch)
            .copied()
            .unwrap_or(0.0);
        if date_now() - last_touch > 60_000.0 {
            store.touch_last_seen(&identity_key)?;
            manager
                .persist_time_map()
                .borrow_mut()
                .insert(touch, date_now());
        }
    }
    // The caller's channel, so a directive sentence is judged by who said it.
    start(deps.maybe_update_user_profile_from_prompt(
        chat_id.clone(),
        identity_key.clone(),
        query_text.clone(),
        user_id.clone(),
        channel_type,
    ))
    .await?;
    profile = read()?.or(profile);

    if let Some(policy) = deps.dm_policy()
        && let Some(store) = &store
    {
        // The original awaits a function that awaits nothing; a failure is not fatal.
        let defaults = AutonomousDefaultOptions {
            enabled: deps.autonomous_default_enabled(),
            hours: deps.autonomous_default_hours(),
            now: None,
        };
        let store = Rc::clone(store);
        let key = identity_key.clone();
        let restored = start(async move {
            resolve_autonomous_mode_with_default(store.autonomous_modes(), &key, Some(defaults))
                .await
        });
        if let Ok(state) = restored.await {
            policy.init_from_profile(
                &chat_id,
                AutonomousPreferences {
                    autonomous_mode: state.enabled,
                    autonomous_expires_at: state.expires_at.filter(|_| state.enabled),
                },
                user_id.as_deref(),
            );
        }
    }

    let mut pre_computed_embedding = None;
    if let Some(embedder) = deps.embedding_provider()
        && !query_text.is_empty()
    {
        // An embedding failure is not fatal: later steps embed on demand.
        let text = query_text.clone();
        if let Ok(batch) = start(async move { embedder.embed(vec![text]).await }).await {
            pre_computed_embedding = batch.embeddings.into_iter().next();
        }
    }

    let persona_content = start(resolve_persona_content(deps, profile.clone())).await?;

    Ok(Personalization {
        profile,
        persona_content,
        pre_computed_embedding,
    })
}

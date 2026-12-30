//! `dashboard/server-personality-routes.ts`: the soul profiles, the per-user persona and
//! autonomous mode.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::{len16, trim};
use sb_memory::memory::unified::user_profile_store::{
    AutonomousDefaultOptions, AutonomousModeStore, resolve_autonomous_mode_with_default,
};
use sb_rt::{Thrown, date_now, detach, start};

use super::json_body::read_json_body;
use super::route_segment::safe_decode_segment;
use super::server_daemon_control_routes::COMMAND_BODY_MAX_BYTES;
use super::server_daemon_routes::truthy;
use super::server_types::{
    DASHBOARD_IDENTITY_MAX_LENGTH, DashboardSoulLoader, DashboardUserProfileStore, RouteContext,
    SYSTEM_PROFILES, is_dashboard_identity_part_too_long, is_profile_name, object,
    resolve_dashboard_identity_key, search_params, send_json, send_json_error,
};
use crate::channels::web::transport::http::{Exchange, Response};

const PROFILE_BODY_MAX_BYTES: usize = 12_288;
const MAX_CONTENT_LENGTH: usize = 10_240;
const AUTONOMOUS_PATH: &str = "/api/user/autonomous";

/// The path a route matches is the path that was authorized: compared exactly.
fn canonical_path(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

fn too_long(res: &Response) {
    let error = format!("Identity values too long (max {DASHBOARD_IDENTITY_MAX_LENGTH} chars)");
    send_json_error(res, 400, &error);
}

fn texts(items: &[String]) -> Value {
    Value::Array(items.iter().map(|t| Value::from(t.clone())).collect())
}

/// A member that is a string.
fn string(parsed: &Value, name: &str) -> Option<String> {
    let member = parsed.as_object().and_then(|body| body.get(name));
    member.and_then(Value::as_str).map(|s| s.to_string_lossy())
}

/// Reads a body and hands it on when it is truthy. `then` gives the rest of the work.
fn with_parsed<F, Fut>(ex: &Exchange, max_bytes: usize, then: F)
where
    F: FnOnce(Value, Response) -> Fut + 'static,
    Fut: Future<Output = Result<(), Thrown>> + 'static,
{
    let ex = ex.clone();
    detach("personality body", async move {
        match read_json_body(&ex.body, &ex.res, max_bytes)
            .await
            .filter(truthy)
        {
            Some(parsed) => then(parsed, ex.res.clone()).await,
            None => Ok(()),
        }
    });
}

fn no_loader(res: &Response) {
    send_json_error(res, 501, "Soul loader not available");
}

/// Tries to handle a personality or user route. True when it was handled.
pub fn handle_personality_routes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    let res = &ex.res;
    let get = method == "GET";
    let post = method == "POST";

    if (url == "/api/personality" || url.starts_with("/api/personality?")) && get {
        personality(url, res, ctx)?;
    } else if post && url == "/api/personality/profiles" {
        match ctx.soul_loader.clone() {
            Some(loader) => create_profile(ex, loader),
            None => no_loader(res),
        }
    } else if method == "DELETE" && url.starts_with("/api/personality/profiles/") {
        match ctx.soul_loader.clone() {
            Some(loader) => delete_profile(url, res, loader),
            None => no_loader(res),
        }
    } else if post && url == "/api/personality/switch" {
        match ctx.soul_loader.clone() {
            Some(loader) => switch(ex, loader, ctx.user_profile_store.clone()),
            None => no_loader(res),
        }
    } else if (get || post) && canonical_path(url) == AUTONOMOUS_PATH {
        autonomous(url, post, ex, ctx);
    } else {
        return Ok(false);
    }
    Ok(true)
}

fn personality(url: &str, res: &Response, ctx: &RouteContext) -> Result<(), AppError> {
    let Some(loader) = &ctx.soul_loader else {
        send_json(res, &object([("personality", Value::Null)]), 200);
        return Ok(());
    };
    let mut active = loader.get_active_profile()?;
    let chat_id = search_params(url).get("chatId").map(str::to_owned);
    if let Some(chat_id) = chat_id.filter(|c| !c.is_empty())
        && let Some(store) = &ctx.user_profile_store
        && let Some(profile) = store.get_profile(&chat_id)
    {
        let profile = profile.map_err(|e| AppError::new(e.to_string()))?;
        if let Some(persona) = profile.map(|p| p.active_persona)
            && !persona.is_empty()
            && persona != "default"
        {
            active = persona;
        }
    }
    let content = loader.get_content()?;
    let profiles = loader.get_profiles()?;
    let mut overrides = Object::new();
    for (channel, profile) in loader.get_channel_overrides()? {
        overrides.insert(channel, profile);
    }
    let personality = object([
        ("content", content.into()),
        ("activeProfile", active.into()),
        ("profiles", texts(&profiles)),
        ("channelOverrides", Value::Object(overrides)),
    ]);
    send_json(res, &object([("personality", personality)]), 200);
    Ok(())
}

fn create_profile(ex: &Exchange, loader: Rc<dyn DashboardSoulLoader>) {
    with_parsed(ex, PROFILE_BODY_MAX_BYTES, |parsed, res| async move {
        let name = string(&parsed, "name").unwrap_or_default();
        let name = trim(&name).to_owned();
        let content = parsed
            .as_object()
            .and_then(|body| body.get("content"))
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default();
        if !is_profile_name(&name) {
            let error = "Invalid profile name (alphanumeric, dash, underscore only)";
            send_json_error(&res, 400, error);
            return Ok(());
        }
        if SYSTEM_PROFILES.contains(&name.as_str()) {
            let error = format!("Cannot create a profile named '{name}' — it is a system profile");
            send_json_error(&res, 400, &error);
            return Ok(());
        }
        if content.is_empty() || content.len() > MAX_CONTENT_LENGTH {
            send_json_error(&res, 400, "Content must be non-empty and at most 10KB");
            return Ok(());
        }
        let saved = start(loader.save_profile(name.clone(), content.to_string_lossy()))
            .await
            .and_then(|success| success.then(|| loader.get_profiles()).transpose());
        match saved {
            Ok(Some(profiles)) => {
                let body = object([
                    ("success", Value::Bool(true)),
                    ("profile", name.into()),
                    ("profiles", texts(&profiles)),
                ]);
                send_json(&res, &body, 200);
            }
            Ok(None) => send_json_error(&res, 500, "Failed to save profile"),
            Err(error) => send_json_error(&res, 500, &error.message),
        }
        Ok(())
    });
}

fn delete_profile(url: &str, res: &Response, loader: Rc<dyn DashboardSoulLoader>) {
    let rest = url
        .strip_prefix("/api/personality/profiles/")
        .unwrap_or_default();
    let segment = canonical_path(rest);
    let Some(name) = safe_decode_segment(segment).filter(|n| is_profile_name(n)) else {
        send_json_error(res, 400, "Invalid profile name");
        return;
    };
    if SYSTEM_PROFILES.contains(&name.as_str()) {
        let error = format!("Cannot delete system profile '{name}'");
        send_json_error(res, 400, &error);
        return;
    }
    let res = res.clone();
    detach("profile delete", async move {
        let deleted = start(loader.delete_profile(name.clone()))
            .await
            .and_then(|success| success.then(|| loader.get_profiles()).transpose());
        match deleted {
            Ok(Some(profiles)) => {
                let body = object([
                    ("success", Value::Bool(true)),
                    ("profiles", texts(&profiles)),
                ]);
                send_json(&res, &body, 200);
            }
            Ok(None) => {
                let error = format!("Profile '{name}' not found or could not be deleted");
                send_json_error(&res, 404, &error);
            }
            Err(error) => send_json_error(&res, 500, &error.message),
        }
        Ok(())
    });
}

fn switch(
    ex: &Exchange,
    loader: Rc<dyn DashboardSoulLoader>,
    store: Option<Rc<dyn DashboardUserProfileStore>>,
) {
    with_parsed(ex, COMMAND_BODY_MAX_BYTES, |parsed, res| async move {
        let member = |name: &str| string(&parsed, name).map(|s| trim(&s).to_owned());
        let profile = member("profile").unwrap_or_default();
        if !is_profile_name(&profile) {
            send_json_error(&res, 400, "Invalid profile name");
            return Ok(());
        }
        // A persistable identity, as the autonomous routes resolve it.
        let chat_id = member("chatId").unwrap_or_default();
        let user_id = member("userId");
        let conversation_id = member("conversationId");
        if len16(&chat_id) > DASHBOARD_IDENTITY_MAX_LENGTH
            || is_dashboard_identity_part_too_long(user_id.as_deref())
            || is_dashboard_identity_part_too_long(conversation_id.as_deref())
        {
            too_long(&res);
            return Ok(());
        }
        let identity_key = resolve_dashboard_identity_key(
            &chat_id,
            user_id.as_deref(),
            conversation_id.as_deref(),
        );
        if let Err(error) = switch_persona(&res, loader.as_ref(), store, &identity_key, &profile) {
            send_json_error(&res, 500, &error.message);
        }
        Ok(())
    });
}

/// Sets the persona of one user only; no global change.
fn switch_persona(
    res: &Response,
    loader: &dyn DashboardSoulLoader,
    store: Option<Rc<dyn DashboardUserProfileStore>>,
    identity_key: &str,
    profile: &str,
) -> Result<(), AppError> {
    let available = loader.get_profiles()?;
    if !available.iter().any(|a| a == profile) {
        let error = format!(
            "Profile '{profile}' not found. Available: {}",
            available.join(", ")
        );
        send_json_error(res, 400, &error);
        return Ok(());
    }
    // Without an identity to persist under, the switch would be a silent no-op.
    let set = store
        .filter(|_| !identity_key.is_empty())
        .and_then(|store| store.set_active_persona(identity_key, profile));
    let Some(set) = set else {
        let error = "Cannot switch persona without a persistable identity (provide chatId, userId, or conversationId)";
        send_json_error(res, 400, error);
        return Ok(());
    };
    set?;
    let body = object([
        ("success", Value::Bool(true)),
        ("activeProfile", profile.into()),
    ]);
    send_json(res, &body, 200);
    Ok(())
}

fn autonomous(url: &str, post: bool, ex: &Exchange, ctx: &Rc<RouteContext>) {
    let res = &ex.res;
    let Some(store) = ctx.user_profile_store.clone() else {
        send_json_error(res, 501, "User profile store not available");
        return;
    };
    let params = search_params(url);
    let user_id = params.get("userId").map(str::to_owned);
    let conversation_id = params.get("conversationId").map(str::to_owned);
    let Some(chat_id) = params.get("chatId").filter(|c| !c.is_empty()) else {
        send_json_error(res, 400, "Missing required query parameter: chatId");
        return;
    };
    if len16(chat_id) > DASHBOARD_IDENTITY_MAX_LENGTH
        || is_dashboard_identity_part_too_long(user_id.as_deref())
        || is_dashboard_identity_part_too_long(conversation_id.as_deref())
    {
        too_long(res);
        return;
    }
    let identity_key =
        resolve_dashboard_identity_key(chat_id, user_id.as_deref(), conversation_id.as_deref());
    if post {
        set_autonomous(ex, store, identity_key);
    } else {
        read_autonomous(res, ctx, store, identity_key);
    }
}

fn read_autonomous(
    res: &Response,
    ctx: &RouteContext,
    store: Rc<dyn DashboardUserProfileStore>,
    identity_key: String,
) {
    let (enabled, hours) = (ctx.get_autonomous_defaults)();
    let defaults = AutonomousDefaultOptions {
        enabled,
        hours,
        now: None,
    };
    let res = res.clone();
    detach("autonomous mode", async move {
        let store: &dyn AutonomousModeStore = store.as_ref();
        match resolve_autonomous_mode_with_default(store, &identity_key, Some(defaults)).await {
            Ok(state) => {
                let mut body = Object::new();
                body.insert("enabled", Value::Bool(state.enabled));
                if let Some(at) = state.expires_at {
                    body.insert("expiresAt", at);
                }
                if let Some(remaining) = state.remaining_ms {
                    body.insert("remainingMs", remaining);
                }
                send_json(&res, &Value::Object(body), 200);
            }
            Err(error) => send_json_error(&res, 500, &error.to_string()),
        }
        Ok(())
    });
}

fn set_autonomous(ex: &Exchange, store: Rc<dyn DashboardUserProfileStore>, identity_key: String) {
    with_parsed(ex, COMMAND_BODY_MAX_BYTES, move |parsed, res| async move {
        let member = |name: &str| parsed.as_object().and_then(|body| body.get(name));
        let Some(Value::Bool(enabled)) = member("enabled") else {
            send_json_error(&res, 400, "Missing required field: enabled (boolean)");
            return Ok(());
        };
        let enabled = *enabled;
        let hours = member("durationHours")
            .filter(|h| !matches!(h, Value::Null | Value::Undefined))
            .or_else(|| member("hours"));
        let hours = match hours {
            None | Some(Value::Undefined) => None,
            Some(Value::Number(hours)) if !(*hours < 1.0 || *hours > 168.0) => Some(*hours),
            Some(_) => {
                send_json_error(&res, 400, "hours must be between 1 and 168");
                return Ok(());
            }
        };
        let expires_at = hours
            .filter(|h| *h > 0.0)
            .map(|h| date_now() + h * 3_600_000.0);
        let set = store.set_autonomous_mode(&identity_key, enabled, expires_at);
        match start(set).await {
            Ok(()) => {
                let body = object([
                    ("success", Value::Bool(true)),
                    ("enabled", Value::Bool(enabled)),
                    ("expiresAt", expires_at.map_or(Value::Null, Value::from)),
                ]);
                send_json(&res, &body, 200);
            }
            Err(error) => send_json_error(&res, 500, &error.to_string()),
        }
        Ok(())
    });
}

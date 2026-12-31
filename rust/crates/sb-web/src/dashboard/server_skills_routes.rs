//! `dashboard/server-skills-routes.ts`: the installed skills, the registry, install, enable
//! and disable.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_extensions::skills::skill_config::set_skill_enabled;
use sb_extensions::skills::skill_installer::{install_skill_from_repo, is_valid_skill_name};
use sb_extensions::skills::skill_registry_client::{fetch_registry, search_registry};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Thrown, detach};

use super::json_body::read_json_body;
use super::json_views;
use super::route_segment::safe_decode_segment;
use super::server_daemon_control_routes::COMMAND_BODY_MAX_BYTES;
use super::server_daemon_routes::{template, truthy};
use super::server_types::{
    Machine, RouteContext, object, search_params, send_json, send_json_error,
};
use crate::channels::web::transport::http::{Exchange, Response};

/// Members of `Object.prototype`: `registry.skills[name]` finds them on any object.
const INHERITED: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

fn type_error(message: String) -> AppError {
    let mut error = AppError::new(message);
    error.name = "TypeError".to_owned();
    error
}

/// The members a spread or `Object.entries` finds on a value.
fn own_members(value: &Value) -> Vec<(JsString, Value)> {
    match value {
        Value::Object(members) => members
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(at, item)| (JsString::from(at.to_string()), item.clone()))
            .collect(),
        Value::String(text) => text
            .units()
            .iter()
            .enumerate()
            .map(|(at, unit)| {
                (
                    JsString::from(at.to_string()),
                    Value::from(JsString::from_units(vec![*unit])),
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `registry.skills` for a registry read.
fn skills_of<'a>(registry: &'a Value, reading: &str) -> Result<Option<&'a Value>, AppError> {
    match registry {
        Value::Null => Err(type_error(format!(
            "Cannot read properties of null (reading '{reading}')"
        ))),
        Value::Undefined => Err(type_error(format!(
            "Cannot read properties of undefined (reading '{reading}')"
        ))),
        _ => Ok(registry.as_object().and_then(|o| o.get("skills"))),
    }
}

/// Tries to handle a skills route. True when it was handled.
pub fn handle_skills_routes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    if !url.starts_with("/api/skills") {
        return Ok(false);
    }
    let res = &ex.res;
    let get = method == "GET";
    let post = method == "POST";

    if url == "/api/skills" && get {
        let entries = match &ctx.skill_manager {
            Some(manager) => manager.get_entries()?,
            None => Vec::new(),
        };
        let entries = entries.iter().map(json_views::skill_entry).collect();
        send_json(res, &object([("skills", Value::Array(entries))]), 200);
        return Ok(true);
    }

    let Some(machine) = ctx.machine.clone() else {
        return Ok(false);
    };
    if url.starts_with("/api/skills/registry") && get {
        registry(url, res, ctx, machine);
        return Ok(true);
    }
    if url == "/api/skills/install" && post {
        install(ex, machine);
        return Ok(true);
    }

    let named = |verb: &str| {
        url.strip_prefix("/api/skills/")
            .and_then(|rest| rest.strip_suffix(verb))
            .filter(|name| !name.is_empty() && !name.contains('/'))
    };
    for (verb, enabled, word) in [
        ("/enable", true, "enabled"),
        ("/disable", false, "disabled"),
    ] {
        let Some(segment) = named(verb).filter(|_| post) else {
            continue;
        };
        let Some(name) = safe_decode_segment(segment).filter(|n| is_valid_skill_name(n)) else {
            send_json_error(res, 400, "Invalid skill name");
            return Ok(true);
        };
        set_enabled(res, &machine, name, enabled, word);
        return Ok(true);
    }
    Ok(false)
}

/// Rewrites the skills config only; the running manager keeps its entries until a restart,
/// and the reply says so.
fn set_enabled(res: &Response, machine: &Machine, name: String, enabled: bool, word: &'static str) {
    let pending = sb_rt::start(set_skill_enabled(
        machine.world.clone(),
        name.clone(),
        enabled,
    ));
    let res = res.clone();
    detach("skill config", async move {
        match pending.await {
            Ok(()) => {
                let message = format!("Skill \"{name}\" will be {word} on the next restart.");
                let body = object([
                    ("success", Value::Bool(true)),
                    ("appliesOnRestart", Value::Bool(true)),
                    ("message", message.into()),
                ]);
                send_json(&res, &body, 200);
            }
            Err(error) => send_json_error(&res, 500, &error.to_string()),
        }
        Ok(())
    });
}

fn registry(url: &str, res: &Response, ctx: &Rc<RouteContext>, machine: Machine) {
    let params = search_params(url);
    let query = params.get("q").unwrap_or_default().to_owned();
    let refresh = params.get("refresh") == Some("true");
    let (res, ctx) = (res.clone(), ctx.clone());
    detach("skill registry", async move {
        let registry = sb_rt::start(fetch_registry(
            machine.world,
            machine.registry_fetch,
            refresh,
        ))
        .await;
        match cross_reference(&registry, &query, &ctx) {
            Ok(skills) => {
                let body = object([("skills", Value::Array(skills))]);
                send_json(&res, &body, 200);
            }
            Err(error) => send_json_error(&res, 500, &error.message),
        }
        Ok(())
    });
}

/// The registry's matches, each marked when it is installed.
fn cross_reference(
    registry: &Value,
    query: &str,
    ctx: &RouteContext,
) -> Result<Vec<Value>, AppError> {
    let results = if query.is_empty() {
        match skills_of(registry, "skills")? {
            None | Some(Value::Null | Value::Undefined) => {
                return Err(type_error(
                    "Cannot convert undefined or null to object".to_owned(),
                ));
            }
            Some(skills) => own_members(skills),
        }
    } else {
        search_registry(registry, query)
            .map_err(|e| AppError::new(e.to_string()))?
            .into_iter()
            .map(|(name, entry)| (JsString::from(name), entry))
            .collect()
    };
    let installed: HashSet<JsString> = match &ctx.skill_manager {
        Some(manager) => manager
            .get_entries()?
            .into_iter()
            .map(|e| JsString::from(e.manifest.name))
            .collect(),
        None => HashSet::new(),
    };
    Ok(results
        .into_iter()
        .map(|(name, entry)| {
            let mut out = Object::new();
            out.insert("name", name.clone());
            for (key, value) in own_members(&entry) {
                out.insert(key, value);
            }
            out.insert("installed", Value::Bool(installed.contains(&name)));
            Value::Object(out)
        })
        .collect())
}

fn install(ex: &Exchange, machine: Machine) {
    let ex = ex.clone();
    detach("skill install", async move {
        let res = &ex.res;
        let Some(parsed) = read_json_body(&ex.body, res, COMMAND_BODY_MAX_BYTES).await else {
            return Ok(());
        };
        if !truthy(&parsed) {
            return Ok(());
        }
        if let Err(error) = install_named(res, machine, &parsed).await {
            send_json_error(res, 500, &error.message);
        }
        Ok::<(), Thrown>(())
    });
}

async fn install_named(res: &Response, machine: Machine, parsed: &Value) -> Result<(), AppError> {
    let field = |name: &str| parsed.as_object().and_then(|body| body.get(name));
    let Some(name) = field("name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
    else {
        send_json_error(res, 400, "name is required");
        return Ok(());
    };
    let name = name.to_string_lossy();
    if !is_valid_skill_name(&name) {
        send_json_error(res, 400, "Invalid skill name");
        return Ok(());
    }

    // One `String()` cannot convert is no HTTPS URL either, which is all the installer says.
    let url_text = |repo: &Value| template(repo).unwrap_or_default().to_string_lossy();
    let repo_url = match field("repo").filter(|repo| truthy(repo)) {
        Some(repo) => url_text(repo),
        None => {
            let registry = sb_rt::start(fetch_registry(
                machine.world.clone(),
                machine.registry_fetch.clone(),
                false,
            ))
            .await;
            let skills = skills_of(&registry, "skills")?;
            let skills = match skills {
                None => {
                    return Err(type_error(format!(
                        "Cannot read properties of undefined (reading '{name}')"
                    )));
                }
                Some(Value::Null) => {
                    return Err(type_error(format!(
                        "Cannot read properties of null (reading '{name}')"
                    )));
                }
                Some(skills) => skills,
            };
            let entry = skills.as_object().and_then(|o| o.get(name.as_str()));
            let entry = entry.filter(|entry| truthy(entry));
            match entry {
                Some(entry) => {
                    let repo = entry.as_object().and_then(|e| e.get("repo"));
                    url_text(repo.unwrap_or(&Value::Undefined))
                }
                None if INHERITED.contains(&name.as_str()) => "undefined".to_owned(),
                None => {
                    let error = format!("Skill \"{name}\" not found in registry");
                    send_json_error(res, 404, &error);
                    return Ok(());
                }
            }
        }
    };

    let result = sb_rt::start(install_skill_from_repo(
        machine.world,
        name.clone(),
        repo_url,
    ))
    .await
    .map_err(|e| AppError::new(e.to_string()))?;
    if !result.success {
        let taken = result
            .error
            .as_ref()
            .is_some_and(|e| e.to_string_lossy().contains("already installed"));
        let error = result
            .error
            .unwrap_or_else(|| JsString::from("Installation failed"));
        let body = object([("error", error.into())]);
        send_json(res, &body, if taken { 409 } else { 500 });
        return Ok(());
    }
    let message = format!("Skill \"{name}\" installed. Restart to activate.");
    let body = object([("success", Value::Bool(true)), ("message", message.into())]);
    send_json(res, &body, 200);
    Ok(())
}

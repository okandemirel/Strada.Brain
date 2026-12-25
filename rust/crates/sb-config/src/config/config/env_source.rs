//! `loadFromEnv`: the environment as the record the schema reads. Every field is there, with
//! `undefined` where the variable is not set.

use sb_js::json::{Object, Value};
use sb_log::runtime_paths::Env;

use super::loader::Host;
use super::mcp_file::load_mcp_servers;
use crate::config::campaign_settings::campaign_env_vars;
use crate::config::config_types::env_names::{
    ENV_NAMES, OBSIDIAN_ENV_NAMES, VAULT_ENV_NAMES, VAULT_SELF_ENV,
};
use crate::config::model_selection_settings::model_env_vars;

fn read(env: &Env, name: &str) -> Value {
    env.get(name)
        .map_or(Value::Undefined, |v| Value::from(v.as_str()))
}

fn record(env: &Env, names: &[(&str, &str)]) -> Object {
    let mut out = Object::new();
    for (field, name) in names {
        out.insert(*field, read(env, name));
    }
    out
}

/// The raw configuration `env` holds; reading the MCP file may warn.
pub fn load_from_env(env: &Env, host: &Host) -> Object {
    let mut out = Object::new();
    out.insert("mcpServers", Value::Array(load_mcp_servers(env, host)));
    for (field, value) in record(env, ENV_NAMES)
        .iter()
        .chain(model_env_vars(env).iter())
        .chain(campaign_env_vars(env).iter())
    {
        out.insert(field.clone(), value.clone());
    }
    let editor = env
        .get("UNITY_EDITOR_PATH")
        .or_else(|| env.get("UNITY_PATH"));
    out.insert(
        "unityEditorPath",
        editor.map_or(Value::Undefined, |v| Value::from(v.as_str())),
    );
    let mut vault = record(env, &VAULT_ENV_NAMES);
    let mut own = Object::new();
    own.insert("enabled", read(env, VAULT_SELF_ENV));
    vault.insert("self", Value::Object(own));
    out.insert("vault", Value::Object(vault));
    out.insert("obsidian", Value::Object(record(env, &OBSIDIAN_ENV_NAMES)));
    out
}

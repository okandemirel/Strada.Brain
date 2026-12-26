//! The lines of `.env` a save writes, and what the `.env` already says.

use sb_config::dotenv;
use sb_config::env_file::format_env_value;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_number};
use sb_js::{Regex, to_lower_case, to_upper_case, trim};
use sb_log::runtime_paths::{self, Env, RuntimePathOptions};

use super::env_schema::*;
use super::js::{Thrown, is, member, number_of, string_of, text, trimmed, truthy};
use super::providers::provider_model_defaults;

/// Where the `.env` is: the two things `resolveDotenvPath` reads besides its own module.
#[derive(Clone, Debug, Default)]
pub struct DotenvPlace {
    /// `process.env`.
    pub env: Env,
    /// The folder the original's module is in, `dist/core` of the install.
    pub module_dir: String,
}

impl DotenvPlace {
    pub(super) fn path(&self) -> String {
        runtime_paths::resolve_dotenv_path(&RuntimePathOptions {
            env: Some(self.env.clone()),
            module_dir: Some(self.module_dir.clone()),
            ..RuntimePathOptions::default()
        })
    }

    /// The value of `key` in the `.env` at the configuration root, then in the environment. A
    /// file that cannot be read says nothing.
    fn setting(&self, key: &str) -> Option<String> {
        let path = self.path();
        let in_file = std::fs::read(path)
            .ok()
            .and_then(|bytes| dotenv::parse(&String::from_utf8_lossy(&bytes)).ok())
            .and_then(|parsed| {
                parsed
                    .get(key)
                    .and_then(Value::as_str)
                    .map(|v| v.to_string_lossy())
            });
        in_file.or_else(|| self.env.get(key).cloned())
    }
}

/// Current `STRADA_DAEMON_ENABLED` as the runtime would see it; `None` when nobody set it.
pub fn read_existing_daemon_setting(place: &DotenvPlace) -> Option<bool> {
    let raw = place.setting("STRADA_DAEMON_ENABLED").unwrap_or_default();
    let value = trim(&raw);
    (!value.is_empty()).then_some(value != "false")
}

/// The configured global daily budget: a number (0 included) or `None` when nothing limits
/// spending.
pub fn read_existing_budget_setting(place: &DotenvPlace) -> Option<f64> {
    let raw = place.setting("STRADA_BUDGET_DAILY_USD").unwrap_or_default();
    let value = to_lower_case(trim(&raw));
    if value.is_empty() || BUDGET_UNLIMITED_MARKERS.contains(&value.as_str()) {
        return None;
    }
    let parsed = to_number(&value);
    // -1 and anything unreadable mean "no limit".
    (parsed.is_finite() && parsed >= 0.0).then_some(parsed)
}

const BUDGET_UNLIMITED_MARKERS: [&str; 3] = ["unlimited", "none", "off"];

/// True when the request explicitly asked for no global budget.
pub(super) fn chosen_unlimited_budget(config: &Object) -> Result<bool, Thrown> {
    if is(member(config, "_budgetUnlimited"), "true") {
        return Ok(true);
    }
    let stated = match member(config, "STRADA_BUDGET_DAILY_USD") {
        None | Some(Value::Null) => String::new(),
        value => string_of(value)?,
    };
    Ok(BUDGET_UNLIMITED_MARKERS.contains(&to_lower_case(trim(&stated)).as_str()))
}

fn configured(config: &Object, key: &str) -> bool {
    text(member(config, key)).is_some_and(|v| !trim(&v).is_empty())
}

/// `config.PROVIDER_CHAIN.split(",")`, trimmed and lowercased, where it is a text.
pub(super) fn chain_of(config: &Object) -> Vec<String> {
    text(member(config, "PROVIDER_CHAIN")).map_or_else(Vec::new, |chain| {
        chain
            .split(',')
            .map(|entry| to_lower_case(trim(entry)))
            .filter(|entry| !entry.is_empty())
            .collect()
    })
}

pub fn has_configured_embedding_candidate(config: &Object) -> bool {
    let explicit = text(member(config, "EMBEDDING_PROVIDER")).unwrap_or_else(|| "auto".to_owned());
    let env_key = |provider: &str| {
        EMBEDDING_PROVIDER_ENV_KEYS
            .iter()
            .find(|(name, _)| *name == provider)
            .map(|(_, key)| *key)
    };
    if explicit != "auto" {
        return match env_key(&explicit) {
            Some(None) => true,
            None => false,
            Some(Some(key)) => configured(config, key),
        };
    }
    for provider in chain_of(config) {
        match env_key(&provider) {
            None => {}
            Some(None) => return true,
            Some(Some(key)) if configured(config, key) => return true,
            Some(Some(_)) => {}
        }
    }
    EMBEDDING_PROVIDER_ENV_KEYS
        .iter()
        .filter_map(|(_, key)| *key)
        .any(|key| configured(config, key))
}

pub(super) fn matches(source: &str, value: &str) -> bool {
    // Neither pattern can run out of backtracking stack: neither has a choice to remember.
    Regex::new(source, "").is_ok_and(|mut re| re.test(value).unwrap_or(false))
}

/// `formatEnvValue(config[key])`: what is no text is stored as an empty one.
fn quoted(value: Option<&Value>) -> Result<String, Thrown> {
    format_env_value(text(value).as_deref()).map_err(|e| Thrown(e.to_string()))
}

/// The `.env` lines of one save.
pub fn build_setup_env_lines(
    config: &Object,
    validated_project_path: &str,
    port: f64,
) -> Result<Vec<String>, Thrown> {
    let mut lines: Vec<String> = vec![
        "# Generated by Strada.Brain Setup Wizard".to_owned(),
        format!(
            "UNITY_PROJECT_PATH={}",
            quoted(Some(&Value::from(validated_project_path)))?
        ),
    ];
    let get = |key: &str| member(config, key);
    let push = |lines: &mut Vec<String>, block: &[&str]| {
        lines.extend(block.iter().map(|l| (*l).to_owned()));
    };
    // Written only when this save states it: the key is the operator's consent to load a
    // project-local Strada.MCP in-process.
    let consent = get("STRADA_MCP_ALLOW_PROJECT_LOCAL");
    if is(consent, "true") || is(consent, "false") {
        lines.push(format!(
            "STRADA_MCP_ALLOW_PROJECT_LOCAL={}",
            string_of(consent)?
        ));
    }

    let copy = |lines: &mut Vec<String>, keys: &[&str]| -> Result<(), Thrown> {
        for key in keys {
            if truthy(get(key)) {
                lines.push(format!("{key}={}", quoted(get(key))?));
            }
        }
        Ok(())
    };
    copy(&mut lines, &PROVIDER_ENV_KEYS)?;
    copy(
        &mut lines,
        &[
            "OPENAI_AUTH_MODE",
            "ANTHROPIC_AUTH_MODE",
            "OPENAI_CHATGPT_AUTH_FILE",
        ],
    )?;

    let base_url = trimmed(get("OPENCODE_BASE_URL"), "config.OPENCODE_BASE_URL?.trim")?;
    if let Some(url) = base_url.filter(|u| matches(HTTP_URL_RE, u)) {
        lines.push(format!(
            "OPENCODE_BASE_URL={}",
            quoted(Some(&Value::from(url.as_str())))?
        ));
    }
    let model = trimmed(
        get("OPENCODE_DEFAULT_MODEL"),
        "config.OPENCODE_DEFAULT_MODEL?.trim",
    )?;
    if let Some(model) = model.filter(|m| matches(MODEL_NAME_RE, m)) {
        lines.push(format!(
            "OPENCODE_DEFAULT_MODEL={}",
            quoted(Some(&Value::from(model.as_str())))?
        ));
    }

    copy(&mut lines, &["PROVIDER_CHAIN"])?;

    for (provider, model) in provider_model_defaults(config)? {
        lines.push(format!(
            "{}_MODEL={}",
            to_upper_case(provider),
            quoted(Some(&Value::from(model.as_str())))?
        ));
    }

    copy(&mut lines, &CHANNEL_ENV_KEYS)?;

    let embedding = get("EMBEDDING_PROVIDER");
    let explicit_embedding = truthy(embedding) && !is(embedding, "auto");
    let rag_disabled = is(get("RAG_ENABLED"), "false");
    if rag_disabled {
        push(
            &mut lines,
            &["", "# RAG (Code Search)", "RAG_ENABLED=false"],
        );
    } else if explicit_embedding {
        push(&mut lines, &["", "# RAG (Code Search)"]);
        lines.push(format!("EMBEDDING_PROVIDER={}", quoted(embedding)?));
        let model = text(get("EMBEDDING_MODEL"))
            .map(|m| trim(&m).to_owned())
            .filter(|m| !m.is_empty());
        if let Some(model) = model {
            lines.push(format!(
                "EMBEDDING_MODEL={}",
                quoted(Some(&Value::from(model.as_str())))?
            ));
        }
    }

    let stated = |key: &str, known: &[&str]| -> Result<Option<String>, Thrown> {
        if !truthy(get(key)) {
            return Ok(None);
        }
        let value = string_of(get(key))?;
        Ok(known.contains(&value.as_str()).then_some(value))
    };
    let language =
        stated("LANGUAGE_PREFERENCE", &KNOWN_LANGUAGES)?.unwrap_or_else(|| "en".to_owned());
    push(&mut lines, &["", "# Language"]);
    lines.push(format!(
        "LANGUAGE_PREFERENCE={}",
        quoted(Some(&Value::from(language.as_str())))?
    ));

    if truthy(get("GEMINI_API_KEY")) && !explicit_embedding && !rag_disabled {
        push(
            &mut lines,
            &["", "# Gemini offers free embedding with excellent quality"],
        );
        lines.push(format!(
            "EMBEDDING_PROVIDER={}",
            quoted(Some(&Value::from("gemini")))?
        ));
    }

    const KNOWN_PRESETS: [&str; 5] = ["free", "budget", "balanced", "performance", "premium"];
    if let Some(preset) = stated("SYSTEM_PRESET", &KNOWN_PRESETS)? {
        push(&mut lines, &["", "# System Preset"]);
        lines.push(format!(
            "SYSTEM_PRESET={}",
            quoted(Some(&Value::from(preset.as_str())))?
        ));
    }

    if let Some(channel) = stated("_channel", &KNOWN_CHANNELS)? {
        push(&mut lines, &["", "# Channel"]);
        lines.push(format!(
            "DEFAULT_CHANNEL={}",
            quoted(Some(&Value::from(channel.as_str())))?
        ));
    }

    push(&mut lines, &["", "# Web Channel"]);
    lines.push(format!("WEB_CHANNEL_PORT={}", number_to_string(port)));
    push(&mut lines, &["DASHBOARD_PORT=3100"]);

    // "No limit" is the absence of the key, written only when the person chose unlimited.
    if !chosen_unlimited_budget(config)? && get("STRADA_BUDGET_DAILY_USD").is_some() {
        let budget = number_of(get("STRADA_BUDGET_DAILY_USD"))?;
        if budget.is_finite() && (0.0..=10000.0).contains(&budget) {
            let title = if budget == 0.0 {
                "# Global Budget (zero: nothing may spend)"
            } else {
                "# Global Budget"
            };
            push(&mut lines, &["", title]);
            lines.push(format!(
                "STRADA_BUDGET_DAILY_USD={}",
                number_to_string(budget)
            ));
        }
    }

    // Background autonomy is default-on, and the resolved value is written either way: the
    // handoff reloads `.env` over the environment, which cannot delete a stale value.
    let daemon = !is(get("STRADA_DAEMON_ENABLED"), "false");
    let title = if daemon {
        "# Background autonomy (default on)"
    } else {
        "# Background autonomy (opt-out)"
    };
    push(&mut lines, &["", title]);
    lines.push(format!("STRADA_DAEMON_ENABLED={daemon}"));
    if daemon && get("STRADA_DAEMON_DAILY_BUDGET").is_some() {
        let budget = number_of(get("STRADA_DAEMON_DAILY_BUDGET"))?;
        if budget.is_finite() && (0.01..=1000.0).contains(&budget) {
            lines.push(format!(
                "STRADA_DAEMON_DAILY_BUDGET={}",
                number_to_string(budget)
            ));
        }
    }

    let obsidian = get("OBSIDIAN_ENABLED");
    if is(obsidian, "true") || is(obsidian, "false") {
        push(&mut lines, &["", "# Obsidian"]);
        lines.push(format!("OBSIDIAN_ENABLED={}", string_of(obsidian)?));
        if is(obsidian, "true") {
            for key in ["OBSIDIAN_VAULT_PATH", "OBSIDIAN_API_KEY"] {
                let value = text(get(key)).map(|v| trim(&v).to_owned());
                if let Some(value) = value.filter(|v| !v.is_empty()) {
                    lines.push(format!(
                        "{key}={}",
                        quoted(Some(&Value::from(value.as_str())))?
                    ));
                }
            }
        }
    }

    let autonomy = is(get("AUTONOMOUS_DEFAULT_ENABLED"), "true");
    push(&mut lines, &["", "# Autonomy"]);
    lines.push(format!("AUTONOMOUS_DEFAULT_ENABLED={autonomy}"));
    if autonomy {
        let hours = number_of(get("AUTONOMOUS_DEFAULT_HOURS"))?;
        if hours.is_finite() && (1.0..=168.0).contains(&hours) {
            lines.push(format!(
                "AUTONOMOUS_DEFAULT_HOURS={}",
                number_to_string(hours)
            ));
        }
    }

    let auto_update = !is(get("AUTO_UPDATE_ENABLED"), "false");
    let channel = if is(get("AUTO_UPDATE_CHANNEL"), "stable") {
        "stable"
    } else {
        "latest"
    };
    push(&mut lines, &["", "# Auto-Update"]);
    lines.push(format!("AUTO_UPDATE_ENABLED={auto_update}"));
    lines.push(format!("AUTO_UPDATE_CHANNEL={channel}"));

    push(
        &mut lines,
        &[
            "",
            "# Defaults",
            "STREAMING_ENABLED=true",
            "REQUIRE_EDIT_CONFIRMATION=true",
            "DASHBOARD_ENABLED=true",
            "MULTI_AGENT_ENABLED=true",
            "TASK_DELEGATION_ENABLED=true",
            "LOG_LEVEL=info",
        ],
    );
    push(
        &mut lines,
        &["", "# Codebase Memory Vault", "STRADA_VAULT_ENABLED=true"],
    );

    Ok(lines)
}

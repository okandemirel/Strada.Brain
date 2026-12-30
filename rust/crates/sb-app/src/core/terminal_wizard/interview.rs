//! The questions of the terminal setup, the probe and the write.

use std::collections::{HashMap, HashSet};

use sb_config::config::strada_deps::{
    McpInstallTarget, StradaDependencyOverrides, StradaDepsStatus, build_mcp_recommendation,
    check_strada_deps, install_strada_mcp_submodule,
};
use sb_config::core::setup_env_persistence::{
    PersistSetupOptions, describe_effective_budget, persist_setup,
};
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, len16, to_lower_case, trim};
use sb_log::runtime_paths::{RuntimePathOptions, resolve_dotenv_path};
use sb_rt::start;
use sb_values::common::launcher_guidance::{
    get_bare_command, get_platform_install_command_guidance, get_source_doctor_command,
    get_source_install_command, get_source_launcher_command,
};

use super::answers::{
    ProviderAuthMode, ValidationResult, WizardAnswers, get_default_embedding_provider_for_chain,
    get_remaining_response_provider_choices, sanitize_env_value, to_preflight_credentials,
    validate_channel_credentials, validate_unity_path,
};
use super::catalog::{
    CHANNEL_CHOICES, EMBEDDING_PROVIDER_CHOICES, LANGUAGE_CHOICES, RESPONSE_PROVIDER_CHOICES,
    TERMINAL_WIZARD_DEFAULT_ENV_KEYS, get_channel_credential_fields, provider_label,
    terminal_wizard_owned_env_keys_for,
};
use super::env_render::{McpDeps, generate_env_content, project_local_mcp_awaiting_trust};
use super::prompt::Prompter;
use super::{TerminalWizardDeps, TerminalWizardError};
use crate::core::chain_readiness::{ChainReadinessState, evaluate_chain_readiness};
use crate::core::response_provider_preflight::format_provider_preflight_failures;

const MAX_RETRIES: u32 = 3;

/// Asks until the answer is valid, [`MAX_RETRIES`] times. The answer is trimmed.
async fn ask_with_retry(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
    question: &str,
    validate: impl Fn(&str) -> ValidationResult,
) -> Result<String, TerminalWizardError> {
    for attempt in 0..MAX_RETRIES {
        let answer = rl.question(question).await;
        let result = validate(&answer);
        if result.valid {
            return Ok(trim(&answer).to_owned());
        }
        deps.terminal.error(&format!(
            "  \u{2717} {}",
            result.error.as_deref().unwrap_or("undefined")
        ));
        if attempt < MAX_RETRIES - 1 {
            deps.log("  Please try again.");
        }
    }
    Err(TerminalWizardError::MaximumRetries)
}

fn lowered(text: &str) -> String {
    to_lower_case(trim(text))
}

/// A blank answer, which takes the default, or one of `supported`.
fn optional_choice<'a>(
    supported: &'a [&str],
    error: &'a str,
) -> impl Fn(&str) -> ValidationResult + 'a {
    move |input| {
        let normalized = lowered(input);
        if normalized.is_empty() || supported.contains(&normalized.as_str()) {
            ValidationResult::ok()
        } else {
            ValidationResult::refused(error)
        }
    }
}

/// An answer of at least `least` UTF-16 units.
fn long_enough<'a>(least: usize, error: &'a str) -> impl Fn(&str) -> ValidationResult + 'a {
    move |input| {
        if len16(trim(input)) < least {
            ValidationResult::refused(error)
        } else {
            ValidationResult::ok()
        }
    }
}

const SHORT_KEY: &str = "API key seems too short.";

async fn ask_api_key(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
    question: &str,
) -> Result<String, TerminalWizardError> {
    ask_with_retry(deps, rl, question, long_enough(8, SHORT_KEY)).await
}

/// `split(",").map(trim).filter(Boolean)`.
fn parts(text: &str) -> Vec<String> {
    text.split(',')
        .map(trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

fn validate_provider_list(input: &str) -> ValidationResult {
    let normalized = lowered(input);
    if normalized.is_empty() {
        return ValidationResult::ok();
    }
    let parts = parts(&normalized);
    for part in &parts {
        if !RESPONSE_PROVIDER_CHOICES.contains(&part.as_str()) {
            return ValidationResult::refused(format!(
                "Unsupported provider \"{part}\". Supported providers: {}.",
                RESPONSE_PROVIDER_CHOICES.join(", ")
            ));
        }
    }
    if parts.iter().collect::<HashSet<_>>().len() != parts.len() {
        return ValidationResult::refused("Duplicate providers in chain.");
    }
    ValidationResult::ok()
}

/// `String(version)` after `?? "unknown"`.
fn installed(version: &Value) -> Result<String, TerminalWizardError> {
    let version = match version {
        Value::Undefined | Value::Null => "unknown".to_owned(),
        other => sb_js::template_string(other, &mut DepthGuard::new(1000))?,
    };
    Ok(format!("installed (v{version})"))
}

fn overrides(deps: &TerminalWizardDeps) -> StradaDependencyOverrides {
    StradaDependencyOverrides {
        mcp_path: deps.env("STRADA_MCP_PATH"),
        ..StradaDependencyOverrides::default()
    }
}

fn check_deps(deps: &TerminalWizardDeps, unity_path: &str) -> StradaDepsStatus {
    check_strada_deps(
        &deps.wizard.deps_host,
        unity_path,
        Some(&overrides(deps)),
        None,
    )
}

fn print_dependencies(
    deps: &TerminalWizardDeps,
    status: &StradaDepsStatus,
) -> Result<(), TerminalWizardError> {
    let recommendation = build_mcp_recommendation(status, Some(&overrides(deps)))?;
    deps.log("");
    deps.log("  Strada dependency summary:");
    let describe = |found: bool, version: &Value, missing: &str| {
        if found {
            installed(version)
        } else {
            Ok(missing.to_owned())
        }
    };
    deps.log(&format!(
        "    Core: {}",
        describe(status.core_installed, &status.core_version, "missing")?
    ));
    deps.log(&format!(
        "    Modules: {}",
        describe(status.modules_installed, &status.modules_version, "missing")?
    ));
    deps.log(&format!(
        "    MCP: {}",
        describe(
            status.mcp_installed,
            &status.mcp_version,
            "missing (recommended)"
        )?
    ));
    if !status.core_installed {
        deps.log("    Warning: reduced Strada framework awareness until Strada.Core is available.");
    }
    let hint = recommendation
        .discovery_hint
        .as_deref()
        .filter(|h| !h.is_empty());
    if !status.mcp_installed {
        deps.log(&format!(
            "    Why MCP is recommended: {}",
            recommendation.reason.to_string_lossy()
        ));
        deps.log(&format!(
            "    Unlocks: {}",
            recommendation.feature_list.join("; ")
        ));
        if let Some(hint) = hint {
            deps.log(&format!("    Detection: {hint}"));
        }
        if let Some(flow) = recommendation.install_hint.filter(|h| !h.is_empty()) {
            deps.log(&format!("    Install flow: {flow}"));
        }
    } else if let Some(hint) = hint {
        deps.log(&format!("    MCP detection: {hint}"));
    }
    deps.log("");
    Ok(())
}

async fn offer_mcp_install(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
    unity_path: &str,
) -> Result<(), TerminalWizardError> {
    deps.log("  Strada.Brain can install Strada.MCP for this project as a git submodule.");
    deps.log("  It will add the checkout to your Unity project, wire `com.strada.mcp` into Packages/manifest.json, and run `npm install` inside the checkout so Brain can load the MCP runtime.\n");
    let now = rl.question("  Install Strada.MCP now? [Y/n]: ").await;
    if lowered(&now) == "n" {
        return Ok(());
    }
    let target = ask_with_retry(
        deps,
        rl,
        "  Install location [packages/assets] (default: packages): ",
        optional_choice(&["packages", "assets"], "Choose `packages` or `assets`."),
    )
    .await?;
    let (target, place) = if lowered(&target) == "assets" {
        (McpInstallTarget::Assets, "Assets")
    } else {
        (McpInstallTarget::Packages, "Packages/Submodules")
    };
    deps.log("");
    deps.log(&format!("  Installing Strada.MCP into {place}..."));
    let config = StradaDependencyOverrides {
        mcp_repo_url: deps.env("STRADA_MCP_REPO_URL"),
        ..overrides(deps)
    };
    let result = start(install_strada_mcp_submodule(
        deps.wizard.deps_host.clone(),
        unity_path.to_owned(),
        target,
        Some(config),
    ))
    .await;
    match result {
        Err(error) => deps.log(&format!(
            "  Failed to install Strada.MCP: {}",
            error.to_string_lossy()
        )),
        Ok(plan) => {
            deps.log("  Strada.MCP installed.");
            deps.log(&format!("    Submodule: {}", plan.submodule_path));
            deps.log(&format!("    Unity package: {}", plan.manifest_dependency));
            if plan.npm_install_ran {
                deps.log("    Runtime bootstrap: npm install completed in the submodule checkout.");
            }
        }
    }
    deps.log("");
    Ok(())
}

async fn ask_provider_chain(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
) -> Result<Vec<String>, TerminalWizardError> {
    let question = format!(
        "? Response providers — comma-separated for multi-provider chain ({})\n  [default: claude]: ",
        RESPONSE_PROVIDER_CHOICES.join("/")
    );
    let answer = ask_with_retry(deps, rl, &question, validate_provider_list).await?;
    let normalized = lowered(&answer);
    let mut chain = if normalized.is_empty() {
        vec!["claude".to_owned()]
    } else {
        parts(&normalized)
    };

    if chain.len() == 1 {
        loop {
            let remaining = get_remaining_response_provider_choices(&chain);
            if remaining.is_empty() {
                break;
            }
            let more = rl
                .question(
                    "? Add another response provider for fallback / multi-agent orchestration? [y/N]: ",
                )
                .await;
            let more = lowered(&more);
            if more != "y" && more != "yes" {
                break;
            }
            let question = format!(
                "? Additional response provider ({}) : ",
                remaining.join("/")
            );
            let added = ask_with_retry(deps, rl, &question, |input| {
                let normalized = lowered(input);
                if normalized.is_empty() {
                    return ValidationResult::refused("Choose one provider to add.");
                }
                if !RESPONSE_PROVIDER_CHOICES.contains(&normalized.as_str()) {
                    return ValidationResult::refused(format!(
                        "Unsupported provider \"{normalized}\". Supported providers: {}.",
                        remaining.join(", ")
                    ));
                }
                if chain.contains(&normalized) {
                    return ValidationResult::refused(format!(
                        "{normalized} is already in the response chain."
                    ));
                }
                ValidationResult::ok()
            })
            .await?;
            chain.push(lowered(&added));
        }
    }
    Ok(chain)
}

async fn ask_auth_mode(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
    question: &str,
    modes: &[&str],
) -> Result<ProviderAuthMode, TerminalWizardError> {
    let error = format!("Supported modes: {}.", modes.join(", "));
    let answer = ask_with_retry(deps, rl, question, optional_choice(modes, &error)).await?;
    Ok(ProviderAuthMode::parse(&lowered(&answer)).unwrap_or(ProviderAuthMode::ApiKey))
}

async fn ask_credentials(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
    answers: &mut WizardAnswers,
    chain: &[String],
) -> Result<(), TerminalWizardError> {
    for name in chain {
        let credential = if name == "claude" {
            let question = format!(
                "? Claude auth mode for {name} (api-key/claude-subscription) [default: api-key]: "
            );
            let mode =
                ask_auth_mode(deps, rl, &question, &["api-key", "claude-subscription"]).await?;
            answers.provider_auth_modes.insert(name.clone(), mode);
            if mode == ProviderAuthMode::ClaudeSubscription {
                deps.log("  Claude subscription mode needs a bearer token generated by the local Claude CLI.");
                deps.log("  Run `claude auth login --claudeai` and then `claude setup-token`, then paste the generated token here.");
                deps.log("  Warning: Anthropic documents claude.ai subscription auth as restricted outside Claude Code and Claude.ai. Use at your own risk.");
                ask_with_retry(
                    deps,
                    rl,
                    "? Claude auth token: ",
                    long_enough(16, "Auth token seems too short."),
                )
                .await?
            } else {
                ask_api_key(deps, rl, "? Claude API key: ").await?
            }
        } else if name == "openai" {
            let question = format!(
                "? OpenAI auth mode for {name} (api-key/chatgpt-subscription) [default: api-key]: "
            );
            let mode =
                ask_auth_mode(deps, rl, &question, &["api-key", "chatgpt-subscription"]).await?;
            answers.provider_auth_modes.insert(name.clone(), mode);
            if mode != ProviderAuthMode::ApiKey {
                deps.log("  Using local Codex/ChatGPT subscription auth from ~/.codex/auth.json");
                deps.log("  Note: this covers OpenAI conversation turns only, not OpenAI embeddings or API quota.");
                continue;
            }
            ask_api_key(deps, rl, "? OpenAI API key: ").await?
        } else if name == "ollama" {
            deps.log("  Ollama selected in the response chain. No API key is required for the local response worker.");
            continue;
        } else {
            let question = format!("? {} API key: ", provider_label(name));
            ask_api_key(deps, rl, &question).await?
        };
        answers
            .provider_credentials
            .insert(name.clone(), credential);
    }
    Ok(())
}

async fn ask_embedding(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
    answers: &mut WizardAnswers,
    chain: &[String],
) -> Result<String, TerminalWizardError> {
    let default = get_default_embedding_provider_for_chain(chain);
    let question = format!(
        "? Embedding provider ({}) [default: {default}]: ",
        EMBEDDING_PROVIDER_CHOICES.join("/")
    );
    let answer = ask_with_retry(
        deps,
        rl,
        &question,
        optional_choice(
            &EMBEDDING_PROVIDER_CHOICES,
            "Unsupported embedding provider.",
        ),
    )
    .await?;
    let chosen = lowered(&answer);
    let embedding = if chosen.is_empty() {
        default.to_owned()
    } else {
        chosen
    };

    let in_chain = chain.contains(&embedding);
    let subscription = embedding == "openai"
        && chain.iter().any(|p| p == "openai")
        && answers.provider_auth_modes.get("openai")
            == Some(&ProviderAuthMode::ChatgptSubscription);
    if subscription {
        deps.log("  OpenAI embeddings still require an OpenAI API key when conversation uses subscription auth.");
    }
    if embedding != "auto" && embedding != "ollama" && !in_chain {
        let question = format!("? {} embedding API key: ", provider_label(&embedding));
        answers.embedding_api_key = Some(ask_api_key(deps, rl, &question).await?);
    } else if subscription {
        answers.embedding_api_key =
            Some(ask_api_key(deps, rl, "? OpenAI embedding API key: ").await?);
    }
    Ok(embedding)
}

async fn ask_channel(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
    answers: &mut WizardAnswers,
) -> Result<(), TerminalWizardError> {
    let question = format!(
        "? Default channel ({}) [default: web]: ",
        CHANNEL_CHOICES.join("/")
    );
    let error = format!("Supported channels: {}.", CHANNEL_CHOICES.join(", "));
    let answer = ask_with_retry(
        deps,
        rl,
        &question,
        optional_choice(&CHANNEL_CHOICES, &error),
    )
    .await?;
    let channel = lowered(&answer);
    answers.channel = if channel.is_empty() {
        "web".to_owned()
    } else {
        channel
    };

    // A channel without its token is not a channel: every required credential is asked for
    // here, before anything is written.
    for field in get_channel_credential_fields(&answers.channel) {
        let hint = field
            .hint
            .map_or_else(String::new, |hint| format!(" ({hint})"));
        let question = format!("? {}{hint}: ", field.label);
        let error = format!(
            "{} is required for the {} channel.",
            field.label, answers.channel
        );
        let value = ask_with_retry(deps, rl, &question, |input| {
            if field.required && sanitize_env_value(input).is_empty() {
                ValidationResult::refused(error.clone())
            } else {
                ValidationResult::ok()
            }
        })
        .await?;
        answers
            .channel_credentials
            .insert(field.env_key.to_owned(), value);
    }
    Ok(())
}

/// The keys and values of a parsed `.env`.
fn text_map(parsed: &Object) -> HashMap<String, String> {
    parsed
        .iter()
        .filter_map(|(key, value)| Some((key.to_string_lossy(), value.as_str()?.to_string_lossy())))
        .collect()
}

/// Probes the chain and, when a provider answers, merges the configuration into `.env`.
async fn check_and_write(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
    answers: &WizardAnswers,
    chain: &[String],
) -> Result<(), TerminalWizardError> {
    let credentials = to_preflight_credentials(answers, chain);
    deps.log("\n\u{2699} Probing the provider chain\u{2026}");
    let preflight = start((deps.wizard.preflight)(
        chain.to_vec(),
        credentials,
        Vec::new(),
        Vec::new(),
    ))
    .await;
    let preflight = match preflight {
        Ok(preflight) => preflight,
        Err(error) => {
            deps.log(&format!(
                "\n\u{274C} The provider chain could not be probed ({error}). Nothing was written."
            ));
            rl.close();
            return Ok(());
        }
    };
    let readiness = evaluate_chain_readiness(&preflight, chain);
    if readiness.state == ChainReadinessState::Unavailable {
        deps.log(&format!(
            "\n\u{274C} No provider in the chain answered: {}",
            format_provider_preflight_failures(&preflight.failures)
        ));
        deps.log("Nothing was written — fix the credentials and run setup again.");
        rl.close();
        return Ok(());
    }
    deps.log(&format!(
        "\u{26A0} {}",
        readiness.warning.as_deref().unwrap_or("null")
    ));

    let env_path = resolve_dotenv_path(&RuntimePathOptions {
        module_dir: Some(deps.wizard.module_dir.clone()),
        env: Some(deps.wizard.env.clone()),
        ..RuntimePathOptions::default()
    });
    if std::fs::metadata(&env_path).is_ok() {
        let overwrite = rl
            .question(
                "\n\u{26A0} .env already exists. Update it? Keys you added by hand are kept. [y/N]: ",
            )
            .await;
        if lowered(&overwrite) != "y" {
            deps.log("\nSetup cancelled. Existing .env preserved.");
            rl.close();
            return Ok(());
        }
    }
    write_env(deps, &env_path, answers).await?;
    rl.close();
    Ok(())
}

async fn write_env(
    deps: &TerminalWizardDeps,
    env_path: &str,
    answers: &WizardAnswers,
) -> Result<(), TerminalWizardError> {
    let content = generate_env_content(answers)?;

    // Merge, never rewrite: hand-added keys survive.
    let existing = std::fs::read(env_path)
        .ok()
        .and_then(|bytes| sb_config::dotenv::parse(&String::from_utf8_lossy(&bytes)).ok())
        .map(|parsed| text_map(&parsed))
        .unwrap_or_default();
    let generated = text_map(&sb_config::dotenv::parse(&content)?);
    let owned = |keys: &[&str]| keys.iter().map(|k| (*k).to_owned()).collect();
    let options = PersistSetupOptions {
        owned_keys: owned(&terminal_wizard_owned_env_keys_for(&existing, &generated)),
        default_keys: owned(&TERMINAL_WIZARD_DEFAULT_ENV_KEYS),
        ..PersistSetupOptions::default()
    };
    let lines: Vec<String> = content.split('\n').map(str::to_owned).collect();
    let env_path = env_path.to_owned();
    let (merge, effective) = start(async move {
        persist_setup(&env_path, &lines, &options)
            .await
            .map(|p| (p.merge, p.effective))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(TerminalWizardError::Persist)?;

    let how = if merge.replaced.is_empty() && merge.preserved.is_empty() {
        "created"
    } else {
        "updated"
    };
    deps.log(&format!("\n\u{2705} .env {how}!"));
    if !merge.preserved.is_empty() {
        deps.log(&format!(
            "   Kept {} existing key(s): {}",
            merge.preserved.len(),
            merge.preserved.join(", ")
        ));
    }
    let chain = effective
        .get("PROVIDER_CHAIN")
        .and_then(Value::as_str)
        .map_or_else(|| "(unset)".to_owned(), |v| v.to_string_lossy());
    deps.log(&format!("   Effective PROVIDER_CHAIN: {chain}"));
    deps.log(&format!(
        "   Effective budget: {}",
        describe_effective_budget(&effective)?.display
    ));
    print_next_steps(deps);
    Ok(())
}

fn print_next_steps(deps: &TerminalWizardDeps) {
    let platform = deps.wizard.platform.as_str();
    deps.log("   Source checkout next steps:");
    deps.log(&format!(
        "   1) Run `{}` from this repo root.",
        get_source_doctor_command(platform)
    ));
    deps.log(&format!(
        "   2) If you want the bare `strada` command everywhere, run `{}` once.",
        get_source_install_command(platform)
    ));
    deps.log(&format!(
        "   3) Then use either `{}` / `{}` or keep using `{} ...`.",
        get_bare_command(&["doctor"]),
        get_bare_command(&["start"]),
        get_source_launcher_command(platform)
    ));
    for line in get_platform_install_command_guidance(
        platform,
        deps.env("LOCALAPPDATA").as_deref(),
        &deps.wizard.home_dir,
    ) {
        deps.log(&format!("      {line}"));
    }
    deps.log("");
}

/// The terminal setup, from the Unity project to the written `.env`.
pub(super) async fn run(
    deps: &TerminalWizardDeps,
    rl: &Prompter,
) -> Result<(), TerminalWizardError> {
    deps.log("");
    deps.log("  Terminal setup supports every built-in response provider.");
    deps.log("  You can still switch workers later from Strada's dashboard or routing commands.\n");

    let unity_path =
        ask_with_retry(deps, rl, "? Unity project path: ", validate_unity_path).await?;

    let status = check_deps(deps, &unity_path);
    print_dependencies(deps, &status)?;
    if !status.mcp_installed {
        offer_mcp_install(deps, rl, &unity_path).await?;
    }

    let mut answers = WizardAnswers {
        unity_project_path: unity_path.clone(),
        ..WizardAnswers::default()
    };

    // A Strada.MCP copy inside the project runs in Brain's own process, next to every API
    // key, so it loads only with the operator's explicit yes.
    let current = check_deps(deps, &unity_path);
    let untrusted = project_local_mcp_awaiting_trust(
        &deps.wizard.deps_host,
        McpDeps {
            mcp_installed: current.mcp_installed,
            mcp_path: current.mcp_path.as_deref(),
        },
        &unity_path,
        &deps.wizard.env,
    );
    if let Some(mcp_path) = untrusted {
        deps.log(&format!(
            "  Strada.MCP at {mcp_path} is inside this Unity project."
        ));
        deps.log("  Brain loads it into its own process, where your API keys live, and the agent's file tools can edit it.");
        let trust = rl
            .question("  Trust this copy and load its Unity tools? [Y/n]: ")
            .await;
        answers.strada_mcp_allow_project_local = Some(lowered(&trust) != "n");
        deps.log("");
    }

    let chain = ask_provider_chain(deps, rl).await?;
    if chain.len() > 1 {
        deps.log(&format!(
            "  Response provider chain: {}",
            chain.join(" -> ")
        ));
    }
    answers.provider = chain
        .first()
        .cloned()
        .unwrap_or_else(|| "claude".to_owned());
    answers.provider_chain = Some(chain.clone());

    ask_credentials(deps, rl, &mut answers, &chain).await?;
    answers.openai_auth_mode = answers.provider_auth_modes.get("openai").copied();
    answers.api_key = answers.provider_credentials.get(&answers.provider).cloned();
    let embedding = ask_embedding(deps, rl, &mut answers, &chain).await?;
    answers.embedding_provider = Some(embedding.clone());
    ask_channel(deps, rl, &mut answers).await?;

    let check = validate_channel_credentials(&answers.channel, &answers.channel_credentials);
    if !check.valid {
        deps.log(&format!(
            "\n\u{274C} {}",
            check
                .error
                .as_deref()
                .unwrap_or("the channel is missing a credential")
        ));
        rl.close();
        return Ok(());
    }

    let question = format!(
        "? Language ({}) [default: en]: ",
        LANGUAGE_CHOICES.join("/")
    );
    let error = format!("Supported languages: {}.", LANGUAGE_CHOICES.join(", "));
    let answer = ask_with_retry(
        deps,
        rl,
        &question,
        optional_choice(&LANGUAGE_CHOICES, &error),
    )
    .await?;
    let language = lowered(&answer);
    answers.language = if language.is_empty() {
        "en".to_owned()
    } else {
        language
    };

    let line = "\u{2501}".repeat(34);
    deps.log(&format!("\n{line}"));
    deps.log("  Configuration Summary");
    deps.log(&line);
    deps.log(&format!("  Unity project:   {}", unity_path));
    deps.log(&format!("  Provider chain:  {}", chain.join(" -> ")));
    deps.log(&format!("  Embedding:       {embedding}"));
    deps.log(&format!("  Channel:         {}", answers.channel));
    deps.log(&format!("  Language:        {}", answers.language));
    deps.log(&line);

    check_and_write(deps, rl, &answers, &chain).await
}

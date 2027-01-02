//! `/model` and `/routing`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::providers::provider_health::ProviderHealthStatus;
use sb_contracts::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_contracts::agents::providers::provider_source_registry::ProviderSignalKind;
use sb_contracts::agents::providers::provider_types::{
    ProviderDescriptor, ProviderExecutionCandidate,
};
use sb_contracts::learning::types::RuntimeArtifactState;
use sb_js::number::number_to_string;
use sb_learning::learning::project_scope::project_scope_matches;
use sb_learning::learning::runtime_artifact_manager::RecentArtifactsOptions;
use sb_providers::agents::providers::provider_knowledge::{
    CapabilityView, format_context_window, get_provider_intelligence_snapshot,
};
use sb_providers::agents::providers::selection::roster_view::read_roster_view;
use sb_providers::agents::providers::selection::routing_info::{
    RoutingInfo, SeatModels, routing_info_text,
};

use super::super::access::identity_key;
use super::super::format::{cat, units};
use super::super::ports::CommandProviders;
use super::dispatch::{CommandHandler, lossy, lower, said};
use crate::js::{awaited, loaded_import};
use sb_js::JsString;

/// `args[1] && args[2] ? \`${args[1]}/${args[2]}\` : args[1]`, when that is truthy.
fn selection_of(words: &[JsString]) -> Option<JsString> {
    match (said(words, 1), said(words, 2)) {
        (Some(provider), Some(model)) => Some(JsString::from_units(
            [provider.units(), &[u16::from(b'/')], model.units()].concat(),
        )),
        (provider, _) => provider.cloned(),
    }
}

fn parse_provider_selection_arg(selection: &str) -> (String, Option<String>) {
    let trimmed = sb_js::trim(selection);
    match trimmed.split_once('/') {
        Some((provider, model)) if !provider.is_empty() => {
            let model = sb_js::trim(model);
            (
                sb_js::to_lower_case(sb_js::trim(provider)),
                (!model.is_empty()).then(|| model.to_owned()),
            )
        }
        _ => (sb_js::to_lower_case(trimmed), None),
    }
}

fn candidate_line(candidate: &ProviderExecutionCandidate) -> String {
    format!(
        "`{}` — {} ({})",
        candidate.name, candidate.label, candidate.default_model
    )
}

/// The `try` of `/model info`, up to the text it sends.
fn intelligence_text(
    providers: &dyn CommandProviders,
    identity: &str,
    target: &str,
    typed: Option<&JsString>,
) -> Result<JsString, AppError> {
    let available = match providers.describe_available()? {
        Some(available) => available,
        None => providers
            .worker_providers()?
            .into_iter()
            .map(|entry| {
                Ok(ProviderDescriptor {
                    capabilities: providers
                        .provider_capabilities(&entry.name, Some(&entry.default_model))?,
                    name: entry.name,
                    label: entry.label,
                    default_model: entry.default_model,
                    official_snapshot: None,
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?,
    };
    let descriptor = available.iter().find(|p| p.name == target);
    let active = providers.active_info(identity)?;
    let model_id = if active.provider_name == target {
        Some(active.model.as_str())
    } else {
        descriptor.map(|d| d.default_model.as_str())
    };
    let capabilities = match descriptor.and_then(|d| d.capabilities.clone()) {
        Some(capabilities) => Some(capabilities),
        None => providers.provider_capabilities(target, model_id)?,
    };
    let snapshot = get_provider_intelligence_snapshot(
        target,
        model_id,
        None,
        capabilities.as_ref().map(CapabilityView::Full),
        Some(descriptor.map_or(target, |d| d.label.as_str())),
        None,
    );

    // The heading of a provider nobody knows is its name, which is said as it was typed.
    let heading = match typed {
        Some(typed) if descriptor.is_none() && typed.to_string_lossy() == target => typed.clone(),
        _ => JsString::from(snapshot.provider_label.as_str()),
    };
    let mut lines = vec![
        String::new(),
        format!(
            "Model: {}",
            snapshot.model_id.as_deref().unwrap_or("default")
        ),
        format!(
            "Context Window: {} tokens",
            format_context_window(snapshot.context_window)
        ),
        format!("Max Messages: {}", number_to_string(snapshot.max_messages)),
        String::new(),
        format!("*Strengths*: {}", snapshot.strengths.join(", ")),
        String::new(),
        format!("*Limitations*: {}", snapshot.limitations.join(", ")),
        String::new(),
        format!("*Hints*: {}", snapshot.behavioral_hints.join(". ")),
    ];
    let signals = descriptor
        .and_then(|d| d.official_snapshot.as_ref())
        .map(|s| s.signals.as_slice())
        .unwrap_or_default();
    if !signals.is_empty() {
        let shown: Vec<&str> = signals
            .iter()
            .take(3)
            .map(|s| match s.kind {
                ProviderSignalKind::Command => s.value.as_str(),
                _ => s.title.as_str(),
            })
            .collect();
        lines.push(String::new());
        lines.push(format!("*Official Signals*: {}", shown.join(" | ")));
    }
    let rest = lines.join("\n");
    Ok(cat(&[
        &units("*Provider Intelligence: "),
        heading.units(),
        &units("*\n"),
        &units(&rest),
    ]))
}

impl CommandHandler {
    pub(super) async fn handle_model(
        &self,
        chat_id: &str,
        words: &[JsString],
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        let Some(providers) = self.provider_manager.clone() else {
            return self.say(chat_id, "Model switching is not available.").await;
        };

        let identity = identity_key(chat_id, user_id);
        let args = &lossy(words);
        let subcommand = lower(args, 0).unwrap_or_default();
        match subcommand.as_str() {
            // No args → show current
            "" => {
                let info = providers.active_info(&identity)?;
                let pool: Vec<String> = providers
                    .list_execution_candidates(&identity)?
                    .iter()
                    .map(|entry| format!("`{}`", entry.name))
                    .collect();
                let pool = pool.join(", ");
                let status = if info.is_default {
                    " (system default)"
                } else {
                    ""
                };
                let mode = if info.selection_mode == ProviderSelectionMode::StradaHardPin {
                    "Hard pin"
                } else {
                    "Preference bias"
                };
                let lines = [
                    "*Strada Execution Policy*".to_owned(),
                    format!("Mode: {mode}"),
                    format!("Provider: `{}`", info.provider_name),
                    format!("Model: `{}`{status}", info.model),
                    if pool.is_empty() {
                        String::new()
                    } else {
                        format!("Execution pool: {pool}")
                    },
                    String::new(),
                    info.execution_policy_note,
                ];
                let text: Vec<String> = lines.into_iter().filter(|l| !l.is_empty()).collect();
                self.markdown(chat_id, &text.join("\n")).await
            }
            "list" | "listele" => {
                let available = providers.worker_providers()?;
                let pool = providers.list_execution_candidates(&identity)?;
                let lines: Vec<String> = available.iter().map(candidate_line).collect();
                let pool: Vec<String> = pool.iter().map(candidate_line).collect();
                let pool = pool.join("\n");
                let text = [
                    "*Available Worker Providers*",
                    "",
                    &lines.join("\n"),
                    "",
                    "*Current Execution Pool*",
                    "",
                    if pool.is_empty() { "(none)" } else { &pool },
                    "",
                    "Usage: `/model provider`, `/model provider/model`, `/model pin provider`, `/model pin provider/model`, `/model unpin`",
                    "",
                    "Strada remains the control plane; default selection is a routing bias unless you explicitly hard-pin it.",
                ]
                .join("\n");
                self.markdown(chat_id, &text).await
            }
            // Capabilities and intelligence of a provider
            "info" | "bilgi" => {
                let typed = said(words, 1).map(sb_js::to_lower_case_js);
                let target = match lower(args, 1).filter(|a| !a.is_empty()) {
                    Some(provider) => provider,
                    None => providers.active_info(&identity)?.provider_name,
                };
                if target.is_empty() {
                    return self
                        .say(chat_id, "Could not determine current provider.")
                        .await;
                }
                loaded_import().await;
                let sent = match intelligence_text(&*providers, &identity, &target, typed.as_ref())
                {
                    Ok(text) => self.markdown_js(chat_id, &text).await,
                    Err(error) => Err(error),
                };
                match sent {
                    Ok(()) => Ok(()),
                    Err(_) => {
                        self.say(chat_id, "Provider intelligence module not available.")
                            .await
                    }
                }
            }
            "reset" | "sıfırla" => {
                providers.clear_preference(&identity)?;
                let info = providers.active_info(&identity)?;
                let text = format!(
                    "Strada reset to the system-default routing bias: `{}` (model: `{}`)",
                    info.provider_name, info.model
                );
                self.markdown(chat_id, &text).await
            }
            "pin" | "sabitle" => {
                let Some(selection) = selection_of(words) else {
                    return self
                        .say(
                            chat_id,
                            "Usage: `/model pin <provider>` or `/model pin <provider>/<model>`",
                        )
                        .await;
                };
                awaited(self.apply_provider_selection(
                    chat_id,
                    &identity,
                    &selection,
                    ProviderSelectionMode::StradaHardPin,
                ))
                .await
            }
            "unpin" | "cikart" => {
                let info = providers.active_info(&identity)?;
                if info.selection_mode != ProviderSelectionMode::StradaHardPin {
                    let how = if info.is_default {
                        "using the system-default routing bias:"
                    } else {
                        "biasing routing toward"
                    };
                    let text = format!(
                        "No hard pin is active. Strada is already {how} `{}` (model: `{}`)",
                        info.provider_name, info.model
                    );
                    return self.markdown(chat_id, &text).await;
                }
                providers.set_preference(
                    &identity,
                    &info.provider_name,
                    Some(&info.model),
                    ProviderSelectionMode::StradaPreferenceBias,
                )?;
                let text = format!(
                    "Removed the hard pin. Strada will now bias routing toward `{}` (model: `{}`).\n\n{}",
                    info.provider_name,
                    info.model,
                    providers.active_info(&identity)?.execution_policy_note,
                );
                self.markdown(chat_id, &text).await
            }
            "bias" | "prefer" | "tercih" => {
                let Some(selection) = selection_of(words) else {
                    return self
                        .say(
                            chat_id,
                            "Usage: `/model bias <provider>` or `/model bias <provider>/<model>`",
                        )
                        .await;
                };
                awaited(self.apply_provider_selection(
                    chat_id,
                    &identity,
                    &selection,
                    ProviderSelectionMode::StradaPreferenceBias,
                ))
                .await
            }
            _ => {
                awaited(self.apply_provider_selection(
                    chat_id,
                    &identity,
                    words.first().unwrap_or(&JsString::default()),
                    ProviderSelectionMode::StradaPreferenceBias,
                ))
                .await
            }
        }
    }

    async fn apply_provider_selection(
        &self,
        chat_id: &str,
        identity: &str,
        selection: &JsString,
        mode: ProviderSelectionMode,
    ) -> Result<(), AppError> {
        let (provider, model) = parse_provider_selection_arg(&selection.to_string_lossy());
        if provider.is_empty() {
            return self
                .say(
                    chat_id,
                    "Usage: `/model <provider>`, `/model <provider>/<model>`, `/model pin <provider>`, or `/model pin <provider>/<model>`",
                )
                .await;
        }

        let available = match &self.provider_manager {
            Some(providers) => providers.is_available(&provider)?.then_some(providers),
            None => None,
        };
        let Some(providers) = available else {
            // The name as it was typed, not as it was looked up.
            let typed = JsString::from_units(sb_js::trim_units(selection.units()).to_vec());
            let slash = typed.units().iter().position(|&u| u == u16::from(b'/'));
            let head = match slash.filter(|&at| at > 0) {
                Some(at) => sb_js::trim_units(typed.units().get(..at).unwrap_or_default()),
                None => typed.units(),
            };
            let said = sb_js::to_lower_case_js(&JsString::from_units(head.to_vec()));
            let after = "\" is not available. Use `/model list` to see options.";
            return self.say_about(chat_id, "Provider \"", &said, after).await;
        };

        providers.set_preference(identity, &provider, model.as_deref(), mode)?;
        let info = providers.active_info(identity)?;
        let intro = if mode == ProviderSelectionMode::StradaHardPin {
            "Strada is now hard-pinned to"
        } else {
            "Strada will bias routing toward"
        };
        let intro = format!(
            "{intro} `{}` (model: `{}`).",
            info.provider_name, info.model
        );
        // Say up front that the chosen provider is unhealthy.
        let warning = match info.health_status {
            Some(status) if status != ProviderHealthStatus::Healthy => {
                let last = match info.health_error.as_ref().filter(|e| !e.is_empty()) {
                    Some(error) => cat(&[&units(" (last error: "), error.units(), &units(")")])
                        .units()
                        .to_vec(),
                    None => Vec::new(),
                };
                let head = format!(
                    "\n\n⚠️ Heads up: `{}` is currently **{}**",
                    info.provider_name,
                    status.as_str()
                );
                let tail = ". Strada will fall over to a healthy provider if it keeps failing — pick another provider if this persists.";
                cat(&[&units(&head), &last, &units(tail)]).units().to_vec()
            }
            _ => Vec::new(),
        };
        let head = format!("{intro}\n\n{}", info.execution_policy_note);
        self.markdown_js(chat_id, &cat(&[&units(&head), &warning]))
            .await
    }

    pub(super) async fn handle_routing(
        &self,
        chat_id: &str,
        args: &[String],
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        let subcommand = lower(args, 0).unwrap_or_default();
        let router = self.wired(|w| w.provider_router.clone());

        // No args → show status
        if subcommand.is_empty() || subcommand == "status" {
            let preset = match &router {
                Some(router) => router.preset()?,
                None => "balanced".to_owned(),
            };
            let available = match &self.provider_manager {
                Some(providers) => providers.worker_providers()?.len(),
                None => 0,
            };
            let switching = if available > 1 {
                "Enabled"
            } else {
                "N/A (single provider)"
            };
            let text = format!(
                "*Routing Status*\n\nPreset: `{preset}`\nAvailable Providers: {available}\nPhase Switching: {switching}\n\n\
                 Strada remains the control plane and uses this preset to bias worker assignment across planning, execution, clarification review, review, and synthesis.\n\n\
                 Use `/routing preset <budget|balanced|performance>` to change."
            );
            return self.markdown(chat_id, &text).await;
        }

        if subcommand == "preset" {
            let preset = lower(args, 1).unwrap_or_default();
            let Some(parsed) = RoutingPreset::parse(&preset) else {
                return self
                    .say(
                        chat_id,
                        "Usage: /routing preset <budget|balanced|performance>",
                    )
                    .await;
            };
            if let Some(router) = &router {
                router.set_preset(parsed)?;
            }
            let text = format!("Strada routing preset changed to: {preset}");
            return self.say(chat_id, &text).await;
        }

        // Model selection and recent decisions
        if subcommand == "info" {
            let identity = identity_key(chat_id, user_id);
            let roster = read_roster_view()?;
            let (decisions, traces, outcomes, scores) = match &router {
                Some(router) => (
                    router.recent_decisions(10.0, &identity)?,
                    router
                        .recent_execution_traces(10.0, &identity)?
                        .unwrap_or_default(),
                    router
                        .recent_phase_outcomes(10.0, &identity)?
                        .unwrap_or_default(),
                    router
                        .phase_scoreboard(10.0, &identity)?
                        .unwrap_or_default(),
                ),
                None => Default::default(),
            };
            let mut artifacts = match &self.runtime_artifacts {
                Some(manager) => manager.recent_artifacts_for_identity(
                    &identity,
                    &RecentArtifactsOptions {
                        states: Some(vec![
                            RuntimeArtifactState::Active,
                            RuntimeArtifactState::Shadow,
                            RuntimeArtifactState::Retired,
                            RuntimeArtifactState::Rejected,
                        ]),
                        limit: Some(6.0),
                    },
                )?,
                None => Vec::new(),
            };
            artifacts.retain(|artifact| {
                project_scope_matches(
                    artifact
                        .project_world_fingerprint
                        .as_deref()
                        .map(sb_js::JsString::from)
                        .as_ref(),
                    self.project_scope_fingerprint.as_ref(),
                )
            });
            let providers = self.provider_manager.clone();
            let seats = providers
                .as_ref()
                .map(|p| Rc::clone(p) as Rc<dyn SeatModels>);
            let text = routing_info_text(&RoutingInfo {
                identity_key: &identity,
                seats: seats.as_deref(),
                roster: roster.as_ref(),
                decisions: &decisions,
                execution_traces: &traces,
                phase_outcomes: &outcomes,
                phase_scores: &scores,
                artifacts: &artifacts,
            })?;
            return match text {
                None => {
                    self.say(chat_id, "No routing decisions recorded yet.")
                        .await
                }
                Some(text) => self.markdown_js(chat_id, &text).await,
            };
        }

        self.say(
            chat_id,
            "Usage: /routing | /routing preset <name> | /routing info",
        )
        .await
    }
}

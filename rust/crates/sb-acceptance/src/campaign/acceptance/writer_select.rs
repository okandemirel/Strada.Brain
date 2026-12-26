//! Who writes: the writer's providers, the model picked and the model that answered.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_log::get_logger_safe;
use sb_log::logger::Meta;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_identity::{
    canonicalize_provider_name, provider_record_key,
};
use sb_providers::agents::providers::selection::model_chooser::{ChoiceRole, SeatModel};
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, PickedProviders, SubstitutionRequest, picked_provider,
};

use super::author::AcceptanceAuthor;
use crate::campaign::scope_types::{AcceptanceWriter, WriterIndependence};
use crate::campaign::scope_verdict::model_id;

/// What the writer needs from the provider manager. `listAvailable` is
/// [`PickedProviders::list_available`].
pub trait WriterProviderSource: PickedProviders {
    fn list_execution_candidates(&self) -> Result<Vec<AvailableProvider>, AppError>;
    fn get_provider_by_name(
        &self,
        name: &str,
        model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError>;
    fn get_primary_provider_by_name(
        &self,
        _name: &str,
        _model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }
    /// May work be routed to this provider at all (a strict `PROVIDER_CHAIN`)?
    fn allows_provider(&self, _name: &str) -> Result<bool, AppError> {
        Ok(true)
    }
}

/// `CAMPAIGN_ACCEPTANCE_WRITER`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredWriter {
    pub provider: String,
    pub model: Option<String>,
}

#[derive(Clone)]
pub struct AcceptanceAuthorOptions {
    pub providers: Rc<dyn WriterProviderSource>,
    /// Absent means auto.
    pub configured: Option<ConfiguredWriter>,
    /// Whether a provider is out of cooldown (the provider health registry's `is_available`).
    pub is_healthy: Rc<dyn Fn(&str) -> bool>,
    /// `STREAMING_ENABLED`.
    pub streaming: Option<bool>,
}

#[derive(Clone)]
pub struct PickedWriter {
    pub provider: Rc<dyn IAIProvider>,
    pub writer: AcceptanceWriter,
    /// Set when the writer cannot be shown to be another model than the milestone's workers.
    pub disclosure: Option<String>,
}

struct Candidate {
    name: String,
    model: String,
}

/// The workers' models as the judge compares them, each once, in the order first seen.
pub(super) fn worker_models(names: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    names
        .iter()
        .map(|name| model_id(name))
        .filter(|m| !m.is_empty() && seen.insert(m.clone()))
        .collect()
}

fn writer(provider: &str, model: &str, independence: WriterIndependence) -> AcceptanceWriter {
    AcceptanceWriter {
        provider: provider.to_owned(),
        model: model.to_owned(),
        independence,
    }
}

fn trimmed(text: Option<&str>) -> Option<&str> {
    text.map(sb_js::trim).filter(|t| !t.is_empty())
}

impl AcceptanceAuthor {
    /// The model that writes a milestone's checks: the configured writer when its model did not
    /// work on the milestone, else the first healthy candidate that did not. With no such model it
    /// takes a worker's model and says so. With no worker model recorded nothing can be shown
    /// independent, so that is `same-model` too. `None` when no model is healthy at all.
    pub fn pick_writer(&self, worker_names: &[String]) -> Result<Option<PickedWriter>, AppError> {
        let workers = worker_models(worker_names);
        let mut usable = Vec::new();
        for c in self.candidates()? {
            if self.options.providers.allows_provider(&c.name)?
                && (self.options.is_healthy)(&c.name)
            {
                usable.push(c);
            }
        }
        if !workers.is_empty() {
            for c in &usable {
                if workers.contains(&model_id(&c.model)) {
                    continue;
                }
                let Some(provider) = self.materialize(c) else {
                    continue;
                };
                return Ok(Some(match self.substituted(c, &workers)? {
                    Some(other) => other,
                    None => PickedWriter {
                        provider,
                        writer: writer(&c.name, &c.model, WriterIndependence::DifferentModel),
                        disclosure: None,
                    },
                }));
            }
        }
        for c in &usable {
            let Some(provider) = self.materialize(c) else {
                continue;
            };
            // Every configured model worked on it: one the account also serves may not have.
            if !workers.is_empty()
                && let Some(other) = self.substituted(c, &workers)?
            {
                return Ok(Some(other));
            }
            let why = if workers.is_empty() {
                "the models that worked on the milestone were not recorded, so no writer can be shown to be another".to_owned()
            } else {
                format!(
                    "no healthy model other than the milestone's own ({}) was available",
                    workers.join(", ")
                )
            };
            return Ok(Some(PickedWriter {
                provider,
                writer: writer(&c.name, &c.model, WriterIndependence::SameModel),
                disclosure: Some(format!(
                    "{why}: {}:{} writes these checks, so they cannot prove the scope of a run that did not finish",
                    c.name, c.model
                )),
            }));
        }
        Ok(None)
    }

    /// The configured writer first, then the execution candidates, then every available provider;
    /// one entry per model.
    fn candidates(&self) -> Result<Vec<Candidate>, AppError> {
        let providers = &self.options.providers;
        let mut listed = providers.list_execution_candidates()?;
        listed.extend(providers.list_available()?);
        let named = |name: &str| {
            canonicalize_provider_name(Some(name))
                .unwrap_or_else(|| sb_js::to_lower_case(sb_js::trim(name)))
        };
        let mut out = Vec::new();
        if let Some(configured) = &self.options.configured {
            let name = named(&configured.provider);
            // Only a provider that can serve: a configured name with no credential would fail at
            // call time, after being picked.
            let key = provider_record_key(&name);
            let entry = listed.iter().find(|c| provider_record_key(&c.name) == key);
            let model = trimmed(configured.model.as_deref())
                .or_else(|| trimmed(entry.and_then(|e| e.default_model.as_deref())));
            match model {
                Some(model) if entry.is_some() => out.push(Candidate {
                    name,
                    model: model.to_owned(),
                }),
                _ => {
                    let mut meta = Meta::new();
                    meta.insert("provider", configured.provider.as_str());
                    let _ = get_logger_safe()
                        .warn("Configured acceptance writer is not available", Some(meta));
                }
            }
        }
        for c in &listed {
            if let Some(model) = trimmed(c.default_model.as_deref()) {
                out.push(Candidate {
                    name: named(&c.name),
                    model: model.to_owned(),
                });
            }
        }
        let mut seen = HashSet::new();
        out.retain(|c| seen.insert((provider_record_key(&c.name), model_id(&c.model))));
        Ok(out)
    }

    /// Another model for the writer picked above, which stays behind it: one with a strong record
    /// over all work that did not work on the milestone. A configured writer stays as set; a
    /// configured provider with no model keeps its seat.
    fn substituted(
        &self,
        picked: &Candidate,
        workers: &[String],
    ) -> Result<Option<PickedWriter>, AppError> {
        let configured = self.options.configured.as_ref();
        if configured.is_some_and(|c| c.model.as_deref().is_some_and(|m| !m.is_empty())) {
            return Ok(None);
        }
        let seat = configured.map(|c| provider_record_key(&c.provider));
        let workers = workers.to_vec();
        let mut request =
            SubstitutionRequest::new(WorkloadType::Review, provider_record_key(&picked.name));
        request.role = Some(ChoiceRole::Unmeasured);
        request.model = Some(picked.model.clone());
        request.held = Some(false);
        request.allows = Some(Rc::new(move |candidate: &SeatModel| {
            !workers.contains(&model_id(&candidate.model))
                && seat.as_ref().is_none_or(|seat| candidate.seat == *seat)
        }));
        let providers: &dyn PickedProviders = self.options.providers.as_ref();
        Ok(
            picked_provider(providers, &request, Some(&[]))?.map(|(chosen, provider)| {
                PickedWriter {
                    provider,
                    writer: writer(
                        &chosen.pick.seat,
                        &chosen.pick.model,
                        WriterIndependence::DifferentModel,
                    ),
                    disclosure: None,
                }
            }),
        )
    }

    /// A bare provider when the manager offers one: a chain could fall over to a worker's model and
    /// answer under the writer's name.
    fn materialize(&self, c: &Candidate) -> Option<Rc<dyn IAIProvider>> {
        let providers = &self.options.providers;
        match providers.get_primary_provider_by_name(&c.name, &c.model) {
            Ok(Some(provider)) => Some(provider),
            Ok(None) => providers
                .get_provider_by_name(&c.name, &c.model)
                .ok()
                .flatten(),
            Err(_) => None,
        }
    }
}

/// Who actually answered. A chain reports the member that served the reply; one that is a worker's
/// model, or one that does not say which model it was, cannot be called independent.
pub(super) fn served_writer(
    picked: &PickedWriter,
    response: &ProviderResponse,
    workers: &[String],
) -> AcceptanceWriter {
    let Some(by) = &response.served_by else {
        return picked.writer.clone();
    };
    let same_seat =
        provider_record_key(&by.provider) == provider_record_key(&picked.writer.provider);
    let model =
        trimmed(by.model.as_deref()).unwrap_or(if same_seat { &picked.writer.model } else { "" });
    if model.is_empty() {
        return writer(&by.provider, "unknown", WriterIndependence::SameModel);
    }
    let independent = picked.writer.independence == WriterIndependence::DifferentModel
        && !workers.contains(&model_id(model));
    writer(
        &by.provider,
        model,
        if independent {
            WriterIndependence::DifferentModel
        } else {
            WriterIndependence::SameModel
        },
    )
}

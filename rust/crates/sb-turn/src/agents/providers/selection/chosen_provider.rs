//! `agents/providers/selection/chosen-provider.ts`: what the places outside a worker turn run.
//! Each keeps today's choice as the baseline and asks the chooser; with nothing measured
//! better, today's object is the one called.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StreamCallback,
    StructuredStreamCallback, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, IStructuredStreamingProvider, ProviderCallOptions,
    supports_streaming,
};
use sb_contracts::LocalFuture;
use sb_js::JsString;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_identity::provider_record_key;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::selection::model_selector::{
    PickedProviders, Substitution, SubstitutionRequest, assignment_of, picked_provider,
};

use crate::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};

type Provider = Rc<dyn IAIProvider>;

pub trait BootProviders: PickedProviders {
    fn get_provider(&self, chat_id: &str) -> Result<Provider, AppError>;

    fn get_provider_by_name(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        Ok(None)
    }
}

/// What `getVisionProvider` returns.
#[derive(Clone)]
pub struct VisionSeat {
    pub provider: Provider,
    pub name: String,
    pub model: Option<String>,
}

pub trait VisionProviders: PickedProviders {
    fn get_vision_provider(&self) -> Result<Option<VisionSeat>, AppError> {
        Ok(None)
    }

    fn get_primary_provider_by_name(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        Ok(None)
    }
}

impl BootProviders for ProviderManager {
    fn get_provider(&self, chat_id: &str) -> Result<Provider, AppError> {
        ProviderManager::get_provider(self, chat_id)
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        Ok(ProviderManager::get_provider_by_name(self, name, model))
    }
}

impl VisionProviders for ProviderManager {
    fn get_vision_provider(&self) -> Result<Option<VisionSeat>, AppError> {
        Ok(ProviderManager::get_vision_provider(self).map(|v| VisionSeat {
            provider: v.provider,
            name: v.name,
            model: v.model,
        }))
    }

    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        Ok(ProviderManager::get_primary_provider_by_name(
            self, name, model,
        ))
    }
}

type Current = Box<dyn Fn() -> Result<Provider, AppError>>;

/// `own`'s face, with each call sent to what `current` answers at that moment.
struct Substituting {
    own: Provider,
    current: Current,
}

fn substituting(own: Provider, current: Current) -> Provider {
    Rc::new(Substituting { own, current })
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Substituting {
    fn name(&self) -> String {
        self.own.name()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.own.capabilities()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        (self.current)()?
            .chat(system_prompt, messages, tools, options)
            .await
    }

    fn health_check(&self) -> Option<LocalFuture<'_, Result<bool, AppError>>> {
        self.own.health_check()
    }

    fn list_models(&self) -> Option<LocalFuture<'_, Result<Vec<String>, AppError>>> {
        self.own.list_models()
    }

    // A chain says how many members it has; health is never written under a chain's name.
    fn provider_count(&self) -> Option<usize> {
        self.own.provider_count()
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Rc::clone(&self.own).as_streaming()?;
        Some(self)
    }

    fn as_structured_streaming(self: Rc<Self>) -> Option<Rc<dyn IStructuredStreamingProvider>> {
        Rc::clone(&self.own).as_structured_streaming()?;
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Substituting {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let provider = (self.current)()?;
        match supports_streaming(Rc::clone(&provider)) {
            Some(streaming) => {
                streaming
                    .chat_stream(system_prompt, messages, tools, on_chunk, options)
                    .await
            }
            None => {
                provider
                    .chat(system_prompt, messages, tools, options)
                    .await
            }
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IStructuredStreamingProvider for Substituting {
    async fn chat_stream_structured(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StructuredStreamCallback,
    ) -> Result<ProviderResponse, AppError> {
        let provider = (self.current)()?;
        match Rc::clone(&provider).as_structured_streaming() {
            Some(streaming) => {
                streaming
                    .chat_stream_structured(system_prompt, messages, tools, on_chunk)
                    .await
            }
            None => provider.chat(system_prompt, messages, tools, None).await,
        }
    }
}

fn boot_request(kind: WorkloadType, seat: String, model: Option<String>) -> SubstitutionRequest {
    let mut request = SubstitutionRequest::new(kind, seat);
    request.model = model;
    request.identity_key = Some(String::new());
    request.held = Some(false);
    request
}

/// The boot-time `getProvider("")`, held by a planner, summarizer or synthesizer. Each call
/// asks anew, for the kind of work its holder does.
pub fn chosen_provider(
    providers: Rc<dyn BootProviders>,
    kind: WorkloadType,
) -> Result<Provider, AppError> {
    let own = providers.get_provider("")?;
    let info = providers.get_active_info("")?;
    let Some((seat, model)) = info.and_then(|i| {
        let seat = i.provider_name.filter(|s| !s.is_empty())?;
        Some((seat, i.model))
    }) else {
        return Ok(own);
    };
    let baseline = Rc::clone(&own);
    Ok(substituting(
        own,
        Box::new(move || {
            let request = boot_request(kind, seat.clone(), model.clone());
            Ok(picked_provider(providers.as_ref(), &request, None)?
                .map_or_else(|| Rc::clone(&baseline), |(_, provider)| provider))
        }),
    ))
}

/// A tier's "provider:model" for work done outside a delegation; today's provider where the
/// tier is pinned.
pub fn chosen_tier_provider(
    providers: &dyn BootProviders,
    spec: &str,
    pinned: bool,
    kind: WorkloadType,
) -> Result<Provider, AppError> {
    let (name, model) = match spec.split_once(':') {
        Some((name, model)) => (name, Some(model).filter(|m| !m.is_empty())),
        None => (spec, None),
    };
    let info = if name.is_empty() {
        providers.get_active_info("")?
    } else {
        None
    };
    let seat = Some(name)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .or_else(|| info.as_ref().and_then(|i| i.provider_name.clone()))
        .filter(|s| !s.is_empty());
    let chosen = match seat {
        Some(seat) if !pinned => {
            let model = model
                .map(str::to_owned)
                .or_else(|| info.as_ref().and_then(|i| i.model.clone()));
            let request = boot_request(kind, provider_record_key(&seat), model);
            picked_provider(providers, &request, None)?
        }
        _ => None,
    };
    if let Some((_, provider)) = chosen {
        return Ok(provider);
    }
    let named = if name.is_empty() {
        None
    } else {
        providers.get_provider_by_name(name, model)?
    };
    match named {
        Some(provider) => Ok(provider),
        None => providers.get_provider(""),
    }
}

/// The vision seat, held from boot: a replacement must see images itself.
pub fn chosen_vision_provider(
    providers: Rc<dyn VisionProviders>,
) -> Result<Option<VisionSeat>, AppError> {
    let Some(own) = providers.get_vision_provider()? else {
        return Ok(None);
    };
    let name = own.name.clone();
    let model = own.model.clone();
    let face = Rc::clone(&own.provider);
    let current: Current = Box::new(move || {
        let mut request = SubstitutionRequest::new(WorkloadType::Analysis, own.name.clone());
        request.model = own.model.clone();
        request.held = Some(false);
        request.vision = Some(true);
        let chosen = picked_provider(providers.as_ref(), &request, Some(&[]))?;
        // A chain's vision flag is an OR over its members, so the pick is asked on its own.
        if let Some((substitution, provider)) = chosen {
            let pick = substitution.pick;
            let sees = providers
                .get_primary_provider_by_name(&pick.seat, Some(&pick.model))?
                .is_some_and(|p| p.capabilities().vision);
            if sees {
                return Ok(provider);
            }
        }
        Ok(Rc::clone(&own.provider))
    });
    Ok(Some(VisionSeat {
        provider: substituting(face, current),
        name,
        model,
    }))
}

/// The provider of a run that was assigned this pick: the pick, then what it stood in for.
pub fn assigned_run_provider(
    providers: &dyn PickedProviders,
    run: Option<&str>,
    seat: &str,
    model: Option<&str>,
) -> Result<Option<(Provider, Substitution)>, AppError> {
    let Some(substitution) = run.filter(|r| !r.is_empty()).and_then(assignment_of) else {
        return Ok(None);
    };
    if substitution.pick.seat != provider_record_key(seat)
        || Some(substitution.pick.model.as_str()) != model
    {
        return Ok(None);
    }
    let provider =
        providers.build_picked_provider(&substitution.pick, &substitution.baseline, Some(&[]))?;
    Ok(provider.map(|provider| {
        (
            provider,
            Substitution {
                assigned: true,
                ..substitution
            },
        )
    }))
}

/// Every role of an assigned run carries the substitution, so a turn keeps the baseline behind
/// the pick.
pub fn with_assignment(
    strategy: SupervisorExecutionStrategy,
    substitution: Option<&Substitution>,
) -> SupervisorExecutionStrategy {
    let Some(substitution) = substitution else {
        return strategy;
    };
    let stamp = |assignment: SupervisorAssignment| SupervisorAssignment {
        substitution: Some(substitution.clone()),
        ..assignment
    };
    SupervisorExecutionStrategy {
        planner: stamp(strategy.planner),
        executor: stamp(strategy.executor),
        reviewer: stamp(strategy.reviewer),
        synthesizer: stamp(strategy.synthesizer),
        ..strategy
    }
}

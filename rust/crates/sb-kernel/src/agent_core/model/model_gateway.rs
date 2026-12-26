//! `agent-core/model/model-gateway.ts`: the one way the agent core calls a model. It calls
//! `silentStream` through a port and adds the run's events around it; it does not pick the
//! provider. The port drives the watchdog, so the gateway only forwards the run clock and
//! never touches it.

use std::any::Any;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::{
    EmittableEvent, HeartbeatSource, ModelDeltaChannel,
};
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, ToolDefinition};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, supports_streaming};
use sb_js::JsString;
use sb_providers::agents::orchestrator_runtime_utils::is_empty_provider_response;
use sb_rt::{AbortSignal, Task, start};

use crate::agent_core::events::event_bus::AgentRunEventBus;

/// The interactive session, which the gateway only hands on.
pub type SessionLike = Rc<dyn Any>;

/// The tool definition `silentStream` accepts.
pub type GatewayToolDefinition = ToolDefinition;

pub struct ModelCallRequest {
    pub chat_id: String,
    pub system_prompt: JsString,
    pub session: SessionLike,
    /// Already selected: the gateway does not route.
    pub provider: Rc<dyn IAIProvider>,
    pub tool_definitions: Vec<GatewayToolDefinition>,
    /// The task's abort.
    pub external_signal: Option<AbortSignal>,
    /// The run's clock, forwarded so that `silentStream` re-arms call liveness per chunk.
    pub run_clock: Option<Rc<dyn Any>>,
    /// What this step rebuilt; sent at the end of the last user turn, outside the system prompt.
    pub turn_context: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelCallResult {
    pub response: ProviderResponse,
    /// Computed once, here.
    pub empty: bool,
}

/// The arguments of `silentStream`, in its order.
pub struct SilentStreamArgs {
    pub chat_id: String,
    pub system_prompt: JsString,
    pub session: SessionLike,
    pub provider: Rc<dyn IAIProvider>,
    pub tool_definitions: Vec<GatewayToolDefinition>,
    pub external_signal: Option<AbortSignal>,
    /// The task-inactivity re-arm.
    pub on_liveness: Option<Rc<dyn Fn()>>,
    pub run_clock: Option<Rc<dyn Any>>,
    pub turn_context: Option<JsString>,
}

/// `silentStream`, narrowed to a port. The call is made at once; the task is its promise.
pub type SilentStreamPort =
    Rc<dyn Fn(SilentStreamArgs) -> Task<Result<ProviderResponse, AppError>>>;

/// Makes a port of an async function: `start` is the call itself.
pub fn silent_stream_port<F, Fut>(stream: F) -> SilentStreamPort
where
    F: Fn(SilentStreamArgs) -> Fut + 'static,
    Fut: Future<Output = Result<ProviderResponse, AppError>> + 'static,
{
    Rc::new(move |args| start(stream(args)))
}

pub struct ModelGateway {
    silent_stream: SilentStreamPort,
}

impl ModelGateway {
    pub fn new(silent_stream: SilentStreamPort) -> Self {
        Self { silent_stream }
    }

    /// The one entry: calls the port and emits the call's events.
    pub async fn call(
        &self,
        req: ModelCallRequest,
        bus: Rc<dyn AgentRunEventBus>,
    ) -> Result<ModelCallResult, AppError> {
        let streamed = supports_streaming(req.provider.clone()).is_some();
        let model = req.provider.model();
        let name = req.provider.name();
        bus.emit(EmittableEvent::ModelCallStarted {
            // A provider may surface a blank name.
            provider: if name.is_empty() {
                "unknown".to_owned()
            } else {
                name
            },
            model,
            streaming: streamed,
        });

        let pulse = bus.clone();
        let on_liveness: Rc<dyn Fn()> = Rc::new(move || {
            pulse.emit(EmittableEvent::Heartbeat {
                source: HeartbeatSource::ModelKeepalive,
            });
        });

        let response = (self.silent_stream)(SilentStreamArgs {
            chat_id: req.chat_id,
            system_prompt: req.system_prompt,
            session: req.session,
            provider: req.provider,
            tool_definitions: req.tool_definitions,
            external_signal: req.external_signal,
            on_liveness: Some(on_liveness),
            run_clock: req.run_clock,
            turn_context: req.turn_context,
        })
        .await?;

        // The answer delta comes from the final response.
        if !response.text.is_empty() {
            bus.emit(EmittableEvent::ModelDelta {
                channel: ModelDeltaChannel::Answer,
                text: response.text.clone(),
            });
        }

        let empty = is_empty_provider_response(&response);
        bus.emit(EmittableEvent::ModelCallFinished {
            stop_reason: response.stop_reason,
            empty,
            usage: response.usage.clone(),
        });

        Ok(ModelCallResult { response, empty })
    }
}

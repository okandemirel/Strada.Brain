//! `agent-core/events/agent-event.ts`: the one typed stream of a run.

use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::CancelReason;

use crate::agent_core::runner::agent_runner::TerminalStatus;
use crate::agents::agent_state::AgentPhase;
use crate::agents::providers::provider_core_interface::{StopReason, TokenUsage};
use crate::str_union::str_union;
use crate::tasks::types::{TaskProgressKind, TaskProgressSignal, TaskProgressUpdate};

/// Run-local sequence number, assigned by the bus.
pub type Seq = f64;

/// The envelope every event carries, stamped by the bus.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentEventBase {
    pub run_id: String,
    pub seq: Seq,
    /// Epoch milliseconds.
    pub ts: f64,
    /// Set on child runs.
    pub parent_run_id: Option<String>,
}

str_union!(ModelDeltaChannel {
    Answer = "answer",
    Reasoning = "reasoning",
    ToolArgs = "tool-args",
});
str_union!(HeartbeatSource {
    ModelKeepalive = "model-keepalive",
    ToolRevive = "tool-revive",
    LoopYield = "loop-yield",
    ToolRunning = "tool-running",
    ModelPending = "model-pending",
});

/// An event without the bus-stamped envelope: what `emit()` takes.
#[derive(Clone, Debug, PartialEq)]
pub enum EmittableEvent {
    RunStarted {
        prompt: JsString,
        mode: String,
    },
    RunEnding {
        reason: String,
    },
    RunEnded {
        status: TerminalStatus,
    },
    StepStarted {
        step: f64,
        phase: AgentPhase,
    },
    StepCompleted {
        step: f64,
        phase: AgentPhase,
    },
    PhaseChanged {
        from: AgentPhase,
        to: AgentPhase,
    },
    EpochRolled {
        epoch: f64,
    },
    Backoff {
        ms: f64,
        reason: String,
    },
    IntentAck {
        summary: JsString,
    },
    ModelCallStarted {
        provider: String,
        model: Option<String>,
        streaming: bool,
    },
    /// Only the `answer` channel is visible content.
    ModelDelta {
        channel: ModelDeltaChannel,
        text: JsString,
    },
    ModelToolCall {
        tool_name: String,
        tool_call_id: Value,
    },
    ModelCallFinished {
        stop_reason: StopReason,
        empty: bool,
        usage: Option<TokenUsage>,
    },
    ToolStarted {
        tool_name: String,
        tool_call_id: Value,
    },
    ToolFinished {
        tool_name: String,
        tool_call_id: Value,
        success: bool,
        error_category: Option<String>,
        touched_files: Option<Vec<String>>,
    },
    Narrative {
        signal: TaskProgressSignal,
    },
    Heartbeat {
        source: HeartbeatSource,
    },
    AskUser {
        question: JsString,
        visible_text: JsString,
    },
    ShowPlan {
        visible_text: JsString,
    },
    /// The error is already a string.
    Error {
        message: JsString,
        category: Option<String>,
        cancel_reason: Option<CancelReason>,
    },
    Capability {
        message: JsString,
    },
}

impl EmittableEvent {
    /// The `type` discriminant.
    pub fn event_type(&self) -> AgentEventType {
        match self {
            Self::RunStarted { .. } => "run.started",
            Self::RunEnding { .. } => "run.ending",
            Self::RunEnded { .. } => "run.ended",
            Self::StepStarted { .. } => "step.started",
            Self::StepCompleted { .. } => "step.completed",
            Self::PhaseChanged { .. } => "phase.changed",
            Self::EpochRolled { .. } => "epoch.rolled",
            Self::Backoff { .. } => "backoff",
            Self::IntentAck { .. } => "intent.ack",
            Self::ModelCallStarted { .. } => "model.call.started",
            Self::ModelDelta { .. } => "model.delta",
            Self::ModelToolCall { .. } => "model.tool_call",
            Self::ModelCallFinished { .. } => "model.call.finished",
            Self::ToolStarted { .. } => "tool.started",
            Self::ToolFinished { .. } => "tool.finished",
            Self::Narrative { .. } => "narrative",
            Self::Heartbeat { .. } => "heartbeat",
            Self::AskUser { .. } => "ask_user",
            Self::ShowPlan { .. } => "show_plan",
            Self::Error { .. } => "error",
            Self::Capability { .. } => "capability",
        }
    }
}

pub type AgentEventType = &'static str;

#[derive(Clone, Debug, PartialEq)]
pub struct AgentEvent {
    pub base: AgentEventBase,
    pub body: EmittableEvent,
}

/// `AgentEvent | TaskProgressUpdate`, what the progress adapter accepts.
#[derive(Clone, Debug, PartialEq)]
pub enum ProgressInput {
    Update(TaskProgressUpdate),
    Event(Box<AgentEvent>),
}

/// The only visible content: a model delta on the `answer` channel.
pub fn is_visible_content(e: &AgentEvent) -> bool {
    matches!(
        e.body,
        EmittableEvent::ModelDelta {
            channel: ModelDeltaChannel::Answer,
            ..
        }
    )
}

fn status(message: &JsString) -> TaskProgressUpdate {
    signal(TaskProgressKind::Status, message.clone())
}

fn signal(kind: TaskProgressKind, message: JsString) -> TaskProgressUpdate {
    TaskProgressUpdate::Signal(TaskProgressSignal {
        kind,
        message,
        user_summary: None,
        reason: None,
        files: None,
        tool_names: None,
        delegation_type: None,
    })
}

/// The adapter in front of an `onProgress` sink: an update passes through, a narrative is
/// unwrapped, errors and capability notices are status lines, everything else is a heartbeat.
pub fn agent_event_to_task_progress(e: ProgressInput) -> TaskProgressUpdate {
    let event = match e {
        ProgressInput::Update(update) => return update,
        ProgressInput::Event(event) => event,
    };
    match event.body {
        EmittableEvent::Narrative { signal } => TaskProgressUpdate::Signal(signal),
        EmittableEvent::Error { ref message, .. } | EmittableEvent::Capability { ref message } => {
            status(message)
        }
        _ => signal(TaskProgressKind::Heartbeat, JsString::new()),
    }
}

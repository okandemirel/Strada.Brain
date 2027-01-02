//! `tasks/orchestrator-contract.ts`: what the task system needs from the orchestrator and the
//! two halves of the task system from each other.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::AbortSignal;

use crate::AppError;
use crate::str_union::str_union;
use crate::supervisor::supervisor_types::SupervisorResult;
use crate::tasks::types::{Task, TaskProgressUpdate};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSummary {
    pub id: String,
    pub status: String,
    pub chat_id: String,
    pub prompt: JsString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskLink {
    pub id: String,
    pub parent_id: Option<String>,
}

/// What the background executor needs from the task manager.
pub trait ITaskManager {
    fn update_status(&self, id: &str, status: &str) -> Result<(), AppError>;
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError>;
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError>;
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError>;
    /// Appends a notice to a blocked task and announces it again.
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError>;

    /// `announceBlockedOnce?()`: runs `f` (a synchronous block plus notice) and announces the
    /// block once. A manager without it just runs it.
    fn announce_blocked_once(
        &self,
        id: &str,
        f: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        let _ = id;
        f()
    }

    fn attach_goal_root(&self, task_id: &str, goal_root_id: &str) -> Result<(), AppError>;
    /// Resubmits a blocked goal tree, keeping every completed node.
    fn retry_goal_root(&self, goal_root_id: &str, node_id: Option<&str>)
    -> Result<Value, AppError>;
    /// Resubmits a task's original prompt.
    fn retry_task(&self, task_id: &str) -> Result<Value, AppError>;
    /// Executing tasks with no progress signal since the cutoff.
    fn list_stuck_executing(&self, older_than_ms: f64) -> Result<Vec<Value>, AppError>;
    /// `touch?()`: bumps the liveness clock without recording progress.
    fn touch(&self, id: &str) -> Result<(), AppError> {
        let _ = id;
        Ok(())
    }
    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<TaskSummary>, AppError>;
    /// Plans a stalled goal again from scratch with the failure reasons as input.
    fn replan_goal_root(
        &self,
        goal_root_id: &str,
        failure_reasons: Option<&[JsString]>,
    ) -> Result<Value, AppError>;
    fn get_status(&self, id: &str) -> Result<Option<TaskLink>, AppError>;
    fn has_active_foreground_tasks(
        &self,
        excluded_chat_ids: Option<&[String]>,
    ) -> Result<bool, AppError>;
}

/// `onProgress`: what recording the update throws is the caller's.
pub type ProgressSink = Rc<dyn Fn(TaskProgressUpdate) -> Result<(), AppError>>;

/// What the task manager needs from the background executor.
pub trait IBackgroundExecutor {
    fn enqueue(
        &self,
        task: Task,
        signal: AbortSignal,
        on_progress: ProgressSink,
    ) -> Result<(), AppError>;
    fn pause_conversation(&self, conversation_key: &str) -> Result<(), AppError>;
    fn resume_conversation(&self, conversation_key: &str) -> Result<(), AppError>;
    fn is_conversation_paused(&self, conversation_key: &str) -> Result<bool, AppError>;
}

/// What the task system needs from an orchestrator. The port and the clock are the engine's own
/// types, which the executor recovers from the `Any`.
pub trait IOrchestrator {
    /// The port bundle the runner drives.
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError>;
    /// The injected clock.
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError>;

    /// `evaluateSupervisorAdmission?`: a host that has it answers the hook the executor's unit
    /// makes of it (`sb_tasks`' `admission_hook`).
    fn supervisor_admission(&self) -> Option<Rc<dyn std::any::Any>> {
        None
    }

    /// `setLivenessCallback?()`: called after every tool execution.
    fn set_liveness_callback(&self, callback: Rc<dyn Fn()>) {
        let _ = callback;
    }
}

str_union!(SupervisorAdmissionPath {
    Supervisor = "supervisor",
    DirectWorker = "direct_worker",
});
str_union!(SupervisorAdmissionReason {
    Eligible = "eligible",
    MultimodalPassthrough = "multimodal_passthrough",
    Busy = "busy",
    LowComplexity = "low_complexity",
    NotDecomposable = "not_decomposable",
    SupervisorOff = "supervisor_off",
    Unavailable = "unavailable",
    SupervisorError = "supervisor_error",
});

#[derive(Clone, Debug)]
pub enum SupervisorAdmissionDecision {
    Supervisor { result: Box<SupervisorResult> },
    DirectWorker { reason: SupervisorAdmissionReason },
}

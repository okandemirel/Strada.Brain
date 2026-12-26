//! `agents/orchestrator-reflection-handler.ts`: the REFLECTING phase's done, replan and continue
//! branches of both loops. The end-turn handler runs the same completion with its own choices
//! (`CompletionMode`).

pub mod decisions;
pub(crate) mod finish;
pub(crate) mod gates;
pub(crate) mod recovery;
pub mod types;

pub use decisions::{
    handle_bg_reflection_continue, handle_bg_reflection_done, handle_bg_reflection_replan,
    handle_interactive_reflection_continue, handle_interactive_reflection_done,
    handle_interactive_reflection_replan,
};
pub use types::{
    ActionStatus, BgHandlerContext, BgReflectionContext, HandlerCore, InteractiveHandlerContext,
    InteractiveReflectionContext, LoopAction, ReflectionLoopAction,
};

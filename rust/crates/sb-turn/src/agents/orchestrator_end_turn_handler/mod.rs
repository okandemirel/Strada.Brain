//! `agents/orchestrator-end-turn-handler.ts`: the final-response branches of both loops.

pub mod end_turn;
pub mod synthesis_routing;

pub use end_turn::pipeline::{
    BgEndTurnContext, EndTurnLoopAction, InteractiveEndTurnContext, handle_bg_end_turn,
    handle_interactive_end_turn,
};
pub use synthesis_routing::should_synthesize;

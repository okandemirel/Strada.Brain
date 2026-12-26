//! `agents/session-compaction.ts`: the pipeline that reduces the tokens of a conversation
//! history. Summary text is carried inside the pipeline as messages of role `system`; they never
//! leave it.

mod model;
mod policy;
mod repair;
mod shrink;
mod stages;
mod summary;

pub use model::{MessageGroup, MessageGroupKind, estimate_tokens, group_messages};
pub use policy::{
    COMPACTION_CONVERSATION_FLOOR_RATIO, COMPACTION_TARGET_FLOOR_TOKENS, COMPACTION_TARGET_RATIO,
    COMPACTION_TRIGGER_RATIO, CompactionDecision, CompactionDecisionInput, CompactionOptions,
    CompactionResult, DEFAULT_CONTEXT_WINDOW, RETRY_COMPACTION_FLOOR_TOKENS, TOOL_SHARE_WARN_RATIO,
    compact_for_retry, compact_session, decide_compaction, is_hard_timeout_error,
    tool_schema_tokens,
};
pub use repair::{COMPACTED_CONVERSATION_NOTE, drop_orphan_tool_messages};
pub use shrink::image_note;
pub use summary::{MAX_ROLLING_SUMMARY_CHARS, cap_rolling_summary};

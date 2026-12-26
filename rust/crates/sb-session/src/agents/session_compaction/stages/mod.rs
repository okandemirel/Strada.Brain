//! The stages of the pipeline. The third one of the original, a sliding window, never cuts with
//! the group counts its callers pass and is not ported.

mod summarize;
mod tool_results;
mod truncate;

pub(super) use summarize::summarization;
pub(super) use tool_results::{compact_tool_input, tool_result_compaction, with_call_inputs};
pub(super) use truncate::hard_truncation;

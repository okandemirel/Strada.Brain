//! Is the run reading without getting anywhere?

use sb_js::JsString;
use sb_js::number::number_to_string;

use super::ControlLoopTracker;
use crate::agents::autonomy::constants::{MUTATION_TOOLS, StallClass, stall_class_of};
use crate::agents::autonomy::review_text::js;

#[derive(Clone, Debug, PartialEq)]
pub struct ReadOnlyStall {
    pub calls: u32,
    pub reason: String,
}

impl ControlLoopTracker {
    pub const READ_ONLY_STALL_THRESHOLD: u32 = 8;
    /// Consecutive read-only calls, distinct ones, before reading is not progress.
    pub const READ_ONLY_STREAK_LIMIT: u32 = 24;
    /// This long without a progress tool is a stall at any pace, after the calls below.
    pub const READ_ONLY_STALL_MS: f64 = 15.0 * 60_000.0;
    pub const READ_ONLY_TIME_MIN_CALLS: u32 = 3;

    /// `result_fingerprint` is what the call returned: only a check uses it.
    pub fn mark_tool_execution(
        &mut self,
        tool_name: Option<&str>,
        call_fingerprint: Option<&JsString>,
        result_fingerprint: Option<&JsString>,
    ) {
        let named = tool_name.filter(|n| !n.is_empty());
        let stall_class = match named {
            Some(name) => {
                let read_only = self.tool_metadata.as_ref().and_then(|m| m(name));
                stall_class_of(name, read_only)
            }
            None => StallClass::Progress,
        };
        self.track_repeated_check(
            tool_name.filter(|_| stall_class == StallClass::Neutral),
            call_fingerprint,
            result_fingerprint,
        );
        let progresses = stall_class == StallClass::Progress;
        let mutates = named.is_none_or(|n| MUTATION_TOOLS.contains(&n)) || progresses;
        if mutates {
            self.consecutive_no_tool_gates = 0;
            self.mutations_since_last_reset = true;
        }
        if progresses {
            self.consecutive_read_only_tool_calls = 0;
            self.read_only_streak_reports = 0;
            self.last_read_only_fingerprint = None;
            self.same_read_only_fingerprint_count = 0;
            self.read_only_since = None;
        } else if stall_class == StallClass::Reading {
            // A verifier run neither extends the streak nor ends it.
            self.consecutive_read_only_tool_calls += 1;
            if self.read_only_since.is_none() {
                self.read_only_since = Some((self.now)());
            }
            let fingerprint = call_fingerprint
                .cloned()
                .or_else(|| tool_name.map(JsString::from));
            if fingerprint == self.last_read_only_fingerprint {
                self.same_read_only_fingerprint_count += 1;
            } else {
                self.last_read_only_fingerprint = fingerprint;
                self.same_read_only_fingerprint_count = 1;
            }
        }
    }

    /// Count a check that returns exactly what the same check returned last time.
    fn track_repeated_check(
        &mut self,
        check_tool: Option<&str>,
        call_fingerprint: Option<&JsString>,
        result_fingerprint: Option<&JsString>,
    ) {
        let (Some(tool), Some(result)) = (check_tool, result_fingerprint) else {
            self.last_check_fingerprint = None;
            self.same_check_result_count = 0;
            return;
        };
        let call = call_fingerprint
            .cloned()
            .unwrap_or_else(|| JsString::from(tool));
        let fingerprint = Some(js!(call, "\u{0}", result));
        if fingerprint == self.last_check_fingerprint {
            self.same_check_result_count += 1;
        } else {
            self.last_check_fingerprint = fingerprint;
            self.same_check_result_count = 1;
        }
    }

    pub fn read_only_stall(&self) -> Option<ReadOnlyStall> {
        let same_read = self.same_read_only_fingerprint_count;
        if same_read >= Self::READ_ONLY_STALL_THRESHOLD {
            return Some(ReadOnlyStall {
                calls: same_read,
                reason: format!(
                    "Agent repeated the same read-only call {same_read} times without any file mutation."
                ),
            });
        }
        let same_check = self.same_check_result_count;
        if same_check >= Self::READ_ONLY_STALL_THRESHOLD {
            return Some(ReadOnlyStall {
                calls: same_check,
                reason: format!(
                    "Agent ran the same check {same_check} times with identical input and an identical result without any file mutation."
                ),
            });
        }
        let calls = self.consecutive_read_only_tool_calls;
        if calls >= Self::READ_ONLY_STREAK_LIMIT {
            return Some(ReadOnlyStall {
                calls,
                reason: format!(
                    "Agent executed {calls} consecutive read-only tool calls without any file mutation."
                ),
            });
        }
        let since = self.read_only_since?;
        if calls >= Self::READ_ONLY_TIME_MIN_CALLS
            && (self.now)() - since >= Self::READ_ONLY_STALL_MS
        {
            let minutes = sb_js::number::round(((self.now)() - since) / 60_000.0);
            return Some(ReadOnlyStall {
                calls,
                reason: format!(
                    "Agent spent {} minutes on {calls} consecutive read-only tool calls without any file mutation.",
                    number_to_string(minutes)
                ),
            });
        }
        None
    }

    /// The stall, once per streak: reporting restarts the count.
    pub fn take_unreported_read_only_stall(&mut self) -> Option<ReadOnlyStall> {
        let stall = self.read_only_stall()?;
        self.reset_read_only_streak();
        self.read_only_streak_reports += 1;
        self.stall_episodes += 1;
        Some(stall)
    }

    /// Streaks since the last change, or 2 once this run has stalled twice in all.
    pub fn get_read_only_streak_reports(&self) -> u32 {
        let floor = if self.stall_episodes >= 2 { 2 } else { 0 };
        self.read_only_streak_reports.max(floor)
    }

    /// The count, the repeated-call counter and the clock together.
    pub(super) fn reset_read_only_streak(&mut self) {
        self.consecutive_read_only_tool_calls = 0;
        self.last_read_only_fingerprint = None;
        self.same_read_only_fingerprint_count = 0;
        self.read_only_since = None;
        self.last_check_fingerprint = None;
        self.same_check_result_count = 0;
    }
}

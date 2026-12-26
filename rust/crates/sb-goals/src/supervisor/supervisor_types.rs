//! `supervisor/supervisor-types.ts`: capability tags, tagged nodes and verdicts. The results and
//! the context of a run are declared below this crate and named here again.

use std::ops::Deref;

use sb_contracts::goals::types::GoalNode;
use sb_js::JsString;

pub use sb_contracts::config::subsystem_config_types::{SupervisorConfig, VerificationConfig};
pub use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus, SupervisorContext, SupervisorResult,
    VerificationReport,
};

/// A union of string literals: its values and their text.
macro_rules! text_union {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }
    };
}

text_union!(
    /// What a provider or model can do.
    CapabilityTag {
        Reasoning = "reasoning",
        Vision = "vision",
        CodeGen = "code-gen",
        ToolUse = "tool-use",
        LongContext = "long-context",
        Speed = "speed",
        Cost = "cost",
        Quality = "quality",
        Creative = "creative",
    }
);

text_union!(Preference {
    Speed = "speed",
    Cost = "cost",
    Quality = "quality",
});

text_union!(CapabilitySource {
    Heuristic = "heuristic",
    LlmTriage = "llm-triage",
    Hybrid = "hybrid",
});

#[derive(Clone, Debug, PartialEq)]
pub struct CapabilityProfile {
    pub primary: Vec<CapabilityTag>,
    pub preference: Preference,
    pub confidence: f64,
    pub source: CapabilitySource,
}

/// A goal node with its capability tags and, once chosen, its provider.
#[derive(Clone, Debug, PartialEq)]
pub struct TaggedGoalNode {
    pub node: GoalNode,
    pub capability_profile: CapabilityProfile,
    /// The node's own time budget, told to the worker. Not part of the visible label.
    pub time_budget_notice: Option<JsString>,
    pub assigned_provider: Option<String>,
    pub assigned_model: Option<String>,
}

impl Deref for TaggedGoalNode {
    type Target = GoalNode;

    fn deref(&self) -> &GoalNode {
        &self.node
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScoreBreakdown {
    pub capability_score: f64,
    pub preference_score: f64,
    pub history_score: f64,
}

/// A scored provider and model for a node.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderScore {
    pub provider_name: String,
    pub model: String,
    pub score: f64,
    pub breakdown: ScoreBreakdown,
}

text_union!(
    /// `skipped`: no verifier looked at the node.
    Verdict {
        Approve = "approve",
        FlagIssues = "flag_issues",
        Reject = "reject",
        Skipped = "skipped",
    }
);

text_union!(
    /// Why a skipped verdict is one.
    Unanswered {
        Empty = "empty",
        ReasoningOnly = "reasoning-only",
        NoHealthyVerifier = "no-healthy-verifier",
        Threw = "threw",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct VerificationVerdict {
    pub verdict: Verdict,
    pub issues: Option<Vec<JsString>>,
    pub verifier_provider: String,
    /// `false` when the reviewer was the worker's own provider.
    pub independent: Option<bool>,
    pub unanswered: Option<Unanswered>,
}

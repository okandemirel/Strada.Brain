//! The shapes and constants of `campaign/producer-evidence.ts`.

use sb_js::JsString;
use sb_js::json::Object;

pub use sb_values::campaign::producer_evidence::MAX_SESSIONS_PER_RUN;

/// A record larger than this is refused whole, never truncated into a pass.
pub const MAX_EVIDENCE_BYTES: usize = 1024 * 1024;
/// At most this many sessions in one record.
pub const MAX_SESSION_OBSERVATIONS: usize = 24;

/// One run's wall-clock budget.
pub const PLAY_RUN_BUDGET_MS: f64 = 45.0 * 60.0 * 1000.0;
/// The producer's own defaults, for a spec that states neither.
pub const DEFAULT_SESSION_DEADLINE_SECONDS: f64 = 45.0;
pub const DEFAULT_BOOT_DEADLINE_SECONDS: f64 = 30.0;

/// A union of string literals, with the text of each.
macro_rules! literals {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant,)*
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)*
                }
            }

            /// The member whose text this is.
            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($text => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

literals!(
    /// What kind of measurement a run was asked for.
    EvidenceKind {
        Compile = "compile",
        PlaymodeSuite = "playmode-suite",
        PlayerBuild = "player-build",
        Playthrough = "playthrough",
        PlayerInstall = "player-install",
    }
);

literals!(
    /// Which producer medium made it.
    EvidenceMedium {
        Compiler = "compiler",
        Editor = "editor",
        Builder = "builder",
        Player = "player",
        Emulator = "emulator",
        Simulator = "simulator",
        Device = "device",
    }
);

literals!(
    /// Where a session's identity came from.
    IdentitySource {
        ActiveSession = "active-session",
        StartAcceptance = "start-acceptance",
        Unverified = "unverified",
    }
);

literals!(
    /// Why a record was not admitted.
    EvidenceRefusal {
        EvidenceMissing = "EVIDENCE_MISSING",
        EvidenceTooLarge = "EVIDENCE_TOO_LARGE",
        EvidenceSchemaInvalid = "EVIDENCE_SCHEMA_INVALID",
        EvidenceVersionUnsupported = "EVIDENCE_VERSION_UNSUPPORTED",
        RunUnknown = "RUN_UNKNOWN",
        RunConflict = "RUN_CONFLICT",
        KindMismatch = "KIND_MISMATCH",
        MediumMismatch = "MEDIUM_MISMATCH",
        TargetMismatch = "TARGET_MISMATCH",
        RevisionMismatch = "REVISION_MISMATCH",
        SourceDirty = "SOURCE_DIRTY",
        ArtifactMissing = "ARTIFACT_MISSING",
        ArtifactMismatch = "ARTIFACT_MISMATCH",
        ProcessIncomplete = "PROCESS_INCOMPLETE",
        ProcessFailed = "PROCESS_FAILED",
        ProcessUnmeasured = "PROCESS_UNMEASURED",
        SessionMissing = "SESSION_MISSING",
        SessionUnverified = "SESSION_UNVERIFIED",
        SessionMismatch = "SESSION_MISMATCH",
    }
);

/// The medium a ticket asked for, or the media it accepts.
#[derive(Clone, Debug, PartialEq)]
pub enum AskedMedium {
    One(EvidenceMedium),
    AnyOf(Vec<EvidenceMedium>),
}

/// What the coordinator fixed before the work ran.
#[derive(Clone, Debug, PartialEq)]
pub struct EvidenceBinding {
    pub campaign_id: String,
    pub generation: f64,
    pub milestone_id: String,
    pub attempt_id: String,
    pub run_id: String,
    pub kind: EvidenceKind,
    pub medium: AskedMedium,
    pub revision: String,
    pub dirty: bool,
    pub target: Option<String>,
    pub process_owned: Option<bool>,
    pub owns_process: Option<Vec<EvidenceMedium>>,
    pub artifact_sha256: Option<String>,
}

/// The sessions a play-through was asked to play.
#[derive(Clone, Debug, PartialEq)]
pub enum RequestedSessions {
    All,
    List(Vec<f64>),
}

/// A ticket the coordinator persists before dispatching the work.
#[derive(Clone, Debug, PartialEq)]
pub struct EvidenceTicket {
    pub binding: EvidenceBinding,
    pub issued_at: f64,
    pub requested_sessions: Option<RequestedSessions>,
}

/// How the producer's process ended, as the transport observed it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExecutionObservation {
    pub completed: bool,
    pub exit_code: Option<f64>,
    pub timed_out: bool,
}

/// One session a play-through says it played.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionObservation {
    pub identity_source: Option<IdentitySource>,
    pub requested_index: f64,
    pub index: f64,
    pub observed_index: Option<f64>,
    pub identity_verified: bool,
    pub actions: f64,
    pub outcome: JsString,
    pub reached_outcome: bool,
    pub seconds: f64,
}

/// The record a producer returns for the run it was given; `schemaVersion` is always 1.
#[derive(Clone, Debug, PartialEq)]
pub struct ProducerEvidence {
    pub run_id: JsString,
    pub kind: EvidenceKind,
    pub medium: EvidenceMedium,
    pub revision: Option<JsString>,
    pub target: Option<JsString>,
    pub artifact_sha256: Option<JsString>,
    pub execution: ExecutionObservation,
    pub sessions: Option<Vec<SessionObservation>>,
    pub session_count: Option<f64>,
    pub payload: Option<Object>,
}

/// The receiver's answer: admitted, or refused with the first reason in order.
#[derive(Clone, Debug, PartialEq)]
pub enum EvidenceDecision {
    Admitted {
        record_sha256: String,
        record: Box<ProducerEvidence>,
    },
    Refused {
        refusal: EvidenceRefusal,
        detail: JsString,
    },
}

/// What the caller observed when the run ended.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReceiveOptions {
    pub revision_now: Option<String>,
    pub dirty_now: Option<bool>,
    pub artifact_sha256: Option<String>,
    /// The caller could not read the project's repository state at all.
    pub source_unknown: Option<bool>,
}

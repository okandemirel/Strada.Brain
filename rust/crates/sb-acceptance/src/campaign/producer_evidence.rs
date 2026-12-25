//! `campaign/producer-evidence.ts`: evidence the coordinator asked for, bound to what it asked
//! about.

pub use super::evidence::admit::{issue_run_id, receive_evidence, record_sha256};
pub use super::evidence::parse::{is_sha256, parse_producer_evidence};
pub use super::evidence::session_plan::{
    next_session_batch, sessions_requested, sessions_that_fit_one_run,
};
pub use super::evidence::types::{
    AskedMedium, DEFAULT_BOOT_DEADLINE_SECONDS, DEFAULT_SESSION_DEADLINE_SECONDS, EvidenceBinding,
    EvidenceDecision, EvidenceKind, EvidenceMedium, EvidenceRefusal, EvidenceTicket,
    ExecutionObservation, IdentitySource, MAX_EVIDENCE_BYTES, MAX_SESSION_OBSERVATIONS,
    MAX_SESSIONS_PER_RUN, PLAY_RUN_BUDGET_MS, ProducerEvidence, ReceiveOptions, RequestedSessions,
    SessionObservation,
};

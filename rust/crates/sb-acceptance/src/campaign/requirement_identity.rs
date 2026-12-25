//! `campaign/requirement-identity.ts`: which requirement a proof belongs to across GDD
//! revisions. `id` names a requirement as worded, `lineage` the requirement across rewordings.

pub use super::requirement::codec::{
    DecodedRequirement, RequirementIdentity, decode_identities, decode_requirement,
    encode_requirement, requirement_text, requirement_texts,
};
pub use super::requirement::fingerprint::{
    content_fingerprint, mint_requirement_id, subject_fingerprint, wording_fingerprint,
};
pub use super::requirement::normalize::{
    IRREGULAR_STEMS, content_tokens, measured_content, normalize_wording, stem_word,
};
pub use super::requirement::reconcile::{
    GddRevision, Identified, ReconcileInput, ReconcileResult, identify_requirements,
    reconcile_requirements,
};

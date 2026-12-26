//! The identifiers. Each is a template type in the source (`` `instinct_${string}` `` and so on),
//! which has no run-time value.

pub type InstinctId = String;
pub type TrajectoryId = String;
pub type VerdictId = String;
pub type ErrorPatternId = String;
pub type ObservationId = String;
pub type SolutionId = String;
pub type EvolutionProposalId = String;
pub type RuntimeArtifactId = String;
pub type ContextConditionId = String;

/// `randomUUID()`.
fn random_uuid() -> Result<String, getrandom::Error> {
    let mut b = [0_u8; 16];
    getrandom::fill(&mut b)?;
    Ok(sb_js::uuid_v4(b))
}

pub fn create_instinct_id() -> Result<InstinctId, getrandom::Error> {
    Ok(format!("instinct_{}", random_uuid()?))
}

pub fn create_runtime_artifact_id() -> Result<RuntimeArtifactId, getrandom::Error> {
    Ok(format!("artifact_{}", random_uuid()?))
}

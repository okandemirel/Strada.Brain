//! `agents/providers/selection/model-verdicts.ts`: the types only.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerdictLabel {
    Unproven,
    Strong,
    Good,
    Mixed,
    Weak,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VerdictRecord {
    pub n: f64,
    pub successes: f64,
    pub score: f64,
    pub label: VerdictLabel,
}

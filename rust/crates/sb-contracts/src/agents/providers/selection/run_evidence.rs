//! `RunEvidence` of `agents/providers/selection/run-evidence.ts`.

use crate::str_union::str_union;

str_union!(RunChanged {
    Yes = "yes",
    No = "no",
    Unknown = "unknown",
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunEvidence {
    pub admits: bool,
    pub undone: bool,
    pub changed: RunChanged,
    pub claims: bool,
}

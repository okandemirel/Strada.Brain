//! What the tests of unit W8-AGT4 reach that the class keeps to itself. Test builds only.

use sb_contracts::AppError;

use super::Orchestrator;

impl Orchestrator {
    pub fn is_provider_refusal_for_tests(message: &str) -> Result<bool, AppError> {
        Self::is_provider_refusal(message)
    }
}

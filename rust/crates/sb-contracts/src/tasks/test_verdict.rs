//! `TaskTestVerdict` and `TaskRunIntegrity` of `tasks/test-verdict.ts`.

use sb_values::agents::autonomy::terminal_key::RunIntegrity;

#[derive(Clone, Debug, PartialEq)]
pub struct TaskRunIntegrity {
    pub run: RunIntegrity,
    pub infrastructure_errors: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskTestVerdict {
    pub tests_green: Option<bool>,
    pub detail: String,
    pub unfiltered: Option<bool>,
    pub failed_tests: Option<Vec<String>>,
    pub failed_tests_omitted: Option<f64>,
    pub asset_sourcing_blind: Option<String>,
    pub run_integrity: Option<TaskRunIntegrity>,
}

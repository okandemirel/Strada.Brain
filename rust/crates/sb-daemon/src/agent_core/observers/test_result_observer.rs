//! `agent-core/observers/test-result-observer.ts`: the latest test run.
//! W9-03, owner list: written and never wired.

use std::cell::{Cell, RefCell};

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;

use crate::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, Observer, create_observation,
};

#[derive(Clone, Debug, Default)]
pub struct TestResult {
    pub passed: f64,
    pub failed: f64,
    pub skipped: f64,
    pub duration: f64,
    pub timestamp: f64,
    pub failed_tests: Option<Vec<JsString>>,
}

#[derive(Default)]
pub struct TestResultObserver {
    last_result: RefCell<Option<TestResult>>,
    reported: Cell<bool>,
}

impl TestResultObserver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Called after a test run.
    pub fn push_result(&self, result: TestResult) {
        *self.last_result.borrow_mut() = Some(result);
        self.reported.set(false);
    }
}

fn strings(list: &[JsString], most: usize) -> Vec<JsString> {
    list.iter().take(most).cloned().collect()
}

impl Observer for TestResultObserver {
    fn name(&self) -> &str {
        "test-result-observer"
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        let last = self.last_result.borrow();
        let Some(result) = last.as_ref().filter(|_| !self.reported.get()) else {
            return Ok(Vec::new());
        };
        self.reported.set(true);
        let passed = number_to_string(result.passed);
        let skipped = number_to_string(result.skipped);

        if result.failed > 0.0 {
            let listed = result
                .failed_tests
                .as_deref()
                .map(|tests| sb_js::js_join(&strings(tests, 5), ", "))
                .unwrap_or_default();
            let mut summary = JsString::from(format!(
                "{} test(s) failed ({passed} passed, {skipped} skipped)",
                number_to_string(result.failed)
            ));
            if !listed.is_empty() {
                summary.push_str(": ");
                summary.push(&listed);
            }
            let mut context = Object::new();
            context.insert("passed", Value::from(result.passed));
            context.insert("failed", Value::from(result.failed));
            context.insert("skipped", Value::from(result.skipped));
            context.insert(
                "failedTests",
                result
                    .failed_tests
                    .as_deref()
                    .map_or(Value::Undefined, |t| {
                        Value::Array(strings(t, 10).into_iter().map(Value::String).collect())
                    }),
            );
            return Ok(vec![create_observation(
                ObservationSource::Test,
                summary,
                ObservationOptions {
                    priority: Some(80.0),
                    context: Some(context),
                    actionable: None,
                },
            )]);
        }

        Ok(vec![create_observation(
            ObservationSource::Test,
            format!("All {passed} tests passed ({skipped} skipped)"),
            ObservationOptions {
                priority: Some(5.0),
                context: None,
                actionable: Some(false),
            },
        )])
    }
}

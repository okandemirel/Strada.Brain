//! `agents/failure-classifier.ts`: what kind of failure a step's summary reports.

use std::cell::RefCell;

use sb_contracts::agents::agent_state::StepResult;
use sb_js::jsre::RegExp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureType {
    Compilation,
    Test,
    Runtime,
    Environment,
    Logic,
    Unknown,
}

impl FailureType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compilation => "compilation",
            Self::Test => "test",
            Self::Runtime => "runtime",
            Self::Environment => "environment",
            Self::Logic => "logic",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FailureClassification {
    pub r#type: FailureType,
}

/// Source, flags and the type it says, in the order they are tried.
const FAILURE_PATTERNS: [(&str, &str, FailureType); 5] = [
    (r"CS\d{4}", "", FailureType::Compilation),
    (r"MSB\d+", "", FailureType::Compilation),
    (r"FAIL|Assert|Expected.*Actual", "i", FailureType::Test),
    (
        r"Exception|NullReference|StackOverflow",
        "",
        FailureType::Runtime,
    ),
    (r"ENOENT|EACCES|not found", "i", FailureType::Environment),
];

thread_local! {
    static COMPILED: RefCell<Vec<(RegExp, FailureType)>> = RefCell::new(
        FAILURE_PATTERNS
            .iter()
            .filter_map(|(source, flags, kind)| {
                let source: Vec<u16> = source.encode_utf16().collect();
                RegExp::new(&source, flags).ok().map(|re| (re, *kind))
            })
            .collect(),
    );
}

pub fn classify_failure(step: &StepResult) -> FailureClassification {
    let text = step.summary.units();
    let r#type = COMPILED.with_borrow_mut(|patterns| {
        patterns
            .iter_mut()
            .find_map(|(re, kind)| re.test(text).then_some(*kind))
    });
    FailureClassification {
        r#type: r#type.unwrap_or(FailureType::Unknown),
    }
}

const SAME_TYPE_REPLAN_THRESHOLD: usize = 3;

pub fn should_force_replan(steps: &[StepResult]) -> bool {
    if steps.len() < SAME_TYPE_REPLAN_THRESHOLD {
        return false;
    }
    let types: Vec<FailureType> = steps
        .iter()
        .skip(steps.len() - SAME_TYPE_REPLAN_THRESHOLD)
        .map(|step| classify_failure(step).r#type)
        .collect();
    types.windows(2).all(|pair| pair.first() == pair.last())
}

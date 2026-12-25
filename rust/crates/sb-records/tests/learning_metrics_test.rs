//! Counterparts of `src/learning/learning-metrics.test.ts`.

use std::rc::Rc;

use sb_js::JsString;
use sb_records::learning::learning_metrics::LearningMetrics;

fn fresh() -> Rc<LearningMetrics> {
    LearningMetrics::reset();
    LearningMetrics::get_instance()
}

/// `toBeCloseTo(expected)`, two digits.
fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 0.005, "{actual} != {expected}");
}

#[test]
fn singleton_returns_the_same_instance() {
    LearningMetrics::reset();
    let a = LearningMetrics::get_instance();
    let b = LearningMetrics::get_instance();
    assert!(Rc::ptr_eq(&a, &b));
}

#[test]
fn reset_clears_counters_and_creates_a_new_instance() {
    let a = fresh();
    a.record_reflection_done();
    assert_eq!(a.get_reflection_stats().total_done, 1.0);

    LearningMetrics::reset();
    let b = LearningMetrics::get_instance();
    assert!(!Rc::ptr_eq(&a, &b));
    assert_eq!(b.get_reflection_stats().total_done, 0.0);
}

#[test]
fn records_done_and_override_correctly() {
    let m = fresh();
    m.record_reflection_done();
    m.record_reflection_done();
    m.record_reflection_override();

    let stats = m.get_reflection_stats();
    assert_eq!(stats.total_done, 2.0);
    assert_eq!(stats.total_overrides, 1.0);
    assert_eq!(stats.override_rate, 0.5);
}

#[test]
fn override_rate_is_0_when_no_reflections_done() {
    let stats = fresh().get_reflection_stats();
    assert_eq!(stats.total_done, 0.0);
    assert_eq!(stats.total_overrides, 0.0);
    assert_eq!(stats.override_rate, 0.0);
}

#[test]
fn tracks_agreement_rate() {
    let m = fresh();
    m.record_consensus_result(true, "review".into(), "ok".into());
    m.record_consensus_result(true, "review".into(), "ok".into());
    m.record_consensus_result(false, "re-execute".into(), "mismatch".into());

    let stats = m.get_consensus_stats();
    assert_eq!(stats.total_verifications, 3.0);
    close(stats.agreement_rate, 2.0 / 3.0);
    assert_eq!(stats.disagreements.len(), 1);
    assert_eq!(
        stats.disagreements[0].strategy,
        JsString::from("re-execute")
    );
}

#[test]
fn caps_disagreements_at_50() {
    let m = fresh();
    for i in 0..60 {
        m.record_consensus_result(false, "review".into(), format!("entry-{i}").as_str().into());
    }
    let stats = m.get_consensus_stats();
    assert_eq!(stats.disagreements.len(), 50);
    assert_eq!(stats.disagreements[0].reasoning, JsString::from("entry-10"));
    assert_eq!(
        stats.disagreements[49].reasoning,
        JsString::from("entry-59")
    );
}

#[test]
fn returns_0_agreement_rate_when_no_verifications() {
    assert_eq!(fresh().get_consensus_stats().agreement_rate, 0.0);
}

#[test]
fn disagreements_array_is_a_copy() {
    let m = fresh();
    m.record_consensus_result(false, "review".into(), "test".into());
    let d1 = m.get_consensus_stats().disagreements;
    let d2 = m.get_consensus_stats().disagreements;
    assert_ne!(d1.as_ptr(), d2.as_ptr());
    assert_eq!(d1, d2);
}

#[test]
fn calculates_success_rate_correctly() {
    let m = fresh();
    m.record_outcome(true, 2.0);
    m.record_outcome(false, 1.0);
    m.record_outcome(true, 3.0);

    let stats = m.get_outcome_stats();
    assert_eq!(stats.total_tracked, 3.0);
    close(stats.success_rate, 2.0 / 3.0);
    assert_eq!(stats.instincts_updated, 6.0);
}

#[test]
fn returns_0_success_rate_when_no_outcomes_tracked() {
    let m = fresh();
    assert_eq!(m.get_outcome_stats().success_rate, 0.0);
    assert_eq!(m.get_outcome_stats().total_tracked, 0.0);
}

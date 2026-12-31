//! The redaction count of the dashboard's metrics. Its own file: the callback is the process's.

#![allow(clippy::unwrap_used)]

use sb_app::core::bootstrap::compose::providers::count_sanitized_secrets;
use sb_records::dashboard::metrics::MetricsCollector;

#[test]
fn a_redaction_on_another_thread_is_counted() {
    let metrics = MetricsCollector::new();
    count_sanitized_secrets(&metrics);
    std::thread::spawn(|| sb_log::secret_patterns::emit_sanitization_event(2))
        .join()
        .unwrap();
    sb_log::secret_patterns::emit_sanitization_event(1);
    let stats = metrics.get_snapshot(None).security_stats.unwrap();
    assert_eq!(stats.secrets_sanitized, 3.0);
}

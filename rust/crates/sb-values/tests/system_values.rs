//! What is the system's own: the platform's name and the clock an error is stamped with.

use sb_values::common::errors::AppError;
use sb_values::common::launcher_guidance::process_platform;

#[test]
fn the_platform_is_one_node_names() {
    let expected = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(windows) {
        "win32"
    } else {
        "linux"
    };
    assert_eq!(process_platform(), expected);
}

#[test]
fn an_error_is_stamped_with_the_time_it_was_made() {
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64)
    };
    let before = now();
    let error = AppError::new("m", None, None, None, None);
    assert!(error.timestamp >= before && error.timestamp <= now());
    assert_eq!(error.to_string(), "m");
}

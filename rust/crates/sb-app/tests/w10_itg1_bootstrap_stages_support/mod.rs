//! What the ports of `src/core/bootstrap-stages.test.ts` share.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

use sb_log::Level;
use sb_log::logger::Logger;

/// The messages logged at `level`, each with its fields as JSON.
pub fn logged(logger: &Logger, level: Level) -> Vec<(String, String)> {
    logger
        .ring_buffer()
        .into_iter()
        .filter(|entry| entry.level == level)
        .map(|entry| {
            let meta =
                sb_js::json::stringify(&sb_js::json::Value::Object(entry.meta.unwrap_or_default()))
                    .unwrap();
            (entry.message.to_string_lossy(), meta)
        })
        .collect()
}

pub fn messages(logger: &Logger, level: Level) -> Vec<String> {
    logged(logger, level).into_iter().map(|(m, _)| m).collect()
}

/// Waits up to a minute for `done`, on the product's executor.
pub async fn until(what: &str, done: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(started.elapsed().as_secs() < 60, "never: {what}");
        sb_rt::sleep(10.0).await;
    }
}

/// The process's logger, which parts of the product write to; once per test binary.
pub fn global_logger() {
    // Under the build folder, one file for each test binary: nothing piles up in the
    // machine's temporary folder.
    let log = format!(
        "{}/{}-global.log",
        env!("CARGO_TARGET_TMPDIR"),
        env!("CARGO_CRATE_NAME")
    );
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
}

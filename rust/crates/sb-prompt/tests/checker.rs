//! The checker's cases that a recording cannot hold: they need time to pass.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use sb_prompt::agents::soul::{SoulLoader, SoulLoaderOptions};
use sb_replay::TempDir;

/// The content half a second after the file changed under a loader with this interval.
fn after_a_change(watch_interval_ms: f64) -> String {
    let log = TempDir::new().unwrap();
    let log = std::path::Path::new(&log.path()).join("checker.log");
    sb_log::logger::create_logger("error", log.to_str().unwrap()).unwrap();
    let dir = TempDir::new().unwrap();
    let file = std::path::Path::new(&dir.path()).join("soul.md");
    std::fs::write(&file, "old").unwrap();
    let options = SoulLoaderOptions {
        watch_interval_ms: Some(watch_interval_ms),
        ..SoulLoaderOptions::default()
    };
    let loader = SoulLoader::new(&dir.path(), options);
    sb_rt::run(async move {
        loader.clone().initialize().await.unwrap();
        sb_rt::sleep(50.0).await;
        std::fs::write(&file, "newer").unwrap();
        sb_rt::sleep(500.0).await;
        let content = loader.get_content(None);
        loader.shutdown();
        content
    })
    .unwrap()
}

/// `fs.watchFile` throws for an interval that is not a whole number of 32 bits, and the loader
/// goes on without watching.
#[test]
fn an_interval_that_is_no_uint32_watches_nothing() {
    for interval in [20.5, -1.0, f64::NAN, f64::INFINITY, 4_294_967_296.0] {
        assert_eq!(after_a_change(interval), "old", "{interval}");
    }
}

/// Longer than a timer can wait, which is no reason to poll at once.
#[test]
fn an_interval_beyond_a_timers_reach_is_a_long_one() {
    assert_eq!(after_a_change(3_000_000_000.0), "old");
}

#[test]
fn an_interval_of_zero_watches() {
    assert_eq!(after_a_change(0.0), "newer");
}

//! What the policy tests share: the process's logger, the virtual clock and the expressions.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use sb_js::jsre::{self, Match, RegExp};

/// The process's logger, made on first use.
pub fn logger() {
    let file = format!(
        "{}/policy-{}.log",
        env!("CARGO_TARGET_TMPDIR"),
        std::process::id()
    );
    sb_log::create_logger("debug", &file).expect("a logger");
}

/// `Date.UTC(year, month, day, hour)`, the month counted from 1.
pub fn utc(year: i32, month: i32, day: i32, hour: i32) -> f64 {
    sb_js::date::utc_ms(
        f64::from(year),
        f64::from(month - 1),
        f64::from(day),
        f64::from(hour),
        0.0,
        0.0,
        0.0,
    )
}

/// `vi.advanceTimersByTime`.
pub async fn advance(ms: f64) {
    until(sb_rt::date_now() + ms).await;
}

/// `vi.setSystemTime`, forwards only.
pub async fn until(at: f64) {
    loop {
        let left = at - sb_rt::date_now();
        if left <= 0.0 {
            return;
        }
        sb_rt::sleep(left.min(1_000_000_000.0)).await;
    }
}

/// Runs `body` on a virtual clock that starts at `start`.
pub fn at_time(start: f64, body: impl Future<Output = ()> + 'static) {
    logger();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        until(start).await;
        body.await;
    })
    .expect("a runtime");
}

pub fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub fn regex(source: &str, flags: &str) -> RegExp {
    RegExp::from_str(source, flags).expect("an expression")
}

/// `expect(text).toMatch(/source/flags)`.
pub fn matches(text: &str, source: &str, flags: &str) -> bool {
    regex(source, flags)
        .try_test(&units(text))
        .expect("a match that ends")
}

/// `[...text.matchAll(/source/flags)]`, each as its groups.
pub fn match_all(text: &str, source: &str, flags: &str) -> Vec<Vec<String>> {
    let text = units(text);
    let found: Vec<Match> = jsre::match_all(&text, &regex(source, flags)).expect("a global one");
    found
        .iter()
        .map(|m| {
            (0..m.captures.len())
                .map(|i| String::from_utf16_lossy(m.group(&text, i).unwrap_or_default()))
                .collect()
        })
        .collect()
}

/// The repository this crate stands in.
pub fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

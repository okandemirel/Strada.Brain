//! The port as the compared daemon: this test binary, its clock moved as the original's by
//! `clock.mjs`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How much later than at once each side makes its reasoning loop, in milliseconds.
pub const CORE_DELAY: &str = "SB_CMP2_CORE_DELAY_MS";

fn real_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Starts the clock at `SB_CLOCK_START` and moves it as the file `SB_CLOCK_FILE` says.
pub fn follow_the_clock() {
    // W12-CMP4: as `core-slow.mjs` delays the original's import.
    if let Some(ms) = std::env::var(CORE_DELAY)
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        sb_app::core::test_edges::load_core_slowly(ms);
    }
    let (Ok(file), Ok(start)) = (
        std::env::var("SB_CLOCK_FILE"),
        std::env::var("SB_CLOCK_START"),
    ) else {
        return;
    };
    let since = real_now();
    let wall = start.parse::<i64>().expect("a start") - since;
    let rate = std::env::var("SB_CLOCK_RATE")
        .ok()
        .and_then(|rate| rate.parse().ok())
        .unwrap_or(1.0);
    sb_js::test_clock::slow_to(rate, since);
    sb_rt::move_clock(wall, 0);
    std::thread::spawn(move || {
        let mut seen = String::new();
        loop {
            std::thread::sleep(Duration::from_millis(10));
            let Ok(said) = std::fs::read_to_string(&file) else {
                continue;
            };
            if said == seen {
                continue;
            }
            seen = said;
            let mut words = seen.split(' ');
            let total: u64 = words.next().and_then(|w| w.parse().ok()).expect("a jump");
            let number = words.next().expect("a number").trim();
            // What the wall clock alone is ahead.
            let slept: i64 = words
                .next()
                .map_or(0, |w| w.trim().parse().expect("a sleep"));
            let jumped = wall + total as i64 + slept;
            sb_rt::move_clock(jumped, total);
            std::fs::write(
                format!("{file}.tmp"),
                format!(
                    "{number} {}",
                    sb_js::test_clock::wall(real_now() as f64) as i64
                ),
            )
            .and_then(|()| std::fs::rename(format!("{file}.tmp"), format!("{file}.ack")))
            .expect("the answer");
        }
    });
}

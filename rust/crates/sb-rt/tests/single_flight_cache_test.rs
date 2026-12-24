//! `src/channels/single-flight-cache.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_rt::channels::single_flight_cache::SingleFlightCache;
use sb_rt::{Task, start, try_all, yield_now};

#[test]
fn shares_one_in_flight_run_reuses_it_within_the_ttl_and_runs_again_after_it() {
    sb_rt::run(async {
        let now = Rc::new(Cell::new(0.0));
        let clock = now.clone();
        let cache = SingleFlightCache::<u32, String>::with_clock(1_000.0, move || clock.get());
        let calls = Rc::new(Cell::new(0));
        let counted = calls.clone();
        let produce = move || -> Result<Task<Result<u32, String>>, String> {
            let calls = counted.clone();
            calls.set(calls.get() + 1);
            Ok(start(async move { Ok(calls.get()) }))
        };

        let both = vec![cache.run(&produce).unwrap(), cache.run(&produce).unwrap()];
        assert_eq!(try_all(both).await, Ok(vec![1, 1]));
        now.set(999.0);
        assert_eq!(cache.run(&produce).unwrap().await, Ok(1));
        now.set(1_000.0);
        assert_eq!(cache.run(&produce).unwrap().await, Ok(2));
        assert_eq!(calls.get(), 2);
    })
    .unwrap();
}

#[test]
fn does_not_cache_a_failure() {
    sb_rt::run(async {
        let cache = SingleFlightCache::<String, String>::new(60_000.0);
        let failed = cache.run(|| {
            Ok(start(async {
                yield_now().await;
                Err("locked".to_owned())
            }))
        });
        assert_eq!(failed.unwrap().await, Err("locked".to_owned()));
        let ok = cache.run(|| Ok(start(async { Ok("ok".to_owned()) })));
        assert_eq!(ok.unwrap().await, Ok("ok".to_owned()));
    })
    .unwrap();
}

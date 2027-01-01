//! A real Ctrl-C while `strada daemon` waits for a job: the waiting stops, the process goes on,
//! and SIGINT ends it again afterwards. A binary of its own, since the signal is the process's.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

#[cfg(unix)]
mod w10_cli1_world;

#[cfg(unix)]
use sb_js::json::{Value, parse};

// Reads the disposition of a Unix signal.
#[cfg(unix)]
#[test]
fn a_real_ctrl_c_stops_the_waiting_and_leaves_the_default_behind() {
    let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let setup = parse(&format!(
        r#"{{"argv":["daemon","memory:consolidate"],"credential":"ok","raiseAfterLooks":2,"dashboard":{{
        "POST /api/consolidation/run":[{{"status":202,"body":{{"jobId":"{id}"}}}}],
        "GET /api/daemon/jobs/{id}":[{{"status":200,"body":{{"id":"{id}","kind":"memory:consolidate","state":"running","startedAt":0}}}}]}}}}"#
    ))
    .unwrap();
    let result = w10_cli1_world::observe(&setup, |_| {});
    let said = |key: &str| {
        result
            .get(key)
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy()
    };
    assert_eq!(result.get("code").and_then(Value::as_number), Some(130.0));
    assert!(
        said("stderr").ends_with(&format!(
            "Stopped waiting. Job {id} keeps running in Strada; see how it ends with `strada daemon job {id}`.\n"
        )),
        "{}",
        said("stderr")
    );

    // SAFETY: only reads the disposition.
    #[allow(unsafe_code)]
    let handler = unsafe {
        let mut current: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGINT, std::ptr::null(), &raw mut current);
        current.sa_sigaction
    };
    assert_eq!(handler, libc::SIG_DFL);
}

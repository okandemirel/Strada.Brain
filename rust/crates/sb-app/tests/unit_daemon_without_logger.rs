//! The daemon before a logger was made. A file of its own: a process keeps the logger it made.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(unix)]

use std::rc::Rc;

use sb_app::gateway::daemon::{Daemon, DaemonOptions, DaemonSurroundings, SystemProcess};
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_rt::Task;

struct NoFetch;

impl Fetch for NoFetch {
    fn fetch(&self, _url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        Task::pending()
    }
}

#[test]
fn neither_starts_nor_stops() {
    const REFUSED: &str = "Logger not initialized. Call createLogger() first.";
    sb_rt::run(async {
        let daemon = Daemon::new(
            DaemonOptions::default(),
            DaemonSurroundings {
                process: Rc::new(SystemProcess::new(Env::new(), String::new(), Vec::new())),
                module_dir: "/i/dist/gateway".to_owned(),
                marker_path: Rc::new(|| "/i/marker.json".to_owned()),
                fetch: Rc::new(NoFetch),
            },
        );
        assert_eq!(daemon.start().await, Err(REFUSED.to_owned()));
        assert_eq!(daemon.stop().await, Err(REFUSED.to_owned()));
        assert!(!daemon.is_running());
    })
    .unwrap();
}

//! `src/dashboard/server-system-routes.test.ts`, `GET /api/logs`. The buffer is the process
//! logger's, so these are the only tests of their binary and run one at a time.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::rc::Rc;
use std::sync::Mutex;

use common::TempDir;
use sb_contracts::AppError;
use sb_log::logger::{create_logger_with_console, get_log_ring_buffer, get_logger_safe};
use sb_web::channels::web::transport::http::Exchange;
use sb_web::dashboard::server::mask_sensitive_config;
use sb_web::dashboard::server_system_routes::handle_system_routes;
use sb_web::dashboard::server_types::RouteContext;
use serde_json::Value;
use w10_web3_routes_support::*;

static BUFFER: Mutex<()> = Mutex::new(());

fn system(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    handle_system_routes(url, method, ex, ctx, mask_sensitive_config)
}

/// The process's logger, writing into `dir` and no console.
fn logger(dir: &TempDir) {
    create_logger_with_console("debug", &dir.join("test.log"), Box::new(std::io::sink())).unwrap();
}

async fn logs() -> (Vec<Value>, u64) {
    let answer = Routes::new(system, context()).get("/api/logs").await;
    assert!(answer.handled);
    let body = answer.json();
    (
        body["logs"].as_array().unwrap().clone(),
        body["count"].as_u64().unwrap(),
    )
}

#[test]
fn the_buffer_is_served_as_it_is() {
    let _one = BUFFER.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("strada-logs");
    logger(&dir);
    run(async {
        let message = format!("Connected to sk-{}-REDACTED endpoint", "proj");
        get_logger_safe().info(message.as_str(), None).unwrap();
        let held = get_log_ring_buffer();
        let (served, count) = logs().await;
        assert!(
            served
                .iter()
                .any(|entry| entry.to_string().contains(&message)),
            "{served:?}"
        );
        assert_eq!(count, held.len() as u64);
        assert_eq!(served.len(), held.len());
        // What is served is the stored entry, not sanitized a second time.
        for (served, held) in served.iter().zip(&held) {
            let held = sb_js::json::stringify(&held.to_value()).unwrap();
            assert_eq!(served, &serde_json::from_str::<Value>(&held).unwrap());
        }
    });
}

#[test]
fn the_count_is_the_number_of_entries() {
    let _one = BUFFER.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new("strada-logs");
    logger(&dir);
    run(async {
        let before = get_log_ring_buffer().len() as u64;
        let logger = get_logger_safe();
        logger.debug("a", None).unwrap();
        logger.info("b", None).unwrap();
        logger.warn("c", None).unwrap();
        let (served, count) = logs().await;
        assert_eq!(count, before + 3);
        assert_eq!(served.len() as u64, count);
    });
}

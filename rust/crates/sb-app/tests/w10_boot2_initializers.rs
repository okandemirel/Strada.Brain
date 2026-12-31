//! The auth, RAG and learning initializers, run on an invented project.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1b_support;

use std::rc::Rc;

use sb_app::core::bootstrap::initializers::*;
use sb_log::logger::Level;
use sb_log::runtime_paths::Env;
use sb_sqlite::Db;
use w10_boot1b_support::{TempDir, config, lines, logger};

#[test]
fn auth_warns_for_each_channel_that_allows_nobody() {
    let log = logger();
    let mut c = config(&[]);
    c.telegram.allowed_user_ids.clear();
    c.discord.allowed_user_ids.clear();
    c.discord.allowed_role_ids.clear();
    initialize_auth(&c, "web,telegram,discord", log);
    let warned = lines(log, Level::Warn);
    assert!(
        warned
            .iter()
            .any(|w| w.starts_with("ALLOWED_TELEGRAM_USER_IDS is empty"))
    );
    assert!(
        warned
            .iter()
            .any(|w| w.starts_with("ALLOWED_DISCORD_USER_IDS and"))
    );
}

#[test]
fn rag_says_why_it_is_off() {
    let log = logger();
    sb_rt::run(async move {
        let mut off = config(&[]);
        off.rag.enabled = false;
        let result = initialize_rag(Rc::new(off), log, Rc::new(Env::new()), None, Default::default()).await;
        assert!(result.notice.is_none() && result.pipeline.is_none());
        let mut on = config(&[]);
        on.rag.enabled = true;
        let result = initialize_rag(Rc::new(on), log, Rc::new(Env::new()), None, Default::default()).await;
        assert_eq!(
            result.notice.as_deref(),
            Some("RAG disabled: no embedding provider available. Semantic code search is unavailable.")
        );
    })
    .unwrap();
}

#[test]
fn learning_opens_on_a_fresh_project_without_an_embedder() {
    let log = logger();
    let home: &'static TempDir = Box::leak(Box::new(TempDir::new().unwrap()));
    let mut c = config(&[]);
    c.memory.db_path = home.join("memory");
    std::fs::create_dir_all(&c.memory.db_path).unwrap();
    sb_rt::run(async move {
        let result = initialize_learning(Rc::new(c), log, None, None, Db::spawn().unwrap()).await;
        assert!(result.pipeline.is_some() && result.error_learning_hooks.is_some());
        assert_eq!(
            result.notices,
            ["Instinct embeddings disabled: learning continues with lexical matching only."]
        );
        let queue = result.learning_queue.unwrap();
        queue.shutdown(Default::default()).await;
        result.pipeline.unwrap().stop();
        result.storage.unwrap().close().unwrap();
    })
    .unwrap();
    assert!(
        lines(log, Level::Info)
            .iter()
            .any(|line| line == "Learning pipeline initialized")
    );
}

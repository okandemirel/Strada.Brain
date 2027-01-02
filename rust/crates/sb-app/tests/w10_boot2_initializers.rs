//! The auth, RAG and learning initializers, run on an invented project.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1b_support;

use sb_contracts::learning::hooks::error_learning_hooks::{
    ErrorAnalysis, ErrorContext, ResolutionContext,
};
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
        // The hooks are on: a tool error that was then repaired is kept.
        let hooks = result.error_learning_hooks.unwrap();
        let storage = result.storage.unwrap();
        let before = storage.get_stats().unwrap().observation_count;
        let error = ErrorContext {
            tool_name: "dotnet_build".to_owned(),
            error_output: "error CS0246: the type Lamp could not be found".into(),
            analysis: ErrorAnalysis {
                has_errors: true,
                error_count: 1.0,
                summary: "one compile error".into(),
                recovery_injection: Default::default(),
                learned_solutions: None,
            },
            session_id: "s-1".to_owned(),
            task_run_id: None,
            user_id: None,
            timestamp: sb_rt::date_now(),
            file_path: None,
            metadata: None,
        };
        let offer = hooks.on_before_error_analysis(&error).unwrap();
        assert!(!offer.correlation_id.is_empty());
        hooks
            .on_after_error_resolution(ResolutionContext {
                error_context: error,
                action: "added the missing using directive".into(),
                success: true,
                resolution_tool: Some("file_edit".to_owned()),
                resolution_time_ms: None,
                attempts: None,
                applied_instinct_ids: None,
                task_run_id: None,
                correlation_id: Some(offer.correlation_id),
                derivation: None,
            })
            .await
            .unwrap();
        assert!(storage.get_stats().unwrap().observation_count > before);
        let queue = result.learning_queue.unwrap();
        queue.shutdown(Default::default()).await;
        result.pipeline.unwrap().stop();
        storage.close().unwrap();
    })
    .unwrap();
    assert!(
        lines(log, Level::Info)
            .iter()
            .any(|line| line == "Learning pipeline initialized")
    );
}

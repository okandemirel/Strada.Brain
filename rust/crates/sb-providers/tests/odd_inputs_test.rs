//! Inputs outside the recorded cases, each with what the original gives for it under Node 26.15.0.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{Reply, Spawn, isolated, jwt};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_js::json::Value;
use sb_providers::agents::providers::chatgpt_subscription_models::read_codex_cache_models;
use sb_providers::agents::providers::selection::model_facts::*;
use sb_providers::agents::providers::selection::model_shape::*;
use sb_providers::common::openai_codex_login::*;
use sb_providers::common::openai_subscription_auth::*;
use sb_replay::TempDir;
use sb_rt::{Task, sleep};
use sb_sqlite::{Db, Handle};

// ─── the sign-in page ────────────────────────────────────────────────────────

/// The page found in one chunk of output, by the grace window at the latest.
async fn page_in(output: &str, attempt: f64) -> Option<String> {
    let spawn = Rc::new(Spawn::default());
    let login = start_codex_login(StartCodexLoginOptions {
        spawn: Some(spawn.clone()),
        is_available: Some(Box::new(|| true)),
        grace_ms: Some(50.0),
        now_ms: Some(attempt * 1e9),
        platform: Some("linux".to_owned()),
    });
    spawn.child.stdout(output);
    sleep(60.0).await;
    login.await.url.map(|url| url.to_string_lossy())
}

#[test]
fn an_ascii_host_is_taken_without_decoding_its_punycode() {
    isolated(|| async {
        let mut attempt = 0.0;
        for url in [
            "http://xn--a/",
            "https://xn--zzzz-.example/p?q#h",
            "http:///XN--a:80",
            "https://user@a.xn--a.b",
        ] {
            attempt += 1.0;
            let found = page_in(&format!("open {url} "), attempt).await;
            assert_eq!(found.as_deref(), Some(url));
        }
        for url in [
            "http://xn--é/",
            "http://xn--a.1",
            "http://xn--a|",
            "http://xn--a:x",
            "http://xn--%C3%A9/",
            "http://127.xn--a/",
        ] {
            attempt += 1.0;
            let found = page_in(&format!("open {url} "), attempt).await;
            assert_eq!(found, None, "{url}");
        }
    });
}

// ─── the refresh ─────────────────────────────────────────────────────────────

/// A `fetch` that starts a refresh of the same file before it answers the first call.
struct Reentrant {
    file: String,
    inner: RefCell<Option<Task<Result<OpenAiSubscriptionRefreshResult, AppError>>>>,
    waiting: Task<Result<Rc<dyn FetchResponse>, AppError>>,
}

struct Shared(Rc<Reentrant>);

impl Fetch for Shared {
    fn fetch(&self, _: FetchRequest) -> Task<Result<Rc<dyn FetchResponse>, AppError>> {
        if self.0.inner.borrow().is_none() {
            let inner = refresh(&self.0.file, Reply::new(false, 401.0, "{}"));
            *self.0.inner.borrow_mut() = Some(inner);
        }
        self.0.waiting.clone()
    }
}

fn refresh(
    file: &str,
    fetch: Rc<dyn Fetch>,
) -> Task<Result<OpenAiSubscriptionRefreshResult, AppError>> {
    refresh_open_ai_subscription_token(RefreshOptions {
        auth_file: Some(file.to_owned()),
        env: None,
        fetch,
        now_ms: None,
    })
}

#[test]
fn a_refresh_started_from_within_fetch_gives_way_to_the_one_that_fetched() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let file = dir.join("auth.json");
        let old = jwt(-900, "");
        let text = format!(r#"{{"tokens":{{"access_token":"{old}","refresh_token":"r"}}}}"#);
        std::fs::write(&file, text).unwrap();
        let fetch = Rc::new(Reentrant {
            file: file.clone(),
            inner: RefCell::default(),
            waiting: Task::pending(),
        });
        let _outer = refresh(&file, Rc::new(Shared(fetch.clone())));
        // Both are under way; whoever asks now gets the outer one.
        let later = refresh(&file, Reply::new(false, 500.0, "{}"));
        fetch.waiting.settle(Err(AppError::new("offline")));
        let error = later.await.unwrap().error;
        assert_eq!(
            error.as_deref(),
            Some("Token refresh request failed: offline")
        );
    });
}

// ─── files ───────────────────────────────────────────────────────────────────

#[test]
fn a_models_cache_path_with_a_nul_is_refused_as_node_refuses_it() {
    let error = read_codex_cache_models(Some("a\0b/auth.json")).unwrap_err();
    assert_eq!(error.name, "TypeError");
    // `path.join` writes the separator of the system, and Node's inspect doubles a backslash.
    let separator = if cfg!(windows) { r"\\" } else { "/" };
    assert_eq!(
        error.message,
        format!(
            "The argument 'path' must be a string, Uint8Array, or URL without null bytes. \
             Received 'a\\x00b{separator}models_cache.json'"
        )
    );
}

#[test]
fn a_null_auth_file_is_no_error_when_nothing_is_read_from_it() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.join("auth.json"), "null").unwrap();
    let issue = |access_token: Option<&str>, account_id: Option<&str>| {
        let options = InspectOpenAiSubscriptionAuthOptions {
            auth_file: Some(dir.join("auth.json")),
            access_token: access_token.map(Into::into),
            account_id: account_id.map(Into::into),
            ..Default::default()
        };
        inspect_open_ai_subscription_auth(&options).unwrap().issue
    };
    use OpenAiSubscriptionAuthIssue::{InvalidAuthFile, MissingCredentials};
    assert_eq!(issue(Some("opaque"), Some("")), Some(MissingCredentials));
    assert_eq!(issue(Some(""), None), Some(InvalidAuthFile));
}

/// Other systems refuse such a name.
#[cfg(target_os = "linux")]
#[test]
fn a_codex_in_a_folder_whose_name_is_not_text_still_finds_the_package_above_it() {
    use std::os::unix::ffi::OsStrExt;
    let dir = TempDir::new().unwrap();
    let odd = std::path::Path::new(&dir.path()).join(std::ffi::OsStr::from_bytes(b"\xff"));
    std::fs::create_dir(&odd).unwrap();
    std::fs::write(odd.join("codex"), "").unwrap();
    std::fs::write(dir.join("package.json"), r#"{"version":"4.5.6"}"#).unwrap();
    std::os::unix::fs::symlink(odd.join("codex"), dir.join("shim")).unwrap();
    let which = common::Sync::returning(sb_providers::common::cli_process::SyncResult {
        status: Some(0),
        stdout: Some(format!("{}\n", dir.join("shim"))),
        error: None,
    });
    assert_eq!(resolve_codex_cli_version(Some(&which), true), "4.5.6");
}

// ─── model facts ─────────────────────────────────────────────────────────────

fn database(dir: &TempDir) -> (Db, Handle, ModelFactsStore) {
    let db = Db::spawn().unwrap();
    let connection = db.open(&dir.join("facts.db")).unwrap();
    let mut store = ModelFactsStore::new();
    store.attach(db.clone(), connection.clone()).unwrap();
    (db, connection, store)
}

fn sql(db: &Db, connection: &Handle, text: &'static str) {
    db.with(connection, move |c| sb_sqlite::exec(c, text))
        .unwrap();
}

#[test]
fn a_stored_row_of_other_types_reads_as_javascript_reads_it() {
    let dir = TempDir::new().unwrap();
    let (db, connection, _) = database(&dir);
    sql(
        &db,
        &connection,
        "INSERT INTO model_facts (source, feed_provider, model, context_window,
           max_output_tokens, input_price_per_million, output_price_per_million,
           reasoning_efforts, status)
         VALUES ('litellm', x'636c61756465', x'6d31', '0x10', '', x'35', 'lots',
           x'5b226c6f77225d', x'6f6b')",
    );
    let mut store = ModelFactsStore::new();
    store.attach(db, connection).unwrap();
    let facts = store.get("claude", "m1").unwrap();
    assert_eq!(facts.context_window, Some(16.0));
    assert_eq!(facts.max_output_tokens, Some(0.0));
    assert_eq!(facts.input_price_per_million, Some(5.0));
    assert!(facts.output_price_per_million.unwrap().is_nan());
    assert_eq!(
        facts.reasoning_efforts,
        Some(Value::Array(vec!["low".into()]))
    );
    assert_eq!(facts.status.as_deref(), Some("ok"));
}

#[test]
fn a_row_whose_source_is_a_blob_is_held_but_never_found() {
    let dir = TempDir::new().unwrap();
    let (db, connection, _) = database(&dir);
    sql(
        &db,
        &connection,
        "INSERT INTO model_facts (source, feed_provider, model, context_window)
         VALUES (x'6c6974656c6c6d', 'claude', 'm1', 5)",
    );
    let mut store = ModelFactsStore::new();
    store.attach(db, connection).unwrap();
    assert!(!store.is_empty());
    assert_eq!(store.get("claude", "m1"), None);
}

fn stored(db: &Db, connection: &Handle) -> Vec<String> {
    let rows = db
        .with(connection, |c| {
            sb_sqlite::all(c, "SELECT model FROM model_facts ORDER BY rowid", &[])
        })
        .unwrap();
    let model = |row: &sb_js::json::Object| row.get("model").unwrap().as_str().cloned();
    rows.iter()
        .map(|row| model(row).unwrap().to_string_lossy())
        .collect()
}

#[test]
fn a_replacement_inside_the_callers_transaction_is_a_savepoint_of_its_own() {
    let dir = TempDir::new().unwrap();
    let (db, connection, mut store) = database(&dir);
    let row = |model: &str| ModelFactRow {
        feed_provider: "claude".to_owned(),
        model: model.to_owned(),
        facts: ModelFacts::default(),
    };
    sql(&db, &connection, "BEGIN");
    store.replace(FeedSource::Litellm, &[row("a")]);
    assert_eq!(stored(&db, &connection), ["a"]);
    // Two slots that are stored as one: refused, and only this replacement is undone.
    store.replace(FeedSource::Litellm, &[row("b"), row("c\0x"), row("c\0y")]);
    assert_eq!(stored(&db, &connection), ["a"]);
    sql(&db, &connection, "COMMIT");
    assert_eq!(stored(&db, &connection), ["a"]);
}

// ─── capabilities ────────────────────────────────────────────────────────────

#[test]
fn a_lookup_may_redefine_the_capabilities_it_is_asked_for() {
    let provider = Rc::new(CapabilityCell::new(ProviderCapabilities::default()));
    overlay_model_shape(&provider, "seat", "model", false).unwrap();
    let held = provider.clone();
    let asked = Rc::new(RefCell::new(0));
    let count = asked.clone();
    let _remove = install_model_shape_lookup(Rc::new(move |_, _| {
        *count.borrow_mut() += 1;
        if *count.borrow() == 1 {
            force_response_format(&held).unwrap();
        }
        None
    }));
    assert_eq!(provider.read().unwrap().structured_output, None);
    assert_eq!(provider.read().unwrap().structured_output, Some(true));
    assert_eq!(*asked.borrow(), 2);
}

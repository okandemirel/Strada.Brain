//! `obsidian-append-tool.test.ts` and `obsidian-search-tool.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod w6t2_vault_support;

use std::cell::Cell;
use std::fs;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_net::net::{Fetch, Headers, RequestInit, Response, Thrown};
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorHit, VectorStore};
use sb_retrieval::vault::obsidian_client::{NetTransport, ObsidianApiConfig};
use sb_retrieval::vault::obsidian_vault::{ObsidianVault, ObsidianVaultDeps};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::{Task, run};
use sb_security::security::browser_security::FetchBody;
use w6t2_vault_support::*;

use sb_contracts::vault::vault_interface::IVault;

fn fake(log: &Log) -> VaultRegistry {
    registry_of(
        &[spec(
            "obsidian:test",
            "obsidian",
            "/vault",
            r#""append":{"reindexed":true}"#,
        )],
        log,
    )
}

#[test]
fn appends_under_a_heading_when_writes_are_allowed() {
    run(async {
        let log = Log::default();
        let registry = fake(&log);
        let result = execute(
            "obsidian_append",
            &registry,
            r###"{"path":"Daily/today.md","heading":"## Notes","content":"x"}"###,
            context_of(&registry, "/project", None),
        )
        .await;
        assert!(!is_error(&result));
        assert_eq!(
            log.borrow().first().unwrap(),
            &json(r###"["appendToHeading","obsidian:test","Daily/today.md","## Notes","x"]"###)
        );
    })
    .unwrap();
}

#[test]
fn refuses_to_write_in_read_only_mode() {
    run(async {
        let log = Log::default();
        let registry = fake(&log);
        for input in [
            r###"{"path":"Daily/today.md","heading":"## Notes","content":"x"}"###,
            r#"{"path":"Daily/today.md","content":"x"}"#,
        ] {
            let mut context = context_of(&registry, "/project", None);
            context.read_only = true;
            let result = execute("obsidian_append", &registry, input, context).await;
            assert!(is_error(&result));
            assert!(content(&result).contains("read-only mode"));
        }
        assert!(log.borrow().is_empty());
    })
    .unwrap();
}

/// Appends `content` at the end of the section the heading path `target` names.
fn append_under_heading(doc: &str, target: &[&str], content: &str) -> Option<String> {
    let mut lines: Vec<&str> = doc.split('\n').collect();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let (mut level, mut end, mut found) = (0, None, false);
    for (i, line) in lines.iter().enumerate() {
        let hashes = line.chars().take_while(|c| *c == '#').count();
        let rest = line.trim_start_matches('#');
        if !(1..=6).contains(&hashes) || !rest.starts_with(char::is_whitespace) {
            continue;
        }
        if found && hashes <= level {
            end = Some(i);
            break;
        }
        while stack.last().is_some_and(|(l, _)| *l >= hashes) {
            stack.pop();
        }
        stack.push((hashes, rest.trim().to_owned()));
        if !found && stack.len() == target.len() && stack.iter().zip(target).all(|(h, t)| h.1 == *t)
        {
            found = true;
            level = hashes;
        }
    }
    if !found {
        return None;
    }
    let end = end.unwrap_or_else(|| lines.len() - usize::from(lines.last() == Some(&"")));
    let added: Vec<&str> = content
        .strip_suffix('\n')
        .unwrap_or(content)
        .split('\n')
        .collect();
    lines.splice(end..end, added);
    Some(lines.join("\n"))
}

fn decoded(text: &str) -> String {
    sb_js::uri::decode_uri_component(&JsString::from(text))
        .unwrap()
        .to_string_lossy()
}

/// The Local REST API's own contract for `/vault/{path}` (5.x), as the original's fake holds it.
struct LocalRestApi {
    root: String,
}

impl LocalRestApi {
    /// The status of one request, after what it does to the files.
    fn serve(&self, url: &str, init: &RequestInit) -> u16 {
        let method = init.method.clone().unwrap_or_else(|| "GET".to_owned());
        let after = url.split_once("/vault/").map_or("", |(_, rest)| rest);
        let segments: Vec<String> = after.split('/').map(decoded).collect();
        let relative = segments.join("/");
        if method == "GET" && relative.is_empty() {
            return 204;
        }
        let at = format!("{}/{relative}", self.root);
        let header = |name: &str| {
            init.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        };
        let targeted = header("target-type").is_some() || header("target").is_some();
        let body = match &init.body {
            Some(FetchBody::Text(body)) => body.clone(),
            _ => String::new(),
        };
        if segments.iter().any(|s| s.contains('/')) {
            return 404;
        }
        if (method == "POST" || method == "PATCH") && targeted {
            if header("markdown-patch-version") != Some("1") {
                return 400;
            }
            let operation = if method == "POST" {
                Some("append")
            } else {
                header("operation")
            };
            if operation != Some("append") || header("target-type") != Some("heading") {
                return 400;
            }
            let Ok(before) = fs::read_to_string(&at) else {
                return 404;
            };
            let target = decoded(header("target").unwrap_or_default());
            let target: Vec<&str> = target.split("::").collect();
            let Some(patched) = append_under_heading(&before, &target, &body) else {
                return 400;
            };
            fs::write(&at, patched).unwrap();
            return 200;
        }
        if method == "PUT" || method == "POST" {
            fs::create_dir_all(sb_js::path::dirname(&at)).unwrap();
            let before = if method == "PUT" {
                String::new()
            } else {
                fs::read_to_string(&at).unwrap_or_default()
            };
            fs::write(&at, before + &body).unwrap();
            return 204;
        }
        405
    }
}

impl Fetch for LocalRestApi {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let status = self.serve(url, &init);
        let done = Task::pending();
        done.settle(Ok(Response::new(f64::from(status), Headers::new(), None)));
        done
    }
}

struct Embedding;

impl EmbeddingProvider for Embedding {
    fn model(&self) -> String {
        "fake-embed".to_owned()
    }

    fn dim(&self) -> f64 {
        4.0
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        Box::pin(async move { Ok(texts.iter().map(|_| vec![1.0, 0.0, 0.0, 0.0]).collect()) })
    }
}

#[derive(Default)]
struct Vectors {
    next: Cell<u32>,
}

impl VectorStore for Vectors {
    fn add(&self, _: Vec<f32>, _: Value) -> Result<f64, AppError> {
        self.next.set(self.next.get() + 1);
        Ok(f64::from(self.next.get()))
    }

    fn remove(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }

    fn search(&self, _: Vec<f32>, _: f64) -> Result<Vec<VectorHit>, AppError> {
        Ok(Vec::new())
    }

    fn clear(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        Some(true)
    }
}

/// A real Obsidian vault over the fake API, the tool's registry holding it.
fn against_the_api(check: impl AsyncFnOnce(String, VaultRegistry) + 'static) {
    let (_dir, places) = places();
    let root = places.root;
    run(async move {
        let vault = ObsidianVault::new(ObsidianVaultDeps {
            id: "obsidian:test".to_owned(),
            root_path: root.clone(),
            embedding: Rc::new(Embedding),
            vector_store: Rc::new(Vectors::default()),
            obsidian: ObsidianApiConfig {
                api_url: "http://127.0.0.1:1".to_owned(),
                api_key: "k".to_owned(),
                cert_path: None,
                request_timeout_ms: None,
            },
            db: sb_sqlite::Db::spawn().unwrap(),
            transport: Rc::new(NetTransport(Rc::new(LocalRestApi { root: root.clone() }))),
        })
        .unwrap();
        vault.init().await.unwrap();
        let registry = VaultRegistry::new();
        registry.register(Rc::new(vault.clone()), None).unwrap();
        check(root, registry).await;
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

/// The index.db write fails after the note changed (SQLITE_FULL).
fn fail_reindexes(root: &str) {
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(&format!("{root}/.strada/vault/index.db")).unwrap();
    db.with(&handle, |connection| {
        sb_sqlite::exec(
            connection,
            "CREATE TRIGGER full_disk BEFORE INSERT ON vault_chunks \
             BEGIN SELECT RAISE(ABORT, 'SQLITE_FULL: database or disk is full'); END",
        )
    })
    .unwrap();
}

async fn append(registry: &VaultRegistry, input: &str) -> (bool, String) {
    let context = context_of(registry, "/project", None);
    let result = execute("obsidian_append", registry, input, context).await;
    (is_error(&result), content(&result))
}

fn read(root: &str, at: &str) -> String {
    fs::read_to_string(format!("{root}/{at}")).unwrap()
}

#[test]
fn keeps_the_note_s_existing_content_and_adds_the_new_line_after_it() {
    against_the_api(async |root, registry| {
        fs::create_dir_all(format!("{root}/Daily")).unwrap();
        let note = "Daily/2026-10-11.md";
        fs::write(format!("{root}/{note}"), "# 2026-10-11\n- wrote the GDD\n").unwrap();
        let (failed, shown) = append(
            &registry,
            r#"{"path":"Daily/2026-10-11.md","content":"- fixed the spawner\n"}"#,
        )
        .await;
        assert!(!failed, "{shown}");
        assert_eq!(
            read(&root, note),
            "# 2026-10-11\n- wrote the GDD\n- fixed the spawner\n"
        );
    });
}

#[test]
fn creates_the_note_when_it_does_not_exist_yet() {
    against_the_api(async |root, registry| {
        let (failed, shown) = append(
            &registry,
            r#"{"path":"Inbox/new.md","content":"- first line\n"}"#,
        )
        .await;
        assert!(!failed, "{shown}");
        assert_eq!(read(&root, "Inbox/new.md"), "- first line\n");
    });
}

const TWO_SECTIONS: &str = "## Log\n- wrote the GDD\n## Todo\n- ship it\n";
const APPENDED: &str = "## Log\n- wrote the GDD\n- fixed the spawner\n## Todo\n- ship it\n";

#[test]
fn appends_under_the_heading_the_input_names_not_at_the_end_of_the_note() {
    against_the_api(async |root, registry| {
        fs::write(format!("{root}/today.md"), TWO_SECTIONS).unwrap();
        let (failed, shown) = append(
            &registry,
            r###"{"path":"today.md","heading":"## Log","content":"- fixed the spawner\n"}"###,
        )
        .await;
        assert!(!failed, "{shown}");
        assert!(shown.contains("under \"## Log\""));
        assert_eq!(read(&root, "today.md"), APPENDED);
    });
}

#[test]
fn appends_under_the_heading_of_a_note_below_the_vault_root() {
    against_the_api(async |root, registry| {
        fs::create_dir_all(format!("{root}/Daily")).unwrap();
        let note = "Daily/2026-10-11.md";
        fs::write(format!("{root}/{note}"), TWO_SECTIONS).unwrap();
        let (failed, shown) = append(
            &registry,
            r###"{"path":"Daily/2026-10-11.md","heading":"## Log","content":"- fixed the spawner\n"}"###,
        )
        .await;
        assert!(!failed, "{shown}");
        assert_eq!(read(&root, note), APPENDED);
    });
}

#[test]
fn reports_a_heading_the_note_does_not_have_as_an_error_and_leaves_the_note_as_it_was() {
    against_the_api(async |root, registry| {
        fs::write(format!("{root}/today.md"), "## Todo\n- ship it\n").unwrap();
        let (failed, _) = append(
            &registry,
            r#"{"path":"today.md","heading":"Log","content":"- fixed the spawner\n"}"#,
        )
        .await;
        assert!(failed);
        assert_eq!(read(&root, "today.md"), "## Todo\n- ship it\n");
    });
}

fn landed_but_not_reindexed(input: &'static str) {
    against_the_api(async move |root, registry| {
        fs::write(format!("{root}/today.md"), "## Log\n- wrote the GDD\n").unwrap();
        fail_reindexes(&root);
        let (failed, shown) = append(&registry, input).await;
        // The entry is in the note: an error would have the agent append it again.
        assert_eq!(
            read(&root, "today.md"),
            "## Log\n- wrote the GDD\n- fixed the spawner\n"
        );
        assert!(!failed, "{shown}");
        assert!(shown.starts_with("appended to today.md"), "{shown}");
        assert!(shown.contains("not reindexed: "), "{shown}");
        assert!(shown.contains("SQLITE_FULL"), "{shown}");
    });
}

#[test]
fn reports_an_append_at_the_end_of_the_note_that_landed_but_was_not_reindexed_as_appended_not_failed()
 {
    landed_but_not_reindexed(r#"{"path":"today.md","content":"- fixed the spawner\n"}"#);
}

#[test]
fn reports_an_append_under_a_heading_that_landed_but_was_not_reindexed_as_appended_not_failed() {
    landed_but_not_reindexed(
        r#"{"path":"today.md","heading":"Log","content":"- fixed the spawner\n"}"#,
    );
}

/// One Obsidian search over a fake vault whose two methods answer as `methods` says.
fn search(methods: &str) -> (bool, String, Log) {
    let log = Log::default();
    let seen = log.clone();
    let vault = spec("obsidian:test", "obsidian", "/vault", methods);
    let (failed, shown) = run(async move {
        let registry = registry_of(&[vault], &log);
        let context = context_of(&registry, "/project", None);
        let input = r#"{"query":"NestedNeedle"}"#;
        let result = execute("obsidian_search", &registry, input, context).await;
        (is_error(&result), content(&result))
    })
    .unwrap();
    (failed, shown, seen)
}

#[test]
fn falls_back_to_the_local_vault_index_when_the_obsidian_api_is_unavailable() {
    let (failed, shown, log) = search(
        r#""search":{"err":"offline"},"query":{"hits":[{"path":"Folder/Sub.md","content":"NestedNeedle","tokenCount":1,"fts":1,"rrf":0.1}]}"#,
    );
    assert_eq!(called(&log, "searchObsidian"), ["obsidian:test"]);
    assert!(log.borrow().contains(&json(
        r#"["query","obsidian:test",{"text":"NestedNeedle","topK":10}]"#
    )));
    assert!(!failed);
    assert!(shown.contains("Folder/Sub.md"));
    assert!(shown.contains("local fallback"));
}

#[test]
fn reports_fallback_failures_without_throwing_the_tool_call() {
    let (failed, shown, log) =
        search(r#""search":{"err":"api offline"},"query":{"err":"index unavailable"}"#);
    assert_eq!(called(&log, "searchObsidian"), ["obsidian:test"]);
    assert_eq!(called(&log, "query"), ["obsidian:test"]);
    assert!(!failed);
    assert!(shown.contains("api offline"));
    assert!(shown.contains("local fallback failed: index unavailable"));
}

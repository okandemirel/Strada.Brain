//! `obsidian-vault.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::cell::Cell;
use std::fs;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{IVault, VaultNoteWriteResult, VaultQuery};
use sb_js::JsString;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_retrieval::vault::obsidian_client::{NetTransport, ObsidianApiConfig};
use sb_retrieval::vault::obsidian_vault::{ObsidianVault, ObsidianVaultDeps};
use sb_retrieval::vault::path_policy::redact_paths_in_message;
use sb_rt::{Task, all, run, sleep, start};
use w4::vaults::*;

fn note() -> Folder {
    let folder = Folder::new();
    folder.write("notes/a.md", "# original");
    folder
}

fn make(folder: &Folder) -> ObsidianVault {
    obsidian(
        folder,
        "test-obsidian",
        &Embedding::new(),
        Rc::new(Api::Offline),
    )
}

#[test]
fn serializes_concurrent_sync_calls_through_the_write_lock() {
    let folder = note();
    run(async move {
        let embedding = Embedding::new();
        embedding.sleep_ms.set(25.0);
        let vault = obsidian(&folder, "test-obsidian", &embedding, Rc::new(Api::Offline));
        vault.init().await.unwrap();
        folder.write("notes/a.md", "# modified content");
        let both = [vault.clone(), vault.clone()]
            .into_iter()
            .map(|held| start(async move { held.sync().await }))
            .collect();
        let changed: f64 = all(both)
            .await
            .into_iter()
            .map(|r| r.unwrap().changed)
            .sum();
        assert!(!embedding.overlapped.get());
        assert_eq!(changed, 1.0);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn falls_back_to_a_filesystem_write_when_the_obsidian_api_is_unreachable() {
    let folder = note();
    run(async move {
        let vault = make(&folder);
        vault.init().await.unwrap();
        let write = async |path: &str, content: &str| {
            let content = JsString::from(content);
            vault.write_file(path, &content).unwrap().await
        };
        write("notes/n.md", "# note").await.unwrap();
        assert_eq!(folder.read("notes/n.md"), "# note");
        let error = write("../evil.md", "x").await.unwrap_err();
        assert!(error.message.contains("escapes vault root"));
        assert!(!folder.exists("../evil.md"));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn keeps_the_old_canvas_and_cleans_up_the_tmp_file_when_rename_fails() {
    let folder = note();
    run(async move {
        let vault = make(&folder);
        vault.init().await.unwrap();
        let canvas = ".strada/vault/graph.canvas";
        assert!(folder.exists(canvas));
        folder.remove(canvas);
        folder.write(".strada/vault/graph.canvas/occupied.txt", "x");
        folder.write("notes/a.md", "# modified content");
        let result = vault.sync().await.unwrap();
        assert_eq!(result.changed, 1.0);
        let canvas_status = result.canvas.unwrap();
        assert!(!canvas_status.ok);
        assert!(folder.exists(".strada/vault/graph.canvas/occupied.txt"));
        assert!(!folder.exists(".strada/vault/graph.canvas.tmp"));
        let left = fs::read_dir(folder.path(".strada/vault"))
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".tmp")
            })
            .count();
        assert_eq!(left, 0);
        let error = canvas_status.error.unwrap();
        assert!(!error.is_empty());
        assert!(!error.contains(&folder.root), "{error}");
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn throws_vault_query_error_for_a_whitespace_only_query() {
    let folder = note();
    run(async move {
        let vault = make(&folder);
        vault.init().await.unwrap();
        let q = VaultQuery {
            text: JsString::from("   "),
            ..VaultQuery::default()
        };
        let error = vault.query(q).await.unwrap_err();
        assert_eq!(error.name, "VaultQueryError");
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn applies_path_glob_before_the_top_k_cut() {
    let folder = Folder::new();
    for i in 0..6 {
        folder.write(
            &format!("Archive/old-{i}.md"),
            &format!("# Old {i}\n\ninventory inventory inventory damping {i}"),
        );
    }
    folder.write(
        "Projects/current.md",
        "# Current\n\ninventory notes for this sprint",
    );
    run(async move {
        let vault = make(&folder);
        vault.init().await.unwrap();
        let q = VaultQuery {
            text: JsString::from("inventory"),
            top_k: Some(3.0),
            path_glob: Some(JsString::from("Projects/**")),
            ..VaultQuery::default()
        };
        let result = vault.query(q).await.unwrap();
        let paths: Vec<&str> = result.hits.iter().map(|h| h.chunk.path.as_str()).collect();
        assert_eq!(paths, ["Projects/current.md"]);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn redact_replaces_the_vault_root_path() {
    assert_eq!(
        redact_paths_in_message(
            "rename failed at /lex/vault/graph.canvas",
            "/lex/vault",
            None
        ),
        "rename failed at <vault>/graph.canvas"
    );
}

#[test]
fn redact_replaces_a_differing_realpath_root() {
    assert_eq!(
        redact_paths_in_message(
            "failed at /real/vault/x.md",
            "/lex/vault",
            Some("/real/vault")
        ),
        "failed at <vault>/x.md"
    );
}

#[test]
fn redact_replaces_the_home_directory() {
    let home = std::env::var("HOME").unwrap();
    assert_eq!(
        redact_paths_in_message(
            &format!("open {home}/secret.txt failed"),
            "/nonmatching-root",
            None
        ),
        "open <home>/secret.txt failed"
    );
}

#[test]
fn redact_leaves_a_message_that_matches_nothing() {
    assert_eq!(
        redact_paths_in_message("nothing sensitive here", "/some/root", None),
        "nothing sensitive here"
    );
}

#[test]
fn redact_handles_the_empty_string() {
    assert_eq!(redact_paths_in_message("", "/some/root", None), "");
}

fn notes(count: usize) -> Folder {
    let folder = Folder::new();
    for i in 0..count {
        folder.write(&format!("n{i}.md"), &format!("# Note {i}\n"));
    }
    folder
}

#[test]
fn dispose_during_the_initial_index_waits_for_the_note_in_hand_then_stops_the_pass() {
    let folder = notes(5);
    run(async move {
        let embedding = Embedding::new();
        let gate = Task::pending();
        *embedding.gate.borrow_mut() = Some(gate.clone());
        let vault = obsidian(&folder, "obsidian:bg", &embedding, Rc::new(Api::Offline));
        let held = vault.clone();
        let init = start(async move { held.init().await });
        embedding.entered.clone().await;
        let settled = Rc::new(Cell::new(false));
        let (held, done) = (vault.clone(), settled.clone());
        let disposed = start(async move {
            let outcome = held.dispose().await;
            done.set(true);
            outcome
        });
        sleep(50.0).await;
        assert!(!settled.get());
        gate.settle(());
        disposed.await.unwrap();
        init.await.unwrap();
        assert_eq!(embedding.calls.get(), 1);
    })
    .unwrap();
}

/// An unreachable API that counts what it is asked.
struct Counted(Cell<usize>);

impl Fetch for Counted {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.0.set(self.0.get() + 1);
        Api::Offline.fetch(url, init)
    }
}

#[test]
fn a_second_init_while_the_first_is_running_joins_it() {
    let folder = notes(3);
    run(async move {
        let api = Rc::new(Counted(Cell::new(0)));
        let vault = obsidian(&folder, "obsidian:bg", &Embedding::new(), api.clone());
        let both = [vault.clone(), vault.clone()]
            .into_iter()
            .map(|held| start(async move { held.init().await }))
            .collect();
        for outcome in all(both).await {
            outcome.unwrap();
        }
        // The one request is the health check.
        assert_eq!(api.0.get(), 1);
        assert_eq!(paths(&vault).len(), 3);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[cfg(unix)]
fn unreadable(locked: &'static str, restored: u32) {
    if !permissions_bind() {
        return;
    }
    let folder = Folder::new();
    folder.write("notes/a.md", "# alpha note\n\nbody text");
    run(async move {
        let vault = obsidian(
            &folder,
            "test-obsidian-unreadable",
            &Embedding::new(),
            Rc::new(Api::Offline),
        );
        vault.init().await.unwrap();
        folder.mode(locked, 0o000);
        vault.sync().await.unwrap();
        folder.mode(locked, restored);
        assert_eq!(paths(&vault), ["notes/a.md"]);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// reason: needs mode 000.
#[cfg(unix)]
#[test]
fn a_sync_that_cannot_read_a_note_keeps_its_rows() {
    unreadable("notes/a.md", 0o644);
}

// reason: needs mode 000.
#[cfg(unix)]
#[test]
fn a_sync_whose_walk_cannot_read_a_directory_does_not_prune_the_notes_under_it() {
    unreadable("notes", 0o755);
}

#[test]
fn sync_counts_a_note_whose_sql_write_failed_as_failed() {
    let folder = note();
    run(async move {
        let vault = make(&folder);
        vault.init().await.unwrap();
        folder.write("notes/a.md", "# alpha, edited");
        folder.fail_sql_writes();
        let result = vault.sync().await.unwrap();
        assert_eq!((result.changed, result.failed), (0.0, 1.0));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

/// `appendNote`, or `appendToHeading` when `heading` is given.
async fn append(
    vault: &ObsidianVault,
    heading: Option<&str>,
    content: &str,
) -> Result<VaultNoteWriteResult, AppError> {
    let content = JsString::from(content);
    match heading {
        Some(heading) => {
            let heading = JsString::from(heading);
            let call = vault.append_to_heading("notes/a.md", &heading, &content);
            call.unwrap().await
        }
        None => vault.append_note("notes/a.md", &content).unwrap().await,
    }
}

/// A vault whose API takes the writes, or refuses them.
fn with_api(lands: bool, check: impl AsyncFnOnce(Rc<Folder>, ObsidianVault) + 'static) {
    let folder = Folder::new();
    folder.write("notes/a.md", "## Log\n- a\n");
    let folder = Rc::new(folder);
    run(async move {
        let api = if lands {
            Api::Landing(folder.root.clone())
        } else {
            Api::Refusing
        };
        let vault = obsidian(
            &folder,
            "test-obsidian-written",
            &Embedding::new(),
            Rc::new(api),
        );
        vault.init().await.unwrap();
        check(folder, vault.clone()).await;
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

fn landed_but_not_reindexed(heading: Option<&'static str>) {
    with_api(true, async move |folder, vault| {
        folder.fail_sql_writes();
        let outcome = append(&vault, heading, "- b\n").await.unwrap();
        assert!(folder.read("notes/a.md").contains("- b\n"));
        assert!(!outcome.reindexed);
        assert!(outcome.reindex_error.unwrap().contains("SQLITE_FULL"));
    });
}

#[test]
fn append_note_returns_a_write_that_landed_but_was_not_reindexed() {
    landed_but_not_reindexed(None);
}

#[test]
fn append_to_heading_returns_a_write_that_landed_but_was_not_reindexed() {
    landed_but_not_reindexed(Some("Log"));
}

fn refused(heading: Option<&'static str>) {
    with_api(false, async move |_, vault| {
        let error = append(&vault, heading, "- b\n").await.unwrap_err();
        assert!(
            error.message.contains("400 Bad Request"),
            "{}",
            error.message
        );
    });
}

#[test]
fn append_note_still_reports_a_write_the_api_refused() {
    refused(None);
}

#[test]
fn append_to_heading_still_reports_a_write_the_api_refused() {
    refused(Some("Log"));
}

#[test]
fn a_write_whose_reindex_succeeded_says_so() {
    with_api(true, async |_, vault| {
        let outcome = append(&vault, None, "- b\n").await.unwrap();
        assert_eq!((outcome.reindexed, outcome.reindex_error), (true, None));
    });
}

/// An API behind which nobody listens, or one that never answers.
struct Unanswered {
    refused: bool,
}

impl Fetch for Unanswered {
    fn fetch(&self, _: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let answer = Task::pending();
        if self.refused {
            let cause = Thrown::coded("Error", "connect ECONNREFUSED 127.0.0.1:1", "ECONNREFUSED");
            answer.settle(Err(Thrown::caused("fetch failed", cause)));
        } else {
            let aborted = answer.clone();
            init.signal.expect("a signal").add_listener(move |reason| {
                aborted.settle(Err(Thrown::from_reason(reason)));
                Ok(())
            });
        }
        answer
    }
}

/// The `err` both warnings of a write the API did not take are logged with.
fn logged_for_a_failed_write(name: &'static str, refused: bool, timeout_ms: f64) -> Vec<String> {
    keep_warnings();
    let folder = Folder::new();
    run(async move {
        let vault = ObsidianVault::new(ObsidianVaultDeps {
            id: name.to_owned(),
            root_path: folder.root.clone(),
            embedding: Rc::new(Provider(Embedding::new())),
            vector_store: Rc::new(Store(Vectors::new(false))),
            obsidian: ObsidianApiConfig {
                api_url: "http://127.0.0.1:1".to_owned(),
                api_key: "test".to_owned(),
                cert_path: None,
                request_timeout_ms: Some(timeout_ms),
            },
            db: sb_sqlite::Db::spawn().unwrap(),
            transport: Rc::new(NetTransport(Rc::new(Unanswered { refused }))),
        })
        .unwrap();
        let path = format!("{name}.md");
        let content = JsString::from("# note");
        vault.write_file(&path, &content).unwrap().await.unwrap();
        assert_eq!(folder.read(&path), "# note");
        vault.dispose().await.unwrap();
    })
    .unwrap();
    let lines = [
        format!("[obsidian-client] request failed: PUT /vault/{name}.md"),
        format!("[obsidian-vault {name}] Obsidian API write failed, falling back to FS"),
    ];
    let all = sb_log::get_log_ring_buffer();
    lines
        .iter()
        .map(|line| {
            let entry = all.iter().find(|e| e.message.to_string_lossy() == *line);
            let meta = entry.unwrap().meta.clone().unwrap();
            sb_js::json::stringify(meta.get("err").unwrap()).unwrap()
        })
        .collect()
}

#[test]
fn a_failed_write_is_logged_with_the_cause_of_the_failure() {
    let want = r#"{"name":"TypeError","message":"fetch failed","cause":{"name":"Error","message":"connect ECONNREFUSED 127.0.0.1:1","code":"ECONNREFUSED"}}"#;
    let logged = logged_for_a_failed_write("refused-write", true, 50.0);
    assert_eq!(logged, [want, want]);
}

#[test]
fn a_failed_write_is_logged_with_the_code_of_a_timeout() {
    let want =
        r#"{"name":"TimeoutError","message":"The operation was aborted due to timeout","code":23}"#;
    let logged = logged_for_a_failed_write("late-write", false, 50.0);
    assert_eq!(logged, [want, want]);
}

#[test]
fn a_failed_write_is_logged_with_the_code_of_a_timeout_that_cannot_be_set() {
    let want = r#"{"name":"RangeError","message":"The value of \"delay\" is out of range. It must be >= 0 && <= 4294967295. Received -1","code":"ERR_OUT_OF_RANGE"}"#;
    let logged = logged_for_a_failed_write("untimed-write", false, -1.0);
    assert_eq!(logged, [want, want]);
}

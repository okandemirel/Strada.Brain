//! `channels/web/web-attachment-store.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use common::TempDir;
use rusqlite::Connection;
use sb_log::node_fs::symlink;
use sb_rt::sleep;
use sb_sqlite::Db;
use sb_web::channels::web::web_attachment_store::{
    AttachmentStoreOptions, AttachmentToStore, MAX_ATTACHMENT_SWEEP_MS, MIN_ATTACHMENT_SWEEP_MS,
    PENDING_ATTACHMENT_DIR, PENDING_ATTACHMENT_GRACE_MS, RETAINED_ATTACHMENT_DIR, StoredAttachment,
    WebAttachmentStore, attachment_spool_dir, attachment_spool_root, attachment_sweep_interval_ms,
};

/// The directories of one test, removed at its end.
#[derive(Default)]
struct Dirs(RefCell<Vec<TempDir>>);

impl Dirs {
    fn make(&self, prefix: &str) -> String {
        let dir = TempDir::new(prefix);
        let path = dir.path();
        self.0.borrow_mut().push(dir);
        path
    }

    fn db_path(&self) -> String {
        format!("{}/web-attachments.db", self.make("web-attachments-"))
    }

    /// A source file for a large-attachment registration.
    fn src_file(&self, content: &str, name: &str) -> String {
        let file = format!("{}/{name}", self.make("web-attach-src-"));
        std::fs::write(&file, content).unwrap();
        file
    }
}

fn run(test: impl FnOnce(Dirs) + 'static) {
    sb_rt::run(async move { test(Dirs::default()) }).unwrap();
}

fn run_async<F: Future<Output = ()> + 'static>(test: impl FnOnce(Dirs) -> F + 'static) {
    sb_rt::run(async move { test(Dirs::default()).await }).unwrap();
}

/// `new WebAttachmentStore(dbPath, ttlMs, maxEntries, maxInlineBytes, retainDir)`.
struct New {
    ttl_ms: f64,
    max_entries: f64,
    max_inline_bytes: f64,
    retain_dir: Option<String>,
}

impl Default for New {
    fn default() -> Self {
        let defaults = AttachmentStoreOptions::default();
        Self {
            ttl_ms: defaults.ttl_ms,
            max_entries: defaults.max_entries,
            max_inline_bytes: defaults.max_inline_bytes,
            retain_dir: None,
        }
    }
}

impl New {
    fn open(self, db_path: &str) -> WebAttachmentStore {
        WebAttachmentStore::new(
            Db::spawn().unwrap(),
            AttachmentStoreOptions {
                db_path: db_path.to_owned(),
                ttl_ms: self.ttl_ms,
                max_entries: self.max_entries,
                max_inline_bytes: self.max_inline_bytes,
                retain_dir: self.retain_dir,
                tmp_dir: std::env::temp_dir().to_string_lossy().into_owned(),
                ..AttachmentStoreOptions::default()
            },
        )
        .unwrap()
    }
}

/// `new WebAttachmentStore(path)`.
fn plain(db_path: &str) -> WebAttachmentStore {
    New::default().open(db_path)
}

/// `new WebAttachmentStore(path, ttlMs, maxEntries, 64)`.
fn small(db_path: &str, ttl_ms: f64, max_entries: f64) -> WebAttachmentStore {
    New {
        ttl_ms,
        max_entries,
        max_inline_bytes: 64.0,
        retain_dir: None,
    }
    .open(db_path)
}

fn bytes(name: &str, data: &[u8]) -> AttachmentToStore {
    AttachmentToStore {
        name: name.to_owned(),
        data: Some(data.to_vec()),
        ..AttachmentToStore::default()
    }
}

fn at(name: &str, path: &str) -> AttachmentToStore {
    AttachmentToStore {
        name: name.to_owned(),
        path: Some(path.to_owned()),
        ..AttachmentToStore::default()
    }
}

fn register(store: &WebAttachmentStore, attachment: AttachmentToStore) -> String {
    store.register(&attachment).unwrap()
}

fn get(store: &WebAttachmentStore, token: &str) -> StoredAttachment {
    store.get(token).unwrap().unwrap()
}

fn gone(store: &WebAttachmentStore, token: &str) -> bool {
    store.get(token).unwrap().is_none()
}

fn verifies(store: &WebAttachmentStore, token: &str) -> bool {
    store.verify_stored_file(&get(store, token))
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn remove(path: &str) {
    std::fs::remove_file(path).unwrap();
}

fn write(path: &str, content: &str) {
    std::fs::write(path, content).unwrap();
}

fn dirname(path: &str) -> String {
    Path::new(path)
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn real(path: &str) -> String {
    sb_log::node_fs::canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn lossy(data: Option<Vec<u8>>) -> Option<String> {
    data.map(|d| String::from_utf8_lossy(&d).into_owned())
}

/// Rows, read through a separate connection.
fn rows_in(db: &str) -> i64 {
    Connection::open(db)
        .unwrap()
        .query_row("SELECT COUNT(*) AS n FROM web_attachments", [], |r| {
            r.get(0)
        })
        .unwrap()
}

/// The path a row names, read the same way.
fn path_in(db: &str, token: &str) -> Option<String> {
    Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT path FROM web_attachments WHERE token = ?",
            [token],
            |r| r.get(0),
        )
        .unwrap()
}

/// `readSync` of 500 bytes from the start of an open descriptor.
fn read_fd(file: &std::fs::File) -> String {
    let mut seen = vec![0; 500];
    #[cfg(unix)]
    std::os::unix::fs::FileExt::read_at(file, &mut seen, 0).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::FileExt::seek_read(file, &mut seen, 0).unwrap();
    String::from_utf8_lossy(&seen).into_owned()
}

// ─── WebAttachmentStore ──────────────────────────────────────────────────────

#[test]
fn keeps_bytes_and_paths_across_a_restart_of_the_process() {
    run(|dirs| {
        let path = dirs.db_path();
        let first = plain(&path);
        let data = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        let image_token = register(
            &first,
            AttachmentToStore {
                mime_type: Some("image/png".to_owned()),
                chat_id: Some("chat-1".to_owned()),
                ..bytes("frame.png", &data)
            },
        );
        let missing = format!("{}/HOW_TO_RUN.md", dirname(&path));
        let file_token = register(&first, at("HOW_TO_RUN.md", &missing));
        first.close().unwrap();

        // A new process: the link in the chat history must still work.
        let second = plain(&path);
        let image = get(&second, &image_token);
        assert_eq!(image.name, "frame.png");
        assert_eq!(image.mime_type.as_deref(), Some("image/png"));
        assert_eq!(image.chat_id.as_deref(), Some("chat-1"));
        assert_eq!(image.data.as_deref(), Some(&data[..]));
        let file = get(&second, &file_token);
        assert_eq!(file.name, "HOW_TO_RUN.md");
        assert_eq!(file.path.as_deref(), Some(missing.as_str()));
        // A path whose bytes were never captured is not servable.
        assert!(!second.verify_stored_file(&file));
        assert!(gone(&second, "nope"));
        second.close().unwrap();
    });
}

#[test]
fn forgets_a_record_once_its_time_is_up_guard() {
    run(|dirs| {
        let store = New {
            ttl_ms: -1.0,
            ..New::default()
        }
        .open(&dirs.db_path());
        let token = register(&store, bytes("gone.png", b"x"));
        assert!(gone(&store, &token));
        assert_eq!(store.size().unwrap(), 0.0);
        store.close().unwrap();
    });
}

#[test]
fn keeps_at_most_the_bound_dropping_the_oldest_first_guard() {
    run(|dirs| {
        let store = New {
            ttl_ms: 60_000.0,
            max_entries: 3.0,
            ..New::default()
        }
        .open(&dirs.db_path());
        let tokens: Vec<String> = ["a", "b", "c", "d"]
            .iter()
            .map(|name| register(&store, bytes(name, name.as_bytes())))
            .collect();
        assert_eq!(store.size().unwrap(), 3.0);
        assert!(gone(&store, &tokens[0]));
        assert_eq!(get(&store, &tokens[3]).name, "d");
        store.close().unwrap();
    });
}

#[test]
fn issues_unguessable_distinct_tokens() {
    run(|dirs| {
        let store = plain(&dirs.db_path());
        let tokens: HashSet<String> = (0..50)
            .map(|_| register(&store, bytes("x", b"x")))
            .collect();
        assert_eq!(tokens.len(), 50);
        for token in &tokens {
            assert!(
                token.len() == 24
                    && token
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                "{token}"
            );
        }
        store.close().unwrap();
    });
}

// ─── WebAttachmentStore snapshots what the token serves (round 9 #24) ────────

#[test]
fn keeps_the_bytes_of_a_small_file_so_deleting_the_original_changes_nothing() {
    run(|dirs| {
        let store = plain(&dirs.db_path());
        let content = "# How to run\nOpen Assets/Scenes/Main.unity";
        let file = dirs.src_file(content, "report.md");
        let token = register(&store, at("HOW_TO_RUN.md", &file));
        remove(&file);
        let entry = get(&store, &token);
        assert_eq!(lossy(entry.data).as_deref(), Some(content));
        // The mutable path is not what the token holds any more.
        assert_eq!(entry.path, None);
        store.close().unwrap();
    });
}

#[test]
fn never_serves_a_replacement_file_left_at_the_same_path() {
    run(|dirs| {
        let store = plain(&dirs.db_path());
        let file = dirs.src_file("the frame the user was promised", "report.md");
        let token = register(&store, at("frame.png", &file));
        write(&file, "something else entirely");
        assert_eq!(
            lossy(get(&store, &token).data).as_deref(),
            Some("the frame the user was promised")
        );
        store.close().unwrap();
    });
}

#[test]
fn never_follows_a_symlink_swapped_in_after_registration() {
    run(|dirs| {
        let store = plain(&dirs.db_path());
        let file = dirs.src_file("public content", "report.md");
        let secret = dirs.src_file("PRIVATE-KEY-MATERIAL", "id_rsa");
        let token = register(&store, at("public.txt", &file));
        remove(&file);
        symlink(&secret, &file).unwrap();
        let entry = get(&store, &token);
        assert_eq!(lossy(entry.data).as_deref(), Some("public content"));
        assert_eq!(entry.path, None);
        store.close().unwrap();
    });
}

#[test]
fn retains_an_immutable_private_copy_of_a_large_file_instead_of_pointing_at_the_source() {
    run(|dirs| {
        // 64 bytes is the inline limit here; the real default is 8 MiB.
        let store = small(&dirs.db_path(), 60_000.0, 200.0);
        let file = dirs.src_file(&"x".repeat(500), "recording.mp4");
        let token = register(&store, at("recording.mp4", &file));
        let entry = get(&store, &token);
        assert_eq!(entry.data, None);
        // Not the caller's path any more: the store's own copy, named by the token.
        assert!(entry.retained);
        let copy = entry.path.clone().unwrap();
        assert_ne!(copy, real(&file));
        assert!(copy.contains(RETAINED_ATTACHMENT_DIR));
        assert!(copy.ends_with(&token));
        assert_eq!(entry.size_bytes, Some(500.0));
        let checksum = entry.checksum.unwrap();
        assert!(
            checksum.len() == 64
                && checksum
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        );
        assert_eq!(read(&copy), "x".repeat(500));
        // 0600: the copy is the store's, not the machine's.
        #[cfg(unix)]
        assert_eq!(
            sb_log::node_fs::mode_of(&std::fs::metadata(&copy).unwrap()) & 0o777,
            0o600
        );

        // The source is replaced, then deleted: the token serves the same bytes.
        write(&file, &"y".repeat(500));
        assert!(verifies(&store, &token));
        remove(&file);
        let open = store.open_stored_file(&get(&store, &token)).unwrap();
        assert_eq!(read_fd(&open.file), "x".repeat(500));
        drop(open);
        store.close().unwrap();
    });
}

#[test]
fn a_symlink_at_the_source_path_cannot_redirect_a_retained_token() {
    run(|dirs| {
        let store = small(&dirs.db_path(), 60_000.0, 200.0);
        let file = dirs.src_file(&"z".repeat(500), "big.bin");
        let secret = dirs.src_file(&format!("{:!<500}", "PRIVATE-KEY-MATERIAL"), "secret.bin");
        let token = register(&store, at("big.bin", &file));
        remove(&file);
        symlink(&secret, &file).unwrap();
        let entry = get(&store, &token);
        assert!(store.verify_stored_file(&entry));
        let copy = entry.path.unwrap();
        assert_eq!(read(&copy), "z".repeat(500));
        assert!(!read(&copy).contains("PRIVATE-KEY-MATERIAL"));
        store.close().unwrap();
    });
}

#[test]
fn refuses_a_retained_copy_that_was_tampered_with_whatever_the_tamper() {
    run(|dirs| {
        let store = small(&dirs.db_path(), 60_000.0, 200.0);
        let source = dirs.src_file(&"a".repeat(500), "big.bin");
        let token = register(&store, at("big.bin", &source));
        let copy = get(&store, &token).path.unwrap();

        // Same size, different bytes: the checksum catches it.
        write(&copy, &"b".repeat(500));
        assert!(!verifies(&store, &token));
        // Different size.
        write(&copy, &"a".repeat(499));
        assert!(!verifies(&store, &token));
        // A symlink where the copy was, even with the right bytes on the other end.
        let bait = dirs.src_file(&"a".repeat(500), "bait.bin");
        remove(&copy);
        symlink(&bait, &copy).unwrap();
        assert!(!verifies(&store, &token));
        assert!(store.open_stored_file(&get(&store, &token)).is_none());
        // Gone entirely.
        remove(&copy);
        assert!(store.open_stored_file(&get(&store, &token)).is_none());
        store.close().unwrap();
    });
}

#[test]
fn streams_the_verified_inode_not_the_path_a_replacement_after_opening_is_not_served() {
    run(|dirs| {
        let store = small(&dirs.db_path(), 60_000.0, 200.0);
        let source = dirs.src_file(&format!("{:.<500}", "original"), "big.bin");
        let token = register(&store, at("big.bin", &source));
        let entry = get(&store, &token);
        let open = store.open_stored_file(&entry).unwrap();
        assert_eq!(open.size_bytes, 500.0);

        // Between verification and the read the file at that path becomes something else.
        let path = entry.path.unwrap();
        remove(&path);
        write(&path, &format!("{:!<500}", "REPLACEMENT"));

        let seen = read_fd(&open.file);
        assert!(seen.contains("original"));
        assert!(!seen.contains("REPLACEMENT"));
        drop(open);
        store.close().unwrap();
    });
}

#[test]
fn survives_a_restart_the_retained_copy_is_next_to_the_database_not_in_the_process() {
    run(|dirs| {
        let db = dirs.db_path();
        let first = small(&db, 60_000.0, 200.0);
        let file = dirs.src_file(&format!("{:.<500}", "recording bytes"), "recording.mp4");
        let token = register(&first, at("recording.mp4", &file));
        first.close().unwrap();
        remove(&file);

        let second = small(&db, 60_000.0, 200.0);
        let entry = get(&second, &token);
        assert!(entry.retained);
        assert!(second.verify_stored_file(&entry));
        assert!(read(&entry.path.unwrap()).contains("recording bytes"));
        second.close().unwrap();
    });
}

#[test]
fn deletes_the_retained_copy_when_the_token_expires_with_nobody_calling_in() {
    run_async(|dirs| async move {
        let db = dirs.db_path();
        let store = small(&db, 60.0, 200.0);
        let source = dirs.src_file(&"q".repeat(500), "big.bin");
        let token = register(&store, at("big.bin", &source));
        let copy = get(&store, &token).path.unwrap(); // the only call, and it is before expiry
        assert!(exists(&copy));

        sleep(400.0).await;

        // The sweep takes the row and the copy it owned.
        assert!(!exists(&copy));
        assert_eq!(rows_in(&db), 0);
        store.close().unwrap();
    });
}

#[test]
fn deletes_the_retained_copy_when_the_entry_bound_evicts_the_row() {
    run(|dirs| {
        let store = small(&dirs.db_path(), 60_000.0, 2.0);
        let add = |content: &str, name: &str| {
            let source = dirs.src_file(&content.repeat(500), name);
            register(&store, at(name, &source))
        };
        let first = add("1", "a.bin");
        let first_copy = get(&store, &first).path.unwrap();
        add("2", "b.bin");
        add("3", "c.bin");
        assert!(gone(&store, &first));
        assert!(!exists(&first_copy));
        store.close().unwrap();
    });
}

#[test]
fn sweeps_a_copy_whose_row_is_gone_a_crash_between_the_copy_and_the_insert() {
    run(|dirs| {
        let db = dirs.db_path();
        let first = small(&db, 60_000.0, 200.0);
        let source = dirs.src_file(&"k".repeat(500), "big.bin");
        let token = register(&first, at("big.bin", &source));
        let copy = get(&first, &token).path.unwrap();
        let orphan = format!("{}/orphan-token", dirname(&copy));
        write(&orphan, "left behind");
        first.close().unwrap();

        let second = small(&db, 60_000.0, 200.0);
        assert!(!exists(&orphan));
        // ...and the copy that does have a row is untouched.
        assert!(verifies(&second, &token));
        second.close().unwrap();
    });
}

#[test]
fn falls_back_to_a_checksummed_reference_when_the_private_copy_cannot_be_made() {
    run(|dirs| {
        let dir = dirs.make("web-attach-nospool-");
        let blocker = format!("{dir}/blocked");
        write(&blocker, "not a directory");
        let open = |db: String, max_entries: f64| {
            New {
                ttl_ms: 60_000.0,
                max_entries,
                max_inline_bytes: 64.0,
                retain_dir: Some(format!("{blocker}/blobs")),
            }
            .open(&db)
        };
        let store = open(dirs.db_path(), 200.0);
        let file = dirs.src_file(&"w".repeat(500), "recording.mp4");
        let token = register(&store, at("recording.mp4", &file));
        let entry = get(&store, &token);
        assert!(!entry.retained);
        assert_eq!(entry.path.as_deref(), Some(real(&file).as_str()));
        assert!(store.verify_stored_file(&entry));
        // And the reference is still only good for the registered bytes.
        write(&file, &"v".repeat(500));
        assert!(!verifies(&store, &token));
        // The caller's file is never deleted when its row goes away: the store only ever
        // removes copies it wrote itself.
        let bounded = open(dirs.db_path(), 1.0);
        let kept = dirs.src_file(&"u".repeat(500), "keepme.mp4");
        let doomed = register(&bounded, at("keepme.mp4", &kept));
        assert_eq!(
            get(&bounded, &doomed).path.as_deref(),
            Some(real(&kept).as_str())
        );
        let next = dirs.src_file(&"t".repeat(500), "next.mp4");
        register(&bounded, at("next.mp4", &next));
        assert!(gone(&bounded, &doomed));
        assert!(exists(&kept));
        assert_eq!(read(&kept), "u".repeat(500));
        bounded.close().unwrap();
        assert!(exists(&file));
        store.close().unwrap();
    });
}

#[test]
fn survives_a_restart_the_snapshot_is_in_the_database_not_in_the_process() {
    run(|dirs| {
        let db = dirs.db_path();
        let first = plain(&db);
        let file = dirs.src_file("gameplay frame bytes", "report.md");
        let token = register(&first, at("frame.png", &file));
        first.close().unwrap();
        remove(&file);
        let second = plain(&db);
        assert_eq!(
            lossy(get(&second, &token).data).as_deref(),
            Some("gameplay frame bytes")
        );
        second.close().unwrap();
    });
}

// ─── WebAttachmentStore expires without being asked (round 11 #14) ───────────

#[test]
fn does_not_resurrect_an_expired_copy_across_a_restart() {
    run(|dirs| {
        let db = dirs.db_path();
        // A TTL of -1 means the row is expired the instant it is written, and nothing here
        // ever calls into either store: only startup can clean up.
        let first = small(&db, -1.0, 200.0);
        let source = dirs.src_file(&"e".repeat(500), "big.bin");
        let token = register(&first, at("big.bin", &source));
        let copy = path_in(&db, &token).unwrap();
        assert!(exists(&copy));
        first.close().unwrap();

        let second = small(&db, -1.0, 200.0);
        // Not one call into `second`: startup alone must have taken both.
        assert!(!exists(&copy));
        assert_eq!(rows_in(&db), 0);
        second.close().unwrap();
    });
}

#[test]
fn removes_the_temporary_spool_it_owns_when_an_in_memory_store_closes() {
    run(|dirs| {
        let store = small(":memory:", 60_000.0, 200.0);
        let source = dirs.src_file(&"m".repeat(500), "big.bin");
        let token = register(&store, at("big.bin", &source));
        let copy = get(&store, &token).path.unwrap();
        let root = dirname(&dirname(&copy));
        assert!(exists(&copy));

        store.close().unwrap();

        // An in-memory database has no restart to survive.
        assert!(!exists(&copy));
        assert!(!exists(&root));
    });
}

#[test]
fn stops_sweeping_once_closed_so_no_timer_fires_against_a_closed_database() {
    run_async(|dirs| async move {
        let store = small(&dirs.db_path(), 60.0, 200.0);
        let source = dirs.src_file(&"s".repeat(500), "big.bin");
        register(&store, at("big.bin", &source));
        sleep(200.0).await;
        let swept = store.idle_sweeps();
        // The timer really is what does the work, not the calls the test makes.
        assert!(swept > 0);

        store.close().unwrap();
        sleep(200.0).await;
        // An interval left running would keep sweeping, against a closed database.
        assert_eq!(store.idle_sweeps(), swept);
    });
}

#[test]
fn a_sweep_that_fires_after_close_does_nothing_rather_than_throwing() {
    run(|dirs| {
        let store = small(&dirs.db_path(), 60.0, 200.0);
        let source = dirs.src_file(&"t".repeat(500), "big.bin");
        register(&store, at("big.bin", &source));
        store.close().unwrap();
        // The tick the event loop had already queued when close() ran.
        store.sweep_idle_now();
    });
}

#[test]
fn derives_the_idle_sweep_interval_from_the_ttl_within_bounds_guard() {
    assert_eq!(attachment_sweep_interval_ms(60_000.0), 30_000.0);
    // A TTL of a day must not mean a sweep once a day.
    assert_eq!(
        attachment_sweep_interval_ms(24.0 * 60.0 * 60_000.0),
        MAX_ATTACHMENT_SWEEP_MS
    );
    // And a nonsensical TTL must not mean a hot loop.
    assert_eq!(attachment_sweep_interval_ms(-1.0), MIN_ATTACHMENT_SWEEP_MS);
    assert_eq!(attachment_sweep_interval_ms(0.0), MIN_ATTACHMENT_SWEEP_MS);
    assert_eq!(
        attachment_sweep_interval_ms(f64::NAN),
        MIN_ATTACHMENT_SWEEP_MS
    );
}

#[test]
fn leaves_nothing_behind_over_repeated_in_memory_create_close() {
    run(|dirs| {
        let mut roots = Vec::new();
        for i in 0..5 {
            let store = small(":memory:", 60_000.0, 200.0);
            let source = dirs.src_file(&"r".repeat(500), &format!("big-{i}.bin"));
            let token = register(&store, at("big.bin", &source));
            roots.push(dirname(&dirname(&get(&store, &token).path.unwrap())));
            store.close().unwrap();
        }
        // Every store got its own spool...
        assert_eq!(roots.iter().collect::<HashSet<_>>().len(), 5);
        // ...and none of them is still on disk.
        for root in &roots {
            assert!(!exists(root));
        }
    });
}

// ─── WebAttachmentStore spools per database (round 11 #15) ───────────────────

#[test]
fn keeps_another_databases_copies_when_a_second_store_opens_in_the_same_directory() {
    run(|dirs| {
        let dir = dirs.make("web-attach-two-");
        let a = small(&format!("{dir}/a.db"), 60_000.0, 200.0);
        let source = dirs.src_file(&"a".repeat(500), "big.bin");
        let token_a = register(&a, at("a.bin", &source));
        let copy_a = get(&a, &token_a).path.unwrap();
        assert!(exists(&copy_a));

        // Another database in the same directory: its startup sweep knows nothing of A's
        // tokens.
        let b = small(&format!("{dir}/b.db"), 60_000.0, 200.0);
        let source = dirs.src_file(&"b".repeat(500), "big.bin");
        let token_b = register(&b, at("b.bin", &source));
        assert!(exists(&copy_a));
        assert!(verifies(&a, &token_a));
        assert!(verifies(&b, &token_b));
        assert_ne!(dirname(&get(&b, &token_b).path.unwrap()), dirname(&copy_a));

        // And a restart of A does not sweep B's either.
        a.close().unwrap();
        let again = small(&format!("{dir}/a.db"), 60_000.0, 200.0);
        assert!(verifies(&again, &token_a));
        assert!(verifies(&b, &token_b));
        again.close().unwrap();
        b.close().unwrap();
    });
}

#[test]
fn does_not_sweep_a_copy_staged_while_its_row_is_being_inserted() {
    run(|dirs| {
        let db = dirs.db_path();
        let store = small(&db, 60_000.0, 200.0);
        // Another process opens the same database between the copy being written and the row
        // that claims it being inserted.
        let interleaved = Rc::new(Cell::new(0));
        {
            let (interleaved, db) = (interleaved.clone(), db.clone());
            store.set_before_insert(Some(Box::new(move || {
                interleaved.set(interleaved.get() + 1);
                let other = small(&db, 60_000.0, 200.0); // its startup sweep runs here
                other.close().unwrap();
            })));
        }
        let source = dirs.src_file(&"p".repeat(500), "big.bin");
        let token = register(&store, at("big.bin", &source));
        store.set_before_insert(None);

        assert_eq!(interleaved.get(), 1);
        let entry = get(&store, &token);
        assert!(entry.retained);
        assert!(store.verify_stored_file(&entry));
        let path = entry.path.unwrap();
        assert_eq!(read(&path), "p".repeat(500));
        // The copy ends up at its final name, not left in staging, and the staging directory
        // itself survives every sweep.
        assert_eq!(dirname(&path), store.spool_dir());
        let pending = format!("{}/{PENDING_ATTACHMENT_DIR}", store.spool_dir());
        assert!(exists(&pending));
        assert!(!exists(&format!("{pending}/{token}")));
        store.close().unwrap();
    });
}

#[test]
fn sweeps_a_staged_copy_a_crash_abandoned_and_keeps_one_still_in_flight() {
    run(|dirs| {
        let db = dirs.db_path();
        let store = small(&db, 60_000.0, 200.0);
        let source = dirs.src_file(&"c".repeat(500), "big.bin");
        let token = register(&store, at("big.bin", &source));
        let pending = format!("{}/{PENDING_ATTACHMENT_DIR}", store.spool_dir());
        let abandoned = format!("{pending}/abandoned-token");
        let in_flight = format!("{pending}/in-flight-token");
        write(&abandoned, "half a copy");
        write(&in_flight, "a copy being written right now");
        let old =
            SystemTime::now() - Duration::from_millis(PENDING_ATTACHMENT_GRACE_MS as u64 + 60_000);
        std::fs::File::options()
            .write(true)
            .open(&abandoned)
            .unwrap()
            .set_modified(old)
            .unwrap();
        store.close().unwrap();

        let second = small(&db, 60_000.0, 200.0);
        assert!(!exists(&abandoned));
        assert!(exists(&in_flight));
        // ...and the published copy is untouched by either sweep.
        assert!(verifies(&second, &token));
        second.close().unwrap();
    });
}

#[test]
fn publishes_where_the_exported_contract_says_it_does_so_a_backup_can_find_it() {
    run(|dirs| {
        let db = dirs.db_path();
        let store = small(&db, 60_000.0, 200.0);
        let source = dirs.src_file(&"d".repeat(500), "big.bin");
        let token = register(&store, at("big.bin", &source));

        // What other subsystems are told to look at.
        assert_eq!(
            attachment_spool_root(&db),
            Some(sb_js::path::join(&[&dirname(&db), RETAINED_ATTACHMENT_DIR]))
        );
        assert_eq!(
            attachment_spool_dir(&db).as_deref(),
            Some(store.spool_dir())
        );
        assert!(store.spool_dir().starts_with(&format!(
            "{}{}",
            attachment_spool_root(&db).unwrap(),
            sb_js::path::SEP
        )));
        // ...and it is where the bytes actually are.
        assert_eq!(
            Some(dirname(&get(&store, &token).path.unwrap())),
            attachment_spool_dir(&db)
        );

        // Per database, and stable across a restart of the same one.
        assert_ne!(
            attachment_spool_dir(&format!("{}/other.db", dirname(&db))),
            attachment_spool_dir(&db)
        );
        assert_eq!(attachment_spool_dir(&db), attachment_spool_dir(&db));
        // An in-memory database has no durable spool to back up.
        assert_eq!(attachment_spool_root(":memory:"), None);
        assert_eq!(attachment_spool_dir(":memory:"), None);
        store.close().unwrap();
    });
}

// ─── WebAttachmentStore remembers whose attachment it is (plan 6.14) ─────────

const OWNER: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

fn owned_by(owner: &str, attachment: AttachmentToStore) -> AttachmentToStore {
    AttachmentToStore {
        owner_profile_id: Some(owner.to_owned()),
        ..attachment
    }
}

fn in_chat(chat: &str, attachment: AttachmentToStore) -> AttachmentToStore {
    AttachmentToStore {
        chat_id: Some(chat.to_owned()),
        ..attachment
    }
}

fn owner_of(store: &WebAttachmentStore, token: &str) -> Option<String> {
    store.owner_profile_id_of(token).unwrap()
}

#[test]
fn keeps_the_owning_identity_across_a_restart() {
    run(|dirs| {
        let path = dirs.db_path();
        let first = plain(&path);
        let owned = register(
            &first,
            owned_by(OWNER, in_chat("chat-1", bytes("frame.png", b"png"))),
        );
        let unowned = register(&first, in_chat("chat-9", bytes("daemon.log", b"log")));
        assert_eq!(owner_of(&first, &owned).as_deref(), Some(OWNER));
        assert_eq!(owner_of(&first, &unowned), None);
        first.close().unwrap();

        let second = plain(&path);
        assert_eq!(owner_of(&second, &owned).as_deref(), Some(OWNER));
        assert_eq!(
            get(&second, &owned).owner_profile_id.as_deref(),
            Some(OWNER)
        );
        // A row with no owner stays without one.
        assert_eq!(owner_of(&second, &unowned), None);
        assert_eq!(owner_of(&second, "no-such-token"), None);
        second.close().unwrap();
    });
}

#[test]
fn names_no_owner_once_the_row_has_expired() {
    run(|dirs| {
        let store = New {
            ttl_ms: -1.0,
            ..New::default()
        }
        .open(&dirs.db_path());
        let token = register(&store, owned_by(OWNER, bytes("gone.png", b"x")));
        assert_eq!(owner_of(&store, &token), None);
        assert!(gone(&store, &token));
        store.close().unwrap();
    });
}

#[test]
fn keeps_the_link_scoping_key_across_a_restart_and_it_is_per_database() {
    run(|dirs| {
        let path = dirs.db_path();
        let first = plain(&path);
        let key = first.link_scope_key().unwrap();
        assert!(key.len() >= 32);
        first.close().unwrap();

        let second = plain(&path);
        assert_eq!(second.link_scope_key().unwrap(), key);
        second.close().unwrap();

        let other = plain(&dirs.db_path());
        assert_ne!(other.link_scope_key().unwrap(), key);
        other.close().unwrap();
    });
}

#[test]
fn opens_a_database_written_before_the_owner_column_and_serves_its_rows() {
    run(|dirs| {
        let path = dirs.db_path();
        let legacy = Connection::open(&path).unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE web_attachments (
                    token TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    mime_type TEXT,
                    path TEXT,
                    data BLOB,
                    chat_id TEXT,
                    created_at INTEGER NOT NULL,
                    expires_at INTEGER NOT NULL,
                    byte_size INTEGER,
                    checksum TEXT,
                    retained INTEGER NOT NULL DEFAULT 0
                  )",
            )
            .unwrap();
        let now = sb_rt::date_now();
        legacy
            .execute(
                "INSERT INTO web_attachments (token, name, mime_type, data, chat_id, created_at, expires_at, byte_size, retained)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0)",
                rusqlite::params![
                    "legacy-token",
                    "old.png",
                    "image/png",
                    b"old".to_vec(),
                    "chat-1",
                    now,
                    now + 60_000.0,
                    3
                ],
            )
            .unwrap();
        drop(legacy);

        let store = plain(&path);
        let probe = Connection::open(&path).unwrap();
        let columns: HashSet<String> = probe
            .prepare("PRAGMA table_info(web_attachments)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>("name"))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        drop(probe);
        assert!(columns.contains("owner_profile_id"));
        let entry = get(&store, "legacy-token");
        assert_eq!(entry.name, "old.png");
        assert_eq!(entry.data.as_deref(), Some(&b"old"[..]));
        assert_eq!(entry.owner_profile_id, None);
        assert_eq!(owner_of(&store, "legacy-token"), None);
        // ...and a new registration on the migrated database records its owner.
        let fresh = register(&store, owned_by(OWNER, bytes("new.png", b"new")));
        assert_eq!(owner_of(&store, &fresh).as_deref(), Some(OWNER));
        store.close().unwrap();
    });
}

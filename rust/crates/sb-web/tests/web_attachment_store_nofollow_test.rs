//! `channels/web/web-attachment-store-nofollow.test.ts`: the retained-copy symlink defence on a
//! platform without `O_NOFOLLOW`.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::os::unix::fs::symlink;

use common::TempDir;
use sb_security::security::open_no_follow::observers;
use sb_sqlite::Db;
use sb_web::channels::web::web_attachment_store::{
    AttachmentStoreOptions, AttachmentToStore, WebAttachmentStore,
};

#[test]
fn still_refuses_a_symlink_where_a_retained_copy_was_even_to_the_registered_bytes() {
    let dir = TempDir::new("web-attach-nofollow-");
    let (db_path, source, bait) = (
        dir.join("web-attachments.db"),
        dir.join("big.bin"),
        dir.join("bait.bin"),
    );
    sb_rt::run(async move {
        // The flag is taken away for every open on this thread.
        observers::set_without_nofollow(true);
        let store = WebAttachmentStore::new(
            Db::spawn().unwrap(),
            AttachmentStoreOptions {
                db_path,
                ttl_ms: 60_000.0,
                max_entries: 200.0,
                max_inline_bytes: 64.0,
                ..AttachmentStoreOptions::default()
            },
        )
        .unwrap();
        std::fs::write(&source, "a".repeat(500)).unwrap();
        let token = store
            .register(&AttachmentToStore {
                name: "big.bin".to_owned(),
                path: Some(source),
                ..AttachmentToStore::default()
            })
            .unwrap();
        let entry = || store.get(&token).unwrap().unwrap();
        let copy = entry().path.unwrap();
        assert!(store.verify_stored_file(&entry()));

        std::fs::write(&bait, "a".repeat(500)).unwrap();
        std::fs::remove_file(&copy).unwrap();
        symlink(&bait, &copy).unwrap();
        assert!(!store.verify_stored_file(&entry()));
        assert!(store.open_stored_file(&entry()).is_none());
        store.close().unwrap();
        observers::set_without_nofollow(false);
    })
    .unwrap();
}

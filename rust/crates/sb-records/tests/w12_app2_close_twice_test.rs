//! A holder that shares the store may close it twice (unit W12-APP2, W10-BOOT2.7).

#![allow(clippy::unwrap_used)]

use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_sqlite::Db;

#[test]
fn a_second_close_of_the_shared_checkpoint_store_succeeds() {
    let temp = sb_replay::TempDir::new().unwrap();
    let mut store = TaskCheckpointStore::new(Db::spawn().unwrap(), temp.join("checkpoints.db"));
    store.initialize().unwrap();
    store.close_shared().unwrap();
    store.close_shared().unwrap();
}

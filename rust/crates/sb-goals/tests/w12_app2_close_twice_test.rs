//! A holder that shares the storage may close it twice (unit W12-APP2, W10-BOOT2.7).

#![allow(clippy::unwrap_used)]

use sb_goals::goals::goal_storage::GoalStorage;
use sb_sqlite::Db;

#[test]
fn a_second_close_of_the_shared_goal_storage_succeeds() {
    let temp = sb_replay::TempDir::new().unwrap();
    let mut storage =
        GoalStorage::new(Db::spawn().unwrap(), temp.join("goals.db")).with_strada_home(temp.path());
    storage.initialize().unwrap();
    storage.close_shared().unwrap();
    storage.close_shared().unwrap();
}

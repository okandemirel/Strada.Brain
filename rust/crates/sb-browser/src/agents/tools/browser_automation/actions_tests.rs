//! The download's path check beside a bare one of the same path: it takes no turn of its own.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_replay::TempDir;
use sb_rt::{run, start};
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};

use super::check_path;

#[test]
fn the_path_check_of_a_download_ends_before_one_that_started_after_it() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let order = run(async move {
        let order: Rc<RefCell<Vec<&str>>> = Rc::default();
        let (first, second) = (order.clone(), order.clone());
        let (from, file) = (root.clone(), "a/b.bin".to_owned());
        let download = start(async move {
            assert!(check_path(from, file).await.unwrap().valid);
            first.borrow_mut().push("download");
        });
        let bare = start(async move {
            let options = ValidatePathOptions {
                allow_missing_parents: true,
                ..ValidatePathOptions::default()
            };
            let checked = validate_path(&root, "a/b.bin", options).await;
            assert!(checked.unwrap().valid);
            second.borrow_mut().push("bare");
        });
        download.await;
        bare.await;
        order.take()
    })
    .unwrap();
    assert_eq!(order, ["download", "bare"]);
}

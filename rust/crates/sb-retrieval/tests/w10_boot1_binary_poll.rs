//! W10-BOOT1 follow-up: when polling, `chokidar` looks at a path with a binary extension every
//! `binaryInterval` (300 ms) and at every other path every `interval`. On virtual time.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_replay::TempDir;
use sb_retrieval::vault::watcher::{NativeBackend, WatchBackend, WatchEvent, WatchOptions};

/// Writes to a text file, a binary one and a file in a folder with a binary name, then says what
/// was reported at each of `marks`, in milliseconds after the watch began.
fn reported(interval: f64, marks: &'static [f64]) -> Vec<Vec<String>> {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let root = Path::new(&root).to_path_buf();
    for name in ["a.txt", "b.PNG", "c.zip"] {
        std::fs::write(root.join(name), "one").unwrap();
    }
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let events: Rc<RefCell<(bool, Vec<String>)>> = Rc::default();
        let seen = events.clone();
        let watch = NativeBackend::following(true).watch(
            root.to_str().unwrap(),
            WatchOptions {
                use_polling: true,
                interval: Some(interval),
                ignored: Rc::new(|_, _| false),
            },
            Rc::new(move |event| match event {
                WatchEvent::Ready => seen.borrow_mut().0 = true,
                WatchEvent::Change(path) => {
                    let name = path.rsplit(['/', '\\']).next().unwrap().to_owned();
                    seen.borrow_mut().1.push(name);
                }
                _ => {}
            }),
        );
        while !events.borrow().0 {
            sb_rt::set_immediate().await;
        }
        for name in ["a.txt", "b.PNG", "c.zip"] {
            std::fs::write(root.join(name), "three").unwrap();
        }
        let mut at = 0.0;
        let mut out = Vec::new();
        for &mark in marks {
            sb_rt::sleep(mark - at).await;
            at = mark;
            let mut names = std::mem::take(&mut events.borrow_mut().1);
            names.sort();
            out.push(names);
        }
        watch.close().await;
        out
    })
    .unwrap()
}

#[test]
fn a_binary_file_waits_for_the_binary_interval() {
    assert_eq!(
        reported(100.0, &[150.0, 250.0, 350.0]),
        [vec!["a.txt"], vec![], vec!["b.PNG", "c.zip"]]
    );
}

#[test]
fn a_binary_file_keeps_its_interval_when_the_other_one_is_longer() {
    assert_eq!(
        reported(1000.0, &[350.0, 950.0, 1050.0]),
        [vec!["b.PNG", "c.zip"], vec![], vec!["a.txt"]]
    );
}

#[test]
fn equal_intervals_report_everything_together() {
    assert_eq!(
        reported(300.0, &[250.0, 350.0]),
        [vec![], vec!["a.txt", "b.PNG", "c.zip"]]
    );
}

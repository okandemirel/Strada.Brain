//! The product's file-watch backend under the trigger, on a real folder.

#![allow(clippy::unwrap_used)]

use std::fs;

use sb_app::core::file_watch_backend::NativeFileWatchBackend;
use sb_contracts::daemon::daemon_types::{BaseTriggerDef, FileWatchTriggerDef, ITrigger};
use sb_daemon::daemon::triggers::file_watch_trigger::FileWatchTrigger;
use sb_replay::TempDir;
use sb_rt::{date_now, sleep};

fn trigger(path: &str, recursive: Option<bool>) -> FileWatchTrigger {
    let def = FileWatchTriggerDef {
        base: BaseTriggerDef {
            name: "watch".into(),
            action: "look".into(),
            timeout: None,
            enabled: None,
            cooldown: None,
        },
        path: path.into(),
        pattern: None,
        debounce: Some(10.0),
        ignore: None,
        recursive,
    };
    FileWatchTrigger::new(&def, &NativeFileWatchBackend).unwrap()
}

fn seen(trigger: &FileWatchTrigger) -> Vec<String> {
    let events = trigger.get_pending_events().into_iter();
    events
        .map(|event| sb_js::path::basename(&event.path).to_owned())
        .collect()
}

/// Writes `file` again until the trigger reports it.
async fn write_until_seen(trigger: &FileWatchTrigger, dir: &str, stem: &str) {
    let deadline = date_now() + 60_000.0;
    let mut attempt = 0;
    while date_now() < deadline {
        let name = format!("{stem}-{attempt}.cs");
        fs::write(format!("{dir}/{name}"), "x").unwrap();
        let next = date_now() + 500.0;
        while date_now() < next {
            if seen(trigger).contains(&name) {
                return;
            }
            sleep(20.0).await;
        }
        attempt += 1;
    }
    panic!("nothing written under {dir} was reported");
}

fn tree() -> (TempDir, String) {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::create_dir_all(format!("{root}/sub")).unwrap();
    fs::create_dir_all(format!("{root}/node_modules")).unwrap();
    (temp, root)
}

#[test]
fn a_recursive_watch_reports_files_below_the_root_but_not_ignored_ones() {
    let (_temp, root) = tree();
    sb_rt::run(async move {
        let trigger = trigger(&root, None);
        write_until_seen(&trigger, &format!("{root}/sub"), "deep").await;
        fs::write(format!("{root}/node_modules/noise.js"), "x").unwrap();
        write_until_seen(&trigger, &root, "after").await;
        assert!(!seen(&trigger).contains(&"noise.js".to_owned()));
        trigger.dispose().unwrap().await.unwrap();
    })
    .unwrap();
}

#[test]
fn a_watch_that_is_not_recursive_reports_only_the_root_s_own_files() {
    let (_temp, root) = tree();
    sb_rt::run(async move {
        let trigger = trigger(&root, Some(false));
        write_until_seen(&trigger, &root, "top").await;
        fs::write(format!("{root}/sub/deep.cs"), "x").unwrap();
        write_until_seen(&trigger, &root, "after").await;
        assert!(!seen(&trigger).contains(&"deep.cs".to_owned()));
        trigger.dispose().unwrap().await.unwrap();
    })
    .unwrap();
}

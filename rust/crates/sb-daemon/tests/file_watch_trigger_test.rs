//! `daemon/triggers/file-watch-trigger.test.ts`: the trigger over a watcher that the case
//! drives, as the original's mock of `chokidar`.

#![allow(clippy::unwrap_used)]

mod triggers_b;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, FileWatchTriggerDef, ITrigger, TriggerState, TriggerType,
};
use sb_daemon::daemon::triggers::file_watch_trigger::{
    EventSink, FileEvent, FileEventKind, FileWatch, FileWatchBackend, FileWatchTrigger, WatchEvent,
    WatchOptions, build_ignore_matcher,
};
use sb_replay::TempDir;
use sb_rt::{Task, date_now, sleep, start};
use triggers_b::world;

#[derive(Default)]
struct Closed(Cell<u32>);

impl FileWatch for Closed {
    fn close(&self) -> Task<()> {
        self.0.set(self.0.get() + 1);
        start(async {})
    }
}

#[derive(Default)]
struct Mock {
    watched: RefCell<Option<(String, WatchOptions, EventSink)>>,
    watcher: Rc<Closed>,
}

impl FileWatchBackend for Mock {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn FileWatch> {
        *self.watched.borrow_mut() = Some((root.to_owned(), options, sink));
        self.watcher.clone()
    }
}

impl Mock {
    fn send(&self, event: WatchEvent) {
        let sink = Rc::clone(&self.watched.borrow().as_ref().unwrap().2);
        sink(event);
    }

    fn ignored(&self, path: &str) -> bool {
        let ignored = Rc::clone(&self.watched.borrow().as_ref().unwrap().1.ignored);
        ignored(path)
    }

    fn depth(&self) -> Option<u32> {
        self.watched.borrow().as_ref().unwrap().1.depth
    }

    fn add(&self, path: &str) {
        self.send(WatchEvent::Add(path.to_owned()));
    }

    fn change(&self, path: &str) {
        self.send(WatchEvent::Change(path.to_owned()));
    }

    fn unlink(&self, path: &str) {
        self.send(WatchEvent::Unlink(path.to_owned()));
    }

    fn error(&self, message: &str) {
        self.send(WatchEvent::Error(message.to_owned()));
    }
}

const ROOT: &str = "/projects/game/Assets";

fn asset(name: &str) -> String {
    format!("{ROOT}/{name}")
}

fn base_def() -> FileWatchTriggerDef {
    FileWatchTriggerDef {
        base: BaseTriggerDef {
            name: "test-watcher".to_owned(),
            action: "Analyze changed Unity scripts".into(),
            timeout: None,
            enabled: None,
            cooldown: None,
        },
        path: ROOT.to_owned(),
        pattern: None,
        debounce: Some(100.0),
        recursive: None,
        ignore: None,
    }
}

fn watching(def: &FileWatchTriggerDef) -> (FileWatchTrigger, Mock) {
    let mock = Mock::default();
    let trigger = FileWatchTrigger::new(def, &mock).unwrap();
    (trigger, mock)
}

fn default_trigger() -> (FileWatchTrigger, Mock) {
    watching(&base_def())
}

fn matching(pattern: &str) -> (FileWatchTrigger, Mock) {
    let mut def = base_def();
    def.pattern = Some(pattern.to_owned());
    watching(&def)
}

async fn pass(ms: f64) {
    sleep(ms).await;
}

fn fires(t: &FileWatchTrigger) -> bool {
    t.should_fire(date_now()).unwrap()
}

fn fired(t: &FileWatchTrigger) {
    t.on_fired(date_now()).unwrap();
}

fn description(t: &FileWatchTrigger) -> String {
    t.metadata().description.to_string_lossy()
}

async fn dispose(t: &FileWatchTrigger) {
    t.dispose().unwrap().await.unwrap();
}

/// The process's log, shared by the cases of this file.
fn log_file() -> &'static PathBuf {
    static LOG: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    let (_, file) = LOG.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        let file = dir.join("daemon.log");
        sb_log::logger::create_logger_with_console("warn", &file, Box::new(std::io::sink()))
            .unwrap();
        (dir, PathBuf::from(file))
    });
    file
}

#[test]
fn file_watch_trigger_creates_chokidar_watcher_with_correct_default_options() {
    world(async {
        let (_t, mock) = default_trigger();
        // `ignoreInitial` and `persistent` are part of what a backend promises.
        assert_eq!(mock.watched.borrow().as_ref().unwrap().0, ROOT);
    });
}

#[test]
fn file_watch_trigger_ignores_node_modules_and_git_by_default() {
    world(async {
        let (_t, mock) = default_trigger();
        assert!(mock.ignored(&asset("node_modules")));
        assert!(mock.ignored(&asset("Plugins/node_modules/pkg/index.js")));
        assert!(mock.ignored(&asset(".git")));
        assert!(mock.ignored(&asset(".git/refs/heads/main")));
        assert!(!mock.ignored(&asset("Scripts/Player.cs")));
        assert!(!mock.ignored(ROOT));
    });
}

#[test]
fn file_watch_trigger_merges_user_provided_ignore_patterns_with_defaults() {
    world(async {
        let mut def = base_def();
        def.ignore = Some(vec!["*.meta".to_owned(), "Library/**".to_owned()]);
        let (_t, mock) = watching(&def);
        assert!(mock.ignored(&asset("Scripts/Player.cs.meta")));
        assert!(mock.ignored(&asset("Library")));
        assert!(mock.ignored(&asset("Library/Cache/a.bin")));
        assert!(mock.ignored(&asset("node_modules/x.js")));
        assert!(mock.ignored(&asset(".git/HEAD")));
        assert!(!mock.ignored(&asset("Scripts/Player.cs")));
    });
}

fn owned(patterns: &[&str]) -> Vec<String> {
    patterns.iter().map(|p| (*p).to_owned()).collect()
}

#[test]
fn file_watch_trigger_build_ignore_matcher_matches_a_slash_free_pattern_at_any_depth_and_everything_under_a_matched_directory()
 {
    let ignored = build_ignore_matcher(
        "/projects/game",
        &owned(&["node_modules", ".git", "*.d.ts"]),
    )
    .unwrap();
    let under = |p: &str| ignored(&format!("/projects/game/{p}"));
    assert!(under("node_modules"));
    assert!(under("a/b/node_modules/pkg/x.js"));
    assert!(under(".git/objects/ab/cd"));
    assert!(under("src/types.d.ts"));
    assert!(!under("src/node_modules.ts"));
    assert!(!under("src/types.ts"));
}

#[test]
fn file_watch_trigger_build_ignore_matcher_anchors_a_pattern_with_a_slash_at_the_root() {
    let ignored = build_ignore_matcher(
        "/projects/game",
        &owned(&["Library/**", "/Temp", "./Logs/", "Assets/Gen"]),
    )
    .unwrap();
    let under = |p: &str| ignored(&format!("/projects/game/{p}"));
    assert!(under("Library"));
    assert!(under("Temp/x"));
    assert!(under("Logs/today.log"));
    assert!(under("Assets/Gen/Auto.cs"));
    assert!(!under("Packages/Library/x.cs"));
    assert!(!under("Sub/Temp/x"));
    assert!(!under("Assets/General.cs"));
}

#[test]
fn file_watch_trigger_build_ignore_matcher_judges_paths_relative_to_the_root_never_the_root_itself_or_what_lies_outside_it()
 {
    let nested = "/Users/me/Library/node_modules/game";
    let ignored = build_ignore_matcher(nested, &owned(&["Library", "node_modules"])).unwrap();
    assert!(!ignored(nested));
    assert!(!ignored(&format!("{nested}/Assets/Player.cs")));
    assert!(ignored(&format!("{nested}/Library/x")));
    assert!(!ignored("/Users/me/Library/other"));
}

#[test]
fn file_watch_trigger_build_ignore_matcher_resolves_a_relative_root_and_relative_event_paths_against_cwd_as_chokidar_reports_them()
 {
    let ignored = build_ignore_matcher("game", &owned(&["Library/**"])).unwrap();
    assert!(ignored("game/Library/a.bin"));
    assert!(!ignored("game/Assets/a.cs"));
}

#[test]
fn file_watch_trigger_sets_depth_undefined_recursive_when_recursive_is_true_or_default() {
    world(async {
        let (_t, mock) = default_trigger();
        assert_eq!(mock.depth(), None);
    });
}

#[test]
fn file_watch_trigger_sets_depth_0_when_recursive_is_false() {
    world(async {
        let mut def = base_def();
        def.recursive = Some(false);
        let (_t, mock) = watching(&def);
        assert_eq!(mock.depth(), Some(0));
    });
}

#[test]
fn file_watch_trigger_registers_event_handlers_for_add_change_unlink_error_ready() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("a"));
        mock.change(&asset("b"));
        mock.unlink(&asset("c"));
        pass(150.0).await;
        let kinds: Vec<FileEventKind> = t.get_pending_events().iter().map(|e| e.event).collect();
        assert_eq!(
            kinds,
            vec![
                FileEventKind::Add,
                FileEventKind::Change,
                FileEventKind::Unlink
            ]
        );
        mock.error("broken");
        assert_eq!(t.get_state(), TriggerState::BackedOff);
        mock.send(WatchEvent::Ready);
    });
}

#[test]
fn file_watch_trigger_metadata_has_correct_name_type_and_initial_description() {
    world(async {
        let (t, _mock) = default_trigger();
        assert_eq!(t.metadata().name, "test-watcher");
        assert_eq!(t.metadata().r#type, TriggerType::FileWatch);
        assert_eq!(description(&t), "Analyze changed Unity scripts");
    });
}

#[test]
fn file_watch_trigger_should_fire_returns_false_when_no_events_have_occurred() {
    world(async {
        let (t, _mock) = default_trigger();
        assert!(!fires(&t));
    });
}

#[test]
fn file_watch_trigger_should_fire_returns_true_after_an_add_event_completes_debounce() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        pass(150.0).await;
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_should_fire_returns_true_after_a_change_event_completes_debounce() {
    world(async {
        let (t, mock) = default_trigger();
        mock.change(&asset("Enemy.cs"));
        pass(150.0).await;
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_should_fire_returns_true_after_an_unlink_event_completes_debounce() {
    world(async {
        let (t, mock) = default_trigger();
        mock.unlink(&asset("OldScript.cs"));
        pass(150.0).await;
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_should_fire_returns_false_before_debounce_completes() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        pass(50.0).await;
        assert!(!fires(&t));
    });
}

#[test]
fn file_watch_trigger_rapid_changes_to_same_file_result_in_only_one_event_debounce() {
    world(async {
        let (t, mock) = default_trigger();
        mock.change(&asset("Player.cs"));
        pass(30.0).await;
        mock.change(&asset("Player.cs"));
        pass(30.0).await;
        mock.change(&asset("Player.cs"));
        pass(150.0).await;
        assert!(fires(&t));
        fired(&t);
        assert!(!fires(&t));
    });
}

#[test]
fn file_watch_trigger_uses_default_debounce_of_500ms_when_not_specified() {
    world(async {
        let mut def = base_def();
        def.base.name = "no-debounce".to_owned();
        def.path = "/tmp/test".to_owned();
        def.debounce = None;
        let (t, mock) = watching(&def);
        mock.add("/tmp/test/file.txt");
        pass(400.0).await;
        assert!(!fires(&t));
        pass(150.0).await;
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_buffers_events_from_multiple_different_files() {
    world(async {
        let (t, mock) = default_trigger();
        mock.change(&asset("A.cs"));
        mock.add(&asset("B.cs"));
        mock.unlink(&asset("C.cs"));
        pass(150.0).await;
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_on_fired_drains_buffer_so_should_fire_returns_false() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        pass(150.0).await;
        assert!(fires(&t));
        fired(&t);
        assert!(!fires(&t));
    });
}

#[test]
fn file_watch_trigger_on_fired_updates_metadata_description_with_event_summary() {
    world(async {
        let (t, mock) = default_trigger();
        mock.change(&asset("Player.cs"));
        mock.add(&asset("NewFile.cs"));
        pass(150.0).await;
        fired(&t);
        assert!(description(&t).contains("File changes detected"));
        assert!(description(&t).contains("changed"));
        assert!(description(&t).contains("added"));
    });
}

#[test]
fn file_watch_trigger_on_fired_restores_original_description_after_drain_when_no_events_pending() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        pass(150.0).await;
        fired(&t);
        assert!(description(&t).contains("Analyze changed Unity scripts"));
    });
}

#[test]
fn file_watch_trigger_filters_events_by_glob_pattern_cs() {
    world(async {
        let (t, mock) = matching("*.cs");
        mock.add(&asset("Player.cs"));
        mock.add(&asset("readme.txt"));
        mock.add(&asset("data.json"));
        pass(150.0).await;
        assert!(fires(&t));
        fired(&t);
        assert!(description(&t).contains("Player.cs"));
        assert!(!description(&t).contains("readme.txt"));
        assert!(!description(&t).contains("data.json"));
    });
}

#[test]
fn file_watch_trigger_pattern_filter_allows_multiple_matching_files() {
    world(async {
        let (t, mock) = matching("*.cs");
        mock.change(&asset("A.cs"));
        mock.change(&asset("B.cs"));
        mock.add(&asset("skip.txt"));
        pass(150.0).await;
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_no_events_buffered_when_all_files_fail_pattern_filter() {
    world(async {
        let (t, mock) = matching("*.cs");
        mock.add(&asset("readme.txt"));
        mock.add(&asset("data.json"));
        pass(150.0).await;
        assert!(!fires(&t));
    });
}

#[test]
fn file_watch_trigger_pattern_filter_with_nested_paths_matches_basename() {
    world(async {
        let (t, mock) = matching("*.cs");
        mock.change(&asset("Scripts/Player.cs"));
        pass(150.0).await;
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_get_next_run_returns_null_event_driven_trigger() {
    world(async {
        let (t, _mock) = default_trigger();
        assert_eq!(t.get_next_run().unwrap(), None);
    });
}

#[test]
fn file_watch_trigger_get_state_returns_active() {
    world(async {
        let (t, _mock) = default_trigger();
        assert_eq!(t.get_state(), TriggerState::Active);
    });
}

#[test]
fn file_watch_trigger_surfaces_a_watcher_error_in_get_state_until_an_event_arrives_again() {
    let log = log_file();
    world(async move {
        let (t, mock) = default_trigger();
        mock.error("ENOSPC: System limit for number of file watchers reached");
        assert_eq!(t.get_state(), TriggerState::BackedOff);
        // The original reads the text back with `getLastError`; here it is in the warning.
        assert!(std::fs::read_to_string(log).unwrap().contains("ENOSPC"));

        mock.change(&asset("Player.cs"));
        assert_eq!(t.get_state(), TriggerState::Active);
    });
}

#[test]
fn file_watch_trigger_dispose_closes_watcher() {
    world(async {
        let (t, mock) = default_trigger();
        dispose(&t).await;
        assert!(mock.watcher.0.get() > 0);
    });
}

#[test]
fn file_watch_trigger_dispose_clears_pending_events() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        pass(150.0).await;
        assert!(fires(&t));
        dispose(&t).await;
        assert!(!fires(&t));
    });
}

#[test]
fn file_watch_trigger_dispose_clears_debounce_timers_so_no_events_appear_after_dispose() {
    world(async {
        let (t, mock) = default_trigger();
        mock.change(&asset("Player.cs"));
        pass(30.0).await;
        dispose(&t).await;
        pass(200.0).await;
        assert!(!fires(&t));
    });
}

#[test]
fn file_watch_trigger_dispose_is_idempotent_can_be_called_twice() {
    world(async {
        let (t, mock) = default_trigger();
        dispose(&t).await;
        dispose(&t).await;
        assert!(mock.watcher.0.get() > 0);
    });
}

#[test]
fn file_watch_trigger_error_event_does_not_crash_the_trigger() {
    world(async {
        let (t, mock) = default_trigger();
        mock.error("ENOSPC: file table overflow");
        assert_eq!(t.get_state(), TriggerState::BackedOff);
    });
}

#[test]
fn file_watch_trigger_ready_event_is_handled_without_error() {
    world(async {
        let (_t, mock) = default_trigger();
        mock.send(WatchEvent::Ready);
    });
}

#[test]
fn file_watch_trigger_preview_fire_description_returns_exactly_what_on_fired_will_publish_without_draining_audited_2026_09_02()
 {
    world(async {
        let (t, mock) = default_trigger();
        mock.change(&asset("A.cs"));
        mock.add(&asset("B.cs"));
        pass(150.0).await;

        let preview = t.preview_fire_description(date_now()).unwrap().unwrap();
        assert_eq!(t.get_pending_events().len(), 2);
        assert_eq!(description(&t), "Analyze changed Unity scripts");

        fired(&t);
        assert_eq!(t.metadata().description, preview);
        assert!(preview.to_string_lossy().contains("A.cs changed"));
        assert!(preview.to_string_lossy().contains("B.cs added"));
    });
}

#[test]
fn file_watch_trigger_caps_the_pending_buffer_and_names_what_it_dropped_instead_of_inlining_every_event_audited_2026_09_02()
 {
    world(async {
        let (t, mock) = default_trigger();
        for i in 0..250 {
            mock.change(&asset(&format!("File{i}.cs")));
        }
        pass(150.0).await;

        assert_eq!(t.get_pending_events().len(), 200);
        fired(&t);
        let desc = description(&t);
        assert!(desc.contains("File0.cs changed"));
        assert!(!desc.contains("File249.cs"));
        assert!(desc.contains("50 further changes not listed"));
        assert!(desc.contains("Action: Analyze changed Unity scripts"));

        mock.change(&asset("Next.cs"));
        pass(150.0).await;
        fired(&t);
        assert!(!description(&t).contains("not listed"));
    });
}

#[test]
fn file_watch_trigger_carries_the_heartbeat_md_cooldown_into_metadata_and_keeps_it_across_on_fired_audited_2026_09_02()
 {
    world(async {
        let mut def = base_def();
        def.base.cooldown = Some(3600.0);
        let (t, mock) = watching(&def);
        assert_eq!(t.metadata().cooldown_seconds, Some(3600.0));
        mock.change(&asset("Player.cs"));
        pass(150.0).await;
        fired(&t);
        assert_eq!(t.metadata().cooldown_seconds, Some(3600.0));
    });
}

#[test]
fn file_watch_trigger_on_fired_description_contains_paths_and_event_types_only_never_file_content()
{
    world(async {
        let (t, mock) = default_trigger();
        mock.change(&asset("Secret.cs"));
        pass(150.0).await;
        fired(&t);
        let desc = description(&t);
        assert!(desc.contains("Secret.cs"));
        assert!(desc.contains("changed"));
        assert!(sb_js::len16(&desc) < 1000);
    });
}

#[test]
fn file_watch_trigger_events_after_on_fired_are_buffered_for_next_cycle() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("A.cs"));
        pass(150.0).await;
        fired(&t);
        assert!(!fires(&t));
        mock.change(&asset("B.cs"));
        pass(150.0).await;
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_get_pending_events_returns_current_buffer_for_introspection() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        mock.change(&asset("Enemy.cs"));
        pass(150.0).await;
        let events = t.get_pending_events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event.as_str(), "add");
        assert_eq!(events[1].event.as_str(), "change");
    });
}

#[test]
fn file_watch_trigger_get_pending_events_returns_a_copy_not_mutable_reference() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        pass(150.0).await;
        let mut events: Vec<FileEvent> = t.get_pending_events();
        events.clear();
        assert!(fires(&t));
    });
}

#[test]
fn file_watch_trigger_events_arriving_after_dispose_are_ignored() {
    world(async {
        let (t, mock) = default_trigger();
        dispose(&t).await;
        mock.change(&asset("Player.cs"));
        pass(150.0).await;
        assert!(!fires(&t));
    });
}

#[test]
fn file_watch_trigger_on_fired_with_single_file_uses_singular_file_in_description() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        pass(150.0).await;
        fired(&t);
        assert!(description(&t).contains("1 file "));
        assert!(!description(&t).contains("1 files"));
    });
}

#[test]
fn file_watch_trigger_on_fired_with_multiple_files_uses_plural_files_in_description() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("A.cs"));
        mock.change(&asset("B.cs"));
        pass(150.0).await;
        fired(&t);
        assert!(description(&t).contains("2 files"));
    });
}

#[test]
fn file_watch_trigger_debounce_timers_are_independent_per_path() {
    world(async {
        let (t, mock) = default_trigger();
        mock.change(&asset("A.cs"));
        pass(50.0).await;
        mock.change(&asset("B.cs"));
        pass(60.0).await;

        assert!(fires(&t));
        let events = t.get_pending_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].path, asset("A.cs"));

        pass(50.0).await;
        assert_eq!(t.get_pending_events().len(), 2);
    });
}

#[test]
fn file_watch_trigger_debounce_keeps_only_the_last_event_type_for_the_same_path() {
    world(async {
        let (t, mock) = default_trigger();
        mock.add(&asset("Player.cs"));
        pass(30.0).await;
        mock.change(&asset("Player.cs"));
        pass(150.0).await;
        let events = t.get_pending_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, FileEventKind::Change);
    });
}

#[test]
fn file_watch_trigger_on_fired_description_shows_deleted_for_unlinked_files() {
    world(async {
        let (t, mock) = default_trigger();
        mock.unlink(&asset("OldScript.cs"));
        pass(150.0).await;
        fired(&t);
        assert!(description(&t).contains("OldScript.cs deleted"));
    });
}

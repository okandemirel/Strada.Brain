//! `evidence-ledger-coarse-clock.test.ts`: a rewrite inside one tick of the file system's clock
//! moves no stamp. The stamps are pinned as such a clock would leave them, and the wall clock is
//! held still.

use std::fs;

use sb_rt::{AbortController, run};

use super::{artifact_digest, artifact_digest_async, hooks};

const SECOND_NS: i128 = 1_000_000_000;
const NOW_MS: i128 = 1_790_000_000_000;
const NOW_NS: i128 = NOW_MS * 1_000_000;

fn hex64(value: &str) -> bool {
    sb_js::len16(value) == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn stamp_all(ns: i128) {
    hooks::STAMPS.set(Some((ns, ns)));
}

struct World {
    dir: std::path::PathBuf,
}

impl World {
    fn new(name: &str) -> Self {
        hooks::NOW_MS.set(Some(NOW_MS));
        hooks::STAMPS.set(None);
        hooks::READS.set(0);
        let dir = std::env::temp_dir().join(format!(
            "artifact-digest-clock-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        Self { dir }
    }

    fn put(&self, rel: &str, body: &str) -> String {
        let at = self.dir.join(rel);
        fs::create_dir_all(at.parent().expect("parent")).expect("dirs");
        fs::write(&at, body).expect("write");
        at.to_string_lossy().into_owned()
    }

    fn android(&self) -> String {
        let apk = self.put("android/Game.apk", "the apk");
        self.put("android/Game.main.obb", "the data");
        apk
    }
}

impl Drop for World {
    fn drop(&mut self) {
        hooks::NOW_MS.set(None);
        hooks::STAMPS.set(None);
        hooks::ON_STREAM_END.set(None);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn an_expansion_file_rewritten_at_the_same_size_inside_one_tick_is_read_again() {
    let world = World::new("tick");
    stamp_all(NOW_NS - 2 * SECOND_NS);
    let apk = world.android();
    run(async move {
        let walked = artifact_digest(Some(&apk)).expect("digest");
        assert!(hex64(&walked));
        world.put("android/Game.main.obb", "THE DATA");
        let changed = artifact_digest(Some(&apk)).expect("digest");
        assert_ne!(changed, walked);
        assert_eq!(
            artifact_digest_async(Some(&apk), None).await,
            Some(changed.clone())
        );
        world.put("android/Game.main.obb", "the data");
        assert_eq!(
            artifact_digest_async(Some(&apk), None).await,
            Some(walked.clone())
        );
        assert_eq!(artifact_digest(Some(&apk)), Some(walked));
    })
    .expect("run");
}

#[test]
fn a_players_data_file_rewritten_inside_one_tick_is_read_again_first_through_the_async_walk() {
    let world = World::new("player");
    stamp_all(NOW_NS);
    let exe = world.put("linux/Game.x86_64", "the executable");
    world.put("linux/Game_Data/level0", "level one");
    run(async move {
        let before = artifact_digest_async(Some(&exe), None)
            .await
            .expect("digest");
        assert!(hex64(&before));
        world.put("linux/Game_Data/level0", "level two");
        assert_ne!(
            artifact_digest_async(Some(&exe), None).await,
            Some(before.clone())
        );
        assert_ne!(artifact_digest(Some(&exe)), Some(before));
    })
    .expect("run");
}

#[test]
fn a_file_whose_copy_kept_an_old_mtime_is_fresh_by_its_ctime_and_is_read_again() {
    let world = World::new("ctime");
    hooks::STAMPS.set(Some((NOW_NS - 3600 * SECOND_NS, NOW_NS - 2 * SECOND_NS)));
    let apk = world.android();
    let walked = artifact_digest(Some(&apk)).expect("digest");
    assert!(hex64(&walked));
    world.put("android/Game.main.obb", "THE DATA");
    assert_ne!(artifact_digest(Some(&apk)), Some(walked));
}

#[test]
fn an_artifact_that_settled_long_before_it_was_hashed_is_still_served_from_memory() {
    let world = World::new("settled");
    stamp_all(NOW_NS - 3600 * SECOND_NS);
    let apk = world.android();
    run(async move {
        let first = artifact_digest(Some(&apk)).expect("digest");
        assert!(hex64(&first));
        assert_eq!(hooks::READS.get(), 2);
        hooks::READS.set(0);
        assert_eq!(artifact_digest(Some(&apk)), Some(first.clone()));
        assert_eq!(
            artifact_digest_async(Some(&apk), None).await,
            Some(first.clone())
        );
        assert_eq!(hooks::READS.get(), 0);
        world.put("android/Game.main.obb", "THE DATA");
        hooks::STAMPS.set(Some((NOW_NS - 3600 * SECOND_NS, NOW_NS)));
        assert_ne!(artifact_digest(Some(&apk)), Some(first));
        assert_eq!(hooks::READS.get(), 2);
    })
    .expect("run");
}

#[test]
fn a_digest_stopped_as_its_last_read_finished_is_neither_answered_nor_remembered() {
    let world = World::new("stopped");
    stamp_all(NOW_NS - 3600 * SECOND_NS);
    let apk = world.android();
    run(async move {
        let early = AbortController::new();
        early.abort(sb_rt::AbortReason::Aborted);
        assert_eq!(
            artifact_digest_async(Some(&apk), Some(early.signal())).await,
            None
        );
        assert_eq!(hooks::READS.get(), 0);
        let stop = AbortController::new();
        let stopping = stop.clone();
        hooks::ON_STREAM_END.set(Some(Box::new(move |at: &str| {
            if at.ends_with(".obb") {
                stopping.abort(sb_rt::AbortReason::Aborted);
            }
        })));
        assert_eq!(
            artifact_digest_async(Some(&apk), Some(stop.signal())).await,
            None
        );
        hooks::ON_STREAM_END.set(None);
        hooks::READS.set(0);
        let live = AbortController::new();
        let read = artifact_digest_async(Some(&apk), Some(live.signal())).await;
        assert!(read.as_deref().is_some_and(hex64));
        assert_eq!(hooks::READS.get(), 2);
        assert_eq!(artifact_digest_async(Some(&apk), None).await, read);
        assert_eq!(hooks::READS.get(), 2);
        assert_eq!(artifact_digest(Some(&apk)), read);
    })
    .expect("run");
}

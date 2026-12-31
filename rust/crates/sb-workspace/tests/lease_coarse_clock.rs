//! `workspace-lease-coarse-clock.test.ts`: a file system's clock ticks, and a rewrite inside one
//! tick moves no stamp. Every file time the lease reads here is rounded down to a coarse tick.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::Slashed as _;
use common::native;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::*;
use lease::*;
use sb_workspace::agents::multi::workspace_change_review::default_runner;
use sb_workspace::agents::multi::workspace_lease_manager::{
    PersistedLeaseSeed, SeedStamp, WorkspaceCommandRunner, coarse_clock, read_lease_seed,
    write_lease_seed,
};

const TICK_MS: u64 = 500;
const ROUTE: &str = "Assets/Scripts/Route.cs";

struct World {
    _temp: TempDir,
    source: String,
    lease_root: String,
}

/// A project on a coarse clock, at the start of a tick so that what follows shares one.
fn world() -> World {
    let temp = TempDir::new().unwrap();
    let (source, lease_root) = (native(temp.join("source")), native(temp.join("leases")));
    std::fs::create_dir_all(format!("{source}/Assets/Scripts")).unwrap();
    std::fs::create_dir_all(&lease_root).unwrap();
    coarse_clock::tick_every(TICK_MS as f64);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    std::thread::sleep(Duration::from_millis(TICK_MS - now % TICK_MS + 5));
    World {
        _temp: temp,
        source,
        lease_root,
    }
}

impl World {
    fn manager(&self, runner: Option<WorkspaceCommandRunner>) -> WorkspaceLeaseManager {
        WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            project_root: self.source.clone(),
            lease_root: Some(self.lease_root.clone()),
            prefer_git_worktree: Some(false),
            command_runner: runner,
            ..Default::default()
        })
        .unwrap()
    }

    fn committed(&self, message: &str) {
        init_repo(&self.source);
        commit_all(&self.source, message);
    }

    /// A runner that does `when_reading_head` at the moment acquisition reads the project's HEAD
    /// once the lease is seeded: after both seed snapshots.
    fn reading_head(&self, when_reading_head: impl Fn() + 'static) -> WorkspaceCommandRunner {
        let (lease_root, real) = (self.lease_root.clone(), default_runner());
        let fired = Cell::new(false);
        Rc::new(move |spec| {
            // HEAD is also read before the copy, while no lease directory exists yet.
            let seeded = std::fs::read_dir(&lease_root)
                .unwrap()
                .any(|e| e.unwrap().file_type().unwrap().is_dir());
            if !fired.get()
                && seeded
                && spec.args.len() == 4
                && spec.args[2] == "rev-parse"
                && spec.args[3] == "HEAD"
            {
                fired.set(true);
                when_reading_head();
            }
            real(spec)
        })
    }

    /// Lets the seed outlast the settle window, after saving `bytes` over the project's copy once
    /// the lease was copied.
    fn slow_seed(&self, bytes: Option<&'static str>) {
        let source = self.source.clone();
        coarse_clock::before_stat_under(&self.lease_root, move || {
            if let Some(bytes) = bytes {
                put(&source, ROUTE, bytes);
            }
            // A Unity tree's copy takes longer than the window.
            coarse_clock::run_ahead(6_000.0);
        });
    }
}

fn forced() -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        label: Some("t".to_owned()),
        force_temp_copy: true,
        ..Default::default()
    }
}

#[test]
fn an_agent_s_same_length_rewrite_inside_the_seed_s_tick_is_the_agent_s_work_and_is_published() {
    let w = world();
    put(&w.source, ROUTE, "class Route {}");
    let manager = w.manager(None);
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        put(&lease.path(), ROUTE, "class ROUTE {}");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.written, [ROUTE]);
        assert_eq!(read(&w.source, ROUTE), "class ROUTE {}");
    });
}

#[test]
fn a_person_s_same_length_save_inside_the_tick_after_the_seed_was_read_is_not_overwritten() {
    let w = world();
    put(&w.source, ROUTE, "class Route {}");
    w.committed("init");
    let source = w.source.clone();
    let manager = w.manager(Some(w.reading_head(move || {
        put(&source, ROUTE, "class Mine  {}");
    })));
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        put(&lease.path(), ROUTE, "class Route { int agent; }");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.conflicts, [ROUTE]);
        assert_eq!(result.written, Vec::<String>::new());
        assert_eq!(read(&w.source, ROUTE), "class Mine  {}");
    });
}

#[test]
fn a_file_whose_copy_kept_an_old_mtime_is_fresh_by_its_ctime_and_a_save_that_puts_the_mtime_back_is_still_seen()
 {
    let w = world();
    let hour_ago = SystemTime::now() - Duration::from_secs(3_600);
    let set_back = move |file: &str| {
        let times = std::fs::FileTimes::new()
            .set_accessed(hour_ago)
            .set_modified(hour_ago);
        let file = std::fs::File::options().write(true).open(file).unwrap();
        file.set_times(times).unwrap();
    };
    set_back(&put(&w.source, ROUTE, "class Route {}"));
    w.committed("init");
    let source = w.source.clone();
    let manager = w.manager(Some(w.reading_head(move || {
        set_back(&put(&source, ROUTE, "class Mine  {}"));
    })));
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        put(&lease.path(), ROUTE, "class Route { int agent; }");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.conflicts, [ROUTE]);
        assert_eq!(read(&w.source, ROUTE), "class Mine  {}");
    });
}

#[test]
fn a_person_s_same_length_save_inside_the_tick_while_the_lease_was_being_seeded_is_not_overwritten()
{
    let w = world();
    put(&w.source, ROUTE, "class Route {}");
    let manager = w.manager(None);
    // After the copy, before the post-seed snapshot of the project: the lease's own snapshot is
    // the first stat under the lease root.
    let source = w.source.clone();
    coarse_clock::before_stat_under(&w.lease_root, move || {
        put(&source, ROUTE, "class Mine  {}");
    });
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        assert_eq!(read(&lease.path(), ROUTE), "class Route {}");
        put(&lease.path(), ROUTE, "class Route { int agent; }");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.conflicts, [ROUTE]);
        assert_eq!(read(&w.source, ROUTE), "class Mine  {}");
    });
}

#[test]
fn a_person_s_same_length_save_inside_the_tick_while_seeding_is_not_overwritten_when_the_seed_outlasts_the_settle_window()
 {
    let w = world();
    put(&w.source, ROUTE, "class Route {}");
    let manager = w.manager(None);
    w.slow_seed(Some("class Mine  {}"));
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        assert_eq!(read(&lease.path(), ROUTE), "class Route {}");
        put(&lease.path(), ROUTE, "class Route { int agent; }");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.conflicts, [ROUTE]);
        assert_eq!(read(&w.source, ROUTE), "class Mine  {}");
    });
}

#[test]
fn a_file_nobody_saved_while_a_slow_seed_ran_is_still_the_agent_s_to_publish() {
    let w = world();
    put(&w.source, ROUTE, "class Route {}");
    let manager = w.manager(None);
    w.slow_seed(None);
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        put(&lease.path(), ROUTE, "class Route { int agent; }");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.conflicts, Vec::<String>::new());
        assert_eq!(result.written, [ROUTE]);
        assert_eq!(read(&w.source, ROUTE), "class Route { int agent; }");
    });
}

#[test]
fn a_deletion_does_not_take_a_file_a_person_saved_inside_the_tick_after_the_seed_was_read() {
    let w = world();
    let scene = "Assets/InitTestScene0e93b2d6.unity";
    let meta = "Assets/InitTestScene0e93b2d6.unity.meta";
    put(&w.source, scene, "scene");
    put(&w.source, meta, "meta");
    w.committed("campaign: Sprint 1 — project setup");
    let source = w.source.clone();
    let manager = w.manager(Some(w.reading_head(move || {
        put(&source, scene, "SCENE");
    })));
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        std::fs::remove_file(format!("{}/{scene}", lease.path())).unwrap();
        std::fs::remove_file(format!("{}/{meta}", lease.path())).unwrap();

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.deleted, Vec::<String>::new());
        assert_eq!(read(&w.source, scene), "SCENE");
        assert!(exists(&w.source, meta));
    });
}

#[test]
fn keeps_the_bytes_hash_of_a_stamp_too_fresh_to_vouch_for_them() {
    let temp = TempDir::new().unwrap();
    let lease = native(temp.join("t-00000000-0000-0000-0000-000000000000"));
    std::fs::create_dir_all(&lease).unwrap();
    let fresh = SeedStamp {
        m: 1.0,
        s: 5.0,
        c: 2.0,
        absent: false,
        h: Some("a".repeat(64)),
    };
    let settled = SeedStamp {
        m: 1.0,
        s: 5.0,
        c: 2.0,
        absent: false,
        h: None,
    };
    let mut seed = PersistedLeaseSeed::default();
    seed.source_seed
        .insert("fresh.cs".to_owned(), fresh.clone());
    seed.source_seed
        .insert("settled.cs".to_owned(), settled.clone());
    write_lease_seed(&lease, &seed);

    let read_back = read_lease_seed(&lease).unwrap();

    assert_eq!(read_back.source_seed.get("fresh.cs"), Some(&fresh));
    assert_eq!(read_back.source_seed.get("settled.cs"), Some(&settled));
}

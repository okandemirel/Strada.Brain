//! Port of `intelligence/framework/framework-git-fallback.test.ts`, with a `git` script for
//! the network.

#![allow(clippy::unwrap_used)]

mod fw_support;

#[cfg(unix)]
use std::cell::Cell;
#[cfg(unix)]
use std::rc::Rc;
#[cfg(unix)]
use std::sync::OnceLock;

#[cfg(unix)]
use fw_support::*;
#[cfg(unix)]
use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
#[cfg(unix)]
use sb_codeintel::intelligence::framework::framework_sync_pipeline::*;
#[cfg(unix)]
use sb_codeintel::intelligence::framework::framework_types::FrameworkSyncConfig;
#[cfg(unix)]
use sb_config::config::strada_deps::StradaDepsStatus;
#[cfg(unix)]
use sb_replay::TempDir;
#[cfg(unix)]
use sb_rt::Task;

/// A clone takes a while, then fails, or writes a Core-shaped tree when the folder above the
/// cache says so. Each one that ends is noted there.
#[cfg(unix)]
const GIT: &str = r#"#!/bin/sh
[ "$1" = "clone" ] || exit 128
dest="$6"
top=$(dirname "$(dirname "$dest")")
sleep 0.2
echo "$dest" >> "$top/finished"
if [ ! -f "$top/succeed" ]; then
  echo "fatal: unable to access the repository (simulated)" >&2; exit 128
fi
mkdir -p "$dest/Runtime"
printf '{"name":"com.strada.core","version":"1.0.0"}' > "$dest/package.json"
printf 'namespace Strada.Core.ECS { public abstract class SystemBase { public abstract void OnUpdate(); } }' > "$dest/Runtime/SystemBase.cs"
printf fresh > "$dest/MARKER"
"#;

#[cfg(unix)]
struct NoWatch;

#[cfg(unix)]
impl WatchFactory for NoWatch {
    fn watch(&self, _: &[String], _: fn(&str) -> bool, _: bool, _: bool) -> Rc<dyn PackageWatcher> {
        struct Closed;
        impl PackageWatcher for Closed {
            fn on(&self, _: &str, _: Rc<dyn Fn(&str)>) {}
            fn close(&self) -> Task<()> {
                let done = Task::pending();
                done.settle(());
                done
            }
        }
        Rc::new(Closed)
    }
}

#[cfg(unix)]
struct Setup {
    _dir: TempDir,
    root: String,
}

#[cfg(unix)]
impl Setup {
    /// A stale cache of Core.
    fn new() -> Self {
        static BIN: OnceLock<TempDir> = OnceLock::new();
        BIN.get_or_init(|| install_git(GIT));
        let dir = TempDir::new().unwrap();
        let root = real_root(&dir);
        let core = format!("{root}/cache/core");
        write(
            &format!("{core}/package.json"),
            r#"{"name":"com.strada.core","version":"1.0.0"}"#,
        );
        write(
            &format!("{core}/Runtime/SystemBase.cs"),
            "namespace Strada.Core.ECS { public abstract class SystemBase { public abstract void OnUpdate(); } }",
        );
        write(&format!("{core}/MARKER"), "stale");
        Self { _dir: dir, root }
    }

    fn pipeline(&self) -> (FrameworkSyncPipeline, Rc<FrameworkKnowledgeStore>) {
        let store = open_store(&format!("{}/framework-knowledge.db", self.root));
        let config = FrameworkSyncConfig {
            boot_sync: true,
            watch_enabled: false,
            watch_debounce_ms: 50.0,
            git_fallback_enabled: true,
            git_cache_dir: format!("{}/cache", self.root),
            // Every cache is stale: a re-clone is attempted.
            git_cache_max_age_ms: 0.0,
            max_drift_score: 30.0,
        };
        let project = format!("{}/project", self.root);
        let pipeline = FrameworkSyncPipeline::new(
            Rc::clone(&store),
            config,
            StradaDepsStatus::default(),
            Some(&project),
            Rc::new(NoWatch),
        );
        (pipeline, store)
    }

    fn path(&self, under: &str) -> String {
        format!("{}/{under}", self.root)
    }

    fn marker(&self) -> String {
        std::fs::read_to_string(self.path("cache/core/MARKER")).unwrap()
    }

    fn leftovers(&self) -> Vec<String> {
        std::fs::read_dir(self.path("cache"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".clone-"))
            .collect()
    }
}

#[cfg(unix)] // needs the /bin/sh fake git.
#[test]
fn a_failed_re_clone_keeps_the_stale_cache_and_serves_it() {
    let setup = Setup::new();
    run(async move {
        let (pipeline, store) = setup.pipeline();

        pipeline.boot_sync().await.unwrap();

        assert_eq!(setup.marker(), "stale");
        let core = setup.path("cache/core");
        let stored = store
            .get_latest_snapshot("core", Some(&core))
            .unwrap()
            .unwrap();
        assert_eq!(stored.source_origin, "cached");
        assert!(setup.leftovers().is_empty());
    });
}

#[cfg(unix)] // needs the /bin/sh fake git.
#[test]
fn the_clone_does_not_block_the_event_loop() {
    let setup = Setup::new();
    run(async move {
        let (pipeline, _store) = setup.pipeline();
        let finished = setup.path("finished");
        // Whether a clone had ended when the timer fired.
        let fired: Rc<Cell<Option<bool>>> = Rc::default();
        let (seen, note) = (Rc::clone(&fired), finished.clone());
        sb_rt::set_timeout(1.0, move || {
            seen.set(Some(std::path::Path::new(&note).exists()));
        });

        pipeline.boot_sync().await.unwrap();

        assert!(std::path::Path::new(&finished).exists());
        assert_eq!(fired.get(), Some(false));
    });
}

#[cfg(unix)] // needs the /bin/sh fake git.
#[test]
fn a_successful_re_clone_replaces_the_cache() {
    let setup = Setup::new();
    write(&setup.path("succeed"), "");
    run(async move {
        let (pipeline, _store) = setup.pipeline();

        pipeline.boot_sync().await.unwrap();

        assert_eq!(setup.marker(), "fresh");
        assert!(std::path::Path::new(&setup.path("cache/modules")).exists());
        assert!(setup.leftovers().is_empty());
    });
}

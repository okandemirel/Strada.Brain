//! The `BootHost` of a real process, built without starting anything.

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap::compose::product::{
    HostOptions, NoSttModules, NoToolModules, ProductWatchFactory, product_host,
};
use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_codeintel::intelligence::framework::framework_sync_pipeline::WatchFactory as _;
use sb_extensions::skills::skill_loader::ToolModuleImporter as _;
use sb_log::runtime_paths::Env;

fn options(home: &str) -> HostOptions {
    let env: Env = [("HOME".to_owned(), home.to_owned())].into_iter().collect();
    HostOptions {
        process: Rc::new(SystemProcess::new(env.clone())),
        env,
        install_root: home.to_owned(),
        cwd: home.to_owned(),
        tool_modules: Rc::new(NoToolModules),
        stt_modules: Rc::new(NoSttModules),
    }
}

#[test]
fn builds_from_the_environment_and_the_install_folder() {
    let home = sb_replay::TempDir::new().unwrap();
    let root = home.join("").trim_end_matches('/').to_owned();
    sb_rt::run(async move {
        let host = product_host(options(&root)).unwrap();
        assert_eq!(host.module_dir, format!("{root}/dist/core"));
        assert_eq!(host.deps_host.install_root, root);
        assert_eq!((host.machine)().module_dir, host.module_dir);
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

/// The gap until the Node helper imports skill modules: a skill loads and brings no tool.
#[test]
fn a_skill_module_brings_no_tool_yet() {
    sb_rt::run(async move {
        let module = NoToolModules.import("/skills/x/index.js", 1).await.unwrap();
        assert!(module.default.is_none());
        assert!(module.tools.is_none());
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn the_package_watcher_reports_what_changes_and_stops_when_closed() {
    let folder = sb_replay::TempDir::new().unwrap();
    let root = std::path::PathBuf::from(folder.join(""))
        .canonicalize()
        .unwrap();
    sb_rt::run(async move {
        let watcher = ProductWatchFactory.watch(
            &[root.to_str().unwrap().to_owned()],
            |path| path.ends_with(".meta"),
            true,
            true,
        );
        let seen = Rc::new(RefCell::new(Vec::new()));
        for event in ["add", "change", "unlink"] {
            let seen = seen.clone();
            watcher.on(
                event,
                Rc::new(move |path: &str| {
                    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
                    seen.borrow_mut().push(format!("{event} {name}"));
                }),
            );
        }
        sb_rt::sleep(500.0).await;
        std::fs::write(root.join("A.meta"), "x").unwrap();
        std::fs::write(root.join("B.cs"), "x").unwrap();
        for _ in 0..600 {
            if !seen.borrow().is_empty() {
                break;
            }
            sb_rt::sleep(100.0).await;
        }
        assert_eq!(seen.borrow().first().map(String::as_str), Some("add B.cs"));
        assert!(!seen.borrow().iter().any(|s| s.ends_with("A.meta")));
        watcher.close().await;
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

//! The `BootHost` of a real process, built without starting anything.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

use std::cell::RefCell;
use std::io::{Read as _, Write as _};
use std::rc::Rc;

use sb_app::core::bootstrap::compose::product::{
    HostOptions, ProductRegistryFetch, ProductSignals, ProductWatchFactory, product_host,
};
use sb_app::core::shutdown_handlers::ShutdownProcess as _;
use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_channels::channels::cli::repl::ProcessSignals as _;
use sb_codeintel::intelligence::framework::framework_sync_pipeline::WatchFactory as _;
use sb_extensions::skills::skill_registry_client::RegistryFetch as _;
use sb_log::runtime_paths::Env;
use sb_net::net::Client;

fn options(home: &str) -> HostOptions {
    let env: Env = [("HOME".to_owned(), home.to_owned())].into_iter().collect();
    HostOptions {
        skill_env: sb_extensions::env::ProcessEnv::from_entries(
            env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        ),
        process: Rc::new(SystemProcess::new(env.clone())),
        env,
        install_root: home.to_owned(),
        module_dir: format!("{home}/dist/core"),
        nodehost_script: format!("{home}/host.mjs"),
        cwd: home.to_owned(),
        http: Rc::new(Client::global()),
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

/// The web channel looks for the maintenance lock where the other stores do: a lock in a
/// `~/.strada` that `STRADA_HOME` moved away from is not its concern.
#[test]
fn the_web_channel_takes_the_state_folder_from_strada_home() {
    let home = sb_replay::TempDir::new().unwrap();
    let root = home.join("").trim_end_matches('/').to_owned();
    sb_rt::run(async move {
        let plain = product_host(options(&root)).unwrap();
        #[cfg(not(windows))]
        assert_eq!(
            plain.channel_host.web.strada_home,
            format!("{root}/.strada")
        );
        let mut moved = options(&root);
        let state = format!("{root}/state");
        moved.env.insert("STRADA_HOME".to_owned(), state.clone());
        let host = product_host(moved).unwrap();
        assert_eq!(host.channel_host.web.strada_home, state);
        drop(plain);
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

/// What the product reads as `process.env` is the launcher's map (the `.env` laid over the
/// process's own), not this process's environment: local speech, the programs the updater
/// starts and the Slack channel.
#[test]
fn the_platform_objects_read_the_launchers_environment() {
    let home = sb_replay::TempDir::new().unwrap();
    let root = home.join("").trim_end_matches('/').to_owned();
    sb_rt::run(async move {
        let mut set = options(&root);
        set.env
            .insert("STT_MODE".to_owned(), "Invented-Mode".to_owned());
        set.skill_env.set("STT_MODE", "Invented-Mode");
        let host = product_host(set).unwrap();
        assert_eq!(host.audio.engine.stt_mode(), "invented-mode");
        let launchers = [
            ("HOME".to_owned(), root.clone()),
            ("STT_MODE".to_owned(), "Invented-Mode".to_owned()),
        ];
        let mut updater = (host.machine)().host.env();
        updater.sort();
        assert_eq!(updater, launchers);
        let mut slack: Vec<_> = (host.channel_host.slack)()
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        slack.sort();
        assert_eq!(slack, launchers);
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
        // A write before the watcher is ready belongs to its initial scan: write again until
        // one is reported.
        for round in 0..600 {
            std::fs::write(root.join("B.cs"), "x".repeat(round + 1)).unwrap();
            sb_rt::sleep(200.0).await;
            if !seen.borrow().is_empty() {
                break;
            }
        }
        assert!(seen.borrow().iter().all(|s| s.ends_with(" B.cs")));
        assert!(!seen.borrow().is_empty());
        assert!(!seen.borrow().iter().any(|s| s.ends_with("A.meta")));
        watcher.close().await;
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

/// The registry's fetch against a local sink.
#[test]
fn the_registry_fetch_gives_status_text_and_body() {
    let sink = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/r", sink.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in sink.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 404 Nothing Here\r\ncontent-length: 4\r\nconnection: close\r\n\r\nbody",
                )
                .unwrap();
        }
    });
    sb_rt::run(async move {
        let registry = ProductRegistryFetch(Client::global());
        let answer = registry.fetch(&url, 60_000.0).await.unwrap();
        assert_eq!(
            (
                answer.status,
                answer.status_text.as_str(),
                answer.body.as_slice()
            ),
            (404, "Nothing Here", b"body".as_slice())
        );

        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn the_cli_reads_the_listeners_of_the_process() {
    let process = Rc::new(SystemProcess::new(Env::new()));
    sb_rt::run(async move {
        let signals = ProductSignals(process.clone());
        assert_eq!(signals.sigint_listener_count(), 0);
        let heard = Rc::new(std::cell::Cell::new(0));
        let count = heard.clone();
        process.on("SIGINT", Rc::new(move |_| count.set(count.get() + 1)));
        assert_eq!(signals.sigint_listener_count(), 1);
        signals.emit_sigint();
        assert_eq!(heard.get(), 1);
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

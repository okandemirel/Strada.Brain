//! The `BootHost` of a real process, built without starting anything.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

use std::cell::RefCell;
use std::io::{Read as _, Write as _};
use std::rc::Rc;

use sb_app::core::bootstrap::compose::product::{
    HostOptions, NoSttModules, NoToolModules, ProductPlainFetch, ProductRegistryFetch,
    ProductResponseReading, ProductSignals, ProductWatchFactory, product_host,
};
use sb_app::core::shutdown_handlers::ShutdownProcess as _;
use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_channels::channels::cli::repl::ProcessSignals as _;
use sb_codeintel::intelligence::framework::framework_sync_pipeline::WatchFactory as _;
use sb_extensions::skills::bundled::web_search::{PlainFetch as _, ResponseReading as _};
use sb_extensions::skills::skill_loader::ToolModuleImporter as _;
use sb_extensions::skills::skill_registry_client::RegistryFetch as _;
use sb_log::runtime_paths::Env;
use sb_net::net::{Client, Fetch as _, RequestInit};
use sb_rt::AbortController;
use sb_security::security::browser_security::FetchResponse;

fn options(home: &str) -> HostOptions {
    let env: Env = [("HOME".to_owned(), home.to_owned())].into_iter().collect();
    HostOptions {
        process: Rc::new(SystemProcess::new(env.clone())),
        env,
        install_root: home.to_owned(),
        module_dir: format!("{home}/dist/core"),
        nodehost_script: format!("{home}/host.mjs"),
        cwd: home.to_owned(),
        http: Rc::new(Client::global()),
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

/// The gap until the Node helper imports skill modules: a skill's import fails.
#[test]
fn a_skill_module_is_not_found_yet() {
    sb_rt::run(async move {
        let failed = NoToolModules.import("/skills/x/index.js", 1).await;
        assert_eq!(
            failed.err().map(|e| e.to_string()).as_deref(),
            Some("Cannot find module '/skills/x/index.js'")
        );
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

/// The three fetch adapters against a local sink.
#[test]
fn the_fetch_adapters_give_status_text_and_body() {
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

        let plain = ProductPlainFetch(Client::global());
        let controller = AbortController::default();
        let answer = plain
            .fetch(&url, Default::default(), controller.signal().clone())
            .await
            .unwrap();
        assert_eq!(answer.status(), 404.0);
        assert_eq!(answer.bytes().await.unwrap(), b"body");

        let response = Client::global()
            .fetch(&url, RequestInit::default())
            .await
            .unwrap();
        let answer = FetchResponse {
            status: response.status,
            headers: Rc::new(response.headers.clone()),
            body: None,
            source: Some(Rc::new(response)),
        };
        assert_eq!(ProductResponseReading.status_text(&answer), "Nothing Here");
        let reader = ProductResponseReading.reader(&answer).unwrap();
        let mut read = Vec::new();
        while let Some(chunk) = reader.read().await.unwrap() {
            read.extend(chunk);
        }
        assert_eq!(read, b"body");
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

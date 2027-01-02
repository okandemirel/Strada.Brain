//! The composed product's `process.execPath` is the Node that `STRADA_NODE_PATH` names, and the
//! post-update health check starts it.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod updater_common;

use std::os::unix::fs::PermissionsExt as _;
use std::rc::Rc;

use sb_app::core::auto_updater::{AutoUpdater, AutoUpdaterOptions};
use sb_app::core::bootstrap::compose::product::{HostOptions, product_host};
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_extensions::env::ProcessEnv;
use sb_log::runtime_paths::Env;
use sb_net::net::Client;
use sb_replay::TempDir;
use updater_common::{Executor, config};

#[test]
fn the_health_check_starts_the_node_of_the_environment() {
    let dir = TempDir::new().unwrap();
    let root = std::fs::canonicalize(dir.join("")).unwrap();
    let root = root.to_string_lossy().into_owned();
    let node = format!("{root}/fake-node");
    let seen = format!("{root}/seen");
    std::fs::write(&node, format!("#!/bin/sh\necho \"$@\" >> {seen}\n")).unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir(format!("{root}/dist")).unwrap();
    std::fs::write(format!("{root}/dist/index.js"), "// built entrypoint").unwrap();

    updater_common::run(async move {
        let env: Env = [
            ("HOME".to_owned(), root.clone()),
            ("STRADA_NODE_PATH".to_owned(), node.clone()),
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
        ]
        .into_iter()
        .collect();
        let host = product_host(HostOptions {
            skill_env: ProcessEnv::from_entries(
                env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            ),
            process: Rc::new(SystemProcess::new(env.clone())),
            env,
            install_root: root.clone(),
            module_dir: format!("{root}/dist/core"),
            nodehost_script: format!("{root}/host.mjs"),
            cwd: root.clone(),
            http: Rc::new(Client::global()),
        })
        .unwrap();
        let machine = (host.machine)();
        assert_eq!(machine.host.exec_path(), node);
        let updater = AutoUpdater::new(
            config(),
            Rc::new(ChannelActivityRegistry::new(Some(0.0), None, None)),
            Rc::new(Executor(Rc::default())),
            machine,
            AutoUpdaterOptions {
                install_root: Some(root.clone()),
                state_root: Some(root.clone()),
                ..AutoUpdaterOptions::default()
            },
        );
        updater.test_health_check().await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&seen).unwrap(),
            format!("{root}/dist/index.js --version\n")
        );
    });
}

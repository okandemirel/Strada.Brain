//! A dashboard on 127.0.0.1 that starts no program and reaches no registry.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_rt::Task;
use sb_web::dashboard::server::{DashboardServer, DashboardServerOptions};
use sb_web::dashboard::server_types::Machine;

struct NoHost;

impl sb_proc::host::Host for NoHost {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        String::new()
    }
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(
        &self,
        _: sb_proc::host::SpawnSpec,
        _: sb_proc::host::Listener,
    ) -> Result<Rc<dyn sb_proc::host::Child>, sb_proc::host::ProcError> {
        Err(sb_proc::host::ProcError::Type(
            "no program is started in a test".to_owned(),
        ))
    }
    fn kill(&self, _: f64, _: &str) -> bool {
        false
    }
}

struct NoFetch;

impl sb_extensions::skills::skill_registry_client::RegistryFetch for NoFetch {
    fn fetch(
        &self,
        _: &str,
        _: f64,
    ) -> Task<Result<sb_extensions::skills::skill_registry_client::FetchResponse, String>> {
        sb_rt::start(async { Err("no registry in a test".to_owned()) })
    }
}

pub fn dashboard(root: &str) -> Rc<DashboardServer> {
    let db = sb_sqlite::Db::spawn().unwrap();
    Rc::new(
        DashboardServer::new(DashboardServerOptions {
            port: 0,
            metrics: Rc::new(MetricsCollector::new()),
            get_memory_stats: Rc::new(|| Ok(None)),
            trusted_browser_ports: Vec::new(),
            bind_host: Some("127.0.0.1".to_owned()),
            allowed_hosts: Some(Vec::new()),
            operator_credential_file: Some(format!("{root}/operator.json")),
            dashboard_token: None,
            env: Rc::new(sb_log::runtime_paths::Env::default()),
            machine: Machine {
                world: World {
                    env: ProcessEnv::from_entries(vec![(
                        "STRADA_HOME".to_owned(),
                        format!("{root}/home"),
                    )]),
                    host: Rc::new(NoHost),
                    db: db.clone(),
                },
                registry_fetch: Rc::new(NoFetch),
            },
        })
        .unwrap(),
    )
}

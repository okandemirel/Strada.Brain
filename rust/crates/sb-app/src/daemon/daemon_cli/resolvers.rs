//! The two client callbacks `src/index.ts` gives `registerDaemonCommands`: the configuration is
//! loaded at the call, then the client is resolved from it.

use std::rc::Rc;

use sb_instance::core::daemon_dashboard_client::{
    DashboardClientResolution, DashboardConfig, FetchLike, OperatorClientResolution,
    resolve_daemon_dashboard_client, resolve_daemon_operator_client,
};
use sb_instance::core::operator_credential::operator_credential_path;
use sb_log::runtime_paths::Env;
use sb_rt::{Task, start};

use super::{DaemonCliDeps, JobWaitOptions};
use crate::storage_world::StorageWorld;

/// What the callbacks close over.
pub struct ClientWorld {
    pub env: Env,
    pub home: String,
    /// `runtimePaths.configRoot` and `runtimePaths.installRoot`.
    pub config_root: String,
    pub install_root: String,
    pub fetch: FetchLike,
}

impl ClientWorld {
    fn dashboard_config(&self) -> Result<DashboardConfig, String> {
        let storage = StorageWorld {
            env: &self.env,
            home: &self.home,
        };
        let config = storage
            .load_config()
            .map_err(|error| format!("the configuration could not be loaded ({error})"))?;
        Ok(DashboardConfig {
            bind_host: config.bind_host.clone(),
            enabled: config.dashboard.enabled,
            port: config.dashboard.port,
            auth_token: config.websocket_dashboard.auth_token.clone(),
        })
    }

    fn dashboard(&self) -> DashboardClientResolution {
        match self.dashboard_config() {
            Ok(config) => resolve_daemon_dashboard_client(&config, None, self.fetch.clone()),
            Err(message) => DashboardClientResolution::Unavailable { message },
        }
    }

    fn operator(&self) -> Task<OperatorClientResolution> {
        match self.dashboard_config() {
            Ok(config) => {
                let path = operator_credential_path(&self.config_root, &self.install_root);
                let fetch = self.fetch.clone();
                start(async move {
                    start(resolve_daemon_operator_client(path, config, None, fetch)).await
                })
            }
            Err(message) => start(async move { OperatorClientResolution::Unavailable { message } }),
        }
    }
}

/// The deps of `strada daemon` as the program registers it.
pub fn client_deps(world: ClientWorld, job_wait: JobWaitOptions) -> DaemonCliDeps {
    let world = Rc::new(world);
    let operator = world.clone();
    DaemonCliDeps {
        dashboard: Some(Rc::new(move || world.dashboard())),
        operator: Some(Rc::new(move || operator.operator())),
        job_wait,
    }
}

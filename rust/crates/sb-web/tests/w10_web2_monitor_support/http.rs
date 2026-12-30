//! A monitor route behind a loopback server, and the stand-ins it asks.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_web::channels::web::transport::http::Server;
use sb_web::dashboard::monitor_routes::{
    MonitorActivityLog, MonitorTaskManager, MonitorTaskRecord, handle_monitor_route,
};
use sb_web::dashboard::test_hooks::serve;

pub struct Tasks(pub Vec<MonitorTaskRecord>);

impl MonitorTaskManager for Tasks {
    fn list_all_active_tasks(&self) -> Result<Vec<MonitorTaskRecord>, AppError> {
        Ok(self.0.clone())
    }
}

pub fn task(id: &str, title: &str, status: &str, created_at: f64) -> MonitorTaskRecord {
    MonitorTaskRecord {
        id: id.to_owned(),
        chat_id: "chat-1".to_owned(),
        channel_type: "web".to_owned(),
        user_id: None,
        title: title.into(),
        status: status.to_owned(),
        created_at,
        updated_at: created_at + 1_000.0,
        completed_at: None,
        result: None,
        error: None,
    }
}

/// An instance that issued `issued`, the first of them its owner; each token is
/// `token-<profile>`.
pub struct Identities(pub &'static [&'static str]);

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, profile_id: &str, profile_token: &str) -> Result<bool, AppError> {
        Ok(self.0.contains(&profile_id) && profile_token == format!("token-{profile_id}"))
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Ok(self.0.first().map(|p| (*p).to_owned()))
    }
    fn has(&self, profile_id: &str) -> Result<bool, AppError> {
        Ok(self.0.contains(&profile_id))
    }
    fn count(&self) -> Result<f64, AppError> {
        Ok(self.0.len() as f64)
    }
}

/// An identity store that cannot be read.
pub struct Broken;

fn broken<T>() -> Result<T, AppError> {
    Err(AppError::new(
        "SQLITE_CORRUPT: database disk image is malformed",
    ))
}

impl InstanceIdentityStoreView for Broken {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        broken()
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        broken()
    }
    fn has(&self, _: &str) -> Result<bool, AppError> {
        broken()
    }
    fn count(&self) -> Result<f64, AppError> {
        broken()
    }
}

pub fn use_identities(issued: &'static [&'static str]) {
    set_instance_identity_store(Some(Rc::new(Identities(issued))));
}

#[derive(Default)]
pub struct Route {
    pub storage: Option<Rc<GoalStorage>>,
    pub tasks: Option<Rc<dyn MonitorTaskManager>>,
    pub bus: Option<WorkspaceBus>,
    pub log: Rc<MonitorActivityLog>,
}

/// Serves the route; the second value says whether the last request was the route's.
pub fn start(route: Route) -> (Server, Rc<Cell<Option<bool>>>) {
    let handled = Rc::new(Cell::new(None));
    let seen = handled.clone();
    let server = serve(Rc::new(move |exchange| {
        let ours = handle_monitor_route(
            &exchange.req.url,
            &exchange.req.method,
            &exchange,
            route.storage.as_ref(),
            route.tasks.as_ref(),
            route.bus.as_ref(),
            &route.log,
        )
        .unwrap();
        seen.set(Some(ours));
        if !ours {
            exchange.res.write_head(204, &[]).unwrap();
            exchange.res.end(b"");
        }
    }))
    .unwrap();
    (server, handled)
}

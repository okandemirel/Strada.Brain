//! Owner list W10-12: vault updates pushed to the WebSocket dashboard.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{IVault, VaultUpdate};
use sb_js::json::{self, Value};
use sb_log::{Meta, get_logger_safe};
use sb_retrieval::vault::vault_registry::VaultRegistry;

use super::super::server_types::object;

pub trait WsBroadcaster {
    fn broadcast(&self, msg: &str) -> Result<(), AppError>;
}

type Offs = Rc<RefCell<LinkedHashMap<String, Rc<dyn Fn()>>>>;

fn update_message(update: VaultUpdate) -> String {
    let payload = object([
        ("vaultId", update.vault_id.into()),
        (
            "changedPaths",
            Value::Array(update.changed_paths.into_iter().map(Value::from).collect()),
        ),
    ]);
    let message = object([("type", "vault:update".into()), ("payload", payload)]);
    json::stringify(&message).unwrap_or_default()
}

fn attach(
    offs: &Offs,
    wss: &Rc<dyn WsBroadcaster>,
    vault: &Rc<dyn IVault>,
) -> Result<(), AppError> {
    let id = vault.id();
    let old = offs.borrow().get(&id).cloned();
    if let Some(off) = old {
        off();
    }
    let wss = wss.clone();
    let off = vault.on_update(Rc::new(move |update| {
        // A single bad client must not break the listener.
        if let Err(error) = wss.broadcast(&update_message(update)) {
            let mut meta = Meta::new();
            meta.insert("err", super::error_meta(&error));
            let _ = get_logger_safe().warn("[vault] WS broadcast failed", Some(meta));
        }
    }))?;
    let mut offs = offs.borrow_mut();
    match offs.get_mut(&id) {
        Some(slot) => *slot = off,
        None => {
            offs.insert(id, off);
        }
    }
    Ok(())
}

/// Broadcast every registered vault's updates, and those of vaults registered later.
/// Gives the function that stops it.
pub fn wire_vault_updates_to_ws(
    registry: &VaultRegistry,
    wss: Rc<dyn WsBroadcaster>,
) -> Result<Box<dyn Fn()>, AppError> {
    let offs = Offs::default();
    for vault in registry.registered() {
        attach(&offs, &wss, &vault)?;
    }
    let off_register = {
        let offs = offs.clone();
        registry.on_register(Rc::new(move |vault| attach(&offs, &wss, &vault)))
    };
    Ok(Box::new(move || {
        off_register();
        let all: Vec<Rc<dyn Fn()>> = offs.borrow().values().cloned().collect();
        for off in all {
            off();
        }
        offs.borrow_mut().clear();
    }))
}
